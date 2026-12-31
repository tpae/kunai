//! Server-rendered pages. The import map is their one inline script, and
//! the content security policy allows no other.

use crate::assets;
use crate::db::VersionRow;
use crate::state::AppState;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html as AxumHtml, IntoResponse, Response};
use kunai_core::links::encode_path;
use kunai_core::tree::{Child, Kind};
use maud::{DOCTYPE, Html as Markup, html};

/// The icons of the app, as one hidden sprite: `<use href="#i-plus">`.
const SPRITE: &str = include_str!("../static/icons.svg");

pub const SOURCE_URL: &str = "https://github.com/tpae/kunai";

fn icon(name: &str, size: u32) -> Markup {
    html! { svg width=(size) height=(size) aria-hidden="true" { use href={ "#i-" (name) } {} } }
}

/// A link that is only an icon. What it does is said to a screen reader and
/// under the pointer; a test holds every page to that.
fn icon_link(id: &str, href: &str, name: &str, label: &str) -> Markup {
    html! { a.ib id=(id) href=(href) aria-label=(label) title=(label) { (icon(name, 20)) } }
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

/// A page that anybody may find, and what is said of it where it is found.
pub struct Public {
    path: &'static str,
    title: &'static str,
    /// One or two sentences: a search engine shows some 160 letters.
    says: &'static str,
}

static PUBLIC: [Public; 5] = [
    Public {
        path: "/",
        title: "kunai · Private links for people and AI agents",
        says: "Paste text or drop a file, a folder or a repo, and get a private link for a person or an AI agent. Encrypted, signed, versioned and open source.",
    },
    Public {
        path: "/welcome",
        title: "Share anything with a private link · kunai",
        says: "How kunai works: paste or drop something, press once, and send the link. What is encrypted, who can read it, and how to turn a link off again.",
    },
    Public {
        path: "/cli",
        title: "Publish files and repos from the terminal · kunai",
        says: "Install the kunai command line, publish files, folders and whole git repositories, share them by link, and clone them with plain git.",
    },
    Public {
        path: "/about",
        title: "About kunai: questions and answers",
        says: "What kunai is, who can read what you share, how an AI agent opens a link, how long links last, what it costs, and how to check what is served.",
    },
    Public {
        path: "/plans",
        title: "Plans and limits · kunai",
        says: "What each plan of this kunai instance holds: the largest file, the size of a pin and of an account, and how many share links.",
    },
];

impl Public {
    pub fn at(path: &str) -> Option<&'static Public> {
        PUBLIC.iter().find(|p| p.path == path)
    }
}

/// `/sitemap.xml`. A guide that an official pin took over is behind a share link, which is not listed.
pub async fn sitemap(State(s): State<AppState>) -> Response {
    let own = PUBLIC.iter().filter(|p| s.official.by_slug(p.path.trim_start_matches('/')).is_none_or(|o| !o.works(&s)));
    let all: String = own.map(|p| format!("<url><loc>{}</loc></url>\n", html! { (s.url(p.path)) }.into_string())).collect();
    let text = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n{all}</urlset>\n");
    assets::guide("application/xml", text)
}

/// What a page says of itself to search engines and to what draws a preview of
/// a link. Of anything but a public page that is the same for all: a preview
/// stands in a chat that others read, and the name of what a link opens is not
/// for them, nor is the link (D425).
fn found(s: &AppState, page: &str, p: Option<&Public>) -> Markup {
    let (title, says) = match p {
        Some(p) => (p.title, p.says),
        None if page == "pin" => ("Shared with you on kunai", "Open the link to read it. Whoever has the link can."),
        None => ("kunai", "Private links for people and AI agents."),
    };
    html! {
        @if let Some(p) = p {
            meta name="description" content=(says);
            link rel="canonical" href=(s.url(p.path));
            meta property="og:url" content=(s.url(p.path));
        } @else {
            meta name="robots" content="noindex";
        }
        meta property="og:type" content="website";
        meta property="og:site_name" content="kunai";
        meta property="og:title" content=(title);
        meta property="og:description" content=(says);
        meta property="og:image" content=(s.url(&assets::url("og.png")));
        meta property="og:image:type" content="image/png";
        meta property="og:image:width" content="1200";
        meta property="og:image:height" content="630";
        meta property="og:image:alt" content="kunai: private links for people and AI agents";
        meta name="twitter:card" content="summary_large_image";
    }
}

