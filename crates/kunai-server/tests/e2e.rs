//! End-to-end: a real kunai-server in-process, driven by the CLI library and
//! plain HTTP. With KUNAI_TEST_KUBO set (an offline Kubo RPC URL) the test
//! also checks pinning and IPNS in Kubo, and KUNAI_TEST_GATEWAY (that Kubo's
//! gateway) is used to verify pins with no kunai server involved.
//!
//! Longer than 1,000 lines on purpose: each file of tests is a program of its own
//! to link and has its helpers here, and the gates name tests by their file.

use kunai_cli::open::Reader;
use kunai_cli::share::{self, Ask};
use kunai_cli::{Gateway, Instance};
use kunai_core::build::{Draft, prepare_publish};
use kunai_core::fetch::{self, Source, Which};
use kunai_core::grant::Token;
use kunai_core::keys::Seed;
use kunai_core::lang::meta_for;
use kunai_core::links;
use kunai_core::pinid::PinId;
use kunai_core::util::{b64url, from_b64url};
use kunai_server::{AppState, Config};
use reqwest::blocking::Client;
use std::io::Write;
use std::sync::{Arc, Mutex, OnceLock};

const DEAD: &str = "link: this link does not work: it may have expired or been turned off\n";
const PRIVATE: &str = "this pin is private. Its owner can create a share link for it.\n";

static LOGS: OnceLock<Arc<Mutex<Vec<u8>>>> = OnceLock::new();

#[derive(Clone)]
struct LogWriter(Arc<Mutex<Vec<u8>>>);
impl Write for LogWriter {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn capture_logs() -> Arc<Mutex<Vec<u8>>> {
    LOGS.get_or_init(|| {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let b = buf.clone();
        tracing_subscriber::fmt().with_ansi(false).with_writer(move || LogWriter(b.clone())).with_max_level(tracing::Level::DEBUG).init();
        buf
    })
    .clone()
}

struct Server {
    base: String,
    cfg: Config,
    _dir: tempfile::TempDir,
}

fn start(tweak: impl FnOnce(&mut Config)) -> Server {
    // The CLI library's files: one directory for all tests of this process.
    static CFG: OnceLock<tempfile::TempDir> = OnceLock::new();
    let d = CFG.get_or_init(|| tempfile::tempdir().unwrap());
    // SAFETY: the same value every time, set before any request.
    unsafe { std::env::set_var("KUNAI_CONFIG_DIR", d.path()) };
    capture_logs();
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::for_tests(dir.path().to_str().unwrap(), std::env::var("KUNAI_TEST_KUBO").ok()).with_operator();
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    cfg.public_url = base.clone();
    tweak(&mut cfg);
    let c = cfg.clone();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async move {
            let st = AppState::open(c).await.unwrap();
            let l = tokio::net::TcpListener::from_std(l).unwrap();
            kunai_server::serve(l, st).await.unwrap();
        });
    });
    for _ in 0..100 {
        if Client::new().get(format!("{base}/healthz")).send().is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    Server { base, cfg, _dir: dir }
}

fn http() -> Client {
    Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap()
}

fn h<'a>(r: &'a reqwest::blocking::Response, k: &str) -> &'a str {
    r.headers().get(k).map(|v| v.to_str().unwrap()).unwrap_or("")
}

fn kubo() -> Option<kunai_server::kubo::Kubo> {
    std::env::var("KUNAI_TEST_KUBO").ok().map(|u| kunai_server::kubo::Kubo::new(&u, true))
}

/// Give a node every block an instance has: some other IPFS node that has
/// fetched the pins, and whose gateway a reader may use. (The instance's own
/// node holds no content.)
#[allow(dead_code)]
fn fetched_by(kubo: &str, cfg: &Config) {
    let db = kunai_server::db::Db::open(&format!("{}/kunai.db", cfg.data)).unwrap();
    let store = kunai_server::store::Store::open_for_tests(cfg).unwrap();
    let k = kunai_server::kubo::Kubo::new(kubo, true);
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        for cid in db.live_cids().unwrap() {
            let b = store.get_block(&cid).await.unwrap().unwrap();
            let codec = if cid.starts_with("bafk") { "raw" } else { "dag-cbor" };
            k.put_blocks(codec, &[(cid, &b[..])]).await.unwrap();
        }
    });
}

/// The operator's `/healthz`.
fn operator(cfg: &Config) -> String {
    format!("http://{}/healthz", cfg.operator_bind.as_ref().unwrap())
}

/// Wait until nothing is queued for Kubo (D122).
fn kubo_done(cfg: &Config) {
    let c = reqwest::blocking::Client::new();
    for _ in 0..1200 {
        let h: serde_json::Value = c.get(operator(cfg)).send().unwrap().json().unwrap();
        if h["kubo_queue"]["depth"] == 0 {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("still queued for Kubo after a minute");
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Runtime::new().unwrap()
}

/// A single-file draft with no title.
fn draft(t: &[u8]) -> Draft<'_> {
    Draft { text: t, meta: meta_for("text", None), findings: vec![] }
}

/// The latest version of a pin, for the seed that made it.
fn own(seed: &Seed, pin: &str) -> Reader {
    Reader::owner(seed, &PinId::parse(pin).unwrap(), Which::Latest).unwrap()
}

/// A new share link to a whole pin.
fn link(inst: &Instance, seed: &Seed, pin: &str) -> String {
    share::create(inst, seed, &PinId::parse(pin).unwrap(), &Ask::default()).unwrap().link
}

fn text(url: &str) -> (u16, String) {
    let r = http().get(url).send().unwrap();
    (r.status().as_u16(), r.text().unwrap())
}

fn code(url: &str) -> u16 {
    text(url).0
}

/// What it showed was denied: the link says so (session 9).
fn assert_removed(link: &str) {
    let (code, said) = text(link);
    assert!(code == 410 && said.contains("removed by the instance"), "{code} {said}");
}

fn assert_dead(link: &str) {
    assert_eq!(text(link), (404, DEAD.to_string()));
}

/// The link works, and has no such version (session 13).
fn assert_no_version(link: &str) {
    assert_eq!(text(link), (404, "version_not_found: this link has no version with that number\n".to_string()));
}

#[test]
fn end_to_end() {
    let logs = capture_logs();
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let c = http();

    // --- Publish, then read through a share link, with provenance headers ---
    let p = kunai_cli::publish_new(&inst, &seed, b"# Hello\n\nSome text.\n", meta_for("markdown", Some("Hello".into())), &[]).unwrap();
    assert_eq!((p.address.clone(), p.permanent.clone()), (format!("{}/p/{}", srv.base, p.pin), format!("{}/v/{}", srv.base, p.version)));
    // The pin's own addresses say that it is private and nothing else.
    for a in [p.address.clone(), format!("{}/raw", p.address), format!("{}/v/1/raw", p.address), p.permanent.clone(), format!("{}/raw", p.permanent)] {
        let r = c.get(&a).send().unwrap();
        assert_eq!((r.status().as_u16(), h(&r, "cache-control"), h(&r, "vary")), (403, "no-store", "Accept"), "{a}");
        assert!(["kunai-pin", "kunai-version", "kunai-content"].iter().all(|k| h(&r, k).is_empty()));
        assert_eq!(r.text().unwrap(), PRIVATE, "{a}");
    }
    let l = link(&inst, &seed, &p.pin);
    for u in [l.clone(), format!("{l}/raw"), format!("{l}/v/1/raw")] {
        let r = c.get(&u).send().unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(h(&r, "content-type"), "text/plain; charset=utf-8");
        assert_eq!(h(&r, "x-content-type-options"), "nosniff");
        assert_eq!(h(&r, "kunai-pin"), p.pin);
        assert_eq!(h(&r, "kunai-version"), p.version);
        assert_eq!(h(&r, "kunai-number"), "1; latest");
        assert_eq!(h(&r, "kunai-labels"), "");
        assert_eq!(h(&r, "referrer-policy"), "no-referrer");
        assert_eq!(h(&r, "vary"), "Accept");
        assert_eq!(h(&r, "cache-control"), "no-store", "decrypted text is never cacheable");
        assert_eq!(r.text().unwrap(), "# Hello\n\nSome text.\n");
    }
    // A browser gets a page.
    let r = c.get(&l).header("Accept", "text/html").send().unwrap();
    assert!(h(&r, "content-type").starts_with("text/html"));
    assert!(h(&r, "content-security-policy").contains("script-src 'self'"));
    assert_eq!(h(&r, "cache-control"), "no-store");
    // The CLI verifies everything itself, for the owner and through a link.
    let shared = kunai_cli::open(&inst, &links::parse(&l).unwrap()).unwrap();
    for r in [&own(&seed, &p.pin), &shared] {
        let g = kunai_cli::get(&inst, &srv.base, r).unwrap();
        assert_eq!((g.n, g.title.as_deref(), g.text.as_str()), (1, Some("Hello"), "# Hello\n\nSome text.\n"));
        assert_eq!((g.version, g.content), (p.version.clone(), p.content.clone()));
    }

    // --- New version, history, version links ---------------------------------
    let pin = PinId::parse(&p.pin).unwrap();
    let p2 = kunai_cli::update(&inst, &seed, &pin, b"# Hello\n\nSecond.\n", None, &[]).unwrap();
    assert_eq!(p2.n, 2);
    let r = c.get(format!("{l}/v/1/raw")).send().unwrap();
    assert_eq!((h(&r, "kunai-number"), h(&r, "cache-control")), ("1; latest=2", "no-store"));
    assert_eq!(r.text().unwrap(), "# Hello\n\nSome text.\n");
    let hist = kunai_cli::history(&inst, &own(&seed, &p.pin)).unwrap();
    assert_eq!(hist.iter().map(|e| e.n).collect::<Vec<_>>(), vec![2, 1]);
    assert_eq!(hist[0].title.as_deref(), Some("Hello"), "update keeps metadata");

    // --- Conflicts and idempotency -----------------------------------------------
    let (idx, state, _, _) = kunai_cli::owned_state(&inst, &seed, &pin).unwrap();
    let p3 = prepare_publish(&seed, idx, Some(&state), &draft(b"third"), kunai_cli::now()).unwrap();
    assert!(inst.publish(&p3).is_ok());
    assert!(inst.publish(&p3).is_ok(), "posting the same records twice is a no-op");
    let stale = prepare_publish(&seed, idx, Some(&state), &draft(b"other"), kunai_cli::now()).unwrap();
    match inst.publish(&stale) {
        Err(kunai_cli::PublishError::Conflict(v)) => assert_eq!(v["current"]["n"], 3),
        other => panic!("expected conflict, got {other:?}"),
    }
    let again = prepare_publish(&seed, idx, None, &draft(b"x"), kunai_cli::now()).unwrap();
    assert!(matches!(inst.publish(&again), Err(kunai_cli::PublishError::Conflict(_))), "n=1 on an existing pin");

    // --- Bad writes are rejected ----------------------------------------------------
    let post = |body: Vec<u8>| c.post(format!("{}/api/v1/publish", srv.base)).body(body).send().unwrap().status().as_u16();
    let fresh = Seed::generate();
    let good = prepare_publish(&fresh, 0, None, &draft(b"ok"), kunai_cli::now()).unwrap();
    let mut b = good.body.clone();
    b.content = Some(b"tampered".to_vec());
    assert_eq!(post(b.encode()), 400, "content that does not match its CID");
    let mut b = good.body.clone();
    *b.version.last_mut().unwrap() ^= 1;
    assert_eq!(post(b.encode()), 400, "a bad signature");
    let mut b = good.body.clone();
    b.ipns = kunai_core::ipns::IpnsRecord::sign(&fresh.pin_key(1), &good.head_cid, 1, kunai_cli::now() + 1000, 1).encode();
    assert_eq!(post(b.encode()), 400, "an IPNS record signed by another key");
    assert_eq!(post(b"not cbor".to_vec()), 400);
    let bin = prepare_publish(&fresh, 2, None, &draft(b"ok"), kunai_cli::now()).unwrap();
    let mut b = bin.body.clone();
    b.content = Some(vec![0xff, 0xfe, 0]);
    assert_eq!(post(b.encode()), 400);

    // --- What only a reader learns ------------------------------------------------------
    let secret = "fn secret() -> u32 { 42 }\n";
    let title = "Quarterly-secret-title";
    let q = kunai_cli::publish_new(&inst, &seed, secret.as_bytes(), meta_for("rust", Some(title.into())), &[]).unwrap();
    let qpin = PinId::parse(&q.pin).unwrap();
    assert_eq!(text(&q.address), (403, PRIVATE.into()), "no link, no text");
    let made = share::create(&inst, &seed, &qpin, &Ask::default()).unwrap();
    let ql = links::parse(&made.link).unwrap();
    assert_eq!(text(&made.link), (200, secret.into()));
    let r = c.get(&made.link).header("Accept", "text/html").send().unwrap();
    assert_eq!((r.status().as_u16(), h(&r, "cache-control")), (200, "no-store"));
    assert_dead(&format!("{}/s/{}", srv.base, Token::generate().text()));
    let old = kunai_cli::open(&inst, &ql).unwrap();
    assert_eq!(kunai_cli::get(&inst, &srv.base, &old).unwrap().text, secret);
    // Metadata never reaches the index.
    let info = inst.pin_info(&qpin).unwrap();
    let v = info["versions"][0].as_object().unwrap();
    assert!(!v.contains_key("title") && !v.contains_key("lang") && !info.to_string().contains(title), "{info}");
    // Nor do the stored blocks say it, and the link of one pin does not open another's.
    for cid in [&q.version, &q.content] {
        let b = inst.block(&kunai_core::cids::parse(cid).unwrap()).unwrap();
        assert!(!contains(&b, title.as_bytes()) && !contains(&b, b"secret()"));
    }
    let other = Reader { pin: qpin, ..shared.clone() };
    assert!(kunai_cli::get(&inst, &srv.base, &other).is_err(), "another pin's key");

    // A new version keeps the share link and the metadata.
    kunai_cli::update(&inst, &seed, &qpin, b"fn secret() -> u32 { 43 }\n", None, &[]).unwrap();
    assert_eq!(text(&made.link).1, "fn secret() -> u32 { 43 }\n");
    let g = kunai_cli::get(&inst, &srv.base, &old).unwrap();
    assert_eq!(g.text, "fn secret() -> u32 { 43 }\n");
    assert_eq!((g.title.as_deref(), g.lang.as_deref()), (Some(title), Some("rust")), "metadata decrypted and kept");

    // --- Turning a link off --------------------------------------------------------------
    let before = kunai_cli::history(&inst, &old).unwrap();
    share::revoke(&inst, &seed, &qpin, &kunai_core::cids::parse(&made.id).unwrap()).unwrap();
    assert_dead(&made.link);
    assert!(kunai_cli::open(&inst, &ql).is_err(), "the CLI cannot open it either");
    let new_link = link(&inst, &seed, &q.pin);
    assert_ne!(new_link, made.link);
    assert_eq!(text(&new_link).1, "fn secret() -> u32 { 43 }\n");
    let nl = links::parse(&new_link).unwrap();
    let after = kunai_cli::history(&inst, &kunai_cli::open(&inst, &nl).unwrap()).unwrap();
    assert_eq!(before.len(), 2);
    for (a, b) in before.iter().zip(&after) {
        assert_eq!((&a.version, &a.content), (&b.version, &b.content), "version and content CIDs unchanged");
    }
    assert_eq!(text(&format!("{new_link}/v/1/raw")).1, secret);
    kunai_cli::update(&inst, &seed, &qpin, b"after revoke\n", None, &[]).unwrap();
    assert_eq!(text(&new_link).1, "after revoke\n");
    assert_dead(&made.link);

    // --- Kubo: pinned, IPNS resolves, verifiable with no kunai server ---------------
    if let Some(k) = kubo() {
        kubo_done(&srv.cfg);
        let rt = rt();
        assert!(rt.block_on(k.is_pinned(&p3.version_cid.to_string())).unwrap());
        assert!(!rt.block_on(k.has_block(&p2.version)), "only what a branch points at is announced");
        assert!(!rt.block_on(k.has_block(&q.content)), "Kubo holds no content");
        if let Ok(gw) = std::env::var("KUNAI_TEST_GATEWAY") {
            fetched_by(&std::env::var("KUNAI_TEST_KUBO").unwrap(), &srv.cfg);
            let g = Gateway::new(&gw);
            // The owner needs no kunai server; a link's holder asks it for the grant only.
            assert_eq!(kunai_cli::get(&g, &srv.base, &own(&seed, &q.pin)).unwrap().text, "after revoke\n");
            let r = kunai_cli::open::open_with(&inst, &nl, &g).unwrap();
            assert_eq!(kunai_cli::get(&g, &srv.base, &r).unwrap().text, "after revoke\n");
            assert!(kunai_cli::open::open_with(&inst, &ql, &g).is_err());
            assert_eq!(kunai_cli::get(&g, &srv.base, &own(&seed, &p.pin)).unwrap().n, 3);
        }
    }

    // --- Unpin -----------------------------------------------------------------------
    let r = kunai_cli::unpin(&inst, &seed, &pin, Some(1)).unwrap();
    assert_eq!(r["removed"], p.version);
    assert_no_version(&format!("{l}/v/1/raw"));
    assert_eq!(code(&format!("{}/api/v1/car/{}", srv.base, p.version)), 410);
    assert_eq!(code(&format!("{}/ipfs/{}", srv.base, p.content)), 404);
    assert_eq!(code(&format!("{}/ipfs/{}", srv.base, p.version)), 200, "the version record stays");
    let hist = kunai_cli::history(&inst, &own(&seed, &p.pin)).unwrap();
    assert_eq!(hist.iter().map(|e| (e.n, e.available)).collect::<Vec<_>>(), vec![(3, true), (2, true), (1, false)]);
    if let Some(k) = kubo() {
        kubo_done(&srv.cfg);
        assert!(rt().block_on(k.is_pinned(&p3.version_cid.to_string())).unwrap(), "the branch still points at it");
    }
    // A stale unpin command is refused.
    let idx = kunai_cli::index_of(&seed, &pin).unwrap();
    let old = kunai_core::build::prepare_unpin(&seed, idx, &srv.base, None, kunai_cli::now() - 600).unwrap().encode();
    assert!(inst.unpin(old).is_err());
    // Someone else's key cannot unpin.
    let forged = kunai_core::build::prepare_unpin(&Seed::generate(), idx, &srv.base, None, kunai_cli::now()).unwrap();
    assert!(inst.unpin(forged.encode()).is_err());
    assert_eq!(text(&l), (200, "third".into()), "neither did anything");
    kunai_cli::unpin(&inst, &seed, &pin, None).unwrap();
    assert_dead(&l);
    assert_eq!(code(&format!("{}/api/v1/car/{}", srv.base, p2.version)), 410);
    assert_eq!(code(&format!("{}/api/v1/ipns/{}", srv.base, p.pin)), 404);
    assert_eq!(code(&format!("{}/ipfs/{}", srv.base, p2.version)), 404);
    assert_eq!(inst.pin_info(&pin).unwrap()["removed"], true);
    assert_eq!(text(&p.address), (403, PRIVATE.into()), "the same as before it was removed");
    assert!(share::create(&inst, &seed, &pin, &Ask::default()).is_err());

    // --- Denylist ----------------------------------------------------------------------
    let d = kunai_cli::publish_new(&inst, &seed, b"to be denied", meta_for("text", None), &[]).unwrap();
    let dl = link(&inst, &seed, &d.pin);
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &d.pin, "test")).unwrap();
    assert_removed(&dl);
    assert_eq!(code(&format!("{}/api/v1/pins/{}", srv.base, d.pin)), 451);
    let dpin = PinId::parse(&d.pin).unwrap();
    assert!(kunai_cli::update(&inst, &seed, &dpin, b"again", None, &[]).is_err(), "denied pins cannot be re-published");
    let e = kunai_cli::publish_new(&inst, &seed, b"denied by content", meta_for("text", None), &[]).unwrap();
    let el = link(&inst, &seed, &e.pin);
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &e.content, "test")).unwrap();
    assert_eq!(code(&el), 451);
    assert_eq!(code(&format!("{}/ipfs/{}", srv.base, e.content)), 451);

    // --- Secrets never stored or logged ---------------------------------------------------
    let qidx = kunai_cli::index_of(&seed, &qpin).unwrap();
    let mut secrets: Vec<Vec<u8>> = vec![seed.as_bytes().to_vec(), seed.to_text().into_bytes(), b64url(seed.as_bytes()).into_bytes()];
    let root = seed.root_key(qidx, 0);
    for k in [*root.secret(), root.seal_key(), root.meta_key(), seed.owner_key(qidx)] {
        secrets.extend([k.to_vec(), b64url(&k).into_bytes()]);
    }
    for l in [&l, &made.link, &new_link, &dl, &el] {
        let t = Token::parse(l.rsplit('/').next().unwrap()).unwrap();
        secrets.extend([t.text().into_bytes(), from_b64url(&t.text()).unwrap(), t.wrap().to_vec(), b64url(&t.wrap()).into_bytes()]);
    }
    secrets.push(kunai_core::keys::hkdf32(seed.as_bytes(), &kunai_core::keys::info_pin(qidx)).to_vec());
    secrets.extend([secret.as_bytes().to_vec(), title.as_bytes().to_vec()]);
    let log = logs.lock().unwrap().clone();
    assert!(!log.is_empty());
    let mut files = vec![];
    for e in walk(std::path::Path::new(&srv.cfg.data)) {
        files.push(std::fs::read(&e).unwrap());
    }
    for s in &secrets {
        assert!(!contains(&log, s), "a secret reached the logs");
        for f in &files {
            assert!(!contains(f, s), "a secret reached the database or the block store");
        }
    }
    let log = String::from_utf8_lossy(&log);
    for route in ["GET /p/{*rest} 403", "GET /s/{*rest} 200", "POST /api/v1/publish 201"] {
        assert!(log.contains(route), "requests are logged under their route's pattern: {route}");
    }
    assert!(!log.contains(&format!("/p/{}", p.pin)) && !log.contains(&format!("/pins/{}", p.pin)), "never under their path");
}

