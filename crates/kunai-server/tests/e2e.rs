//! End-to-end: a real kunai-server in-process, driven by the CLI library and
//! plain HTTP. With KUNAI_TEST_KUBO set (an offline Kubo RPC URL) the test
//! also checks pinning and IPNS in Kubo, and KUNAI_TEST_GATEWAY (that Kubo's
//! gateway) is used to verify pins with no kunai server involved.

use kunai_cli::{Gateway, Instance};
use kunai_core::fetch::{self, Source};
use kunai_core::keys::Seed;
use kunai_core::lang::meta_for;
use kunai_core::links::{self, Target};
use kunai_core::pinid::PinId;
use kunai_core::util::b64url;
use kunai_server::{AppState, Config, router};
use reqwest::blocking::Client;
use std::io::Write;
use std::sync::{Arc, Mutex, OnceLock};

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
    capture_logs();
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::for_tests(dir.path().to_str().unwrap(), std::env::var("KUNAI_TEST_KUBO").ok());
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
            axum::serve(l, router(st).into_make_service_with_connect_info::<std::net::SocketAddr>()).await.unwrap();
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

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Runtime::new().unwrap()
}

#[test]
fn end_to_end() {
    let logs = capture_logs();
    let cfgdir = tempfile::tempdir().unwrap();
    // SAFETY: set before any other thread of this test reads the environment.
    unsafe { std::env::set_var("KUNAI_CONFIG_DIR", cfgdir.path()) };
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let c = http();

    // --- Public pin: publish, raw fetch with provenance headers -------------
    let p = kunai_cli::publish_new(&inst, &seed, b"# Hello\n\nPublic text.\n", meta_for("markdown", Some("Hello".into())), false).unwrap();
    assert!(!p.private && p.browser_link.is_none());
    let r = c.get(&p.latest).send().unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(h(&r, "content-type"), "text/plain; charset=utf-8");
    assert_eq!(h(&r, "x-content-type-options"), "nosniff");
    assert_eq!(h(&r, "kunai-pin"), p.pin);
    assert_eq!(h(&r, "kunai-version"), p.version);
    assert_eq!(h(&r, "kunai-number"), "1; latest");
    assert_eq!(h(&r, "kunai-content"), p.content);
    assert_eq!(h(&r, "kunai-permalink"), format!("{}/v/{}", srv.base, p.version));
    assert_eq!(h(&r, "kunai-labels"), "");
    assert_eq!(h(&r, "referrer-policy"), "no-referrer");
    assert_eq!(h(&r, "vary"), "Accept");
    assert_eq!(h(&r, "cache-control"), "private, no-cache");
    assert_eq!(r.text().unwrap(), "# Hello\n\nPublic text.\n");
    let r = c.get(format!("{}/v/{}/raw", srv.base, p.version)).send().unwrap();
    assert_eq!(h(&r, "cache-control"), "public, max-age=31536000, immutable");
    let r = c.get(format!("{}/raw", p.latest)).send().unwrap();
    assert_eq!(h(&r, "cache-control"), "public, max-age=30");
    // A browser gets a page.
    let r = c.get(&p.latest).header("Accept", "text/html").send().unwrap();
    assert!(h(&r, "content-type").starts_with("text/html"));
    assert!(h(&r, "content-security-policy").contains("script-src 'self'"));
    // The CLI verifies everything itself.
    let l = links::parse(&p.latest).unwrap();
    let g = kunai_cli::get(&inst, &srv.base, &l).unwrap();
    assert_eq!((g.n, g.title.as_deref()), (1, Some("Hello")));

    // --- New version, history, version links ---------------------------------
    let pin = PinId::parse(&p.pin).unwrap();
    let p2 = kunai_cli::update(&inst, &seed, &pin, b"# Hello\n\nSecond.\n", None).unwrap();
    assert_eq!(p2.n, 2);
    let r = c.get(format!("{}/p/{}/v/1/raw", srv.base, p.pin)).send().unwrap();
    assert_eq!(h(&r, "kunai-number"), "1; latest=2");
    assert_eq!(h(&r, "cache-control"), "public, max-age=31536000, immutable");
    assert_eq!(r.text().unwrap(), "# Hello\n\nPublic text.\n");
    let hist = kunai_cli::history(&inst, &pin, None).unwrap();
    assert_eq!(hist.iter().map(|e| e.n).collect::<Vec<_>>(), vec![2, 1]);
    assert_eq!(hist[0].title.as_deref(), Some("Hello"), "update keeps metadata");

    // --- Conflicts and idempotency -----------------------------------------------
    let (idx, state, _, _) = kunai_cli::owned_state(&inst, &seed, &pin).unwrap();
    let d = kunai_core::build::Draft { text: b"third", meta: meta_for("text", None), private: false };
    let p3 = kunai_core::build::prepare_publish(&seed, idx, Some(&state), &d, kunai_cli::now()).unwrap();
    assert!(inst.publish(&p3).is_ok());
    assert!(inst.publish(&p3).is_ok(), "posting the same records twice is a no-op");
    let stale = kunai_core::build::prepare_publish(&seed, idx, Some(&state), &kunai_core::build::Draft { text: b"other", ..d }, kunai_cli::now()).unwrap();
    match inst.publish(&stale) {
        Err(kunai_cli::PublishError::Conflict(v)) => assert_eq!(v["current"]["n"], 3),
        other => panic!("expected conflict, got {other:?}"),
    }
    let again = kunai_core::build::prepare_publish(&seed, idx, None, &kunai_core::build::Draft { text: b"x", meta: meta_for("text", None), private: false }, kunai_cli::now()).unwrap();
    assert!(matches!(inst.publish(&again), Err(kunai_cli::PublishError::Conflict(_))), "n=1 on an existing pin");

    // --- Bad writes are rejected ----------------------------------------------------
    let post = |body: Vec<u8>| c.post(format!("{}/api/v1/publish", srv.base)).body(body).send().unwrap().status().as_u16();
    let fresh = Seed::generate();
    let good = kunai_core::build::prepare_publish(&fresh, 0, None, &kunai_core::build::Draft { text: b"ok", meta: meta_for("text", None), private: false }, kunai_cli::now()).unwrap();
    let mut b = good.body.clone();
    b.content = Some(b"tampered".to_vec());
    assert_eq!(post(b.encode()), 400, "content that does not match its CID");
    let mut b = good.body.clone();
    let mut v = b.version.clone().unwrap();
    let last = v.len() - 1;
    v[last] ^= 1;
    b.version = Some(v);
    assert_eq!(post(b.encode()), 400, "a bad signature");
    let mut b = good.body.clone();
    b.ipns = kunai_core::ipns::IpnsRecord::sign(&fresh.pin_key(1), &good.head_cid, 1, kunai_cli::now() + 1000, 1).encode();
    assert_eq!(post(b.encode()), 400, "an IPNS record signed by another key");
    assert_eq!(post(b"not cbor".to_vec()), 400);
    let bin = kunai_core::build::prepare_publish(&fresh, 2, None, &kunai_core::build::Draft { text: b"ok", meta: meta_for("text", None), private: false }, kunai_cli::now()).unwrap();
    let mut b = bin.body.clone();
    b.content = Some(vec![0xff, 0xfe, 0]);
    assert_eq!(post(b.encode()), 400);

    // --- Private pin: key in the link ----------------------------------------------
    let secret = "fn secret() -> u32 { 42 }\n";
    let q = kunai_cli::publish_new(&inst, &seed, secret.as_bytes(), meta_for("rust", Some("Secret".into())), true).unwrap();
    assert!(q.private && q.link.contains("?k=") && q.browser_link.as_ref().unwrap().contains("#k="));
    let r = c.get(&q.latest).send().unwrap();
    assert_eq!(r.status(), 403, "no key, no text");
    let r = c.get(&q.link).send().unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(h(&r, "cache-control"), "no-store", "keyed responses are never cacheable");
    assert_eq!(r.text().unwrap(), secret);
    let r = c.get(&q.link).header("Accept", "text/html").send().unwrap();
    assert_eq!((r.status().as_u16(), h(&r, "cache-control")), (200, "no-store"));
    let r = c.get(format!("{}/raw?k={}", q.latest, b64url(&[7u8; 32]))).send().unwrap();
    assert_eq!(r.status(), 403, "wrong key");
    let ql = links::parse(&q.link).unwrap();
    let old_key = ql.key.unwrap();
    let qpin = PinId::parse(&q.pin).unwrap();
    assert_eq!(kunai_cli::get(&inst, &srv.base, &ql).unwrap().text, secret);
    // Private metadata never reaches the index.
    let info = inst.pin_info(&qpin).unwrap();
    assert!(info["versions"][0]["title"].is_null() && info["versions"][0]["lang"].is_null());

    // New version of the private pin keeps the share link.
    let q2 = kunai_cli::update(&inst, &seed, &qpin, b"fn secret() -> u32 { 43 }\n", None).unwrap();
    assert_eq!(kunai_cli::get(&inst, &srv.base, &ql).unwrap().text, "fn secret() -> u32 { 43 }\n");
    let g = kunai_cli::get(&inst, &srv.base, &ql).unwrap();
    assert_eq!((g.title.as_deref(), g.lang.as_deref()), (Some("Secret"), Some("rust")), "metadata decrypted and kept");

    // --- Revocation ------------------------------------------------------------------
    let before: Vec<_> = kunai_cli::history(&inst, &qpin, Some(&old_key)).unwrap();
    let rev = kunai_cli::revoke(&inst, &seed, &qpin).unwrap();
    let nl = links::parse(&rev.link).unwrap();
    let new_key = nl.key.unwrap();
    assert_ne!(new_key, old_key);
    assert_eq!(c.get(&q.link).send().unwrap().status(), 403, "old share link fails on the server");
    assert!(kunai_cli::get(&inst, &srv.base, &ql).is_err(), "old key fails client-side too");
    assert_eq!(c.get(&rev.link).send().unwrap().text().unwrap(), "fn secret() -> u32 { 43 }\n");
    let after = kunai_cli::history(&inst, &qpin, Some(&new_key)).unwrap();
    for (a, b) in before.iter().zip(&after) {
        assert_eq!((&a.version, &a.content), (&b.version, &b.content), "version and content CIDs unchanged");
    }
    // Permanent link of version 1 with the new key.
    let v1 = format!("{}/v/{}/raw?k={}", srv.base, after.last().unwrap().version, b64url(&new_key));
    assert_eq!(c.get(&v1).send().unwrap().text().unwrap(), secret);
    // A version published after the revoke is unreadable with the old key.
    kunai_cli::update(&inst, &seed, &qpin, b"after revoke\n", None).unwrap();
    assert_eq!(c.get(&rev.link).send().unwrap().text().unwrap(), "after revoke\n");
    assert_eq!(c.get(&q.link).send().unwrap().status(), 403);
    let (_, head, v3) = fetch::latest(&inst, &qpin, kunai_cli::now()).unwrap();
    let content = inst.block(&v3.content).unwrap();
    assert!(kunai_core::verify::open_version(&head, &old_key, &v3, &content).is_err());
    let ck0 = seed.content_key(kunai_cli::index_of(&seed, &qpin).unwrap(), 0);
    assert!(kunai_core::verify::open_with_content_key(&v3, &ck0, &content).is_err(), "epoch 0 key cannot read epoch 1");
    let _ = q2;

    // --- Aliases ---------------------------------------------------------------------
    let a = inst.alias(&pin).unwrap();
    let r = c.get(&a).send().unwrap();
    assert_eq!((r.status().as_u16(), h(&r, "location")), (302, format!("/p/{}", p.pin).as_str()));
    let r = c.get(format!("{a}?k={}", b64url(&new_key))).send().unwrap();
    assert_eq!(h(&r, "cache-control"), "no-store");

    // --- Kubo: pinned, IPNS resolves, verifiable with no kunai server ---------------
    if let Some(k) = kubo() {
        let rt = rt();
        assert!(rt.block_on(k.is_pinned(&p2.version)).unwrap());
        assert!(rt.block_on(k.is_pinned(&q.content)).unwrap());
        if let Ok(gw) = std::env::var("KUNAI_TEST_GATEWAY") {
            let g = Gateway::new(&gw);
            let got = kunai_cli::get(&g, &srv.base, &nl).unwrap();
            assert_eq!(got.text, "after revoke\n");
            assert!(kunai_cli::get(&g, &srv.base, &ql).is_err());
            let pubg = kunai_cli::get(&g, &srv.base, &links::parse(&p.latest).unwrap()).unwrap();
            assert_eq!(pubg.n, 3);
        }
    }

    // --- Unpin -----------------------------------------------------------------------
    let r = kunai_cli::unpin(&inst, &seed, &pin, Some(1)).unwrap();
    assert_eq!(r["removed"], p.version);
    assert_eq!(c.get(format!("{}/v/{}/raw", srv.base, p.version)).send().unwrap().status(), 410);
    assert_eq!(c.get(format!("{}/api/v1/blocks/{}", srv.base, p.content)).send().unwrap().status(), 404);
    assert_eq!(c.get(format!("{}/api/v1/blocks/{}", srv.base, p.version)).send().unwrap().status(), 200, "the version record stays");
    let hist = kunai_cli::history(&inst, &pin, None).unwrap();
    assert_eq!(hist.iter().map(|e| (e.n, e.available)).collect::<Vec<_>>(), vec![(3, true), (2, true), (1, false)]);
    if let Some(k) = kubo() {
        assert!(!rt().block_on(k.is_pinned(&p.content)).unwrap(), "unpinned from Kubo");
    }
    // A stale unpin command is refused.
    let idx = kunai_cli::index_of(&seed, &pin).unwrap();
    let old = kunai_core::build::prepare_unpin(&seed, idx, None, kunai_cli::now() - 600).encode();
    assert!(inst.unpin(old).is_err());
    // Someone else's key cannot unpin.
    let forged = kunai_core::build::prepare_unpin(&Seed::generate(), idx, None, kunai_cli::now());
    assert!(inst.unpin(forged.encode()).is_err());
    kunai_cli::unpin(&inst, &seed, &pin, None).unwrap();
    assert_eq!(c.get(&p.latest).send().unwrap().status(), 410);
    assert_eq!(c.get(format!("{}/api/v1/blocks/{}", srv.base, p2.version)).send().unwrap().status(), 404);
    assert_eq!(c.get(&a).send().unwrap().status(), 404, "aliases go with the pin");

    // --- Denylist ----------------------------------------------------------------------
    let d = kunai_cli::publish_new(&inst, &seed, b"to be denied", meta_for("text", None), false).unwrap();
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &d.pin, "test")).unwrap();
    assert_eq!(c.get(&d.latest).send().unwrap().status(), 451);
    let dpin = PinId::parse(&d.pin).unwrap();
    assert!(kunai_cli::update(&inst, &seed, &dpin, b"again", None).is_err(), "denied pins cannot be re-published");
    let e = kunai_cli::publish_new(&inst, &seed, b"denied by content", meta_for("text", None), false).unwrap();
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &e.content, "test")).unwrap();
    assert_eq!(c.get(&e.latest).send().unwrap().status(), 451);
    assert_eq!(c.get(format!("{}/api/v1/blocks/{}", srv.base, e.content)).send().unwrap().status(), 451);

    // --- Secrets never stored or logged ---------------------------------------------------
    let qidx = kunai_cli::index_of(&seed, &qpin).unwrap();
    let mut secrets: Vec<Vec<u8>> = vec![seed.as_bytes().to_vec(), seed.to_text().into_bytes(), b64url(seed.as_bytes()).into_bytes()];
    for g in 0..=1 {
        let lk = seed.link_key(qidx, g);
        let ck = seed.content_key(qidx, g);
        secrets.extend([lk.to_vec(), b64url(&lk).into_bytes(), ck.to_vec(), b64url(&ck).into_bytes()]);
    }
    secrets.push(kunai_core::keys::hkdf32(seed.as_bytes(), &kunai_core::keys::info_pin(qidx)).to_vec());
    secrets.push(secret.as_bytes().to_vec());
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
    assert!(String::from_utf8_lossy(&log).contains("GET /p/"), "requests are logged, without query strings");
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
        let p = kunai_core::build::prepare_publish(&seed, i, None, &kunai_core::build::Draft { text: b"x", meta: meta_for("text", None), private: false }, kunai_cli::now()).unwrap();
        codes.push(c.post(format!("{}/api/v1/publish", srv.base)).body(p.body.encode()).send().unwrap().status().as_u16());
    }
    assert_eq!(codes, vec![201, 201, 201, 429, 429]);
}

