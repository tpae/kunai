//! The app as the instance serves it: a manifest that a release signs, an
//! integrity hash on every script, style and WebAssembly file, and the headers
//! that tell a browser to insist on them.

mod common;
use base64::Engine;
use common::{Server, get, http};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn header(r: &reqwest::blocking::Response, name: &str) -> String {
    r.headers().get(name).map(|v| v.to_str().unwrap().to_string()).unwrap_or_default()
}

/// `(version, name -> SHA-256)`, and the text itself.
fn manifest(s: &Server) -> (String, BTreeMap<String, String>, String) {
    let r = get(&s.url("/static/manifest.txt"));
    assert_eq!(r.status(), 200);
    let text = r.text().unwrap();
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some("kunai app manifest 1"));
    let version = lines.next().and_then(|l| l.strip_prefix("version ")).unwrap().to_string();
    let files = lines.map(|l| l.split_once("  ").map(|(h, n)| (n.to_string(), h.to_string())).unwrap()).collect();
    (version, files, text)
}

/// Every value of `attribute` in tags `<tag ...>`, with the whole tag.
fn tags<'a>(html: &'a str, tag: &str) -> Vec<&'a str> {
    html.match_indices(&format!("<{tag}")).map(|(i, _)| &html[i..i + html[i..].find('>').unwrap() + 1]).collect()
}

fn value(tag: &str, attribute: &str) -> String {
    tag.split_once(&format!(" {attribute}=\"")).and_then(|(_, r)| r.split_once('"')).map(|(v, _)| v.to_string()).unwrap_or_default()
}

const PAGES: [&str; 9] = ["/", "/pins", "/me", "/signin", "/plans", "/about", "/cli", "/s/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", "/report"];

/// The manifest is what a release signs: every file the app is made of, with
/// its hash. The build ID that the app shows is the manifest's own hash.
#[test]
fn the_manifest_lists_every_file_the_app_serves() {
    let s = Server::start(&[]);
    let (version, files, text) = manifest(&s);
    assert_eq!(version, env!("CARGO_PKG_VERSION"));
    let build = hex(&Sha256::digest(&text))[..16].to_string();
    let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("static");
    for f in std::fs::read_dir(&here).unwrap().chain(std::fs::read_dir(here.join("fonts")).unwrap()) {
        let name = f.unwrap().file_name().into_string().unwrap();
        // The icons are in the page itself, the signature is over the rest.
        if !["fonts", "icons.svg", "licenses.txt", "manifest.sig"].contains(&name.as_str()) {
            assert!(files.contains_key(&name), "{name} is not in the manifest");
        }
    }
    for (name, want) in &files {
        let r = get(&s.url(&format!("/static/{build}/{name}")));
        assert_eq!((r.status().as_u16(), header(&r, "cache-control").contains("immutable")), (200, true), "{name}");
        assert_eq!(&hex(&Sha256::digest(r.bytes().unwrap())), want, "{name}");
    }
    // What the server prints for the owner to sign is what it serves.
    assert_eq!(s.cli(&["app-manifest"]), text);
    let about = get(&s.url("/about")).text().unwrap();
    assert!(about.contains(&build) && about.contains("kunai check-app"), "the About page does not show the build");
    // No signature in the source yet: nothing pretends that there is.
    let sig = get(&s.url("/static/manifest.txt.sig"));
    let ours = std::fs::read(here.join("manifest.sig")).unwrap();
    if ours.is_empty() {
        assert_eq!(sig.status(), 404);
    } else {
        assert_eq!(sig.bytes().unwrap(), ours);
    }
}