fn walk(p: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = vec![];
    for e in std::fs::read_dir(p).unwrap() {
        let e = e.unwrap().path();
        if e.is_dir() { out.extend(walk(&e)) } else { out.push(e) }
    }
    out
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn rate_limits() {
    let srv = start(|c| {
        c.rate_ip_burst = 3.0;
        c.rate_ip_per_min = 0.0001;
    });
    let c = http();
    let seed = Seed::generate();
    let mut codes = vec![];
    for i in 0..5 {
        let p = prepare_publish(&seed, i, None, &draft(b"x"), kunai_cli::now()).unwrap();
        codes.push(c.post(format!("{}/api/v1/publish", srv.base)).body(p.body.encode()).send().unwrap().status().as_u16());
    }
    assert_eq!(codes, vec![201, 201, 201, 429, 429]);
}

#[test]
fn reindex_rebuilds_the_index() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let mk = |i: u64, prev: Option<&kunai_core::verify::PinState>, t: &'static [u8]| {
        prepare_publish(&seed, i, prev, &Draft { text: t, meta: meta_for("markdown", Some("T".into())), findings: vec![] }, kunai_cli::now()).unwrap()
    };
    let a = mk(0, None, b"a1");
    inst.publish(&a).unwrap();
    let st = fetch::latest(&inst, &a.pin, kunai_cli::now()).unwrap().0;
    inst.publish(&mk(0, Some(&st), b"a2")).unwrap();
    // Version 3 repeats version 1's text, then version 1 is unpinned: its
    // content block is still in the store (version 3 uses it), so only the
    // tombstone tells reindex that version 1 was removed.
    let st = fetch::latest(&inst, &a.pin, kunai_cli::now()).unwrap().0;
    let a3 = mk(0, Some(&st), b"a1");
    assert_eq!(a.content_cid, a3.content_cid, "the same text in one pin is the same block");
    inst.publish(&a3).unwrap();
    kunai_cli::unpin(&inst, &seed, &a.pin, Some(1)).unwrap();
    let b = mk(1, None, b"b1");
    inst.publish(&b).unwrap();
    let (la, lb) = (link(&inst, &seed, &a.pin.to_string()), link(&inst, &seed, &b.pin.to_string()));
    let refs = || {
        let db = kunai_server::db::Db::open(&format!("{}/kunai.db", srv.cfg.data)).unwrap();
        let c = db.conn();
        let mut st = c.prepare("SELECT pin, cid, count, data, size FROM held ORDER BY pin, cid").unwrap();
        st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, bool>(3)?, r.get::<_, Option<i64>>(4)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    let refs_before = refs();
    let before_a = inst.pin_info(&a.pin).unwrap();
    let before_b = inst.pin_info(&b.pin).unwrap();
    // Wipe the index tables and rebuild them from the block store.
    {
        let db = kunai_server::db::Db::open(&format!("{}/kunai.db", srv.cfg.data)).unwrap();
        db.conn().execute_batch("DELETE FROM versions; DELETE FROM held; DELETE FROM usage; DELETE FROM pins;").unwrap();
    }
    assert_eq!(code(&format!("{}/api/v1/pins/{}", srv.base, a.pin)), 404);
    assert_dead(&la);
    rt().block_on(kunai_server::admin::reindex(srv.cfg.clone())).unwrap();
    let after_a = inst.pin_info(&a.pin).unwrap();
    let after_b = inst.pin_info(&b.pin).unwrap();
    for k in ["head", "version", "latest", "seq", "versions"] {
        assert!(!before_a[k].is_null(), "{k}");
        assert_eq!(before_a[k], after_a[k], "{k}");
        assert_eq!(before_b[k], after_b[k], "{k}");
    }
    assert_eq!(refs_before, refs(), "references rebuilt");
    assert_eq!(after_a["versions"][2]["removed"], true, "version 1 stays removed");
    // The links, which only the index holds, open the rebuilt pins.
    assert_eq!(text(&format!("{la}/v/3/raw")).1, "a1");
    assert_no_version(&format!("{la}/v/1"));
    assert_eq!(text(&lb).1, "b1");
}

#[test]
fn keychain_endpoints() {
    use kunai_core::keychain::{KeychainKeys, KeychainPut, open, seal, sign_get};
    let srv = start(|_| {});
    let c = http();
    let now = kunai_cli::now();
    let prf = [42u8; 32];
    let keys = KeychainKeys::from_prf(&prf).unwrap();
    let cred = b"credential-123".to_vec();
    let seed = Seed::generate();
    let put = |p: &KeychainPut| c.put(format!("{}/api/v1/keychain", srv.base)).header("Accept", "application/json").body(p.encode()).send().unwrap();
    let get = |k: &KeychainKeys, ts: u64| {
        c.get(format!("{}/api/v1/keychain", srv.base))
            .header("Kunai-Credential", b64url(&cred))
            .header("Kunai-Time", ts.to_string())
            .header("Kunai-Signature", b64url(&sign_get(k, &cred, ts)))
            .send()
            .unwrap()
    };
    assert_eq!(get(&keys, now).status(), 401);
    let r = put(&KeychainPut::new(&keys, &cred, seal(&keys, &cred, seed.as_bytes()), 0, now));
    assert_eq!(r.status(), 201);
    // Read it back and unwrap the seed, as a second device would.
    let r = get(&keys, now);
    assert_eq!((r.status().as_u16(), h(&r, "cache-control")), (200, "no-store"));
    let v: serde_json::Value = r.json().unwrap();
    let data = kunai_core::util::from_b64url(v["data"].as_str().unwrap()).unwrap();
    let kc = open(&keys, &cred, &data).unwrap();
    assert_eq!((kc.seed.as_slice(), kc.schema), (seed.as_bytes().as_slice(), 3));
    // Another passkey can neither read nor replace it.
    let other = KeychainKeys::from_prf(&[7u8; 32]).unwrap();
    assert_eq!(get(&other, now).status(), 401);
    assert_eq!(put(&KeychainPut::new(&other, &cred, seal(&other, &cred, &[0; 32]), 1, now)).status(), 401);
    assert_eq!(put(&KeychainPut::new(&other, &cred, seal(&other, &cred, &[0; 32]), 0, now)).status(), 401);
    // A stale signature is refused.
    assert_eq!(get(&keys, now - 1000).status(), 401);
    // Compare-and-swap: writing from an old version conflicts.
    assert_eq!(put(&KeychainPut::new(&keys, &cred, seal(&keys, &cred, seed.as_bytes()), 1, now)).status(), 200);
    let r = put(&KeychainPut::new(&keys, &cred, seal(&keys, &cred, seed.as_bytes()), 1, now));
    assert_eq!(r.status(), 409);
    let v: serde_json::Value = r.json().unwrap();
    assert_eq!(v["current"]["version"], 2);
}

