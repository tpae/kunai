//! Content links: latest, by number, permanent, short alias. A request that
//! accepts `text/html` gets the page; anything else gets the exact bytes as
//! `text/plain`. `/raw` forces raw.
//!
//! Cache rules:
//! * a request that carries a key (`?k=`) is `no-store`, always;
//! * negotiated URLs (no `/raw`) are `private, no-cache` with `Vary: Accept`:
//!   private because shared caches such as Cloudflare's ignore `Vary` and
//!   would mix up the page and the raw text, no-cache because a browser's
//!   own cache cannot be purged when a new version is published;
//! * `/raw` of a fixed version is public and immutable; `/raw` of the latest
//!   link gets 30 seconds.

use crate::api::{IMMUTABLE, now};
use crate::db::{PinRow, VersionRow};
use crate::error::{ApiError, ApiResult};
use crate::pages::{self, PageCtx};
use crate::state::AppState;
use axum::Extension;
use axum::extract::{ConnectInfo, Path, RawQuery, State};
use std::net::SocketAddr;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use crate::browse::{self, Mode};
use kunai_core::cids;
use kunai_core::pinid::PinId;
use kunai_core::records::Signed;
use kunai_core::verify;

enum Want {
    Latest(String),
    Number(String, String),
    Version(String),
}

fn wants_html(h: &HeaderMap) -> bool {
    h.get(header::ACCEPT).and_then(|v| v.to_str().ok()).is_some_and(|a| a.contains("text/html"))
}

/// Extract `k` from the raw query string. The value is a secret: it is
/// never logged, stored, or echoed into a cacheable response.
fn key_from_query(q: &Option<String>) -> ApiResult<(bool, Option<[u8; 32]>)> {
    let Some(q) = q else { return Ok((false, None)) };
    for part in q.split('&') {
        if let Some(v) = part.strip_prefix("k=") {
            let k = kunai_core::util::key_from_b64url(v).map_err(|_| ApiError::bad("the key in this link is malformed").plain())?;
            return Ok((true, Some(k)));
        }
    }
    Ok((false, None))
}

fn resolve(s: &AppState, want: &Want) -> ApiResult<(PinRow, VersionRow, bool)> {
    let nf = || ApiError::not_found("pin").plain();
    let (pin, v, fixed) = match want {
        Want::Latest(p) => {
            let p = crate::api::canonical_pin(p).map_err(ApiError::plain)?.to_string();
            let row = s.db.pin(&p)?.ok_or_else(nf)?;
            let v = s.db.version_by_n(&p, row.latest_n)?.ok_or_else(nf)?;
            (row, v, false)
        }
        Want::Number(p, n) => {
            let p = crate::api::canonical_pin(p).map_err(ApiError::plain)?.to_string();
            let row = s.db.pin(&p)?.ok_or_else(nf)?;
            let n = crate::api::canonical_number(n).map_err(ApiError::plain)?;
            let v = s.db.version_by_n(&p, n)?.ok_or_else(|| ApiError::not_found("version").plain())?;
            (row, v, true)
        }
        Want::Version(c) => {
            let c = crate::api::canonical_cid(c).map_err(ApiError::plain)?.to_string();
            let v = s.db.version_by_cid(&c)?.ok_or_else(|| ApiError::not_found("version").plain())?;
            let row = s.db.pin(&v.pin)?.ok_or_else(nf)?;
            (row, v, true)
        }
    };
    Ok((pin, v, fixed))
}

fn base_of(want: &Want, pin: &PinRow, v: &VersionRow) -> String {
    match want {
        Want::Latest(_) => format!("/p/{}", pin.id),
        Want::Number(..) => format!("/p/{}/v/{}", pin.id, v.n),
        Want::Version(_) => format!("/v/{}", v.cid),
    }
}

async fn serve(s: AppState, want: Want, query: Option<String>, headers: HeaderMap, force_raw: bool) -> ApiResult<Response> {
    let mode = if force_raw { Mode::Raw } else { Mode::Negotiated };
    serve_at(s, want, query, headers, mode, None, String::new()).await
}

/// Serve a version, or a path inside a repository version (`path` is
/// `Some` for `/files/…` and `/raw/…`, and for listings and bundles).
/// `ip` is the client's rate-limit key, for CAR streams.
async fn serve_at(s: AppState, want: Want, query: Option<String>, headers: HeaderMap, mode: Mode, path: Option<String>, ip: String) -> ApiResult<Response> {
    let page = mode == Mode::Negotiated && wants_html(&headers);
    let st = s.clone();
    match answer(s, want, query, headers, mode, path, ip).await {
        // A person gets a page that says it in words; the status is the same.
        Err(e) if page && e.status != StatusCode::BAD_REQUEST && e.status != StatusCode::TOO_MANY_REQUESTS => Ok(pages::error_page(&st, e.status)),
        r => r,
    }
}

