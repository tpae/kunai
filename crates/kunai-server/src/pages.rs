//! Server-rendered pages. The import map is their one inline script, and
//! the content security policy allows no other.

use crate::assets;
use crate::db::VersionRow;
use crate::state::AppState;
use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{Html as AxumHtml, IntoResponse, Response};
use kunai_core::links::encode_path;
use kunai_core::tree::{Child, Kind};
use maud::{DOCTYPE, Html as Markup, html};

/// The icons of the app, as one hidden sprite: `<use href="#i-plus">`.
const SPRITE: &str = include_str!("../static/icons.svg");

/// What the app says about who can read a pin, word for word.
pub const PROMISE: &str =
    "Your pins are encrypted with a key only you hold. We can read one only while a share link for it exists, and only when that link is used.";

pub const SOURCE_URL: &str = "https://github.com/tpae/kunai";

fn icon(name: &str, size: u32) -> Markup {
    html! { svg width=(size) height=(size) aria-hidden="true" { use href={ "#i-" (name) } {} } }
}

/// `k51q…9fq2`.
pub fn short_key(k: &str) -> String {
    match (k.get(..4), k.get(k.len().saturating_sub(4)..)) {
        (Some(a), Some(b)) if k.len() > 9 => format!("{a}…{b}"),
        _ => k.into(),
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
    guide_page(&s, slug, name, &text)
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

/// A directory as it is shown: folders, then everything else, each in the
/// signed order (by name). `foldersFirst` in pin.js does the same: the browser
/// compares the rows with the verified directory.
fn folders_first(children: &[Child]) -> impl Iterator<Item = &Child> {
    let dir = |c: &&Child| c.entry.kind == Kind::Dir;
    children.iter().filter(dir).chain(children.iter().filter(move |c| !dir(c)))
}

/// A button or link on the line. One with neither `href` nor `form` is given
/// its work by the scripts, and is not there without them.
#[derive(Default)]
struct Act<'a> {
    id: &'a str,
    label: &'a str,
    main: bool,
    href: Option<&'a str>,
    form: Option<&'a str>,
}

/// What the line shows until a script says more, and without one for good.
#[derive(Default)]
struct Line<'a> {
    icon: &'a str,
    text: &'a str,
    sub: String,
    /// A field in place of the words: its ID and what it is for.
    field: Option<(&'a str, &'a str)>,
    acts: Vec<Act<'a>>,
    /// Whether it opens with `/`.
    slash: bool,
}

impl Line<'_> {
    fn draw(&self) -> Markup {
        html! {
            div.fade aria-hidden="true" {}
            div #dock {
                p #under-line hidden {}
                div #panel role="dialog" tabindex="-1" hidden {}
                div #line role="toolbar" aria-label="Kunai" {
                    span.fill aria-hidden="true" {}
                    span.i { (icon(self.icon, if self.icon == "mk" { 22 } else { 18 })) }
                    span #line-pre {}
                    @let words = html! { span.t { (self.text) } @if !self.sub.is_empty() { span.s { (self.sub) } } };
                    // It opens the line; without scripts it is only words.
                    div #line-text data-opens=[self.slash.then_some("true")] hidden[self.field.is_some()] { (words) }
                    @if let Some((id, what)) = self.field { input.js id=(id) type="text" aria-label=(what) placeholder=(what) maxlength="400" autocomplete="off" autocapitalize="off" spellcheck="false"; }
                    div #line-acts {
                        @for a in &self.acts {
                            @let class = if a.main { "act main" } else { "act" };
                            @match (a.href, a.form) {
                                (Some(h), _) => a id=(a.id) class=(class) href=(h) { (a.label) },
                                (None, Some(f)) => button id=(a.id) class=(class) type="submit" form=(f) { (a.label) },
                                _ => button id=(a.id) class={ (class) " js" } type="button" { (a.label) },
                            }
                        }
                    }
                    button.js #line-key type="button" aria-label="Find or do something" hidden[!self.slash] { kbd aria-hidden="true" { "/" } }
                }
            }
            div.vh #said role="status" aria-live="polite" {}
        }
    }
}