/// One page of the app: one bar and `main`. Everything is a real link or a
/// real button; scripts add the behaviour.
/// `data-*` on `<body>` tells the scripts what the instance says about itself.
pub fn shell(s: &AppState, title: &str, page: &str, main: Markup) -> Markup {
    whole(s, title, page, None, main)
}

/// The same for a page that is in [`PUBLIC`].
fn public(s: &AppState, path: &str, page: &str, main: Markup) -> Markup {
    let p = Public::at(path);
    whole(s, p.map_or("kunai", |p| p.title), page, p, main)
}

fn whole(s: &AppState, title: &str, page: &str, listed: Option<&Public>, main: Markup) -> Markup {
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
                link rel="icon" href=(assets::url("favicon.ico")) sizes="32x32";
                link rel="icon" type="image/svg+xml" href=(assets::url("favicon.svg"));
                link rel="apple-touch-icon" href=(assets::url("apple-touch-icon.png"));
                (found(s, page, listed))
                // These start as an outline of a few kilobytes: whole before the first
                // paint, not in halves. It costs 2 ms, so not where the first paint can be read.
                @if matches!(page, "own" | "me" | "pins") { link rel="expect" href="#end" blocking="render"; }
                link rel="stylesheet" href=(assets::url("style.css")) integrity=(assets::integrity("style.css"));
                // Before anything is painted: the chosen theme, and whether this browser
                // holds a key. After the style sheet, for which it waits: it asks how wide
                // the window is, and a browser that has to say so without a style sheet
                // takes it that this page wants no transition from the one before.
                // `crossorigin`: Integrity-Policy counts a hash only on a request
                // in CORS mode, and blocks the script without a word otherwise.
                script src=(assets::url("theme.js")) integrity=(assets::integrity("theme.js")) crossorigin="anonymous" {}
                // Both are on every page, and a font that is not there in time is
                // not swapped in later (`font-display: optional`).
                @for f in ["space-grotesk-latin-wght-normal.woff2", "jetbrains-mono-latin-wght-normal.woff2"] {
                    link rel="preload" as="font" type="font/woff2" crossorigin="anonymous" href=(assets::url(f));
                }
                // The hashes of everything that scripts load, before the first of them.
                script type="importmap" { (Markup::from_already_escaped(assets::import_map().into())) }
                @for m in assets::modules(page).iter().skip(1) {
                    link rel="modulepreload" href=(assets::url(m)) integrity=(assets::integrity(m));
                }
                script type="module" src=(assets::url("app.js")) integrity=(assets::integrity("app.js")) {}
            }
            body data-page=(page) data-plan=(plan) data-accounts=(if s.plans.accounts == crate::plans::Accounts::Optional { "optional" } else { "required" }) data-limits=(crate::plans::limits_json(&limits).to_string()) {
                (Markup::from_already_escaped(SPRITE.into()))
                a.skip href="#main" { "Skip to the content" }
                header.top #top {
                    a.logo href="/" data-do="new" aria-label="kunai, new pin" title="New pin" aria-keyshortcuts="Alt+N" { svg width="84" height="21" aria-hidden="true" { use href="#i-lk" {} } }
                    span.grow {}
                    a.ib #to-mine href="/pins" data-when="in" aria-label="Your pins" title="Your pins" aria-current=[(page == "pins").then_some("page")] { (icon("grid", 20)) }
                    a.ib #to-account href="/me" data-when="in" aria-label="Account" title="Account" aria-current=[(page == "me").then_some("page")] { (icon("key", 20)) }
                    a.ib #to-signin href="/signin" data-when="out" aria-label="Sign in" title="Sign in" aria-current=[(page == "signin").then_some("page")] { (icon("key", 20)) }
                    button.ib.js #theme type="button" data-do="theme" aria-label="Switch theme" title="Switch theme" { span.to-light { (icon("sun", 20)) } span.to-dark { (icon("moon", 20)) } }
                }
                (main)
                div #end hidden {}
            }
        }
    }
}