/// Milestone 5, server side: the pin page and the static assets.
#[test]
fn pin_pages() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let c = http();
    let seed = Seed::generate();
    let page = |url: &str| c.get(url).header("Accept", "text/html").send().unwrap();
    let csp = kunai_server::headers::csp();
    assert!(!csp.contains("'unsafe-inline'") && !csp.contains("'unsafe-eval'"), "{csp}");

    // A Markdown pin with hostile HTML in it, through a share link.
    let md = "# Hello\n\nSome *text*. <script>alert(1)</script> <img src=x onerror=alert(2)>\n\n[js](javascript:alert(3))\n\n```rust\nfn main() {}\n```\n";
    let d = Draft { text: md.as_bytes(), meta: meta_for("markdown", Some("Demo <b>title</b>".into())), findings: vec![] };
    let p1 = prepare_publish(&seed, 0, None, &d, kunai_cli::now()).unwrap();
    inst.publish(&p1).unwrap();
    let pin = p1.pin.to_string();
    let latest = link(&inst, &seed, &pin);
    let path = latest.strip_prefix(&srv.base).unwrap().to_string();
    let r = page(&latest);
    assert_eq!(r.status(), 200);
    assert_eq!(h(&r, "content-type"), "text/html; charset=utf-8");
    assert_eq!((h(&r, "cache-control"), h(&r, "vary")), ("no-store", "Accept"));
    assert_eq!(h(&r, "content-security-policy"), csp);
    assert_eq!(h(&r, "referrer-policy"), "no-referrer");
    let html = r.text().unwrap();
    assert!(html.contains("<h1>Hello</h1>") && html.contains("<em>text</em>"), "markdown rendered");
    assert!(html.contains(r#"<span class="hl-k">fn</span>"#), "code highlighted on the server");
    for bad in ["<script>alert", "onerror", "javascript:", "<img", "<b>title"] {
        assert!(!html.contains(bad), "{bad} reached the page");
    }
    assert!(html.contains("Demo &lt;b&gt;title&lt;/b&gt;"), "title escaped");
    // The import map is the one block that is in the page, and exactly once.
    let map = format!(r#"<script type="importmap">{}</script>"#, kunai_server::assets::import_map());
    assert_eq!(html.matches(&map).count(), 1);
    let html = html.replace(&map, "");
    assert!(!html.contains("<script>") && html.matches("<script").count() == html.matches(r#"src="/static/"#).count(), "only kunai's own scripts, by address");
    // The way back to the latest version: there on an old one, else hidden.
    let newer = |hidden: &str| format!(r#"id="newer" href="{path}"{hidden}>"#);
    assert!(html.contains(&newer(" hidden")), "latest has no newer-version note");
    // Raw is still the exact bytes, as plain text.
    let raw = c.get(&latest).send().unwrap();
    assert_eq!((h(&raw, "content-type"), h(&raw, "x-content-type-options")), ("text/plain; charset=utf-8", "nosniff"));
    assert_eq!(raw.text().unwrap(), md);

    // Version 2: the old version's page points at the latest.
    let (_, state, _, _) = kunai_cli::owned_state(&inst, &seed, &p1.pin).unwrap();
    let d2 = Draft { text: b"# Hello again\n", meta: meta_for("markdown", Some("Demo".into())), findings: vec![] };
    let p2 = prepare_publish(&seed, 0, Some(&state), &d2, kunai_cli::now()).unwrap();
    inst.publish(&p2).unwrap();
    let old = page(&format!("{latest}/v/1")).text().unwrap();
    assert!(old.contains("<h1>Hello</h1>") && old.contains(&newer("")), "old version links to latest");
    assert!(old.contains(r#"data-n="1""#));
    let new = page(&latest).text().unwrap();
    assert!(new.contains(&newer(" hidden")) && new.contains(r#"data-n="2""#) && new.contains("Hello again"));
    let (i2, i1) = (new.find(r#"<li data-n="2""#).unwrap(), new.find(&format!(r#"href="{path}/v/1""#)).unwrap());
    assert!(i2 < i1, "history lists both, newest first");
    // A link that names version 1 shows it with no way to another.
    let ask = Ask { version: Some(1), ..Default::default() };
    let fixed = page(&share::create(&inst, &seed, &p1.pin, &ask).unwrap().link).text().unwrap();
    assert!(fixed.contains("<h1>Hello</h1>") && !fixed.contains("Hello again") && !fixed.contains(r#"<li data-n="2""#), "a link to one version");

    // Without a link nothing is readable: one fixed page, whatever the pin
    // and whether or not there is one. No page has a key in it.
    let secret = "# Launch plan\n\nShip on Tuesday.\n";
    let d = Draft { text: secret.as_bytes(), meta: meta_for("markdown", Some("Secret title".into())), findings: vec![] };
    let q = prepare_publish(&seed, 1, None, &d, kunai_cli::now()).unwrap();
    inst.publish(&q).unwrap();
    let r = page(&format!("{}/p/{}", srv.base, q.pin));
    assert_eq!((r.status().as_u16(), h(&r, "cache-control"), h(&r, "vary")), (403, "no-store", "Accept"));
    let locked = r.text().unwrap();
    assert!(locked.contains(r#"id="private-pin""#));
    for leak in ["Launch plan", "Tuesday", "Secret title", &q.pin.to_string(), &q.version_cid.to_string()] {
        assert!(!locked.contains(leak), "{leak} visible without a link");
    }
    let nobody = Seed::generate().pin_key(0).pin_id();
    for a in [format!("/p/{nobody}"), format!("/p/{}/v/1", q.pin), format!("/v/{}", q.version_cid), "/p/x".into()] {
        let r = page(&format!("{}{a}", srv.base));
        assert_eq!((r.status().as_u16(), r.text().unwrap()), (403, locked.clone()), "{a}");
    }
    let ql = link(&inst, &seed, &q.pin.to_string());
    let r = page(&format!("{ql}?x=1"));
    assert_eq!((r.status().as_u16(), h(&r, "cache-control")), (200, "no-store"));
    let open = r.text().unwrap();
    assert!(open.contains("<h1>Launch plan</h1>") && open.contains("Secret title"));
    let token = Token::parse(ql.rsplit('/').next().unwrap()).unwrap();
    for key in [*seed.root_key(1, 0).secret(), token.wrap()] {
        assert!(!open.contains(&b64url(&key)), "a key is not written into the page");
    }
    let r = page(&format!("{}/s/{}", srv.base, Token::generate().text()));
    assert_eq!((r.status().as_u16(), h(&r, "cache-control")), (404, "no-store"));
    let logs = String::from_utf8_lossy(&capture_logs().lock().unwrap()).to_string();
    assert!(logs.contains("GET /s/{*rest}?… 200"), "requests are logged without their query");
    assert!(!logs.contains(&token.text()), "a link's token reached the logs");

    // Assets: one build directory, immutable; other builds and the
    // unversioned path are served uncached; unknown files 404.
    let build = kunai_server::assets::build_id();
    assert!(new.contains(&format!("/static/{build}/app.js")));
    let r = c.get(format!("{}/static/{build}/app.js", srv.base)).send().unwrap();
    assert_eq!(
        (r.status().as_u16(), h(&r, "cache-control"), h(&r, "content-type")),
        (200, "public, max-age=31536000, immutable", "text/javascript; charset=utf-8")
    );
    let r = c.get(format!("{}/static/0000000000000000/app.js", srv.base)).send().unwrap();
    assert_eq!((r.status().as_u16(), h(&r, "cache-control")), (200, "no-cache"));
    let r = c.get(format!("{}/static/{build}/kunai_render_wasm_bg.wasm", srv.base)).send().unwrap();
    assert_eq!((r.status().as_u16(), h(&r, "content-type")), (200, "application/wasm"));
    let css = c.get(format!("{}/static/{build}/style.css", srv.base)).send().unwrap().text().unwrap();
    assert!(css.contains(".hl-") && !css.contains("http"), "styles come from here and ask for nothing elsewhere");
    assert_eq!(c.get(format!("{}/static/{build}/../Cargo.toml", srv.base)).send().unwrap().status(), 404);
    assert_eq!(c.get(format!("{}/static/{build}/nope.js", srv.base)).send().unwrap().status(), 404);
    // Editor and "your pins" pages load the same build.
    for p in ["/", "/me", "/pins", "/signin", "/plans", "/welcome", "/cli", "/about"] {
        let r = page(&format!("{}{p}", srv.base));
        assert_eq!(r.status(), 200);
        assert!(r.text().unwrap().contains(&format!("/static/{build}/app.js")));
    }
}

// --- Milestone 7: hardening ----------------------------------------------------------------

fn garbage_publish(c: &Client, base: &str, ip: Option<&str>) -> u16 {
    let mut r = c.post(format!("{base}/api/v1/publish")).body(vec![0xa1u8; 1000]);
    if let Some(ip) = ip {
        r = r.header("x-real-ip", ip);
    }
    r.send().unwrap().status().as_u16()
}

/// Text that takes about `n` bytes when stored: budgets count what is sent,
/// and 64 symbols in no order compress to three quarters.
fn dense(n: usize, tag: u8) -> Vec<u8> {
    let mut x = u64::from(tag) + 88_172_645_463_325_252;
    let mut step = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        b'!' + (x >> 58) as u8
    };
    (0..n / 3 * 4).map(|_| step()).collect()
}

/// Every 429 says when to come back, and coming back then works.
#[test]
fn a_429_carries_retry_after() {
    let c = http();
    let after = |r: reqwest::blocking::Response| -> u64 {
        assert_eq!(r.status(), 429);
        let h = r.headers().get("retry-after").expect("a 429 without Retry-After").to_str().unwrap().parse().unwrap();
        assert_eq!(r.headers()["cache-control"], "no-store");
        h
    };
    // Per address, writes: one token every 3 seconds.
    let srv = start(|c| {
        c.rate_ip_burst = 1.0;
        c.rate_ip_per_min = 20.0;
    });
    let post = |path: &str| c.post(format!("{}{path}", srv.base)).body(vec![0xa1u8; 10]).send().unwrap();
    assert_eq!(post("/api/v1/publish").status(), 400);
    for path in ["publish", "unpin", "have", "stage", "usage", "claim", "grants", "grants/revoke"] {
        let s = after(post(&format!("/api/v1/{path}")));
        assert!((1..=3).contains(&s), "{path}: {s}");
    }
    assert!((1..=3).contains(&after(c.get(format!("{}/api/v1/keychain", srv.base)).send().unwrap())));
    assert!((1..=3).contains(&after(c.put(format!("{}/api/v1/keychain", srv.base)).body(vec![1u8]).send().unwrap())));
    let s = after(post("/api/v1/publish"));
    std::thread::sleep(std::time::Duration::from_secs(s));
    assert_eq!(post("/api/v1/publish").status(), 400, "after the stated wait the request is let in");

    // Per pin, bytes per address, bytes per pin.
    let seed = Seed::generate();
    let prep = |i: u64, n: usize| prepare_publish(&seed, i, None, &draft(&dense(n, 0)), kunai_cli::now()).unwrap();
    let publish = |srv: &Server, p: &kunai_core::build::Prepared| c.post(format!("{}/api/v1/publish", srv.base)).body(p.body.encode()).send().unwrap();
    let srv = start(|c| {
        c.rate_pin_burst = 1.0;
        c.rate_pin_per_min = 1.0;
    });
    assert_eq!(publish(&srv, &prep(0, 1)).status(), 201);
    assert!((55..=60).contains(&after(publish(&srv, &prep(0, 1)))));
    let srv = start(|c| {
        c.rate_ip_bytes_burst = 50_000.0;
        c.rate_ip_bytes_per_min = 6_000.0;
    });
    assert_eq!(publish(&srv, &prep(0, 40_000)).status(), 201);
    let s = after(publish(&srv, &prep(1, 40_000)));
    assert!((280..=400).contains(&s), "{s}");
    let srv = start(|c| {
        c.rate_pin_bytes_burst = 50_000.0;
        c.rate_pin_bytes_per_min = 6_000.0;
    });
    assert_eq!(publish(&srv, &prep(0, 40_000)).status(), 201);
    let s = after(publish(&srv, &prep(0, 40_000)));
    assert!((280..=400).contains(&s), "{s}");
}

/// The CLI waits when the instance asks it to, and says so when the wait
/// would be longer than it may wait.
#[test]
fn the_cli_waits_out_a_429() {
    let srv = start(|c| {
        c.rate_ip_burst = 2.0;
        c.rate_ip_per_min = 60.0;
    });
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    for i in 0..4 {
        kunai_cli::publish_new(&inst, &seed, format!("{i}\n").as_bytes(), meta_for("text", None), &[]).unwrap();
    }
    let srv = start(|c| {
        c.rate_ip_burst = 1.0;
        c.rate_ip_per_min = 0.001;
    });
    let inst = Instance::new(&srv.base);
    kunai_cli::publish_new(&inst, &seed, b"a\n", meta_for("text", None), &[]).unwrap();
    let t = std::time::Instant::now();
    let e = kunai_cli::publish_new(&inst, &seed, b"b\n", meta_for("text", None), &[]).unwrap_err().to_string();
    assert!(e.contains("429") && e.contains("KUNAI_WAIT"), "{e}");
    assert!(t.elapsed().as_secs() < 5, "refused at once, not after a wait that cannot help");
}

#[test]
fn invalid_writes_cost_a_token() {
    let srv = start(|c| {
        c.rate_ip_burst = 3.0;
        c.rate_ip_per_min = 0.0001;
    });
    let c = http();
    let codes: Vec<u16> = (0..4).map(|_| garbage_publish(&c, &srv.base, None)).collect();
    assert_eq!(codes, vec![400, 400, 400, 429], "garbage must be limited before it is parsed");
    for path in ["unpin", "grants", "grants/revoke"] {
        assert_eq!(c.post(format!("{}/api/v1/{path}", srv.base)).body(vec![1u8; 10]).send().unwrap().status(), 429, "{path}");
    }
}

#[test]
fn client_address_from_a_trusted_header_and_ipv6_by_64() {
    assert_eq!(kunai_server::api::bucket_key("2001:db8:1:2:aaaa::1".parse().unwrap()), "2001:db8:1:2::/64");
    assert_eq!(kunai_server::api::bucket_key("::ffff:192.0.2.7".parse().unwrap()), "192.0.2.7");
    assert_eq!(kunai_server::api::bucket_key("192.0.2.7".parse().unwrap()), "192.0.2.7");
    let srv = start(|c| {
        c.rate_ip_burst = 2.0;
        c.rate_ip_per_min = 0.0001;
        c.trusted_proxies = Some("127.0.0.1".into());
        c.client_ip_header = Some("x-real-ip".into());
    });
    let c = http();
    // Three addresses in one /64 share a bucket of two.
    let same: Vec<u16> = ["2001:db8::1", "2001:db8::2", "2001:db8::3"].iter().map(|ip| garbage_publish(&c, &srv.base, Some(ip))).collect();
    assert_eq!(same, vec![400, 400, 429]);
    // Another /64 and an IPv4 client have their own.
    assert_eq!(garbage_publish(&c, &srv.base, Some("2001:db8:0:1::1")), 400);
    assert_eq!(garbage_publish(&c, &srv.base, Some("192.0.2.1")), 400);
    // Without the header option, the header is ignored: everyone here is 127.0.0.1.
    let srv = start(|c| {
        c.rate_ip_burst = 2.0;
        c.rate_ip_per_min = 0.0001;
    });
    let codes: Vec<u16> = ["192.0.2.1", "192.0.2.2", "192.0.2.3"].iter().map(|ip| garbage_publish(&c, &srv.base, Some(ip))).collect();
    assert_eq!(codes, vec![400, 400, 429]);
}

/// A share link's token pasted into another address as a query, or any
/// other query string, makes the answer uncacheable.
#[test]
fn keys_on_any_route_are_never_cached() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let p = kunai_cli::publish_new(&inst, &Seed::generate(), b"text\n", meta_for("text", None), &[]).unwrap();
    let c = http();
    let key = Token::generate().text();
    let page = c.get(&srv.base).send().unwrap().text().unwrap();
    let app = page.split('"').find(|s| s.starts_with("/static/") && s.ends_with("/app.js")).unwrap().to_string();
    for (path, cached) in [
        (format!("/ipfs/{}", p.content), "public, max-age=31536000, immutable"),
        (format!("/api/v1/pins/{}", p.pin), "public, max-age=5"),
        (format!("/api/v1/ipns/{}", p.pin), "public, max-age=5"),
        (app.clone(), "public, max-age=31536000, immutable"),
    ] {
        let r = c.get(format!("{}{path}", srv.base)).send().unwrap();
        assert_eq!(h(&r, "cache-control"), cached, "{path} without a query");
        for q in [format!("?k={key}"), format!("?x=1&s={key}"), "?k".to_string(), "?bk=1".to_string()] {
            let r = c.get(format!("{}{path}{q}", srv.base)).send().unwrap();
            assert_eq!(h(&r, "cache-control"), "no-store", "{path}{q}");
        }
    }
}

#[test]
fn slow_clients_are_cut_off() {
    use std::io::Read;
    use std::time::{Duration, Instant};
    let srv = start(|c| {
        c.header_timeout_secs = 1;
        c.request_timeout_secs = 2;
    });
    let addr = srv.base.trim_start_matches("http://").to_string();
    // Slowloris: headers that never end.
    let mut s = std::net::TcpStream::connect(&addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(b"GET /healthz HTTP/1.1\r\nHost: x\r\nX-Slow: ").unwrap();
    let t = Instant::now();
    let mut buf = Vec::new();
    let _ = s.read_to_end(&mut buf);
    assert!(t.elapsed() < Duration::from_secs(5), "header timeout not applied: {:?}", t.elapsed());
    // A body that never arrives: the request times out with 408.
    let mut s = std::net::TcpStream::connect(&addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(b"POST /api/v1/publish HTTP/1.1\r\nHost: x\r\nContent-Length: 100000\r\n\r\npartial").unwrap();
    let t = Instant::now();
    let mut buf = [0u8; 4096];
    let n = s.read(&mut buf).unwrap();
    assert!(String::from_utf8_lossy(&buf[..n]).contains("kunai-error: timeout"), "{}", String::from_utf8_lossy(&buf[..n]));
    assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 408"), "{}", String::from_utf8_lossy(&buf[..n]));
    assert!(t.elapsed() < Duration::from_secs(5));
}

#[test]
fn connections_over_the_cap_are_refused() {
    use std::io::Read;
    use std::time::Duration;
    let srv = start(|c| c.max_connections = 2);
    let addr = srv.base.trim_start_matches("http://").to_string();
    // start() made one request already; its keep-alive connection is gone with its client.
    std::thread::sleep(Duration::from_millis(200));
    let _a = std::net::TcpStream::connect(&addr).unwrap();
    let _b = std::net::TcpStream::connect(&addr).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let mut c = std::net::TcpStream::connect(&addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let _ = c.write_all(b"GET /healthz HTTP/1.1\r\nHost: x\r\n\r\n");
    let mut buf = [0u8; 16];
    // Closed by the server at once: end of stream or a reset, not a timeout.
    match c.read(&mut buf) {
        Ok(0) => {}
        Err(e) if matches!(e.kind(), std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted) => {}
        other => panic!("third connection was not refused: {other:?}"),
    }
    drop((_a, _b));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(http().get(format!("{}/healthz", srv.base)).send().unwrap().status(), 200);
}

/// A fake Cloudflare API that records every purge request.
fn fake_cloudflare() -> (String, Arc<Mutex<Vec<String>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let s2 = seen.clone();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async move {
            let app = axum::Router::new().route(
                "/client/v4/zones/{zone}/purge_cache",
                axum::routing::post(
                    move |axum::extract::Path(zone): axum::extract::Path<String>, headers: axum::http::HeaderMap, body: axum::Json<serde_json::Value>| {
                        let s2 = s2.clone();
                        async move {
                            assert_eq!(zone, "zone1");
                            assert_eq!(headers.get("authorization").unwrap(), "Bearer tok");
                            for f in body["files"].as_array().unwrap() {
                                s2.lock().unwrap().push(f.as_str().unwrap().to_string());
                            }
                            axum::Json(serde_json::json!({ "success": true }))
                        }
                    },
                ),
            );
            axum::serve(tokio::net::TcpListener::from_std(l).unwrap(), app).await.unwrap();
        });
    });
    (url, seen)
}

fn wait_for(seen: &Arc<Mutex<Vec<String>>>, want: &[String]) -> Vec<String> {
    for _ in 0..100 {
        let got = seen.lock().unwrap().clone();
        if want.iter().all(|w| got.contains(w)) {
            return got;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let got = seen.lock().unwrap().clone();
    panic!("missing purges: {:?}\ngot: {got:?}", want.iter().filter(|w| !got.contains(w)).collect::<Vec<_>>());
}

#[test]
fn cloudflare_purges_cover_every_cached_url() {
    let (cf, seen) = fake_cloudflare();
    let srv = start(|c| {
        c.cf_zone = Some("zone1".into());
        c.cf_token = Some("tok".into());
        c.cf_api = cf.clone();
    });
    let b = &srv.base;
    let inst = Instance::new(b);
    let seed = Seed::generate();
    let p1 = kunai_cli::publish_new(&inst, &seed, b"one\n", meta_for("text", None), &[]).unwrap();
    let pin = PinId::parse(&p1.pin).unwrap();
    let head1 = inst.pin_info(&pin).unwrap()["head"].as_str().unwrap().to_string();
    let p2 = kunai_cli::update(&inst, &seed, &pin, b"two\n", None, &[]).unwrap();
    let head2 = inst.pin_info(&pin).unwrap()["head"].as_str().unwrap().to_string();
    let latest = |pin: &str| {
        ["api/v1/pins/", "api/v1/ipns/", "ipns/"]
            .iter()
            .map(|p| format!("{b}/{p}{pin}"))
            .chain([format!("{b}/ipns/{pin}?format=ipns-record")])
            .collect::<Vec<_>>()
    };
    let block = |cid: &str| format!("{b}/ipfs/{cid}?format=raw");
    // What is purged is what can be cached: nothing else is served as public.
    for u in latest(&p1.pin).into_iter().chain([&p1.version, &p1.content, &p2.version, &p2.content, &head2].map(|c| block(c))) {
        assert!(h(&http().get(&u).send().unwrap(), "cache-control").starts_with("public"), "{u}");
    }
    let mut want = latest(&p1.pin);
    want.push(block(&head1));
    wait_for(&seen, &want);
    // Unpinning version 1: every URL that served its bytes.
    seen.lock().unwrap().clear();
    kunai_cli::unpin(&inst, &seed, &pin, Some(1)).unwrap();
    want = latest(&p1.pin);
    want.extend([block(&p1.version), block(&p1.content)]);
    wait_for(&seen, &want);
    // Denying (an operator command, which must not exit before the purge is sent).
    seen.lock().unwrap().clear();
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &p2.version, "test")).unwrap();
    let got = seen.lock().unwrap().clone();
    want = latest(&p1.pin);
    want.extend([block(&p2.version), block(&p2.content)]);
    for w in &want {
        assert!(got.contains(w), "deny did not purge {w}: {got:?}");
    }
    // Whole pin.
    seen.lock().unwrap().clear();
    kunai_cli::unpin(&inst, &seed, &pin, None).unwrap();
    want.push(block(&head2));
    let got = wait_for(&seen, &want);
    assert!(
        got.iter().all(|u| ["api/v1", "ipfs", "ipns"].iter().any(|p| u.starts_with(&format!("{b}/{p}/")))),
        "no pin or link address is cached, so none is purged: {got:?}"
    );
}

#[test]
fn denylist_covers_every_path() {
    let srv = start(|_| {});
    let b = srv.base.clone();
    let inst = Instance::new(&b);
    let seed = Seed::generate();
    let p1 = kunai_cli::publish_new(&inst, &seed, b"first\n", meta_for("text", Some("Title one".into())), &[]).unwrap();
    let pin = PinId::parse(&p1.pin).unwrap();
    let p2 = kunai_cli::update(&inst, &seed, &pin, b"second\n", None, &[]).unwrap();
    let l = link(&inst, &seed, &p1.pin);
    let fixed = share::create(&inst, &seed, &pin, &Ask { version: Some(1), ..Default::default() }).unwrap().link;
    assert_eq!((text(&l).1.as_str(), text(&fixed).1.as_str()), ("second\n", "first\n"));

    // Deny version 1 by its version CID: its content goes with it.
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &p1.version, "takedown")).unwrap();
    for u in [
        format!("{l}/v/1"),
        format!("{l}/v/1/raw"),
        format!("{b}/ipfs/{}", p1.version),
        format!("{b}/ipfs/{}", p1.content),
        format!("{b}/api/v1/car/{}", p1.version),
    ] {
        assert_eq!(code(&u), 451, "{u}");
    }
    assert_removed(&fixed);
    assert_eq!(text(&l), (200, "second\n".into()), "version 2 is not denied");
    let info = inst.pin_info(&pin).unwrap();
    let denied: Vec<_> = info["versions"].as_array().unwrap().iter().map(|v| (v["n"].as_u64().unwrap(), v["denied"] == true)).collect();
    assert_eq!(denied, [(2, false), (1, true)], "{info}");

    // Deny the whole pin: nothing of it is served, nothing new is accepted.
    // A grant signed before the deny and sent after it is refused too.
    let (_, early) = share::prepare(&inst, &seed, &pin, &Ask::default()).unwrap();
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &p1.pin, "takedown")).unwrap();
    for u in [
        format!("{b}/api/v1/pins/{}", p1.pin),
        format!("{b}/api/v1/ipns/{}", p1.pin),
        format!("{b}/ipfs/{}", p2.version),
        format!("{b}/ipfs/{}", p2.content),
        format!("{b}/api/v1/car/{}", p2.version),
    ] {
        assert_eq!(code(&u), 451, "{u}");
    }
    for u in [l.clone(), format!("{l}/raw"), format!("{l}/v/1"), format!("{l}/v/2")] {
        assert_removed(&u);
    }
    let (code, said) = text(&p1.address);
    assert!(code == 410 && said.contains("removed by the instance"), "the pin's own address says so: {code} {said}");
    assert!(kunai_cli::update(&inst, &seed, &pin, b"third\n", None, &[]).is_err());
    let r = http().post(format!("{b}/api/v1/grants")).body(kunai_core::grant::grant_body(&early).encode()).send().unwrap();
    assert_eq!(r.status(), 451, "new link for a denied pin");

    // A version signed before the deny and sent after it.
    let q = kunai_cli::publish_new(&inst, &seed, b"another\n", meta_for("text", None), &[]).unwrap();
    let (index, state, _, _) = kunai_cli::owned_state(&inst, &seed, &PinId::parse(&q.pin).unwrap()).unwrap();
    let next = prepare_publish(&seed, index, Some(&state), &draft(b"next\n"), kunai_cli::now()).unwrap();
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &q.pin, "takedown")).unwrap();
    assert_eq!(publish_raw(&b, &next).0, 451, "a version of a denied pin");
}

#[test]
fn backup_and_restore() {
    let srv = start(|_| {});
    let b = srv.base.clone();
    let inst = Instance::new(&b);
    let seed = Seed::generate();
    let p = kunai_cli::publish_new(&inst, &seed, b"keep me\n", meta_for("text", None), &[]).unwrap();
    let pin = PinId::parse(&p.pin).unwrap();
    kunai_cli::update(&inst, &seed, &pin, b"keep me too\n", None, &[]).unwrap();
    let l = link(&inst, &seed, &p.pin);
    let bad = kunai_cli::publish_new(&inst, &seed, b"denied\n", meta_for("text", None), &[]).unwrap();
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &bad.pin, "test")).unwrap();
    let info_before = inst.pin_info(&pin).unwrap();

    // Backup while the server runs, twice: the second run copies nothing new.
    let bk = tempfile::tempdir().unwrap();
    let dir = bk.path().to_str().unwrap().to_string();
    rt().block_on(kunai_server::admin::backup(srv.cfg.clone(), &dir)).unwrap();
    rt().block_on(kunai_server::admin::backup(srv.cfg.clone(), &dir)).unwrap();
    let summary = std::fs::read_to_string(bk.path().join("BACKUP.txt")).unwrap();
    assert!(summary.contains("blocks copied 0,"), "{summary}");

    // Restore into an empty instance.
    let srv2_dir = tempfile::tempdir().unwrap();
    let mut cfg2 = srv.cfg.clone();
    cfg2 = cfg2.at(srv2_dir.path().to_str().unwrap());
    rt().block_on(kunai_server::admin::restore(cfg2.clone(), &dir, false, false)).unwrap();
    let grants = || {
        let db = kunai_server::db::Db::open(&format!("{}/kunai.db", cfg2.data)).unwrap();
        db.conn().query_row("SELECT count(*) FROM grants", [], |r| r.get::<_, i64>(0)).unwrap()
    };
    assert_eq!(grants(), 0, "share links are dropped unless asked for: some may have been revoked since");
    assert!(rt().block_on(kunai_server::admin::restore(cfg2.clone(), &dir, false, true)).is_err(), "restore over an existing index needs --force");
    // A corrupted block in the backup is caught.
    let victim = std::fs::read_dir(bk.path().join("store/ipfs")).unwrap().next().unwrap().unwrap().path();
    let good = std::fs::read(&victim).unwrap();
    std::fs::write(&victim, b"tampered").unwrap();
    assert!(rt().block_on(kunai_server::admin::restore(cfg2.clone(), &dir, true, true)).is_err());
    std::fs::write(&victim, good).unwrap();
    rt().block_on(kunai_server::admin::restore(cfg2.clone(), &dir, true, true)).unwrap();
    assert_eq!(grants(), 1);

    let srv2 = start(move |c| *c = c.clone().at(&cfg2.data));
    let b2 = srv2.base.clone();
    let inst2 = Instance::new(&b2);
    let info_after = inst2.pin_info(&pin).unwrap();
    for k in ["head", "version", "latest", "seq", "versions"] {
        assert!(!info_before[k].is_null(), "{k}");
        assert_eq!(info_before[k], info_after[k], "{k}");
    }
    assert_eq!(kunai_cli::get(&inst2, &b2, &own(&seed, &p.pin)).unwrap().text, "keep me too\n");
    // Links and the denylist live only in the database: both came back.
    let l2 = l.replace(&b, &b2);
    assert_eq!(text(&l2), (200, "keep me too\n".into()));
    assert_eq!(kunai_cli::get(&inst2, &b2, &kunai_cli::open(&inst2, &links::parse(&l2).unwrap()).unwrap()).unwrap().text, "keep me too\n");
    assert_eq!(code(&format!("{b2}/api/v1/pins/{}", bad.pin)), 451);
    // And the owner can keep publishing on the restored instance.
    kunai_cli::update(&inst2, &seed, &pin, b"after restore\n", None, &[]).unwrap();
    drop(srv2_dir);
}

// --- Shared blocks: one block, several pins or versions ------------------------------------

/// A pin by `seed` whose version record names someone else's ciphertext
/// block as its content: correctly signed by its own key, so the server
/// accepts it, though its owner cannot decrypt it.
fn point_at(h: &mut kunai_core::records::HeadRecord, v: kunai_core::cids::Cid) {
    h.head = v;
    h.names.as_mut().unwrap().refs[0].1 = v;
}

fn forge_copy(seed: &Seed, victim_ciphertext: &[u8]) -> kunai_core::build::Prepared {
    use kunai_core::records::{HeadRecord, Signed, VersionRecord, from_cbor_strict};
    let mut p = prepare_publish(seed, 0, None, &draft(b"decoy"), kunai_cli::now()).unwrap();
    let key = seed.pin_key(0);
    let mut v: VersionRecord = from_cbor_strict(&p.body.version).unwrap();
    v.content = Some(kunai_core::cids::raw_cid(victim_ciphertext));
    v.sig.clear();
    let v = v.sign_with(&key);
    let (vcid, vbytes) = v.to_block();
    let mut h: HeadRecord = from_cbor_strict(&p.body.head).unwrap();
    point_at(&mut h, vcid);
    h.sig.clear();
    let h = h.sign_with(&key);
    let (hcid, hbytes) = h.to_block();
    let ipns =
        kunai_core::ipns::IpnsRecord::sign(&key, &hcid, h.seq, kunai_cli::now() + kunai_core::ipns::DEFAULT_VALIDITY_SECS, kunai_core::ipns::DEFAULT_TTL_NS)
            .encode();
    p.body.content = Some(victim_ciphertext.to_vec());
    p.body.version = vbytes;
    p.body.head = hbytes;
    p.body.ipns = ipns;
    p.version_cid = vcid;
    p.content_cid = v.body_cid();
    p.head_cid = hcid;
    p
}

/// The same text in two pins is two blocks, so nothing shows that they say
/// the same, and removing one does nothing to the other.
#[test]
fn the_same_text_in_two_pins_shares_no_block() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let (a, b) = (Seed::generate(), Seed::generate());
    let publish = |s: &Seed| kunai_cli::publish_new(&inst, s, b"same words\n", meta_for("text", None), &[]).unwrap();
    let (pa, pa2, pb) = (publish(&a), publish(&a), publish(&b));
    assert!(pa.content != pb.content && pa.content != pa2.content, "same text, another block, also for one key's two pins");
    let (la, lb) = (link(&inst, &a, &pa.pin), link(&inst, &b, &pb.pin));
    kunai_cli::unpin(&inst, &b, &PinId::parse(&pb.pin).unwrap(), None).unwrap();
    assert_eq!(text(&la), (200, "same words\n".into()), "the first pin lost its content");
    assert_eq!(code(&format!("{}/ipfs/{}", srv.base, pa.content)), 200);
    assert_dead(&lb);
    assert_eq!(code(&format!("{}/ipfs/{}", srv.base, pb.content)), 404);
    if let Some(k) = kubo() {
        kubo_done(&srv.cfg);
        assert!(rt().block_on(k.is_pinned(&pa.version)).unwrap());
        assert!(!rt().block_on(k.has_block(&pb.version)));
    }
}

#[test]
fn copied_ciphertext_cannot_be_deleted_by_the_copier() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let victim = Seed::generate();
    let pv = kunai_cli::publish_new(&inst, &victim, b"victim's private text\n", meta_for("text", None), &[]).unwrap();
    let l = link(&inst, &victim, &pv.pin);
    let ciphertext = inst.block(&kunai_core::cids::parse(&pv.content).unwrap()).unwrap();
    let attacker = Seed::generate();
    let forged = forge_copy(&attacker, &ciphertext);
    assert_eq!(forged.content_cid.to_string(), pv.content);
    inst.publish(&forged).unwrap();
    // Holding the block does not open it: a link the copier makes is dead.
    assert_dead(&link(&inst, &attacker, &forged.pin.to_string()));
    let cmd = kunai_core::build::prepare_unpin(&attacker, 0, &srv.base, None, kunai_cli::now()).unwrap();
    inst.unpin(cmd.encode()).unwrap();
    assert_eq!(kunai_cli::get(&inst, &srv.base, &own(&victim, &pv.pin)).unwrap().text, "victim's private text\n");
    assert_eq!(text(&l), (200, "victim's private text\n".into()), "the share link stopped working");
}

#[test]
fn repeated_text_in_one_pin_survives_unpinning_one_version() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let p1 = kunai_cli::publish_new(&inst, &seed, b"A\n", meta_for("text", None), &[]).unwrap();
    let pin = PinId::parse(&p1.pin).unwrap();
    kunai_cli::update(&inst, &seed, &pin, b"B\n", None, &[]).unwrap();
    let p3 = kunai_cli::update(&inst, &seed, &pin, b"A\n", None, &[]).unwrap();
    assert_eq!(p1.content, p3.content, "sealed the same, so stored once");
    let l = link(&inst, &seed, &p1.pin);
    kunai_cli::unpin(&inst, &seed, &pin, Some(1)).unwrap();
    assert_no_version(&format!("{l}/v/1/raw"));
    assert_eq!(code(&format!("{}/api/v1/car/{}", srv.base, p1.version)), 410);
    assert_eq!(text(&format!("{l}/v/3/raw")), (200, "A\n".into()), "version 3 lost its content");
    assert_eq!(text(&format!("{l}/raw")).1, "A\n");
    assert_eq!(kunai_cli::get(&inst, &srv.base, &own(&seed, &p1.pin)).unwrap().text, "A\n");
}

/// Kubo stores blocks by multihash: a raw block and a dag-cbor block with
/// the same bytes are one block there. An attacker who publishes a victim's
/// head record bytes as private "content" and unpins must not remove the
/// victim's record from Kubo.
#[test]
fn same_bytes_under_another_codec_stay_in_kubo() {
    let Some(k) = kubo() else { return };
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let victim = Seed::generate();
    let pv = kunai_cli::publish_new(&inst, &victim, b"victim\n", meta_for("text", None), &[]).unwrap();
    let info = inst.pin_info(&PinId::parse(&pv.pin).unwrap()).unwrap();
    let head = info["head"].as_str().unwrap().to_string();
    let head_bytes = http().get(format!("{}/ipfs/{head}", srv.base)).send().unwrap().bytes().unwrap().to_vec();
    let attacker = Seed::generate();
    let forged = forge_copy(&attacker, &head_bytes);
    assert_eq!(forged.content_cid.hash(), kunai_core::cids::parse(&head).unwrap().hash());
    inst.publish(&forged).unwrap();
    inst.unpin(kunai_core::build::prepare_unpin(&attacker, 0, &srv.base, None, kunai_cli::now()).unwrap().encode()).unwrap();
    kubo_done(&srv.cfg);
    assert_eq!(rt().block_on(k.get_block(&head)).unwrap(), head_bytes, "the victim's head record left Kubo");
    // And the attacker's raw CID is unpinned.
    assert!(!rt().block_on(k.is_pinned(&forged.content_cid.to_string())).unwrap());
}

/// A block is denied if its CID is, or if every pin that references it is.
/// Denying (and purging) a copier's pin or version leaves the original.
#[test]
fn deny_spares_blocks_other_pins_use() {
    let srv = start(|_| {});
    let b = srv.base.clone();
    let inst = Instance::new(&b);
    let victim = Seed::generate();
    let pv = kunai_cli::publish_new(&inst, &victim, b"victim's private text\n", meta_for("text", None), &[]).unwrap();
    let l = link(&inst, &victim, &pv.pin);
    let block = format!("{b}/ipfs/{}", pv.content);
    let ciphertext = http().get(&block).send().unwrap().bytes().unwrap().to_vec();
    let attacker = Seed::generate();
    let forged = forge_copy(&attacker, &ciphertext);
    inst.publish(&forged).unwrap();
    let want = "victim's private text\n";
    let works = || text(&l) == (200, want.into()) && kunai_cli::get(&inst, &b, &own(&victim, &pv.pin)).is_ok_and(|g| g.text == want);

    // The operator denies the copier's version record, then its pin.
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &forged.version_cid.to_string(), "abuse")).unwrap();
    assert!(works(), "denying the copy's version took the original down");
    assert_eq!(http().get(&block).send().unwrap().status(), 200);
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &forged.pin.to_string(), "abuse")).unwrap();
    assert!(works(), "denying the copy's pin took the original down");
    assert_eq!(http().get(&block).send().unwrap().status(), 200);
    if let Some(k) = kubo() {
        kubo_done(&srv.cfg);
        assert!(rt().block_on(k.is_pinned(&pv.version)).unwrap(), "removed from Kubo while still in use");
        assert!(!rt().block_on(k.has_block(&forged.version_cid.to_string())));
    }

    // Now every pin that references it is denied: the block is denied and purged.
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &pv.pin, "abuse")).unwrap();
    assert_eq!(http().get(&block).send().unwrap().status(), 451);
    assert!(rt().block_on(kunai_server::store::Store::open_for_tests(&srv.cfg).unwrap().get_block(&pv.content)).unwrap().is_none(), "purged");
    if let Some(k) = kubo() {
        kubo_done(&srv.cfg);
        assert!(!rt().block_on(k.has_block(&pv.version)));
    }

    // A text is denied by its content CID, in every version of the pin that
    // repeats it. The same text in another pin is another block (D55, D59).
    let (s1, s2) = (Seed::generate(), Seed::generate());
    let a = kunai_cli::publish_new(&inst, &s1, b"spam\n", meta_for("text", None), &[]).unwrap();
    let apin = PinId::parse(&a.pin).unwrap();
    kunai_cli::update(&inst, &s1, &apin, b"not spam\n", None, &[]).unwrap();
    kunai_cli::update(&inst, &s1, &apin, b"spam\n", None, &[]).unwrap();
    let c = kunai_cli::publish_new(&inst, &s2, b"spam\n", meta_for("text", None), &[]).unwrap();
    let (la, lc) = (link(&inst, &s1, &a.pin), link(&inst, &s2, &c.pin));
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &a.content, "spam")).unwrap();
    for u in [format!("{la}/raw"), format!("{la}/v/1"), format!("{la}/v/3")] {
        assert_eq!(code(&u), 451, "{u}");
    }
    assert_eq!(text(&format!("{la}/v/2")).1, "not spam\n");
    assert_eq!(text(&lc), (200, "spam\n".into()));
}

