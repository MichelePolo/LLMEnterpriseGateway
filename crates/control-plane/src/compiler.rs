//! Snapshot compiler (ADR-0014, ADR-0020). One task compiles, signs and stores the
//! installation snapshot after each configuration change; distribution serves the last
//! one. A snapshot that the data plane would refuse is never published.

use std::collections::HashMap;
use std::sync::Arc;

use bytes::Bytes;
use ed25519_dalek::SigningKey;
use lgw_config::secrets::{Jwe, MAX_CREDENTIAL_CHARS, NodeKey, ProviderSecret, SecretsContent};
use lgw_config::{
    AdapterKind, ApiKey, Capabilities, Deployment, EgressRule, Installation, KeyStatus,
    LogicalModel, Price, Provider, Route, RouteTarget, SidecarAddress, Sidecars, Snapshot,
    SnapshotDocument,
};
use serde_json::Value;
use sqlx::{PgPool, Row};
use time::OffsetDateTime;
use tokio::sync::watch;

use crate::api::installation::node_key_context;
use crate::api::mcp_catalog;
use crate::api::mcp_servers;
use crate::api::models::ModelInput;
use crate::api::pricing::PriceEntry;
use crate::api::providers::{self, Capabilities as AdminCaps};
use crate::api::setup::SETUP_TOKEN_PREFIX;
use crate::crypto::{Vault, new_token, random_bytes};
use crate::egress::{self, InstallationSettings};
use crate::http::ts;
use crate::state::{AppState, Published};

const SIGNING_KEY_CONTEXT: &str = "snapshot-signing-key";
/// Snapshots kept in the database besides the latest.
const KEEP: i64 = 20;

/// Validators of single snapshot items, built from the embedded snapshot schema. Each
/// item is checked on its own, so one odd row leaves out that row only and never blocks
/// the snapshot of the whole installation (every tenant).
struct ItemSchemas {
    provider: jsonschema::Validator,
    deployment: jsonschema::Validator,
    model: jsonschema::Validator,
    key: jsonschema::Validator,
    price: jsonschema::Validator,
    limit: jsonschema::Validator,
    guardrails: jsonschema::Validator,
    mcp_server: jsonschema::Validator,
}

impl ItemSchemas {
    fn new() -> anyhow::Result<Self> {
        let schema: Value = serde_json::from_str(lgw_config::SNAPSHOT_SCHEMA)?;
        let item = |def: &str| -> anyhow::Result<jsonschema::Validator> {
            let s = serde_json::json!({"$defs": schema["$defs"], "$ref": format!("#/$defs/{def}")});
            jsonschema::validator_for(&s).map_err(|e| anyhow::anyhow!("snapshot schema: {e}"))
        };
        Ok(Self {
            provider: item("Provider")?,
            deployment: item("Deployment")?,
            model: item("LogicalModel")?,
            key: item("ApiKey")?,
            price: item("Price")?,
            limit: item("LimitSet")?,
            guardrails: item("GuardrailSet")?,
            mcp_server: item("McpServer")?,
        })
    }
}

/// True if `item` matches `validator`; otherwise logs why it is left out.
fn fits<T: serde::Serialize>(
    validator: &jsonschema::Validator,
    kind: &str,
    id: &str,
    item: &T,
) -> bool {
    let Ok(mut v) = serde_json::to_value(item) else {
        return false;
    };
    strip_nulls(&mut v);
    matches_schema(validator, kind, id, &v)
}

/// [`fits`] for an item already in JSON.
fn matches_schema(validator: &jsonschema::Validator, kind: &str, id: &str, item: &Value) -> bool {
    match validator.validate(item) {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!(kind, id, error = %e, "item left out of the snapshot: it does not match the schema");
            false
        }
    }
}

