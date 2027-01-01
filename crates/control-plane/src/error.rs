//! Errors of the Admin API as RFC 9457 Problem Details with a stable `code`.

use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;

/// An error answered to the client. Internal causes are logged, never returned.
#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub detail: String,
    /// Field errors: JSON Pointer into the request body and message.
    pub errors: Vec<(String, String)>,
    /// Extension members of the problem, such as the `diagnostics` of a policy.
    /// Boxed: most errors have none, and `ApiError` travels in every `Result`.
    pub extensions: Option<Box<serde_json::Map<String, serde_json::Value>>>,
    /// Seconds for `Retry-After`, with `429 rate_limited`.
    pub retry_after: Option<u64>,
}

pub type ApiResult<T> = Result<T, ApiError>;

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            status,
            code,
            detail: detail.into(),
            errors: Vec::new(),
            extensions: None,
            retry_after: None,
        }
    }

    /// Too many attempts from the client address (ADR-0040).
    pub fn rate_limited(retry_after: u64) -> Self {
        Self {
            retry_after: Some(retry_after.max(1)),
            ..Self::new(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "Too many attempts from this address: try again later.",
            )
        }
    }

    pub fn extension(mut self, name: &str, value: serde_json::Value) -> Self {
        self.extensions
            .get_or_insert_default()
            .insert(name.into(), value);
        self
    }

    pub fn field(mut self, pointer: impl Into<String>, message: impl Into<String>) -> Self {
        self.errors.push((pointer.into(), message.into()));
        self
    }

    pub fn validation(pointer: &str, message: impl Into<String>) -> Self {
        let message = message.into();
        Self::new(
            StatusCode::BAD_REQUEST,
            "validation_failed",
            message.clone(),
        )
        .field(pointer, message)
    }

    pub fn unprocessable(code: &'static str, detail: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, code, detail)
    }

    pub fn conflict(code: &'static str, detail: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, code, detail)
    }

    pub fn not_found() -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "The resource does not exist or is not visible to you.",
        )
    }

    pub fn unauthorized() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "Missing, expired or revoked token.",
        )
    }

    pub fn forbidden() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "Your role does not allow this operation.",
        )
    }

    pub fn internal() -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            "Internal error; see the control plane logs.",
        )
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> Self {
        if let Some(db) = e.as_database_error() {
            match db.code().as_deref() {
                Some("23505") => {
                    return Self::conflict(
                        "already_exists",
                        "A resource with this name already exists.",
                    );
                }
                Some("23503") => {
                    return Self::conflict("in_use", "The resource is still referenced.");
                }
                // Serialization failure, or a deadlock the database resolved by refusing one.
                Some("40001" | "40P01") => {
                    return Self::conflict("concurrent_change", "Concurrent change; retry.");
                }
                _ => {}
            }
        }
        tracing::error!(error = %e, "database error");
        Self::internal()
    }
}

impl ApiError {
    /// The Problem Details body, also used inside other responses (settings previews).
    pub fn body(&self) -> serde_json::Value {
        let mut body = json!({
            "type": "about:blank",
            "title": self.status.canonical_reason().unwrap_or("Error"),
            "status": self.status.as_u16(),
            "code": self.code,
            "detail": self.detail,
        });
        if !self.errors.is_empty() {
            body["errors"] = self
                .errors
                .iter()
                .map(|(p, m)| json!({"pointer": p, "message": m}))
                .collect();
        }
        for (k, v) in self.extensions.iter().flat_map(|m| m.iter()) {
            body[k] = v.clone();
        }
        body
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut res = (
            self.status,
            [(header::CONTENT_TYPE, "application/problem+json")],
            self.body().to_string(),
        )
            .into_response();
        if let Some(s) = self.retry_after {
            res.headers_mut()
                .insert(header::RETRY_AFTER, header::HeaderValue::from(s));
        }
        res
    }
}
