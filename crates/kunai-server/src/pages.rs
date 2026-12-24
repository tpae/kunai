//! Server-rendered pages and the static assets they load. No inline
//! scripts or styles: the content security policy allows neither.

use crate::db::VersionRow;
use crate::state::AppState;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{Html as AxumHtml, IntoResponse, Response};
use kunai_core::links::encode_path;
use kunai_core::tree::{Child, Kind};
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
            ("book.js", Asset { bytes: include_bytes!("../static/book.js"), ctype: JS }),
            ("panel.js", Asset { bytes: include_bytes!("../static/panel.js"), ctype: JS }),
            ("repo.js", Asset { bytes: include_bytes!("../static/repo.js"), ctype: JS }),
            ("kunai.js", Asset { bytes: include_bytes!("../static/kunai.js"), ctype: JS }),
            ("kunai_wasm.js", Asset { bytes: include_bytes!("../static/kunai_wasm.js"), ctype: JS }),
            ("kunai_render_wasm.js", Asset { bytes: include_bytes!("../static/kunai_render_wasm.js"), ctype: JS }),
            ("kunai_pick_wasm.js", Asset { bytes: include_bytes!("../static/kunai_pick_wasm.js"), ctype: JS }),
            ("kunai_wasm_bg.wasm", Asset { bytes: include_bytes!("../static/kunai_wasm_bg.wasm"), ctype: "application/wasm" }),
            ("kunai_render_wasm_bg.wasm", Asset { bytes: include_bytes!("../static/kunai_render_wasm_bg.wasm"), ctype: "application/wasm" }),
            ("kunai_pick_wasm_bg.wasm", Asset { bytes: include_bytes!("../static/kunai_pick_wasm_bg.wasm"), ctype: "application/wasm" }),
            ("style.css", Asset { bytes: include_bytes!("../static/style.css"), ctype: "text/css; charset=utf-8" }),
            (
                "space-grotesk-latin-wght-normal.woff2",
                Asset { bytes: include_bytes!("../static/fonts/space-grotesk-latin-wght-normal.woff2"), ctype: "font/woff2" },
            ),
            (
                "space-grotesk-latin-ext-wght-normal.woff2",
                Asset { bytes: include_bytes!("../static/fonts/space-grotesk-latin-ext-wght-normal.woff2"), ctype: "font/woff2" },
            ),
            (
                "jetbrains-mono-latin-wght-normal.woff2",
                Asset { bytes: include_bytes!("../static/fonts/jetbrains-mono-latin-wght-normal.woff2"), ctype: "font/woff2" },
            ),
            (
                "jetbrains-mono-latin-ext-wght-normal.woff2",
                Asset { bytes: include_bytes!("../static/fonts/jetbrains-mono-latin-ext-wght-normal.woff2"), ctype: "font/woff2" },
            ),
            ("fonts.licenses.txt", Asset { bytes: include_bytes!("../static/fonts/licenses.txt"), ctype: "text/plain; charset=utf-8" }),
        ];
        let mut h = Sha256::new();
        for (n, a) in &list {
            h.update((n.len() as u64).to_be_bytes());
            h.update(n.as_bytes());
            h.update((a.bytes.len() as u64).to_be_bytes());
            h.update(a.bytes);
        }
        let build = h.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect::<String>();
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

/// What the app says about who can read a pin, word for word.
pub const PROMISE: &str =
    "Your pins are encrypted with a key only you hold. We can read one only while a share link for it exists, and only when that link is used.";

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
    match (k.get(..4), k.get(k.len().saturating_sub(4)..)) {
        (Some(a), Some(b)) if k.len() > 9 => format!("{a}…{b}"),
        _ => k.into(),
    }
}

