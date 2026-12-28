//! Share links, end to end: a real `kunai-server` process, driven by the
//! CLI library, the `kunai` and `git` binaries and plain HTTP. The process is
//! separate so that it can be killed, and so that its log and its files can
//! be searched for what must not be there.
//!
//! Longer than 1,000 lines on purpose: each file of tests is a program of its own
//! to link and has its helpers here, and the gates name tests by their file.

use kunai_cli::repo::{FileNode, build_files, publish_tree_new, update_tree};
use kunai_cli::share::{self, Ask, NewLink};
use kunai_cli::{Instance, now};
use kunai_core::build::{prepare_grants, prepare_unshare};
use kunai_core::cids::{self, Cid};
use kunai_core::grant::{Grant, Token, grant_body};
use kunai_core::keys::Seed;
use kunai_core::lang::meta_for;
use kunai_core::pinid::PinId;
use kunai_core::records::Signed;
use kunai_core::util::{b64url, from_b64url};
use reqwest::blocking::{Client, Response};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const DEAD: &str = "link: this link does not work: it may have expired or been turned off\n";
const NO_VERSION: &str = "version_not_found: this link has no version with that number\n";
const PRIVATE: &str = "this pin is private. Its owner can create a share link for it.\n";

// ---------------------------------------------------------------- a server

struct Server {
    child: Option<std::process::Child>,
    dir: tempfile::TempDir,
    port: u16,
    base: String,
    env: Vec<(String, String)>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

fn own_port() -> u16 {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let port = 20_000 + ((std::process::id() * 101 + 6_000 + n) % 12_000) as u16;
        // Not by listening: see common/mod.rs.
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
            return port;
        }
    }
}

impl Server {
    fn start(env: &[(&str, &str)]) -> Server {
        static CFG: OnceLock<tempfile::TempDir> = OnceLock::new();
        let d = CFG.get_or_init(|| tempfile::tempdir().unwrap());
        // SAFETY: the same value every time, set before any request.
        unsafe { std::env::set_var("KUNAI_CONFIG_DIR", d.path()) };
        let port = own_port();
        let mut s = Server {
            child: None,
            dir: tempfile::tempdir().unwrap(),
            port,
            base: format!("http://127.0.0.1:{port}"),
            env: env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        };
        s.run(&[]);
        s
    }
    fn command(&self) -> std::process::Command {
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_kunai-server"));
        c.env("KUNAI_DATA", self.data()).env("KUNAI_BIND", format!("127.0.0.1:{}", self.port)).env("KUNAI_PUBLIC_URL", &self.base);
        c.env("RUST_LOG", "trace").env("KUNAI_STATS", "true").env_remove("KUNAI_KUBO_API");
        for w in ["IP", "PIN"] {
            for k in ["BURST", "PER_MIN", "BYTES_BURST", "BYTES_PER_MIN"] {
                c.env(format!("KUNAI_RATE_{w}_{k}"), "1000000000000");
            }
        }
        for k in ["LINK_BURST", "LINK_PER_MIN", "LINK_MISS_BURST", "LINK_MISS_PER_MIN"] {
            c.env(format!("KUNAI_RATE_{k}"), "1000000");
        }
        c.envs(self.env.iter().cloned());
        c
    }
    fn run(&mut self, extra: &[(&str, &str)]) {
        let log = std::fs::OpenOptions::new().create(true).append(true).open(self.log_path()).unwrap();
        let mut c = self.command();
        c.envs(extra.iter().copied()).arg("serve").stdout(log.try_clone().unwrap()).stderr(log);
        self.child = Some(c.spawn().unwrap());
        for _ in 0..400 {
            assert!(self.child.as_mut().unwrap().try_wait().unwrap().is_none(), "kunai-server ended at its start: {}", self.log());
            if std::net::TcpStream::connect(("127.0.0.1", self.port)).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("kunai-server did not start");
    }
    fn stop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
    fn cli(&self, args: &[&str]) -> String {
        let o = self.command().args(args).output().unwrap();
        assert!(o.status.success(), "kunai-server {args:?}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).into_owned()
    }
    fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }
    fn log_path(&self) -> PathBuf {
        self.dir.path().join("server.log")
    }
    fn log(&self) -> String {
        String::from_utf8_lossy(&std::fs::read(self.log_path()).unwrap()).into_owned()
    }
    fn count(&self, sql: &str) -> i64 {
        let db = kunai_server::db::Db::open(self.data().join("kunai.db").to_str().unwrap()).unwrap();
        db.conn().query_row(sql, [], |r| r.get(0)).unwrap()
    }
    fn grants(&self) -> i64 {
        self.count("SELECT count(*) FROM grants")
    }
    fn inst(&self) -> Instance {
        Instance::new(&self.base)
    }
}

// ----------------------------------------------------------------- helpers

fn http() -> Client {
    Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(20)).build().unwrap()
}
fn get(url: &str) -> Response {
    http().get(url).send().unwrap()
}
fn page(url: &str) -> Response {
    http().get(url).header("Accept", "text/html,*/*").send().unwrap()
}
fn text(url: &str) -> (u16, String) {
    let r = get(url);
    (r.status().as_u16(), r.text().unwrap())
}
fn h<'a>(r: &'a Response, k: &str) -> &'a str {
    r.headers().get(k).map(|v| v.to_str().unwrap()).unwrap_or("")
}
fn post(s: &Server, path: &str, body: Vec<u8>) -> (u16, serde_json::Value) {
    let r = http().post(format!("{}{path}", s.base)).header("Accept", "application/json").body(body).send().unwrap();
    (r.status().as_u16(), r.json().unwrap_or_default())
}

fn a_text(inst: &Instance, seed: &Seed, t: &str, title: &str) -> PinId {
    PinId::parse(&kunai_cli::publish_new(inst, seed, t.as_bytes(), meta_for("markdown", Some(title.into())), &[]).unwrap().pin).unwrap()
}

type Files = BTreeMap<String, FileNode>;
fn files(l: &[(&str, &str)]) -> Files {
    l.iter().map(|(p, t)| (p.to_string(), FileNode::File { data: t.as_bytes().to_vec(), exec: false })).collect()
}
fn sample() -> Files {
    files(&[
        ("README.md", "# top readme\n"),
        ("src/api/mod.rs", "pub mod v1;\n"),
        ("src/api/v1/get.rs", "fn get() {}\n"),
        ("src/secret-plans.txt", "sibling text\n"),
        ("zebra/keep.txt", "elsewhere\n"),
    ])
}
fn a_folder(inst: &Instance, seed: &Seed, f: &Files) -> PinId {
    let p = publish_tree_new(inst, seed, Some("folder-title".into()), false, &|k| build_files(f, k), &|_, _, _, _| {}).unwrap();
    PinId::parse(&p.published.pin).unwrap()
}
fn next(inst: &Instance, seed: &Seed, pin: &PinId, f: &Files) {
    update_tree(inst, seed, pin, None, &|k, _| build_files(f, k), &|_, _, _, _| {}).unwrap();
}
fn link(inst: &Instance, seed: &Seed, pin: &PinId, path: &str) -> NewLink {
    share::create(inst, seed, pin, &Ask { path: path.into(), ..Default::default() }).unwrap()
}
fn token(link: &str) -> Token {
    Token::parse(link.rsplit("/s/").next().unwrap()).unwrap()
}
fn lookup_url(s: &Server, t: &Token) -> String {
    format!("{}/api/v1/grants/{}", s.base, b64url(&t.lookup()))
}