/// Where the rest of kunai is, at the foot of the account and sign-in pages.
fn elsewhere() -> Markup {
    html! {
        nav.elsewhere aria-label="More" {
            a href="/cli" { (icon("term", 18)) "CLI" }
            a href="/about" { (icon("info", 18)) "About" }
            a href=(SOURCE_URL) { (icon("branch", 18)) "Source" }
            a.mono #build href="/static/manifest.txt" title="What this instance serves you. `kunai check-app` compares it with the signed release." { (icon("shield", 18)) (assets::build_id()) }
        }
    }
}

/// How much of something is used: `fillMeter` in ui.js says how much.
fn meter() -> Markup {
    html! { span.meter aria-hidden="true" { svg viewBox="0 0 1 1" preserveAspectRatio="none" { rect width="1" height="1" transform="scale(0 1)" {} } } }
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

/// How long a link lives, as it is asked for: `value` is read by scripts.
fn ends(id: &str) -> Markup {
    html! {
        select id=(id) aria-label="How long the link works" title="How long the link works" {
            option value="1h" { "1h" } option value="1d" { "1d" } option value="7d" selected { "7d" } option value="" aria-label="No end" { "∞" }
        }
    }
}

/// The answer of an address that has a page for people and a text for programs.
fn negotiated(mut r: Response) -> Response {
    r.headers_mut().insert(header::VARY, HeaderValue::from_static("Accept"));
    r
}

fn markdown(text: String) -> Response {
    let mut r = ([(header::CONTENT_TYPE, "text/markdown; charset=utf-8")], text).into_response();
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    negotiated(r)
}

/// What kunai is, under the field of the first page, for whoever has no key
/// here yet, for search engines and for agents that read pages.
fn what_it_is(s: &AppState) -> Markup {
    html! {
        section.what #what data-when="out" itemscope itemtype="https://schema.org/WebApplication" {
            meta itemprop="name" content="kunai";
            meta itemprop="url" content=(s.url("/"));
            meta itemprop="applicationCategory" content="DeveloperApplication";
            meta itemprop="operatingSystem" content="Web, Linux, macOS";
            meta itemprop="isAccessibleForFree" content="true";
            meta itemprop="image" content=(s.url(&assets::url("og.png")));
            h2 { "Private links for people and AI agents" }
            p itemprop="description" { "kunai is an open-source way to hand over text, files, folders and git repositories. Paste or drop something, press once, and send the link. Whoever has it can read what you shared and follow each new version, until you turn it off." }
            dl {
                div { dt { "Encrypted" } dd { "Your browser encrypts with a key only you hold. The server can read a pin only while a share link for it exists, and only when that link is used." } }
                div { dt { "Made for agents" } dd { "An agent reads a link with one web request, waits for the next version, and can answer with a link of its own." } }
                div { dt { "Signed" } dd { "Every version is signed and linked to the one before it, so anyone with the link can check that it is what you published." } }
            }
            nav.elsewhere aria-label="More about kunai" {
                a href="/welcome" { (icon("go", 18)) "How it works" }
                a href="/agents.txt" { (icon("code", 18)) "For agents" }
                a href="/cli" { (icon("term", 18)) "CLI" }
                a href="/about" { (icon("info", 18)) "Questions" }
                a href="/plans" { (icon("grid", 18)) "Limits" }
            }
        }
    }
}