/// One page of the app: the side panel, the phone's top bar and `main`.
/// Everything is a real link or a real button; scripts add the behaviour.
/// `data-*` on `<body>` tells the scripts what the instance says about itself.
pub fn shell(s: &AppState, title: &str, page: &str, main: Markup) -> Markup {
    let (plan, limits) = s.plans.resolve(None);
    html! {
        (DOCTYPE)
        html lang="en" data-theme="auto" data-blocks=[s.cfg.block_url.as_deref().map(|u| u.trim_end_matches('/'))] {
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
            body data-page=(page) data-plan=(plan) data-accounts=(if s.plans.accounts == crate::plans::Accounts::Optional { "optional" } else { "required" }) data-limits=(crate::plans::limits_json(&limits).to_string()) data-install=(s.cfg.install_command) {
                (Markup::from_already_escaped(SPRITE.into()))
                a.skip href="#main" { "Skip to the content" }
                (side(s, page))
                (find())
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

/// The way around: one column that narrows to its icons. Each entry does the
/// same thing at either width; only the first button changes the width.
fn side(s: &AppState, page: &str) -> Markup {
    html! {
        nav.side #sidebar aria-label="Kunai" {
            div.top {
                a.logo href="/" aria-label="kunai, home" title="Home" {
                    svg width="96" height="24" aria-hidden="true" { use href="#i-lk" {} }
                }
                button.ib.js #side-toggle type="button" data-do="side" aria-controls="sidebar" aria-label="Collapse sidebar" title="Collapse sidebar" { (icon("panell", 18)) }
            }
            div.tools {
                a.newpin href="/" data-do="new" title="New pin" { (icon("plus", 18)) span.word { "New pin" } kbd data-key="new" aria-hidden="true" {} }
                button.item.js #open-search type="button" data-do="search" title="Search" { (icon("search", 18)) span.word { "Search" } kbd data-key="search" aria-hidden="true" {} }
                a.item #to-mine href="/pins" title="Pins" aria-current=[(page == "pins").then_some("page")] { (icon("grid", 18)) span.word { "Pins" } span.count aria-hidden="true" {} }
            }
            div.lists {
                p.rebuilding role="status" hidden {}
                (short_list("favorites", "Favorites"))
                (short_list("saved", "Saved links"))
                section #mine hidden {
                    h2.cap { "Your pins" }
                    ul.lane #mine-list {}
                    p #mine-empty hidden { "Nothing pinned yet. Your pins will show up here." }
                }
                @if !s.official.pins.is_empty() {
                    section #official data-when="out" {
                        h2.cap { "Official" }
                        ul {
                            @for p in &s.official.pins {
                                li { a href=(p.href()) data-pin=(p.pin) { (icon("mk", 18)) span.name { (p.name) } (badge()) } }
                            }
                        }
                    }
                }
            }
            div.foot {
                a.signin href="/signin" title="Sign in with a passkey" data-when="keyless" { (icon("key", 18)) span.word { "Sign in with a passkey" } }
                button.account #account type="button" popovertarget="side-menu" title="More" {
                    span.more data-when="out" { (icon("dots", 18)) span.word { "More" } }
                    span.holder data-when="in" hidden {
                        span.disc { (icon("key", 17)) }
                        span.who { span.key {} span.usage { span.meter aria-hidden="true" { span {} } span.words {} } }
                    }
                }
            }
            div.sidemenu #side-menu popover {
                a href="/me" data-when="in" hidden { (icon("key", 18)) "Account and plan" }
                button.js type="button" data-do="theme" { span.to-light { (icon("sun", 18)) } span.to-dark { (icon("moon", 18)) } span.word { "Switch theme" } }
                a href="/cli" { (icon("term", 18)) "Get the CLI" }
                a href="/about" { (icon("info", 18)) "About Kunai" }
                a href=(SOURCE_URL) { (icon("branch", 18)) "Open source on GitHub" }
            }
        }
    }
}

/// A few rows that the browser fills in, with a button for the others.
fn short_list(id: &str, title: &str) -> Markup {
    html! { section id=(id) hidden { h2.cap { (title) span {} } ul {} button.all.linkish type="button" hidden {} } }
}

