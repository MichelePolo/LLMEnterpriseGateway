//! Reading the catalog of an MCP server (ADR-0064): when an administrator asks and once a
//! day. A connected node reads it with its own network and DNS, on the road of the
//! connection tests ([`crate::provider_tests`]); without one the control plane does.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use lgw_config::secrets::NodeKey;
use lgw_mcp_client::read::ErrorCode;
use lgw_mcp_client::{Outcome, ReadRequest};
use serde_json::{Value, json};
use sqlx::Row;
use sqlx::postgres::PgRow;
use time::OffsetDateTime;

use crate::api::installation::load_settings;
use crate::api::mcp_catalog::record_reading;
use crate::api::mcp_servers::{credential_context, fetch};
use crate::audit::{self, Change, Event};
use crate::auth::Principal;
use crate::distribution::authenticate_node;
use crate::error::{ApiError, ApiResult};
use crate::provider_tests::{Handed, Kind, NO_ANSWER, NOT_TAKEN, hand_to_a_node};
use crate::state::AppState;

/// Largest result a node may hand back.
pub const MAX_RESULT: usize = 5 << 20;
/// How often the control plane looks for servers to read again.
const LOOK: Duration = Duration::from_secs(600);

/// What the call depends on: a reading of anything else is not the catalog of this server.
#[derive(PartialEq)]
struct Destination {
    url: String,
    header: Option<String>,
    sealed: Option<Vec<u8>>,
}

impl Destination {
    fn of(row: &PgRow) -> ApiResult<Self> {
        Ok(Self {
            url: row.try_get("url")?,
            header: row.try_get("credential_header")?,
            sealed: row.try_get("credential_enc")?,
        })
    }
}

/// Reads the catalog of a server now and stores it, a failure included. `who` is nobody for
/// the daily reading; `node_id` asks for one node.
pub(crate) async fn read(
    state: &AppState,
    who: Option<&Principal>,
    org_id: &str,
    server_id: &str,
    node_id: Option<&str>,
) -> ApiResult<()> {
    // The connection goes back to the pool before the outbound call.
    let destination = {
        let mut conn = state.pool.acquire().await?;
        Destination::of(&fetch(&mut conn, org_id, server_id, false).await?)?
    };
    let credential = match &destination.sealed {
        Some(sealed) => {
            let opened = state.vault.open(&credential_context(server_id), sealed);
            let opened = opened.map_err(|_| ApiError::internal())?;
            Some(String::from_utf8(opened).map_err(|_| ApiError::internal())?)
        }
        None => None,
    };
    let settings = load_settings(state).await?;
    let request = ReadRequest {
        organization_id: org_id.to_string(),
        server_id: server_id.to_string(),
        url: destination.url.clone(),
        // A header without its credential has nothing to carry.
        credential_header: destination.header.clone().filter(|_| credential.is_some()),
        credential,
        egress_allowlist: settings.rules_for(org_id),
    };
    let (outcome, read_from) = run(state, &request, node_id).await?;

    let mut tx = state.pool.begin().await?;
    let row = fetch(&mut tx, org_id, server_id, true).await?;
    if Destination::of(&row)? != destination {
        return Err(ApiError::conflict(
            "mcp_server_changed",
            "The address or the credential of the server changed during the reading: read it again.",
        ));
    }
    let now = OffsetDateTime::now_utc();
    let changed = record_reading(&mut tx, server_id, &outcome, read_from, now).await?;
    sqlx::query("UPDATE mcp_servers SET read_due_at = now() + interval '1 day' WHERE id = $1")
        .bind(server_id)
        .execute(&mut *tx)
        .await?;
    if changed {
        // The nodes have to know which protocol to speak.
        let actor = match who {
            Some(who) => who.actor(),
            None => json!({"type": "system", "id": null, "email": null}),
        };
        audit::config_change_as(
            &mut tx,
            &actor,
            who,
            None,
            Change::Updated,
            Event::new("mcp_server.protocol_changed", "mcp_server")
                .resource(server_id)
                .org(org_id)
                .details(&json!({"protocol": outcome["protocol"]})),
        )
        .await?;
    }
    tx.commit().await?;
    if changed {
        state.config_changed();
    }
    Ok(())
}