/// Backup, restore and resync-kubo copy each shared block once and keep
/// the tombstones that reindex needs.
#[test]
fn shared_blocks_survive_backup_restore_and_resync() {
    let srv = start(|_| {});
    let b = srv.base.clone();
    let inst = Instance::new(&b);
    let (s1, s2) = (Seed::generate(), Seed::generate());
    let a = kunai_cli::publish_new(&inst, &s1, b"A\n", meta_for("text", None), &[]).unwrap();
    let pin = PinId::parse(&a.pin).unwrap();
    kunai_cli::update(&inst, &s1, &pin, b"B\n", None, &[]).unwrap();
    let tip = kunai_cli::update(&inst, &s1, &pin, b"A\n", None, &[]).unwrap();
    kunai_cli::unpin(&inst, &s1, &pin, Some(1)).unwrap();
    // Another pin that held the same block, and is gone.
    let other = forge_copy(&s2, &inst.block(&kunai_core::cids::parse(&a.content).unwrap()).unwrap());
    inst.publish(&other).unwrap();
    inst.unpin(kunai_core::build::prepare_unpin(&s2, 0, &b, None, kunai_cli::now()).unwrap().encode()).unwrap();
    let l = link(&inst, &s1, &a.pin);

    let bk = tempfile::tempdir().unwrap();
    let dir = bk.path().to_str().unwrap().to_string();
    rt().block_on(kunai_server::admin::backup(srv.cfg.clone(), &dir)).unwrap();
    assert!(bk.path().join("store/ipfs").join(&a.content).exists(), "shared content backed up");
    assert!(bk.path().join("store/removed").join(&a.pin).join("1").exists(), "tombstone backed up");

    let d2 = tempfile::tempdir().unwrap();
    let mut cfg2 = srv.cfg.clone();
    cfg2 = cfg2.at(d2.path().to_str().unwrap());
    rt().block_on(kunai_server::admin::restore(cfg2.clone(), &dir, false, true)).unwrap();
    // Reindex the restored copy from its block store alone: version 1 stays removed.
    {
        let db = kunai_server::db::Db::open(&format!("{}/kunai.db", cfg2.data)).unwrap();
        db.conn().execute_batch("DELETE FROM versions; DELETE FROM held; DELETE FROM usage; DELETE FROM pins;").unwrap();
    }
    rt().block_on(kunai_server::admin::reindex(cfg2.clone())).unwrap();
    let c2 = cfg2.clone();
    let srv2 = start(move |c| *c = c.clone().at(&c2.data));
    let b2 = srv2.base.clone();
    let l2 = l.replace(&b, &b2);
    assert_no_version(&format!("{l2}/v/1/raw"));
    assert_eq!(code(&format!("{b2}/api/v1/car/{}", a.version)), 410);
    assert_eq!(text(&format!("{l2}/v/3/raw")).1, "A\n");

    if let Some(k) = kubo() {
        // Remove a record from Kubo, then resync puts it back.
        kubo_done(&srv.cfg);
        rt().block_on(k.remove(&tip.version)).unwrap();
        assert!(!rt().block_on(k.has_block(&tip.version)));
        rt().block_on(kunai_server::admin::resync_kubo(srv.cfg.clone())).unwrap();
        assert!(rt().block_on(k.is_pinned(&tip.version)).unwrap());
        assert!(!rt().block_on(k.has_block(&a.version)), "an older version is not put there");
    }
}

