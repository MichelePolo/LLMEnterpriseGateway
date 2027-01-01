//! Routes of the Admin API (`/admin/v1`): the subset implemented through phase 6.4.

use std::sync::Arc;

use axum::Router;
use axum::routing::{get, post};

use crate::state::AppState;

pub mod access_policies;
pub mod capability_tests;
pub mod chat;
pub mod config;
pub mod directory;
pub mod guardrails;
pub mod identity_providers;
pub mod installation;
pub mod keys;
pub mod limits;
pub mod logging;
pub mod login;
pub mod mcp_catalog;
pub mod mcp_servers;
pub mod mcp_usage;
pub mod me;
pub mod members;
pub mod models;
pub mod orgs;
pub mod payloads;
pub mod pricing;
pub mod providers;
pub mod receipt_keys;
pub mod receipts;
pub mod rollback;
pub mod sessions;
pub mod setup;
pub mod usage;

pub fn router() -> Router<Arc<AppState>> {
    let org = "/organizations/{org_id}";
    let project = "/organizations/{org_id}/projects/{project_id}";
    let provider = "/organizations/{org_id}/providers/{provider_id}";
    let mcp_server = "/organizations/{org_id}/mcp-servers/{mcp_server_id}";
    Router::new()
        .route("/setup", get(setup::status).post(setup::complete))
        .route("/auth/identity-providers", get(login::providers))
        .route("/auth/login", post(login::start))
        .route("/auth/callback", get(login::callback))
        .route("/auth/logout", post(login::logout))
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
            "/me/sessions",
            get(sessions::list_own).delete(sessions::close_others),
        )
        .route(
            "/me/sessions/{session_id}",
            axum::routing::delete(sessions::close_own),
        )
        .route(
            "/installation/settings",
            get(installation::get_settings).put(installation::put_settings),
        )
        .route(
            "/installation/client-access",
            get(installation::get_client_access),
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
            "/installation/nodes/{node_id}/receipt-key/rotate",
            post(receipt_keys::rotate),
        )
        .route("/installation/receipt-keys", get(receipt_keys::list))
        .route(
            "/installation/receipt-keys/{kid}/revoke",
            post(receipt_keys::revoke),
        )
        .route("/receipt-keys", get(receipt_keys::key_set))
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
            &format!("{org}/email-domains"),
            axum::routing::put(orgs::set_email_domains),
        )
        .route(&format!("{org}/members"), get(members::list))
        .route(
            &format!("{org}/members/{{user_id}}"),
            get(members::get)
                .patch(members::patch)
                .delete(members::remove),
        )
        .route(
            &format!("{org}/members/{{user_id}}/sessions"),
            axum::routing::delete(sessions::close_of_member),
        )
        .route(&format!("{org}/sessions"), get(sessions::list_org))
        .route(
            &format!("{org}/sessions/{{session_id}}"),
            axum::routing::delete(sessions::close_in_org),
        )
        .route(
            &format!("{org}/administrators"),
            post(members::nominate_admin),
        )
        .route(
            &format!("{org}/directory"),
            get(directory::get)
                .post(directory::create)
                .patch(directory::patch)
                .delete(directory::delete),
        )
        .route(
            &format!("{org}/directory/tokens"),
            post(directory::create_token),
        )
        .route(
            &format!("{org}/directory/tokens/{{directory_token_id}}"),
            axum::routing::delete(directory::revoke_token),
        )
        .route(&format!("{org}/directory/groups"), get(directory::groups))
        .route(
            &format!("{org}/invitations"),
            get(members::list_invitations).post(members::create_invitation),
        )
        .route(
            &format!("{org}/invitations/{{invitation_id}}"),
            axum::routing::delete(members::cancel_invitation),
        )
        .route(
            &format!("{org}/identity-providers"),
            get(identity_providers::list).post(identity_providers::create),
        )
        .route(
            &format!("{org}/identity-providers/{{idp_id}}"),
            get(identity_providers::get)
                .patch(identity_providers::patch)
                .delete(identity_providers::delete),
        )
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
        .route(&format!("{provider}/test"), post(providers::test))
        .route(
            &format!("{org}/provider-tests"),
            post(providers::test_draft),
        )
        .route(&format!("{org}/chat-tokens"), post(chat::create))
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
            &format!("{provider}/deployments/{{deployment_id}}/observed-capabilities/apply"),
            post(providers::apply_observed),
        )
        .route(
            &format!("{org}/capability-tests/estimate"),
            post(capability_tests::estimate),
        )
        .route(
            &format!("{org}/capability-tests"),
            get(capability_tests::list).post(capability_tests::launch),
        )
        .route(
            &format!("{org}/capability-tests/{{test_id}}"),
            get(capability_tests::get),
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
            &format!("{org}/config/versions/{{version}}/diff"),
            get(config::diff),
        )
        .route(
            &format!("{org}/config/versions/{{version}}/rollback"),
            post(rollback::rollback),
        )
        .route(&format!("{org}/config/export"), get(config::export))
        .route(
            &format!("{org}/config/propagation"),
            get(config::propagation),
        )
        .route(
            &format!("{org}/price-lists"),
            get(pricing::list).post(pricing::create),
        )
        .route(
            &format!("{org}/price-lists/{{price_list_id}}"),
            get(pricing::get),
        )
        .route(
            &format!("{org}/limits"),
            get(limits::get_org_limits).put(limits::put_org_limits),
        )
        .route(
            &format!("{project}/limits"),
            get(limits::get_project_limits).put(limits::put_project_limits),
        )
        .route(
            &format!("{project}/keys/{{key_id}}/limits"),
            get(limits::get_key_limits).put(limits::put_key_limits),
        )
        .route(
            &format!("{project}/keys/{{key_id}}/effective-settings"),
            get(limits::effective_settings),
        )
        .route(&format!("{org}/settings-previews"), post(limits::preview))
        .route(
            &format!("{org}/logging-policy"),
            get(logging::get_org).put(logging::put_org),
        )
        .route(
            &format!("{project}/logging-policy"),
            get(logging::get_project).put(logging::put_project),
        )
        .route(
            &format!("{project}/keys/{{key_id}}/logging-policy"),
            get(logging::get_key).put(logging::put_key),
        )
        .route(
            &format!("{org}/guardrails"),
            get(guardrails::get_org).put(guardrails::put_org),
        )
        .route(
            &format!("{project}/guardrails"),
            get(guardrails::get_project).put(guardrails::put_project),
        )
        .route(
            &format!("{project}/keys/{{key_id}}/guardrails"),
            get(guardrails::get_key).put(guardrails::put_key),
        )
        .route(
            &format!("{org}/policies"),
            get(access_policies::list).post(access_policies::create),
        )
        .route(
            &format!("{org}/policies/validate"),
            post(access_policies::validate),
        )
        .route(
            &format!("{org}/policies/evaluate"),
            post(access_policies::evaluate),
        )
        .route(
            &format!("{org}/policies/{{policy_id}}"),
            get(access_policies::get)
                .patch(access_policies::patch)
                .delete(access_policies::delete),
        )
        .route(
            &format!("{org}/mcp-servers"),
            get(mcp_servers::list).post(mcp_servers::create),
        )
        .route(
            mcp_server,
            get(mcp_servers::get)
                .patch(mcp_servers::patch)
                .delete(mcp_servers::delete),
        )
        .route(&format!("{mcp_server}/catalog"), get(mcp_catalog::get))
        .route(
            &format!("{mcp_server}/catalog/read"),
            post(mcp_catalog::read),
        )
        .route(
            &format!("{mcp_server}/catalog/approve"),
            post(mcp_catalog::approve),
        )
        .route(
            &format!("{mcp_server}/catalog/revoke"),
            post(mcp_catalog::revoke),
        )
        .route(&format!("{org}/payloads"), get(payloads::list))
        .route("/payloads/{request_id}", get(payloads::read))
        .route("/audit-events", get(config::audit_events))
        .route("/usage", get(usage::usage))
        .route("/usage/receipts", get(receipts::list))
        .route("/usage/mcp", get(mcp_usage::usage))
        .route("/usage/mcp-calls", get(mcp_usage::calls))
}