/// Search, over whatever page is open.
fn find() -> Markup {
    html! {
        dialog.find #find aria-label="Search your pins" {
            div.search { (icon("search", 18)) label.vh for="q" { "Search your pins" } input #q type="search" placeholder="Search your pins" autocomplete="off" spellcheck="false"; kbd aria-hidden="true" { "Esc" } }
            div.results {
                (short_list("found-saved", "Saved links"))
                ul.lane #found {}
            }
            div role="status" {
                p #found-none hidden { "No pin has that name." }
                p #found-empty hidden { "Nothing pinned yet. Your pins will show up here." }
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
                            div.seg #write-preview role="group" aria-label="View" {
                                button #write type="button" aria-label="Write" title="Write" aria-pressed="true" { (icon("pen", 20)) }
                                button #show-preview type="button" aria-label="Preview" title="Preview" aria-pressed="false" { (icon("doc", 20)) }
                            }
                            span.hint { (icon("lock", 15)) "Only you can open it until you share it." }
                            kbd data-key="pin" {}
                            button.pin #publish type="submit" { (icon("mk", 22)) span { "Pin it" } }
                        }
                    }
                    (note_noscript("Making a pin needs JavaScript: your browser makes the key, encrypts and signs, so that kunai never holds any of it. Opening a share link works without it."))
                    p.terminal #terminal-tip {
                        (icon("folder", 18)) span { "Pinning a whole repo or folder? Do it from your terminal:" }
                        code { "kunai publish ." } a href="/cli" { "Set up in a minute" }
                    }
                    p.facts {
                        span { (icon("lock", 15)) (PROMISE) } span { (icon("hist", 15)) "Every version kept until you unpin it" } span { (icon("branch", 15)) "Open source" }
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

fn say(s: &AppState, status: StatusCode, title: &str, id: &str, body: Markup) -> Response {
    let main = html! { main.pane #main tabindex="-1" { div.scroll.center id=(id) data-status=(status.as_u16()) { (body) } } };
    let mut r = page(shell(s, &format!("{title} · kunai"), "notice", main));
    *r.status_mut() = status;
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// `/report`: the form, with what was wrong with the last try.
pub fn report(s: &AppState, status: StatusCode, wrong: Option<&str>, link: &str, reason: &str) -> Response {
    let words =
        html! { "Tell the operator of this instance about a share link. They will see the link, what it opens and what you write here, but not who you are." };
    say(
        s,
        status,
        "Report a link",
        "report",
        notice(
            "alert",
            30,
            "Report a link",
            words,
            html! {
                form.report method="post" action="/report" {
                    @if let Some(w) = wrong { p.wrong role="alert" { (w) } }
                    label for="report-link" { "The link" }
                    input.mono #report-link name="link" type="url" required maxlength="4096" value=(link) placeholder=(format!("{}/s/…", s.cfg.public_url.trim_end_matches('/'))) autocomplete="off";
                    label for="report-reason" { "What is wrong with it" }
                    textarea #report-reason name="reason" required maxlength=(crate::reports::MAX_REASON) rows="4" { (reason) }
                    button.big type="submit" { "Send the report" }
                }
            },
        ),
    )
}

pub fn reported(s: &AppState) -> Response {
    let body = notice("check", 30, "Thank you", html! { "The operator will look at it. There is nothing more you need to do." }, html! {});
    say(s, StatusCode::ACCEPTED, "Reported", "reported", body)
}

/// What stood at this address was removed by the instance.
pub fn removed(s: &AppState, what: &str) -> Response {
    let words = html! { "This " (what) " was here, and the instance removed it. Its owner is told the same." };
    say(s, StatusCode::GONE, "Removed by the instance", "removed", notice("x", 30, "Removed by the instance", words, make_your_own()))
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
                    span.disc.xl #me-picture { (icon_labelled("mk", 48, "kunai")) }
                    div.whoami { h2 #me-name hidden {} p #me-bio hidden {} }
                    button.keycopy.js #copy-key type="button" aria-label="Copy key" hidden { span.mono {} (icon("copy", 16)) }
                    p #ownership { "Your key lives in this browser." }
                }
                ul.rows {
                    li { button.js #edit-profile type="button" aria-expanded="false" aria-controls="profile-form" hidden { (icon("pen", 22)) span { "Edit profile" } }
                        form #profile-form hidden {
                            div.picker {
                                span.disc.xl {}
                                button.ghost.strong #choose-picture type="button" { (icon("img", 16)) "Choose a picture" }
                                button.ghost #remove-picture type="button" hidden { "Remove" }
                                input #profile-picture type="file" accept="image/png,image/jpeg,image/gif,image/webp" aria-label="Picture" hidden;
                            }
                            label for="profile-name" { "Name" } input #profile-name type="text" maxlength="64" autocomplete="off";
                            label for="profile-bio" { "Bio" } textarea #profile-bio rows="3" maxlength="280" {}
                            p.small { (icon("lock", 14)) "Kept encrypted in your account pin. Nobody else can open it unless you make a share link for it." }
                            div.two { button.solid #save-profile type="submit" { "Save" } button.ghost.strong #cancel-profile type="button" { "Cancel" } }
                            p.strong #profile-status role="alert" {}
                        }
                    }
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
            div.scroll { p.rebuilding #rebuilding role="status" hidden {} div.pinlist { (short_list("page-favorites", "Favorites")) (short_list("page-saved", "Saved links")) } h2.cap.page-cap { "All pins" } ul.pinlist.lane #pinlist {} p.none #pins-empty hidden { "Nothing pinned yet. Your pins will show up here." } p.none #pins-none hidden { (icon_labelled("search", 28, "Nothing found")) }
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
                table { thead { tr { th { "Plan" } th { "Largest file" } th { "Files in a version" } th { "One version" } th { "One pin, all versions" } th { "One account" } th { "Share links of a pin" } th { "Branches and tags of a pin" } th { "Versions of a pin" } } }
                    tbody { @for (name, p) in &s.plans.plans { tr {
                        td { strong { (name) } } td { (size(p.file_size)) } td { (p.files_per_version.map(|n| n.to_string()).unwrap_or_else(|| "no limit".into())) }
                        td { (size(p.bytes_per_version)) } td { (size(p.live_bytes_per_pin)) } td { (size(p.live_bytes_per_account)) } @for v in [p.grants_per_pin, p.names_per_pin, p.versions_per_pin] { td { (v.map(|n| n.to_string()).unwrap_or_else(|| "no limit".into())) } }
                    } } } }
                p { "A single text or code pin holds up to 1 MiB. Anything larger is pinned as files." }
            } }
        }
    };
    page(shell(&s, "Plans · kunai", "plans", main))
}

/// `/welcome`, `/cli`, `/about`: the official pin of that name, or, on an
/// instance that names none or whose link no longer works, the same text from this build, unsigned.
pub async fn guide(State(s): State<AppState>, axum::extract::OriginalUri(uri): axum::extract::OriginalUri) -> Response {
    let slug = uri.path().trim_matches('/');
    if let Some(p) = s.official.by_slug(slug).filter(|p| p.works(&s)) {
        let mut r = (StatusCode::FOUND, [(header::LOCATION, p.href())]).into_response();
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
        s if s.is_server_error() && s != StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS => (
            notice("alert", 30, "Something went wrong here", html! { "The server could not open this pin. Try again in a moment." }, html! {}),
            "Something went wrong",
        ),
        _ => (
            notice(
                "x",
                30,
                "This pin is not available",
                html! { "It may have been unpinned by its owner, or removed under our content policy." },
                make_your_own(),
            ),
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
    notice("link", 30, "This link was turned off", html! { "It has expired or its owner turned it off. Ask them to send you a new one." }, make_your_own())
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
    utc(ts).chars().take_while(|c| *c != ' ').collect()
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
    let f = Frame { owner: true, kind: "text", ..Default::default() };
    let main = html! {
        main.pane #main tabindex="-1" {
            div.scroll.center #private-pin {
                (notice("lock", 30, "This pin is private", html! { "Its owner can create a share link for it." }, make_your_own()))
            }
            // Blank here; the owner's browser fills it.
            div.view #view hidden {
                (f.bar())
                div.scroll #scroll {
                    (f.byline())
                    section #content {
                        div.clone #clone hidden {
                            div { (icon("term", 18)) span.mono #clone-line { "git clone " span #clone-url data-base=(crate::official::clone_base(&s.cfg.public_url)) {} } button.js #copy-clone type="button" aria-label="Copy the clone command" { span { "Copy" } (icon("link", 18)) } }
                            p { span { "This address opens with your key. Anyone else clones with a share link." } a href="/cli" { "How it works" } }
                        }
                        div.refbar #refbar hidden {}
                        div.box #files hidden { nav #crumbs aria-label="Path" {} div #at-path {} }
                    }
                }
            }
        }
        div #pin hidden {}
        (f.rail())
    };
    page(shell(s, "Private pin · kunai", "own", main))
}

