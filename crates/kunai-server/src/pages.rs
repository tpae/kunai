//! Server-rendered pages and the static assets they load. No inline
//! scripts or styles: the content security policy allows neither.

use crate::db::{PinRow, VersionRow};
use crate::state::AppState;
use axum::extract::{Path, State};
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
        let list: Vec<(&str, Asset)> = vec![
            ("theme.js", Asset { bytes: include_bytes!("../static/theme.js"), ctype: JS }),
            ("app.js", Asset { bytes: include_bytes!("../static/app.js"), ctype: JS }),
            ("ui.js", Asset { bytes: include_bytes!("../static/ui.js"), ctype: JS }),
            ("shell.js", Asset { bytes: include_bytes!("../static/shell.js"), ctype: JS }),
            ("compose.js", Asset { bytes: include_bytes!("../static/compose.js"), ctype: JS }),
            ("folder.js", Asset { bytes: include_bytes!("../static/folder.js"), ctype: JS }),
            ("seal.js", Asset { bytes: include_bytes!("../static/seal.js"), ctype: JS }),
            ("pin.js", Asset { bytes: include_bytes!("../static/pin.js"), ctype: JS }),
            ("account.js", Asset { bytes: include_bytes!("../static/account.js"), ctype: JS }),
            ("kunai.js", Asset { bytes: include_bytes!("../static/kunai.js"), ctype: JS }),
            ("kunai_wasm.js", Asset { bytes: include_bytes!("../static/kunai_wasm.js"), ctype: JS }),
            ("kunai_render_wasm.js", Asset { bytes: include_bytes!("../static/kunai_render_wasm.js"), ctype: JS }),
            ("kunai_pick_wasm.js", Asset { bytes: include_bytes!("../static/kunai_pick_wasm.js"), ctype: JS }),
            ("kunai_wasm_bg.wasm", Asset { bytes: include_bytes!("../static/kunai_wasm_bg.wasm"), ctype: "application/wasm" }),
            ("kunai_render_wasm_bg.wasm", Asset { bytes: include_bytes!("../static/kunai_render_wasm_bg.wasm"), ctype: "application/wasm" }),
            ("kunai_pick_wasm_bg.wasm", Asset { bytes: include_bytes!("../static/kunai_pick_wasm_bg.wasm"), ctype: "application/wasm" }),
            ("style.css", Asset { bytes: include_bytes!("../static/style.css"), ctype: "text/css; charset=utf-8" }),
            ("space-grotesk-latin-wght-normal.woff2", Asset { bytes: include_bytes!("../static/fonts/space-grotesk-latin-wght-normal.woff2"), ctype: "font/woff2" }),
            ("space-grotesk-latin-ext-wght-normal.woff2", Asset { bytes: include_bytes!("../static/fonts/space-grotesk-latin-ext-wght-normal.woff2"), ctype: "font/woff2" }),
            ("jetbrains-mono-latin-wght-normal.woff2", Asset { bytes: include_bytes!("../static/fonts/jetbrains-mono-latin-wght-normal.woff2"), ctype: "font/woff2" }),
            ("jetbrains-mono-latin-ext-wght-normal.woff2", Asset { bytes: include_bytes!("../static/fonts/jetbrains-mono-latin-ext-wght-normal.woff2"), ctype: "font/woff2" }),
            ("fonts.licenses.txt", Asset { bytes: include_bytes!("../static/fonts/licenses.txt"), ctype: "text/plain; charset=utf-8" }),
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

/// The icons of the app, as one hidden sprite: `<use href="#i-plus">`.
const SPRITE: &str = include_str!("../static/icons.svg");

pub const SOURCE_URL: &str = "https://github.com/tpae/kunai";

fn icon(name: &str, size: u32) -> Markup {
    html! { svg width=(size) height=(size) aria-hidden="true" { use href={ "#i-" (name) } {} } }
}

/// An icon that carries meaning of its own.
fn icon_labelled(name: &str, size: u32, label: &str) -> Markup {
    html! { svg.dim width=(size) height=(size) role="img" aria-label=(label) { use href={ "#i-" (name) } {} } }
}

fn vis_icon(private: bool, size: u32) -> Markup {
    if private { icon_labelled("lock", size, "Private") } else { icon_labelled("globe", size, "Public") }
}

fn kind_icon(kind: &str) -> &'static str {
    match kind {
        "code" => "code",
        "html" => "win",
        "data" => "tbl",
        "folder" => "folder",
        _ => "doc",
    }
}

/// `k51q…9fq2`.
pub fn short_key(k: &str) -> String {
    if k.len() <= 9 { k.into() } else { format!("{}…{}", &k[..4], &k[k.len() - 4..]) }
}

