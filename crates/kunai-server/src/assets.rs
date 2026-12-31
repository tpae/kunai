//! The files the app is made of, and what lets others hold the server to
//! them: a manifest with the hash of each, which the owner of the release key
//! signs (docs/releases.md), and the integrity hashes that every page gives
//! the browser (D292).

use axum::extract::Path;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Write;
use std::sync::{LazyLock, OnceLock};

const JS: &str = "text/javascript; charset=utf-8";
const WASM: &str = "application/wasm";
const FONT: &str = "font/woff2";
const PNG: &str = "image/png";

macro_rules! files {
    ($($name:literal, $path:literal, $ctype:expr;)*) => { [$(($name, include_bytes!(concat!("../static/", $path)) as &'static [u8], $ctype)),*] };
}

static FILES: &[(&str, &[u8], &str)] = &files![
    "theme.js", "theme.js", JS;
    "app.js", "app.js", JS;
    "ui.js", "ui.js", JS;
    "shell.js", "shell.js", JS;
    "compose.js", "compose.js", JS;
    "folder.js", "folder.js", JS;
    "seal.js", "seal.js", JS;
    "pin.js", "pin.js", JS;
    "account.js", "account.js", JS;
    "pins.js", "pins.js", JS;
    "book.js", "book.js", JS;
    "repo.js", "repo.js", JS;
    "kunai.js", "kunai.js", JS;
    "kunai_wasm.js", "kunai_wasm.js", JS;
    "kunai_render_wasm.js", "kunai_render_wasm.js", JS;
    "kunai_pick_wasm.js", "kunai_pick_wasm.js", JS;
    "kunai_wasm_bg.wasm", "kunai_wasm_bg.wasm", WASM;
    "kunai_render_wasm_bg.wasm", "kunai_render_wasm_bg.wasm", WASM;
    "kunai_pick_wasm_bg.wasm", "kunai_pick_wasm_bg.wasm", WASM;
    "style.css", "style.css", "text/css; charset=utf-8";
    "space-grotesk-latin-wght-normal.woff2", "fonts/space-grotesk-latin-wght-normal.woff2", FONT;
    "space-grotesk-latin-ext-wght-normal.woff2", "fonts/space-grotesk-latin-ext-wght-normal.woff2", FONT;
    "jetbrains-mono-latin-wght-normal.woff2", "fonts/jetbrains-mono-latin-wght-normal.woff2", FONT;
    "jetbrains-mono-latin-ext-wght-normal.woff2", "fonts/jetbrains-mono-latin-ext-wght-normal.woff2", FONT;
    // Drawn by scripts/brand-images.cjs.
    "favicon.ico", "favicon.ico", "image/x-icon";
    "favicon.svg", "favicon.svg", "image/svg+xml";
    "apple-touch-icon.png", "apple-touch-icon.png", PNG;
    "og.png", "og.png", PNG;
    "fonts.licenses.txt", "fonts/licenses.txt", "text/plain; charset=utf-8";
];

/// The owner's signature of [`manifest`], made by scripts/release-sign.sh.
/// Empty until a release is signed.
static SIGNATURE: &[u8] = include_bytes!("../static/manifest.sig");

struct Asset {
    bytes: &'static [u8],
    ctype: &'static str,
    hash: [u8; 32],
    /// Compressed, when somebody first asks for that; empty if it does not
    /// get smaller. These bytes are public and the same for everybody, so
    /// their size tells nothing. Pages are not compressed: they show what
    /// a link opens beside what a visitor may have chosen.
    small: OnceLock<Vec<u8>>,
}

struct App {
    files: BTreeMap<&'static str, Asset>,
    manifest: String,
    build: String,
    /// The one inline script of every page, and its hash for the policy.
    import_map: String,
    import_map_hash: String,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn sri(hash: &[u8]) -> String {
    format!("sha256-{}", base64::engine::general_purpose::STANDARD.encode(hash))
}

static APP: LazyLock<App> = LazyLock::new(|| {
    let files: BTreeMap<_, _> =
        FILES.iter().map(|&(name, bytes, ctype)| (name, Asset { bytes, ctype, hash: Sha256::digest(bytes).into(), small: OnceLock::new() })).collect();
    let lines: String = files.iter().map(|(n, a)| format!("{}  {n}\n", hex(&a.hash))).collect();
    let manifest = format!("kunai app manifest 1\nversion {}\n{lines}", env!("CARGO_PKG_VERSION"));
    let mut build = hex(&Sha256::digest(&manifest));
    build.truncate(16);
    let map: serde_json::Map<_, _> =
        files.iter().filter(|(_, a)| a.ctype == JS || a.ctype == WASM).map(|(n, a)| (format!("/static/{build}/{n}"), sri(&a.hash).into())).collect();
    let import_map = serde_json::json!({ "integrity": map }).to_string();
    let import_map_hash = sri(&Sha256::digest(&import_map));
    App { files, manifest, build, import_map, import_map_hash }
});

/// What a release signs: this kunai's version, and the SHA-256 and name of
/// every file under `/static/`, sorted by name.
pub fn manifest() -> &'static str {
    &APP.manifest
}

/// The first 16 digits of the manifest's SHA-256. Assets are served at
/// `/static/<build>/<name>`, so a page and every module it imports (relative
/// imports stay inside the same build directory) always come from the same
/// build, and all of them can be cached for good.
pub fn build_id() -> &'static str {
    &APP.build
}

/// `/static/<build>/<name>`.
pub fn url(name: &str) -> String {
    format!("/static/{}/{name}", build_id())
}

/// The value of `integrity` for a file.
pub fn integrity(name: &str) -> String {
    APP.files.get(name).map(|a| sri(&a.hash)).unwrap_or_default()
}

/// The import map of every page: the hashes of what scripts load themselves.
/// The browser checks modules by it, and kunai.js the WebAssembly.
pub fn import_map() -> &'static str {
    &APP.import_map
}

/// The module that app.js loads for a kind of page.
fn part(page: &str) -> Option<&'static str> {
    match page {
        "editor" => Some("compose.js"),
        "pin" | "own" => Some("pin.js"),
        "me" | "signin" => Some("account.js"),
        "pins" => Some("pins.js"),
        _ => None,
    }
}

/// Every module that a page of this kind runs, app.js first: what it loads and
/// what those import. A page names them all, so that the browser asks for them
/// at once and does not learn of each from the one before.
pub fn modules(page: &str) -> &'static [&'static str] {
    static ALL: LazyLock<BTreeMap<Option<&'static str>, Vec<&'static str>>> =
        LazyLock::new(|| [None, Some("compose.js"), Some("pin.js"), Some("account.js"), Some("pins.js")].map(|p| (p, imported(p))).into());
    ALL.get(&part(page)).map_or(&[], |m| m)
}