/// A publish records its IPNS put once it has landed in Kubo.
#[test]
fn a_publish_records_its_ipns_put() {
    if kubo().is_none() {
        return;
    }
    let srv = start(|_| {});
    let p = kunai_cli::publish_new(&Instance::new(&srv.base), &Seed::generate(), b"put\n", meta_for("text", None), &[]).unwrap();
    let db = kunai_server::db::Db::open(&format!("{}/kunai.db", srv.cfg.data)).unwrap();
    let put = || db.conn().query_row("SELECT ipns_put FROM pins WHERE id = ?1", [&p.pin], |r| r.get::<_, Option<i64>>(0)).unwrap();
    for _ in 0..100 {
        if put().is_some() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("the publish path did not record its IPNS put");
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &to.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

/// Every file below `p`, with its bytes.
fn snapshot(p: &std::path::Path) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    walk(p).into_iter().map(|f| (f.strip_prefix(p).unwrap().to_path_buf(), std::fs::read(&f).unwrap())).collect()
}

/// A copy of the data directory a protocol 1 kunai left (schema 2).
fn old_data() -> tempfile::TempDir {
    let data = tempfile::tempdir().unwrap();
    copy_dir(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/index-v2/data"), data.path());
    data
}

/// An index made by an older kunai is refused with a message that says what
/// to do, by the server and by every operator command, and nothing in its
/// data directory is changed. The fixture was written by the release with
/// schema 2; the other schemas are told apart by their number alone.
#[test]
fn an_index_made_by_an_older_kunai_is_refused() {
    let data = old_data();
    let mut cfg = Config::for_tests(data.path().to_str().unwrap(), None);
    cfg.public_url = "http://127.0.0.1:1".into();
    let db = data.path().join("kunai.db");
    for schema in [2, 0, 1, 3, 4, kunai_server::db::SCHEMA_VERSION + 1] {
        // Schema 2 is the fixture as it is.
        if schema != 2 {
            rusqlite::Connection::open(&db).unwrap().pragma_update(None, "user_version", schema).unwrap();
        }
        let before = snapshot(data.path());
        assert!(before.len() > 10 && before.contains_key(std::path::Path::new("kunai.db")));
        let refused = |what: &str, e: Option<anyhow::Error>| {
            let e = format!("{:#}", e.unwrap_or_else(|| panic!("{what} took an index of schema {schema}")));
            if schema > kunai_server::db::SCHEMA_VERSION {
                assert!(e.contains(&format!("schema version {schema}")) && e.contains("knows up to"), "{what}: {e}");
            } else {
                for part in ["protocol 1", "older kunai", "does not convert", "empty KUNAI_DATA", &format!("schema version {schema}")] {
                    assert!(e.contains(part), "{what}: no {part:?} in: {e}");
                }
            }
        };
        refused("the server", rt().block_on(AppState::open(cfg.clone())).err());
        refused("reindex", rt().block_on(kunai_server::admin::reindex(cfg.clone())).err());
        let bk = tempfile::tempdir().unwrap();
        refused("backup", rt().block_on(kunai_server::admin::backup(cfg.clone(), bk.path().to_str().unwrap())).err());
        let after = snapshot(data.path());
        let changed: Vec<_> = before.keys().chain(after.keys()).filter(|k| before.get(*k) != after.get(*k)).collect();
        assert!(before == after, "schema {schema}: the old data directory was changed: {changed:?}");
    }
}

/// A backup that this kunai-server cannot read is refused before the index
/// it would replace is touched, whatever --force says.
#[test]
fn a_backup_that_cannot_be_read_replaces_nothing() {
    let old = old_data();
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config::for_tests(dir.path().to_str().unwrap(), None);
    drop(rt().block_on(AppState::open(cfg.clone())).unwrap());
    let before = std::fs::read(dir.path().join("kunai.db")).unwrap();
    let e = rt().block_on(kunai_server::admin::restore(cfg, old.path().to_str().unwrap(), true, false)).unwrap_err();
    assert!(format!("{e:#}").contains("protocol 1"), "{e:#}");
    assert!(before == std::fs::read(dir.path().join("kunai.db")).unwrap(), "the good index is gone");
}

/// What a protocol 1 client sends is refused by name, not as a parse error:
/// the whole body, and an old signed record in a new body.
#[test]
fn protocol_1_records_are_refused() {
    use kunai_core::records::to_cbor;
    #[derive(serde::Serialize)]
    struct Body {
        schema: u64,
        #[serde(with = "serde_bytes")]
        content: Option<Vec<u8>>,
        #[serde(with = "serde_bytes")]
        version: Option<Vec<u8>>,
        #[serde(with = "serde_bytes")]
        head: Vec<u8>,
        #[serde(with = "serde_bytes")]
        ipns: Vec<u8>,
    }
    // A pin that an older kunai made, from its store.
    let data = old_data();
    let (pin, head, version, content, ipns): (String, String, String, String, Vec<u8>) = rusqlite::Connection::open(data.path().join("kunai.db"))
        .unwrap()
        .query_row(
            "SELECT p.id, p.head_cid, v.cid, v.content_cid, p.ipns FROM pins p JOIN versions v ON v.cid = p.version_cid WHERE p.removed = 0 AND p.latest_n = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap();
    let block = |c: &str| std::fs::read(data.path().join("store/blocks").join(c)).unwrap();
    let srv = start(|_| {});
    let body =
        |schema, version: Vec<u8>, head: Vec<u8>, ipns: Vec<u8>| to_cbor(&Body { schema, content: Some(block(&content)), version: Some(version), head, ipns });
    let new = prepare_publish(&Seed::generate(), 0, None, &draft(b"x"), kunai_cli::now()).unwrap().body;
    for (what, b) in [
        ("an old body", body(1, block(&version), block(&head), ipns.clone())),
        ("an old head in a new body", body(2, block(&version), block(&head), ipns.clone())),
        ("an old version under a new head", body(2, block(&version), new.head.clone(), new.ipns.clone())),
    ] {
        let r = http().post(format!("{}/api/v1/publish", srv.base)).header("Accept", "application/json").body(b).send().unwrap();
        assert_eq!(r.status(), 400, "{what}");
        let m = r.json::<serde_json::Value>().unwrap()["message"].as_str().unwrap().to_string();
        assert!(m.contains("unsupported schema 1") && m.contains("older kunai"), "{what}: {m}");
    }
    assert_eq!(code(&format!("{}/api/v1/pins/{pin}", srv.base)), 404, "nothing was kept");
    assert_eq!(code(&format!("{}/ipfs/{content}", srv.base)), 404);
}

// --- Cacheable URL variants ------------------------------------------------------------------

/// Only the canonical spelling of a cacheable URL, with no query string, may
/// carry a public cache header: purges name only that spelling. Any other
/// spelling (a query string, an upper-case ID, another multibase, a number
/// with a leading zero, a percent-encoded path) is refused or no-store.
#[test]
fn only_canonical_urls_are_publicly_cacheable() {
    let srv = start(|_| {});
    let b = srv.base.clone();
    let inst = Instance::new(&b);
    let seed = Seed::generate();
    let p = kunai_cli::publish_new(&inst, &seed, b"cache me\n", meta_for("text", None), &[]).unwrap();
    let l = link(&inst, &seed, &p.pin);
    let editor = http().get(format!("{b}/")).send().unwrap().text().unwrap();
    let build = editor.split("/static/").nth(1).unwrap().split('/').next().unwrap().to_string();

    let cid_alt = |c: &str| {
        let cid = kunai_core::cids::parse(c).unwrap();
        vec![c.to_uppercase(), format!("B{}", &c[1..].to_uppercase()), format!("k{}", kunai_core::util::base36_encode(&cid.to_bytes()))]
    };
    let pin_alt = |p: &str| {
        let pid = PinId::parse(p).unwrap();
        let as_cid = kunai_core::cids::Cid::try_from(pid.cid_bytes().as_slice()).unwrap().to_string();
        vec![p.to_uppercase(), format!("k{}", &p[1..].to_uppercase()), format!("K{}", &p[1..]), as_cid]
    };
    // (canonical URL, other spellings of the same resource)
    let mut routes: Vec<(String, Vec<String>)> = vec![];
    let mut add = |canon: String, mut alts: Vec<String>| {
        alts.push(format!("{canon}?x=1"));
        alts.push(format!("{canon}?utm_source=a&b"));
        routes.push((canon, alts));
    };
    let (pc, vc, cc) = (p.pin.clone(), p.version.clone(), p.content.clone());
    add(format!("{b}/ipfs/{cc}"), cid_alt(&cc).iter().map(|x| format!("{b}/ipfs/{x}")).chain([format!("{b}/ipfs/%62{}", &cc[1..])]).collect());
    add(format!("{b}/ipfs/{vc}"), cid_alt(&vc).iter().map(|x| format!("{b}/ipfs/{x}")).collect());
    add(format!("{b}/api/v1/pins/{pc}"), pin_alt(&pc).iter().map(|x| format!("{b}/api/v1/pins/{x}")).collect());
    add(format!("{b}/api/v1/ipns/{pc}"), pin_alt(&pc).iter().map(|x| format!("{b}/api/v1/ipns/{x}")).collect());
    add(
        format!("{b}/static/{build}/style.css"),
        vec![format!("{b}/static/{build}/STYLE.CSS"), format!("{b}/static/{build}/style%2Ecss"), format!("{b}/static/{}/style.css", build.to_uppercase())],
    );

    let public = |u: &str| {
        let r = http().get(u).send().unwrap();
        let cc = r.headers().get("cache-control").map(|v| v.to_str().unwrap().to_string()).unwrap_or_default();
        (r.status().as_u16(), cc)
    };
    let mut bad = vec![];
    for (canon, alts) in &routes {
        let (st, cc) = public(canon);
        assert!(st < 400 && cc.starts_with("public"), "{canon} should be public: {st} {cc}");
        for u in alts {
            let (st, cc) = public(u);
            if cc.contains("public") {
                bad.push(format!("{u} -> {st} {cc}"));
            }
        }
    }
    assert!(bad.is_empty(), "non-canonical URLs served as publicly cacheable:\n{}", bad.join("\n"));

    // What is private or decrypted has no cacheable spelling at all.
    let token = l.rsplit('/').next().unwrap();
    let lookup = b64url(&Token::parse(token).unwrap().lookup());
    for u in [
        l.clone(),
        format!("{l}/raw"),
        format!("{l}/v/1"),
        format!("{l}/v/1/raw"),
        format!("{l}/v/01"),
        format!("{l}?x=1"),
        format!("{b}/s/%{:02X}{}", token.as_bytes()[0], &token[1..]),
        format!("{b}/s/{}", Token::generate().text()),
        format!("{b}/api/v1/grants/{lookup}"),
        format!("{b}/p/{pc}"),
        format!("{b}/p/{pc}/raw"),
        format!("{b}/p/{pc}/v/1/raw"),
        format!("{b}/v/{vc}"),
        format!("{b}/v/{vc}/raw"),
    ] {
        for accept in ["*/*", "text/html"] {
            let r = http().get(&u).header("Accept", accept).send().unwrap();
            assert_eq!(h(&r, "cache-control"), "no-store", "{u} ({accept})");
        }
    }
    let r = http().get(format!("{b}/api/v1/car/{vc}")).send().unwrap();
    assert_eq!((r.status().as_u16(), h(&r, "cache-control")), (200, "private, no-cache"));
}

// --- IPNS republishing at scale --------------------------------------------------------------

#[derive(Default)]
struct FakeKuboState {
    inflight: usize,
    max_inflight: usize,
    arrivals: Vec<String>,
    delay_ms: u64,
    hang: std::collections::HashSet<String>,
    fail: std::collections::HashSet<String>,
}

/// A Kubo RPC stand-in that answers `routing/put` after a delay, records
/// the order and concurrency of the puts, and can hang or fail per pin.
fn fake_kubo() -> (String, std::sync::Arc<std::sync::Mutex<FakeKuboState>>) {
    use axum::extract::{Query, State};
    let st = std::sync::Arc::new(std::sync::Mutex::new(FakeKuboState::default()));
    async fn put(
        State(st): State<std::sync::Arc<std::sync::Mutex<FakeKuboState>>>,
        Query(q): Query<std::collections::HashMap<String, String>>,
    ) -> axum::response::Response {
        use axum::response::IntoResponse;
        let pin = q.get("arg").cloned().unwrap_or_default().trim_start_matches("/ipns/").to_string();
        let (delay, hang, fail) = {
            let mut s = st.lock().unwrap();
            s.inflight += 1;
            s.max_inflight = s.max_inflight.max(s.inflight);
            s.arrivals.push(pin.clone());
            (s.delay_ms, s.hang.contains(&pin), s.fail.contains(&pin))
        };
        // Counted until the handler finishes or is dropped (the client gave
        // up and closed the connection).
        struct Done(std::sync::Arc<std::sync::Mutex<FakeKuboState>>);
        impl Drop for Done {
            fn drop(&mut self) {
                self.0.lock().unwrap().inflight -= 1;
            }
        }
        let done = Done(st.clone());
        if hang {
            // The client gives up after a second. When this end learns of it
            // is a matter of scheduling, and the next put may come first.
            tokio::time::sleep(std::time::Duration::from_millis(950)).await;
            drop(done);
            tokio::time::sleep(std::time::Duration::from_secs(29)).await;
        } else {
            tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
            drop(done);
        }
        if fail {
            (axum::http::StatusCode::INTERNAL_SERVER_ERROR, r#"{"Message":"routing: not enough peers","Code":0,"Type":"error"}"#).into_response()
        } else {
            axum::Json(serde_json::json!({ "ID": "", "Extra": "" })).into_response()
        }
    }
    /// `block/put`: answers with the CID of each uploaded block, a line
    /// each, after the configured delay; hangs when one contains `HANG`.
    async fn block_put(
        State(st): State<std::sync::Arc<std::sync::Mutex<FakeKuboState>>>,
        Query(q): Query<std::collections::HashMap<String, String>>,
        headers: axum::http::HeaderMap,
        body: axum::body::Bytes,
    ) -> String {
        let ct = headers.get("content-type").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
        let marker = format!("--{}", ct.split("boundary=").nth(1).unwrap_or_default());
        let find = |from: usize, what: &[u8]| body[from..].windows(what.len()).position(|w| w == what).map(|i| from + i);
        let codec = if q.get("cid-codec").map(String::as_str) == Some("raw") { kunai_core::cids::RAW } else { kunai_core::cids::DAG_CBOR };
        let (mut out, mut at) = (String::new(), 0);
        while let Some(head) = find(at, b"\r\n\r\n") {
            let start = head + 4;
            let end = find(start, format!("\r\n{marker}").as_bytes()).unwrap();
            let bytes = &body[start..end];
            out += &format!("{}\n", serde_json::json!({ "Key": kunai_core::cids::cid_of(codec, bytes).to_string(), "Size": bytes.len() }));
            at = end + 2;
        }
        let (delay, hang) = {
            let st = st.lock().unwrap();
            (st.delay_ms, st.hang.iter().any(|c| out.contains(c)))
        };
        tokio::time::sleep(std::time::Duration::from_millis(if hang { 30_000 } else { delay })).await;
        out
    }
    async fn ok() -> axum::Json<serde_json::Value> {
        axum::Json(serde_json::json!({}))
    }
    /// `pin/rm`: hangs for CIDs in `hang`, and records the others.
    async fn pin_rm(
        State(st): State<std::sync::Arc<std::sync::Mutex<FakeKuboState>>>,
        Query(q): Query<std::collections::HashMap<String, String>>,
    ) -> axum::Json<serde_json::Value> {
        let cid = q.get("arg").cloned().unwrap_or_default();
        let hang = st.lock().unwrap().hang.contains(&cid);
        if hang {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        }
        st.lock().unwrap().arrivals.push(format!("pin/rm {cid}"));
        axum::Json(serde_json::json!({ "Pins": [cid] }))
    }
    let app = axum::Router::new()
        .route("/api/v0/routing/put", axum::routing::post(put))
        .route("/api/v0/block/put", axum::routing::post(block_put))
        .route("/api/v0/pin/rm", axum::routing::post(pin_rm))
        .fallback(ok)
        .with_state(st.clone());
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    l.set_nonblocking(true).unwrap();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async move {
            axum::serve(tokio::net::TcpListener::from_std(l).unwrap(), app).await.unwrap();
        })
    });
    (base, st)
}

/// Republishing runs puts concurrently up to a bound, gives each a
/// timeout, goes stalest first, records each pin's last successful put and
/// each cycle's duration, and reports both in /healthz.
#[test]
fn republishing_is_bounded_concurrent_and_stalest_first() {
    // No Kubo behind the server itself: its own puts after each publish
    // would overwrite the put times set below.
    let srv = start(|c| c.kubo_api = None);
    let inst = Instance::new(&srv.base);
    let mut pins = vec![];
    for i in 0..12 {
        let p = kunai_cli::publish_new(&inst, &Seed::generate(), format!("pin {i}\n").as_bytes(), meta_for("text", None), &[]).unwrap();
        pins.push(p.pin);
    }
    // Give the pins distinct last-put times: two never put, the rest in an order unrelated to creation.
    let db = kunai_server::db::Db::open(&format!("{}/kunai.db", srv.cfg.data)).unwrap();
    let mut expected: Vec<(Option<i64>, String)> = vec![];
    for (i, p) in pins.iter().enumerate() {
        let t = if i == 4 || i == 9 { None } else { Some(1_000 + ((i as i64 * 7) % 12) * 10) };
        db.conn().execute("UPDATE pins SET ipns_put = ?2 WHERE id = ?1", rusqlite_params(p, t)).unwrap();
        expected.push((t, p.clone()));
    }
    expected.sort_by_key(|a| (a.0.is_some(), a.0));
    let (kubo, st) = fake_kubo();
    let open = |conc: usize, timeout: u64, warn: u64| {
        let mut cfg = srv.cfg.clone();
        cfg.kubo_api = Some(kubo.clone());
        cfg.republish_concurrency = conc;
        cfg.republish_put_timeout_secs = timeout;
        cfg.republish_warn_secs = warn;
        rt().block_on(kunai_server::state::AppState::open(cfg)).unwrap()
    };

    // 1. One at a time: strictly stalest first, never-put pins before all.
    let s = open(1, 5, 86_400);
    let r = rt().block_on(s.republish_all());
    assert_eq!((r.ok, r.failed), (12, 0));
    let order = std::mem::take(&mut st.lock().unwrap().arrivals);
    let first_two: std::collections::HashSet<_> = order[..2].iter().cloned().collect();
    assert_eq!(first_two, [pins[4].clone(), pins[9].clone()].into_iter().collect(), "never-put pins first");
    assert_eq!(order[2..], expected[2..].iter().map(|e| e.1.clone()).collect::<Vec<_>>()[..], "then oldest put first");
    assert!(!r.over_budget);

    // 2. Bounded concurrency; a hanging put and a failing put do not hold up the rest.
    {
        let mut g = st.lock().unwrap();
        g.delay_ms = 300;
        g.max_inflight = 0;
        g.hang.insert(pins[0].clone());
        g.fail.insert(pins[1].clone());
    }
    db.conn().execute("UPDATE pins SET ipns_put = 1000", []).unwrap();
    let before = kunai_cli::now() as i64;
    let s = open(3, 1, 0);
    let t = std::time::Instant::now();
    let r = rt().block_on(s.republish_all());
    let took = t.elapsed();
    assert_eq!((r.ok, r.failed, r.timed_out), (10, 2, 1), "{r:?}");
    assert_eq!(st.lock().unwrap().max_inflight, 3, "concurrency is bounded at 3 and reached");
    // 12 puts of 300 ms, 3 at a time, is 1.2 s; the hang costs one slot for its 1 s timeout.
    assert!(took < std::time::Duration::from_secs(4), "a slow put held up the cycle: {took:?}");
    assert!(r.over_budget, "a cycle longer than the warning threshold is flagged");
    let put_at = |p: &str| db.conn().query_row("SELECT ipns_put FROM pins WHERE id = ?1", [p], |r| r.get::<_, Option<i64>>(0)).unwrap();
    assert!(put_at(&pins[2]).unwrap() >= before, "a successful put is recorded");
    assert!(put_at(&pins[0]).unwrap_or(0) < before && put_at(&pins[1]).unwrap_or(0) < before, "failed puts are not");

    // 3. Next cycle: the two that failed are now the stalest and go first.
    st.lock().unwrap().arrivals.clear();
    {
        let mut g = st.lock().unwrap();
        g.hang.clear();
        g.fail.clear();
        g.delay_ms = 0;
    }
    rt().block_on(open(1, 5, 86_400).republish_all());
    let order = st.lock().unwrap().arrivals.clone();
    let first_two: std::collections::HashSet<_> = order[..2].iter().cloned().collect();
    assert_eq!(first_two, [pins[0].clone(), pins[1].clone()].into_iter().collect());

    // 4. /healthz reports the last cycle and the stalest record.
    db.conn().execute("UPDATE pins SET ipns_put = ?2 WHERE id = ?1", rusqlite_params(&pins[5], Some(kunai_cli::now() as i64 - 7200))).unwrap();
    let h: serde_json::Value = http().get(operator(&srv.cfg)).send().unwrap().json().unwrap();
    let ipns = &h["ipns"];
    assert!(ipns["last_cycle_secs"].as_f64().is_some(), "{h}");
    assert!(ipns["last_cycle_finished"].as_u64().unwrap() >= before as u64, "{h}");
    assert_eq!(ipns["last_cycle_ok"], 12, "{h}");
    let oldest = ipns["oldest_unpublished_secs"].as_u64().unwrap();
    assert!((7200..7300).contains(&oldest), "{h}");
}

fn rusqlite_params(p: &str, t: Option<i64>) -> (String, Option<i64>) {
    (p.to_string(), t)
}

// --- Storage budgets -------------------------------------------------------------------------

fn publish_raw(base: &str, p: &kunai_core::build::Prepared) -> (u16, serde_json::Value) {
    let r = http().post(format!("{base}/api/v1/publish")).header("Accept", "application/json").body(p.body.encode()).send().unwrap();
    let st = r.status().as_u16();
    (st, r.json().unwrap_or(serde_json::Value::Null))
}

/// Bytes are budgeted per client address and per pin, next to the write
/// counts, and new pins are refused once the disk is past a high-water mark.
#[test]
fn byte_budgets_and_disk_high_water() {
    let text = |c: u8| dense(40_000, c);
    let prep = |seed: &Seed, prev: Option<&kunai_core::verify::PinState>, t: &[u8]| prepare_publish(seed, 0, prev, &draft(t), kunai_cli::now()).unwrap();
    // Per address: 100 KB of burst holds two 40 KB pins, not three.
    let srv = start(|c| {
        c.rate_ip_bytes_burst = 100_000.0;
        c.rate_ip_bytes_per_min = 1.0;
    });
    let codes: Vec<(u16, serde_json::Value)> = (0..3).map(|i| publish_raw(&srv.base, &prep(&Seed::generate(), None, &text(b'a' + i)))).collect();
    assert_eq!(codes.iter().map(|c| c.0).collect::<Vec<_>>(), vec![201, 201, 429], "{codes:?}");
    assert_eq!(codes[2].1["error"], "byte_budget", "{:?}", codes[2].1);
    // A small write still fits in what is left.
    assert_eq!(publish_raw(&srv.base, &prep(&Seed::generate(), None, b"small")).0, 201);

    // Per pin: a second key at the same address is not held back by the first.
    let srv = start(|c| {
        c.rate_pin_bytes_burst = 100_000.0;
        c.rate_pin_bytes_per_min = 1.0;
    });
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let p = prep(&seed, None, &text(b'a'));
    assert_eq!(publish_raw(&srv.base, &p).0, 201);
    let st = fetch::latest(&inst, &p.pin, kunai_cli::now()).unwrap().0;
    assert_eq!(publish_raw(&srv.base, &prep(&seed, Some(&st), &text(b'b'))).0, 200);
    let st = fetch::latest(&inst, &p.pin, kunai_cli::now()).unwrap().0;
    let (code, body) = publish_raw(&srv.base, &prep(&seed, Some(&st), &text(b'c')));
    assert_eq!((code, body["error"].as_str()), (429, Some("byte_budget")), "{body}");
    assert_eq!(publish_raw(&srv.base, &prep(&Seed::generate(), None, &text(b'd'))).0, 201, "another pin");

    // Disk high-water mark: new pins are refused with a clear error; existing pins can still be updated.
    let data = tempfile::tempdir().unwrap();
    let d = data.path().to_str().unwrap().to_string();
    let d1 = d.clone();
    let srv = start(move |c| *c = c.clone().at(&d1));
    let owner = Seed::generate();
    let p = prep(&owner, None, b"before");
    assert_eq!(publish_raw(&srv.base, &p).0, 201);
    drop(srv);
    let srv = start(move |c| {
        *c = c.clone().at(&d);
        c.disk_high_water_pct = 0.0;
    });
    let (code, body) = publish_raw(&srv.base, &prep(&Seed::generate(), None, b"new pin"));
    assert_eq!((code, body["error"].as_str()), (507, Some("instance_full")), "{body}");
    assert!(body["message"].as_str().unwrap().contains("new pins"), "{body}");
    let inst = Instance::new(&srv.base);
    let st = fetch::latest(&inst, &p.pin, kunai_cli::now()).unwrap().0;
    assert_eq!(publish_raw(&srv.base, &prep(&owner, Some(&st), b"after")).0, 200, "updates are still accepted");
    let h: serde_json::Value = http().get(operator(&srv.cfg)).send().unwrap().json().unwrap();
    assert!(h["disk"]["used_pct"].as_f64().is_some(), "{h}");
    assert_eq!(h["disk"]["accepting_new_pins"], false, "{h}");
}

// --- Write locks ---------------------------------------------------------------------------------

/// Writes wait neither for another pin's write nor for a Kubo that hangs,
/// and what one pin is owed there does not hold up another's.
#[test]
fn writes_to_one_pin_do_not_wait_for_another() {
    let (kubo, st) = fake_kubo();
    let srv = start(move |c| {
        c.kubo_api = Some(kubo);
        c.kubo_write_timeout_secs = 1;
    });
    let prep = |t: &[u8]| prepare_publish(&Seed::generate(), 0, None, &draft(t), kunai_cli::now()).unwrap();
    let quick = |what: &str, f: &mut dyn FnMut()| {
        let t = std::time::Instant::now();
        f();
        assert!(t.elapsed() < std::time::Duration::from_secs(1), "{what} waited {:?} for Kubo", t.elapsed());
    };
    let db = kunai_server::db::Db::open(&format!("{}/kunai.db", srv.cfg.data)).unwrap();
    let blocks_owed = || db.conn().query_row("SELECT count(*) FROM kubo_queue WHERE op != 'ipns'", [], |r| r.get::<_, i64>(0)).unwrap();
    // Pin A: Kubo never answers its block/put. Pin B meanwhile: published,
    // and its records pinned in Kubo.
    let stuck = prep(b"stuck\n");
    st.lock().unwrap().hang.insert(stuck.version_cid.to_string());
    quick("publish A", &mut || assert_eq!(publish_raw(&srv.base, &stuck).0, 201));
    quick("publish B", &mut || assert_eq!(publish_raw(&srv.base, &prep(b"quick\n")).0, 201));
    let wait = |what: &str, done: &dyn Fn() -> bool| {
        for _ in 0..200 {
            if done() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("{what}: not within ten seconds");
    };
    wait("B is put past A", &|| blocks_owed() == 1);

    // An unpin whose Kubo call hangs answers at once; the call is retried
    // until it goes through.
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let p = prepare_publish(&seed, 0, None, &draft(b"to unpin\n"), kunai_cli::now()).unwrap();
    inst.publish(&p).unwrap();
    let record = p.version_cid.to_string();
    wait("the third put", &|| blocks_owed() == 1);
    st.lock().unwrap().hang.insert(record.clone());
    let command = kunai_core::build::prepare_unpin(&seed, 0, &srv.base, None, kunai_cli::now()).unwrap().encode();
    quick("unpin", &mut || {
        inst.unpin(command.clone()).unwrap();
    });
    std::thread::sleep(std::time::Duration::from_millis(1500));
    assert_eq!(blocks_owed(), 2, "the hung unpin is still queued");
    st.lock().unwrap().hang.remove(&record);
    wait("the unpin is retried", &|| blocks_owed() == 1);
    assert!(st.lock().unwrap().arrivals.contains(&format!("pin/rm {record}")));
}

// --- Rollback detection --------------------------------------------------------------------------

/// A source that serves an older IPNS record for every pin: an instance
/// (or a cache) rolled back to an earlier state.
struct RolledBack<'a> {
    inner: &'a Instance,
    old_ipns: Vec<u8>,
}

impl kunai_core::fetch::Source for RolledBack<'_> {
    fn ipns(&self, _pin: &PinId) -> kunai_core::Result<Vec<u8>> {
        Ok(self.old_ipns.clone())
    }
    fn block(&self, cid: &kunai_core::cids::Cid) -> kunai_core::Result<Vec<u8>> {
        self.inner.block(cid)
    }
}

