use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;

/// The code of the error an answer reports, for `stats`.
#[derive(Clone, Copy)]
pub struct Code(pub &'static str);

/// Every code there is. They do not change; SPEC.md, "Errors", says what each means.
pub const CODES: &[&str] = &[
    "account_required",
    "bad_request",
    "blocked",
    "busy",
    "byte_budget",
    "calendars_unavailable",
    "conflict",
    "denied",
    "encoding",
    "hash",
    "headers_disagree",
    "headers_missing",
    "instance_full",
    "internal",
    "invalid",
    "key",
    "length_required",
    "link",
    "method_not_allowed",
    "missing_block",
    "needs_newer_kunai",
    "never_changes",
    "new_accounts",
    "no_proof",
    "not_found",
    "plan_limit",
    "proof_calendar",
    "proof_invalid",
    "proof_mismatch",
    "proof_other_version",
    "range",
    "rate_limited",
    "removed",
    "removed_by_instance",
    "reports_full",
    "signature",
    "stamping_off",
    "store_unavailable",
    "timeout",
    "too_large",
    "too_many_waits",
    "unauthorized",
    "unclaimed_full",
    "unclaimed_limit",
    "upload_budget",
    "version_not_found",
    "work_required",
];

/// What an error says, kept beside the answer: `told` writes it as the client
/// asked for it.
#[derive(Clone, Debug)]
pub struct Said {
    pub code: &'static str,
    pub message: String,
    pub extra: Option<serde_json::Value>,
}

impl Said {
    fn json(&self) -> serde_json::Value {
        let mut body = json!({ "error": self.code, "message": self.message });
        if let (Some(x), Some(o)) = (&self.extra, body.as_object_mut()) {
            o.insert(if self.code == "work_required" { "work" } else { "current" }.into(), x.clone());
        }
        body
    }
}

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
        debug_assert!(CODES.contains(&code), "{code} is not in CODES");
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
    pub fn said(&self) -> Said {
        Said { code: self.code, message: self.message.clone(), extra: self.extra.clone() }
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
            NeedsNewer(_) => (StatusCode::BAD_REQUEST, "needs_newer_kunai"),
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
        let (code, said) = (Code(self.code), self.said());
        let mut r =
            if self.plain { (self.status, format!("{}\n", self.message)).into_response() } else { (self.status, axum::Json(said.json())).into_response() };
        r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        r.extensions_mut().insert(code);
        r.extensions_mut().insert(said);
        if let Some(s) = self.retry_after {
            r.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from(s));
        }
        r
    }
}

/// Whether a client asks for errors as JSON. Releases of the CLI and the git
/// helper from before there was a choice do not say so and need it.
pub fn wants_json(h: &HeaderMap) -> bool {
    let is = |k, f: fn(&str) -> bool| h.get(k).and_then(|v| v.to_str().ok()).is_some_and(f);
    is(header::ACCEPT, |a| a.contains("application/json")) || is(header::USER_AGENT, |u| ["kunai-cli/", "git-remote-kunai/"].iter().any(|k| u.starts_with(k)))
}

/// The code of an error, for whoever gets no body, or a page.
pub const HEADER: &str = "kunai-error";

/// `told` for every request under `/s/` and `/api/`.
pub async fn tell(req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let ours = ["/s/", "/api/"].iter().any(|p| req.uri().path().starts_with(p));
    let json = wants_json(req.headers());
    let r = next.run(req).await;
    if ours { told(r, json) } else { r }
}

/// An error under `/s/` or `/api/` as it is sent: its code and one sentence,
/// as a line of text, or as JSON. Also what is refused before a handler sees
/// it, such as a method that an address does not take.
pub fn told(r: Response, json: bool) -> Response {
    let status = r.status();
    if !status.is_client_error() && !status.is_server_error() {
        return r;
    }
    let said = r.extensions().get::<Said>().cloned().unwrap_or_else(|| {
        let (code, message) = match status {
            StatusCode::NOT_FOUND => ("not_found", "there is nothing at this address"),
            StatusCode::METHOD_NOT_ALLOWED => ("method_not_allowed", "this address does not take this method"),
            StatusCode::REQUEST_TIMEOUT => ("timeout", "the request took too long"),
            StatusCode::PAYLOAD_TOO_LARGE => ("too_large", "the request is too large"),
            StatusCode::RANGE_NOT_SATISFIABLE => ("range", "the file has no such bytes"),
            s if s.is_client_error() => ("bad_request", "the request cannot be read"),
            _ => ("internal", "internal error"),
        };
        Said { code, message: message.into(), extra: None }
    });
    let (mut parts, body) = r.into_parts();
    parts.headers.insert(HEADER, HeaderValue::from_static(said.code));
    let page = parts.headers.get(header::CONTENT_TYPE).is_some_and(|t| t.as_bytes().starts_with(b"text/html"));
    if page {
        return Response::from_parts(parts, body);
    }
    for k in [header::CONTENT_LENGTH, header::CONTENT_TYPE, header::TRANSFER_ENCODING] {
        parts.headers.remove(k);
    }
    let kind = if json { "application/json" } else { "text/plain; charset=utf-8" };
    parts.headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    let body = if json { said.json().to_string() } else { format!("{}: {}\n", said.code, said.message) };
    Response::from_parts(parts, axum::body::Body::from(body))
}