/// One page of the app: the side panel, the phone's top bar and `main`.
/// Everything is a real link or a real button; scripts add the behaviour.
/// `data-*` on `<body>` tells the scripts what the instance says about itself.
pub fn shell(s: &AppState, title: &str, page: &str, main: Markup) -> Markup {
    let (plan, limits) = s.plans.resolve(None);
    html! {
        (DOCTYPE)
        html lang="en" data-theme="auto" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="referrer" content="no-referrer";
                meta name="color-scheme" content="dark light";
                title { (title) }
                link rel="icon" href="data:,";
                // Before the style sheet: sets the chosen theme without a flash.
                script src=(asset_url("theme.js")) {}
                link rel="preload" as="font" type="font/woff2" crossorigin="anonymous" href=(asset_url("space-grotesk-latin-wght-normal.woff2"));
                link rel="stylesheet" href=(asset_url("style.css"));
                script type="module" src=(asset_url("app.js")) {}
            }
            body data-page=(page) data-plan=(plan) data-limits=(crate::plans::limits_json(&limits).to_string()) data-install=(s.cfg.install_command) {
                (Markup::from_already_escaped(SPRITE.into()))
                a.skip href="#main" { "Skip to the content" }
                (side_shut())
                (side_open(s))
                header.mtop {
                    a.home href="/" aria-label="kunai, home" { (icon("mk", 30)) }
                    a.mnew href="/" aria-label="New pin" { (icon("plus", 20)) }
                    a.macc href="/me" aria-label="Account" { span.disc { (icon("key", 18)) } }
                }
                (main)
            }
        }
    }
}

fn side_shut() -> Markup {
    html! {
        nav.side.shut aria-label="Kunai" {
            a.ib.home href="/" aria-label="kunai, home" title="Home" { (icon("mk", 28)) }
            button.ib.js type="button" data-do="side" aria-label="Open sidebar" title="Open sidebar" { (icon("panell", 18)) }
            a.ib.new href="/" data-do="new" aria-label="New pin" title="New pin" { (icon("plus", 20)) }
            button.ib.js type="button" data-do="search" aria-label="Search" title="Search" { (icon("search", 18)) }
            button.ib.js #rail-pins type="button" data-do="side" aria-label="Pins" title="Pins" { (icon("grid", 18)) span.badge aria-hidden="true" hidden {} }
            span.grow {}
            (theme_button())
            a.ib href="/cli" aria-label="Get the CLI" title="Get the CLI" { (icon("term", 18)) }
            a.ib href="/about" aria-label="About Kunai" title="About Kunai" { (icon("info", 18)) }
            a.ib href=(SOURCE_URL) aria-label="Open source on GitHub" title="Open source on GitHub" { (icon("branch", 18)) }
            a.ib.out href="/signin" aria-label="Sign in" title="Sign in" data-when="out" { (icon("key", 18)) }
            a.ib href="/me" aria-label="Account" title="Account" data-when="in" hidden { span.disc { (icon("key", 17)) } }
        }
    }
}

fn theme_button() -> Markup {
    html! {
        button.ib.js type="button" data-do="theme" aria-label="Switch theme" title="Switch theme" {
            span.to-light { (icon("sun", 18)) } span.to-dark { (icon("moon", 18)) }
        }
    }
}

fn side_open(s: &AppState) -> Markup {
    html! {
        aside.side.open #sidebar aria-label="Your pins" {
            div.top {
                a.logo href="/" aria-label="kunai, home" { svg width="96" height="24" aria-hidden="true" { use href="#i-lk" {} } }
                (theme_button())
                button.ib.js type="button" data-do="side" aria-label="Collapse sidebar" title="Collapse sidebar" { (icon("panell", 18)) }
            }
            div.tools {
                a.newpin href="/" data-do="new" { (icon("mk", 20)) "New pin" kbd data-key="new" {} }
                div.search { (icon("search", 16)) label.vh for="q" { "Search pins" } input #q type="search" placeholder="Search" autocomplete="off" spellcheck="false"; kbd data-key="search" {} }
            }
            div.lists {
                section #mine hidden {
                    h2.cap { "Your pins" span #mine-count {} }
                    ul #mine-list {}
                    p #mine-empty hidden { "Nothing pinned yet. Your pins will show up here." }
                    p #mine-none hidden { (icon_labelled("search", 22, "Nothing found")) }
                }
                @if !s.official.pins.is_empty() {
                    section #official data-when="out" {
                        h2.cap { "Official" }
                        ul {
                            @for p in &s.official.pins {
                                li { a href={ "/p/" (p.pin) } { (icon("mk", 18)) span.name { (p.name) } (badge()) } }
                            }
                        }
                    }
                }
            }
            div.foot {
                a href="/cli" { (icon("term", 18)) "Get the CLI" }
                a href="/about" { (icon("info", 18)) "About Kunai" }
                a href=(SOURCE_URL) { (icon("branch", 18)) "Open source on GitHub" }
                a.account href="/me" data-when="in" hidden aria-label="Account" {
                    span.disc { (icon("key", 18)) }
                    span.who { span.key {} span.usage { span.meter aria-hidden="true" { span {} } span.words {} } }
                }
                a.signin href="/signin" data-when="keyless" { (icon("key", 18)) "Sign in with a passkey" }
            }
        }
    }
}

/// The badge of an official pin. Only [`crate::official`] decides who gets
/// one: nothing in a pin can ask for it.
fn badge() -> Markup {
    html! { span.official-badge title="Named by this instance's operator" { "Official" } }
}

fn page(m: Markup) -> Response {
    let mut r = AxumHtml(m.into_string()).into_response();
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    r
}

fn note_noscript(what: &str) -> Markup {
    html! { noscript { p.noscript { (what) } } }
}