/// The CLI remembers the highest head sequence it has verified for each
/// pin and refuses a lower one with a clear message.
#[test]
fn the_cli_refuses_a_rolled_back_head() {
    let srv = start(|_| {});
    let b = srv.base.clone();
    let inst = Instance::new(&b);
    let seed = Seed::generate();
    let p1 = kunai_cli::publish_new(&inst, &seed, b"v1\n", meta_for("text", None), &[]).unwrap();
    let pin = PinId::parse(&p1.pin).unwrap();
    let old = http().get(format!("{b}/api/v1/ipns/{}", p1.pin)).send().unwrap().bytes().unwrap().to_vec();
    kunai_cli::update(&inst, &seed, &pin, b"v2\n", None, &[]).unwrap();

    let dir = tempfile::tempdir().unwrap();
    let seen = kunai_cli::SeenSeqs::at(dir.path().join("seen.json"));
    let l = own(&seed, &p1.pin);
    let checked = kunai_cli::Checked::new(&inst, seen.clone());
    assert_eq!(kunai_cli::get(&checked, &b, &l).unwrap().text, "v2\n");
    assert_eq!(seen.get(&pin), Some(2));

    let rolled = RolledBack { inner: &inst, old_ipns: old };
    let checked = kunai_cli::Checked::new(&rolled, seen.clone());
    let err = format!("{:#}", kunai_cli::get(&checked, &b, &l).unwrap_err());
    assert!(err.contains("rollback") && err.contains("sequence 1") && err.contains("sequence 2"), "{err}");
    let err = format!("{:#}", kunai_cli::history(&checked, &l).unwrap_err());
    assert!(err.contains("rollback"), "{err}");
    assert_eq!(seen.get(&pin), Some(2), "a lower sequence is never recorded");
}