/// The whole answer but the date, for comparing two of them.
fn answer(r: Response) -> (u16, Vec<(String, String)>, Vec<u8>) {
    let mut hs: Vec<_> = r.headers().iter().filter(|(k, _)| *k != "date").map(|(k, v)| (k.to_string(), v.to_str().unwrap().to_string())).collect();
    hs.sort();
    (r.status().as_u16(), hs, r.bytes().unwrap().to_vec())
}

/// The link says that the instance took away what it showed (session 9).
fn assert_removed(s: &Server, link: &str) {
    let r = get(link);
    assert_eq!(r.status(), 410);
    assert!(r.text().unwrap().contains("removed by the instance"));
    let r = page(link);
    assert_eq!(r.status(), 410);
    assert!(r.text().unwrap().contains("the instance removed it"));
    assert_eq!(get(&lookup_url(s, &token(link))).status(), 410);
}

/// `url` answers exactly as a link that was never made does, in curl, in a
/// browser and by its lookup ID.
fn assert_dead(s: &Server, link: &str) {
    let never = Token::generate();
    let nl = format!("{}/s/{}", s.base, never.text());
    let r = answer(get(link));
    assert_eq!((r.0, String::from_utf8_lossy(&r.2).as_ref()), (404, DEAD));
    assert_eq!(r, answer(get(&nl)));
    let r = answer(page(link));
    assert_eq!(r.0, 404);
    assert!(String::from_utf8_lossy(&r.2).contains("This link was turned off"));
    assert_eq!(r, answer(page(&nl)));
    let r = answer(get(&lookup_url(s, &token(link))));
    assert_eq!(r.0, 404);
    assert_eq!(r, answer(get(&lookup_url(s, &never))));
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

// ----------------------------------------------------------------- reading

#[test]
fn a_link_opens_a_text() {
    let s = Server::start(&[]);
    let (inst, seed) = (s.inst(), Seed::generate());
    let pin = a_text(&inst, &seed, "# Hello\n<script>x</script>\n", "notes title");
    // The pin's own address says it is private, and the same of one that
    // does not exist.
    for a in [format!("/p/{pin}"), format!("/p/{}", Seed::generate().pin_key(0).pin_id()), format!("/p/{pin}/raw"), "/p/x/v/1/files/a".into()] {
        let r = get(&format!("{}{a}", s.base));
        assert_eq!((r.status().as_u16(), h(&r, "cache-control")), (403, "no-store"));
        assert_eq!(r.text().unwrap(), PRIVATE);
    }
    assert_eq!(s.grants(), 0, "no link exists until one is made");

    let l = link(&inst, &seed, &pin, "").link;
    for u in [l.clone(), format!("{l}/raw"), format!("{l}/v/1"), format!("{l}/v/1/raw")] {
        let r = get(&u);
        assert_eq!(r.status(), 200);
        assert_eq!(h(&r, "content-type"), "text/plain; charset=utf-8");
        assert_eq!(h(&r, "x-content-type-options"), "nosniff");
        assert_eq!(h(&r, "cache-control"), "no-store");
        assert_eq!(h(&r, "referrer-policy"), "no-referrer");
        assert_eq!(h(&r, "x-robots-tag"), "noindex");
        assert_eq!(h(&r, "kunai-pin"), pin.to_string());
        assert_eq!(h(&r, "kunai-number"), "1; latest");
        assert_eq!(h(&r, "kunai-labels"), "");
        assert!(h(&r, "kunai-version").starts_with("bafy"));
        assert_eq!(r.text().unwrap(), "# Hello\n<script>x</script>\n");
    }
    let r = page(&l);
    assert_eq!((r.status().as_u16(), h(&r, "cache-control"), h(&r, "x-robots-tag")), (200, "no-store", "noindex"));
    assert!(h(&r, "content-type").starts_with("text/html"));
    assert!(h(&r, "content-security-policy").contains("script-src 'self' 'wasm-unsafe-eval'"));
    let b = r.text().unwrap();
    assert!(b.contains("notes title") && b.contains("Hello") && !b.contains("<script>x"));
    // `/raw` is raw for a browser too, and a single file has no paths.
    assert!(h(&page(&format!("{l}/raw")), "content-type").starts_with("text/plain"));
    for p in ["/files/a", "/raw/a", "/ls", "/ls/a", "/bundle", "/nothing", "/v/x", "/v/2", "/v/0", "/v/01"] {
        assert_eq!(get(&format!("{l}{p}")).status(), 404, "{p}");
    }
    // A range.
    let r = http().get(format!("{l}/raw")).header("Range", "bytes=2-6").send().unwrap();
    assert_eq!((r.status().as_u16(), h(&r, "content-range")), (206, "bytes 2-6/27"));
    assert_eq!(r.text().unwrap(), "Hello");
    // The API's answer for clients that keep the token.
    let r = get(&lookup_url(&s, &token(&l)));
    assert_eq!((r.status().as_u16(), h(&r, "cache-control"), h(&r, "content-type")), (200, "no-store", "application/cbor"));
    let g = Grant::decode(&r.bytes().unwrap()).unwrap();
    assert_eq!(g.pin, pin.public());
    assert_dead(&s, &format!("{}/s/{}", s.base, Token::generate().text()));
    for bad in ["/s/abc", "/s/", "/s", &format!("/s/{}x", token(&l).text()), &format!("/S/{}", token(&l).text())] {
        assert_eq!(get(&format!("{}{bad}", s.base)).status(), 404, "{bad}");
    }
    // A browser is told when the end of the address is missing, and only then.
    let whole = token(&l).text();
    for (path, short) in
        [(&whole[..42], true), ("abc", true), (&whole[..], false), (&format!("{whole}x"), false), ("a%20b", false), (&format!("{}/files/a", &whole[..9]), true)]
    {
        let html = page(&format!("{}/s/{path}", s.base)).text().unwrap();
        assert_eq!(html.contains("This link is not complete"), short, "{path}");
    }
}

#[test]
fn a_link_to_a_folder_reaches_only_it() {
    let s = Server::start(&[]);
    let (inst, seed) = (s.inst(), Seed::generate());
    let pin = a_folder(&inst, &seed, &sample());
    let l = link(&inst, &seed, &pin, "src/api").link;

    assert_eq!(text(&l), (200, "file\t12\tmod.rs\ndir\t12\tv1/\n".into()));
    assert_eq!(text(&format!("{l}/raw/mod.rs")).1, "pub mod v1;\n");
    assert_eq!(text(&format!("{l}/files/v1/get.rs")).1, "fn get() {}\n");
    assert_eq!(text(&format!("{l}/v/1/files/v1/get.rs")).1, "fn get() {}\n");
    let ls: serde_json::Value = get(&format!("{l}/ls/v1")).json().unwrap();
    assert_eq!((ls["kind"].as_str(), ls["path"].as_str(), ls["entries"][0]["name"].as_str()), (Some("dir"), Some("v1"), Some("get.rs")));
    let tar = get(&format!("{l}/bundle")).bytes().unwrap();
    assert!(contains(&tar, b"v1/get.rs") && contains(&tar, b"fn get() {}"));

    // Nothing above or beside it: not by path, and not named anywhere.
    for p in ["secret-plans.txt", "../secret-plans.txt", "..%2fsecret-plans.txt", "src/secret-plans.txt", "README.md", "zebra/keep.txt", "src/api/mod.rs"] {
        for k in ["raw", "files", "ls"] {
            let r = http().get(format!("{l}/{k}/{p}")).send().unwrap();
            assert_eq!(r.status(), 404, "{k}/{p}");
        }
    }
    // As written on the wire, which an HTTP client would tidy up first.
    let path = l.strip_prefix(&s.base).unwrap();
    for p in ["..", "../", "../secret-plans.txt", "./mod.rs", "v1/../mod.rs", "%2e%2e/secret-plans.txt"] {
        let mut c = std::net::TcpStream::connect(("127.0.0.1", s.port)).unwrap();
        write!(c, "GET {path}/raw/{p} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").unwrap();
        let mut a = String::new();
        c.read_to_string(&mut a).unwrap();
        assert!(a.starts_with("HTTP/1.1 404 "), "{p}: {a}");
    }
    let mut seen: Vec<u8> = tar.to_vec();
    for u in [l.clone(), format!("{l}/files/v1"), format!("{l}/files/mod.rs"), format!("{l}/ls")] {
        let r = page(&u);
        assert_eq!(r.status(), 200, "{u}");
        seen.extend(format!("{:?}", r.headers()).into_bytes());
        seen.extend(r.bytes().unwrap());
    }
    seen.extend(get(&lookup_url(&s, &token(&l))).bytes().unwrap());
    for name in ["secret-plans", "sibling text", "top readme", "zebra", "elsewhere", "folder-title", "src/api"] {
        assert!(!contains(&seen, name.as_bytes()), "{name} is outside what the link covers");
    }

    // A link to one file, and one to the whole pin.
    let one = link(&inst, &seed, &pin, "src/api/mod.rs").link;
    assert_eq!(text(&one).1, "pub mod v1;\n");
    assert_eq!(get(&format!("{one}/files/mod.rs")).status(), 404);
    assert!(page(&one).text().unwrap().contains("mod.rs"));
    let all = link(&inst, &seed, &pin, "").link;
    assert_eq!(text(&format!("{all}/raw/src/secret-plans.txt")).1, "sibling text\n");
    assert!(page(&all).text().unwrap().contains("folder-title"));
    // A path that is not in the pin cannot be shared.
    assert!(share::create(&inst, &seed, &pin, &Ask { path: "src/nope".into(), ..Default::default() }).is_err());
}

#[test]
fn user_bytes_are_never_active() {
    let s = Server::start(&[]);
    let (inst, seed) = (s.inst(), Seed::generate());
    let mut f = files(&[("x.html", "<script>alert(1)</script>"), ("x.svg", "<svg onload=alert(1)>"), ("x.js", "alert(1)")]);
    f.insert("b.png".into(), FileNode::File { data: vec![0x89, b'P', 0, 1], exec: false });
    f.insert("big.bin".into(), FileNode::File { data: vec![7; 2_500_000], exec: false });
    let l = link(&inst, &seed, &a_folder(&inst, &seed, &f), "").link;
    for p in ["x.html", "x.svg", "x.js", "b.png", "big.bin"] {
        for u in [format!("{l}/raw/{p}"), format!("{l}/files/{p}")] {
            let r = get(&u);
            let t = h(&r, "content-type").to_string();
            assert!(
                t == "text/plain; charset=utf-8" || (t == "application/octet-stream" && h(&r, "content-disposition").starts_with("attachment")),
                "{p}: {t}"
            );
            assert_eq!((h(&r, "x-content-type-options"), h(&r, "cache-control")), ("nosniff", "no-store"));
        }
    }
    let r = http().get(format!("{l}/raw/big.bin")).header("Range", "bytes=2000000-2000004").send().unwrap();
    assert_eq!((r.status().as_u16(), r.bytes().unwrap().to_vec()), (206, vec![7; 5]));
    assert_eq!(get(&format!("{l}/raw/big.bin")).bytes().unwrap().len(), 2_500_000);
}

#[test]
fn a_link_follows_the_latest_or_names_a_version() {
    let s = Server::start(&[]);
    let (inst, seed) = (s.inst(), Seed::generate());
    let pin = a_text(&inst, &seed, "one\n", "t");
    let follows = link(&inst, &seed, &pin, "").link;
    let fixed = share::create(&inst, &seed, &pin, &Ask { version: Some(1), ..Default::default() }).unwrap().link;
    kunai_cli::update(&inst, &seed, &pin, b"two\n", None, &[]).unwrap();
    assert_eq!((text(&follows).1.as_str(), text(&fixed).1.as_str()), ("two\n", "one\n"));
    assert_eq!(text(&format!("{follows}/v/1")).1, "one\n");
    assert_eq!(h(&get(&fixed), "kunai-number"), "1; latest=2");
    // It shows that version only, on the page too.
    assert_eq!(text(&format!("{fixed}/v/1")).1, "one\n");
    assert_eq!(text(&format!("{fixed}/v/2")), (404, NO_VERSION.into()));
    assert_eq!(text(&format!("{fixed}/v/3")), (404, NO_VERSION.into()), "there is no such version: the same");
    assert!(!page(&fixed).text().unwrap().contains("/v/2"));
    assert!(page(&follows).text().unwrap().contains("/v/1"));
    // Removing a version ends the links that name it, and only those. A
    // link that follows the latest shows the newest version that remains.
    assert_eq!(s.grants(), 2);
    kunai_cli::unpin(&inst, &seed, &pin, Some(1)).unwrap();
    assert_eq!(s.grants(), 1);
    assert_dead(&s, &fixed);
    assert_eq!(text(&format!("{follows}/v/1")).0, 404);
    kunai_cli::update(&inst, &seed, &pin, b"three\n", None, &[]).unwrap();
    kunai_cli::unpin(&inst, &seed, &pin, Some(3)).unwrap();
    assert_eq!(text(&follows), (200, "two\n".into()));

    // A path that a later version does not have.
    let pin = a_folder(&inst, &seed, &sample());
    let l = link(&inst, &seed, &pin, "src/api").link;
    next(&inst, &seed, &pin, &files(&[("README.md", "x\n")]));
    assert_eq!(text(&l), (404, DEAD.into()));
    assert_eq!(get(&format!("{l}/v/1")).status(), 200);
    next(&inst, &seed, &pin, &sample());
    assert_eq!(get(&l).status(), 200, "it came back, and so did the link");
}

// ----------------------------------------------------------- ending, revoking

#[test]
fn expired_and_revoked_links_never_existed() {
    let s = Server::start(&[]);
    let (inst, seed) = (s.inst(), Seed::generate());
    let pin = a_text(&inst, &seed, "text\n", "t");
    let short = |secs| Ask { expires: Some(now() + secs), ..Default::default() };
    let (a, b) = (share::create(&inst, &seed, &pin, &short(2)).unwrap(), share::create(&inst, &seed, &pin, &short(2)).unwrap());
    let c = share::create(&inst, &seed, &pin, &short(3600)).unwrap();
    assert_eq!(get(&a.link).status(), 200);
    assert_eq!(s.grants(), 3);
    std::thread::sleep(Duration::from_millis(3100));
    // Deleted by the request that finds it, and not only refused.
    assert_dead(&s, &a.link);
    assert_eq!(s.count("SELECT count(*) FROM grants WHERE lookup NOT IN (SELECT lookup FROM grants WHERE ends > 0 AND ends <= strftime('%s','now'))"), 1);
    let (rows, _) = share::list(&inst, &seed, &pin).unwrap();
    assert_eq!(rows.iter().map(|r| &r.id).collect::<Vec<_>>(), [&c.id], "an ended link is not listed");
    assert_eq!(s.grants(), 1, "nor kept");
    assert_dead(&s, &b.link);

    // Revoke, by the owner only.
    let id = cids::parse(&c.id).unwrap();
    let index = kunai_cli::index_of(&seed, &pin).unwrap();
    let other = prepare_unshare(&Seed::generate(), 0, &s.base, &id, now()).unwrap();
    post(&s, "/api/v1/grants/revoke", other.encode());
    assert_eq!(get(&c.link).status(), 200, "another key's revoke does nothing");
    let elsewhere = prepare_unshare(&seed, index, "https://other.example", &id, now()).unwrap();
    assert_eq!(post(&s, "/api/v1/grants/revoke", elsewhere.encode()).0, 400);
    let stale = prepare_unshare(&seed, index, &s.base, &id, now() - 600).unwrap();
    assert_eq!(post(&s, "/api/v1/grants/revoke", stale.encode()).0, 400);
    let record = get(&lookup_url(&s, &token(&c.link))).bytes().unwrap().to_vec();
    share::revoke(&inst, &seed, &pin, &id).unwrap();
    assert_eq!(s.grants(), 0);
    assert_dead(&s, &c.link);
    share::revoke(&inst, &seed, &pin, &id).unwrap();
    // A copy of the request that made it does not bring it back.
    let (code, v) = post(&s, "/api/v1/grants", grant_body(&Grant::decode(&record).unwrap()).encode());
    assert_eq!(code, 409, "{v}");
    assert_dead(&s, &c.link);
}

#[test]
fn a_window_starts_at_first_use() {
    let s = Server::start(&[]);
    let (inst, seed) = (s.inst(), Seed::generate());
    let pin = a_text(&inst, &seed, "text\n", "t");
    let make = |w| share::create(&inst, &seed, &pin, &Ask { window: Some(w), ..Default::default() }).unwrap().link;
    let (by_link, by_lookup, unused) = (make(2), make(2), make(1));
    std::thread::sleep(Duration::from_millis(2100));
    // Not used yet, so not ended. It works more than once.
    assert_eq!((get(&by_link).status(), get(&by_link).status()), (200.try_into().unwrap(), 200.try_into().unwrap()));
    assert_eq!(get(&lookup_url(&s, &token(&by_lookup))).status(), 200);
    let (rows, _) = share::list(&inst, &seed, &pin).unwrap();
    assert_eq!(rows.iter().filter(|r| r.first_used.is_some() && r.ends == r.first_used.map(|f| f + 2)).count(), 2);
    assert_eq!(rows.iter().filter(|r| r.first_used.is_none() && r.ends.is_none()).count(), 1);
    std::thread::sleep(Duration::from_millis(3100));
    assert_dead(&s, &by_link);
    assert_dead(&s, &by_lookup);
    assert_eq!(get(&unused).status(), 200);
    // Too long a window, or none at all.
    for w in [0, 31 * 86_400] {
        assert!(share::create(&inst, &seed, &pin, &Ask { window: Some(w), ..Default::default() }).is_err());
    }
}

#[test]
fn ended_links_are_swept() {
    let s = Server::start(&[("KUNAI_GRANT_SWEEP_SECS", "1")]);
    let (inst, seed) = (s.inst(), Seed::generate());
    let pin = a_text(&inst, &seed, "text\n", "t");
    share::create(&inst, &seed, &pin, &Ask { expires: Some(now() + 2), ..Default::default() }).unwrap();
    link(&inst, &seed, &pin, "");
    assert_eq!(s.grants(), 2);
    std::thread::sleep(Duration::from_millis(4500));
    assert_eq!(s.grants(), 1, "nobody asked for the ended one");
}

// ------------------------------------------------------------ the owner's list

#[test]
fn the_owner_lists_a_pins_links() {
    let s = Server::start(&[]);
    let (inst, seed) = (s.inst(), Seed::generate());
    let pin = a_folder(&inst, &seed, &sample());
    let ask = Ask { path: "src/api".into(), label: Some("for Dana's review".into()), expires: Some(now() + 600), ..Default::default() };
    let made = share::create(&inst, &seed, &pin, &ask).unwrap();
    link(&inst, &seed, &pin, "");
    let (rows, limit) = share::list(&inst, &seed, &pin).unwrap();
    assert_eq!((rows.len(), limit), (2, Some(25)));
    let r = share::find(&rows, &made.link).unwrap();
    assert_eq!((r.path.as_str(), r.label.as_deref(), r.expires), ("src/api", Some("for Dana's review"), ask.expires));
    assert!(r.created.abs_diff(now()) < 60 && r.last_used.is_none() && r.ends == ask.expires);
    assert_eq!(share::find(&rows, &made.short).unwrap().id, share::find(&rows, &made.id).unwrap().id);
    get(&made.link);
    let r = share::find(&share::list(&inst, &seed, &pin).unwrap().0, &made.id).unwrap();
    assert!(r.last_used.unwrap().is_multiple_of(60) && now() - r.last_used.unwrap() < 120, "to the minute");
    // Only the owner can ask, and the label is sealed in the answer.
    let index = kunai_cli::index_of(&seed, &pin).unwrap();
    let r = http().post(format!("{}/api/v1/grants/list", s.base)).body(prepare_grants(&seed, index, &s.base, now()).unwrap().encode()).send().unwrap();
    assert_eq!(h(&r, "cache-control"), "no-store");
    let v: serde_json::Value = r.json().unwrap();
    for g in v["grants"].as_array().unwrap() {
        let b = from_b64url(g["grant"].as_str().unwrap()).unwrap();
        assert!(!contains(&b, b"Dana") && !contains(&b, b"src"));
        assert!(Grant::decode(&b).unwrap().note(&Seed::generate().owner_key(0)).is_err());
    }
    let (_, v) = post(&s, "/api/v1/grants/list", prepare_grants(&Seed::generate(), 0, &s.base, now()).unwrap().encode());
    assert_eq!(v["grants"].as_array().map_or(0, |a| a.len()), 0);
}

/// The newest link is first, also among those made in one second.
#[test]
fn links_are_listed_newest_first() {
    let s = Server::start(&[]);
    let (inst, seed) = (s.inst(), Seed::generate());
    let pin = a_text(&inst, &seed, "text\n", "t");
    let mut made: Vec<String> = (0..8).map(|_| share::create(&inst, &seed, &pin, &Ask::default()).unwrap().id).collect();
    made.reverse();
    let listed: Vec<String> = share::list(&inst, &seed, &pin).unwrap().0.into_iter().map(|r| r.id).collect();
    assert_eq!(listed, made);
}

#[test]
fn links_are_limited_by_plan() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("plans.toml");
    std::fs::write(&f, "default = \"t\"\n[plans.t]\ngrants_per_pin = 2\n").unwrap();
    let s = Server::start(&[("KUNAI_PLANS", f.to_str().unwrap())]);
    let (inst, seed) = (s.inst(), Seed::generate());
    let pin = a_text(&inst, &seed, "text\n", "t");
    let other = a_text(&inst, &seed, "text\n", "t");
    let first = link(&inst, &seed, &pin, "");
    let gone = share::create(&inst, &seed, &pin, &Ask { expires: Some(now() + 3), ..Default::default() }).unwrap();
    let e = share::create(&inst, &seed, &pin, &Ask::default()).unwrap_err().to_string();
    assert!(e.contains("2 share links"), "{e}");
    assert_eq!(get(&first.link).status(), 200);
    link(&inst, &seed, &other, "");
    std::thread::sleep(Duration::from_millis(3100));
    link(&inst, &seed, &pin, "");
    assert_dead(&s, &gone.link);
    share::revoke(&inst, &seed, &pin, &cids::parse(&first.id).unwrap()).unwrap();
    link(&inst, &seed, &pin, "");
}

