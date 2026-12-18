//! The console chat token (ADR-0036) against a real PostgreSQL: who gets one, and that a
//! node accepts it with nothing but the published snapshot. Runs only with
//! `LGW_TEST_DATABASE_URL` (see `common`).

mod common;

use axum::http::StatusCode;
use common::{Harness, harness};
use lgw_config::chat_token::{self, Rejection};
use serde_json::json;

/// A user with an access token, member of `org` with the given organization roles and
/// project roles. Returns the token.
async fn user(
    h: &Harness,
    id: &str,
    org: &str,
    org_roles: &[&str],
    projects: &[(&str, &str)],
) -> String {
    let pool = &h.state.pool;
    sqlx::query("INSERT INTO users (id, email, display_name) VALUES ($1, $2, $1)")
        .bind(id)
        .bind(format!("{id}@example.com"))
        .execute(pool)
        .await
        .unwrap();
    if !org_roles.is_empty() || !projects.is_empty() {
        sqlx::query("INSERT INTO organization_members (organization_id, user_id) VALUES ($1, $2)")
            .bind(org)
            .bind(id)
            .execute(pool)
            .await
            .unwrap();
    }
    for role in org_roles {
        sqlx::query("INSERT INTO memberships (organization_id, user_id, role) VALUES ($1, $2, $3)")
            .bind(org)
            .bind(id)
            .bind(role)
            .execute(pool)
            .await
            .unwrap();
    }
    for (project, role) in projects {
        sqlx::query(
            "INSERT INTO project_members (organization_id, project_id, user_id, role) VALUES ($1, $2, $3, $4)",
        )
        .bind(org)
        .bind(project)
        .bind(id)
        .bind(role)
        .execute(pool)
        .await
        .unwrap();
    }
    let t = lgw_control_plane::crypto::new_token("lgw_adm_");
    sqlx::query("INSERT INTO access_tokens (id, user_id, name, token_hash, prefix, last_four, expires_at) VALUES ($1, $2, 't', $3, $4, $5, now() + interval '1 day')")
        .bind(format!("tok_{}", id.trim_start_matches("usr_")))
        .bind(id)
        .bind(&t.hash)
        .bind(&t.prefix)
        .bind(&t.last_four)
        .execute(pool)
        .await
        .unwrap();
    t.secret
}

fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

#[tokio::test]
async fn chat_tokens_follow_the_roles_and_the_organization_switch() {
    let Some(h) = harness().await else { return };
    let r = h
        .call(
            "POST",
            "/admin/v1/setup",
            &h.setup_token,
            &[],
            Some(json!({"administrator": {"email": "admin@example.com"}})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let admin = r.body["access_token"]["secret"]
        .as_str()
        .unwrap()
        .to_string();
    let org = r.body["organization_id"].as_str().unwrap().to_string();
    let project = r.body["project_id"].as_str().unwrap().to_string();
    let path = format!("/admin/v1/organizations/{org}/chat-tokens");

    // The administrator, without a body: the default project.
    let r = h.call("POST", &path, &admin, &[], None).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    assert_eq!(r.headers["cache-control"], "no-store");
    assert_eq!(r.body["token_type"], "Bearer");
    assert_eq!(r.body["project_id"], project.as_str());
    let token = r.body["token"].as_str().unwrap().to_string();

    // A node accepts it with nothing but the published snapshot.
    let snap = h.settled().await;
    let chat = snap.chat().expect("the snapshot carries the chat settings");
    assert_eq!(chat.issuer, "http://localhost:5173");
    assert_eq!(chat.console_origin, "http://localhost:5173");
    assert!(snap.project(&project).is_some());
    let claims = chat_token::verify(&token, &snap, now()).unwrap();
    assert_eq!(
        (claims.org.as_str(), claims.prj.as_str()),
        (org.as_str(), project.as_str())
    );
    assert!(claims.sub.starts_with("usr_"));
    assert_eq!(claims.exp - claims.iat, 900);
    // Issuing tokens is not a configuration change.
    let before = h.version();
    let r = h
        .call(
            "POST",
            &path,
            &admin,
            &[],
            Some(json!({"project_id": project})),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    assert_eq!(h.settled().await.version(), u64::try_from(before).unwrap());

    // Roles: a project member yes; a viewer, an auditor and an outsider no.
    let member = user(
        &h,
        "usr_member0001",
        &org,
        &[],
        &[(&project, "project_member")],
    )
    .await;
    let viewer = user(
        &h,
        "usr_viewer0001",
        &org,
        &[],
        &[(&project, "project_viewer")],
    )
    .await;
    let auditor = user(&h, "usr_auditor001", &org, &["auditor"], &[]).await;
    let outsider = user(&h, "usr_outsider01", &org, &[], &[]).await;
    let r = h.call("POST", &path, &member, &[], None).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    let member_token = r.body["token"].as_str().unwrap().to_string();
    assert_eq!(
        chat_token::verify(&member_token, &snap, now()).unwrap().sub,
        "usr_member0001"
    );
    for (who, status) in [
        (&viewer, StatusCode::FORBIDDEN),
        (&auditor, StatusCode::FORBIDDEN),
        (&outsider, StatusCode::NOT_FOUND),
    ] {
        let r = h.call("POST", &path, who, &[], None).await;
        assert_eq!(r.status, status, "{}", r.body);
    }
    let r = h
        .call(
            "POST",
            &path,
            &admin,
            &[],
            Some(json!({"project_id": "prj_unknown0001"})),
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.body);
    let r = h
        .call("POST", &path, &admin, &[], Some(json!({"model": "x"})))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);

    // The organization turns the chat off: no new token, and the nodes refuse the old
    // ones as soon as the snapshot reaches them.
    let org_path = format!("/admin/v1/organizations/{org}");
    let r = h.call("GET", &org_path, &admin, &[], None).await;
    assert_eq!(r.body["settings"]["chat_enabled"], true);
    let etag = h.etag(&org_path, &admin).await;
    let r = h
        .call(
            "PATCH",
            &org_path,
            &admin,
            &[("if-match", &etag)],
            Some(json!({"settings": {"chat_enabled": false}})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = h.call("POST", &path, &admin, &[], None).await;
    assert_eq!(
        (r.status, r.body["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("chat_disabled"))
    );
    let snap = h.settled().await;
    assert!(!snap.chat_enabled(&org));
    assert_eq!(
        chat_token::verify(&token, &snap, now()).err(),
        Some(Rejection::ChatDisabled)
    );
}