/// `/`: a new pin. `/#new-version=<pin>` is the same page for a new version.
pub async fn editor(State(s): State<AppState>, asked: HeaderMap) -> Response {
    if crate::serve::wants_markdown(&asked) {
        return markdown(assets::llms_text(&s));
    }
    let main = html! {
        main #main tabindex="-1" {
            h1.vh #compose-title { "New pin" }
            form.composer.js #publish-form {
                div.card {
                    div.namerow {
                        span #name-icon { (icon("doc", 18)) }
                        label.vh for="fname" { "Name" }
                        input.mono #fname type="text" value="untitled.md" autocomplete="off" spellcheck="false" maxlength="200";
                        span.chip #to-v hidden {}
                        button.ib #remove-folder type="button" aria-label="Remove these files" title="Remove these files" hidden { (icon("x", 18)) }
                    }
                    label.vh for="text" { "What you want to share" }
                    textarea.mono #text spellcheck="false" autofocus placeholder=" " {}
                    // Until there is something in it: text, files and folders go here.
                    div.hint aria-hidden="true" { (icon("doc", 30)) (icon("folder", 30)) (icon("img", 30)) }
                    div #preview hidden {}
                    div #folder hidden {}
                    div #note hidden {}
                    div.pinrow {
                        button.ib #pick-files type="button" aria-label="Add files" title="Add files" { (icon("upl", 20)) }
                        button.ib #pick-folder type="button" aria-label="Add a folder" title="Add a folder" { (icon("folder", 20)) }
                        button.ib #show-preview type="button" aria-label="Preview" title="Preview" aria-pressed="false" { (icon("eye", 20)) }
                        span.grow {}
                        (ends("ends"))
                        button.go #publish type="submit" aria-label="Get a link" title="Get a link" { (icon("link", 22)) }
                    }
                }
                input #files type="file" multiple hidden;
                input #dir type="file" webkitdirectory hidden;
            }
            (note_noscript("Making a pin needs JavaScript: your browser makes the key, encrypts and signs, so that kunai never holds any of it. Opening a share link works without it."))
            div.center #landed hidden {}
            (what_it_is(&s))
        }
    };
    negotiated(page(public(&s, "/", "editor", main)))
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
    html! { a.go href="/" aria-label="Make a pin of your own" title="Make a pin of your own" { (icon("plus", 22)) } }
}

fn say(s: &AppState, status: StatusCode, title: &str, id: &str, body: Markup) -> Response {
    let main = html! { main #main tabindex="-1" { div.center id=(id) data-status=(status.as_u16()) { (body) } } };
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
        main #main tabindex="-1" {
            div.center #signin {
                (notice("key", 30, "Sign in", html! { "No password and no email." }, html! {
                    button.big.js #passkey-go type="button" { (icon("key", 20)) span { "Passkey" } }
                    div.choice #passkey-choice hidden {}
                    button.under.js #keyfile-go type="button" { "Key file" }
                    input #seed-import type="file" accept=".txt,text/plain" hidden;
                    button.under.js #phrase-go type="button" { "Recovery phrase" }
                    div.phrasebox #phrase-box hidden {}
                    p #key-status role="status" {}
                    (note_noscript("Signing in needs JavaScript: your key stays in this browser."))
                }))
                (elsewhere())
            }
        }
    };
    page(shell(&s, "Sign in · kunai", "signin", main))
}

