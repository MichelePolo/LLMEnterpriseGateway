//! The content of a configuration version (ADR-0066): the configuration of an organization
//! without secrets, keys and members, as `spec/schemas/configuration/0.1` describes it, and
//! how two of these documents differ.

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};

use crate::api::models::ModelInput;
use crate::api::orgs::OrgSettings;
use crate::api::providers::Timeouts;
use crate::error::{ApiError, ApiResult};

const SCHEMA_VERSION: &str = "0.1.0";

/// The sections of `resources`, in the order differences are listed, each with the resource
/// type that audit events and version summaries use.
pub const SECTIONS: [(&str, &str); 11] = [
    ("projects", "project"),
    ("providers", "provider"),
    ("deployments", "deployment"),
    ("models", "logical_model"),
    ("policies", "access_policy"),
    ("limits", "limits"),
    ("logging_policies", "logging_policy"),
    ("guardrails", "guardrails"),
    ("price_lists", "price_list"),
    ("identity_providers", "identity_provider"),
    ("mcp_servers", "mcp_server"),
];

/// The whole document in one statement, so that it is one state of the database. A new
/// configuration table or column belongs here, in the schema and in the rollback: the test
/// `every_configuration_column_is_in_the_document_or_left_out_on_purpose` says so.
const DOCUMENT: &str = r#"
SELECT jsonb_strip_nulls(jsonb_build_object(
  'organization', jsonb_build_object(
    'id', o.id, 'name', o.name, 'slug', o.slug, 'status', o.status,
    'allowed_email_domains', o.allowed_email_domains, 'settings', o.settings),
  'resources', jsonb_build_object(
    'projects', (SELECT coalesce(jsonb_object_agg(id, jsonb_build_object(
        'name', name, 'slug', slug, 'description', description, 'status', status)), '{}')
      FROM projects WHERE organization_id = o.id),
    'providers', (SELECT coalesce(jsonb_object_agg(id, jsonb_build_object(
        'name', name, 'family', family, 'base_url', base_url, 'on_premises', on_premises,
        'has_credential', credential_enc IS NOT NULL, 'extra_headers', extra_headers,
        'default_context_window', default_context_window, 'timeouts', timeouts,
        'enabled', enabled)), '{}')
      FROM providers WHERE organization_id = o.id),
    'deployments', (SELECT coalesce(jsonb_object_agg(id, jsonb_build_object(
        'provider_id', provider_id, 'name', name, 'upstream_model', upstream_model,
        'capabilities', capability_overrides, 'remote_execution', remote_execution,
        'enabled', enabled)), '{}')
      FROM deployments WHERE organization_id = o.id),
    'models', (SELECT coalesce(jsonb_object_agg(id, body || jsonb_build_object('name', name)), '{}')
      FROM logical_models WHERE organization_id = o.id),
    'policies', (SELECT coalesce(jsonb_object_agg(id, jsonb_build_object(
        'name', name, 'description', description, 'language', language, 'source', source,
        'enabled', enabled)), '{}')
      FROM access_policies WHERE organization_id = o.id),
    'limits', (SELECT coalesce(jsonb_object_agg(target_id, jsonb_build_object(
        'level', level, 'budget', budget, 'rate_limits', rate_limits)), '{}')
      FROM limit_sets WHERE organization_id = o.id AND level <> 'key'
        AND (budget IS NOT NULL OR rate_limits <> '[]')),
    'logging_policies', (SELECT coalesce(jsonb_object_agg(target_id,
        policy || jsonb_build_object('level', level)), '{}')
      FROM logging_policies WHERE organization_id = o.id AND level <> 'key' AND policy <> '{}'),
    'guardrails', (SELECT coalesce(jsonb_object_agg(target_id, jsonb_build_object(
        'level', level, 'rules', rules)), '{}')
      FROM guardrail_sets WHERE organization_id = o.id AND level <> 'key' AND rules <> '[]'),
    'price_lists', (SELECT coalesce(jsonb_object_agg(id, jsonb_build_object(
        'name', name, 'currency', currency, 'entries', entries,
        'effective_from', rtrim(rtrim(to_char(effective_from AT TIME ZONE 'UTC',
            'YYYY-MM-DD"T"HH24:MI:SS.US'), '0'), '.') || 'Z')), '{}')
      FROM price_lists WHERE organization_id = o.id),
    'identity_providers', (SELECT coalesce(jsonb_object_agg(id, jsonb_build_object(
        'kind', kind, 'display_name', display_name, 'issuer', issuer, 'client_id', client_id,
        'has_credential', true, 'scopes', scopes,
        'allowed_email_domains', allowed_email_domains,
        'group_role_mappings', group_role_mappings, 'enabled', enabled)), '{}')
      FROM identity_providers WHERE organization_id = o.id),
    'mcp_servers', (SELECT coalesce(jsonb_object_agg(id, jsonb_build_object(
        'name', name, 'url', url, 'credential_header', credential_header,
        'on_premises', on_premises, 'has_credential', credential_enc IS NOT NULL,
        'all_projects', all_projects, 'project_ids', project_ids, 'elicitation', elicitation,
        'timeout_ms', timeout_ms, 'enabled', enabled,
        'approved', (SELECT coalesce(jsonb_object_agg(kind, digests), '{}') FROM (
            SELECT kind, jsonb_object_agg(key, approved_digest) AS digests FROM mcp_elements
            WHERE server_id = mcp_servers.id AND approved IS NOT NULL GROUP BY kind) k)
          || CASE WHEN instructions_approved IS NULL THEN '{}' ELSE jsonb_build_object(
            'instructions', 'sha256:' || encode(sha256(convert_to(instructions_approved, 'UTF8')), 'hex')) END
        )), '{}')
      FROM mcp_servers WHERE organization_id = o.id))))