/// `/`: a new pin. `/#new-version=<pin>` is the same page for a new version.
pub async fn editor(State(s): State<AppState>) -> Response {
    let main = html! {
        main.pane #main tabindex="-1" {
            header.bar {
                (icon("mk", 20))
                h1 #compose-title { "New pin" }
                span #compose-versions hidden { span.chip.old #from-v {} (icon("go", 14)) span.chip #to-v {} button.linkish #draft-diff type="button" aria-expanded="false" {} }
                button.ib.last.js #compose-close type="button" aria-label="Close" title="Close" { (icon("x", 18)) }
            }
            div.scroll.col #compose {
                form.composer #publish-form {
                    div.card.js {
                        div.namerow {
                            span #name-icon { (icon("doc", 18)) }
                            label.vh for="fname" { "File name" }
                            input.mono #fname type="text" value="untitled.md" placeholder="name.md" autocomplete="off" spellcheck="false" maxlength="200";
                            button.ghost.js #add-files type="button" aria-haspopup="menu" aria-expanded="false" aria-controls="add-menu" { (icon("upl", 16)) span { "Add files" } }
                            div.menu #add-menu role="menu" hidden {
                                button role="menuitem" type="button" #pick-files { (icon("doc", 18)) "Files" }
                                button role="menuitem" type="button" #pick-folder { (icon("folder", 18)) "A folder" }
                            }
                            span.type #type-label { "Markdown" }
                        }
                        label.vh for="text" { "What you want to share" }
                        textarea.mono #text spellcheck="false" placeholder="Paste text or code here, or drop a file or folder" {}
                        div #preview hidden {}
                        div #folder hidden {}
                        div #diff hidden {}
                        div #note hidden {}
                        div.pinrow {
                            div.seg #who role="group" aria-label="Who can open it" {
                                button #private type="button" aria-pressed="true" { (icon("lock", 16)) span { "Private" } }
                                button #public type="button" aria-pressed="false" { (icon("globe", 16)) span { "Public" } }
                            }
                            div.seg #write-preview role="group" aria-label="View" {
                                button #write type="button" aria-label="Write" title="Write" aria-pressed="true" { (icon("pen", 20)) }
                                button #show-preview type="button" aria-label="Preview" title="Preview" aria-pressed="false" { (icon("doc", 20)) }
                            }
                            span.hint #who-hint { "Only people you send the link to can open it." }
                            kbd data-key="pin" {}
                            button.pin #publish type="submit" { (icon("mk", 22)) span { "Pin it" } }
                        }
                    }
                    (note_noscript("Making a pin needs JavaScript: your browser makes the key, encrypts and signs, so that kunai never holds any of it. Reading public pins works without it."))
                    p.terminal #terminal-tip {
                        (icon("folder", 18)) span { "Pinning a whole repo or folder? Do it from your terminal:" }
                        code { "kunai publish ." } a href="/cli" { "Set up in a minute" }
                    }
                    p.facts {
                        span { (icon("lock", 15)) "Encrypted by default" } span { (icon("hist", 15)) "Every version kept until you unpin it" } span { (icon("branch", 15)) "Open source" }
                    }
                    input #files type="file" multiple hidden;
                    input #dir type="file" webkitdirectory hidden;
                }
            }
            div.scroll.center #landed hidden {}
        }
    };
    page(shell(&s, "New pin · kunai", "editor", main))
}

/// The big round icon, title and text of a notice.
fn notice(icon_name: &str, size: u32, title: &str, text: Markup, rest: Markup) -> Markup {
    html! {
        div.notice {
            span.round { (icon(icon_name, size)) }
            div.words { h1 { (title) } p { (text) } }
            (rest)
        }
    }
}

fn make_your_own() -> Markup {
    html! { a.big href="/" { "Make a pin of your own" } }
}

/// `/signin`.
pub async fn signin(State(s): State<AppState>) -> Response {
    let main = html! {
        main.pane #main tabindex="-1" {
            div.scroll.center #signin {
                (notice("mk", 42, "Sign in with a passkey", html! { "No password and no email. A passkey unlocks your pins on this device." }, html! {
                    button.big.js #passkey-go type="button" { (icon("key", 20)) span { "Continue with a passkey" } }
                    div.choice #passkey-choice hidden {}
                    button.under.js #keyfile-go type="button" { "Use a key file instead" }
                    input #seed-import type="file" accept=".txt,text/plain" hidden;
                    p #key-status role="status" {}
                    (note_noscript("Signing in needs JavaScript: your key stays in this browser."))
                }))
            }
        }
    };
    page(shell(&s, "Sign in · kunai", "signin", main))
}

