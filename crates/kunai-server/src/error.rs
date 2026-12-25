use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;

/// The code of the error an answer reports, for `stats`.
#[derive(Clone, Copy)]
pub struct Code(pub &'static str);

/// An API error. Always `no-store`; JSON for API routes, plain text otherwise.
#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
    pub extra: Option<serde_json::Value>,
    pub plain: bool,
    /// Seconds for the `Retry-After` header; set on every 429.
    pub retry_after: Option<u64>,
}

pub type ApiResult<T> = Result<T, ApiError>;

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        ApiError { status, code, message: message.into(), extra: None, plain: false, retry_after: None }
    }
    /// 429, with the time after which the same request can succeed.
    pub fn too_many(code: &'static str, message: impl Into<String>, wait: std::time::Duration) -> Self {
        let mut e = Self::new(StatusCode::TOO_MANY_REQUESTS, code, message);
        e.retry_after = Some((wait.as_secs_f64().ceil() as u64).max(1));
        e
    }
    pub fn bad(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "bad_request", message)
    }
    pub fn not_found(what: &str) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", format!("{what} not found"))
    }
    pub fn conflict(message: impl Into<String>, extra: serde_json::Value) -> Self {
        let mut e = Self::new(StatusCode::CONFLICT, "conflict", message);
        e.extra = Some(extra);
        e
    }
    pub fn gone(message: impl Into<String>) -> Self {
        Self::new(StatusCode::GONE, "removed", message)
    }
    /// On the operator's denylist.
    pub fn denied() -> Self {
        Self::new(StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS, "denied", "this was removed by the instance: it is not available here")
    }
    /// A pin, version or link that is gone, and who removed it.
    pub fn removed(what: &str, by_instance: bool) -> Self {
        let mut e = Self::gone(format!("this {what} was removed by {}", if by_instance { "the instance" } else { "its author" }));
        if by_instance {
            e.code = "removed_by_instance";
        }
        e
    }
    pub fn internal(e: impl std::fmt::Display) -> Self {
        tracing::error!("internal error: {e}");
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", "internal error")
    }
    pub fn plain(mut self) -> Self {
        self.plain = true;
        self
    }
}

impl From<kunai_core::Error> for ApiError {
    fn from(e: kunai_core::Error) -> Self {
        use kunai_core::Error::*;
        let (status, code) = match &e {
            Decrypt(_) => (StatusCode::FORBIDDEN, "key"),
            TooLarge(_) => (StatusCode::PAYLOAD_TOO_LARGE, "too_large"),
            Signature(_) => (StatusCode::BAD_REQUEST, "signature"),
            Hash(_) => (StatusCode::BAD_REQUEST, "hash"),
            _ => (StatusCode::BAD_REQUEST, "invalid"),
        };
        ApiError::new(status, code, e.to_string())
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        // Where it was found has logged it.
        if e.chain().any(|c| c.is::<crate::store::Unavailable>()) {
            let mut a =
                Self::new(StatusCode::SERVICE_UNAVAILABLE, "store_unavailable", "this instance cannot reach its block store now; try again in a minute");
            a.retry_after = Some(30);
            return a;
        }
        ApiError::internal(e)
    }
}

impl From<rusqlite::Error> for ApiError {
    fn from(e: rusqlite::Error) -> Self {
        ApiError::internal(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let code = Code(self.code);
        let mut r = if self.plain {
            (self.status, format!("{}\n", self.message)).into_response()
        } else {
            let mut body = json!({ "error": self.code, "message": self.message });
            if let (Some(x), Some(o)) = (self.extra, body.as_object_mut()) {
                o.insert(if self.code == "work_required" { "work" } else { "current" }.into(), x);
            }
            (self.status, axum::Json(body)).into_response()
        };
        r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        r.extensions_mut().insert(code);
        if let Some(s) = self.retry_after {
            r.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from(s));
        }
        r
    }
}
