//! Response headers applied to everything, and the access log. A share
//! link's address holds its token, so the log has the route's pattern and
//! never a request's path (tested in tests/links.rs).

use axum::extract::{MatchedPath, Request};
use axum::http::{HeaderName, HeaderValue, header};
use axum::middleware::Next;
use axum::response::Response;
use std::time::Instant;

pub const CSP: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; \
img-src 'self' data: blob:; font-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

/// What the log calls a request: its route's pattern, never its path. A
/// share link's address holds its token, and a token pasted into any other
/// address would be there too. One that matches no route has no pattern.
fn log_name(route: Option<&str>) -> &str {
    route.unwrap_or("(no route)")
}

pub async fn security(req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let had_query = req.uri().query().is_some();
    let name = log_name(req.extensions().get::<MatchedPath>().map(|m| m.as_str())).to_string();
    // Only the canonical spelling of a URL may be cached publicly: purges
    // name that spelling only (DECISIONS D62). Handlers reject non-canonical
    // IDs; this covers the rest: any query string, and percent-encoded
    // paths (decoded before routing).
    let canonical = !had_query && !req.uri().path().contains('%');
    // Share links are for the people they were given to, not for search.
    let link = ["/s/", "/api/v1/grants"].iter().any(|p| req.uri().path().starts_with(p));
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
    if link {
        set(h, HeaderName::from_static("x-robots-tag"), "noindex");
        set(h, header::CACHE_CONTROL, "no-store");
    }
    let public = h.get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()).is_some_and(|v| v.contains("public"));
    if !h.contains_key(header::CACHE_CONTROL) || (public && !canonical) {
        set(h, header::CACHE_CONTROL, "no-store");
    }
    // Query strings are never logged.
    tracing::info!("{method} {name}{} {} {}ms", if had_query { "?…" } else { "" }, res.status().as_u16(), started.elapsed().as_millis());
    res
}