/// Creates the installation row (with its signing key) at first start. While setup is
/// pending, issues a fresh one-time setup token and returns it, to be printed in the logs.
pub async fn ensure_installation(pool: &PgPool, vault: &Vault) -> anyhow::Result<Option<String>> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM installation)")
        .fetch_one(pool)
        .await?;
    if !exists {
        let key = SigningKey::from_bytes(&random_bytes::<32>());
        sqlx::query(
            "INSERT INTO installation (signing_key_enc, signing_public_key) VALUES ($1, $2)
             ON CONFLICT DO NOTHING",
        )
        .bind(vault.seal(SIGNING_KEY_CONTEXT, &key.to_bytes()))
        .bind(key.verifying_key().to_bytes().to_vec())
        .execute(pool)
        .await?;
    }
    crate::api::chat::ensure_key(pool, vault).await?;
    let pending: bool = sqlx::query_scalar("SELECT setup_completed_at IS NULL FROM installation")
        .fetch_one(pool)
        .await?;
    if !pending {
        return Ok(None);
    }
    let t = new_token(SETUP_TOKEN_PREFIX);
    sqlx::query("UPDATE installation SET setup_token_hash = $1 WHERE setup_completed_at IS NULL")
        .bind(&t.hash)
        .execute(pool)
        .await?;
    Ok(Some(t.secret))
}

/// Last stored snapshot, if any.
pub async fn latest(pool: &PgPool) -> anyhow::Result<Option<Published>> {
    let row =
        sqlx::query("SELECT version, body, signature FROM snapshots ORDER BY version DESC LIMIT 1")
            .fetch_optional(pool)
            .await?;
    Ok(match row {
        None => None,
        Some(r) => {
            let body: Vec<u8> = r.try_get("body")?;
            Some(Published {
                version: r.try_get("version")?,
                etag: lgw_config::signing::etag(&body),
                body: Bytes::from(body),
                signature: r.try_get("signature")?,
            })
        }
    })
}

/// Runs forever: compiles at start if needed, then after every change notification.
pub async fn run(state: Arc<AppState>, publish: watch::Sender<Option<Arc<Published>>>) {
    let mut first = true;
    loop {
        if !first {
            state.compile.notified().await;
        }
        let needed = match needs_compile(&state.pool).await {
            Ok(n) => n || first && outdated(publish.borrow().as_deref()),
            Err(e) => {
                tracing::error!(error = %e, "cannot read the configuration state");
                true
            }
        };
        // At start compile anyway: a new release may compile the same configuration
        // differently (new capability defaults, for example), and the nodes must get it.
        // The same after a change outside the organizations' versions (installation
        // settings). An identical result is not published.
        let only_if_changed = !needed;
        first = false;
        match compile(&state, only_if_changed).await {
            Ok(None) => tracing::info!("configuration compiles to the published snapshot"),
            Ok(Some(p)) => {
                tracing::info!(version = p.version, etag = %p.etag, "snapshot published");
                publish.send_replace(Some(Arc::new(p)));
            }
            Err(e) => {
                tracing::error!(error = %e, "snapshot not published; nodes keep the previous one")
            }
        }
    }
}

/// True when there is nothing to serve, or when the stored snapshot was compiled by an
/// older release: its `schema_version` is one the nodes of this release refuse, so it is
/// recompiled at start even if no configuration changed.
fn outdated(published: Option<&Published>) -> bool {
    published.is_none_or(|p| {
        serde_json::from_slice::<Value>(&p.body)
            .ok()
            .and_then(|v| v["schema_version"].as_str().map(str::to_owned))
            .as_deref()
            != Some(lgw_config::SNAPSHOT_SCHEMA_VERSION)
    })
}

async fn needs_compile(pool: &PgPool) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM config_versions WHERE snapshot_version IS NULL)
             OR NOT EXISTS (SELECT 1 FROM snapshots)",
    )
    .fetch_one(pool)
    .await?)
}

fn strip_nulls(v: &mut Value) {
    match v {
        Value::Object(m) => {
            m.retain(|_, x| !x.is_null());
            m.values_mut().for_each(strip_nulls);
        }
        Value::Array(a) => a.iter_mut().for_each(strip_nulls),
        _ => {}
    }
}

/// [`strip_nulls`] on a whole snapshot, except the definitions of the MCP servers: a `null`
/// there belongs to the server's schema, and an administrator approved it.
fn strip_snapshot_nulls(snapshot: &mut Value) {
    let Some(members) = snapshot.as_object_mut() else {
        return;
    };
    members.retain(|_, v| !v.is_null());
    for (name, v) in members {
        if name != "mcp_servers" {
            strip_nulls(v);
        }
    }
}