/// One page of the app. `data-*` on `<body>` tells the scripts what the
/// instance says about itself. `kept` is what panels show when they open.
fn shell(s: &AppState, title: &str, page: &str, main: Markup, line: &Line, kept: Markup) -> Markup {
    let (plan, limits) = s.plans.resolve(None);
    html! {
        (DOCTYPE)
        html lang="en" data-theme="auto" data-blocks=[s.cfg.block_url.as_deref().map(|u| u.trim_end_matches('/'))] {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover, interactive-widget=resizes-content";
                meta name="referrer" content="no-referrer";
                meta name="color-scheme" content="dark light";
                title { (title) }
                link rel="icon" href="data:,";
                // Before the style sheet: sets the chosen theme without a flash.
                // `crossorigin`: Integrity-Policy counts a hash only on a request
                // in CORS mode, and blocks the script without a word otherwise.
                script src=(assets::url("theme.js")) integrity=(assets::integrity("theme.js")) crossorigin="anonymous" {}
                link rel="preload" as="font" type="font/woff2" crossorigin="anonymous" href=(assets::url("space-grotesk-latin-wght-normal.woff2"));
                link rel="stylesheet" href=(assets::url("style.css")) integrity=(assets::integrity("style.css"));
                // The hashes of everything that scripts load, before the first of them.
                script type="importmap" { (Markup::from_already_escaped(assets::import_map().into())) }
                @for m in assets::modules(page).iter().skip(1) {
                    link rel="modulepreload" href=(assets::url(m)) integrity=(assets::integrity(m));
                }
                script type="module" src=(assets::url("app.js")) integrity=(assets::integrity("app.js")) {}
            }
            body data-page=(page) data-plan=(plan) data-accounts=(if s.plans.accounts == crate::plans::Accounts::Optional { "optional" } else { "required" }) data-limits=(crate::plans::limits_json(&limits).to_string()) data-install=(s.cfg.install_command) data-clone=(crate::official::clone_base(&s.cfg.public_url)) {
                (Markup::from_already_escaped(SPRITE.into()))
                a.skip href="#main" { "Skip to the content" }
                (main)
                (line.draw())
                div #kept hidden {
                    (kept)
                    // The pins the operator names, for whoever has none.
                    @if !s.official.pins.is_empty() { ul #official { @for p in &s.official.pins { li { a href=(p.href()) data-pin=(p.pin) data-name=(p.name) { (p.name) " " (badge()) } } } } }
                }
            }
        }
    }
}

fn note_noscript(what: &str) -> Markup {
    html! { noscript { p.noscript { (what) } } }
}

/// The crumbs, a title and one sentence: the shape of every page that is not
/// a pin.
fn head(crumbs: Markup, title: &str, mid: bool, sentence: Markup) -> Markup {
    html! {
        p.crumbs { (crumbs) }
        h1.title.mid[mid] #title { (title) }
        p.lead #lead { (sentence) }
    }
}

const NEW: Act = Act { id: "make-own", label: "Make a pin of your own", main: true, href: Some("/"), form: None };