/// `/me`: the key, the plan and what the browser can do with them.
pub async fn me(State(s): State<AppState>) -> Response {
    let main = html! {
        main.pane #main tabindex="-1" {
            div.scroll.accountpage {
                h1.vh { "Account" }
                div.me {
                    span.disc.xl { (icon_labelled("mk", 48, "kunai")) }
                    button.keycopy.js #copy-key type="button" aria-label="Copy key" hidden { span.mono {} (icon("copy", 16)) }
                    p #ownership { "Your key lives in this browser." }
                }
                ul.rows {
                    li { a #to-pins href="/pins" { (icon("grid", 22)) span { "Pins" } span.val #pin-count {} (icon("chev", 18)) } }
                    li { button.js #plan-row type="button" aria-expanded="false" aria-controls="plan" {
                        (icon("shield", 22)) span { "Plan" } span.val #plan-name {} (icon("chev", 18))
                        span.wide { span.meter aria-hidden="true" { span {} } span.val #plan-pct {} }
                    } div #plan hidden {} }
                    li { button.js #passkey-create type="button" hidden { (icon("key", 22)) span { "Add a passkey" } } }
                    li { a #signin-row href="/signin" hidden { (icon("key", 22)) span { "Sign in" } (icon("chev", 18)) } }
                    li { button.js #seed-export type="button" hidden { (icon("down", 22)) span { "Key file" } } }
                    li { button.js #sign-out type="button" hidden { (icon("out", 22)) span { "Sign out" } } }
                    li { a href="/cli" { (icon("term", 22)) span { "Get the CLI" } (icon("chev", 18)) } }
                    li { a href="/about" { (icon("info", 22)) span { "About Kunai" } (icon("chev", 18)) } }
                    li { button.js type="button" data-do="theme" { span.to-light { (icon("sun", 22)) } span.to-dark { (icon("moon", 22)) } span { "Switch theme" } } }
                }
                p #key-status role="status" {}
                (note_noscript("Your key and your pins are kept in this browser, so this page needs JavaScript."))
            }
        }
    };
    page(shell(&s, "Account · kunai", "me", main))
}

/// `/pins`: your pins as a page, the way a phone shows them.
pub async fn pins(State(s): State<AppState>) -> Response {
    let types = [("text", "Text", "doc"), ("code", "Code", "code"), ("folder", "Folders", "folder"), ("html", "HTML", "win"), ("data", "Data", "tbl")];
    let main = html! {
        main.pane #main tabindex="-1" {
            div.pinshead {
                div.line { h1 { "Pins" } div.search.js { (icon("search", 18)) label.vh for="pq" { "Search" } input #pq type="search" autocomplete="off" spellcheck="false"; } }
                div.seg.js #types role="group" aria-label="Type" {
                    button type="button" data-type="" aria-label="All" aria-pressed="true" { "0" }
                    @for (t, label, i) in types { button type="button" data-type=(t) aria-label=(label) title=(label) aria-pressed="false" { (icon(i, 20)) } }
                }
            }
            div.scroll { ul.pinlist #pinlist {} p.none #pins-empty hidden { "Nothing pinned yet. Your pins will show up here." } p.none #pins-none hidden { (icon_labelled("search", 28, "Nothing found")) }
                (note_noscript("Your pins are listed from the key in this browser, so this page needs JavaScript."))
            }
        }
    };
    page(shell(&s, "Pins · kunai", "pins", main))
}

/// `/plans`: what this instance's plans hold. There are no payments.
pub async fn plans(State(s): State<AppState>) -> Response {
    let size = |v: Option<u64>| v.map(crate::plans::human).unwrap_or_else(|| "no limit".into());
    let main = html! {
        main.pane #main tabindex="-1" {
            header.bar { (icon("shield", 20)) h1 { "Plans" } }
            div.scroll { article.doc {
                h1 { "What a plan holds" }
                p { "Every pin starts on the " strong { (s.plans.default) } " plan. The people who run this instance assign the others by hand; there is nothing to buy here." }
                table { thead { tr { th { "Plan" } th { "Largest file" } th { "Files in a version" } th { "One version" } th { "One pin, all versions" } th { "One account" } } }
                    tbody { @for (name, p) in &s.plans.plans { tr {
                        td { strong { (name) } } td { (size(p.file_size)) } td { (p.files_per_version.map(|n| n.to_string()).unwrap_or_else(|| "no limit".into())) }
                        td { (size(p.bytes_per_version)) } td { (size(p.live_bytes_per_pin)) } td { (size(p.live_bytes_per_account)) }
                    } } } }
                p { "A single text or code pin holds up to 1 MiB. Anything larger is pinned as files." }
            } }
        }
    };
    page(shell(&s, "Plans · kunai", "plans", main))
}

/// `/welcome`, `/cli`, `/about`: the official pin of that name, or, on an
/// instance that names none, the same text from this build, unsigned.
pub async fn guide(State(s): State<AppState>, axum::extract::OriginalUri(uri): axum::extract::OriginalUri) -> Response {
    let slug = uri.path().trim_matches('/');
    if let Some(p) = s.official.by_slug(slug) {
        let mut r = (StatusCode::FOUND, [(header::LOCATION, format!("/p/{}", p.pin))]).into_response();
        r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        return r;
    }
    let Some((name, text)) = crate::official::builtin(&s, slug) else {
        return error_page(&s, StatusCode::NOT_FOUND);
    };
    let main = html! {
        main.pane #main tabindex="-1" {
            header.bar { (icon("doc", 20)) h1 { (name) } }
            div.scroll { section #content data-kind="text" { (Markup::from_already_escaped(kunai_render::render(&text, "markdown"))) } }
        }
    };
    page(shell(&s, &format!("{name} · kunai"), "guide", main))
}

/// The page for a pin link that shows nothing, with the status the raw
/// answer has. `no-store`, like every error.
pub fn error_page(s: &AppState, status: StatusCode) -> Response {
    let (body, title) = match status {
        StatusCode::FORBIDDEN => (off_notice(), "This link was turned off"),
        s if s.is_server_error() && s != StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS => (
            notice("alert", 30, "Something went wrong here", html! { "The server could not open this pin. Try again in a moment." }, html! {}),
            "Something went wrong",
        ),
        _ => (
            notice("x", 30, "This pin is not available", html! { "It may have been unpinned by its owner, or removed under our content policy." }, make_your_own()),
            "This pin is not available",
        ),
    };
    let main = html! { main.pane #main tabindex="-1" { div.scroll.center #unavailable data-status=(status.as_u16()) { (body) } } };
    let mut r = page(shell(s, &format!("{title} · kunai"), "notice", main));
    *r.status_mut() = status;
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn off_notice() -> Markup {
    notice("link", 30, "This link was turned off", html! { "The owner turned off this link. Ask them to send you a new one." }, make_your_own())
}

/// Versions listed per page on the pin page.
pub const HISTORY_PAGE: u64 = 50;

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


/// The day of a time, `2026-12-21`.
pub fn day(ts: u64) -> String {
    utc(ts)[..10].to_string()
}

/// Sizes as the app shows them: `612 B`, `4.2 kB`, `84 MB`.
pub fn size(n: u64) -> String {
    let (div, unit) = match n {
        0..1_000 => return format!("{n} B"),
        1_000..1_000_000 => (1e3, "kB"),
        1_000_000..1_000_000_000 => (1e6, "MB"),
        _ => (1e9, "GB"),
    };
    let v = n as f64 / div;
    let t = if v < 100.0 { format!("{v:.1}") } else { format!("{v:.0}") };
    format!("{} {unit}", t.strip_suffix(".0").unwrap_or(&t))
}

/// `/p/<pin>` when the newest version was removed and an older one remains.
/// 410, like a removed version, but with a link to the newest that remains.
/// `no-store`: the next publish or unpin changes it.
pub fn removed_latest_page(s: &AppState, pin: &PinRow, removed_n: u64, remaining: &VersionRow) -> Response {
    let main = html! {
        main.pane #main tabindex="-1" {
            div.scroll.center #removed-latest data-pin=(pin.id) {
                (notice("hist", 30, &format!("Version {removed_n} was removed"), html! {
                    span #removed-notice { "Version " (removed_n) " of this pin was removed by its author. It was the newest version. Version " (remaining.n) " is still available." }
                }, html! {
                    a.big.keep-key #newest-remaining href={ "/p/" (pin.id) "/v/" (remaining.n) } { "Open version " (remaining.n) }
                }))
            }
        }
    };
    let mut r = page(shell(s, "Version removed · kunai", "removed", main));
    *r.status_mut() = StatusCode::GONE;
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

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

/// What a repository page shows at its path.
pub enum RepoView {
    /// A private repository: the browser opens it with the link's key.
    Locked,
    /// A directory, and its README when it has one that can be shown.
    Dir(Vec<kunai_core::tree::Child>, Option<(String, String)>),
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

/// What the header, the byline and the details need of either kind of pin.
struct Frame<'a> {
    /// `https://<host>/p/<pin>`.
    url: String,
    pin: &'a PinRow,
    version: &'a VersionRow,
    versions: &'a [VersionRow],
    paged_from: Option<u64>,
    name: &'a str,
    kind: &'static str,
    size: Option<u64>,
    /// Where Download goes, when the server can serve it.
    download: Option<String>,
    /// `/files/<path>` inside a repository, to stay on it across versions.
    at: String,
    repo: bool,
    /// The browser has to open the pin before there is anything to show.
    locked: bool,
    official: Option<&'a crate::official::Official>,
}

impl Frame<'_> {
    fn latest(&self) -> bool {
        self.version.n == self.pin.latest_n
    }

    fn bar(&self) -> Markup {
        let v = self.version;
        html! {
            header.bar.pinbar {
                span.kind #kind-icon { (icon(kind_icon(self.kind), 20)) }
                h1 #pin-title { (self.name) }
                span.chip.old[!self.latest()] #version-chip { "v" (v.n) }
                span.meta #version-label {
                    time datetime=(utc(v.created)) title=(utc(v.created)) { (day(v.created)) }
                    (vis_icon(self.pin.private, 14))
                    span #pin-size { @if let Some(n) = self.size { (size(n)) } }
                }
                @if !self.latest() {
                    a.keep-key.back #newer href={ "/p/" (self.pin.id) (self.at) } { "Back to latest" }
                }
                button.mby.js type="button" data-do="verify" { span.disc { (icon("key", 11)) } span.mono { (short_key(&self.pin.id)) } (icon("shield", 14)) span.vh.verify-words { "Not checked yet" } }
                div.acts {
                    button.copylink.js #copy-link type="button" { (icon("link", 16)) span { "Copy link" } }
                    a.ib #new-version-link href={ "/#new-version=" (self.pin.id) } aria-label="New version" title="New version" hidden { (icon("pen", 18)) }
                    @match &self.download {
                        Some(d) => a.ib.keep-key #raw-link href=(d) download=(self.name) aria-label="Download" title="Download" { (icon("down", 18)) },
                        None => a.ib #raw-link hidden aria-label="Download" title="Download" { (icon("down", 18)) },
                    }
                    button.ib.js #details-toggle type="button" data-do="rail" aria-label="Details" title="Details" aria-pressed="false" { (icon("panel", 18)) }
                }
            }
        }
    }

    fn byline(&self) -> Markup {
        let (pin, v) = (self.pin, self.version);
        html! {
            div.by {
                div.line {
                    span.disc { @if self.official.is_some() { (icon("mk", 24)) } @else { (icon("key", 19)) } }
                    span.who {
                        span #author { @match self.official { Some(o) => (o.author), None => (short_key(&pin.id)) } }
                        span.sub { @if self.official.is_some() { (badge()) } @else { (short_key(&pin.id)) } " · v" (v.n) " · " (day(v.created)) }
                    }
                    button.verify.js #verify-toggle type="button" data-do="verify" aria-expanded="false" aria-controls="verified" { (icon("shield", 17)) span.verify-words #verified-status role="status" { "Signed" } }
                }
                div.verified #verified hidden {
                    p.ok-line { (icon("check", 18)) span { "This version was signed by " span.mono.strong #signer { (pin.id) } } }
                    p.ok-line { (icon("check", 18)) span { "The content matches its fingerprint " span.mono.strong #fingerprint { (v.content_cid) } ", so it has not been changed since." } }
                    p.bad-line #verify-problem hidden {}
                    div.yourself { span { "Check it yourself" } code #verify-command { span { "$" } " kunai verify " (self.url) } }
                    p.small { "A signature proves which key published this. It does not prove who holds that key." }
                    details { summary { "What was checked" }
                        div #verified-steps { "Without JavaScript this is the server's word. With it, your browser fetches the raw blocks and checks every signature and hash itself." }
                        p #freshness {
                            "Signatures prove who wrote each version, not that no newer one exists: that is the instance's word. "
                            "This browser remembers the newest version it has checked for this pin and refuses an older one."
                        }
                    }
                }
            }
        }
    }

    /// Details: the versions, the link, the owner's actions. A column on a
    /// wide screen, a sheet from the bottom on a phone.
    fn rail(&self) -> Markup {
        let (pin, v) = (self.pin, self.version);
        let mut history: Vec<&VersionRow> = self.versions.iter().collect();
        history.sort_by(|a, b| b.n.cmp(&a.n));
        let word = if pin.private { "key" } else { "open" };
        html! {
            aside.rail.shut.js aria-label="Details" {
                button type="button" data-do="rail" aria-label={ "Versions, " (pin.latest_n) } title="Versions" { (icon("hist", 18)) "v" (v.n) }
                button type="button" data-do="rail" aria-label="Link" title="Link" { (icon(if pin.private { "lock" } else { "globe" }, 18)) (word) }
            }
            button.scrim.js type="button" data-do="sheet-close" aria-label="Close" {}
            aside.rail.open #details aria-label="Details" {
                span.grip aria-hidden="true" {}
                section #history {
                    h2.cap { "Versions" span { (pin.latest_n) } }
                    @if self.paged_from.is_some_and(|b| b <= pin.latest_n) {
                        p.pager { a.keep-key #newer-versions href={ "/p/" (pin.id) } { "Newest versions" } }
                    }
                    ol {
                        @for x in &history {
                            li data-n=(x.n) data-cid=(x.cid) data-content=(x.content_cid) {
                                @if x.removed {
                                    span.ver.gone { span.dot {} span { b { "v" (x.n) } span.mono { "removed by its author" } } }
                                } @else {
                                    @let href = if x.n == pin.latest_n { format!("/p/{}{}", pin.id, self.at) } else { format!("/p/{}/v/{}{}", pin.id, x.n, self.at) };
                                    a.ver.keep-key href=(href) aria-current=[(x.n == v.n).then_some("true")] {
                                        span.dot.full[x.n == pin.latest_n] {}
                                        span { span { b { "v" (x.n) } span.mono.diff {} } span.mono { time datetime=(utc(x.created)) title=(utc(x.created)) { (day(x.created)) } } }
                                    }
                                }
                            }
                        }
                    }
                    @if let Some(last) = history.last().filter(|l| l.n > 1 && history.len() as u64 == HISTORY_PAGE) {
                        p.pager { a.keep-key #older-versions href={ "/p/" (pin.id) "?before=" (last.n) } { "Older versions" } }
                    }
                }
                section #link-panel {
                    h2.cap { "Link" }
                    div.linkbox #link-box { span #link-a { (self.url.split_once("://").map_or(self.url.as_str(), |(_, u)| u)) } span #link-b {} }
                    p.small #link-note hidden {}
                    div.two #link-actions hidden { button #new-key type="button" { "New key" } button #turn-off type="button" { "Turn off" } }
                }
                a.fingerprint.keep-key #permalink href={ "/v/" (v.cid) (self.at) } title="This version, at a link that never changes" { (icon_labelled("shield", 16, "Signed")) (short_key(&v.cid)) }
                button.unpin #unpin type="button" hidden { (icon("x", 16)) "Unpin" }
            }
            nav.mnav.js aria-label="Pin" {
                button type="button" data-do="sheet-versions" aria-label="Versions" { (icon("hist", 22)) "v" (v.n) }
                button type="button" data-do="copy-link" aria-label="Copy link" { (icon("link", 22)) span.upto {} }
                button type="button" data-do="sheet-more" aria-label="More" { (icon("dots", 22)) }
            }
        }
    }

    fn locked_notice(&self) -> Markup {
        html! {
            div.scroll.center #locked data-state="opening" {
                (notice("lock", 30, "This pin needs its key", html! {
                    "The link you opened is missing the part after the #. Ask the sender for the full link, or paste the key below."
                }, html! {
                    form.keyform.js #key-form { label.vh for="paste-key" { "Key" } input.mono #paste-key type="text" placeholder="Paste the key" autocomplete="off" spellcheck="false"; button type="submit" { "Open" } }
                    p #key-problem role="alert" {}
                    (note_noscript("Private pins are opened in your browser, so that kunai never sees the key. That needs JavaScript."))
                }))
            }
            div.scroll.center #turned-off hidden { (off_notice()) }
            div.scroll.center.js #opening { p role="status" { "Opening…" } }
        }
    }

    fn page(&self, s: &AppState, attrs: Markup, content: Markup) -> Response {
        let main = html! {
            (attrs)
            main.pane #main tabindex="-1" {
                div.view #view hidden[self.locked] {
                    (self.bar())
                    div.scroll #scroll { (self.byline()) (content) }
                }
                @if self.locked { (self.locked_notice()) }
            }
            (self.rail())
        };
        let title = format!("{} · kunai", if self.locked { "Private pin" } else { self.name });
        page(shell(s, &title, "pin", main))
    }
}

/// The page of a single file. Public pins, and private pins opened with
/// `?k=`, are rendered here. Without a key the content is left to the
/// browser, which opens it with a `#k=` key or the owner's own key. Links
/// marked `keep-key` get the page's key in the browser, after the `#`: the
/// server never writes a key into a page, and the page never sends one.
pub fn pin_page(s: &AppState, c: PageCtx) -> Response {
    let (pin, v) = (c.pin, c.version);
    let name = c
        .opened
        .and_then(|o| o.meta.title.clone())
        .or_else(|| if pin.private { None } else { v.title.clone() })
        .unwrap_or_else(|| "Untitled pin".into());
    let lang = c.opened.map(|o| kunai_core::lang::lang_of(&o.meta).to_string()).or_else(|| v.lang.clone()).unwrap_or_else(|| "text".into());
    let view = c.opened.map(|o| kunai_render::view(&name, &lang, &String::from_utf8_lossy(&o.text)));
    let kind = view.as_ref().map_or("text", |v| v.kind.as_str());
    let f = Frame {
        url: format!("{}/p/{}", s.cfg.public_url.trim_end_matches('/'), pin.id),
        pin,
        version: v,
        versions: c.versions,
        paged_from: c.paged_from,
        name: &name,
        kind,
        size: c.opened.map(|o| o.text.len() as u64),
        download: (!pin.private).then(|| format!("/p/{}/v/{}/raw", pin.id, v.n)),
        at: String::new(),
        repo: false,
        locked: c.opened.is_none(),
        official: s.official.of(&pin.id),
    };
    let attrs = html! {
        div #pin hidden data-pin=(pin.id) data-version=(v.cid) data-content=(v.content_cid) data-n=(v.n) data-latest=(pin.latest_n)
            data-private=(pin.private) data-lang=(lang) data-name=(name) data-official=(f.official.is_some()) data-repo=(f.repo) data-server-decrypted=(c.server_decrypted) {}
    };
    let content = html! {
        section #content data-kind=(kind) {
            @if let Some(view) = &view { div #rendered { (Markup::from_already_escaped(view.html.clone())) } }
        }
    };
    f.page(s, attrs, content)
}

/// The `git clone` address of a pin.
fn clone_url(s: &AppState, pin: &str) -> String {
    format!("{}/{pin}", crate::official::clone_base(&s.cfg.public_url))
}

/// A repository page: the listing of a directory or a file, one path at a
/// time. Public repositories are rendered here; a private one is left to
/// the browser, which opens it with the `#k=` key. The browser checks the
/// shown path from the signed root either way.
pub fn repo_page(s: &AppState, c: RepoCtx) -> Response {
    use kunai_core::links::encode_path;
    use kunai_core::tree::Kind;
    let (pin, v) = (c.pin, c.version);
    let name = if pin.private { None } else { v.title.clone() }.unwrap_or_else(|| "Untitled folder".into());
    let file_url = |p: &str| if p.is_empty() { c.base.to_string() } else { format!("{}/files/{}", c.base, encode_path(p)) };
    let raw_url = |p: &str| if p.is_empty() { format!("{}/raw", c.base) } else { format!("{}/raw/{}", c.base, encode_path(p)) };
    let join = |name: &str| if c.path.is_empty() { name.to_string() } else { format!("{}/{name}", c.path) };
    let segs: Vec<&str> = c.path.split('/').filter(|s| !s.is_empty()).collect();
    let locked = matches!(c.view, RepoView::Locked);
    let f = Frame {
        url: format!("{}/p/{}", s.cfg.public_url.trim_end_matches('/'), pin.id),
        pin,
        version: v,
        versions: c.versions,
        paged_from: c.paged_from,
        name: &name,
        kind: "folder",
        size: v.bytes.filter(|_| !pin.private),
        download: (!pin.private).then(|| format!("{}/bundle", c.base)),
        at: if c.path.is_empty() { String::new() } else { format!("/files/{}", encode_path(c.path)) },
        repo: true,
        locked,
        official: s.official.of(&pin.id),
    };
    let attrs = html! {
        div #pin hidden data-pin=(pin.id) data-version=(v.cid) data-content=(v.content_cid) data-tree=(v.content_cid)
            data-n=(v.n) data-latest=(pin.latest_n) data-private=(pin.private) data-repo="true" data-name=(name)
            data-base=(c.base) data-path=(c.path) data-official=(f.official.is_some()) data-server-decrypted="false" {}
    };
    let file = match &c.view {
        RepoView::File { child, text } => Some((child, text)),
        _ => None,
    };
    let content = html! {
        section #content data-kind="folder" {
            @if file.is_none() {
                div.clone #clone {
                    div { (icon("term", 18)) span.mono #clone-line { "git clone " span #clone-url { (clone_url(s, &pin.id)) } } button.js #copy-clone type="button" aria-label="Copy the clone command" { span { "Copy" } (icon("link", 18)) } }
                    p { span { "First time? Install the Kunai CLI once:" } code { (s.cfg.install_command) } a href="/cli" { "How it works" } }
                }
            }
            div.box #files {
                nav #crumbs aria-label="Path" {
                    a.keep-key #root-crumb href=(file_url("")) aria-current=[segs.is_empty().then_some("page")] { (name) }
                    @for (i, s) in segs.iter().enumerate() {
                        (icon("chev", 14))
                        @if i + 1 == segs.len() { span aria-current="page" { (s) } } @else { a.keep-key href=(file_url(&segs[..=i].join("/"))) { (s) } }
                    }
                    span.filemeta #file-meta { @if let Some((child, text)) = file {
                        @if let (Some(t), true) = (text, child.entry.kind != Kind::Symlink) { (kunai_render::line_count(t)) " lines · " } (size(child.entry.size))
                    } }
                    @if file.is_some() { a.ib.keep-key #download href=(raw_url(c.path)) download=(segs.last().copied().unwrap_or_default()) aria-label="Download this file" title="Download this file" { (icon("dwn", 18)) } }
                }
                div #at-path {
                    @match &c.view {
                        RepoView::Locked => {},
                        RepoView::Dir(children, _) => {
                            @if children.is_empty() { p.none { "This folder is empty." } }
                            @else { ul.listing #listing { @for ch in children { (entry_row(ch, &file_url(&join(&ch.entry.name)))) } } }
                        },
                        RepoView::File { child, text } => {
                            @match (child.entry.kind, text) {
                                (Kind::Symlink, Some(t)) => p.none #symlink { "A symbolic link to " code { (t) } },
                                (Kind::Gitlink, _) => p.none { "A submodule. Its content is not part of this pin." },
                                (_, Some(t)) => div #rendered { (Markup::from_already_escaped(kunai_render::view(&child.entry.name, kunai_core::lang::for_file(&child.entry.name, t), t).html)) },
                                (_, None) => (no_preview(&raw_url(c.path), &child.entry.name, child.entry.size)),
                            }
                        },
                    }
                }
            }
            @if let RepoView::Dir(_, Some((readme, text))) = &c.view {
                div.box #readme { p.boxname { (icon("doc", 16)) (readme) } (Markup::from_already_escaped(kunai_render::render(text, kunai_core::lang::for_file(readme, text)))) }
            }
        }
    };
    f.page(s, attrs, content)
}