#[test]
fn reads_and_failed_lookups_are_limited() {
    let slow = "0.0001";
    let s = Server::start(&[("KUNAI_RATE_LINK_BURST", "5"), ("KUNAI_RATE_LINK_PER_MIN", slow)]);
    let (inst, seed) = (s.inst(), Seed::generate());
    let l = link(&inst, &seed, &a_text(&inst, &seed, "text\n", "t"), "").link;
    let codes: Vec<u16> = (0..7).map(|i| get(&if i % 2 == 0 { l.clone() } else { lookup_url(&s, &token(&l)) }).status().as_u16()).collect();
    assert_eq!(codes, [200, 200, 200, 200, 200, 429, 429]);
    assert!(h(&get(&l), "retry-after").parse::<u64>().unwrap() >= 1);

    let s = Server::start(&[("KUNAI_RATE_LINK_MISS_BURST", "3"), ("KUNAI_RATE_LINK_MISS_PER_MIN", slow)]);
    let l = link(&s.inst(), &seed, &a_text(&s.inst(), &seed, "text\n", "t"), "").link;
    for i in 0..3 {
        assert_eq!(get(&l).status(), 200, "a link that works takes nothing");
        let t = Token::generate();
        let u = if i == 1 { lookup_url(&s, &t) } else { format!("{}/s/{}", s.base, t.text()) };
        assert_eq!(get(&u).status(), 404);
    }
    // Every link answers 429 now: a guess that hits is not told apart.
    assert_eq!(get(&l).status(), 429);
    assert_eq!(get(&lookup_url(&s, &Token::generate())).status(), 429);
    assert_eq!(get(&format!("{}/s/x", s.base)).status(), 429);
}