/// A page that only says something, with a status.
#[allow(clippy::too_many_arguments)]
fn say(s: &AppState, status: StatusCode, id: &str, crumb: &str, title: &str, body: Markup, more: Markup, line: &Line) -> Response {
    let main =
        html! { main.col #main tabindex="-1" { div id=(id) data-status=(status.as_u16()) { (head(html! { span { (crumb) } }, title, true, body)) (more) } } };
    let mut r = page(shell(s, &format!("{title} · kunai"), "notice", main, line, html! {}));
    *r.status_mut() = status;
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn nothing_here<'a>() -> Line<'a> {
    Line { icon: "link", text: "Nothing to open here", acts: vec![NEW], ..Default::default() }
}

fn host(s: &AppState) -> &str {
    let u = s.cfg.public_url.trim_end_matches('/');
    u.split_once("://").map_or(u, |(_, h)| h)
}

/// `/report`: the form, with what was wrong with the last try.
pub fn report(s: &AppState, status: StatusCode, wrong: Option<&str>, link: &str, reason: &str) -> Response {
    let form = html! {
        form #report-form method="post" action="/report" {
            @if let Some(w) = wrong { p.alert role="alert" { (w) } }
            label.fieldname for="report-link" { "The link" }
            input.field #report-link name="link" type="url" required maxlength="4096" value=(link) placeholder=(format!("{}/s/…", s.cfg.public_url.trim_end_matches('/'))) autocomplete="off";
            label.fieldname for="report-reason" { "What is wrong with it" }
            textarea.field #report-reason name="reason" required maxlength=(crate::reports::MAX_REASON) rows="4" { (reason) }
        }
    };
    let line = Line {
        icon: "alert",
        text: "Report a link",
        acts: vec![Act { id: "send-report", label: "Send the report", main: true, form: Some("report-form"), ..Default::default() }],
        ..Default::default()
    };
    say(
        s,
        status,
        "report",
        host(s),
        "Report a link",
        html! { "Tell the operator of this instance about a share link. They will see the link, what it opens and what you write here, but not who you are." },
        form,
        &line,
    )
}

pub fn reported(s: &AppState) -> Response {
    let line = Line { icon: "check", text: "Reported", acts: vec![NEW], ..Default::default() };
    say(
        s,
        StatusCode::ACCEPTED,
        "reported",
        host(s),
        "Thank you",
        html! { "The operator will look at it. There is nothing more you need to do." },
        html! {},
        &line,
    )
}

/// What stood at this address was removed by the instance.
pub fn removed(s: &AppState, what: &str) -> Response {
    say(
        s,
        StatusCode::GONE,
        "removed",
        host(s),
        "Removed by the instance",
        html! { "This " (what) " was here, and the instance removed it. Its owner is told the same." },
        html! {},
        &nothing_here(),
    )
}

/// The page for a pin link that shows nothing, with the status the raw
/// answer has. `no-store`, like every error.
pub fn error_page(s: &AppState, status: StatusCode) -> Response {
    if status.is_server_error() && status != StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS {
        let line = Line { icon: "alert", text: "Something went wrong", ..Default::default() };
        return say(
            s,
            status,
            "unavailable",
            host(s),
            "Something went wrong here",
            html! { "The server could not open this pin. Try again in a moment." },
            html! {},
            &line,
        );
    }
    say(
        s,
        status,
        "unavailable",
        host(s),
        "This pin is not available",
        html! { "It may have been unpinned by its owner, or removed under our content policy." },
        html! {},
        &nothing_here(),
    )
}

/// The page of every share link that does not work, whatever the reason.
pub fn dead_link(s: &AppState) -> Response {
    say(
        s,
        StatusCode::NOT_FOUND,
        "turned-off",
        host(s),
        "This link was turned off",
        html! { "It has expired or its owner turned it off. Ask them to send you a new one." },
        html! {},
        &nothing_here(),
    )
}

/// `/`: a new pin. `/#new-version=<pin>` is the same page for a new version.
pub async fn editor(State(s): State<AppState>) -> Response {
    let s = &s;
    let main = html! {
        main #main tabindex="-1" {
            h1.vh #compose-title { "New pin" }
            textarea.page-text.js #text spellcheck="false" autocapitalize="off" aria-label="What you want to share" placeholder="Write, paste or drop." {}
            div.col #sheet {
                (note_noscript("Making a pin needs JavaScript: your browser makes the key, encrypts and signs, so that kunai never holds any of it. Opening a share link works without it."))
                p.crumbs #sheet-crumb hidden {}
                p.title.mid #sheet-title hidden {}
                div #preview hidden {}
                div #folder hidden {}
                div #diff hidden {}
            }
            input #files type="file" multiple hidden;
            input #dir type="file" webkitdirectory hidden;
        }
    };
    let kept = html! {
        div #add-menu data-kept {
            div.found { button type="button" #pick-files { span.name { "Files" } } button type="button" #pick-folder { span.name { "A folder" } } }
            div.pad {
                p.small { "A whole repo or folder, from your terminal:" }
                code.command.dimmer { "kunai publish ." }
                p.small { (PROMISE) " Every version is kept until you unpin it." }
                p.small { a href="/cli" { "Get the CLI" } }
            }
        }
    };
    let line = Line {
        icon: "doc",
        text: "untitled.md",
        sub: "only you, until you share".into(),
        acts: vec![Act { id: "add-files", label: "Add files", ..Default::default() }, Act { id: "publish", label: "Pin", main: true, ..Default::default() }],
        ..Default::default()
    };
    page(shell(s, "New pin · kunai", "editor", main, &line, kept))
}