/// `/me`: the ways back into the account, and how much of it is used.
pub async fn me(State(s): State<AppState>) -> Response {
    let main = html! {
        main #main tabindex="-1" {
            h1.vh { "Account" }
            div.outline.account aria-hidden="true" { @for _ in 0..5 { span {} } }
            div.accountpage {
                a.go #signin-row href="/signin" data-when="out" aria-label="Sign in" title="Sign in" { (icon("key", 22)) }
                section.ways #ways aria-labelledby="ways-title" hidden {
                    div.count #ways-count { (icon("alert", 20)) p { b #ways-title {} " " span #ways-words {} } }
                    ul #ways-list {}
                    div.way #phrase-way hidden { (icon("doc", 18)) span { "Recovery phrase" } }
                    button.way.js #seed-export type="button" { (icon("down", 18)) span { "Key file" } }
                    button.way.js #passkey-create type="button" { (icon("plus", 18)) span { "Add a passkey" } }
                }
                p #key-status role="status" {}
                section.plan #plan-group aria-label="Usage" data-when="in" {
                    div.line { b #plan-name {} span.mono #plan-pct {} }
                    (meter())
                    p.strong #plan-problem hidden {}
                }
                div.line {
                    button.keycopy.js #copy-key type="button" aria-label="Copy the ID of this account" title="Copy the ID of this account" data-when="in" { span.mono {} (icon("copy", 16)) }
                    span.grow {}
                    button.ib.js #sign-out type="button" aria-label="Sign out" title="Sign out" data-when="in" { (icon("out", 20)) }
                }
                (note_noscript("Your key and your pins are kept in this browser, so this page needs JavaScript."))
                (elsewhere())
            }
        }
    };
    page(shell(&s, "Account · kunai", "me", main))
}

/// `/pins`: your pins, the last changed first, and the links you saved while
/// this page still offered to.
pub async fn pins(State(s): State<AppState>) -> Response {
    let main = html! {
        main #main tabindex="-1" {
            h1.vh { "Your pins" }
            div.search.js { (icon("search", 18)) label.vh for="pq" { "Find a pin by its name" } input #pq type="search" autocomplete="off" spellcheck="false"; span.mono #pin-count {} }
            p.rebuilding #rebuilding role="status" hidden {}
            ul.outline.pins aria-hidden="true" { @for _ in 0..9 { li { span {} span {} } } }
            div #lists {
                ul.pinlist #saved hidden {}
                ul.pinlist.lane #pinlist {}
                div.none.js #pins-empty hidden { a.go href="/" aria-label="New pin" title="New pin" { (icon("plus", 22)) } p { "Nothing pinned yet." } }
                p.none #pins-none role="status" hidden { "No pin has that name." }
            }
            (note_noscript("Your pins are listed from the key in this browser, so this page needs JavaScript."))
        }
    };
    page(shell(&s, "Pins · kunai", "pins", main))
}