#[test]
fn reindex_rebuilds_the_index() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let mk = |i: u64, private: bool, prev: Option<&kunai_core::verify::PinState>, t: &'static [u8]| {
        kunai_core::build::prepare_publish(&seed, i, prev, &kunai_core::build::Draft { text: t, meta: meta_for("markdown", Some("T".into())), private }, kunai_cli::now()).unwrap()
    };
    let a = mk(0, false, None, b"a1");
    inst.publish(&a).unwrap();
    let st = fetch::latest(&inst, &a.pin, kunai_cli::now()).unwrap().0;
    inst.publish(&mk(0, false, Some(&st), b"a2")).unwrap();
    let b = mk(1, true, None, b"b1");
    inst.publish(&b).unwrap();
    let before_a = inst.pin_info(&a.pin).unwrap();
    let before_b = inst.pin_info(&b.pin).unwrap();
    // Wipe the index tables and rebuild them from the block store.
    {
        let db = kunai_server::db::Db::open(&format!("{}/kunai.db", srv.cfg.data)).unwrap();
        db.conn().execute_batch("DELETE FROM versions; DELETE FROM blocks; DELETE FROM pins;").unwrap();
    }
    assert_eq!(http().get(format!("{}/p/{}", srv.base, a.pin)).send().unwrap().status(), 404);
    rt().block_on(kunai_server::admin::reindex(srv.cfg.clone())).unwrap();
    let after_a = inst.pin_info(&a.pin).unwrap();
    let after_b = inst.pin_info(&b.pin).unwrap();
    for k in ["head", "version", "latest", "seq", "private", "generation", "versions"] {
        assert_eq!(before_a[k], after_a[k], "{k}");
        assert_eq!(before_b[k], after_b[k], "{k}");
    }
    let l = links::format(&srv.base, &Target::Latest(b.pin), b.link_key.as_ref(), false);
    assert_eq!(http().get(&l).send().unwrap().text().unwrap(), "b1");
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
    let put = |p: &KeychainPut| c.put(format!("{}/api/v1/keychain", srv.base)).body(p.encode()).send().unwrap();
    let get = |k: &KeychainKeys, ts: u64| {
        c.get(format!("{}/api/v1/keychain", srv.base))
            .header("Kunai-Credential", b64url(&cred))
            .header("Kunai-Time", ts.to_string())
            .header("Kunai-Signature", b64url(&sign_get(k, &cred, ts)))
            .send()
            .unwrap()
    };
    assert_eq!(get(&keys, now).status(), 401);
    let r = put(&KeychainPut::new(&keys, &cred, seal(&keys, &cred, seed.as_bytes(), 3), 0, now));
    assert_eq!(r.status(), 201);
    // Read it back and unwrap the seed, as a second device would.
    let r = get(&keys, now);
    assert_eq!((r.status().as_u16(), h(&r, "cache-control")), (200, "no-store"));
    let v: serde_json::Value = r.json().unwrap();
    let data = kunai_core::util::from_b64url(v["data"].as_str().unwrap()).unwrap();
    let kc = open(&keys, &cred, &data).unwrap();
    assert_eq!((kc.seed.as_slice(), kc.next), (seed.as_bytes().as_slice(), 3));
    // Another passkey can neither read nor replace it.
    let other = KeychainKeys::from_prf(&[7u8; 32]).unwrap();
    assert_eq!(get(&other, now).status(), 401);
    assert_eq!(put(&KeychainPut::new(&other, &cred, seal(&other, &cred, &[0; 32], 0), 1, now)).status(), 401);
    assert_eq!(put(&KeychainPut::new(&other, &cred, seal(&other, &cred, &[0; 32], 0), 0, now)).status(), 401);
    // A stale signature is refused.
    assert_eq!(get(&keys, now - 1000).status(), 401);
    // Compare-and-swap: writing from an old version conflicts.
    assert_eq!(put(&KeychainPut::new(&keys, &cred, seal(&keys, &cred, seed.as_bytes(), 4), 1, now)).status(), 200);
    let r = put(&KeychainPut::new(&keys, &cred, seal(&keys, &cred, seed.as_bytes(), 9), 1, now));
    assert_eq!(r.status(), 409);
    let v: serde_json::Value = r.json().unwrap();
    assert_eq!(v["current"]["version"], 2);
}