fn snapshot_caps(c: &AdminCaps, family: &str, default_context_window: Option<u32>) -> Capabilities {
    let e = c.effective(family, default_context_window);
    let b = |v: Option<bool>| v.unwrap_or(false);
    Capabilities {
        chat: b(e.chat),
        tools: b(e.tools),
        // Only when the administrator sets it: absent, nodes follow `tools` (snapshot 0.10).
        streaming_tools: c.streaming_tools,
        parallel_tool_calls: b(e.parallel_tool_calls),
        vision: b(e.vision),
        reasoning: b(e.reasoning),
        opaque_reasoning: b(e.opaque_reasoning),
        structured_output: b(e.structured_output),
        // Written only when true (snapshot 0.11): absent, nodes forward no field.
        logprobs: b(e.logprobs),
        prompt_caching: b(e.prompt_caching),
        supports_n: b(e.supports_n),
        supports_freeform_tools: b(e.supports_freeform_tools),
        embeddings: b(e.embeddings),
        documents: b(e.documents),
        max_output_tokens: e.max_output_tokens,
        context_window: e.context_window,
    }
}

/// The credential of provider or MCP server `id`, opened with the master key; `None`, with
/// the reason in the log, if it cannot travel in the snapshot. Its owner keeps
/// `has_credential`, so nodes refuse rather than call it without its key.
fn credential(vault: &Vault, context: &str, id: &str, sealed: &[u8]) -> Option<ProviderSecret> {
    let Ok(plain) = vault.open(context, sealed) else {
        tracing::error!(id, "credential does not decrypt: wrong GATEWAY_MASTER_KEY?");
        return None;
    };
    match String::from_utf8(plain) {
        Ok(c) if !c.is_empty() && c.chars().count() <= MAX_CREDENTIAL_CHARS => {
            Some(ProviderSecret { credential: c })
        }
        _ => {
            tracing::error!(
                id,
                "credential left out of the snapshot: empty, not UTF-8 or longer than {MAX_CREDENTIAL_CHARS} characters"
            );
            None
        }
    }
}