// --- Long histories --------------------------------------------------------------------------

/// A pin with `n` versions, built directly (the CLI's `update` searches for
/// the key index each time).
fn long_pin(inst: &Instance, seed: &Seed, n: u64) -> PinId {
    let first = prepare_publish(seed, 0, None, &draft(b"v1\n"), kunai_cli::now()).unwrap();
    inst.publish(&first).unwrap();
    for i in 2..=n {
        let st = fetch::latest(inst, &first.pin, kunai_cli::now()).unwrap().0;
        let t = format!("v{i}\n");
        inst.publish(&prepare_publish(seed, 0, Some(&st), &draft(t.as_bytes()), kunai_cli::now()).unwrap()).unwrap();
    }
    first.pin
}

/// The version list is paged in /api/v1/pins/<id> and on the pin page.
#[test]
fn pin_history_is_paged() {
    let srv = start(|c| {
        c.rate_pin_burst = 1000.0;
        c.rate_ip_burst = 1000.0;
    });
    let b = srv.base.clone();
    let inst = Instance::new(&b);
    let seed = Seed::generate();
    let pin = long_pin(&inst, &seed, 130);
    let get = |q: &str| {
        let r = http().get(format!("{b}/api/v1/pins/{pin}{q}")).send().unwrap();
        (r.status().as_u16(), r.json::<serde_json::Value>().unwrap_or_default())
    };
    let ns = |v: &serde_json::Value| v["versions"].as_array().unwrap().iter().map(|x| x["n"].as_u64().unwrap()).collect::<Vec<_>>();
    let (st, first) = get("");
    assert_eq!(st, 200);
    assert_eq!(ns(&first), (31..=130).rev().collect::<Vec<_>>(), "the first page is the newest 100");
    assert_eq!(first["page"]["next"], format!("/api/v1/pins/{pin}?before=31"), "{}", first["page"]);
    assert_eq!(first["page"]["total"], 130);
    let (_, second) = get("?before=31");
    assert_eq!(ns(&second), (1..=30).rev().collect::<Vec<_>>());
    assert!(second["page"]["next"].is_null());
    let (_, some) = get("?before=50&limit=10");
    assert_eq!(ns(&some), (40..=49).rev().collect::<Vec<_>>());
    for bad in ["?before=x", "?limit=0", "?limit=1001", "?before=01"] {
        assert_eq!(get(bad).0, 400, "{bad}");
    }

    // The pin page lists 50 at a time, with a link to older ones.
    let l = link(&inst, &seed, &pin.to_string());
    let path = l.strip_prefix(&b).unwrap();
    let page = |below: &str| http().get(format!("{l}{below}")).header("accept", "text/html").send().unwrap().text().unwrap();
    let count = |html: &str| html.matches("<li data-n=").count();
    let html = page("");
    assert_eq!(count(&html), 50, "the pin page shows 50 versions");
    assert!(html.contains(&format!("href=\"{path}?before=81\"")), "a link to older versions");
    let older = page("?before=81");
    assert_eq!(count(&older), 50);
    assert!(older.contains("<li data-n=\"80\"") && older.contains("<li data-n=\"31\"") && !older.contains("<li data-n=\"81\""));
    // An old version's page lists the page around it, so it is marked as shown.
    let v5 = page("/v/5");
    assert!(v5.contains("<li data-n=\"5\""), "the shown version is in the list on its own page");
}