/// Milestone 5, server side: the pin page and the static assets.
#[test]
fn pin_pages() {
    use kunai_core::build::{Draft, prepare_publish};
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let c = http();
    let seed = Seed::generate();
    let page = |url: &str| c.get(url).header("Accept", "text/html").send().unwrap();
    let csp = kunai_server::headers::CSP;
    assert!(!csp.contains("'unsafe-inline'") && !csp.contains("'unsafe-eval'"), "{csp}");

    // A public Markdown pin with hostile HTML in it.
    let md = "# Hello\n\nSome *text*. <script>alert(1)</script> <img src=x onerror=alert(2)>\n\n[js](javascript:alert(3))\n\n```rust\nfn main() {}\n```\n";
    let d = Draft { text: md.as_bytes(), meta: meta_for("markdown", Some("Demo <b>title</b>".into())), private: false };
    let p1 = prepare_publish(&seed, 0, None, &d, kunai_cli::now()).unwrap();
    inst.publish(&p1).unwrap();
    let pin = p1.pin.to_string();
    let latest = format!("{}/p/{pin}", srv.base);
    let r = page(&latest);
    assert_eq!(r.status(), 200);
    assert_eq!(h(&r, "content-type"), "text/html; charset=utf-8");
    assert_eq!((h(&r, "cache-control"), h(&r, "vary")), ("private, no-cache", "Accept"));
    assert_eq!(h(&r, "content-security-policy"), csp);
    assert_eq!(h(&r, "referrer-policy"), "no-referrer");
    let html = r.text().unwrap();
    assert!(html.contains("<h1>Hello</h1>") && html.contains("<em>text</em>"), "markdown rendered");
    assert!(html.contains("hl-rust"), "code highlighted on the server");
    for bad in ["<script>alert", "onerror", "javascript:", "<img", "<b>title"] {
        assert!(!html.contains(bad), "{bad} reached the page");
    }
    assert!(html.contains("Demo &lt;b&gt;title&lt;/b&gt;"), "title escaped");
    assert!(!html.contains("<script>") || html.matches("<script").count() == 1, "only the app script tag");
    assert!(!html.contains(r#"id="newer""#), "latest has no newer-version note");
    // Raw is still the exact bytes, as plain text.
    let raw = c.get(&latest).send().unwrap();
    assert_eq!((h(&raw, "content-type"), h(&raw, "x-content-type-options")), ("text/plain; charset=utf-8", "nosniff"));
    assert_eq!(raw.text().unwrap(), md);

    // Version 2: the old version's page points at the latest.
    let (_, state, _, _) = kunai_cli::owned_state(&inst, &seed, &p1.pin).unwrap();
    let d2 = Draft { text: b"# Hello again\n", meta: meta_for("markdown", Some("Demo".into())), private: false };
    let p2 = prepare_publish(&seed, 0, Some(&state), &d2, kunai_cli::now()).unwrap();
    inst.publish(&p2).unwrap();
    let old = page(&format!("{latest}/v/1")).text().unwrap();
    assert!(old.contains(r#"id="newer""#) && old.contains(&format!(r#"href="/p/{pin}""#)), "old version links to latest");
    assert!(old.contains("Version 1 of 2"));
    let new = page(&latest).text().unwrap();
    assert!(!new.contains(r#"id="newer""#) && new.contains("Version 2 of 2") && new.contains("Hello again"));
    let (i2, i1) = (new.find(&format!(r#"href="/p/{pin}/v/2""#)).unwrap(), new.find(&format!(r#"href="/p/{pin}/v/1""#)).unwrap());
    assert!(i2 < i1, "history lists both, newest first");
    let perm = page(&format!("{}/v/{}", srv.base, p1.version_cid)).text().unwrap();
    assert!(perm.contains("<h1>Hello</h1>") && perm.contains(r#"id="newer""#), "permanent link page");

    // A private pin: nothing readable without the key, rendered with ?k=,
    // and the key is never written into the page.
    let secret = "# Launch plan\n\nShip on Tuesday.\n";
    let d = Draft { text: secret.as_bytes(), meta: meta_for("markdown", Some("Secret title".into())), private: true };
    let q = prepare_publish(&seed, 1, None, &d, kunai_cli::now()).unwrap();
    inst.publish(&q).unwrap();
    let key = b64url(&q.link_key.unwrap());
    let purl = format!("{}/p/{}", srv.base, q.pin);
    let r = page(&purl);
    assert_eq!(r.status(), 200);
    let locked = r.text().unwrap();
    assert!(locked.contains(r#"id="locked""#));
    for leak in ["Launch plan", "Tuesday", "Secret title"] {
        assert!(!locked.contains(leak), "{leak} visible without the key");
    }
    let r = page(&format!("{purl}?k={key}"));
    assert_eq!((r.status().as_u16(), h(&r, "cache-control")), (200, "no-store"));
    let open = r.text().unwrap();
    assert!(open.contains("<h1>Launch plan</h1>") && open.contains("Secret title"));
    assert!(!open.contains(&key), "the key is not written into the page");
    let r = page(&format!("{purl}?k={}", b64url(&[7u8; 32])));
    assert_eq!((r.status().as_u16(), h(&r, "cache-control")), (403, "no-store"));
    let logs = String::from_utf8_lossy(&capture_logs().lock().unwrap()).to_string();
    assert!(logs.contains(&format!("/p/{}?…", q.pin)), "keyed page requests are logged without their query");
    assert!(!logs.contains(&key), "a link key reached the logs");

    // Assets: one build directory, immutable; other builds and the
    // unversioned path are served uncached; unknown files 404.
    let build = kunai_server::pages::build_id();
    assert!(new.contains(&format!("/static/{build}/app.js")));
    let r = c.get(format!("{}/static/{build}/app.js", srv.base)).send().unwrap();
    assert_eq!((r.status().as_u16(), h(&r, "cache-control"), h(&r, "content-type")), (200, "public, max-age=31536000, immutable", "text/javascript; charset=utf-8"));
    let r = c.get(format!("{}/static/0000000000000000/app.js", srv.base)).send().unwrap();
    assert_eq!((r.status().as_u16(), h(&r, "cache-control")), (200, "no-cache"));
    let r = c.get(format!("{}/static/{build}/kunai_render_wasm_bg.wasm", srv.base)).send().unwrap();
    assert_eq!((r.status().as_u16(), h(&r, "content-type")), (200, "application/wasm"));
    assert!(c.get(format!("{}/static/{build}/hl.css", srv.base)).send().unwrap().text().unwrap().contains(".hl-"));
    assert!(c.get(format!("{}/static/{build}/editor.js.licenses.txt", srv.base)).send().unwrap().text().unwrap().contains("@codemirror/view"));
    assert_eq!(c.get(format!("{}/static/{build}/../Cargo.toml", srv.base)).send().unwrap().status(), 404);
    assert_eq!(c.get(format!("{}/static/{build}/nope.js", srv.base)).send().unwrap().status(), 404);
    // Editor and "your pins" pages load the same build.
    for p in ["/", "/me"] {
        let r = page(&format!("{}{p}", srv.base));
        assert_eq!(r.status(), 200);
        assert!(r.text().unwrap().contains(&format!("/static/{build}/app.js")));
    }
}