async fn answer(s: AppState, want: Want, query: Option<String>, headers: HeaderMap, mode: Mode, path: Option<String>, ip: String) -> ApiResult<Response> {
    let force_raw = mode == Mode::Raw;
    let (has_key, key) = key_from_query(&query)?;
    let html = !force_raw && wants_html(&headers);
    let (pin, v, fixed) = resolve(&s, &want)?;
    // The newest version was removed but older ones remain: say so, and
    // point at the newest that remains instead of a bare 410.
    if !fixed && !pin.removed && v.removed && !s.db.denied(&[&pin.id])? {
        if let Some(r) = s.db.newest_remaining(&pin.id, v.n)? {
            let to = format!("/p/{}/v/{}{}", pin.id, r.n, if force_raw { "/raw" } else { "" });
            if html {
                return Ok(pages::removed_latest_page(&s, &pin, v.n, &r));
            }
            return Err(ApiError::gone(format!(
                "This pin's newest version {} was removed by its author. The newest version that remains is {to}",
                v.n
            ))
            .plain());
        }
    }
    if pin.removed || v.removed {
        return Err(ApiError::gone("this version was removed by its author").plain());
    }
    if s.db.denied(&[&pin.id, &v.cid, &v.content_cid])? {
        return Err(ApiError::denied().plain());
    }
    if mode == Mode::Car {
        let mut res = crate::car::serve(&s, &pin, &v, &headers, query.as_deref(), &ip).await?;
        version_headers(&s, &mut res, &pin, &v);
        return Ok(res);
    }
    if v.tree {
        let base = base_of(&want, &pin, &v);
        let req = browse::Req {
            pin: &pin,
            v: &v,
            base,
            path: path.unwrap_or_default(),
            mode,
            html,
            headers: &headers,
            query: query.as_deref(),
        };
        let mut res = browse::serve(&s, req).await?;
        version_headers(&s, &mut res, &pin, &v);
        // Path routes are never publicly cacheable (see browse.rs).
        let cache = if has_key { "no-store" } else { "private, no-cache" };
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
        if mode == Mode::Negotiated {
            res.headers_mut().insert(header::VARY, HeaderValue::from_static("Accept"));
        }
        return Ok(res);
    }
    if path.is_some() || matches!(mode, Mode::Ls | Mode::Bundle) {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "not_found", "This version is a single file, not a repository: it has no paths.").plain());
    }
    let content = s.store.get_block(&v.content_cid).await?.ok_or_else(|| ApiError::gone("content is no longer stored").plain())?;
    let vbytes = s.store.get_block(&v.cid).await?.ok_or_else(|| ApiError::internal("missing version record"))?;
    let pid = PinId::parse(&pin.id).map_err(ApiError::from)?;
    let record = verify::verify_version(&pid, &cids::parse(&v.cid)?, &vbytes)?;

    let opened = if !pin.private {
        Some(verify::open_public(&record, &content)?)
    } else if let Some(k) = key {
        let hbytes = s.store.get_block(&pin.head_cid).await?.ok_or_else(|| ApiError::internal("missing head record"))?;
        let head = kunai_core::records::HeadRecord::decode_verified(&cids::parse(&pin.head_cid)?, &hbytes)?;
        match verify::open_version(&head, &k, &record, &content) {
            Ok(o) => Some(o),
            Err(_) => {
                let mut e = ApiError::new(StatusCode::FORBIDDEN, "key", "This link's key does not open this pin. It may have been revoked.").plain();
                e.status = StatusCode::FORBIDDEN;
                return Err(e);
            }
        }
    } else {
        None
    };

    let mut res = if html {
        // One page of the version list: the newest, or `?before=<n>`, or
        // the page around the shown version when it is older than that.
        let before = match crate::api::query_param(query.as_deref(), "before") {
            Some(b) => Some(crate::api::canonical_number(b).map_err(ApiError::plain)?),
            None if v.n + pages::HISTORY_PAGE <= pin.latest_n => Some(v.n + pages::HISTORY_PAGE / 2),
            None => None,
        };
        let versions = s.db.versions_page(&pin.id, before, pages::HISTORY_PAGE)?;
        pages::pin_page(&s, PageCtx {
            pin: &pin,
            version: &v,
            versions: &versions,
            paged_from: before,
            opened: opened.as_ref(),
            server_decrypted: has_key,
        })
    } else {
        let Some(o) = opened else {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "key",
                "This pin is private. Its link needs the key: add ?k=<key> to the URL.",
            )
            .plain());
        };
        let mut r = o.text.into_response();
        let h = r.headers_mut();
        h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
        h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
        r
    };
    version_headers(&s, &mut res, &pin, &v);
    let h = res.headers_mut();
    let cache = if has_key {
        "no-store"
    } else if !force_raw {
        // Revalidated every time: a browser keeps its private cache, which no
        // purge reaches, and the page also shows "version n of latest".
        "private, no-cache"
    } else if fixed {
        IMMUTABLE
    } else {
        "public, max-age=30"
    };
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    if !force_raw {
        h.insert(header::VARY, HeaderValue::from_static("Accept"));
    }
    let _ = now();
    Ok(res)
}