/// `/plans`: what this instance's plans hold. There are no payments.
pub async fn plans(State(s): State<AppState>) -> Response {
    let size = |v: Option<u64>| v.map(crate::plans::human).unwrap_or_else(|| "no limit".into());
    let main = html! {
        main #main tabindex="-1" {
            div { article.doc {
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
    page(public(&s, "/plans", "plans", main))
}

/// `/welcome`, `/cli`, `/about`: the official pin of that name, or, on an
/// instance that names none or whose link no longer works, the same text from this build, unsigned.
pub async fn guide(State(s): State<AppState>, asked: HeaderMap, axum::extract::OriginalUri(uri): axum::extract::OriginalUri) -> Response {
    let slug = uri.path().trim_matches('/');
    if let Some(p) = s.official.by_slug(slug).filter(|p| p.works(&s)) {
        let mut r = (StatusCode::FOUND, [(header::LOCATION, p.href())]).into_response();
        r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        return r;
    }
    if crate::serve::wants_markdown(&asked) {
        return guide_of(&s, slug);
    }
    let Some((_, text)) = crate::official::builtin(&s, slug) else {
        return error_page(&s, StatusCode::NOT_FOUND);
    };
    let main = html! {
        main #main tabindex="-1" {
            section #content data-kind="text" { (Markup::from_already_escaped(kunai_render::render(&text, "markdown"))) }
        }
    };
    negotiated(page(public(&s, uri.path(), "guide", main)))
}

/// `/about.md` and so on: the text of a guide.
pub async fn guide_text(State(s): State<AppState>, axum::extract::OriginalUri(uri): axum::extract::OriginalUri) -> Response {
    let slug = uri.path().trim_start_matches('/').trim_end_matches(".md");
    if let Some(p) = s.official.by_slug(slug).filter(|p| p.works(&s)) {
        return (StatusCode::FOUND, [(header::LOCATION, format!("{}/raw", p.href())), (header::CACHE_CONTROL, "no-cache".into())]).into_response();
    }
    guide_of(&s, slug)
}

fn guide_of(s: &AppState, slug: &str) -> Response {
    crate::official::builtin(s, slug).map_or_else(|| error_page(s, StatusCode::NOT_FOUND), |(_, text)| markdown(text))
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
    let main = html! { main #main tabindex="-1" { div.center #unavailable data-status=(status.as_u16()) { (body) } } };
    let mut r = page(shell(s, &format!("{title} · kunai"), "notice", main));
    *r.status_mut() = status;
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// Versions listed per page on the pin page.
pub const HISTORY_PAGE: u64 = 50;

/// `2026-12-21 14:03 UTC`, without a date library.
pub fn utc(ts: u64) -> String {
    let secs = ts % 86_400;
    let (y, m, d) = kunai_core::util::civil_from_days((ts / 86_400) as i64);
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
    // Two pages in one: the notice for anybody, and, in a browser that holds a
    // key, the owner's page with an outline of its content (`data-own`).
    let f = Frame { owner: true, kind: "text", ..Default::default() };
    let main = html! {
        main #main tabindex="-1" {
            div.center #private-pin {
                (notice("lock", 30, "This pin is private", html! { "Its owner can create a share link for it." }, make_your_own()))
            }
            // Blank here; the owner's browser fills it.
            div.view.owned #view {
                (f.bar())
                (Frame::share())
                div.outline.page aria-hidden="true" { @for _ in 0..8 { span {} } }
                section #content { div.box #files hidden { nav #crumbs aria-label="Path" hidden {} div #at-path {} } }
            }
        }
        div #pin hidden {}
    };
    page(shell(s, "Pin · kunai", "own", main))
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

/// The bar of a pin. The server fills it for a share link; at a pin's own
/// address it is blank, and the owner's browser fills it on the device.
#[derive(Default)]
struct Frame<'a> {
    owner: bool,
    n: u64,
    latest: u64,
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
    official: bool,
    /// It shows a text, which can be copied.
    text: bool,
}

impl Frame<'_> {
    fn bar(&self) -> Markup {
        html! {
            header.pinbar {
                span.kind #kind-icon { (icon(kind_icon(self.kind), 20)) }
                h1 #pin-title { (self.name) }
                @if self.official { (badge()) }
                span.mono #pin-size { @if let Some(n) = self.size { (size(n)) } }
                div.acts {
                    // First, so that it moves nothing when it comes to an owner's page.
                    button.ib.js #copy-text type="button" aria-label="Copy the text" title="Copy the text" hidden[!self.text] { (icon("copy", 20)) }
                    (self.history())
                    // What the check of the signature says; a failure is said across the page.
                    span.ib.js #verified data-state="checking" title="Not checked yet" { (icon("shield", 20)) span.vh #verified-status role="status" {} }
                    @if self.owner {
                        a.ib #raw-link hidden href="#" aria-label="Download" title="Download" { (icon("down", 20)) }
                        (icon_link("new-version", "/", "pen", "New version"))
                        button.ib #unpin type="button" aria-label="Delete this pin" title="Delete this pin" { (icon("trash", 20)) }
                        button.ib.strong #share-open type="button" aria-haspopup="dialog" aria-expanded="false" aria-controls="share" aria-label="Share links" title="Share links" { (icon("link", 20)) }
                    } @else {
                        @if let Some(d) = &self.download { a.ib #raw-link href=(d) download aria-label="Download" title="Download" { (icon("down", 20)) } }
                        button.ib.js.strong #copy-link type="button" aria-label="Copy the link" title="Copy the link" { (icon("link", 20)) }
                    }
                }
            }
            p.wrong #verify-problem role="alert" hidden {}
        }
    }

    /// The older versions, in a menu that works without scripts. It is there
    /// when there is more than one; at a pin's own address it starts hidden.
    fn history(&self) -> Markup {
        let mut rows: Vec<&VersionRow> = self.versions.iter().collect();
        rows.sort_by_key(|v| std::cmp::Reverse(v.n));
        let last = rows.last().filter(|l| l.n > 1 && rows.len() as u64 == HISTORY_PAGE).map(|l| l.n);
        html! {
            @if self.owner || (!self.fixed && self.latest > 1) {
                details.versions #versions hidden[self.owner] {
                    summary aria-label="Versions" title="Versions" { span.mono { @if !self.owner { (version_label(self.n, self.latest)) } } (icon("chev", 14)) }
                    div #history {
                        a.pager #newer-versions href=(self.link) aria-label="Newest versions" title="Newest versions" hidden[self.paged_from.is_none_or(|b| b > self.latest)] { (icon("up", 16)) }
                        ol {
                            @for x in &rows {
                                li data-n=(x.n) {
                                    @if x.removed {
                                        @let why = if x.by_instance { "Removed by the instance" } else { "Removed by its author" };
                                        span.gone title=(why) { b { "v" (x.n) } (icon("trash", 14)) span.vh { (why) } }
                                    } @else {
                                        @let href = if x.n == self.latest { format!("{}{}", self.link, self.at) } else { format!("{}/v/{}{}", self.link, x.n, self.at) };
                                        a href=(href) aria-current=[(x.n == self.n).then_some("true")] { b { "v" (x.n) } time.mono datetime=(utc(x.created)) title=(utc(x.created)) { (day(x.created)) } }
                                    }
                                }
                            }
                        }
                        a.pager #older-versions href={ (self.link) "?before=" (last.unwrap_or(0)) } aria-label="Older versions" title="Older versions" hidden[last.is_none()] { (icon("dots", 16)) }
                    }
                }
            }
        }
    }

    /// The share links, for the owner: under their button.
    fn share() -> Markup {
        html! {
            div.sharepanel #share role="dialog" aria-label="Share links" tabindex="-1" hidden {
                form #link-form {
                    div.seg #link-what role="group" aria-label="What the link shows" hidden {}
                    div.line { (ends("link-ends")) button.go #make-link type="submit" aria-label="Copy a new link" title="Copy a new link" { (icon("link", 20)) (icon("plus", 14)) } }
                    div #link-note {}
                }
                ul.links #links aria-label="Links that work now" {}
                p.small role="status" #links-note {}
            }
        }
    }
}