/// On every page each script and style has its hash, also those that scripts
/// load, and nothing else runs.
#[test]
fn every_load_carries_an_integrity_hash() {
    let s = Server::start(&[]);
    let (_, files, _) = manifest(&s);
    let sri = |name: &str| {
        let raw: Vec<u8> = (0..64).step_by(2).map(|i| u8::from_str_radix(&files[name][i..i + 2], 16).unwrap()).collect();
        format!("sha256-{}", base64::engine::general_purpose::STANDARD.encode(raw))
    };
    let name = |url: &str| url.rsplit('/').next().unwrap().to_string();
    for page in PAGES {
        let r = http().get(s.url(page)).header("accept", "text/html").send().unwrap();
        let (csp, policy) = (header(&r, "content-security-policy"), header(&r, "integrity-policy"));
        let html = r.text().unwrap();
        let scripts = tags(&html, "script");
        assert_eq!(scripts.len(), 3, "{page}: {scripts:?}");
        for t in &scripts {
            let src = value(t, "src");
            if src.is_empty() {
                assert_eq!(*t, "<script type=\"importmap\">", "{page}");
            } else {
                assert_eq!(value(t, "integrity"), sri(&name(&src)), "{page}: {t}");
            }
        }
        for t in tags(&html, "link").iter().filter(|t| t.contains("stylesheet") || t.contains("modulepreload")) {
            assert_eq!(value(t, "integrity"), sri(&name(&value(t, "href"))), "{page}: {t}");
        }
        // What modules import, and the WebAssembly that they fetch.
        let map = html.split_once("<script type=\"importmap\">").unwrap().1.split_once("</script>").unwrap().0;
        let of: serde_json::Value = serde_json::from_str(map).unwrap();
        let of = of["integrity"].as_object().unwrap();
        for f in files.keys().filter(|f| f.ends_with(".js") || f.ends_with(".wasm")) {
            let found: Vec<_> = of.iter().filter(|(k, _)| name(k) == *f).map(|(_, v)| v.as_str().unwrap()).collect();
            assert_eq!(found, [sri(f)], "{page}: {f}");
        }
        // The policy lets that one inline block pass, by its hash, and no other.
        let hash = format!("'sha256-{}'", base64::engine::general_purpose::STANDARD.encode(Sha256::digest(map)));
        assert!(csp.contains(&format!("script-src 'self' 'wasm-unsafe-eval' {hash};")), "{page}: {csp}");
        assert!(csp.contains("worker-src blob:;") && !csp.contains("unsafe-inline"), "{page}: {csp}");
        assert!(csp.contains("require-trusted-types-for 'script'; trusted-types kunai"), "{page}: {csp}");
        assert_eq!(policy, "blocked-destinations=(script)", "{page}");
    }
}

/// Headers that say what a browser may do with an answer.
#[test]
fn the_browser_is_told_what_it_may_do() {
    let mut s = Server::start(&[]);
    let r = get(&s.url("/"));
    assert_eq!(header(&r, "strict-transport-security"), "", "over plain http it would lock people out");
    let p = header(&r, "permissions-policy");
    for denied in ["camera=()", "microphone=()", "geolocation=()", "payment=()", "usb=()", "clipboard-read=()"] {
        assert!(p.contains(denied), "{p}");
    }
    for used in ["publickey-credentials-get=(self)", "publickey-credentials-create=(self)", "clipboard-write=(self)"] {
        assert!(p.contains(used), "{p}");
    }
    let corp = |s: &Server, path: &str| header(&get(&s.url(path)), "cross-origin-resource-policy");
    assert_eq!(corp(&s, "/"), "same-origin");
    assert_eq!(corp(&s, "/static/ui.js"), "same-origin");
    assert_eq!(corp(&s, "/api/v1/pins/x"), "same-origin");
    // Blocks are for everybody, from any page.
    assert_eq!(corp(&s, "/ipfs/bafkqaaa"), "cross-origin");
    s.kill();
    s.run(&[("KUNAI_PUBLIC_URL", "https://kunai.test")]);
    for path in ["/", "/healthz", "/api/v1/pins/x", "/static/ui.js"] {
        assert_eq!(header(&get(&s.url(path)), "strict-transport-security"), "max-age=31536000", "{path}");
    }
}