/// The `McpReadOutcome` and the `tested_from` of a reading.
async fn run(
    state: &AppState,
    request: &ReadRequest,
    node_id: Option<&str>,
) -> ApiResult<(Value, &'static str)> {
    let seal = |id: &str, key: &NodeKey| request.seal(id, key);
    let late = |message| json!(Outcome::failed(ErrorCode::Timeout, message));
    match hand_to_a_node(state, Kind::McpRead, node_id, seal).await? {
        Handed::Answered(_, outcome) => Ok((outcome.unwrap_or_else(|| late(NO_ANSWER)), "node")),
        Handed::NotTaken(_) if node_id.is_some() => Ok((late(NOT_TAKEN), "node")),
        Handed::NotTaken(node) => {
            tracing::warn!(node = %node.id, "node did not take the reading of an MCP catalog within 5 seconds: the control plane does it");
            Ok((json!(request.run().await), "control_plane"))
        }
        Handed::NoNode => Ok((json!(request.run().await), "control_plane")),
    }
}

/// `POST /distribution/v1/mcp-reads/{read_id}/result`: the catalog this node read. `404`
/// when nobody waits for it any more, or it was handed to another node.
pub async fn post_result(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(read_id): Path<String>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let node_id = authenticate_node(&state, &headers).await?;
    // The error never quotes the body, which carries what the server wrote.
    let invalid = |pointer: &str| {
        ApiError::unprocessable(
            "invalid_result",
            "The result does not follow McpReadOutcome.",
        )
        .field(pointer, "outside the schema or its limits")
    };
    let outcome: Outcome = serde_json::from_slice(&body).map_err(|_| invalid(""))?;
    outcome.check().map_err(invalid)?;
    let outcome = json!(outcome);
    if state
        .tests
        .deliver(&node_id, &read_id, Kind::McpRead, outcome)
    {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found())
    }
}

/// Reads again, one at a time, the servers nobody read for a day. Returns how many.
pub async fn read_due(state: &AppState) -> ApiResult<usize> {
    let mut count = 0;
    loop {
        let due: Option<(String, String)> = sqlx::query_as(
            "UPDATE mcp_servers SET read_due_at = now() + interval '1 day'
             WHERE id = (
                 SELECT s.id FROM mcp_servers s JOIN organizations o ON o.id = s.organization_id
                 WHERE s.enabled AND o.status = 'active' AND s.read_due_at <= now()
                 ORDER BY s.read_due_at LIMIT 1 FOR UPDATE OF s SKIP LOCKED)
             RETURNING organization_id, id",
        )
        .fetch_optional(&state.pool)
        .await?;
        let Some((org_id, server_id)) = due else {
            return Ok(count);
        };
        count += 1;
        // Deleted or changed meanwhile: nothing to store.
        if let Err(e) = read(state, None, &org_id, &server_id, None).await {
            tracing::warn!(server = %server_id, error = %e.detail, "daily reading of an MCP catalog not stored");
        }
    }
}

/// The daily readings, until the process stops.
pub async fn run_daily(state: Arc<AppState>) {
    loop {
        tokio::select! {
            () = state.stopping() => return,
            () = tokio::time::sleep(LOOK) => {}
        }
        let read = tokio::select! {
            () = state.stopping() => return,
            read = read_due(&state) => read,
        };
        match read {
            Ok(0) => {}
            Ok(servers) => tracing::info!(servers, "MCP catalogs read again"),
            Err(e) => {
                tracing::error!(error = %e.detail, "daily reading of the MCP catalogs failed")
            }
        }
    }
}
