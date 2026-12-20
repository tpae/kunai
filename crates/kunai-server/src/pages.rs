//! Server-rendered pages and the static assets they load. No inline
//! scripts or styles: the content security policy allows neither.

use crate::db::{PinRow, VersionRow};
use crate::state::AppState;
use axum::extract::{Path, RawQuery};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{Html as AxumHtml, IntoResponse, Response};
use kunai_core::verify::Opened;
use maud::{DOCTYPE, Html as Markup, html};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::OnceLock;

struct Asset {
    bytes: &'static [u8],
    ctype: &'static str,
}

fn assets() -> &'static HashMap<&'static str, (Asset, String)> {
    static A: OnceLock<HashMap<&'static str, (Asset, String)>> = OnceLock::new();
    A.get_or_init(|| {
        let list: Vec<(&str, Asset)> = vec![
            ("app.js", Asset { bytes: include_bytes!("../static/app.js"), ctype: "text/javascript; charset=utf-8" }),
            ("kunai.js", Asset { bytes: include_bytes!("../static/kunai.js"), ctype: "text/javascript; charset=utf-8" }),
            ("kunai_wasm.js", Asset { bytes: include_bytes!("../static/kunai_wasm.js"), ctype: "text/javascript; charset=utf-8" }),
            ("kunai_wasm_bg.wasm", Asset { bytes: include_bytes!("../static/kunai_wasm_bg.wasm"), ctype: "application/wasm" }),
            ("style.css", Asset { bytes: include_bytes!("../static/style.css"), ctype: "text/css; charset=utf-8" }),
        ];
        list.into_iter()
            .map(|(n, a)| {
                let h = Sha256::digest(a.bytes);
                let v = h[..6].iter().map(|b| format!("{b:02x}")).collect::<String>();
                (n, (a, v))
            })
            .collect()
    })
}

/// `/static/<name>?v=<content hash>`, so asset URLs can be cached forever.
pub fn asset_url(name: &str) -> String {
    match assets().get(name) {
        Some((_, v)) => format!("/static/{name}?v={v}"),
        None => format!("/static/{name}"),
    }
}

pub async fn asset(Path(name): Path<String>, RawQuery(q): RawQuery) -> Response {
    let Some((a, v)) = assets().get(name.as_str()) else {
        return (StatusCode::NOT_FOUND, "not found\n").into_response();
    };
    let mut r = a.bytes.into_response();
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(a.ctype));
    let versioned = q.as_deref() == Some(&format!("v={v}"));
    let cache = if versioned { "public, max-age=31536000, immutable" } else { "public, max-age=300" };
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    r
}

pub fn layout(title: &str, page: &str, body: Markup) -> Markup {
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="referrer" content="no-referrer";
                title { (title) }
                link rel="stylesheet" href=(asset_url("style.css"));
                script type="module" src=(asset_url("app.js")) {}
            }
            body data-page=(page) {
                header.top {
                    a.brand href="/" { "kunai" }
                    nav { a href="/" { "New pin" } " " a href="/me" { "Your pins" } }
                }
                main { (body) }
            }
        }
    }
}

fn page(m: Markup) -> Response {
    let mut r = AxumHtml(m.into_string()).into_response();
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    r
}

pub async fn editor() -> Response {
    page(layout("kunai", "editor", html! {
        form #publish-form {
            div.row {
                input #title type="text" placeholder="Title (optional)" autocomplete="off";
                select #lang aria-label="Language" {}
                label.vis { input #public type="checkbox"; " Public" }
                button #publish type="submit" { "Publish" }
            }
            div #editor-mount {}
            textarea #text name="text" autofocus spellcheck="false" placeholder="Paste or write. Pins are private by default: only people with the link can read them." {}
            div #warnings hidden {}
            div #diff hidden {}
        }
        section #sealed hidden {}
    }))
}

pub async fn me() -> Response {
    page(layout("Your pins · kunai", "me", html! {
        h1 { "Your pins" }
        section #ownership { p { "Loading…" } }
        section #pins {}
        section.keys {
            h2 { "Your key" }
            p { "Every pin you publish is signed by a key derived from one secret seed. It never leaves this device unless you export it or protect it with a passkey." }
            div.row {
                button #passkey-create type="button" { "Protect with a passkey" }
                button #passkey-restore type="button" { "Restore from a passkey" }
                button #seed-export type="button" { "Export key file" }
                label.button { "Import key file" input #seed-import type="file" accept=".txt,text/plain" hidden; }
            }
            p #key-status role="status" {}
        }
    }))
}

pub struct PageCtx<'a> {
    pub pin: &'a PinRow,
    pub version: &'a VersionRow,
    pub versions: &'a [VersionRow],
    pub opened: Option<&'a Opened>,
    pub server_decrypted: bool,
}

pub fn pin_page(_s: &AppState, c: PageCtx) -> Response {
    let body = html! {
        article #pin data-pin=(c.pin.id) data-version=(c.version.cid) data-private=(c.pin.private) {
            @match c.opened {
                Some(o) => pre.content { (String::from_utf8_lossy(&o.text)) },
                None => div #private-content { p { "This pin is private." } },
            }
        }
    };
    page(layout("kunai", "pin", body))
}