/// `/signin`.
pub async fn signin(State(s): State<AppState>) -> Response {
    let s = &s;
    let main = html! {
        main.col #main tabindex="-1" {
            (head(html! { span { "kunai" } }, "Sign in", false, html! { "No password and no email. A passkey unlocks your pins on this device." }))
            p.words #key-status role="status" {}
            div.acts.js {
                span #passkey-choice hidden {}
                button.act #keyfile-go type="button" { "Use a key file" }
            }
            input #seed-import type="file" accept=".txt,text/plain" aria-label="Key file" hidden;
            div.framed #phrase-box hidden {}
            (note_noscript("Signing in needs JavaScript: your key stays in this browser."))
        }
    };
    let line = Line {
        icon: "key",
        text: host(s),
        acts: vec![
            Act { id: "phrase-go", label: "Recovery phrase", ..Default::default() },
            Act { id: "passkey-go", label: "Continue with a passkey", main: true, ..Default::default() },
        ],
        ..Default::default()
    };
    page(shell(s, "Sign in · kunai", "signin", main, &line, html! {}))
}

/// A row of the account page: what it is, what to say of it, and one button.
fn setting(id: &str, title: &str, about: Markup, button: Markup) -> Markup {
    html! { li.setting id=(id) { span.t { (title) } span.s { (about) } (button) } }
}

fn small(id: &str, label: &str) -> Markup {
    html! { button.act.small.js id=(id) type="button" { (label) } }
}