/// `v3`, or `v2/3` for one that is not the newest.
fn version_label(n: u64, latest: u64) -> String {
    if n < latest { format!("v{n}/{latest}") } else { format!("v{n}") }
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
        n: v.n,
        latest: c.latest,
        versions: c.versions,
        paged_from: c.paged_from,
        link: c.link,
        name,
        kind,
        size: Some(c.top.entry.size),
        download: (c.top.entry.size <= s.cfg.link_max_bytes).then(|| format!("{}/{}", c.base, if folder { "bundle" } else { "raw" })),
        at: if c.path.is_empty() { String::new() } else { format!("/files/{}", encode_path(c.path)) },
        fixed: c.fixed,
        official: s.official.of(&v.pin).is_some(),
        text: matches!(c.view, View::File { text: Some(_), .. }),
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
                div.box #files {
                    @if !segs.is_empty() {
                        nav #crumbs aria-label="Path" {
                            a #root-crumb href=(file_url("")) { (name) }
                            @for (i, s) in segs.iter().enumerate() {
                                (icon("chev", 14))
                                @if i + 1 == segs.len() { span aria-current="page" { (s) } } @else { a href=(file_url(&segs.iter().take(i + 1).copied().collect::<Vec<_>>().join("/"))) { (s) } }
                            }
                            @if let Some((child, _)) = file {
                                span.filemeta #file-meta { (size(child.entry.size)) }
                                @if child.entry.size <= s.cfg.link_max_bytes { a.ib #download href=(raw_url(c.path)) download=(segs.last().copied().unwrap_or_default()) aria-label="Download this file" title="Download this file" { (icon("down", 18)) } }
                            }
                        }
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
                    div.box #readme { (Markup::from_already_escaped(kunai_render::render(text, kunai_core::lang::for_file(readme, text)))) }
                }
            }
        }
    };
    let main = html! {
        div #pin hidden data-pin=(v.pin) data-version=(v.cid) data-content=(v.content_cid) data-n=(v.n) data-latest=(c.latest)
            data-link=(c.link) data-base=(c.base) data-path=(c.path) data-name=(name) data-lang=(c.lang.unwrap_or_default())
            data-repo=(folder) data-whole=(c.covers.is_none()) data-fixed=(c.fixed) data-official=(f.official) {}
        main #main tabindex="-1" {
            div.view #view {
                (f.bar())
                (content)
                footer.foot {
                    @if let Some(e) = c.ends { span #link-ends title="The link ends then" { (icon("hist", 16)) span.vh { "The link ends on " } time datetime=(utc(e)) { (day(e)) } } }
                    a #report href="/report" { (icon("alert", 16)) "Report" }
                }
            }
        }
    };
    let mut r = page(shell(s, &format!("{name} · kunai"), "pin", main));
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// The page of every whole share link that does not work, whatever the reason.
pub fn dead_link(s: &AppState) -> Response {
    no_link(s, "turned-off", "This link was turned off", "It has expired or its owner turned it off. Ask them to send you a new one.")
}

