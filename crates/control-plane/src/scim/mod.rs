//! SCIM 2.0 server (ADR-0068, docs/spec/scim.md): the company directory says who joins, who
//! changes group and who leaves. The organization comes from the token, never from the
//! address. Every write holds the lock of the directory, so they happen one at a time.

use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{FromRequestParts, State};
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{Postgres, QueryBuilder, Row};
use time::{Duration, OffsetDateTime};

use crate::auth::{RequestMeta, bearer};
use crate::crypto::hash_token;
use crate::directory::Author;
use crate::error::ApiError;
use crate::http::ts;
use crate::state::AppState;

mod groups;
mod path;
mod resource;
mod users;

pub const TOKEN_KIND: &str = "lgw_scim_";
const MEDIA_TYPE: &str = "application/scim+json";
const COUNT_DEFAULT: i64 = 100;
const COUNT_MAX: i64 = 200;

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/Users", get(users::list).post(users::create))
        .route(
            "/Users/{id}",
            get(users::get)
                .put(users::put)
                .patch(users::patch)
                .delete(users::delete),
        )
        .route("/Groups", get(groups::list).post(groups::create))
        .route(
            "/Groups/{id}",
            get(groups::get)
                .put(groups::put)
                .patch(groups::patch)
                .delete(groups::delete),
        )
        .route("/ServiceProviderConfig", get(service_provider_config))
        .route("/ResourceTypes", get(resource_types))
        .route("/Schemas", get(schemas))
        .fallback(|| async { ScimError::not_found() })
        .method_not_allowed_fallback(|| async {
            ScimError::new(StatusCode::METHOD_NOT_ALLOWED, "Not supported here.")
        })
}

/// An error as RFC 7644 (3.12) wants it.
#[derive(Debug)]
pub struct ScimError {
    pub status: StatusCode,
    pub scim_type: Option<&'static str>,
    pub detail: String,
}

type ScimResult<T> = Result<T, ScimError>;

impl ScimError {
    fn new(status: StatusCode, detail: impl Into<String>) -> Self {
        Self {
            status,
            scim_type: None,
            detail: detail.into(),
        }
    }

    pub fn bad(scim_type: &'static str, detail: impl Into<String>) -> Self {
        Self {
            scim_type: Some(scim_type),
            ..Self::new(StatusCode::BAD_REQUEST, detail)
        }
    }

    fn taken(detail: impl Into<String>) -> Self {
        Self {
            scim_type: Some("uniqueness"),
            ..Self::new(StatusCode::CONFLICT, detail)
        }
    }

    fn not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, "No such resource.")
    }

    fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "Missing or revoked token.")
    }
}

impl From<ApiError> for ScimError {
    fn from(e: ApiError) -> Self {
        match e.code {
            "already_exists" => Self::taken("The name or the email belongs to somebody else."),
            // Not a duplicate, which is what a 409 means to a directory: it will try again.
            "concurrent_change" => Self::new(StatusCode::SERVICE_UNAVAILABLE, e.detail),
            _ => Self::new(e.status, e.detail),
        }
    }
}

impl From<sqlx::Error> for ScimError {
    fn from(e: sqlx::Error) -> Self {
        ApiError::from(e).into()
    }
}

impl IntoResponse for ScimError {
    fn into_response(self) -> Response {
        let mut body = json!({
            "schemas": ["urn:ietf:params:scim:api:messages:2.0:Error"],
            "status": self.status.as_u16().to_string(),
            "detail": self.detail,
        });
        if let Some(t) = self.scim_type {
            body["scimType"] = json!(t);
        }
        let mut res = answer(self.status, &body);
        if self.status == StatusCode::UNAUTHORIZED {
            res.headers_mut()
                .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        res
    }
}

fn answer(status: StatusCode, body: &Value) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, MEDIA_TYPE)],
        body.to_string(),
    )
        .into_response()
}

/// The directory that calls, from its token.
pub struct Caller {
    organization_id: String,
    token_id: String,
    meta: RequestMeta,
}

