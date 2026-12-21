//! Server-rendered pages and the static assets they load. No inline
//! scripts or styles: the content security policy allows neither.

use crate::db::{PinRow, VersionRow};
use crate::state::AppState;
use axum::extract::Path;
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

const JS: &str = "text/javascript; charset=utf-8";

/// Every static asset, and one hash over all of them. Assets are served at
/// `/static/<build>/<name>`, so a page and every module it imports (relative
/// imports stay inside the same build directory) always come from the same
/// build, and all of them can be cached forever.
fn assets() -> &'static (HashMap<&'static str, Asset>, String) {
    static A: OnceLock<(HashMap<&'static str, Asset>, String)> = OnceLock::new();
    A.get_or_init(|| {
        let hl: &'static str = Box::leak(kunai_render::highlight_css().into_boxed_str());
        let list: Vec<(&str, Asset)> = vec![
            ("app.js", Asset { bytes: include_bytes!("../static/app.js"), ctype: JS }),
            ("kunai.js", Asset { bytes: include_bytes!("../static/kunai.js"), ctype: JS }),
            ("kunai_wasm.js", Asset { bytes: include_bytes!("../static/kunai_wasm.js"), ctype: JS }),
            ("kunai_wasm_bg.wasm", Asset { bytes: include_bytes!("../static/kunai_wasm_bg.wasm"), ctype: "application/wasm" }),
            ("kunai_render_wasm.js", Asset { bytes: include_bytes!("../static/kunai_render_wasm.js"), ctype: JS }),
            ("kunai_render_wasm_bg.wasm", Asset { bytes: include_bytes!("../static/kunai_render_wasm_bg.wasm"), ctype: "application/wasm" }),
            ("editor.js", Asset { bytes: include_bytes!("../static/editor.js"), ctype: JS }),
            ("editor.js.licenses.txt", Asset { bytes: include_bytes!("../static/editor.js.licenses.txt"), ctype: "text/plain; charset=utf-8" }),
            ("style.css", Asset { bytes: include_bytes!("../static/style.css"), ctype: "text/css; charset=utf-8" }),
            ("hl.css", Asset { bytes: hl.as_bytes(), ctype: "text/css; charset=utf-8" }),
        ];
        let mut h = Sha256::new();
        for (n, a) in &list {
            h.update((n.len() as u64).to_be_bytes());
            h.update(n.as_bytes());
            h.update((a.bytes.len() as u64).to_be_bytes());
            h.update(a.bytes);
        }
        let build = h.finalize()[..8].iter().map(|b| format!("{b:02x}")).collect::<String>();
        (list.into_iter().collect(), build)
    })
}

pub fn build_id() -> &'static str {
    &assets().1
}

/// `/static/<build>/<name>`.
pub fn asset_url(name: &str) -> String {
    format!("/static/{}/{name}", build_id())
}

fn serve_asset(name: &str, immutable: bool) -> Response {
    let Some(a) = assets().0.get(name) else {
        return (StatusCode::NOT_FOUND, "not found\n").into_response();
    };
    let mut r = a.bytes.into_response();
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(a.ctype));
    let cache = if immutable { "public, max-age=31536000, immutable" } else { "no-cache" };
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    r
}

/// `/static/<build>/<name>`: immutable when `<build>` is this build. A page
/// from an older build still gets this build's files, uncached.
pub async fn asset(Path((build, name)): Path<(String, String)>) -> Response {
    serve_asset(&name, build == build_id())
}

/// `/static/<name>`: the current build, never cached. For tools and tests.
pub async fn asset_unversioned(Path(name): Path<String>) -> Response {
    serve_asset(&name, false)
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
                link rel="stylesheet" href=(asset_url("hl.css"));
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
        section #new-version hidden {}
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
        p.muted.small { "Editor: CodeMirror (" a href=(asset_url("editor.js.licenses.txt")) { "licenses" } ")." }
    }))
}