/// What a page shows at its path.
pub enum View {
    /// A directory, and its README when it has one that can be shown.
    Dir(Vec<Child>, Option<(String, String)>),
    /// A file or symlink; `text` when it is shown as text.
    File { child: Child, text: Option<String> },
}

/// What a share link shows a reader.
pub struct LinkPage<'a> {
    pub version: &'a VersionRow,
    /// The newest version that remains.
    pub latest: u64,
    /// One page of the history, newest first.
    pub versions: &'a [VersionRow],
    /// The `before` this page starts at; None for the newest page.
    pub paged_from: Option<u64>,
    /// `/s/<token>`, and the same with `/v/<n>` when the address has it.
    pub link: &'a str,
    pub base: &'a str,
    /// The path below what the link covers, `""` for all of it.
    pub path: &'a str,
    /// The pin's title and language, for a link to the whole pin.
    pub title: Option<&'a str>,
    pub lang: Option<&'a str>,
    /// The name of the one file or folder the link covers.
    pub covers: Option<&'a str>,
    /// What the link covers.
    pub top: &'a Child,
    /// The link names this version.
    pub fixed: bool,
    pub ends: Option<u64>,
    pub view: View,
}

/// The header, the byline and the details of a pin. The server fills it for
/// a share link; at a pin's own address it is blank, and the owner's browser
/// fills it on the device.
#[derive(Default)]
struct Frame<'a> {
    owner: bool,
    pin: &'a str,
    n: u64,
    latest: u64,
    created: u64,
    version: &'a str,
    content: &'a str,
    versions: &'a [VersionRow],
    paged_from: Option<u64>,
    link: &'a str,
    name: &'a str,
    kind: &'static str,
    size: Option<u64>,
    /// Where it is read whole, unless it is too large for that.
    download: Option<String>,
    /// `/files/<path>` in a folder, to stay on it across versions.
    at: String,
    fixed: bool,
    ends: Option<u64>,
    official: Option<&'a crate::official::Official>,
}