impl Caller {
    fn author(&self) -> Author<'_> {
        Author {
            actor: json!({"type": "directory", "id": self.token_id}),
            meta: &self.meta,
        }
    }
}

impl FromRequestParts<Arc<AppState>> for Caller {
    type Rejection = ScimError;

    async fn from_request_parts(parts: &mut Parts, state: &Arc<AppState>) -> ScimResult<Self> {
        let token = bearer(parts)
            .filter(|t| t.starts_with(TOKEN_KIND))
            .ok_or_else(ScimError::unauthorized)?;
        let row = sqlx::query(
            "SELECT id, organization_id, last_used_at FROM directory_tokens WHERE token_hash = $1",
        )
        .bind(hash_token(token))
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(ScimError::unauthorized)?;
        let caller = Self {
            organization_id: row.try_get("organization_id")?,
            token_id: row.try_get("id")?,
            meta: RequestMeta::from_parts(parts),
        };
        // A first import is thousands of requests: one write a minute is enough.
        let used: Option<OffsetDateTime> = row.try_get("last_used_at")?;
        if used.is_none_or(|t| OffsetDateTime::now_utc() - t > Duration::minutes(1)) {
            sqlx::query(
                "UPDATE directory_tokens SET last_used_at = now(), last_used_ip = $2 WHERE id = $1",
            )
            .bind(&caller.token_id)
            .bind(&caller.meta.ip)
            .execute(&state.pool)
            .await?;
        }
        Ok(caller)
    }
}

