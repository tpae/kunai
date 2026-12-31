//! A pin's own address, `/p/<pin id>` or `/v/<version CID>`: every pin is
//! private, so this says so and nothing else. The answer is the same whether
//! or not such a pin exists. In its owner's browser the page opens the pin
//! with the owner's key, on the device.
//!
//! One exception: what the instance removed says so (D248).

use crate::error::ApiError;
use crate::pages;
use crate::state::AppState;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

pub const PRIVATE: &str = "this pin is private. Its owner can create a share link for it.";

/// A browser. The fetch tools of agents take HTML too, but name markdown, which
/// no browser does: they get the text itself and not a page around it (D427).
pub fn wants_html(h: &HeaderMap) -> bool {
    !wants_markdown(h) && h.get(header::ACCEPT).and_then(|v| v.to_str().ok()).is_some_and(|a| a.contains("text/html"))
}

pub fn wants_markdown(h: &HeaderMap) -> bool {
    h.get(header::ACCEPT).and_then(|v| v.to_str().ok()).is_some_and(|a| a.contains("text/markdown"))
}

/// Whether the instance removed the pin or version at this address, by its
/// first part.
fn by_instance(s: &AppState, path: &str) -> anyhow::Result<Option<&'static str>> {
    let (kind, rest) = path.trim_start_matches('/').split_once('/').unwrap_or_default();
    let id = rest.split('/').next().unwrap_or_default();
    let (pin, what) = match kind {
        "p" => (id.to_string(), "pin"),
        _ => match s.db.version_by_cid(id)? {
            Some(v) if v.by_instance || s.db.denied(&[&v.cid])? => return Ok(Some("version")),
            Some(v) => (v.pin, "pin"),
            None => return Ok(None),
        },
    };
    let gone = s.db.pin(&pin)?.is_some_and(|p| p.by_instance) || s.db.denied(&[&pin])?;
    Ok(gone.then_some(what))
}

pub async fn private(State(s): State<AppState>, uri: axum::http::Uri, h: HeaderMap) -> Response {
    if let Some(what) = by_instance(&s, uri.path()).unwrap_or_default() {
        let mut r = if wants_html(&h) { pages::removed(&s, what) } else { ApiError::removed(what, true).plain().into_response() };
        r.headers_mut().insert(header::VARY, HeaderValue::from_static("Accept"));
        return r;
    }
    let mut r = if wants_html(&h) { pages::own_page(&s) } else { format!("{PRIVATE}\n").into_response() };
    *r.status_mut() = StatusCode::FORBIDDEN;
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r.headers_mut().insert(header::VARY, HeaderValue::from_static("Accept"));
    r
}
