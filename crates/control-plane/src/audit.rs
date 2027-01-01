//! Audit records and configuration versions. Every write of the Admin API leaves one
//! audit event; a write that changes an organization's configuration also creates the
//! next configuration version of that organization, in the same transaction.

use serde_json::{Value, json};
use sqlx::PgConnection;

use crate::auth::{Principal, RequestMeta};
use crate::config_document;
use crate::crypto::new_id;
use crate::error::ApiResult;

#[derive(Debug, Clone)]
pub struct Event<'a> {
    pub action: &'a str,
    pub resource_type: &'a str,
    pub resource_id: Option<&'a str>,
    pub organization_id: Option<&'a str>,
    pub project_id: Option<&'a str>,
    pub outcome: &'a str,
    pub version_before: Option<i64>,
    pub version_after: Option<i64>,
    pub reason: Option<&'a str>,
    /// Facts that no other field can say, as the contract lists them.
    pub details: Option<&'a Value>,
}

impl<'a> Event<'a> {
    pub fn new(action: &'a str, resource_type: &'a str) -> Self {
        Self {
            action,
            resource_type,
            resource_id: None,
            organization_id: None,
            project_id: None,
            outcome: "success",
            version_before: None,
            version_after: None,
            reason: None,
            details: None,
        }
    }

    pub fn resource(mut self, id: &'a str) -> Self {
        self.resource_id = Some(id);
        self
    }

    pub fn org(mut self, id: &'a str) -> Self {
        self.organization_id = Some(id);
        self
    }

    pub fn project(mut self, id: &'a str) -> Self {
        self.project_id = Some(id);
        self
    }

    pub fn reason(mut self, reason: Option<&'a str>) -> Self {
        self.reason = reason;
        self
    }

    pub fn details(mut self, details: &'a Value) -> Self {
        self.details = Some(details);
        self
    }

    pub fn outcome(mut self, outcome: &'a str) -> Self {
        self.outcome = outcome;
        self
    }
}

pub async fn write(conn: &mut PgConnection, who: &Principal, e: Event<'_>) -> ApiResult<()> {
    write_as(conn, &who.actor(), Some(who), e).await
}

/// Like [`write`] for actors that are not a logged-in user (setup, system).
pub async fn write_as(
    conn: &mut PgConnection,
    actor: &Value,
    who: Option<&Principal>,
    e: Event<'_>,
) -> ApiResult<()> {
    write_with_meta(conn, actor, who.map(|p| &p.meta), e).await
}

/// Like [`write_as`] with the request facts but no authenticated user (failed logins).
pub async fn write_with_meta(
    conn: &mut PgConnection,
    actor: &Value,
    meta: Option<&RequestMeta>,
    e: Event<'_>,
) -> ApiResult<()> {
    sqlx::query(
        "INSERT INTO audit_events (id, organization_id, project_id, actor, action, resource_type,
            resource_id, outcome, source_ip, user_agent, request_id, config_version_before,
            config_version_after, reason, details)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)",
    )
    .bind(new_id("aud"))
    .bind(e.organization_id)
    .bind(e.project_id)
    .bind(actor)
    .bind(e.action)
    .bind(e.resource_type)
    .bind(e.resource_id)
    .bind(e.outcome)
    .bind(meta.and_then(|m| m.ip.clone()))
    .bind(meta.and_then(|m| m.user_agent.clone()))
    .bind(meta.map(|m| m.request_id.clone()))
    .bind(e.version_before)
    .bind(e.version_after)
    .bind(e.reason)
    .bind(e.details)
    .execute(conn)
    .await?;
    Ok(())
}

/// Kind of change in a configuration version.
#[derive(Debug, Clone, Copy)]
pub enum Change {
    Created,
    Updated,
    Deleted,
}

impl Change {
    fn as_str(self) -> &'static str {
        match self {
            Change::Created => "created",
            Change::Updated => "updated",
            Change::Deleted => "deleted",
        }
    }
}

/// Records a configuration change of an organization, after its writes: next version, its
/// summary and content, and the audit event. Returns the new version, for the
/// `x-gateway-config-version` header. Locks the organization row, so concurrent writes get
/// consecutive versions.
pub async fn config_change(
    conn: &mut PgConnection,
    who: &Principal,
    reason: Option<&str>,
    change: Change,
    e: Event<'_>,
) -> ApiResult<i64> {
    config_change_as(conn, &who.actor(), Some(who), reason, change, e).await
}

pub async fn config_change_as(
    conn: &mut PgConnection,
    actor: &Value,
    who: Option<&Principal>,
    reason: Option<&str>,
    change: Change,
    e: Event<'_>,
) -> ApiResult<i64> {
    let changes = json!([{
        "action": change.as_str(),
        "resource_type": e.resource_type,
        "resource_id": e.resource_id,
    }]);
    config_version(conn, actor, who, reason, &changes, None, e).await
}

/// The next version of an organization, with the summary of all its changes and, for a
/// rollback, the version it comes from.
pub async fn config_version(
    conn: &mut PgConnection,
    actor: &Value,
    who: Option<&Principal>,
    reason: Option<&str>,
    changes: &Value,
    rolled_back_from: Option<i64>,
    e: Event<'_>,
) -> ApiResult<i64> {
    let org = e
        .organization_id
        .expect("a configuration change belongs to an organization");
    let after: i64 = sqlx::query_scalar(
        "UPDATE organizations SET config_version = config_version + 1 WHERE id = $1
         RETURNING config_version",
    )
    .bind(org)
    .fetch_one(&mut *conn)
    .await?;
    sqlx::query(
        "INSERT INTO config_versions (organization_id, version, author, reason, changes,
            rolled_back_from)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(org)
    .bind(after)
    .bind(actor)
    .bind(reason)
    .bind(changes)
    .bind(rolled_back_from)
    .execute(&mut *conn)
    .await?;
    config_document::save(&mut *conn, org, after).await?;
    let e = Event {
        version_before: Some(after - 1),
        version_after: Some(after),
        reason,
        ..e
    };
    write_as(conn, actor, who, e).await?;
    Ok(after)
}