fn imported(part: Option<&'static str>) -> Vec<&'static str> {
    let mut all = vec!["app.js"];
    all.extend(part);
    let mut i = 0;
    while let Some(a) = all.get(i).and_then(|n| APP.files.get(n)) {
        let text = std::str::from_utf8(a.bytes).unwrap_or_default();
        for l in text.lines().filter(|l| l.starts_with("import ")) {
            let name = l.split_once(" from './").and_then(|(_, r)| r.split_once('\'')).map(|(n, _)| n);
            if let Some((n, _)) = name.and_then(|n| APP.files.get_key_value(n)).filter(|(n, _)| !all.contains(*n)) {
                all.push(n);
            }
        }
        i += 1;
    }
    all
}

/// `sha256-…` of [`import_map`], for the content security policy.
pub fn import_map_hash() -> &'static str {
    &APP.import_map_hash
}

impl Asset {
    fn small(&self) -> Option<&[u8]> {
        let b = self.small.get_or_init(|| {
            let mut z = flate2::write::GzEncoder::new(vec![], flate2::Compression::best());
            let out = z.write_all(self.bytes).and_then(|()| z.finish()).unwrap_or_default();
            if out.len() < self.bytes.len() { out } else { vec![] }
        });
        (!b.is_empty()).then_some(b)
    }
}

/// Whether a client reads gzip: it says so by name, and not with `q=0`.
fn reads_gzip(h: &HeaderMap) -> bool {
    let all = h.get_all(header::ACCEPT_ENCODING);
    all.iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(',')).any(|c| {
        let mut parts = c.split(';').map(str::trim);
        parts.next().is_some_and(|n| n.eq_ignore_ascii_case("gzip")) && !parts.any(|q| q.strip_prefix("q=").is_some_and(|q| q.parse() == Ok(0.0)))
    })
}

fn serve(name: &str, immutable: bool, asked: &HeaderMap) -> Response {
    let text = "text/plain; charset=utf-8";
    let (bytes, ctype) = match (name, APP.files.get(name)) {
        (_, Some(a)) => (a.bytes, a.ctype),
        ("manifest.txt", _) => (APP.manifest.as_bytes(), text),
        ("manifest.txt.sig", _) if !SIGNATURE.is_empty() => (SIGNATURE, text),
        _ => return (StatusCode::NOT_FOUND, "not found\n").into_response(),
    };
    let small = APP.files.get(name).filter(|_| reads_gzip(asked)).and_then(Asset::small);
    let mut r = small.unwrap_or(bytes).into_response();
    let h = r.headers_mut();
    if small.is_some() {
        h.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    h.insert(header::VARY, HeaderValue::from_static("accept-encoding"));
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ctype));
    let cache = if immutable { "public, max-age=31536000, immutable" } else { "no-cache" };
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    r
}

/// `/static/<build>/<name>`: immutable when `<build>` is this build. A page
/// from an older build still gets this build's files, uncached; where the
/// browser checks hashes it refuses what changed, and the page says to reload.
pub async fn versioned(Path((build, name)): Path<(String, String)>, asked: HeaderMap) -> Response {
    serve(&name, build == build_id(), &asked)
}

/// `/static/<name>`: the current build, never cached. For tools and tests.
pub async fn unversioned(Path(name): Path<String>, asked: HeaderMap) -> Response {
    serve(&name, false, &asked)
}