FROM organizations o WHERE o.id = $1"#;

/// The configuration of an organization as the tables have it now.
pub async fn build(conn: &mut PgConnection, org_id: &str) -> ApiResult<Value> {
    let found: Option<Value> = sqlx::query_scalar(DOCUMENT)
        .bind(org_id)
        .fetch_optional(conn)
        .await?;
    let mut doc = found.ok_or_else(ApiError::not_found)?;
    doc["schema_version"] = json!(SCHEMA_VERSION);
    normalize(&mut doc);
    Ok(doc)
}

/// Writes the values that the rows leave out because they are the default. Without this, a
/// setting added by a new release would look like a change of every resource that has it.
fn normalize(doc: &mut Value) {
    fn filled<T: serde::de::DeserializeOwned + serde::Serialize>(v: &mut Value) {
        if let Ok(typed) = serde_json::from_value::<T>(v.clone())
            && let Ok(full) = serde_json::to_value(typed)
        {
            *v = full;
        }
    }
    filled::<OrgSettings>(&mut doc["organization"]["settings"]);
    for provider in section_mut(doc, "providers") {
        filled::<Timeouts>(&mut provider["timeouts"]);
    }
    for model in section_mut(doc, "models") {
        filled::<ModelInput>(model);
    }
    doc.sort_all_objects();
}

fn section_mut<'d>(doc: &'d mut Value, name: &str) -> impl Iterator<Item = &'d mut Value> {
    doc.get_mut("resources")
        .and_then(|r| r.get_mut(name))
        .and_then(Value::as_object_mut)
        .into_iter()
        .flat_map(|s| s.values_mut())
}

/// The resources of one section, by id.
pub fn section<'d>(doc: &'d Value, name: &str) -> impl Iterator<Item = (&'d String, &'d Value)> {
    doc["resources"][name].as_object().into_iter().flatten()
}

/// Keeps the configuration as it is now as the content of `version`. The caller holds the row
/// of the organization and has made every write of the version.
pub async fn save(conn: &mut PgConnection, org_id: &str, version: i64) -> ApiResult<()> {
    let doc = build(&mut *conn, org_id).await?;
    let digest = format!("sha256:{}", hex::encode(Sha256::digest(doc.to_string())));
    sqlx::query(
        "INSERT INTO config_documents (organization_id, digest, body) VALUES ($1, $2, $3)
         ON CONFLICT DO NOTHING",
    )
    .bind(org_id)
    .bind(&digest)
    .bind(&doc)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE config_versions SET document_digest = $3
         WHERE organization_id = $1 AND version = $2",
    )
    .bind(org_id)
    .bind(version)
    .bind(&digest)
    .execute(conn)
    .await?;
    Ok(())
}