#[test]
fn removing_a_pin_removes_its_links() {
    let s = Server::start(&[]);
    let (inst, seed) = (s.inst(), Seed::generate());
    let mut pins = vec![];
    for i in 0..4 {
        let pin = a_text(&inst, &seed, &format!("text {i}\n"), "t");
        kunai_cli::update(&inst, &seed, &pin, format!("again {i}\n").as_bytes(), None, &[]).unwrap();
        let fixed = share::create(&inst, &seed, &pin, &Ask { version: Some(1), ..Default::default() }).unwrap().link;
        pins.push((pin, link(&inst, &seed, &pin, "").link, fixed));
    }
    assert_eq!(s.grants(), 8);
    kunai_cli::unpin(&inst, &seed, &pins[0].0, None).unwrap();
    assert_eq!(s.grants(), 6);
    s.cli(&["deny", &pins[1].0.to_string()]);
    assert_eq!(s.grants(), 4);
    // Its owner took the first away, the instance the second.
    assert_dead(&s, &pins[0].1);
    assert_dead(&s, &pins[0].2);
    assert_removed(&s, &pins[1].1);
    assert_removed(&s, &pins[1].2);
    let v1 = inst.pin_info(&pins[2].0).unwrap()["versions"][1]["cid"].as_str().unwrap().to_string();
    s.cli(&["deny", &v1]);
    assert_eq!(s.grants(), 3);
    assert_removed(&s, &pins[2].2);
    assert_eq!(get(&pins[2].1).status(), 200);
    assert_eq!(get(&pins[3].1).status(), 200);
    // Neither can be shared again, and lifting the denial brings no link back.
    for p in &pins[..2] {
        assert!(share::create(&inst, &seed, &p.0, &Ask::default()).is_err());
    }
    s.cli(&["allow", &pins[1].0.to_string()]);
    assert_removed(&s, &pins[1].1);
}

