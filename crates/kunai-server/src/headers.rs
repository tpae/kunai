//! Response headers applied to everything, and the access log. A share
//! link's address holds its token, so the log has the route's pattern and
//! never a request's path (tested in tests/links.rs).

use axum::extract::{MatchedPath, Request, State};
use axum::http::{HeaderName, HeaderValue, header};
use axum::middleware::Next;
use axum::response::Response;
use std::sync::Arc;
use std::time::Instant;

/// `{MAP}` is the hash of the one inline block of a page, the import map.
/// Workers come from `blob:` alone: folder.js makes them of files whose hashes
/// it checked, which no browser does for a worker's address (D293).
const CSP: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval' '{MAP}'; style-src 'self'; \
img-src 'self' data: blob:; font-src 'self'; connect-src 'self'; worker-src blob:; base-uri 'none'; form-action 'self'; \
frame-ancestors 'none'; require-trusted-types-for 'script'; trusted-types kunai";

/// What the app uses is for its own pages, and the rest is for nobody.
const PERMISSIONS: &str = "accelerometer=(), autoplay=(), camera=(), clipboard-read=(), \
clipboard-write=(self), display-capture=(), encrypted-media=(), fullscreen=(), gamepad=(), geolocation=(), gyroscope=(), hid=(), \
idle-detection=(), local-fonts=(), magnetometer=(), microphone=(), midi=(), payment=(), picture-in-picture=(), \
publickey-credentials-create=(self), publickey-credentials-get=(self), screen-wake-lock=(), serial=(), storage-access=(), usb=(), \
xr-spatial-tracking=()";

/// The policy of a page of an instance that serves its own blocks.
pub fn csp() -> String {
    CSP.replace("{MAP}", crate::assets::import_map_hash())
}

/// What every answer says about where blocks are.
pub struct Addresses {
    /// `Kunai-Blocks`: where clients read blocks from.
    blocks: HeaderValue,
    /// The pages' policy: [`csp`], and leave to connect to the block address
    /// where that is not this server.
    csp: HeaderValue,
    /// People reach this instance over https: browsers are to use nothing else.
    https: bool,
    /// The log is read by a program: a request is fields and not a sentence.
    fields: bool,
}

impl Addresses {
    pub fn new(s: &crate::AppState) -> Self {
        let base = s.block_base();
        let mut csp = csp();
        if s.cfg.block_url.is_some() && base != s.cfg.public_url.trim_end_matches('/') {
            csp = csp.replace("connect-src 'self'", &format!("connect-src 'self' {base}"));
        }
        let value = |v: &str| HeaderValue::from_str(v).unwrap_or_else(|_| HeaderValue::from_static(""));
        Addresses {
            blocks: value(base),
            csp: value(&csp),
            https: s.cfg.public_url.starts_with("https://"),
            fields: s.cfg.log_format == crate::config::LogFormat::Json,
        }
    }
}

/// What the log calls a request: its route's pattern, never its path. A
/// share link's address holds its token, and a token pasted into any other
/// address would be there too. One that matches no route has no pattern.
pub fn log_name(route: Option<&str>) -> &str {
    route.unwrap_or("(no route)")
}

pub async fn security(State(at): State<Arc<Addresses>>, req: Request, next: Next) -> Response {
    let method = crate::stats::method(req.method());
    let had_query = req.uri().query().is_some();
    let name = log_name(req.extensions().get::<MatchedPath>().map(|m| m.as_str())).to_string();
    // Only the canonical spelling of a URL may be cached publicly: purges
    // name that spelling only (DECISIONS D62). Handlers reject non-canonical
    // IDs; this covers the rest: any query string but the one IPFS clients
    // send, and percent-encoded paths (decoded before routing).
    let path = req.uri().path();
    let gateway = path.starts_with("/ipfs/") || path.starts_with("/ipns/");
    let query_ok = match req.uri().query() {
        None => true,
        Some("format=raw") => path.starts_with("/ipfs/"),
        Some("format=ipns-record") => path.starts_with("/ipns/"),
        Some(_) => false,
    };
    let canonical = query_ok && !path.contains('%');
    let api = path.starts_with("/api/");
    // Share links are for the people they were given to, not for search.
    let link = ["/s/", "/api/v1/grants"].iter().any(|p| req.uri().path().starts_with(p));
    let shared = path.starts_with("/s/");
    let public = crate::pages::Public::at(path).is_some();
    // Shown by what draws a preview of a page, on a page of its own.
    let card = path.starts_with("/static/") && path.ends_with("/og.png");
    let json = crate::error::wants_json(req.headers());
    let started = Instant::now();
    let mut res = next.run(req).await;
    // What was refused before anything looked at it.
    if (api || shared) && !res.headers().contains_key(crate::error::HEADER) {
        res = crate::error::told(res, json);
    }
    let h = res.headers_mut();
    let set = |h: &mut axum::http::HeaderMap, k: HeaderName, v: &'static str| {
        h.insert(k, HeaderValue::from_static(v));
    };
    set(h, header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(h, header::REFERRER_POLICY, "no-referrer");
    h.insert(header::CONTENT_SECURITY_POLICY, at.csp.clone());
    if api {
        h.insert(HeaderName::from_static("kunai-blocks"), at.blocks.clone());
    }
    if gateway {
        // Ciphertext and signed records, the same for everybody.
        set(h, header::ACCESS_CONTROL_ALLOW_ORIGIN, "*");
    }
    set(h, header::X_FRAME_OPTIONS, "DENY");
    set(h, HeaderName::from_static("cross-origin-opener-policy"), "same-origin");
    set(h, HeaderName::from_static("integrity-policy"), "blocked-destinations=(script)");
    set(h, HeaderName::from_static("permissions-policy"), PERMISSIONS);
    if at.https {
        // Not for the domain's other hosts, which are not kunai's to speak for.
        set(h, header::STRICT_TRANSPORT_SECURITY, "max-age=31536000");
    }
    // Who may load this into a page of their own. A picture behind a share
    // link may be shown elsewhere, as it always could: that is not decided here.
    if gateway || card {
        set(h, HeaderName::from_static("cross-origin-resource-policy"), "cross-origin");
    } else if !shared {
        set(h, HeaderName::from_static("cross-origin-resource-policy"), "same-origin");
    }
    if shared || public {
        // Where whoever has nothing but this answer learns the rest.
        set(h, header::LINK, "</agents.txt>; rel=\"help\"");
    }
    if link {
        set(h, HeaderName::from_static("x-robots-tag"), "noindex");
        set(h, header::CACHE_CONTROL, "no-store");
    }
    let kept = h.get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()).is_some_and(|v| v.contains("public"));
    if !h.contains_key(header::CACHE_CONTROL) || (kept && !canonical) {
        set(h, header::CACHE_CONTROL, "no-store");
    }
    // Neither a query string nor an address is ever logged.
    let (status, ms) = (res.status().as_u16(), started.elapsed().as_millis() as u64);
    if at.fields {
        tracing::info!(method, route = name, query = had_query, status, ms, "request");
    } else {
        tracing::info!("{method} {name}{} {status} {ms}ms", if had_query { "?…" } else { "" });
    }
    res
}

/// A header value from text the server made: digits, CIDs, pin IDs. Empty
/// if it held a character no header may.
pub fn plain(v: &str) -> axum::http::HeaderValue {
    axum::http::HeaderValue::from_str(v).unwrap_or(axum::http::HeaderValue::from_static(""))
}