// --- Record size cap -------------------------------------------------------------------------

/// A head or version record over the record size cap is refused with an
/// error that names the cap, and the pin stays as it was.
#[test]
fn an_oversized_head_record_is_refused_clearly() {
    use kunai_core::records::{HeadRecord, Signed, VersionRecord, from_cbor_strict};
    let srv = start(|_| {});
    let b = srv.base.clone();
    let inst = Instance::new(&b);
    let seed = Seed::generate();
    let q = kunai_cli::publish_new(&inst, &seed, b"private\n", meta_for("text", None), &[]).unwrap();
    let pin = PinId::parse(&q.pin).unwrap();
    let (index, state, _, _) = kunai_cli::owned_state(&inst, &seed, &pin).unwrap();
    let (key, now) = (seed.pin_key(index), kunai_cli::now());
    let next = prepare_publish(&seed, index, Some(&state), &draft(b"next\n"), now).unwrap();
    let ipns =
        |head: &kunai_core::cids::Cid| kunai_core::ipns::IpnsRecord::sign(&key, head, state.seq + 1, now + 3600, kunai_core::ipns::DEFAULT_TTL_NS).encode();

    // A correctly signed head that points at a version whose sealed metadata
    // is too large, and a head that is too large itself.
    let mut v: VersionRecord = from_cbor_strict(&next.body.version).unwrap();
    v.enc.meta = vec![7; kunai_core::MAX_RECORD];
    let (vcid, version) = v.sign_with(&key).to_block();
    let mut hd: HeadRecord = from_cbor_strict(&next.body.head).unwrap();
    point_at(&mut hd, vcid);
    let (hcid, head) = hd.sign_with(&key).to_block();
    let big_version = kunai_core::wire::PublishBody { version, head, ipns: ipns(&hcid), ..next.body.clone() };
    let mut hd: HeadRecord = from_cbor_strict(&next.body.head).unwrap();
    hd.sig = vec![7; kunai_core::MAX_HEAD];
    let (hcid, head) = hd.to_block();
    let len = head.len();
    let big_head = kunai_core::wire::PublishBody { head, ipns: ipns(&hcid), ..next.body.clone() };
    for (what, body, says) in [
        ("head", big_head, vec!["head record".to_string(), format!("{len} bytes"), "1048576-byte cap".into()]),
        ("version", big_version, vec!["too large".to_string(), "record".into()]),
    ] {
        let r = http().post(format!("{b}/api/v1/publish")).header("Accept", "application/json").body(body.encode()).send().unwrap();
        assert_eq!(r.status(), 413, "{what}");
        let j: serde_json::Value = r.json().unwrap();
        let msg = j["message"].as_str().unwrap();
        assert_eq!(j["error"], "too_large");
        assert!(says.iter().all(|s| msg.contains(s)), "{what}: {msg}");
    }
    // The pin is unchanged, and still takes the honest version.
    let (_, after, _, _) = kunai_cli::owned_state(&inst, &seed, &pin).unwrap();
    assert_eq!(after, state);
    inst.publish(&next).unwrap();
}

// --- Removed latest version ------------------------------------------------------------------

/// Should fix 6: when the newest version was removed, a link that follows the
/// latest shows the newest version that remains.
#[test]
fn a_removed_latest_version_shows_the_newest_remaining() {
    let srv = start(|_| {});
    let b = srv.base.clone();
    let inst = Instance::new(&b);
    let seed = Seed::generate();
    let p1 = kunai_cli::publish_new(&inst, &seed, b"one\n", meta_for("text", None), &[]).unwrap();
    let pin = PinId::parse(&p1.pin).unwrap();
    kunai_cli::update(&inst, &seed, &pin, b"two\n", None, &[]).unwrap();
    let p3 = kunai_cli::update(&inst, &seed, &pin, b"three\n", None, &[]).unwrap();
    let l = link(&inst, &seed, &p1.pin);
    kunai_cli::unpin(&inst, &seed, &pin, Some(3)).unwrap();
    let c = http();
    let page = |u: &str| c.get(u).header("accept", "text/html").send().unwrap();

    let r = page(&l);
    assert_eq!(r.status(), 200);
    assert_eq!(h(&r, "content-type"), "text/html; charset=utf-8");
    assert_eq!(h(&r, "cache-control"), "no-store");
    let html = r.text().unwrap();
    assert!(html.contains(" data-n=\"2\" data-latest=\"2\"") && !html.contains("three"), "{html}");
    assert!(html.contains("<li data-n=\"2\"") && !html.contains(&format!("{}/v/3", l.strip_prefix(&b).unwrap())), "no way to version 3");

    // Plain-text clients get the same version, by name.
    for u in [l.clone(), format!("{l}/raw"), format!("{l}/v/2/raw")] {
        let r = c.get(&u).send().unwrap();
        assert_eq!((r.status().as_u16(), h(&r, "cache-control"), h(&r, "kunai-number")), (200, "no-store", "2; latest"), "{u}");
        assert_eq!(r.text().unwrap(), "two\n");
    }
    // The version that was removed is gone, on every route.
    assert_no_version(&format!("{l}/v/3"));
    assert_eq!(code(&format!("{b}/api/v1/car/{}", p3.version)), 410);
    assert_eq!(code(&format!("{b}/ipfs/{}", p3.content)), 404);

    // Once there is a newer version, the list says what became of 3.
    kunai_cli::update(&inst, &seed, &pin, b"four\n", None, &[]).unwrap();
    let html = page(&l).text().unwrap();
    let row3 = html.split("<li data-n=\"3\"").nth(1).expect("version 3 is in the list").split("</li>").next().unwrap();
    assert!(row3.contains("removed by its author") && !row3.contains("href"), "{row3}");

    // Remove 4 and 2 as well: the link moves to 1.
    kunai_cli::unpin(&inst, &seed, &pin, Some(4)).unwrap();
    kunai_cli::unpin(&inst, &seed, &pin, Some(2)).unwrap();
    assert_eq!(text(&format!("{l}/raw")), (200, "one\n".into()));

    // With every version gone, so is the link.
    kunai_cli::unpin(&inst, &seed, &pin, None).unwrap();
    assert_dead(&l);
    let r = page(&l);
    assert_eq!(r.status(), 404);
    assert!(r.text().unwrap().contains("This link was turned off"));
}

// --- Unpin replay ----------------------------------------------------------------------------

/// Should fix 7: an unpin command signed for one instance is refused by
/// another instance that holds the same pin.
#[test]
fn an_unpin_signed_for_another_origin_is_refused() {
    let a = start(|_| {});
    let b = start(|_| {});
    let seed = Seed::generate();
    let p = prepare_publish(&seed, 0, None, &draft(b"mirrored\n"), kunai_cli::now()).unwrap();
    for s in [&a, &b] {
        assert_eq!(publish_raw(&s.base, &p).0, 201);
    }
    let lb = share::create(&Instance::new(&b.base), &seed, &p.pin, &Ask::default()).unwrap().link;
    // The owner unpins at A. Someone who saw the command replays it at B.
    let cmd = kunai_core::build::prepare_unpin(&seed, 0, &a.base, None, kunai_cli::now()).unwrap().encode();
    let r = http().post(format!("{}/api/v1/unpin", a.base)).body(cmd.clone()).send().unwrap();
    assert_eq!(r.status(), 200);
    let r = http().post(format!("{}/api/v1/unpin", b.base)).header("Accept", "application/json").body(cmd).send().unwrap();
    assert_eq!(r.status(), 400, "a replay at another instance is refused");
    let msg = r.json::<serde_json::Value>().unwrap()["message"].as_str().unwrap().to_string();
    assert!(msg.contains(&a.base) && msg.contains(&b.base), "{msg}");
    assert_eq!(text(&lb), (200, "mirrored\n".into()), "the pin is still served at B");

    // Any spelling of B's URL signs B's origin; the command carries it canonically.
    let spelled = format!("{}/some/path?x=1", b.base.replace("http://", "HTTP://"));
    let cmd = kunai_core::build::prepare_unpin(&seed, 0, &spelled, None, kunai_cli::now()).unwrap().encode();
    let c: kunai_core::records::Command = kunai_core::records::from_cbor_strict(&kunai_core::wire::CommandBody::decode(&cmd).unwrap().command).unwrap();
    assert_eq!(c.origin, b.base);

    // A command signed over a non-canonical origin string is refused.
    use kunai_core::records::Signed;
    let key = seed.pin_key(0);
    let raw = kunai_core::records::Command {
        schema: 2,
        op: "unpin".into(),
        origin: format!("{}/", b.base),
        pin: key.public().to_vec(),
        target: None,
        ts: kunai_cli::now(),
        sig: vec![],
    }
    .sign_with(&key);
    let body = kunai_core::wire::CommandBody { schema: 2, command: raw.encode() }.encode();
    assert_eq!(http().post(format!("{}/api/v1/unpin", b.base)).header("Accept", "application/json").body(body).send().unwrap().status(), 400);

    // A command from an older client (protocol 1, with no origin) gets a clear error.
    #[derive(serde::Serialize, serde::Deserialize, Clone)]
    struct Legacy {
        schema: u64,
        op: String,
        #[serde(with = "serde_bytes")]
        pin: Vec<u8>,
        target: Option<kunai_core::cids::Cid>,
        ts: u64,
        #[serde(with = "serde_bytes", default, skip_serializing_if = "Vec::is_empty")]
        sig: Vec<u8>,
    }
    let mut legacy = Legacy { schema: 1, op: "unpin".into(), pin: key.public().to_vec(), target: None, ts: kunai_cli::now(), sig: vec![] };
    let mut msg = b"kunai/v1/command\0".to_vec();
    msg.extend(kunai_core::records::to_cbor(&legacy));
    legacy.sig = key.sign(&msg).to_vec();
    let body = kunai_core::wire::CommandBody { schema: 1, command: kunai_core::records::to_cbor(&legacy) }.encode();
    let r = http().post(format!("{}/api/v1/unpin", b.base)).header("Accept", "application/json").body(body).send().unwrap();
    assert_eq!(r.status(), 400);
    let m = r.json::<serde_json::Value>().unwrap()["message"].as_str().unwrap().to_string();
    assert!(m.contains("older kunai"), "{m}");
    assert_eq!(code(&lb), 200);

    // B's owner, signing for B, can unpin there.
    let cmd = kunai_core::build::prepare_unpin(&seed, 0, &b.base, None, kunai_cli::now()).unwrap().encode();
    assert_eq!(http().post(format!("{}/api/v1/unpin", b.base)).header("Accept", "application/json").body(cmd).send().unwrap().status(), 200);
    assert_dead(&lb);
}

/// The counters say how busy an instance is: off unless asked for, and
/// never a pin, a path or an address.
#[test]
fn stats_are_off_by_default_and_name_routes_only() {
    let c = http();
    let srv = start(|_| {});
    assert_eq!(c.get(format!("{}/api/v1/stats", srv.base)).send().unwrap().status(), 404);
    let srv = start(|c| c.stats = true);
    let inst = Instance::new(&srv.base);
    let p = kunai_cli::publish_new(&inst, &Seed::generate(), b"x\n", meta_for("text", None), &[]).unwrap();
    assert_eq!(code(&p.address), 403);
    // Bodies are counted as they pass, and an answer keeps its length.
    let traffic = || -> (u64, u64) {
        let v: serde_json::Value = c.get(format!("{}/api/v1/stats", srv.base)).send().unwrap().json().unwrap();
        (v["bytes_in"].as_u64().unwrap(), v["bytes_out"].as_u64().unwrap())
    };
    let was = traffic();
    let r = c.post(format!("{}/api/v1/stage", srv.base)).body(vec![7u8; 5000]).send().unwrap();
    assert_eq!(r.status(), 400);
    let length: u64 = r.headers()["content-length"].to_str().unwrap().parse().unwrap();
    assert_eq!(r.bytes().unwrap().len() as u64, length);
    let now = traffic();
    assert_eq!((now.0 - was.0, now.1 - was.1), (5000, length));
    let t = c.get(format!("{}/api/v1/stats", srv.base)).send().unwrap().text().unwrap();
    let v: serde_json::Value = serde_json::from_str(&t).unwrap();
    assert_eq!(v["routes"]["POST /api/v1/publish"]["calls"], 1);
    assert_eq!(v["routes"]["GET /p/{*rest}"]["calls"], 1);
    assert_eq!(v["requests"], 4, "the probe, the publish, the page and the refused stage: {t}");
    assert!(!t.contains(&p.pin) && !t.contains("127.0.0.1"));
}

/// /healthz answers 200 while kunai can serve and accept writes: with only
/// Kubo down it is degraded, not dead (a restart would not help), and with
/// an index that takes no writes it is 503 (D129).
#[test]
fn healthz_is_200_with_only_kubo_down() {
    // A port nothing listens on.
    let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let srv = start(|c| c.kubo_api = Some(format!("http://{dead}")));
    let get = || {
        let r = http().get(operator(&srv.cfg)).send().unwrap();
        (r.status().as_u16(), r.json::<serde_json::Value>().unwrap())
    };
    let (status, v) = get();
    assert_eq!(status, 200, "{v}");
    assert_eq!((&v["ok"], &v["status"], &v["kubo"]), (&true.into(), &"degraded".into(), &"down".into()), "{v}");
    assert_eq!(v["degraded"], serde_json::json!(["kubo"]));
    // It does accept writes.
    let inst = Instance::new(&srv.base);
    kunai_cli::publish_new(&inst, &Seed::generate(), b"while Kubo is down", meta_for("text", None), &[]).unwrap();
    // Another process holds the index's write lock: kunai cannot write.
    let other = rusqlite::Connection::open(format!("{}/kunai.db", srv.cfg.data)).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let (status, v) = get();
    assert_eq!((status, &v["ok"], &v["status"], &v["index"]), (503, &false.into(), &"down".into(), &"down".into()), "{v}");
    other.execute_batch("ROLLBACK").unwrap();
    assert_eq!(get().0, 200);

    let whole = start(|c| c.kubo_api = None);
    let v: serde_json::Value = http().get(operator(&whole.cfg)).send().unwrap().json().unwrap();
    assert_eq!((&v["status"], &v["degraded"]), (&"ok".into(), &serde_json::json!([])), "{v}");
}