/// What a preview of a share link is drawn from: the same for every link,
/// whether or not it works, and made without looking at it. So a preview does
/// not count as a use of the link, and what it opens goes to no chat's server.
pub fn card(s: &AppState) -> Response {
    let words = html! { "Open the link to read it." };
    let main = html! { main #main tabindex="-1" { div.center { (notice("link", 30, "Shared with you on kunai", words, html! {})) } } };
    let mut r = page(shell(s, "Shared with you on kunai", "pin", main));
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// The page of an address that stops before the link does.
pub fn cut_link(s: &AppState) -> Response {
    no_link(
        s,
        "not-complete",
        "This link is not complete",
        "Part of the address is missing, so the pin cannot be opened. Ask the sender to copy the whole link again.",
    )
}

fn no_link(s: &AppState, id: &str, title: &str, words: &str) -> Response {
    let main = html! { main #main tabindex="-1" { div.center id=(id) data-status="404" { (notice("link", 30, title, html! { (words) }, make_your_own())) } } };
    let mut r = page(shell(s, &format!("{title} · kunai"), "notice", main));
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
                p { (size(bytes)) ". Too large for a browser. In a terminal:" }
                div.command {
                    span.mono #get-line { (crate::link::get_command(s, base, path)) }
                    button.ib.js #copy-get type="button" aria-label="Copy the command" title="Copy the command" { (icon("copy", 18)) }
                }
            }
        };
    }
    let href = if path.is_empty() { format!("{base}/raw") } else { format!("{base}/raw/{}", encode_path(path)) };
    html! {
        div.nopreview #binary {
            span.round { (icon("doc", 24)) }
            p { "No preview." }
            a.solid #download-big href=(href) download=(name) aria-label={ "Download, " (size(bytes)) } title="Download" { (icon("down", 18)) (size(bytes)) }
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
