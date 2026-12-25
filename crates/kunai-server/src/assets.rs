//! The files the app is made of, and what lets others hold the server to
//! them: a manifest with the hash of each, which the owner of the release key
//! signs (docs/releases.md), and the integrity hashes that every page gives
//! the browser (D292).

use axum::extract::Path;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::LazyLock;

const JS: &str = "text/javascript; charset=utf-8";
const WASM: &str = "application/wasm";
const FONT: &str = "font/woff2";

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
    "phrase.js", "phrase.js", JS;
    "book.js", "book.js", JS;
    "panel.js", "panel.js", JS;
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
    "fonts.licenses.txt", "fonts/licenses.txt", "text/plain; charset=utf-8";
];

/// The owner's signature of [`manifest`], made by scripts/release-sign.sh.
/// Empty until a release is signed.
static SIGNATURE: &[u8] = include_bytes!("../static/manifest.sig");

struct Asset {
    bytes: &'static [u8],
    ctype: &'static str,
    hash: [u8; 32],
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
    let files: BTreeMap<_, _> = FILES.iter().map(|&(name, bytes, ctype)| (name, Asset { bytes, ctype, hash: Sha256::digest(bytes).into() })).collect();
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
/// build, and all of them can be cached forever.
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
        "me" | "signin" | "pins" => Some("account.js"),
        _ => None,
    }
}

/// Every module that a page of this kind runs, app.js first: what it loads and
/// what those import. A page names them all, so that the browser asks for them
/// at once and does not learn of each from the one before.
pub fn modules(page: &str) -> &'static [&'static str] {
    static ALL: LazyLock<BTreeMap<Option<&'static str>, Vec<&'static str>>> =
        LazyLock::new(|| [None, Some("compose.js"), Some("pin.js"), Some("account.js")].map(|p| (p, imported(p))).into());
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

fn serve(name: &str, immutable: bool) -> Response {
    let text = "text/plain; charset=utf-8";
    let (bytes, ctype) = match (name, APP.files.get(name)) {
        (_, Some(a)) => (a.bytes, a.ctype),
        ("manifest.txt", _) => (APP.manifest.as_bytes(), text),
        ("manifest.txt.sig", _) if !SIGNATURE.is_empty() => (SIGNATURE, text),
        _ => return (StatusCode::NOT_FOUND, "not found\n").into_response(),
    };
    let mut r = bytes.into_response();
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ctype));
    let cache = if immutable { "public, max-age=31536000, immutable" } else { "no-cache" };
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    r
}

/// `/static/<build>/<name>`: immutable when `<build>` is this build. A page
/// from an older build still gets this build's files, uncached; where the
/// browser checks hashes it refuses what changed, and the page says to reload.
pub async fn versioned(Path((build, name)): Path<(String, String)>) -> Response {
    serve(&name, build == build_id())
}

/// `/static/<name>`: the current build, never cached. For tools and tests.
pub async fn unversioned(Path(name): Path<String>) -> Response {
    serve(&name, false)
}

/// Pins and links are for whoever has their address.
pub async fn robots() -> Response {
    let text: String = ["/p/", "/v/", "/s/", "/api/", "/ipfs/", "/ipns/", "/report"].iter().map(|p| format!("Disallow: {p}\n")).collect();
    let h = [(header::CONTENT_TYPE, "text/plain; charset=utf-8"), (header::CACHE_CONTROL, "public, max-age=86400")];
    (h, format!("User-agent: *\n{text}")).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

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
            for m in ["app.js", loads, "kunai.js", "kunai_wasm.js", "shell.js", "panel.js", "book.js", "ui.js"] {
                assert!(all.contains(&m), "{page} lacks {m}: {all:?}");
            }
        }
        assert!(modules("pin").contains(&"repo.js") && !modules("pin").contains(&"compose.js"));
        assert!(!modules("notice").contains(&"pin.js"));
    }
}
