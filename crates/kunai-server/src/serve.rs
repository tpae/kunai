//! A pin's own address, `/p/<pin id>` or `/v/<version CID>`: every pin is
//! private, so this says so and nothing else. The answer is the same whether
//! or not such a pin exists. In its owner's browser the page opens the pin
//! with the owner's key, on the device.

use crate::pages;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

pub const PRIVATE: &str = "this pin is private. Its owner can create a share link for it.";

pub fn wants_html(h: &HeaderMap) -> bool {
    h.get(header::ACCEPT).and_then(|v| v.to_str().ok()).is_some_and(|a| a.contains("text/html"))
}

pub async fn private(axum::extract::State(s): axum::extract::State<crate::state::AppState>, h: HeaderMap) -> Response {
    let mut r = if wants_html(&h) { pages::own_page(&s) } else { format!("{PRIVATE}\n").into_response() };
    *r.status_mut() = StatusCode::FORBIDDEN;
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r.headers_mut().insert(header::VARY, HeaderValue::from_static("Accept"));
    r
}