fn version_headers(s: &AppState, res: &mut Response, pin: &PinRow, v: &VersionRow) {
    let h = res.headers_mut();
    let hv = |s: String| HeaderValue::from_str(&s).unwrap_or(HeaderValue::from_static(""));
    h.insert("kunai-pin", hv(pin.id.clone()));
    h.insert("kunai-version", hv(v.cid.clone()));
    let number = if v.n == pin.latest_n { format!("{}; latest", v.n) } else { format!("{}; latest={}", v.n, pin.latest_n) };
    h.insert("kunai-number", hv(number));
    h.insert("kunai-content", hv(v.content_cid.clone()));
    h.insert("kunai-permalink", hv(s.url(&format!("/v/{}", v.cid))));
    h.insert("kunai-labels", HeaderValue::from_static(""));
}

// Repository paths. `{*path}` arrives percent-decoded.
macro_rules! path_routes {
    ($($name:ident, $mode:expr, $with_path:expr);* $(;)?) => {
        pub mod pin_paths {
            use super::*;
            $(
                pub async fn $name(
                    State(s): State<AppState>,
                    Path(p): Path<Vec<(String, String)>>,
                    RawQuery(q): RawQuery,
                    h: HeaderMap,
                    addr: Option<Extension<ConnectInfo<SocketAddr>>>,
                ) -> ApiResult<Response> {
                    let ip = crate::api::client_ip(&s, &h, addr.map(|a| (a.0).0));
                    let get = |k: &str| p.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
                    let want = match (get("pin"), get("n"), get("cid")) {
                        (Some(pin), Some(n), _) => Want::Number(pin, n),
                        (Some(pin), None, _) => Want::Latest(pin),
                        (None, _, Some(c)) => Want::Version(c),
                        _ => return Err(ApiError::not_found("version").plain()),
                    };
                    let path = if $with_path { Some(get("path").unwrap_or_default()) } else { None };
                    serve_at(s, want, q, h, $mode, path.or(Some(String::new())), ip).await
                }
            )*
        }
    };
}

path_routes! {
    files, Mode::Negotiated, true;
    raw, Mode::Raw, true;
    ls, Mode::Ls, true;
    bundle, Mode::Bundle, false;
    car, Mode::Car, false;
}

pub async fn latest(State(s): State<AppState>, Path(pin): Path<String>, RawQuery(q): RawQuery, h: HeaderMap) -> ApiResult<Response> {
    serve(s, Want::Latest(pin), q, h, false).await
}
pub async fn latest_raw(State(s): State<AppState>, Path(pin): Path<String>, RawQuery(q): RawQuery, h: HeaderMap) -> ApiResult<Response> {
    serve(s, Want::Latest(pin), q, h, true).await
}
pub async fn number(State(s): State<AppState>, Path((pin, n)): Path<(String, String)>, RawQuery(q): RawQuery, h: HeaderMap) -> ApiResult<Response> {
    serve(s, Want::Number(pin, n), q, h, false).await
}
pub async fn number_raw(State(s): State<AppState>, Path((pin, n)): Path<(String, String)>, RawQuery(q): RawQuery, h: HeaderMap) -> ApiResult<Response> {
    serve(s, Want::Number(pin, n), q, h, true).await
}
pub async fn permanent(State(s): State<AppState>, Path(cid): Path<String>, RawQuery(q): RawQuery, h: HeaderMap) -> ApiResult<Response> {
    serve(s, Want::Version(cid), q, h, false).await
}
pub async fn permanent_raw(State(s): State<AppState>, Path(cid): Path<String>, RawQuery(q): RawQuery, h: HeaderMap) -> ApiResult<Response> {
    serve(s, Want::Version(cid), q, h, true).await
}

/// Instance-local short alias: redirects to the latest link. The query
/// string is carried over (a `?k=` key is used for nothing else); browsers
/// carry a `#k=` fragment across the redirect themselves.
pub async fn alias(State(s): State<AppState>, Path(alias): Path<String>, RawQuery(q): RawQuery) -> ApiResult<Response> {
    let pin = s.db.alias(&alias)?.ok_or_else(|| ApiError::not_found("alias").plain())?;
    let mut loc = format!("/p/{pin}");
    if let Some(q) = &q {
        loc.push('?');
        loc.push_str(q);
    }
    let mut r = (StatusCode::FOUND, [(header::LOCATION, loc)]).into_response();
    let cache = if q.as_deref().is_some_and(|q| q.contains("k=")) { "no-store" } else { "public, max-age=300" };
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    Ok(r)
}
