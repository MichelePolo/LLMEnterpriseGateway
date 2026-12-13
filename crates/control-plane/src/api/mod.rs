//! Routes of the Admin API (`/admin/v1`), the subset of phase 6.1.

use std::sync::Arc;

use axum::Router;
use axum::routing::{get, post};

use crate::state::AppState;

pub mod config;
pub mod installation;
pub mod keys;
pub mod me;
pub mod models;
pub mod orgs;
pub mod providers;
pub mod setup;

pub fn router() -> Router<Arc<AppState>> {
    let org = "/organizations/{org_id}";
    let project = "/organizations/{org_id}/projects/{project_id}";
    let provider = "/organizations/{org_id}/providers/{provider_id}";
    Router::new()
        .route("/setup", get(setup::status).post(setup::complete))
        .route("/me", get(me::me))
        .route(
            "/me/access-tokens",
            get(me::list_tokens)
                .post(me::create_token)
                .delete(me::revoke_all_tokens),
        )
        .route(
            "/me/access-tokens/{token_id}",
            axum::routing::delete(me::revoke_token),
        )
        .route(
            "/installation/settings",
            get(installation::get_settings).put(installation::put_settings),
        )
        .route(
            "/installation/nodes",
            get(installation::list_nodes).post(installation::create_node),
        )
        .route(
            "/installation/nodes/{node_id}",
            axum::routing::delete(installation::revoke_node),
        )
        .route(
            "/installation/snapshot-signing-key",
            get(installation::signing_key),
        )
        .route(
            "/organizations",
            get(orgs::list_orgs).post(orgs::create_org),
        )
        .route(org, get(orgs::get_org).patch(orgs::patch_org))
        .route(
            &format!("{org}/projects"),
            get(orgs::list_projects).post(orgs::create_project),
        )
        .route(
            project,
            get(orgs::get_project)
                .patch(orgs::patch_project)
                .delete(orgs::delete_project),
        )
        .route(
            &format!("{project}/keys"),
            get(keys::list).post(keys::create),
        )
        .route(
            &format!("{project}/keys/{{key_id}}"),
            get(keys::get).patch(keys::patch),
        )
        .route(
            &format!("{project}/keys/{{key_id}}/rotate"),
            post(keys::rotate),
        )
        .route(
            &format!("{project}/keys/{{key_id}}/revoke"),
            post(keys::revoke),
        )
        .route(
            &format!("{org}/providers"),
            get(providers::list).post(providers::create),
        )
        .route(
            provider,
            get(providers::get)
                .patch(providers::patch)
                .delete(providers::delete),
        )
        .route(
            &format!("{provider}/deployments"),
            get(providers::list_deployments).post(providers::create_deployment),
        )
        .route(
            &format!("{provider}/deployments/{{deployment_id}}"),
            get(providers::get_deployment)
                .patch(providers::patch_deployment)
                .delete(providers::delete_deployment),
        )
        .route(
            &format!("{org}/models"),
            get(models::list).post(models::create),
        )
        .route(
            &format!("{org}/models/{{model_id}}"),
            get(models::get).patch(models::patch).delete(models::delete),
        )
        .route(
            &format!("{org}/config/versions"),
            get(config::list_versions),
        )
        .route(
            &format!("{org}/config/versions/{{version}}"),
            get(config::get_version),
        )
        .route(
            &format!("{org}/config/propagation"),
            get(config::propagation),
        )
        .route("/audit-events", get(config::audit_events))
}
