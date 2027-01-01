//! Roles of the people managed by the company directory (ADR-0068): the sum of what their
//! groups give, recomputed after every change. Used by SCIM, which brings people and groups,
//! and by the Admin API, which maps groups to roles.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgConnection;

use crate::api::members::ProjectGrant;
use crate::audit::{self, Event};
use crate::auth::{Principal, ProjectRole, RequestMeta};
use crate::error::{ApiError, ApiResult};

const ORG_ADMIN: &str = "org_admin";

/// What a group of the directory, named as it names it, gives to its members.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GroupMapping {
    pub group: String,
    #[serde(default)]
    pub roles: Vec<String>,
    #[serde(default)]
    pub projects: Vec<ProjectGrant>,
}

impl GroupMapping {
    pub fn names(&self, group: &str) -> bool {
        self.group.to_lowercase() == group.to_lowercase()
    }
}

/// Who makes a change, for the audit: the directory, or a person in the console.
pub struct Author<'a> {
    pub actor: Value,
    pub meta: &'a RequestMeta,
}

impl<'a> Author<'a> {
    pub fn person(who: &'a Principal) -> Self {
        Self {
            actor: who.actor(),
            meta: &who.meta,
        }
    }

    pub async fn audit(&self, conn: &mut PgConnection, e: Event<'_>) -> ApiResult<()> {
        audit::write_with_meta(conn, &self.actor, Some(self.meta), e).await
    }
}

/// Reads the mappings and locks the directory, so that its changes happen one at a time.
/// `None` without a directory.
pub async fn lock(conn: &mut PgConnection, org_id: &str) -> ApiResult<Option<Vec<GroupMapping>>> {
    let raw: Option<Value> = sqlx::query_scalar(
        "SELECT group_role_mappings FROM directories WHERE organization_id = $1 FOR UPDATE",
    )
    .bind(org_id)
    .fetch_optional(conn)
    .await?;
    raw.map(stored_mappings).transpose()
}

pub fn stored_mappings(raw: Value) -> ApiResult<Vec<GroupMapping>> {
    serde_json::from_value(raw).map_err(|_| ApiError::internal())
}

pub async fn is_managed(conn: &mut PgConnection, org_id: &str, user_id: &str) -> ApiResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM directory_users WHERE organization_id = $1 AND user_id = $2)",
    )
    .bind(org_id)
    .bind(user_id)
    .fetch_one(conn)
    .await?)
}

/// The sum of the mappings of `groups`; on a project the highest role wins.
fn sum(
    mappings: &[GroupMapping],
    groups: &[String],
) -> (BTreeSet<String>, BTreeMap<String, ProjectRole>) {
    let mut roles = BTreeSet::new();
    let mut projects: BTreeMap<String, ProjectRole> = BTreeMap::new();
    for m in mappings
        .iter()
        .filter(|m| groups.iter().any(|g| m.names(g)))
    {
        roles.extend(m.roles.iter().cloned());
        for g in &m.projects {
            if let Some(role) = ProjectRole::parse(&g.role) {
                let best = projects.entry(g.project_id.clone()).or_insert(role);
                *best = role.max(*best);
            }
        }
    }
    (roles, projects)
}