fn body(raw: &Bytes) -> ScimResult<Value> {
    serde_json::from_slice(raw).map_err(|_| ScimError::bad("invalidSyntax", "not JSON"))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListQuery {
    filter: Option<String>,
    start_index: Option<i64>,
    count: Option<i64>,
    excluded_attributes: Option<String>,
}

impl ListQuery {
    fn filter(&self) -> ScimResult<Vec<path::Condition>> {
        match self.filter.as_deref().map(str::trim) {
            None | Some("") => Ok(Vec::new()),
            Some(f) => path::parse_filter(f).ok_or_else(invalid_filter),
        }
    }

    /// The first row, from 1, and how many.
    fn window(&self) -> (i64, i64) {
        (
            self.start_index.unwrap_or(1).max(1),
            self.count.unwrap_or(COUNT_DEFAULT).clamp(0, COUNT_MAX),
        )
    }

    fn without_members(&self) -> bool {
        self.excluded_attributes
            .iter()
            .flat_map(|a| a.split(','))
            .any(|a| a.trim().eq_ignore_ascii_case("members"))
    }
}

/// Never the whole list: the directory would take the first of it for the person it asked.
fn invalid_filter() -> ScimError {
    ScimError::bad(
        "invalidFilter",
        "Supported: `attribute eq \"value\"`, joined by `and`, on the attributes of the contract.",
    )
}

/// Rows of `select`, a query with its `WHERE`, and how many there are in all.
async fn page(
    state: &AppState,
    columns: &str,
    from: &(dyn Fn(&mut QueryBuilder<Postgres>) -> ScimResult<()> + Sync),
    order: &str,
    (start, count): (i64, i64),
) -> ScimResult<(i64, Vec<sqlx::postgres::PgRow>)> {
    let mut q = QueryBuilder::new("SELECT count(*) ");
    from(&mut q)?;
    let total: i64 = q.build_query_scalar().fetch_one(&state.pool).await?;
    if count == 0 {
        return Ok((total, Vec::new()));
    }
    let mut q = QueryBuilder::new(format!("SELECT {columns} "));
    from(&mut q)?;
    q.push(format!(" ORDER BY {order} LIMIT "))
        .push_bind(count)
        .push(" OFFSET ")
        .push_bind(start - 1);
    Ok((total, q.build().fetch_all(&state.pool).await?))
}

fn list_response(total: i64, start: i64, resources: Vec<Value>) -> Response {
    answer(
        StatusCode::OK,
        &json!({
            "schemas": ["urn:ietf:params:scim:api:messages:2.0:ListResponse"],
            "totalResults": total,
            "startIndex": start,
            "itemsPerPage": resources.len(),
            "Resources": resources,
        }),
    )
}

fn meta(
    state: &AppState,
    kind: &str,
    id: &str,
    created: OffsetDateTime,
    modified: OffsetDateTime,
) -> Value {
    json!({
        "resourceType": kind,
        "created": ts(created),
        "lastModified": ts(modified),
        "location": format!("{}/{kind}s/{id}", state.scim_url()),
    })
}

// -------------------------------------------------------------- what the server can do

async fn service_provider_config(State(state): State<Arc<AppState>>, _: Caller) -> Response {
    answer(
        StatusCode::OK,
        &json!({
            "schemas": ["urn:ietf:params:scim:schemas:core:2.0:ServiceProviderConfig"],
            "patch": {"supported": true},
            "bulk": {"supported": false, "maxOperations": 0, "maxPayloadSize": 0},
            "filter": {"supported": true, "maxResults": COUNT_MAX},
            "changePassword": {"supported": false},
            "sort": {"supported": false},
            "etag": {"supported": false},
            "authenticationSchemes": [{
                "type": "oauthbearertoken",
                "name": "Bearer token",
                "description": "The token of the directory, created in the console.",
            }],
            "meta": {
                "resourceType": "ServiceProviderConfig",
                "location": format!("{}/ServiceProviderConfig", state.scim_url()),
            },
        }),
    )
}

async fn resource_types(State(state): State<Arc<AppState>>, _: Caller) -> Response {
    let kind = |name: &str| {
        json!({
            "schemas": ["urn:ietf:params:scim:schemas:core:2.0:ResourceType"],
            "id": name,
            "name": name,
            "endpoint": format!("/{name}s"),
            "schema": format!("urn:ietf:params:scim:schemas:core:2.0:{name}"),
            "meta": {
                "resourceType": "ResourceType",
                "location": format!("{}/ResourceTypes/{name}", state.scim_url()),
            },
        })
    };
    list_response(2, 1, vec![kind("User"), kind("Group")])
}

async fn schemas(_: Caller) -> Response {
    let attribute = |name: &str, kind: &str, required: bool, unique: bool| {
        json!({
            "name": name,
            "type": kind,
            "multiValued": false,
            "required": required,
            "caseExact": name == "externalId" || (name == "value" && !required),
            "mutability": "readWrite",
            "returned": "default",
            "uniqueness": if unique { "server" } else { "none" },
        })
    };
    let complex = |name: &str, many: bool, sub: Vec<Value>| {
        json!({
            "name": name,
            "type": "complex",
            "multiValued": many,
            "required": false,
            "mutability": "readWrite",
            "returned": "default",
            "uniqueness": "none",
            "subAttributes": sub,
        })
    };
    let schema = |name: &str, attributes: Vec<Value>| {
        json!({
            "schemas": ["urn:ietf:params:scim:schemas:core:2.0:Schema"],
            "id": format!("urn:ietf:params:scim:schemas:core:2.0:{name}"),
            "name": name,
            "attributes": attributes,
        })
    };
    let text = |name: &str| attribute(name, "string", false, false);
    list_response(
        2,
        1,
        vec![
            schema(
                "User",
                vec![
                    attribute("userName", "string", true, true),
                    text("externalId"),
                    text("displayName"),
                    complex(
                        "name",
                        false,
                        vec![text("formatted"), text("givenName"), text("familyName")],
                    ),
                    complex(
                        "emails",
                        true,
                        vec![
                            attribute("value", "string", true, false),
                            text("type"),
                            attribute("primary", "boolean", false, false),
                        ],
                    ),
                    attribute("active", "boolean", false, false),
                ],
            ),
            schema(
                "Group",
                vec![
                    attribute("displayName", "string", true, true),
                    text("externalId"),
                    complex("members", true, vec![text("value"), text("display")]),
                ],
            ),
        ],
    )
}
