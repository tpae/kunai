//! Response headers applied to everything, and request logging that never
//! records query strings (where `?k=` keys travel).

use axum::extract::Request;
use axum::http::{HeaderName, HeaderValue, header};
use axum::middleware::Next;
use axum::response::Response;
use std::time::Instant;

pub const CSP: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; \
img-src 'self' data: blob:; font-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

pub async fn security(req: Request, next: Next) -> Response {
    let method = req.method().clone();
    // Path only. The query string may carry a link key and is never logged.
    let path = req.uri().path().to_string();
    let had_query = req.uri().query().is_some();
    // A link key in the query, on any route, makes the response uncacheable
    // (handlers that read keys set no-store themselves; this covers the rest,
    // such as a key pasted onto a block or asset URL).
    let has_key = req.uri().query().is_some_and(|q| q.split('&').any(|p| p == "k" || p.starts_with("k=")));
    // Only the canonical spelling of a URL may be cached publicly: purges
    // name that spelling only (DECISIONS D62). Handlers reject non-canonical
    // IDs; this covers the rest: any query string, and percent-encoded
    // paths (decoded before routing, so `/p/%6B…` reaches the same handler).
    let canonical = !had_query && !path.contains('%');
    let started = Instant::now();
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    let set = |h: &mut axum::http::HeaderMap, k: HeaderName, v: &'static str| {
        h.insert(k, HeaderValue::from_static(v));
    };
    set(h, header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(h, header::REFERRER_POLICY, "no-referrer");
    set(h, header::CONTENT_SECURITY_POLICY, CSP);
    set(h, header::X_FRAME_OPTIONS, "DENY");
    set(h, HeaderName::from_static("cross-origin-opener-policy"), "same-origin");
    let public = h.get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()).is_some_and(|v| v.contains("public"));
    if has_key || !h.contains_key(header::CACHE_CONTROL) || (public && !canonical) {
        set(h, header::CACHE_CONTROL, "no-store");
    }
    tracing::info!(
        "{} {}{} {} {}ms",
        method,
        path,
        if had_query { "?…" } else { "" },
        res.status().as_u16(),
        started.elapsed().as_millis()
    );
    res
}
