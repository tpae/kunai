//! Response headers applied to everything, and the access log. A share
//! link's address holds its token, so the log has the route's pattern and
//! never the path of a request that could be one.

use axum::extract::{MatchedPath, Request};
use axum::http::{HeaderName, HeaderValue, header};
use axum::middleware::Next;
use axum::response::Response;
use std::time::Instant;

pub const CSP: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; \
img-src 'self' data: blob:; font-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

/// Routes whose whole path is safe to log. `/s/` holds a token, and
/// `/api/v1/grants/` a lookup ID, which names a link. `/p/` and `/v/` take
/// anything, a token pasted in the wrong place too.
fn path_is_plain(route: &str) -> bool {
    !["/s/", "/p/", "/v/", "/api/v1/grants"].iter().any(|p| route.starts_with(p))
}

/// What the log calls a request: its path where that is safe, else the
/// route's pattern. An address that matches no route is not repeated: a
/// mistyped link would be.
fn log_name(route: Option<&str>, path: &str) -> String {
    match route {
        Some(r) if path_is_plain(r) => path.to_string(),
        Some(r) => r.to_string(),
        None => "(no route)".to_string(),
    }
}

pub async fn security(req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let had_query = req.uri().query().is_some();
    let name = log_name(req.extensions().get::<MatchedPath>().map(|m| m.as_str()), req.uri().path());
    // Only the canonical spelling of a URL may be cached publicly: purges
    // name that spelling only (DECISIONS D62). Handlers reject non-canonical
    // IDs; this covers the rest: any query string, and percent-encoded
    // paths (decoded before routing).
    let canonical = !had_query && !req.uri().path().contains('%');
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
    if !h.contains_key(header::CACHE_CONTROL) || (public && !canonical) {
        set(h, header::CACHE_CONTROL, "no-store");
    }
    // Query strings are never logged.
    tracing::info!("{method} {name}{} {} {}ms", if had_query { "?…" } else { "" }, res.status().as_u16(), started.elapsed().as_millis());
    res
}

#[cfg(test)]
mod tests {
    use super::log_name;

    #[test]
    fn the_log_never_repeats_what_could_be_a_link() {
        let t = "Zm9vYmFyZm9vYmFyZm9vYmFyZm9vYmFyZm9vYmFyMDA";
        for (route, path) in [
            (Some("/s/{token}"), format!("/s/{t}")),
            (Some("/s/{token}/raw/{*path}"), format!("/s/{t}/raw/a.rs")),
            (Some("/p/{*rest}"), format!("/p/{t}")),
            (Some("/v/{*rest}"), format!("/v/{t}")),
            (Some("/api/v1/grants/{lookup}"), format!("/api/v1/grants/{t}")),
            (None, format!("/S/{t}")),
            (None, format!("/{t}")),
        ] {
            assert!(!log_name(route, &path).contains(t), "{path}");
        }
        assert_eq!(log_name(Some("/api/v1/blocks/{cid}"), "/api/v1/blocks/bafk"), "/api/v1/blocks/bafk");
    }
}