pub async fn me() -> Response {
    page(layout("Your pins · kunai", "me", html! {
        h1 { "Your pins" }
        section #ownership { p { "Loading…" } }
        section #plan {}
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

/// Versions listed per page on the pin page.
pub const HISTORY_PAGE: u64 = 50;

pub struct PageCtx<'a> {
    pub pin: &'a PinRow,
    pub version: &'a VersionRow,
    /// One page of the history, newest first.
    pub versions: &'a [VersionRow],
    /// The `before` this page starts at; None for the newest page.
    pub paged_from: Option<u64>,
    pub opened: Option<&'a Opened>,
    pub server_decrypted: bool,
}

/// `2026-12-21 14:03 UTC`, without a date library.
pub fn utc(ts: u64) -> String {
    let (days, secs) = ((ts / 86_400) as i64, ts % 86_400);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02} UTC", secs / 3600, secs / 60 % 60)
}

/// The pin page. Public pins, and private pins opened with `?k=`, are
/// rendered here. Without a key the content area is left for the browser,
/// which decrypts with a `#k=` key or the owner's own key. Links marked
/// `keep-key` get the page's key (query or fragment) added in the browser,
/// so the server never writes a key into a page.
/// `/p/<pin>` when the newest version was removed and an older one remains.
/// 410, like a removed version, but with a link to the newest that remains.
/// `no-store`: the next publish or unpin changes it.
pub fn removed_latest_page(pin: &PinRow, removed_n: u64, remaining: &VersionRow) -> Response {
    let body = html! {
        article #removed-latest data-pin=(pin.id) {
            h1 { "Version " (removed_n) " was removed" }
            p #removed-notice {
                "Version " (removed_n) " of this pin was removed by its author. It was the newest version. "
                "The " a.keep-key #newest-remaining href={ "/p/" (pin.id) "/v/" (remaining.n) } {
                    "newest version that remains (version " (remaining.n) ")"
                }
                " is still available."
            }
        }
    };
    let mut r = page(layout("Version removed · kunai", "removed", body));
    *r.status_mut() = StatusCode::GONE;
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

pub fn pin_page(_s: &AppState, c: PageCtx) -> Response {
    let (pin, v) = (c.pin, c.version);
    let title = c
        .opened
        .and_then(|o| o.meta.title.clone())
        .or_else(|| if pin.private { None } else { v.title.clone() })
        .unwrap_or_else(|| "Untitled pin".into());
    let lang = c.opened.map(|o| kunai_core::lang::lang_of(&o.meta).to_string()).or_else(|| v.lang.clone()).unwrap_or_else(|| "text".into());
    let latest = v.n == pin.latest_n;
    let mut history: Vec<&VersionRow> = c.versions.iter().collect();
    history.sort_by(|a, b| b.n.cmp(&a.n)); // newest first
    let body = html! {
        article #pin data-pin=(pin.id) data-version=(v.cid) data-content=(v.content_cid) data-n=(v.n)
            data-latest=(pin.latest_n) data-private=(pin.private) data-lang=(lang) data-server-decrypted=(c.server_decrypted) {
            header.meta-bar {
                h1 #pin-title { (title) }
                span.muted #version-label {
                    "Version " (v.n) " of " (pin.latest_n) " · " time datetime=(v.created) { (utc(v.created)) }
                    " · " (if pin.private { "private" } else { "public" })
                }
            }
            @if !latest {
                p.notice #newer {
                    "This is an older version. "
                    a.keep-key href={ "/p/" (pin.id) } { "See the latest (version " (pin.latest_n) ")" }
                }
            }
            details #verified .verified.panel {
                summary { span #verified-status { "Not yet checked: verification runs in your browser" } }
                dl #verified-body {
                    dt { "Signer key (pin ID)" } dd.link { (pin.id) }
                    dt { "Version record" } dd.link { (v.cid) }
                    dt { "Content" } dd.link { (v.content_cid) }
                }
                p #verified-steps.muted { "Without JavaScript these are the server's word. With it, your browser fetches the raw blocks and checks every signature and hash itself." }
                p #freshness.muted {
                    "Freshness is the instance's word: signatures prove who wrote each version, not that no newer one exists. "
                    "This browser remembers the newest sequence it has verified for this pin and refuses an older one."
                }
            }
            section #content {
                @match c.opened {
                    Some(o) => div.rendered #rendered { (Markup::from_already_escaped(kunai_render::render(&String::from_utf8_lossy(&o.text), &lang))) },
                    None => div #locked {
                        p { "This pin is private. Its link carries the key: " code { "?k=…" } " or " code { "#k=…" } ". Without the key, kunai cannot read it either." }
                    },
                }
            }
            nav.row.actions {
                a.keep-key #raw-link href={ "/p/" (pin.id) "/v/" (v.n) "/raw" } { "Raw" }
                a.keep-key #permalink href={ "/v/" (v.cid) } { "Permanent link" }
                span #owner-actions {}
            }
            section #history {
                h2 { "Versions" }
                @if c.paged_from.is_some_and(|b| b <= pin.latest_n) {
                    p { a.keep-key #newer-versions href={ "/p/" (pin.id) } { "Newest versions" } }
                }
                ol reversed start=(history.first().map(|x| x.n).unwrap_or(0)) {
                    @for x in &history {
                        li data-n=(x.n) data-cid=(x.cid) {
                            @if x.removed {
                                "Version " (x.n) " · removed by its author"
                            } @else {
                                a.keep-key href={ "/p/" (pin.id) "/v/" (x.n) } { "Version " (x.n) }
                                " · " (utc(x.created))
                                @if x.n == v.n { " · " strong { "shown" } }
                            }
                        }
                    }
                }
                @if let Some(last) = history.last().filter(|l| l.n > 1 && history.len() as u64 == HISTORY_PAGE) {
                    p { a.keep-key #older-versions href={ "/p/" (pin.id) "?before=" (last.n) } { "Older versions" } }
                }
            }
        }
    };
    page(layout(&format!("{title} · kunai"), "pin", body))
}