#[test]
fn bad_grants_are_refused() {
    let s = Server::start(&[]);
    let (inst, seed) = (s.inst(), Seed::generate());
    let pin = a_text(&inst, &seed, "text\n", "t");
    let index = kunai_cli::index_of(&seed, &pin).unwrap();
    let (tok, g) = share::prepare(&inst, &seed, &pin, &Ask::default()).unwrap();
    let send = |g: &Grant| post(&s, "/api/v1/grants", grant_body(g).encode()).0;
    let resign = |f: &dyn Fn(&mut Grant)| {
        let mut x = g.clone();
        f(&mut x);
        x.sign_with(&seed.pin_key(index))
    };
    let mut x = g.clone();
    x.expires = Some(now() + 9999);
    assert_eq!(send(&x), 400, "a changed grant");
    assert_eq!(send(&g.clone().sign_with(&Seed::generate().pin_key(0))), 400, "signed by another key");
    assert_eq!(send(&resign(&|x| x.origin = "https://other.example".into())), 400);
    assert_eq!(send(&resign(&|x| x.created -= 600)), 400, "too old");
    assert_eq!(send(&resign(&|x| x.created += 600)), 400, "from the future");
    assert_eq!(send(&resign(&|x| (x.created, x.expires) = (now() - 100, Some(now() - 50)))), 400, "ended already");
    assert_eq!(send(&resign(&|x| x.version = Some(cids::cbor_cid(b"x")))), 404, "no such version");
    let stranger = Seed::generate();
    let mut x = g.clone();
    x.pin = stranger.pin_key(0).public().to_vec();
    assert_eq!(send(&x.sign_with(&stranger.pin_key(0))), 404, "no such pin");
    assert_eq!(s.grants(), 0);
    assert_eq!(send(&g), 201);
    assert_eq!(send(&g), 200, "the same grant again is the same link");
    assert_eq!(send(&resign(&|x| x.expires = Some(now() + 600))), 409, "another grant for the same link");
    assert_eq!(s.grants(), 1);
    assert_eq!(get(&format!("{}/s/{}", s.base, tok.text())).status(), 200);
    // A grant whose key does not open the pin is a link that does not work.
    let other = a_text(&inst, &seed, "other\n", "t");
    let key = seed.root_key(kunai_cli::index_of(&seed, &other).unwrap(), 0);
    let t2 = Token::generate();
    let wrong = kunai_core::keys::NodeKey::new(*seed.pin_key(index).public().first_chunk().unwrap(), 0, *key.secret());
    let terms = kunai_core::grant::Terms {
        key: &wrong,
        path: "",
        route: &[],
        version: None,
        label: None,
        expires: None,
        window: None,
        follow: None,
        fork: false,
        forked: None,
    };
    assert_eq!(send(&kunai_core::grant::prepare_grant(&seed, index, &s.base, &t2, &terms, now()).unwrap()), 201);
    assert_eq!(text(&format!("{}/s/{}", s.base, t2.text())), (404, DEAD.into()));
}

// ------------------------------------------------------------------- crashes