/// `/favicon.ico`, for whoever asks for it without having read a page.
pub async fn favicon(asked: HeaderMap) -> Response {
    let mut r = serve("favicon.ico", false, &asked);
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=86400"));
    r
}

/// Fetchers that open one address because a person gave it to their assistant.
/// They obey robots.txt, and what a share link is for is to be given to them.
/// What crawls by itself is not among them (D426).
const ASSISTANTS: [&str; 4] = ["ChatGPT-User", "Claude-User", "Perplexity-User", "MistralAI-User"];

/// What draws the preview of a link that somebody put into a chat or a post.
/// It gets the card and never what the link opens (D425).
const PREVIEWERS: [&str; 9] =
    ["Twitterbot", "facebookexternalhit", "Slackbot-LinkExpanding", "Slackbot", "Discordbot", "LinkedInBot", "TelegramBot", "WhatsApp", "SkypeUriPreview"];

pub fn draws_previews(h: &HeaderMap) -> bool {
    let agent = h.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or_default().to_ascii_lowercase();
    PREVIEWERS.iter().any(|p| agent.contains(&p.to_ascii_lowercase()))
}

/// Pins and links are for whoever has their address.
pub async fn robots(axum::extract::State(s): axum::extract::State<crate::state::AppState>) -> Response {
    let closed = |but: &str| -> String {
        ["/p/", "/v/", "/s/", "/api/", "/ipfs/", "/ipns/", "/report"].iter().filter(|p| **p != but).map(|p| format!("Disallow: {p}\n")).collect()
    };
    // A fetcher takes the one group that names it, so that group repeats the rest.
    let assistants: String = ASSISTANTS.iter().chain(&PREVIEWERS).map(|a| format!("User-agent: {a}\n")).collect();
    guide("text/plain; charset=utf-8", format!("User-agent: *\n{}\n{assistants}{}\nSitemap: {}\n", closed(""), closed("/s/"), s.url("/sitemap.xml")))
}

/// `/llms.txt`: what there is to read here, for a program that knows the address alone.
pub async fn llms(axum::extract::State(s): axum::extract::State<crate::state::AppState>) -> Response {
    guide("text/plain; charset=utf-8", llms_text(&s))
}

pub fn llms_text(s: &crate::state::AppState) -> String {
    include_str!("../../../docs/agents/llms.txt").replace("{{URL}}", s.cfg.public_url.trim_end_matches('/'))
}

/// What an agent reads that knows nothing but a link: the same for everybody.
pub async fn agents(axum::extract::State(s): axum::extract::State<crate::state::AppState>) -> Response {
    guide("text/plain; charset=utf-8", agents_text(&s.cfg))
}

fn agents_text(cfg: &crate::config::Config) -> String {
    include_str!("../../../docs/agents/agents.txt")
        .replace("{{INSTALL}}", &cfg.install_command)
        .replace("{{WAIT}}", &cfg.wait_max.to_string())
        .replace("{{URL}}", cfg.public_url.trim_end_matches('/'))
}

/// The skill file for coding agents.
pub async fn skill() -> Response {
    guide("text/markdown; charset=utf-8", include_str!("../../../docs/agents/SKILL.md").into())
}

pub fn guide(ctype: &'static str, text: String) -> Response {
    ([(header::CONTENT_TYPE, ctype), (header::CACHE_CONTROL, "public, max-age=86400")], text).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_guides_for_agents_are_short_and_filled_in() {
        let cfg = crate::config::Config { public_url: "https://pins.example/".into(), wait_max: 41, ..crate::config::Config::for_tests("x", None) };
        let t = agents_text(&cfg);
        assert!(t.lines().count() < 80 && t.lines().all(|l| l.len() < 100 || l.contains(&cfg.install_command)), "{t}");
        assert!(!t.contains("{{") && t.contains("https://pins.example/s/<token>") && t.contains("(41 s at the most)") && t.contains(&cfg.install_command));
        assert!(include_str!("../../../docs/agents/SKILL.md").lines().count() < 60);
    }

    /// Pages name the modules that app.js will load for them, and those that
    /// these import.
    #[test]
    fn pages_name_their_modules() {
        let app = std::str::from_utf8(APP.files["app.js"].bytes).unwrap();
        for page in ["editor", "pin", "own", "me", "signin", "pins"] {
            let line = app.lines().find(|l| l.trim_start().starts_with(&format!("{page}: "))).unwrap();
            let loads = line.split_once("kunai.part('").unwrap().1.split_once('\'').unwrap().0;
            assert_eq!(part(page), Some(loads), "{page}");
            let all = modules(page);
            for m in ["app.js", loads, "kunai.js", "kunai_wasm.js", "shell.js", "book.js", "ui.js"] {
                assert!(all.contains(&m), "{page} lacks {m}: {all:?}");
            }
        }
        assert!(modules("pin").contains(&"repo.js") && !modules("pin").contains(&"compose.js"));
        assert!(!modules("notice").contains(&"pin.js"));
    }
}