fn no_preview(href: &str, name: &str, bytes: u64) -> Markup {
    html! {
        div.nopreview #binary {
            span.round { (icon("doc", 24)) }
            strong { "No preview for this file" }
            p { "It is stored and versioned like the rest. Download it to open it." }
            a.solid.keep-key #download-big href=(href) download=(name) { (icon("dwn", 18)) "Download " (size(bytes)) }
        }
    }
}

/// The icon of a file in a listing, by its name.
fn file_icon(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "avif" | "ico" => "img",
        "md" | "markdown" | "txt" | "" => "doc",
        "csv" | "tsv" => "tbl",
        "html" | "htm" => "win",
        _ => "code",
    }
}

fn entry_row(ch: &kunai_core::tree::Child, href: &str) -> Markup {
    use kunai_core::tree::Kind;
    let (name, kind) = (&ch.entry.name, ch.entry.kind);
    let inner = html! {
        (if kind == Kind::Dir { icon("folderf", 18) } else { icon(file_icon(name), 18) })
        span.name { (name) }
        @match kind { Kind::Symlink => span.tag { "link" }, Kind::Gitlink => span.tag { "submodule" }, _ => {} }
        span.size { @if kind != Kind::Dir && kind != Kind::Gitlink { (size(ch.entry.size)) } }
        span.v {}
        span.go { (icon("chev", 16)) }
    };
    html! {
        li data-kind=(kind.as_str()) data-name=(name) data-cid=(ch.cid) {
            @if kind == Kind::Gitlink { span.row { (inner) } } @else { a.row.keep-key href=(href) { (inner) } }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_days() {
        let all: Vec<String> = [0, 612, 4_200, 38_000, 999_999, 84_000_000, 1_250_000_000].into_iter().map(size).collect();
        assert_eq!(all, ["0 B", "612 B", "4.2 kB", "38 kB", "1000 kB", "84 MB", "1.3 GB"]);
        assert_eq!(day(1_766_325_780), "2025-12-21");
    }
}