/// Kill the server at every step of making, first using and revoking a
/// link. After a restart each one either happened or did not, asking again
/// finishes it, and nobody was told of something that did not happen.
#[test]
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build: a release server has no kill points (cargo test without --release runs it)")]
fn a_kill_at_any_step_leaves_a_link_whole_or_absent() {
    let mut s = Server::start(&[]);
    let seed = Seed::generate();
    let inst = s.inst();
    let pin = a_text(&inst, &seed, "text\n", "t");
    let index = kunai_cli::index_of(&seed, &pin).unwrap();
    // (operation, step, whether it has happened by then)
    let steps = [
        ("create", "received", false),
        ("create", "checked", false),
        ("create", "written", false),
        ("create", "committed", true),
        ("use", "found", false),
        ("use", "written", false),
        ("use", "committed", true),
        ("revoke", "received", false),
        ("revoke", "written", false),
        ("revoke", "committed", true),
        ("revoke", "erased", true),
    ];
    for (op, step, done) in steps {
        let ask = Ask { window: Some(1000), ..Default::default() };
        let (tok, g) = share::prepare(&inst, &seed, &pin, &ask).unwrap();
        let l = format!("{}/s/{}", s.base, tok.text());
        let id: Cid = cids::cbor_cid(&g.encode());
        let base = s.base.clone();
        let create = || http().post(format!("{base}/api/v1/grants")).body(grant_body(&g).encode()).send().map(|r| r.status().as_u16());
        let revoke = || {
            let b = prepare_unshare(&seed, index, &base, &id, now()).unwrap().encode();
            http().post(format!("{base}/api/v1/grants/revoke")).body(b).send().map(|r| r.status().as_u16())
        };
        if op != "create" {
            assert_eq!(create().unwrap(), 201);
        }
        let at = format!("grant.{op}.{step}");
        s.stop();
        s.run(&[("KUNAI_TEST_KILL_AT", &at)]);
        let r = match op {
            "create" => create(),
            "use" => http().get(&l).send().map(|r| r.status().as_u16()),
            _ => revoke(),
        };
        assert!(r.is_err(), "{at}: answered {r:?}");
        let st = s.child.as_mut().unwrap().wait().unwrap();
        assert_eq!(std::os::unix::process::ExitStatusExt::signal(&st), Some(9), "{at}");
        s.child = None;
        s.run(&[]);
        let used = s.count("SELECT count(*) FROM grants WHERE first_used IS NOT NULL");
        let there = s.grants() == 1;
        let whole = s.count("SELECT count(*) FROM grants WHERE length(record) > 1000 AND id != '' AND pin != ''") == s.grants();
        assert!(whole, "{at}: half a grant");
        match op {
            "create" => {
                assert_eq!(there, done, "{at}");
                assert_eq!(create().unwrap(), if done { 200 } else { 201 }, "{at}: asked again");
                assert_eq!(get(&l).status(), 200, "{at}");
            }
            "use" => {
                assert_eq!((there, used == 1), (true, done), "{at}");
                assert_eq!(get(&l).status(), 200, "{at}");
            }
            _ => {
                assert_eq!(there, !done, "{at}");
                if done {
                    assert_dead(&s, &l);
                    assert_eq!(create().unwrap(), 409, "{at}: it stays revoked");
                }
            }
        }
        share::revoke(&inst, &seed, &pin, &id).unwrap();
        assert_dead(&s, &l);
        assert_eq!(s.grants(), 0);
    }
}

// ------------------------------------------------------------ what must not leak

fn walk(p: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(p).unwrap() {
        let e = e.unwrap().path();
        if e.is_dir() { walk(&e, out) } else { out.push(e) }
    }
}

/// After a run that makes, uses, misuses and revokes links, no token, key,
/// name or text is in the server's files, its log or its counters.
#[test]
fn nothing_secret_is_stored_or_logged() {
    let mut s = Server::start(&[]);
    let (inst, seed) = (s.inst(), Seed::generate());
    let pin = a_folder(&inst, &seed, &sample());
    let index = kunai_cli::index_of(&seed, &pin).unwrap();
    let txt = a_text(&inst, &seed, "a text nobody may keep\n", "title-of-the-text");
    let made: Vec<NewLink> = [
        Ask { path: "src/api".into(), label: Some("label-for-dana".into()), ..Default::default() },
        Ask { window: Some(1), ..Default::default() },
        Ask { expires: Some(now() + 2), ..Default::default() },
        Ask::default(),
    ]
    .iter()
    .map(|a| share::create(&inst, &seed, &pin, a).unwrap())
    .chain([link(&inst, &seed, &txt, "")])
    .collect();
    let (mut secrets, mut grants): (Vec<(String, Vec<u8>)>, Vec<Vec<u8>>) = Default::default();
    let mut key = |what: &str, k: &[u8]| {
        secrets.push((format!("{what}, raw"), k.to_vec()));
        secrets.push((format!("{what}, base64url"), b64url(k).into_bytes()));
        secrets.push((format!("{what}, hex"), k.iter().map(|b| format!("{b:02x}")).collect::<String>().into_bytes()));
        // What a base64 or percent-encoded copy would still show.
        secrets.push((format!("{what}, debug"), format!("{k:?}").trim_matches(['[', ']']).as_bytes().to_vec()));
    };
    key("the seed", seed.as_bytes());
    key("the owner's key", &seed.owner_key(index));
    for i in [index, kunai_cli::index_of(&seed, &txt).unwrap()] {
        key("a root key", seed.root_key(i, 0).secret());
    }
    for m in &made {
        let t = token(&m.link);
        let g = Grant::decode(&get(&lookup_url(&s, &t)).bytes().unwrap()).unwrap();
        let kunai_core::access::Access::Shared(sh) = g.open(&t.wrap()).unwrap() else { panic!() };
        key("a token", &from_b64url(&t.text()).unwrap());
        key("a wrapping key", &t.wrap());
        key("a node key", sh.key.secret());
        grants.push(g.body.clone());
    }
    for n in ["secret-plans", "sibling text", "get.rs", "zebra", "folder-title", "title-of-the-text", "a text nobody may keep", "label-for-dana", "src/api"] {
        secrets.push((n.to_string(), n.as_bytes().to_vec()));
    }
    let oid = kunai_core::git::blob_id(b"fn get() {}\n");
    secrets.push(("a git ID, raw".into(), oid.to_vec()));
    secrets.push(("a git ID, hex".into(), kunai_core::git::hex(&oid).into_bytes()));

    // Every kind of request, right and wrong.
    for m in &made {
        let l = &m.link;
        let t = token(l).text();
        for p in
            ["", "/raw", "/files/v1/get.rs", "/raw/src/api/v1/get.rs", "/ls", "/ls/src", "/bundle", "/v/1", "/v/9", "/nope", "/raw/%00", "/raw/%ff", "?x=1"]
        {
            get(&format!("{l}{p}"));
            page(&format!("{l}{p}"));
        }
        for wrong in [
            format!("/{t}"),
            format!("/S/{t}"),
            format!("/p/{t}"),
            format!("/v/{t}/raw"),
            format!("/s/{t}x"),
            format!("/s/a/{t}"),
            format!("//s/{t}"),
            format!("/api/v1/grants/{t}"),
            format!("/ipfs/{t}"),
            format!("/api/v1/pins/{t}"),
            format!("/api/v1/car/{t}"),
            format!("/api/v1/ipns/{t}"),
            format!("/static/{t}"),
            format!("/static/x/{t}"),
            format!("/?s={t}"),
        ] {
            get(&format!("{}{wrong}", s.base));
        }
        for m in ["POST", "PUT", "DELETE", "HEAD", "OPTIONS"] {
            let _ = http().request(m.parse().unwrap(), l).body("x").send();
        }
    }
    std::thread::sleep(Duration::from_millis(3100));
    get(&made[1].link);
    get(&made[2].link);
    share::revoke(&inst, &seed, &pin, &cids::parse(&made[0].id).unwrap()).unwrap();
    kunai_cli::unpin(&inst, &seed, &txt, None).unwrap();
    let stats = get(&format!("{}/api/v1/stats", s.base)).text().unwrap();
    assert!(stats.contains("/s/{"), "{stats}");
    // As left behind by a crash, then after a clean restart.
    for _ in 0..2 {
        s.stop();
        let mut all = vec![];
        walk(s.dir.path(), &mut all);
        assert!(all.iter().any(|p| p.ends_with("server.log")) && all.iter().any(|p| p.ends_with("kunai.db")));
        for p in &all {
            let b = std::fs::read(p).unwrap();
            for (what, x) in &secrets {
                let line = || String::from_utf8_lossy(&b).lines().find(|l| contains(l.as_bytes(), x)).unwrap_or_default().chars().take(300).collect::<String>();
                assert!(!contains(&b, x), "{what} is in {}: {}", p.display(), line());
            }
            // What was revoked, ended or unpinned is erased, wrapped key and all.
            for i in [0, 1, 2, 4] {
                assert!(!contains(&b, &grants[i][..64]), "grant {i} is still in {}", p.display());
            }
        }
        for (what, x) in &secrets {
            assert!(!contains(stats.as_bytes(), x), "{what} is in the counters");
        }
        s.run(&[]);
    }
    let log = s.log();
    assert!(log.contains("GET /s/{") && log.contains(" 200 ") && !log.contains(&format!("/p/{}", token(&made[0].link).text())), "requests are logged");
}