/// The content of a version: `404` if there is no such version, `409` if it has none.
pub async fn load(conn: &mut PgConnection, org_id: &str, version: i64) -> ApiResult<Value> {
    let row: Option<Option<Value>> = sqlx::query_scalar(
        "SELECT d.body FROM config_versions v
         LEFT JOIN config_documents d
           ON d.organization_id = v.organization_id AND d.digest = v.document_digest
         WHERE v.organization_id = $1 AND v.version = $2",
    )
    .bind(org_id)
    .bind(version)
    .fetch_optional(conn)
    .await?;
    let mut doc = row.ok_or_else(ApiError::not_found)?.ok_or_else(|| {
        ApiError::conflict(
            "version_without_content",
            format!("Version {version} was created before the content of versions was kept."),
        )
    })?;
    normalize(&mut doc);
    Ok(doc)
}

/// At startup: the current version of every organization gets its content if it has none, so
/// that the state found by the first release that keeps it can be gone back to.
pub async fn ensure_current(pool: &PgPool) -> ApiResult<()> {
    let missing: Vec<String> = sqlx::query_scalar(
        "SELECT o.id FROM organizations o JOIN config_versions v
           ON v.organization_id = o.id AND v.version = o.config_version
         WHERE v.document_digest IS NULL ORDER BY o.id",
    )
    .fetch_all(pool)
    .await?;
    for org_id in missing {
        let mut tx = pool.begin().await?;
        let version: i64 =
            sqlx::query_scalar("SELECT config_version FROM organizations WHERE id = $1 FOR UPDATE")
                .bind(&org_id)
                .fetch_one(&mut *tx)
                .await?;
        save(&mut tx, &org_id, version).await?;
        tx.commit().await?;
        tracing::info!(org_id, version, "content of the current version kept");
    }
    Ok(())
}

// ------------------------------------------------------------- differences

/// One field of a resource, as `ConfigFieldChange` of the Admin API: `None` when the field is
/// not there.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldChange {
    pub field: String,
    pub before: Option<Value>,
    pub after: Option<Value>,
}

impl FieldChange {
    pub fn to_json(&self) -> Value {
        json!({"field": self.field, "before": self.before, "after": self.after})
    }
}

/// One resource, as `ConfigChange` of the Admin API.
#[derive(Debug, Clone)]
pub struct ResourceChange {
    pub action: &'static str,
    pub resource_type: &'static str,
    pub id: String,
    pub name: Option<String>,
    pub fields: Vec<FieldChange>,
    /// Where the resource is in the document.
    path: String,
    /// The whole resource when it is new.
    created: Option<Value>,
}

impl ResourceChange {
    pub fn to_json(&self) -> Value {
        let fields: Vec<Value> = self.fields.iter().map(FieldChange::to_json).collect();
        json!({
            "action": self.action,
            "resource_type": self.resource_type,
            "resource_id": self.id,
            "name": self.name,
            "fields": fields,
        })
    }

    /// The entry of this resource in the summary of a version.
    pub fn summary(&self) -> Value {
        json!({
            "action": self.action,
            "resource_type": self.resource_type,
            "resource_id": self.id,
        })
    }
}