/// Addresses of pins and links are for whoever has them, not for search engines.
#[test]
fn robots_are_kept_from_pins_and_links() {
    let s = Server::start(&[]);
    let r = get(&s.url("/robots.txt"));
    assert_eq!((r.status().as_u16(), header(&r, "content-type")), (200, "text/plain; charset=utf-8".into()));
    let text = r.text().unwrap();
    assert!(text.starts_with("User-agent: *\n"), "{text}");
    for at in ["/p/", "/v/", "/s/", "/api/", "/ipfs/", "/ipns/", "/report"] {
        assert!(text.lines().any(|l| l == format!("Disallow: {at}")), "{at}: {text}");
    }
    assert!(!text.lines().any(|l| l == "Disallow: /"), "{text}");
}

/// The head of a request is small. One that is not is refused before
/// anything looks at it, and what it can take in memory is bounded.
#[test]
fn a_request_with_large_headers_is_refused() {
    let s = Server::start(&[]);
    let with = |n: usize| http().get(s.url("/robots.txt")).header("x-large", "a".repeat(n)).send().unwrap().status().as_u16();
    assert_eq!(with(8 << 10), 200);
    assert_eq!(with(20 << 10), 431);
    // Many small ones, and a long address.
    let mut r = http().get(s.url("/robots.txt"));
    for i in 0..90 {
        r = r.header(format!("x-{i}"), "a".repeat(400));
    }
    assert_eq!(r.send().unwrap().status(), 431);
    assert_eq!(get(&s.url(&format!("/robots.txt?{}", "a".repeat(30 << 10)))).status(), 431);
    // One that never ends is cut off, long before it has sent megabytes.
    use std::io::{Read, Write};
    let mut c = std::net::TcpStream::connect(s.base.trim_start_matches("http://")).unwrap();
    c.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
    c.write_all(b"GET / HTTP/1.1\r\nHost: x\r\nX-Large: ").unwrap();
    let sent = (0..4096).take_while(|_| c.write_all(&[b'a'; 1024]).is_ok()).count();
    let mut said = String::new();
    let _ = c.take(4096).read_to_string(&mut said);
    assert!(sent < 4096 || said.contains(" 431 "), "4 MiB of one header were taken: {said:?}");
}

/// The app's files go out compressed to who can read that, and are the same
/// bytes. What a pin or a link shows is not compressed: its size would tell.
#[test]
fn the_apps_files_are_sent_small() {
    use std::io::Read;
    let s = Server::start(&[]);
    let (_, files, _) = manifest(&s);
    let build = kunai_server::assets::build_id();
    let ask = |path: &str, coding: &str| http().get(s.url(path)).header("accept-encoding", coding).send().unwrap();
    let (mut whole, mut small) = (0, 0);
    for f in files.keys() {
        let at = format!("/static/{build}/{f}");
        let plain = ask(&at, "identity");
        assert_eq!((header(&plain, "content-encoding"), header(&plain, "vary")), (String::new(), "accept-encoding".into()), "{f}");
        let plain = plain.bytes().unwrap();
        let r = ask(&at, "br, gzip;q=0.8");
        let coded = header(&r, "content-encoding") == "gzip";
        let kind = header(&r, "content-type");
        let b = r.bytes().unwrap();
        (whole, small) = (whole + plain.len(), small + b.len());
        if coded {
            let mut out = vec![];
            flate2::read::GzDecoder::new(&b[..]).read_to_end(&mut out).unwrap();
            assert!(out == plain, "{f}");
        } else {
            // A font is compressed as it is.
            assert!(b == plain && (kind.starts_with("font/") || plain.len() < 1024), "{f}, {kind}");
        }
        assert_eq!(header(&ask(&at, "gzip;q=0, *;q=0"), "content-encoding"), "", "{f}");
    }
    assert!(small * 2 < whole, "{small} of {whole}");
    assert_eq!(header(&ask("/", "gzip"), "content-encoding"), "");
}