/// `kunai get`, `kunai verify` and `git clone` ask by lookup ID: a listener
/// between them and the server sees every byte they send.
#[test]
fn the_token_never_leaves_the_machine() {
    let s = Server::start(&[]);
    let (inst, seed) = (s.inst(), Seed::generate());
    let pin = a_folder(&inst, &seed, &sample());
    let txt = a_text(&inst, &seed, "just text\n", "t");
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let via = format!("http://{}", l.local_addr().unwrap());
    let sent: Arc<Mutex<Vec<u8>>> = Default::default();
    let (port, rec) = (s.port, sent.clone());
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let up = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            let (mut from, mut to, rec) = (c.try_clone().unwrap(), up.try_clone().unwrap(), rec.clone());
            std::thread::spawn(move || {
                let mut buf = [0; 16384];
                while let Ok(n @ 1..) = from.read(&mut buf) {
                    rec.lock().unwrap().extend_from_slice(&buf[..n]);
                    if to.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
                let _ = to.shutdown(std::net::Shutdown::Write);
            });
            let (mut c, mut up) = (c, up);
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut up, &mut c);
                let _ = c.shutdown(std::net::Shutdown::Both);
            });
        }
    });
    let bins = bins();
    let work = tempfile::tempdir().unwrap();
    let nobody = work.path().join("nobody");
    let run = |cmd: &str, args: &[&str]| {
        let o = std::process::Command::new(cmd)
            .args(args)
            .current_dir(work.path())
            .env("PATH", format!("{}:{}", bins.display(), std::env::var("PATH").unwrap()))
            .env("KUNAI_CONFIG_DIR", &nobody)
            .env("KUNAI_INSTANCE", &via)
            .output()
            .unwrap();
        let t = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        assert!(o.status.success(), "{cmd} {args:?}: {t}");
        t
    };
    let at = |l: &str| l.replace(&s.base, &via);
    let (whole, part, one) = (link(&inst, &seed, &pin, "").link, link(&inst, &seed, &pin, "src/api").link, link(&inst, &seed, &txt, "").link);
    let said = run("kunai", &["get", &at(&one)]);
    assert!(said.starts_with("just text\nkunai: every user of this machine can read a link that is an argument."), "{said}");
    assert!(run("kunai", &["get", &format!("{}/files/v1/get.rs", at(&part))]).contains("fn get()"));
    run("kunai", &["get", &at(&part), "-o", "part"]);
    assert_eq!(std::fs::read_to_string(work.path().join("part/v1/get.rs")).unwrap(), "fn get() {}\n");
    assert!(run("kunai", &["verify", &at(&whole)]).contains("verified"));
    assert!(run("kunai", &["verify", &at(&part)]).contains("verified"));
    let remote = at(&whole).replace("http://", "kunai://");
    run("git", &["clone", "-q", &remote, "clone"]);
    assert_eq!(std::fs::read_to_string(work.path().join("clone/src/secret-plans.txt")).unwrap(), "sibling text\n");
    let sent = sent.lock().unwrap().clone();
    assert!(sent.len() > 500, "nothing went through the listener");
    for l in [&whole, &part, &one] {
        let t = token(l);
        assert!(contains(&sent, b64url(&t.lookup()).as_bytes()), "asked by lookup ID");
        assert!(!contains(&sent, t.text().as_bytes()) && !contains(&sent, &from_b64url(&t.text()).unwrap()), "the token was sent");
        assert!(!contains(&sent, b64url(&t.wrap()).as_bytes()));
    }
}

/// The directory with the `kunai` and `git-remote-kunai` binaries.
fn bins() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        assert!(std::process::Command::new(cargo).args(["build", "-q", "-p", "kunai-cli", "--bins"]).status().unwrap().success());
        let target = std::env::var("CARGO_TARGET_DIR").unwrap_or_else(|_| format!("{}/../../target", env!("CARGO_MANIFEST_DIR")));
        Path::new(&target).join("debug")
    })
    .clone()
}

// ------------------------------------------------------------ re-keying

/// What somebody who read through `kunai get` or `git clone` keeps.
fn kept(inst: &Instance, link: &str) -> kunai_core::access::Access {
    let t = token(link);
    inst.grant(&t).unwrap().open(&t.wrap()).unwrap()
}

/// Whether a kept key opens version `n` with nothing but public blocks.
fn opens(inst: &Instance, a: &kunai_core::access::Access, pin: &PinId, n: u64) -> bool {
    use kunai_core::fetch::{Source, Which, at};
    let v = at(inst, pin, Which::Number(n), now()).unwrap().version;
    matches!(a.top(&mut |c| inst.block(c), &v), Ok(Some(_)))
}

fn rekey(inst: &Instance, seed: &Seed, pin: &PinId, path: &str) -> anyhow::Result<kunai_cli::rekey::Rekeyed> {
    kunai_cli::rekey::rekey(inst, seed, pin, path, &|_, _, _, _| {})
}