/// Gives a managed member exactly the roles of their groups. The last active administrator
/// keeps `org_admin` until there is another one: an exit never passes from here, because a
/// deactivated member is not an active administrator.
pub async fn apply_roles(
    conn: &mut PgConnection,
    author: &Author<'_>,
    org_id: &str,
    user_id: &str,
    mappings: &[GroupMapping],
) -> ApiResult<()> {
    let Some((active, was_held)): Option<(bool, bool)> = sqlx::query_as(
        "SELECT m.deactivated_at IS NULL, d.admin_held
         FROM directory_users d JOIN organization_members m USING (organization_id, user_id)
         WHERE organization_id = $1 AND user_id = $2 FOR UPDATE OF m",
    )
    .bind(org_id)
    .bind(user_id)
    .fetch_optional(&mut *conn)
    .await?
    else {
        return Ok(());
    };
    let groups: Vec<String> = sqlx::query_scalar(
        "SELECT g.display_name FROM directory_group_members gm
         JOIN directory_groups g ON g.id = gm.group_id
         WHERE gm.organization_id = $1 AND gm.user_id = $2",
    )
    .bind(org_id)
    .bind(user_id)
    .fetch_all(&mut *conn)
    .await?;
    let (mut roles, mut projects) = sum(mappings, &groups);
    // A project deleted after the mapping was written gives nothing.
    let wanted: Vec<String> = projects.keys().cloned().collect();
    let live: Vec<String> =
        sqlx::query_scalar("SELECT id FROM projects WHERE organization_id = $1 AND id = ANY($2)")
            .bind(org_id)
            .bind(&wanted)
            .fetch_all(&mut *conn)
            .await?;
    projects.retain(|id, _| live.contains(id));

    let had: BTreeSet<String> = sqlx::query_scalar(
        "SELECT role FROM memberships WHERE organization_id = $1 AND user_id = $2",
    )
    .bind(org_id)
    .bind(user_id)
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .collect();
    let had_projects: BTreeMap<String, String> = sqlx::query_as::<_, (String, String)>(
        "SELECT project_id, role FROM project_members WHERE organization_id = $1 AND user_id = $2",
    )
    .bind(org_id)
    .bind(user_id)
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .collect();

    let held = active
        && had.contains(ORG_ADMIN)
        && !roles.contains(ORG_ADMIN)
        && !another_admin(conn, org_id, user_id).await?;
    if held {
        roles.insert(ORG_ADMIN.into());
    }
    if held != was_held {
        sqlx::query(
            "UPDATE directory_users SET admin_held = $3 WHERE organization_id = $1 AND user_id = $2",
        )
        .bind(org_id)
        .bind(user_id)
        .bind(held)
        .execute(&mut *conn)
        .await?;
        if held {
            author
                .audit(
                    conn,
                    Event::new("member.last_admin_kept", "membership")
                        .resource(user_id)
                        .org(org_id),
                )
                .await?;
        }
    }

    let projects: BTreeMap<String, String> = projects
        .into_iter()
        .map(|(id, r)| (id, r.as_str().to_string()))
        .collect();
    if roles == had && projects == had_projects {
        return Ok(());
    }
    let roles: Vec<String> = roles.into_iter().collect();
    let keep: Vec<String> = projects.keys().cloned().collect();
    sqlx::query(
        "DELETE FROM memberships WHERE organization_id = $1 AND user_id = $2 AND role <> ALL($3)",
    )
    .bind(org_id)
    .bind(user_id)
    .bind(&roles)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "DELETE FROM project_members
         WHERE organization_id = $1 AND user_id = $2 AND project_id <> ALL($3)",
    )
    .bind(org_id)
    .bind(user_id)
    .bind(&keep)
    .execute(&mut *conn)
    .await?;
    let grants: Vec<ProjectGrant> = projects
        .into_iter()
        .map(|(project_id, role)| ProjectGrant { project_id, role })
        .collect();
    crate::api::members::grant(conn, org_id, user_id, &roles, &grants).await?;
    touch(conn, org_id, user_id).await?;
    author
        .audit(
            conn,
            Event::new("member.updated", "membership")
                .resource(user_id)
                .org(org_id),
        )
        .await
}

/// The member changed: whoever read it before must read it again before writing.
pub async fn touch(conn: &mut PgConnection, org_id: &str, user_id: &str) -> ApiResult<()> {
    sqlx::query(
        "UPDATE organization_members SET revision = revision + 1, updated_at = now()
         WHERE organization_id = $1 AND user_id = $2",
    )
    .bind(org_id)
    .bind(user_id)
    .execute(conn)
    .await?;
    Ok(())
}

async fn another_admin(conn: &mut PgConnection, org_id: &str, than: &str) -> ApiResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM memberships JOIN organization_members USING (organization_id, user_id)
            WHERE organization_id = $1 AND user_id <> $2 AND role = 'org_admin'
              AND deactivated_at IS NULL)",
    )
    .bind(org_id)
    .bind(than)
    .fetch_one(conn)
    .await?)
}

/// Takes the role back from who kept it only for lack of another administrator, if there is
/// one now. To call after anything that can make an administrator.
pub async fn settle_admins(
    conn: &mut PgConnection,
    author: &Author<'_>,
    org_id: &str,
) -> ApiResult<()> {
    let held: Vec<String> = sqlx::query_scalar(
        "SELECT user_id FROM directory_users WHERE organization_id = $1 AND admin_held
         ORDER BY user_id",
    )
    .bind(org_id)
    .fetch_all(&mut *conn)
    .await?;
    if held.is_empty() {
        return Ok(());
    }
    let Some(mappings) = lock(conn, org_id).await? else {
        return Ok(());
    };
    for user_id in held {
        if another_admin(conn, org_id, &user_id).await? {
            apply_roles(conn, author, org_id, &user_id, &mappings).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_add_up_and_the_highest_project_role_wins() {
        let grant = |p: &str, r: &str| ProjectGrant {
            project_id: p.into(),
            role: r.into(),
        };
        let mappings = [
            GroupMapping {
                group: "Admins".into(),
                roles: vec!["org_admin".into()],
                projects: vec![],
            },
            GroupMapping {
                group: "Dev".into(),
                roles: vec![],
                projects: vec![grant("p1", "project_admin"), grant("p2", "project_viewer")],
            },
            GroupMapping {
                group: "All".into(),
                roles: vec!["auditor".into()],
                projects: vec![grant("p1", "project_viewer")],
            },
        ];
        let (roles, projects) = sum(&mappings, &["dev".into(), "ALL".into(), "other".into()]);
        assert_eq!(roles.into_iter().collect::<Vec<_>>(), ["auditor"]);
        assert_eq!(
            projects.into_iter().collect::<Vec<_>>(),
            [
                ("p1".to_string(), ProjectRole::Admin),
                ("p2".to_string(), ProjectRole::Viewer)
            ]
        );
        assert_eq!(sum(&mappings, &[]), (BTreeSet::new(), BTreeMap::new()));
    }
}