/// What a repository page shows at its path.
pub enum RepoView {
    /// A private repository: the browser opens it with the link's key.
    Locked,
    Dir(Vec<kunai_core::tree::Child>),
    /// A file or symlink; `text` when it is shown as text.
    File { child: kunai_core::tree::Child, text: Option<String> },
}

pub struct RepoCtx<'a> {
    pub pin: &'a PinRow,
    pub version: &'a VersionRow,
    pub versions: &'a [VersionRow],
    pub paged_from: Option<u64>,
    /// The version part of the URL: `/p/<pin>`, `/p/<pin>/v/<n>` or `/v/<cid>`.
    pub base: &'a str,
    /// The path inside the version, `""` for the root.
    pub path: &'a str,
    pub view: RepoView,
}

pub fn human_size(n: u64) -> String {
    const U: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let (mut v, mut i) = (n as f64, 0);
    while v >= 1024.0 && i + 1 < U.len() {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{n} B") } else { format!("{v:.1} {}", U[i]) }
}

/// A repository page: the listing of a directory or a file, one path at a
/// time. Public repositories are rendered here; a private one is left to
/// the browser, which opens it with the `#k=` key. The browser checks the
/// shown path from the signed root in the verified panel either way.
pub fn repo_page(c: RepoCtx) -> Response {
    use kunai_core::links::encode_path;
    use kunai_core::tree::Kind;
    let (pin, v) = (c.pin, c.version);
    let title = if pin.private { None } else { v.title.clone() }.unwrap_or_else(|| "Untitled repository".into());
    let latest = v.n == pin.latest_n;
    let file_url = |p: &str| if p.is_empty() { c.base.to_string() } else { format!("{}/files/{}", c.base, encode_path(p)) };
    let raw_url = |p: &str| if p.is_empty() { format!("{}/raw", c.base) } else { format!("{}/raw/{}", c.base, encode_path(p)) };
    let join = |name: &str| if c.path.is_empty() { name.to_string() } else { format!("{}/{name}", c.path) };
    let segs: Vec<&str> = c.path.split('/').filter(|s| !s.is_empty()).collect();
    let mut history: Vec<&VersionRow> = c.versions.iter().collect();
    history.sort_by(|a, b| b.n.cmp(&a.n));
    let body = html! {
        article #pin .repo data-pin=(pin.id) data-version=(v.cid) data-content=(v.content_cid) data-tree=(v.content_cid)
            data-n=(v.n) data-latest=(pin.latest_n) data-private=(pin.private) data-repo="true"
            data-base=(c.base) data-path=(c.path) data-server-decrypted="false" {
            header.meta-bar {
                h1 #pin-title { (title) }
                span.muted #version-label {
                    "Version " (v.n) " of " (pin.latest_n) " · " time datetime=(v.created) { (utc(v.created)) }
                    " · " (if pin.private { "private" } else { "public" }) " repository"
                    @if let (Some(f), Some(b)) = (v.files, v.bytes) { @if !pin.private { " · " (f) " files, " (human_size(b)) } }
                }
            }
            @if !latest {
                p.notice #newer {
                    "This is an older version. "
                    a.keep-key href={ "/p/" (pin.id) (if c.path.is_empty() { String::new() } else { format!("/files/{}", encode_path(c.path)) }) } { "See the latest (version " (pin.latest_n) ")" }
                }
            }
            nav #crumbs .crumbs {
                a.keep-key href=(file_url("")) { "root" }
                @for (i, s) in segs.iter().enumerate() {
                    " / " a.keep-key href=(file_url(&segs[..=i].join("/"))) { (s) }
                }
            }
            details #verified .verified.panel {
                summary { span #verified-status { "Not yet checked: verification runs in your browser" } }
                dl #verified-body {
                    dt { "Signer key (pin ID)" } dd.link { (pin.id) }
                    dt { "Version record" } dd.link { (v.cid) }
                    dt { "Root tree" } dd.link { (v.content_cid) }
                    dt { "Path" } dd #verified-path { "/" (c.path) }
                }
                p #verified-steps.muted { "Without JavaScript these are the server's word. With it, your browser fetches the blocks on this path and checks the version's signature, every hash from the root down, each directory's git tree ID and the file's git blob ID itself." }
            }
            section #content {
                @match &c.view {
                    RepoView::Locked => div #locked {
                        p { "This repository is private. Its link carries the key as " code { "#k=…" } ": your browser opens it, and kunai cannot read it." }
                    },
                    RepoView::Dir(children) => {
                        @if children.is_empty() { p.muted { "This directory is empty." } }
                        @else {
                            table #listing .listing {
                                thead { tr { th { "Name" } th { "Size" } } }
                                tbody {
                                    @for ch in children {
                                        tr data-kind=(ch.entry.kind.as_str()) data-name=(ch.entry.name) {
                                            td {
                                                @match ch.entry.kind {
                                                    Kind::Dir => a.keep-key.dir href=(file_url(&join(&ch.entry.name))) { (ch.entry.name) "/" },
                                                    Kind::Gitlink => span.gitlink { (ch.entry.name) " (submodule)" },
                                                    Kind::Symlink => a.keep-key.symlink href=(file_url(&join(&ch.entry.name))) { (ch.entry.name) " →" },
                                                    _ => a.keep-key href=(file_url(&join(&ch.entry.name))) { (ch.entry.name) },
                                                }
                                            }
                                            td.size { @if ch.entry.kind != Kind::Dir && ch.entry.kind != Kind::Gitlink { (human_size(ch.entry.size)) } }
                                        }
                                    }
                                }
                            }
                        }
                    },
                    RepoView::File { child, text } => {
                        @match (child.entry.kind, text) {
                            (Kind::Symlink, Some(t)) => p #symlink { "Symbolic link to " code { (t) } },
                            (Kind::Gitlink, _) => p { "A submodule. Its content is not part of this repository." },
                            (_, Some(t)) => div.rendered #rendered data-lang=(kunai_core::lang::for_file(&child.entry.name, t)) {
                                (Markup::from_already_escaped(kunai_render::render(t, kunai_core::lang::for_file(&child.entry.name, t))))
                            },
                            (_, None) => div #binary {
                                p { "Binary file, " (human_size(child.entry.size)) ". It is not shown here." }
                                p { a.keep-key.button #download href=(raw_url(c.path)) { "Download" } }
                            },
                        }
                    },
                }
            }
            nav.row.actions {
                @if !pin.private {
                    a.keep-key #raw-link href=(raw_url(c.path)) { "Raw" }
                    a.keep-key #bundle-link href={ (c.base) "/bundle" } { "Download all (tar)" }
                }
                a.keep-key #permalink href=(format!("/v/{}{}", v.cid, if c.path.is_empty() { String::new() } else { format!("/files/{}", encode_path(c.path)) })) { "Permanent link" }
                span #owner-actions {}
            }
            section #history {
                h2 { "Versions" }
                @if c.paged_from.is_some_and(|b| b <= pin.latest_n) {
                    p { a.keep-key #newer-versions href={ "/p/" (pin.id) } { "Newest versions" } }
                }
                ol reversed start=(history.first().map(|x| x.n).unwrap_or(0)) {
                    @for x in &history {
                        li data-n=(x.n) data-cid=(x.cid) {
                            @if x.removed {
                                "Version " (x.n) " · removed by its author"
                            } @else {
                                a.keep-key href={ "/p/" (pin.id) "/v/" (x.n) (if c.path.is_empty() { String::new() } else { format!("/files/{}", encode_path(c.path)) }) } { "Version " (x.n) }
                                " · " (utc(x.created))
                                @if x.n == v.n { " · " strong { "shown" } }
                            }
                        }
                    }
                }
                @if let Some(last) = history.last().filter(|l| l.n > 1 && history.len() as u64 == HISTORY_PAGE) {
                    p { a.keep-key #older-versions href={ "/p/" (pin.id) "?before=" (last.n) } { "Older versions" } }
                }
            }
        }
    };
    page(layout(&format!("{title} · kunai"), "pin", body))
}