/// `/me`: the account, and what the browser can do with it.
pub async fn me(State(s): State<AppState>) -> Response {
    let s = &s;
    let main = html! {
        main.col #main tabindex="-1" {
            div.face #me-picture hidden {}
            p.crumbs { span { "you" } span #me-key hidden {} }
            h1.title #title { "You" }
            p.lead #lead hidden {}
            p.words #ownership { "Your key lives in this browser." }
            div.acts { button.act.small.js #edit-profile type="button" aria-expanded="false" aria-controls="profile-form" hidden { "Edit profile" } }
            form.framed #profile-form hidden {
                div.face { }
                div.acts {
                    button.act.small #choose-picture type="button" { "Choose a picture" }
                    button.act.small #remove-picture type="button" hidden { "Remove" }
                    input #profile-picture type="file" accept="image/png,image/jpeg,image/gif,image/webp" aria-label="Picture" hidden;
                }
                label.fieldname for="profile-name" { "Name" } input.field #profile-name type="text" maxlength="64" autocomplete="off";
                label.fieldname for="profile-bio" { "Bio" } textarea.field #profile-bio rows="3" maxlength="280" {}
                p.small { "Kept encrypted in your account pin. Nobody else can open it unless you make a share link for it." }
                p.strong #profile-status role="alert" {}
                div.acts { button.act.main #save-profile type="submit" { "Save" } button.act #cancel-profile type="button" { "Cancel" } }
            }
            div.alert #ways-none role="note" hidden {}
            p.words #key-status role="status" {}
            section #ways aria-labelledby="ways-title" hidden {
                h2.cap #ways-title { "Ways back in" }
                ul {
                    li { ul #ways-list {} }
                    (setting("passkey-setting", "Add a passkey", html! { "It opens your pins on your other devices" }, small("passkey-create", "Add")))
                    (setting("phrase-setting", "Recovery phrase", html! {}, small("phrase-row", "Show")))
                    (setting("file-setting", "Key file", html! {}, small("seed-export", "Save")))
                }
                p.small #ways-words {}
            }
            section #plan-part hidden {
                h2.cap { "Plan" }
                ul { li.setting { span.t #plan-name {} span.s #plan-pct {} button.act.small.js #plan-row type="button" aria-expanded="false" aria-controls="plan" { "Details" } div.below #plan hidden {} } }
            }
            section {
                h2.cap { "More" }
                ul {
                    li.setting #signin-row hidden { span.t { "Sign in" } span.s { "With a passkey, a recovery phrase or a key file" } a.act.small href="/signin" { "Sign in" } }
                    li.setting { span.t { "Pins" } span.s #pin-count {} a.act.small #to-pins href="/pins" { "All pins" } }
                    li.setting #key-setting hidden { span.t { "Your key" } span.s { "Its public name, safe to show" } button.act.small #copy-key type="button" aria-label="Copy key" { "Copy" } }
                    li.setting.js { span.t { "Theme" } span.s #theme-is {} button.act.small #theme type="button" { "Switch" } }
                    li.setting { span.t { "Kunai in your terminal" } span.s { "Publish folders, clone and pull with git" } a.act.small href="/cli" { "Get the CLI" } }
                    li.setting { span.t { "About Kunai" } span.s { "Who can read a pin, and who cannot" } a.act.small href="/about" { "Read" } }
                    li.setting { span.t { "Open source" } span.s { "Build " (assets::build_id()) ", which kunai check-app compares with the signed release" } a.act.small href="/static/manifest.txt" { "Manifest" } a.act.small href=(SOURCE_URL) { "GitHub" } }
                }
            }
            (note_noscript("Your key and your pins are kept in this browser, so this page needs JavaScript."))
        }
    };
    let line = Line { icon: "key", text: "Your account", slash: true, ..Default::default() };
    page(shell(s, "Account · kunai", "me", main, &line, html! {}))
}

/// A few rows that the browser fills in, with a button for the others.
fn short_list(id: &str, title: &str) -> Markup {
    html! { section id=(id) hidden { h2.cap { (title) } ul.rows-of {} button.under.all type="button" hidden {} } }
}

/// `/pins`: every pin, with the line as the search field.
pub async fn pins(State(s): State<AppState>) -> Response {
    let s = &s;
    let types = [("", "All"), ("text", "Text"), ("code", "Code"), ("folder", "Folders"), ("html", "HTML"), ("data", "Data")];
    let main = html! {
        main.col #main tabindex="-1" {
            p.crumbs { span #pin-count { "your pins" } span #saved-count hidden {} }
            h1.title #title { "Pins" }
            p.words #rebuilding role="status" hidden {}
            div.acts.js { div.seg #types role="group" aria-label="Type" { @for (t, label) in types { button type="button" data-type=(t) aria-pressed=(t.is_empty()) { (label) } } } }
            (short_list("page-favorites", "Favorites"))
            (short_list("page-saved", "Saved links"))
            h2.cap #all-cap hidden { "All" }
            ul.lane #pinlist aria-label="Your pins" {}
            p.none #pins-empty hidden { "Nothing pinned yet. Your pins will show up here." }
            p.none #pins-none role="status" hidden { "No pin has that name." }
            (note_noscript("Your pins are listed from the key in this browser, so this page needs JavaScript."))
        }
    };
    let line = Line {
        icon: "search",
        field: Some(("find", "Find a pin")),
        acts: vec![Act { id: "new", label: "New", main: true, href: Some("/"), form: None }],
        ..Default::default()
    };
    page(shell(s, "Pins · kunai", "pins", main, &line, html! {}))
}

/// `/plans`: what this instance's plans hold. There are no payments.
pub async fn plans(State(s): State<AppState>) -> Response {
    let s = &s;
    let size = |v: Option<u64>| v.map(crate::plans::human).unwrap_or_else(|| "no limit".into());
    let number = |v: Option<u64>| v.map(|n| n.to_string()).unwrap_or_else(|| "no limit".into());
    let rows: [(&str, &dyn Fn(&crate::plans::Plan) -> String); 8] = [
        ("Largest file", &|p| size(p.file_size)),
        ("Files in a version", &|p| number(p.files_per_version)),
        ("One version", &|p| size(p.bytes_per_version)),
        ("One pin, all versions", &|p| size(p.live_bytes_per_pin)),
        ("One account", &|p| size(p.live_bytes_per_account)),
        ("Share links of a pin", &|p| number(p.grants_per_pin)),
        ("Branches and tags of a pin", &|p| number(p.names_per_pin)),
        ("Versions of a pin", &|p| number(p.versions_per_pin)),
    ];
    let main = html! {
        main.col #main tabindex="-1" {
            (head(html! { span { (host(s)) } }, "Plans", false, html! { "Every pin starts on the " (s.plans.default) " plan. The people who run this instance assign the others by hand; there is nothing to buy here." }))
            div.as-table tabindex="0" role="region" aria-label="What each plan holds" { table.rows {
                thead { tr { th scope="col" { "What it holds" } @for name in s.plans.plans.keys() { th.num scope="col" { (name) } } } }
                tbody { @for (what, of) in rows { tr { th scope="row" { (what) } @for p in s.plans.plans.values() { td.num { (of(p)) } } } } }
            } }
            p.words { "A single text or code pin holds up to 1 MiB. Anything larger is pinned as files." }
        }
    };
    let line = Line {
        icon: "shield",
        text: "Plans",
        acts: vec![Act { id: "to-me", label: "Your account", main: true, href: Some("/me"), form: None }],
        slash: true,
        ..Default::default()
    };
    page(shell(s, "Plans · kunai", "plans", main, &line, html! {}))
}

/// The text of a guide from this build, unsigned.
fn guide_page(s: &AppState, slug: &str, name: &str, text: &str) -> Response {
    let main = html! {
        main.col #main tabindex="-1" {
            p.crumbs { span { (name) } }
            section #content data-kind="text" { div #rendered { (Markup::from_already_escaped(kunai_render::render(text, "markdown"))) } }
        }
    };
    let mut line = Line { icon: "mk", text: name, slash: true, ..Default::default() };
    if slug == "cli" {
        line.acts.push(Act { id: "copy-install", label: "Copy the install line", main: true, ..Default::default() });
    } else {
        line.acts.push(NEW);
    }
    page(shell(s, &format!("{name} · kunai"), "guide", main, &line, html! {}))
}

/// What the panel "Signature" shows. `pin` is blank at a pin's own address,
/// where the owner's browser fills it.
fn signature(pin: &str, content: &str, link: Option<Markup>) -> Markup {
    html! {
        div.pad.said-by #verified data-kept {
            p.ok-line { (icon("check", 18)) span { "This version was signed by " span.mono #signer { (pin) } } }
            p.ok-line { (icon("check", 18)) span { "The content matches its fingerprint " span.mono #fingerprint { (content) } ", so it has not been changed since." } }
            p.bad-line #verify-problem hidden {}
            code.command #verify-command { "kunai verify " @if link.is_none() { (pin) } @else { "<this link>" } }
            p.small { "A signature proves which key published this. It does not prove who holds that key." }
            details { summary { "What was checked" }
                div #verified-steps { "Without JavaScript this is the server's word. With it, your browser fetches the raw blocks and checks every signature and hash itself." }
                p #freshness {
                    "Signatures prove who wrote each version, not that no newer one exists: that is the instance's word. "
                    "This browser remembers the newest version it has checked for this pin and refuses an older one."
                }
            }
            @if let Some(l) = link { p.small #link-note { (l) } p.small { a #report href="/report" { "Report this link" } } }
        }
    }
}

/// The panel "Versions": a page of the history, newest first.
fn versions(rows: Markup, link: &str, newer: bool, older: Option<u64>) -> Markup {
    html! {
        div #history data-kept {
            p.pager #newer-page hidden[!newer] { a #newer-versions href=(link) { "Newest versions" } }
            ol { (rows) }
            p.pager #older-page hidden[older.is_none()] { a #older-versions href={ (link) "?before=" (older.unwrap_or(0)) } { "Older versions" } }
        }
    }
}

/// How many versions are down the edge; the rest are in their panel.
const TICKS: usize = 7;

/// The page at a pin's own address: fixed, and the same for every address.
/// In the owner's browser the scripts open the pin on it.
pub fn own_page(s: &AppState) -> Response {
    let main = html! {
        main.col #main tabindex="-1" {
            div #private-pin { (head(html! { span { (host(s)) } }, "This pin is private", true, html! { "Its owner can create a share link for it." })) }
            // Blank here; the owner's browser fills it.
            div #view hidden {
                nav.crumbs #crumbs aria-label="Where you are" {}
                h1.title #pin-title tabindex="-1" {}
                section #content {}
            }
        }
        nav #ticks aria-label="Versions" hidden {}
        div #pin hidden {}
    };
    let kept = html! { (signature("", "", None)) (versions(html! {}, "", false, None)) };
    let line = Line { icon: "lock", text: "Nothing to open here", acts: vec![NEW], ..Default::default() };
    page(shell(s, "Private pin · kunai", "own", main, &line, kept))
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
    let file = match &c.view {
        View::File { child, text } => Some((child, text)),
        _ => None,
    };
    let view = match file {
        Some((ch, Some(t))) if ch.entry.kind != Kind::Symlink => Some(shown(ch, t)),
        _ => None,
    };
    let kind = if folder { "folder" } else { view.as_ref().map_or("file", |v| v.kind.as_str()) };
    let segs: Vec<&str> = c.path.split('/').filter(|s| !s.is_empty()).collect();
    let title = segs.last().copied().unwrap_or(name);
    // A text that starts with a heading has its title already.
    let titled = view.as_ref().is_some_and(|v| v.html.starts_with("<div class=\"doc\"><h1"));
    let official = s.official.of(&v.pin);
    let at = if c.path.is_empty() { String::new() } else { format!("/files/{}", encode_path(c.path)) };
    let old = c.version.n != c.latest && !c.fixed;

    let crumbs = html! {
        nav.crumbs #crumbs aria-label="Where you are" {
            @if segs.is_empty() {
                span #root-crumb { (name) }
                span { "v" (v.n) }
                time datetime=(utc(v.created)) title=(utc(v.created)) { (day(v.created)) }
                @if official.is_some() { span { (badge()) } }
            } @else {
                a #root-crumb href=(file_url("")) { (name) }
                @for (i, s) in segs.iter().enumerate().take(segs.len() - 1) { a href=(file_url(&segs.iter().take(i + 1).copied().collect::<Vec<_>>().join("/"))) { (s) } }
            }
        }
    };
    let content = html! {
        section #content data-kind=(kind) {
            @match &c.view {
                View::Dir(children, readme) => {
                    @if children.is_empty() { p.none { "This folder is empty." } }
                    @else { ul.listing #listing { @for ch in folders_first(children) { (entry_row(ch, &file_url(&join(&ch.entry.name)))) } } }
                    @if let Some((readme, text)) = readme { div #readme { h2.cap { (readme) } (Markup::from_already_escaped(kunai_render::render(text, kunai_core::lang::for_file(readme, text)))) } }
                },
                View::File { child, text } => {
                    @match (child.entry.kind, text, &view) {
                        (Kind::Symlink, Some(t), _) => p.none #symlink { "A symbolic link to " code { (t) } },
                        (Kind::Gitlink, _, _) => p.none { "A submodule. Its content is not part of this pin." },
                        (_, _, Some(v)) => div #rendered { (Markup::from_already_escaped(v.html.clone())) },
                        _ => (no_preview(s, c.base, c.path, child.entry.size)),
                    }
                },
            }
        }
    };
    let whole = c.path.is_empty();
    // The address of what is open, unless it is too large to read out.
    let bytes = file.map_or(c.top.entry.size, |(ch, _)| ch.entry.size);
    let raw =
        (bytes <= s.cfg.link_max_bytes && (whole || file.is_some())).then(|| if whole && folder { format!("{}/bundle", c.base) } else { raw_url(c.path) });
    let main = html! {
        div #pin hidden data-pin=(v.pin) data-version=(v.cid) data-content=(v.content_cid) data-n=(v.n) data-latest=(c.latest)
            data-link=(c.link) data-base=(c.base) data-path=(c.path) data-name=(name) data-lang=(c.lang.unwrap_or_default())
            data-repo=(folder) data-whole=(c.covers.is_none()) data-fixed=(c.fixed) data-official=(official.is_some()) data-author=[official.map(|o| &o.author)]
            data-created=(v.created) data-size=(bytes) data-raw=[raw.as_deref()] {}
        main.col #main tabindex="-1" {
            div #view {
                (crumbs)
                h1.title.mid[!whole || !matches!(kind, "text" | "folder")] #pin-title tabindex="-1" hidden[titled] { (title) }
                (content)
                @if let Some(r) = &raw { noscript { p.noscript { a href=(r) download { "Download" } " · " a href="/report" { "Report this link" } } } }
            }
        }
        (ticks(&c, whole))
    };
    let mut history: Vec<&VersionRow> = c.versions.iter().collect();
    history.sort_by_key(|v| std::cmp::Reverse(v.n));
    let older = history.last().filter(|l| !c.fixed && l.n > 1 && history.len() as u64 == HISTORY_PAGE).map(|l| l.n);
    let rows = html! {
        @for x in &history {
            li data-n=(x.n) data-cid=(x.cid) data-content=(x.content_cid) data-created=(x.created) {
                @if x.removed { span.ver.gone { span.n { "v" (x.n) } span.subject {} span.gone { @if x.by_instance { "removed by the instance" } @else { "removed by its author" } } } }
                @else {
                    a.ver href={ (version_url(&c, x.n)) (at) } aria-current=[(x.n == v.n).then_some("true")] {
                        span.n { "v" (x.n) } span.subject {} span.diff {} time datetime=(utc(x.created)) title=(utc(x.created)) { (day(x.created)) }
                    }
                }
            }
        }
    };
    let note = html! {
        @if c.fixed { "This link shows version " (v.n) " only." } @else { "This link shows the latest version." }
        " " @if let Some(e) = c.ends { "It ends on " time datetime=(utc(e)) { (utc(e)) } "." } @else { "It works until its owner turns it off." }
    };
    let kept = html! { (signature(&v.pin, &v.content_cid, Some(note))) (versions(rows, c.link, c.paged_from.is_some_and(|b| b <= c.latest), older)) };
    let by = official.map_or_else(|| short_key(&v.pin), |o| o.author.clone());
    let back = format!("{}{at}", c.link);
    let back_words = format!("Back to v{}", c.latest);
    let old_words = format!("v{}  ·  {}", v.n, day(v.created));
    let line = match (old, file) {
        (true, _) => Line {
            icon: "hist",
            text: &old_words,
            acts: vec![Act { id: "newer", label: &back_words, main: true, href: Some(&back), form: None }],
            ..Default::default()
        },
        (_, Some((_, text))) if !whole => {
            let lines = text.as_deref().map_or(String::new(), |t| format!("{} lines · ", kunai_render::line_count(t)));
            let acts = raw.as_deref().map(|r| Act { id: "download", label: "Download", href: Some(r), ..Default::default() });
            Line { icon: "doc", text: c.path, sub: format!("{lines}{}", size(bytes)), acts: acts.into_iter().collect(), slash: true, ..Default::default() }
        }
        _ => Line {
            icon: if whole { "mk" } else { "folder" },
            text: if whole { name } else { c.path },
            sub: format!("v{}  ·  by {by}", v.n),
            acts: vec![Act { id: "signed", label: "Signed", ..Default::default() }, Act { id: "save-link", label: "Save", main: true, ..Default::default() }],
            slash: true,
            ..Default::default()
        },
    };
    let mut r = page(shell(s, &format!("{name} · kunai"), "pin", main, &line, kept));
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn version_url(c: &LinkPage, n: u64) -> String {
    if n == c.latest || c.fixed { c.link.to_string() } else { format!("{}/v/{n}", c.link) }
}

/// The newest versions down the edge, and the one that is open.
fn ticks(c: &LinkPage, whole: bool) -> Markup {
    let mut some: Vec<&VersionRow> = c.versions.iter().filter(|v| !v.removed).collect();
    some.sort_by_key(|v| std::cmp::Reverse(v.n));
    let more = some.len() > TICKS;
    let here = some.iter().position(|v| v.n == c.version.n);
    if let (Some(i), true) = (here, more)
        && i >= TICKS
    {
        some.swap(TICKS - 1, i);
    }
    some.truncate(TICKS);
    html! {
        nav #ticks aria-label="Versions" hidden[!whole] {
            @for v in some { a href=(version_url(c, v.n)) data-n=(v.n) aria-current=[(v.n == c.version.n).then_some("true")] { "v" (v.n) } }
            @if more { button.js type="button" data-all aria-label="All versions" { "⋯" } }
        }
    }
}

/// A file whose bytes are not shown: a download, or above
/// `KUNAI_LINK_MAX_BYTES` the command that fetches it.
fn no_preview(s: &AppState, base: &str, path: &str, bytes: u64) -> Markup {
    if bytes > s.cfg.link_max_bytes {
        return html! { div.none #too-large { p { (size(bytes)) ". This is too large for a browser. Fetch it in a terminal:" } code.command #get-line { (crate::link::get_command(s, base, path)) } } };
    }
    html! { p.none #binary { "No preview for this file. It is stored and versioned like the rest: download it to open it." } }
}

fn entry_row(ch: &Child, href: &str) -> Markup {
    let (name, kind) = (&ch.entry.name, ch.entry.kind);
    let inner = html! {
        span.name { (name) @if kind == Kind::Dir { "/" } }
        @match kind { Kind::Symlink => span.tag { "link" }, Kind::Gitlink => span.tag { "submodule" }, _ => {} }
        span.size { @if kind != Kind::Dir && kind != Kind::Gitlink { (size(ch.entry.size)) } }
        span.v {}
    };
    html! {
        li data-kind=(kind.as_str()) data-name=(name) data-cid=(ch.cid) {
            @if kind == Kind::Gitlink { span.r { (inner) } } @else { a.r href=(href) { (inner) } }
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