/// The keys of the active nodes that can read credentials, by node id. A node whose key
/// does not open is left out, with an error in the log.
async fn recipients(
    conn: &mut sqlx::PgConnection,
    vault: &Vault,
) -> anyhow::Result<Vec<(String, NodeKey)>> {
    let mut out = Vec::new();
    for r in sqlx::query(
        "SELECT id, secrets_key_enc FROM nodes
         WHERE revoked_at IS NULL AND secrets_key_enc IS NOT NULL",
    )
    .fetch_all(conn)
    .await?
    {
        let id: String = r.try_get("id")?;
        let sealed: Vec<u8> = r.try_get("secrets_key_enc")?;
        match vault
            .open(&node_key_context(&id), &sealed)
            .ok()
            .and_then(|k| <[u8; 32]>::try_from(k).ok())
        {
            Some(k) => out.push((id, NodeKey::from_bytes(k))),
            None => {
                tracing::error!(node = %id, "node key does not decrypt: the node cannot read credentials")
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// `secrets` for `recipients`: the previous one when it holds the same credentials for the
/// same nodes, else a new one. The content key changes only when credentials or recipients
/// change (ADR-0032), so compiling again without changes publishes nothing new.
fn seal_secrets(
    previous: Option<Jwe>,
    content: &SecretsContent,
    recipients: &[(String, NodeKey)],
) -> Option<Jwe> {
    if content.is_empty() || recipients.is_empty() {
        return None;
    }
    if let Some(prev) = previous {
        let same_nodes = prev.kids().eq(recipients.iter().map(|(id, _)| id.as_str()));
        let same_content = || {
            prev.open(&recipients[0].1)
                .is_ok_and(|o| o.content == *content)
        };
        if same_nodes && same_content() {
            return Some(prev);
        }
    }
    let keys: Vec<(&str, &NodeKey)> = recipients.iter().map(|(id, k)| (id.as_str(), k)).collect();
    Some(Jwe::seal(content, &keys))
}

/// The same content, whatever the version and the compile time.
fn same_content(a: &Value, b: &Value) -> bool {
    let strip = |v: &Value| {
        let mut v = v.clone();
        if let Some(m) = v.as_object_mut() {
            m.remove("version");
            m.remove("generated_at");
        }
        v
    };
    strip(a) == strip(b)
}

/// Builds, checks, signs and stores the next snapshot. The read runs in one
/// REPEATABLE READ transaction, so the configuration versions marked as included are
/// exactly those the snapshot was built from. With `only_if_changed`, a result equal to
/// the stored snapshot is dropped and `None` comes back.
async fn compile(state: &AppState, only_if_changed: bool) -> anyhow::Result<Option<Published>> {
    let mut tx = state.pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut *tx)
        .await?;
    let inst = sqlx::query(
        "SELECT signing_key_enc, snapshot_version, settings FROM installation FOR UPDATE",
    )
    .fetch_one(&mut *tx)
    .await?;
    let sealed: Vec<u8> = inst.try_get("signing_key_enc")?;
    let key_bytes: [u8; 32] = state
        .vault
        .open(SIGNING_KEY_CONTEXT, &sealed)
        .map_err(|_| anyhow::anyhow!("signing key does not decrypt: wrong GATEWAY_MASTER_KEY?"))?
        .try_into()
        .map_err(|_| anyhow::anyhow!("signing key has the wrong length"))?;
    let signing = SigningKey::from_bytes(&key_bytes);
    let version = inst.try_get::<i64, _>("snapshot_version")? + 1;
    let settings: InstallationSettings = serde_json::from_value(inst.try_get("settings")?)?;
    let schemas = ItemSchemas::new()?;

    // Providers of active organizations; a destination that the current egress rules no
    // longer allow is left out (the rules may have changed after the provider was saved).
    let mut providers_out = Vec::new();
    let mut credentials = SecretsContent::default();
    for r in sqlx::query(
        "SELECT p.* FROM providers p JOIN organizations o ON o.id = p.organization_id
         WHERE p.enabled AND o.status = 'active' ORDER BY p.id",
    )
    .fetch_all(&mut *tx)
    .await?
    {
        let id: String = r.try_get("id")?;
        let org: String = r.try_get("organization_id")?;
        let family: String = r.try_get("family")?;
        let base_url: Option<String> = r.try_get("base_url")?;
        if let Some(url) = &base_url
            && let Err(e) = egress::check(&settings, &org, url).await
        {
            tracing::warn!(provider = %id, reason = %e.detail, "provider left out of the snapshot by the egress rules");
            continue;
        }
        let self_hosted = providers::self_hosted(&family);
        let sealed: Option<Vec<u8>> = r.try_get("credential_enc")?;
        let extra_headers: std::collections::BTreeMap<String, String> = if self_hosted {
            serde_json::from_value(r.try_get("extra_headers")?)?
        } else {
            // Bifrost does not pass them on to the vendor.
            Default::default()
        };
        let item = Provider {
            id: id.clone(),
            organization_id: org,
            family: serde_json::from_value(Value::String(family))?,
            adapter: if self_hosted {
                AdapterKind::OpenaiCompatible
            } else {
                AdapterKind::Bifrost
            },
            // Vendor families go through Bifrost, which holds their endpoint and keys.
            base_url: if self_hosted { base_url } else { None },
            timeouts: serde_json::from_value(r.try_get("timeouts")?)?,
            extra_headers,
            has_credential: sealed.is_some(),
            on_premises: Some(r.try_get("on_premises")?),
        };
        if fits(&schemas.provider, "provider", &id, &item) {
            let context = providers::credential_context(&id);
            if let Some(c) = sealed.and_then(|s| credential(&state.vault, &context, &id, &s)) {
                credentials.providers.insert(id.clone(), c);
            }
            providers_out.push(item);
        }
    }
    let provider_ids: std::collections::HashSet<&str> =
        providers_out.iter().map(|p| p.id.as_str()).collect();

    let mut deployments_out = Vec::new();
    for r in sqlx::query(
        "SELECT d.*, p.family, p.default_context_window FROM deployments d
         JOIN providers p ON p.id = d.provider_id
         WHERE d.enabled ORDER BY d.id",
    )
    .fetch_all(&mut *tx)
    .await?
    {
        let provider_id: String = r.try_get("provider_id")?;
        if !provider_ids.contains(provider_id.as_str()) {
            continue;
        }
        let caps: AdminCaps = serde_json::from_value(r.try_get("capability_overrides")?)?;
        let server_default = r
            .try_get::<Option<i64>, _>("default_context_window")?
            .and_then(|n| u32::try_from(n).ok());
        let item = Deployment {
            id: r.try_get("id")?,
            organization_id: r.try_get("organization_id")?,
            provider_id,
            upstream_model: r.try_get("upstream_model")?,
            capabilities: snapshot_caps(&caps, &r.try_get::<String, _>("family")?, server_default),
            remote_execution: r.try_get("remote_execution")?,
        };
        if fits(&schemas.deployment, "deployment", &item.id.clone(), &item) {
            deployments_out.push(item);
        }
    }
    let deployment_ids: std::collections::HashSet<&str> =
        deployments_out.iter().map(|d| d.id.as_str()).collect();

    let mut models_out = Vec::new();
    let mut model_names: HashMap<String, String> = HashMap::new();
    for r in sqlx::query(
        "SELECT m.* FROM logical_models m JOIN organizations o ON o.id = m.organization_id
         WHERE o.status = 'active' ORDER BY m.id",
    )
    .fetch_all(&mut *tx)
    .await?
    {
        let id: String = r.try_get("id")?;
        let mut body: Value = r.try_get("body")?;
        body["name"] = Value::String(r.try_get("name")?);
        let m: ModelInput = serde_json::from_value(body)?;
        if !m.enabled {
            continue;
        }
        let targets: Vec<RouteTarget> = m
            .route
            .targets
            .iter()
            .filter(|t| deployment_ids.contains(t.deployment_id.as_str()))
            .map(|t| RouteTarget {
                deployment_id: t.deployment_id.clone(),
                priority: t.priority,
                weight: t.weight,
            })
            .collect();
        if targets.is_empty() {
            tracing::warn!(model = %id, "model left out of the snapshot: no usable target");
            continue;
        }
        let item = LogicalModel {
            name: m.name,
            organization_id: r.try_get("organization_id")?,
            display_name: m.display_name,
            description: m.description,
            allow_multiple_choices: m.allow_multiple_choices,
            max_n: Some(m.max_n),
            freeform_fallback: serde_json::from_value(Value::String(m.freeform_fallback))?,
            project_ids: (!m.project_ids.is_empty()).then_some(m.project_ids),
            route: Route {
                strategy: m.route.strategy,
                targets,
                fallback_on: serde_json::from_value(serde_json::to_value(&m.route.fallback_on)?)?,
                max_attempts: m.route.max_attempts,
            },
        };
        if fits(&schemas.model, "model", &id, &item) {
            model_names.insert(id.clone(), item.name.clone());
            models_out.push(item);
        }
    }

    let policies = crate::api::logging::AllPolicies::load(&mut tx)
        .await
        .map_err(|e| anyhow::anyhow!("logging policies: {}", e.detail))?;
    let mut keys_out = Vec::new();
    for r in sqlx::query(
        "SELECT k.* FROM api_keys k
         JOIN projects p ON p.id = k.project_id JOIN organizations o ON o.id = k.organization_id
         WHERE k.status IN ('active', 'expiring') AND (k.expires_at IS NULL OR k.expires_at > now())
           AND p.status = 'active' AND o.status = 'active' ORDER BY k.id",
    )
    .fetch_all(&mut *tx)
    .await?
    {
        let allowed: Option<Vec<String>> = r
            .try_get::<Option<Value>, _>("allowed_models")?
            .map(serde_json::from_value)
            .transpose()?;
        let status: String = r.try_get("status")?;
        let (key_id, org_id, project_id): (String, String, String) = (
            r.try_get("id")?,
            r.try_get("organization_id")?,
            r.try_get("project_id")?,
        );
        let logging = policies
            .for_key(&org_id, &project_id, &key_id)
            .to_snapshot();
        let item = ApiKey {
            id: r.try_get("id")?,
            hash: r.try_get("key_hash")?,
            organization_id: r.try_get("organization_id")?,
            project_id: r.try_get("project_id")?,
            status: if status == "expiring" {
                KeyStatus::Expiring
            } else {
                KeyStatus::Active
            },
            expires_at: r
                .try_get::<Option<OffsetDateTime>, _>("expires_at")?
                .map(ts),
            // Ids become names; a model that is gone or left out allows nothing (fail
            // closed), while an empty list in the Admin API means every model.
            allowed_models: allowed.map(|ids| {
                ids.iter()
                    .filter_map(|i| model_names.get(i).cloned())
                    .collect()
            }),
            logging: Some(logging),
            user_id: None,
        };
        if fits(&schemas.key, "key", &item.id.clone(), &item) {
            keys_out.push(item);
        }
    }

    // Prices: for each deployment, the entry in force now and every later one, so that a
    // list with a future `effective_from` applies without a new snapshot.
    let now = OffsetDateTime::now_utc();
    let mut prices_out: Vec<Price> = Vec::new();
    let mut current_seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for r in sqlx::query(
        "SELECT l.* FROM price_lists l JOIN organizations o ON o.id = l.organization_id
         WHERE o.status = 'active' ORDER BY l.effective_from DESC, l.id DESC",
    )
    .fetch_all(&mut *tx)
    .await?
    {
        let list_id: String = r.try_get("id")?;
        let org: String = r.try_get("organization_id")?;
        let from: OffsetDateTime = r.try_get("effective_from")?;
        let entries: Vec<PriceEntry> = serde_json::from_value(r.try_get("entries")?)?;
        for e in entries {
            if !deployment_ids.contains(e.deployment_id.as_str()) {
                continue;
            }
            // Newest first: once the entry in force is taken, older ones never apply.
            if current_seen.contains(&e.deployment_id) {
                continue;
            }
            if from <= now {
                current_seen.insert(e.deployment_id.clone());
            }
            let item = Price {
                deployment_id: e.deployment_id,
                organization_id: org.clone(),
                price_list_id: list_id.clone(),
                currency: e.currency,
                effective_from: ts(from),
                input_per_mtok: e.input_per_mtok,
                cached_input_per_mtok: e.cached_input_per_mtok,
                cache_write_per_mtok: e.cache_write_per_mtok,
                output_per_mtok: e.output_per_mtok,
                per_request: e.per_request,
            };
            if fits(&schemas.price, "price", &list_id, &item) {
                prices_out.push(item);
            }
        }
    }
    prices_out.sort_by(|a, b| {
        (&a.deployment_id, &a.effective_from).cmp(&(&b.deployment_id, &b.effective_from))
    });

    // Limits: only levels whose organization is active and whose key is not revoked; a
    // key or project left out of the snapshot has nothing to limit anyway.
    let limits_out = crate::api::limits::for_snapshot(&mut tx)
        .await
        .map_err(|e| anyhow::anyhow!("limits: {}", e.detail))?
        .into_iter()
        .filter(|l| fits(&schemas.limit, "limits", &l.id, l))
        .collect::<Vec<_>>();

    let guardrails_out = crate::api::guardrails::for_snapshot(&mut tx)
        .await
        .map_err(|e| anyhow::anyhow!("guardrails: {}", e.detail))?
        .into_iter()
        .filter(|g| fits(&schemas.guardrails, "guardrails", &g.id, g))
        .collect::<Vec<_>>();

    let mut mcp_out = Vec::new();
    for (server, sealed) in mcp_catalog::for_snapshot(&mut tx).await? {
        let id = server.id.clone();
        if let Err(e) = egress::check(&settings, &server.organization_id, &server.url).await {
            tracing::warn!(server = %id, reason = %e.detail, "MCP server left out of the snapshot by the egress rules");
            continue;
        }
        let item = serde_json::to_value(&server)?;
        if matches_schema(&schemas.mcp_server, "mcp_server", &id, &item) {
            let context = mcp_servers::credential_context(&id);
            if let Some(c) = sealed.and_then(|s| credential(&state.vault, &context, &id, &s)) {
                credentials.mcp_servers.insert(id, c);
            }
            mcp_out.push(server);
        }
    }

    let bifrost = providers_out
        .iter()
        .any(|p| p.adapter == AdapterKind::Bifrost);
    let stored: Option<Value> =
        sqlx::query_scalar::<_, Vec<u8>>("SELECT body FROM snapshots WHERE version = $1")
            .bind(version - 1)
            .fetch_optional(&mut *tx)
            .await?
            .and_then(|b| serde_json::from_slice(&b).ok());
    let previous_secrets = stored
        .as_ref()
        .and_then(|s| serde_json::from_value::<Jwe>(s.get("secrets")?.clone()).ok());
    let recipients = recipients(&mut tx, &state.vault).await?;
    let doc = SnapshotDocument {
        schema_version: lgw_config::SNAPSHOT_SCHEMA_VERSION.into(),
        version: u64::try_from(version)?,
        generated_at: ts(OffsetDateTime::now_utc()),
        sidecars: Sidecars {
            bifrost: bifrost.then(|| SidecarAddress {
                base_url: state.bifrost_url.clone(),
            }),
        },
        installation: Installation {
            node_max_disconnected_seconds: settings.node_max_disconnected_seconds,
            chat: chat_settings(&mut tx, &state.public_url).await?,
            // Always present, even empty: the nodes check every connection to a
            // self-hosted provider (ADR-0038). The notes stay in the control plane.
            egress_allowlist: Some(
                settings
                    .egress_allowlist
                    .iter()
                    .map(|e| EgressRule {
                        cidr_or_host: e.cidr_or_host.clone(),
                        ports: e.ports.clone(),
                        organization_ids: e.organization_ids.clone(),
                    })
                    .collect(),
            ),
        },
        secrets: seal_secrets(previous_secrets, &credentials, &recipients),
        providers: providers_out,
        deployments: deployments_out,
        models: models_out,
        keys: keys_out,
        projects: projects(&mut tx, &policies).await?,
        prices: prices_out,
        limits: limits_out,
        policies: access_policies(&mut tx).await?,
        guardrails: guardrails_out,
        mcp_servers: mcp_out,
        organizations: organizations(&mut tx).await?,
    };
    // The node refuses a snapshot whose policies do not compile: check here first.
    lgw_policy::Engine::build(&doc.policies)?;
    let mut value = serde_json::to_value(&doc)?;
    strip_snapshot_nulls(&mut value);
    if only_if_changed && stored.is_some_and(|s| same_content(&s, &value)) {
        return Ok(None);
    }
    let body = serde_json::to_vec(&value)?;
    // The same checks a node runs: schema and references.
    Snapshot::from_json(&body).map_err(|e| anyhow::anyhow!("compiled snapshot is invalid: {e}"))?;
    let signature = lgw_config::signing::sign(&signing, &body);
    let etag = lgw_config::signing::etag(&body);

    sqlx::query("INSERT INTO snapshots (version, body, hash, signature) VALUES ($1, $2, $3, $4)")
        .bind(version)
        .bind(&body)
        .bind(etag.trim_matches('"'))
        .bind(&signature)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE installation SET snapshot_version = $1")
        .bind(version)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE config_versions SET snapshot_version = $1 WHERE snapshot_version IS NULL")
        .bind(version)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM snapshots WHERE version < $1")
        .bind(version - KEEP)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some(Published {
        version,
        body: Bytes::from(body),
        etag,
        signature,
    }))
}

/// Settings of the active organizations that the nodes apply. Saving an organization
/// already recompiles the snapshot, so a changed switch reaches the nodes like any change.
async fn organizations(
    conn: &mut sqlx::PgConnection,
) -> anyhow::Result<Vec<lgw_config::Organization>> {
    let mut out = Vec::new();
    for r in
        sqlx::query("SELECT id, settings FROM organizations WHERE status = 'active' ORDER BY id")
            .fetch_all(conn)
            .await?
    {
        let settings: crate::api::orgs::OrgSettings =
            serde_json::from_value(r.try_get("settings")?)?;
        out.push(lgw_config::Organization {
            id: r.try_get("id")?,
            disclose_deployment_header: settings.disclose_deployment_header,
            chat_enabled: settings.chat_enabled,
        });
    }
    Ok(out)
}

/// What the nodes need to accept console chat tokens (ADR-0036): issuer, console origin
/// and public key. `None` without a key or with a public URL that has no origin.
async fn chat_settings(
    conn: &mut sqlx::PgConnection,
    public_url: &str,
) -> anyhow::Result<Option<lgw_config::ChatSettings>> {
    let Some(key) = crate::api::chat::public_key(conn).await? else {
        return Ok(None);
    };
    let Some(console_origin) = crate::api::chat::console_origin(public_url) else {
        tracing::warn!(
            public_url,
            "no console origin in GATEWAY_PUBLIC_URL: the console chat is off"
        );
        return Ok(None);
    };
    Ok(Some(lgw_config::ChatSettings {
        issuer: crate::api::chat::issuer(public_url),
        console_origin,
        token_keys: vec![key],
    }))
}

/// Active projects of the active organizations, with their effective payload logging
/// policy: what a node applies to the requests of the console chat.
async fn projects(
    conn: &mut sqlx::PgConnection,
    policies: &crate::api::logging::AllPolicies,
) -> anyhow::Result<Vec<lgw_config::Project>> {
    let rows = sqlx::query(
        "SELECT p.id, p.organization_id FROM projects p
         JOIN organizations o ON o.id = p.organization_id
         WHERE p.status = 'active' AND o.status = 'active' ORDER BY p.id",
    )
    .fetch_all(conn)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let (id, organization_id): (String, String) =
            (r.try_get("id")?, r.try_get("organization_id")?);
        out.push(lgw_config::Project {
            logging: policies.for_project(&organization_id, &id).to_snapshot(),
            id,
            organization_id,
        });
    }
    Ok(out)
}

/// Enabled access policies of the active organizations (ADR-0026). One that no longer
/// compiles (a newer schema dropped something it uses) stays out, with a warning, rather
/// than block every other change.
async fn access_policies(conn: &mut sqlx::PgConnection) -> anyhow::Result<Vec<lgw_config::Policy>> {
    let mut out = Vec::new();
    for r in sqlx::query(
        "SELECT a.id, a.organization_id, a.name, a.source FROM access_policies a
         JOIN organizations o ON o.id = a.organization_id
         WHERE a.enabled AND o.status = 'active' ORDER BY a.id",
    )
    .fetch_all(conn)
    .await?
    {
        let p = lgw_config::Policy {
            id: r.try_get("id")?,
            organization_id: r.try_get("organization_id")?,
            name: Some(r.try_get("name")?),
            source: r.try_get("source")?,
        };
        if let Err(d) = lgw_policy::compile(&p.id, &p.source) {
            tracing::warn!(policy = %p.id, problems = ?d, "access policy left out of the snapshot: it does not compile");
            continue;
        }
        out.push(p);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn published(body: &str) -> Published {
        Published {
            version: 1,
            body: Bytes::from(body.to_owned()),
            etag: String::new(),
            signature: String::new(),
        }
    }

    #[test]
    fn only_version_and_compile_time_do_not_count_as_a_change() {
        let stored = serde_json::json!({"version": 7, "generated_at": "2026-12-14T10:00:00Z",
            "deployments": [{"id": "dep_1", "capabilities": {"chat": true, "tools": false}}]});
        let mut again = stored.clone();
        again["version"] = 8.into();
        again["generated_at"] = "2026-12-15T09:00:00Z".into();
        assert!(same_content(&stored, &again));
        // A new release with other defaults compiles the same configuration differently.
        again["deployments"][0]["capabilities"]["tools"] = true.into();
        assert!(!same_content(&stored, &again));
    }

    #[test]
    fn secrets_change_only_with_the_credentials_or_the_recipients() {
        let content = |c: &str| SecretsContent {
            providers: [(
                "prv_openai0001".to_string(),
                ProviderSecret {
                    credential: c.into(),
                },
            )]
            .into(),
            ..Default::default()
        };
        let nodes = |ids: &[&str]| -> Vec<(String, NodeKey)> {
            ids.iter()
                .map(|id| (id.to_string(), NodeKey::from_token(id)))
                .collect()
        };
        let one = nodes(&["node_a0000001"]);
        let first = seal_secrets(None, &content("k1"), &one).unwrap();
        // Compiling again without changes keeps the same JWE, so no new snapshot.
        assert_eq!(
            seal_secrets(Some(first.clone()), &content("k1"), &one),
            Some(first.clone())
        );
        assert_ne!(
            seal_secrets(Some(first.clone()), &content("k2"), &one),
            Some(first.clone())
        );
        let two = nodes(&["node_a0000001", "node_b0000001"]);
        let second = seal_secrets(Some(first.clone()), &content("k1"), &two).unwrap();
        assert_ne!(second, first);
        assert_eq!(
            second.kids().collect::<Vec<_>>(),
            ["node_a0000001", "node_b0000001"]
        );
        // No credential, or no node to read them: no secrets.
        assert_eq!(
            seal_secrets(Some(first), &SecretsContent::default(), &one),
            None
        );
        assert_eq!(seal_secrets(None, &content("k1"), &[]), None);
    }

    #[test]
    fn a_snapshot_of_an_older_schema_is_recompiled_at_start() {
        let current = format!(
            r#"{{"schema_version":"{}"}}"#,
            lgw_config::SNAPSHOT_SCHEMA_VERSION
        );
        assert!(!outdated(Some(&published(&current))));
        assert!(outdated(Some(&published(r#"{"schema_version":"0.3.0"}"#))));
        assert!(outdated(Some(&published("not json"))));
        assert!(outdated(None));
    }
}