impl Frame<'_> {
    fn bar(&self) -> Markup {
        html! {
            header.bar.pinbar {
                span.kind #kind-icon { (icon(kind_icon(self.kind), 20)) }
                h1 #pin-title { (self.name) }
                @if self.owner { button.ib.star.js #star type="button" aria-label="Favorite" aria-pressed="false" hidden { (icon("star", 18)) } }
                @else { button.ib.star.js #save-link type="button" aria-label="Save this link" title="Save this link" aria-pressed="false" { (icon("star", 18)) } }
                span.chip.old[self.n != self.latest] #version-chip { @if !self.owner { "v" (self.n) } }
                span.meta #version-label {
                    @if self.owner { time {} } @else { time datetime=(utc(self.created)) title=(utc(self.created)) { (day(self.created)) } }
                    span #pin-size { @if let Some(n) = self.size { (size(n)) } }
                }
                a.back #newer href={ (self.link) (self.at) } hidden[self.owner || self.fixed || self.n == self.latest] { "Back to latest" }
                button.mby.js type="button" data-do="verify" { span.disc { (icon("key", 11)) } span.mono #mby-key { (short_key(self.pin)) } (icon("shield", 14)) span.vh.verify-words { "Not checked yet" } }
                div.acts {
                    @if self.owner {
                        button.copylink.js #share-link type="button" { (icon("link", 16)) span { "Share" } }
                        a.ib #new-version-link href="/" aria-label="New version" title="New version" hidden { (icon("pen", 18)) }
                        a.ib #raw-link hidden href="#" aria-label="Download" title="Download" { (icon("down", 18)) }
                    } @else {
                        button.copylink.js #copy-link type="button" { (icon("link", 16)) span { "Copy link" } }
                        @if let Some(d) = &self.download { a.ib #raw-link href=(d) download aria-label="Download" title="Download" { (icon("down", 18)) } }
                    }
                    button.showdetails.js #details-toggle type="button" data-do="rail" aria-controls="details" aria-expanded="false" title="Versions, link and unpin" { (icon("panel", 18)) span { "Details" } }
                }
            }
        }
    }

    fn byline(&self) -> Markup {
        html! {
            div.by {
                div.line {
                    span.disc { @if self.official.is_some() { (icon("mk", 24)) } @else { (icon("key", 19)) } }
                    span.who {
                        span #author { @match self.official { Some(o) => (o.author), None => (short_key(self.pin)) } }
                        span.sub #author-sub { @if self.official.is_some() { (badge()) " · " } @if !self.owner { "v" (self.n) " · " (day(self.created)) } }
                    }
                    button.verify.js #verify-toggle type="button" data-do="verify" aria-expanded="false" aria-controls="verified" { (icon("shield", 17)) span.verify-words #verified-status role="status" { "Signed" } }
                }
                div.verified #verified hidden {
                    p.ok-line { (icon("check", 18)) span { "This version was signed by " span.mono.strong #signer { (self.pin) } } }
                    p.ok-line { (icon("check", 18)) span { "The content matches its fingerprint " span.mono.strong #fingerprint { (self.content) } ", so it has not been changed since." } }
                    p.bad-line #verify-problem hidden {}
                    div.yourself { span { "Check it yourself" } code #verify-command { span { "$" } " kunai verify " @if self.owner { (self.pin) } @else { "<this link>" } } }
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

    /// Details: the versions, the links, the owner's actions. A column on a
    /// wide screen, a sheet from the bottom on a phone.
    fn rail(&self) -> Markup {
        let mut history: Vec<&VersionRow> = self.versions.iter().collect();
        history.sort_by_key(|v| std::cmp::Reverse(v.n));
        html! {
            button.scrim.js type="button" data-do="sheet-close" aria-label="Close" {}
            aside.rail #details aria-label="Details" hidden[self.owner] {
                span.grip aria-hidden="true" {}
                section #history {
                    h2.cap { "Versions" span #version-count { @if !self.owner && !self.fixed { (self.latest) } } }
                    p.pager #newer-page hidden[self.owner || self.paged_from.is_none_or(|b| b > self.latest)] { a #newer-versions href=(self.link) { "Newest versions" } }
                    ol {
                        @for x in &history {
                            li data-n=(x.n) data-cid=(x.cid) data-content=(x.content_cid) {
                                @if x.removed {
                                    span.ver.gone { span.dot {} span { b { "v" (x.n) } span.mono { @if x.by_instance { "removed by the instance" } @else { "removed by its author" } } } }
                                } @else {
                                    @let href = if x.n == self.latest || self.fixed { format!("{}{}", self.link, self.at) } else { format!("{}/v/{}{}", self.link, x.n, self.at) };
                                    a.ver href=(href) aria-current=[(x.n == self.n).then_some("true")] {
                                        span.dot.full[x.n == self.latest] {}
                                        span { span { b { "v" (x.n) } span.mono.diff {} } span.mono { time datetime=(utc(x.created)) title=(utc(x.created)) { (day(x.created)) } } }
                                    }
                                }
                            }
                        }
                    }
                    @let last = history.last().filter(|l| !self.fixed && l.n > 1 && history.len() as u64 == HISTORY_PAGE).map(|l| l.n);
                    p.pager #older-page hidden[last.is_none()] { a #older-versions href={ (self.link) "?before=" (last.unwrap_or(0)) } { "Older versions" } }
                }
                @if self.owner {
                    section #link-panel {
                        h2.cap { "Share links" span #link-count {} }
                        ul.links #links {}
                        p.small #links-none hidden { "Nobody else can open this pin. A share link lets whoever has it read what it covers." }
                        p.small role="status" #links-note {}
                        button.ghost.strong #new-link type="button" aria-expanded="false" aria-controls="link-form" { (icon("plus", 16)) "New link" }
                        form #link-form hidden {}
                    }
                } @else {
                    section #link-panel {
                        h2.cap { "Link" }
                        p.small #link-note {
                            @if self.fixed { "This link shows version " (self.n) " only." } @else { "This link shows the latest version." }
                            " " @if let Some(e) = self.ends { "It ends on " time datetime=(utc(e)) { (utc(e)) } "." } @else { "It works until its owner turns it off." }
                        }
                        p.small { a #report href="/report" { "Report this link" } }
                    }
                }
                span.fingerprint #permalink title="This version's signed record" { (icon_labelled("shield", 16, "Signed")) span { (short_key(self.version)) } }
                @if self.owner { button.unpin #unpin type="button" { (icon("x", 16)) "Unpin" } }
            }
            nav.mnav.js aria-label="Pin" hidden[self.owner] {
                button type="button" data-do="sheet-versions" aria-label="Versions" { (icon("hist", 22)) span #mnav-n { "v" (self.n) } }
                @if self.owner { button type="button" data-do="sheet-links" aria-label="Share" { (icon("link", 22)) span.upto { "Share" } } }
                @else { button type="button" data-do="copy-link" aria-label="Copy link" { (icon("link", 22)) span.upto {} } }
                button type="button" data-do="sheet-more" aria-label="More" { (icon("dots", 22)) }
            }
        }
    }
}

/// The page of a share link. All of it is rendered here; the browser then
/// asks for the grant by its lookup ID and checks what is shown from the
/// signed records up, without sending the token again.
pub fn link_page(s: &AppState, c: LinkPage) -> Response {
    let v = c.version;
    let folder = c.top.entry.kind == Kind::Dir;
    let name = c.covers.or(c.title).unwrap_or(if folder { "Untitled folder" } else { "Untitled pin" });
    let join = |n: &str| if c.path.is_empty() { n.to_string() } else { format!("{}/{n}", c.path) };
    let file_url = |p: &str| if p.is_empty() { c.base.to_string() } else { format!("{}/files/{}", c.base, encode_path(p)) };
    let raw_url = |p: &str| if p.is_empty() { format!("{}/raw", c.base) } else { format!("{}/raw/{}", c.base, encode_path(p)) };
    // A pin of one file is shown by its title and language, a file of a
    // folder by its name.
    let shown = |ch: &Child, t: &str| match c.lang {
        Some(l) if !folder => kunai_render::view(name, l, t),
        _ => kunai_render::view(&ch.entry.name, kunai_core::lang::for_file(&ch.entry.name, t), t),
    };
    let whole = match &c.view {
        View::File { child, text: Some(t) } if !folder && child.entry.kind != Kind::Symlink => Some(shown(child, t)),
        _ => None,
    };
    let kind = if folder { "folder" } else { whole.as_ref().map_or("text", |v| v.kind.as_str()) };
    let f = Frame {
        owner: false,
        pin: &v.pin,
        n: v.n,
        latest: c.latest,
        created: v.created,
        version: &v.cid,
        content: &v.content_cid,
        versions: c.versions,
        paged_from: c.paged_from,
        link: c.link,
        name,
        kind,
        size: Some(c.top.entry.size),
        download: (c.top.entry.size <= s.cfg.link_max_bytes).then(|| format!("{}/{}", c.base, if folder { "bundle" } else { "raw" })),
        at: if c.path.is_empty() { String::new() } else { format!("/files/{}", encode_path(c.path)) },
        fixed: c.fixed,
        ends: c.ends,
        official: s.official.of(&v.pin),
    };
    let segs: Vec<&str> = c.path.split('/').filter(|s| !s.is_empty()).collect();
    let file = match &c.view {
        View::File { child, text } => Some((child, text)),
        _ => None,
    };
    let content = html! {
        section #content data-kind=(kind) {
            @if !folder {
                @match (&whole, file) {
                    (Some(view), _) => div #rendered { (Markup::from_already_escaped(view.html.clone())) },
                    (None, Some((ch, Some(t)))) if ch.entry.kind == Kind::Symlink => p.none #symlink { "A symbolic link to " code { (t) } },
                    (None, Some((ch, _))) => (no_preview(s, c.base, "", name, ch.entry.size)),
                    _ => {},
                }
            } @else {
                @if file.is_none() && c.covers.is_none() {
                    div.clone #clone {
                        div { (icon("term", 18)) span.mono #clone-line { "git clone " span #clone-url { (crate::official::clone_base(&s.cfg.public_url)) (c.link) } } button.js #copy-clone type="button" aria-label="Copy the clone command" { span { "Copy" } (icon("link", 18)) } }
                        p { span { "First time? Install the Kunai CLI once:" } code { (s.cfg.install_command) } a href="/cli" { "How it works" } }
                    }
                }
                div.box #files {
                    nav #crumbs aria-label="Path" {
                        a #root-crumb href=(file_url("")) aria-current=[segs.is_empty().then_some("page")] { (name) }
                        @for (i, s) in segs.iter().enumerate() {
                            (icon("chev", 14))
                            @if i + 1 == segs.len() { span aria-current="page" { (s) } } @else { a href=(file_url(&segs.iter().take(i + 1).copied().collect::<Vec<_>>().join("/"))) { (s) } }
                        }
                        span.filemeta #file-meta { @if let Some((child, text)) = file {
                            @if let (Some(t), true) = (text, child.entry.kind != Kind::Symlink) { (kunai_render::line_count(t)) " lines · " } (size(child.entry.size))
                        } }
                        @if file.is_some_and(|(ch, _)| ch.entry.size <= s.cfg.link_max_bytes) { a.ib #download href=(raw_url(c.path)) download=(segs.last().copied().unwrap_or_default()) aria-label="Download this file" title="Download this file" { (icon("dwn", 18)) } }
                    }
                    div #at-path {
                        @match &c.view {
                            View::Dir(children, _) => {
                                @if children.is_empty() { p.none { "This folder is empty." } }
                                @else { ul.listing #listing { @for ch in folders_first(children) { (entry_row(ch, &file_url(&join(&ch.entry.name)))) } } }
                            },
                            View::File { child, text } => {
                                @match (child.entry.kind, text) {
                                    (Kind::Symlink, Some(t)) => p.none #symlink { "A symbolic link to " code { (t) } },
                                    (Kind::Gitlink, _) => p.none { "A submodule. Its content is not part of this pin." },
                                    (_, Some(t)) => div #rendered { (Markup::from_already_escaped(shown(child, t).html)) },
                                    (_, None) => (no_preview(s, c.base, c.path, &child.entry.name, child.entry.size)),
                                }
                            },
                        }
                    }
                }
                @if let View::Dir(_, Some((readme, text))) = &c.view {
                    div.box #readme { p.boxname { (icon("doc", 16)) (readme) } (Markup::from_already_escaped(kunai_render::render(text, kunai_core::lang::for_file(readme, text)))) }
                }
            }
        }
    };
    let main = html! {
        div #pin hidden data-pin=(v.pin) data-version=(v.cid) data-content=(v.content_cid) data-n=(v.n) data-latest=(c.latest)
            data-link=(c.link) data-base=(c.base) data-path=(c.path) data-name=(name) data-lang=(c.lang.unwrap_or_default())
            data-repo=(folder) data-whole=(c.covers.is_none()) data-fixed=(c.fixed) data-official=(f.official.is_some()) {}
        main.pane #main tabindex="-1" { div.view #view { (f.bar()) div.scroll #scroll { (f.byline()) (content) } } }
        (f.rail())
    };
    let mut r = page(shell(s, &format!("{name} · kunai"), "pin", main));
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// The page of every share link that does not work, whatever the reason.
pub fn dead_link(s: &AppState) -> Response {
    let main = html! { main.pane #main tabindex="-1" { div.scroll.center #turned-off data-status="404" { (off_notice()) } } };
    let mut r = page(shell(s, "This link was turned off · kunai", "notice", main));
    *r.status_mut() = StatusCode::NOT_FOUND;
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// A file whose bytes are not shown: a download, or above
/// `KUNAI_LINK_MAX_BYTES` the command that fetches it.
fn no_preview(s: &AppState, base: &str, path: &str, name: &str, bytes: u64) -> Markup {
    if bytes > s.cfg.link_max_bytes {
        return html! {
            div.nopreview #too-large {
                span.round { (icon("term", 24)) }
                strong { (name) }
                p { (size(bytes)) ". This is too large for a browser. Fetch it in a terminal:" }
                div.clone { div {
                    span.mono #get-line { (crate::link::get_command(s, base, path)) }
                    button.js #copy-get type="button" aria-label="Copy the command" { span { "Copy" } }
                } }
            }
        };
    }
    let href = if path.is_empty() { format!("{base}/raw") } else { format!("{base}/raw/{}", encode_path(path)) };
    html! {
        div.nopreview #binary {
            span.round { (icon("doc", 24)) }
            strong { "No preview for this file" }
            p { "It is stored and versioned like the rest. Download it to open it." }
            a.solid #download-big href=(href) download=(name) { (icon("dwn", 18)) "Download " (size(bytes)) }
        }
    }
}

/// A directory as it is shown: folders, then everything else, each in the
/// signed order (by name). `foldersFirst` in pin.js does the same: the browser
/// compares the rows with the verified directory.
fn folders_first(children: &[Child]) -> impl Iterator<Item = &Child> {
    let dir = |c: &&Child| c.entry.kind == Kind::Dir;
    children.iter().filter(dir).chain(children.iter().filter(move |c| !dir(c)))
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

fn entry_row(ch: &Child, href: &str) -> Markup {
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
            @if kind == Kind::Gitlink { span.row { (inner) } } @else { a.row href=(href) { (inner) } }
        }
    }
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
