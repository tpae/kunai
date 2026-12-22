//! Server-rendered pages and the static assets they load. No inline
//! scripts or styles: the content security policy allows neither.

use crate::state::AppState;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{Html as AxumHtml, IntoResponse, Response};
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

/// The page at a pin's own address: fixed, and the same for every address.
/// In the owner's browser the scripts open the pin on it.
pub fn own_page(s: &AppState) -> Response {
    let main = html! {
        main.pane #main tabindex="-1" {
            div.scroll.center #private-pin {
                (notice("lock", 30, "This pin is private", html! { "Its owner can create a share link for it." }, make_your_own()))
            }
        }
    };
    page(shell(s, "Private pin · kunai", "own", main))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_days() {
        let all: Vec<String> = [0, 612, 4_200, 38_000, 999_999, 84_000_000, 1_260_000_000].into_iter().map(size).collect();
        assert_eq!(all, ["0 B", "612 B", "4.2 kB", "38 kB", "1000 kB", "84 MB", "1.3 GB"]);
        assert_eq!(day(1_766_325_780), "2025-12-21");
    }
}