#[test]
fn a_rekey_ends_links_and_kept_keys_from_the_next_version_on() {
    let s = Server::start(&[]);
    let (inst, seed) = (s.inst(), Seed::generate());
    let pin = a_folder(&inst, &seed, &sample());
    let all = link(&inst, &seed, &pin, "").link;
    let api = link(&inst, &seed, &pin, "src/api").link;
    let file = link(&inst, &seed, &pin, "src/api/v1/get.rs").link;
    let zebra = link(&inst, &seed, &pin, "zebra").link;
    let fixed = share::create(&inst, &seed, &pin, &Ask { path: "src/api".into(), version: Some(1), ..Default::default() }).unwrap().link;
    let (k_all, k_api, k_file) = (kept(&inst, &all), kept(&inst, &api), kept(&inst, &file));

    let r = rekey(&inst, &seed, &pin, "/src/api/").unwrap();
    assert_eq!((r.published.n, r.path.as_str(), r.ended.len(), r.above.len()), (2, "src/api", 3, 1));
    // Four new files and folders below it, and the three folders above.
    assert_eq!(r.sent.blocks, 4 + 2, "{:?}", r.sent);
    for l in [&api, &file, &fixed] {
        assert_dead(&s, l);
    }
    assert_eq!(text(&format!("{all}/raw/src/api/mod.rs")).1, "pub mod v1;\n");
    assert_eq!(text(&format!("{zebra}/raw/keep.txt")).1, "elsewhere\n");
    for k in [&k_api, &k_file] {
        assert!(opens(&inst, k, &pin, 1) && !opens(&inst, k, &pin, 2));
    }
    assert!(opens(&inst, &k_all, &pin, 2));
    // The next version stays out of reach as well, and so does the path
    // once it was deleted and made again.
    let mut f = sample();
    f.insert("src/api/more.rs".into(), FileNode::File { data: b"more\n".to_vec(), exec: false });
    kunai_cli::repo::apply_changes(&inst, &seed, &pin, None, &[("src/api/more.rs".into(), f.get("src/api/more.rs").cloned())], &|_, _, _, _| {}).unwrap();
    assert!(!opens(&inst, &k_api, &pin, 3));
    let gone: Vec<_> = ["src/api/more.rs", "src/api/mod.rs", "src/api/v1/get.rs"].map(|p| (p.to_string(), None)).into();
    kunai_cli::repo::apply_changes(&inst, &seed, &pin, None, &gone, &|_, _, _, _| {}).unwrap();
    let floors = |st: &kunai_core::verify::PinState| kunai_cli::rekey::floors(&seed, &pin, st).unwrap();
    update_tree(
        &inst,
        &seed,
        &pin,
        None,
        &|k, st| kunai_cli::dir::build_update(&mut |c| kunai_core::fetch::Source::block(&inst, c), st.record.tree, &floors(st), &f, k),
        &|_, _, _, _| {},
    )
    .unwrap();
    assert!(!opens(&inst, &k_api, &pin, 5) && !opens(&inst, &k_file, &pin, 5));

    // A new link reads from the re-key on, and says nothing of before.
    let new = link(&inst, &seed, &pin, "src/api").link;
    assert_eq!(text(&format!("{new}/raw/mod.rs")).1, "pub mod v1;\n");
    assert_eq!(text(&format!("{new}/v/3/raw/more.rs")).1, "more\n");
    assert_eq!(get(&format!("{new}/v/1")).status(), 404);

    // The whole pin.
    let r = rekey(&inst, &seed, &pin, "").unwrap();
    assert_eq!((r.published.n, r.ended.len(), r.above.len()), (6, 3, 0));
    for l in [&all, &zebra, &new] {
        assert_dead(&s, l);
    }
    assert!(!opens(&inst, &k_all, &pin, 6) && opens(&inst, &k_all, &pin, 5));
    let whole = link(&inst, &seed, &pin, "").link;
    assert_eq!(text(&format!("{whole}/raw/zebra/keep.txt")).1, "elsewhere\n");
    let r = page(&whole);
    assert_eq!(r.status(), 200);
    assert!(r.text().unwrap().contains("README.md"));
    assert_eq!(get(&format!("{whole}/v/5")).status(), 404, "an older version is under a key this link does not hold");
    assert_eq!(page(&format!("{whole}/v/5")).status(), 404);
    assert!(rekey(&inst, &seed, &pin, "nope").unwrap_err().to_string().contains("no such path"));
}

#[test]
fn a_rekey_of_a_single_file() {
    let s = Server::start(&[]);
    let (inst, seed) = (s.inst(), Seed::generate());
    let pin = a_text(&inst, &seed, "plans\n", "plans.md");
    let l = link(&inst, &seed, &pin, "").link;
    let k = kept(&inst, &l);
    assert!(rekey(&inst, &seed, &pin, "a").unwrap_err().to_string().contains("single file"));
    let r = rekey(&inst, &seed, &pin, "").unwrap();
    assert_eq!((r.published.n, r.ended.len()), (2, 1));
    assert_dead(&s, &l);
    assert!(opens(&inst, &k, &pin, 1) && !opens(&inst, &k, &pin, 2));
    let new = link(&inst, &seed, &pin, "").link;
    assert_eq!(text(&new), (200, "plans\n".into()));
    assert!(page(&new).text().unwrap().contains("plans.md"));
    assert_eq!(get(&format!("{new}/v/1")).status(), 404);
}

/// Kill the server at every step of a re-key. After a restart the pin is as
/// it was or re-keyed, links outside the path work, and running it again
/// finishes.
#[test]
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build: a release server has no kill points (cargo test without --release runs it)")]
fn a_kill_at_any_step_of_a_rekey_leaves_a_pin_whole() {
    let mut s = Server::start(&[]);
    let seed = Seed::generate();
    let inst = s.inst();
    // (step, links ended by then, whether the version is there)
    let steps = [
        ("stage.received", false, false),
        ("stage.stored", false, false),
        ("stage.committed", false, false),
        ("grant.revoke.received", false, false),
        ("grant.revoke.written", false, false),
        ("grant.revoke.committed", true, false),
        ("grant.revoke.erased", true, false),
        ("publish.received", true, false),
        ("publish.stored", true, false),
        ("publish.written", true, false),
        ("publish.committed", true, true),
    ];
    for (at, ended, done) in steps {
        let pin = a_folder(&inst, &seed, &sample());
        let (api, all) = (link(&inst, &seed, &pin, "src/api").link, link(&inst, &seed, &pin, "").link);
        let k = kept(&inst, &api);
        s.stop();
        s.run(&[("KUNAI_TEST_KILL_AT", at)]);
        let e = rekey(&inst, &seed, &pin, "src/api").expect_err(at);
        let st = s.child.as_mut().unwrap().wait().unwrap();
        assert_eq!(std::os::unix::process::ExitStatusExt::signal(&st), Some(9), "{at}: {e:#}");
        s.child = None;
        s.run(&[]);
        assert_eq!(text(&format!("{all}/raw/src/api/mod.rs")), (200, "pub mod v1;\n".into()), "{at}");
        assert_eq!(text(&format!("{all}/raw/zebra/keep.txt")).0, 200, "{at}");
        assert_eq!(get(&api).status().as_u16(), if ended { 404 } else { 200 }, "{at}");
        let n = inst.pin_info(&pin).unwrap()["latest"].as_u64().unwrap();
        assert_eq!(n, if done { 2 } else { 1 }, "{at}");
        assert_eq!(opens(&inst, &k, &pin, n), !done, "{at}");
        let r = rekey(&inst, &seed, &pin, "src/api").unwrap();
        assert_eq!(r.published.n, n + 1, "{at}");
        if at.starts_with("publish") && !done || at.starts_with("grant") || at == "stage.committed" {
            assert_eq!(r.sent.blocks, 0, "{at}: staged blocks are sent again");
        }
        assert_dead(&s, &api);
        assert!(!opens(&inst, &k, &pin, n + 1) && opens(&inst, &k, &pin, 1), "{at}");
        assert_eq!(text(&format!("{all}/raw/src/api/v1/get.rs")).1, "fn get() {}\n", "{at}");
        assert_eq!(s.count("SELECT count(*) FROM staged"), 0, "{at}");
    }
}