fn escaped(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

/// The fields that differ between two values: inside objects, while a list changes as a
/// whole.
pub fn fields(before: &Value, after: &Value) -> Vec<FieldChange> {
    fn walk(
        at: &str,
        before: &Map<String, Value>,
        after: &Map<String, Value>,
        out: &mut Vec<FieldChange>,
    ) {
        let mut keys: Vec<&String> = before.keys().chain(after.keys()).collect();
        keys.sort();
        keys.dedup();
        for key in keys {
            let field = format!("{at}/{}", escaped(key));
            match (before.get(key), after.get(key)) {
                (b, a) if b == a => {}
                (Some(Value::Object(b)), Some(Value::Object(a))) => walk(&field, b, a, out),
                (b, a) => out.push(FieldChange {
                    field,
                    before: b.cloned(),
                    after: a.cloned(),
                }),
            }
        }
    }
    let empty = Map::new();
    let mut out = Vec::new();
    walk(
        "",
        before.as_object().unwrap_or(&empty),
        after.as_object().unwrap_or(&empty),
        &mut out,
    );
    out
}

/// [`fields`] as the `changes` of an audit event.
pub fn field_changes(before: &Value, after: &Value) -> Vec<Value> {
    let changed = fields(before, after);
    changed.iter().map(FieldChange::to_json).collect()
}

/// What turns `before` into `after`, one entry per resource.
pub fn diff(before: &Value, after: &Value) -> Vec<ResourceChange> {
    let mut out = Vec::new();
    let organization = fields(&before["organization"], &after["organization"]);
    let text = |v: &Value| v.as_str().map(str::to_string);
    if !organization.is_empty() {
        out.push(ResourceChange {
            action: "updated",
            resource_type: "organization",
            id: text(&after["organization"]["id"]).unwrap_or_default(),
            name: text(&after["organization"]["name"]),
            fields: organization,
            path: "/organization".into(),
            created: None,
        });
    }
    for (section, resource_type) in SECTIONS {
        let (b, a) = (&before["resources"][section], &after["resources"][section]);
        let mut ids: Vec<&String> = [b, a]
            .into_iter()
            .filter_map(Value::as_object)
            .flat_map(Map::keys)
            .collect();
        ids.sort();
        ids.dedup();
        for id in ids {
            let (old, new) = (b.get(id), a.get(id));
            if old == new {
                continue;
            }
            out.push(ResourceChange {
                action: match (old, new) {
                    (None, _) => "created",
                    (_, None) => "deleted",
                    _ => "updated",
                },
                resource_type,
                id: id.clone(),
                name: name_of(after, section, id).or_else(|| name_of(before, section, id)),
                fields: fields(old.unwrap_or(&Value::Null), new.unwrap_or(&Value::Null)),
                path: format!("/resources/{section}/{}", escaped(id)),
                created: new.filter(|_| old.is_none()).cloned(),
            });
        }
    }
    out
}

/// The name of a resource, or of the level a setting is on.
pub fn name_of(doc: &Value, section: &str, id: &str) -> Option<String> {
    let named = match section {
        "limits" | "logging_policies" | "guardrails" => {
            if doc["organization"]["id"] == id {
                &doc["organization"]
            } else {
                &doc["resources"]["projects"][id]
            }
        }
        "identity_providers" => {
            return doc["resources"][section][id]["display_name"]
                .as_str()
                .map(str::to_string);
        }
        _ => &doc["resources"][section][id],
    };
    named["name"].as_str().map(str::to_string)
}

/// The same changes as a JSON Patch (RFC 6902) on the document.
pub fn json_patch(changes: &[ResourceChange]) -> Vec<Value> {
    let mut out = Vec::new();
    for c in changes {
        match (&c.created, c.action) {
            (Some(new), _) => out.push(json!({"op": "add", "path": c.path, "value": new})),
            (None, "deleted") => out.push(json!({"op": "remove", "path": c.path})),
            _ => out.extend(c.fields.iter().map(|f| {
                let path = format!("{}{}", c.path, f.field);
                match (&f.before, &f.after) {
                    (_, None) => json!({"op": "remove", "path": path}),
                    (None, Some(v)) => json!({"op": "add", "path": path, "value": v}),
                    (Some(_), Some(v)) => json!({"op": "replace", "path": path, "value": v}),
                }
            })),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn differences_follow_the_vectors_of_the_specification() {
        let vectors: Value = serde_json::from_str(include_str!(
            "../../../spec/fixtures/configuration/0.1/diff-vectors.json"
        ))
        .unwrap();
        let cases = vectors["cases"].as_array().unwrap();
        assert!(!cases.is_empty());
        for case in cases {
            let changes = diff(&case["from"], &case["to"]);
            let told: Vec<Value> = changes.iter().map(ResourceChange::to_json).collect();
            assert_eq!(json!(told), case["changes"], "{}", case["name"]);
            assert_eq!(
                json!(json_patch(&changes)),
                case["patch"],
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn a_default_that_a_row_leaves_out_is_not_a_change() {
        let mut old = json!({"organization": {"id": "org_1", "settings": {}}, "resources": {
            "models": {"mdl_1": {"name": "m", "route": {"strategy": "priority",
                "targets": [{"deployment_id": "dep_1"}]}}}}});
        let mut new = json!({"organization": {"id": "org_1", "settings": {"currency": "USD"}},
            "resources": {"models": {"mdl_1": {"name": "m", "max_n": 4, "enabled": true,
                "route": {"strategy": "priority", "max_attempts": 3,
                    "targets": [{"deployment_id": "dep_1", "priority": 0, "weight": 1}]}}}}});
        normalize(&mut old);
        normalize(&mut new);
        assert!(diff(&old, &new).is_empty(), "{:?}", diff(&old, &new));
    }
}
