//! Server-rendered pages. Minimal until milestone 5.

use crate::db::{PinRow, VersionRow};
use crate::state::AppState;
use axum::extract::Path;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use kunai_core::verify::Opened;

pub struct PageCtx<'a> {
    pub pin: &'a PinRow,
    pub version: &'a VersionRow,
    pub versions: &'a [VersionRow],
    pub opened: Option<&'a Opened>,
    pub server_decrypted: bool,
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

pub fn pin_page(_s: &AppState, c: PageCtx) -> Response {
    let body = match c.opened {
        Some(o) => format!("<pre>{}</pre>", esc(&String::from_utf8_lossy(&o.text))),
        None => "<p>This pin is private.</p>".into(),
    };
    Html(format!("<!doctype html><meta charset=utf-8><title>kunai</title><p>{} v{}</p>{body}", esc(&c.pin.id), c.version.n)).into_response()
}

pub async fn editor() -> Response {
    Html("<!doctype html><meta charset=utf-8><title>kunai</title><p>kunai</p>").into_response()
}

pub async fn me() -> Response {
    editor().await
}

pub async fn asset(Path(_f): Path<String>) -> Response {
    let mut r = StatusCode::NOT_FOUND.into_response();
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}
