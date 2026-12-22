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
use kunai_server::{AppState, Config};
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

/// Wait until nothing is queued for Kubo (D122).
fn kubo_done(base: &str) {
    let c = reqwest::blocking::Client::new();
    for _ in 0..1200 {
        let h: serde_json::Value = c.get(format!("{base}/healthz")).send().unwrap().json().unwrap();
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
    let content = inst.block(&v3.body_cid()).unwrap();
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
        kubo_done(&srv.base);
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
        kubo_done(&srv.base);
        assert!(!rt().block_on(k.is_pinned(&p.content)).unwrap(), "unpinned from Kubo");
    }
    // A stale unpin command is refused.
    let idx = kunai_cli::index_of(&seed, &pin).unwrap();
    let old = kunai_core::build::prepare_unpin(&seed, idx, &srv.base, None, kunai_cli::now() - 600).unwrap().encode();
    assert!(inst.unpin(old).is_err());
    // Someone else's key cannot unpin.
    let forged = kunai_core::build::prepare_unpin(&Seed::generate(), idx, &srv.base, None, kunai_cli::now()).unwrap();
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
    // Version 3 repeats version 1's text, then version 1 is unpinned: its
    // content block is still in the store (version 3 uses it), so only the
    // tombstone tells reindex that version 1 was removed.
    let st = fetch::latest(&inst, &a.pin, kunai_cli::now()).unwrap().0;
    inst.publish(&mk(0, false, Some(&st), b"a1")).unwrap();
    kunai_cli::unpin(&inst, &seed, &a.pin, Some(1)).unwrap();
    let b = mk(1, true, None, b"b1");
    inst.publish(&b).unwrap();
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
    assert_eq!(http().get(format!("{}/p/{}", srv.base, a.pin)).send().unwrap().status(), 404);
    rt().block_on(kunai_server::admin::reindex(srv.cfg.clone())).unwrap();
    let after_a = inst.pin_info(&a.pin).unwrap();
    let after_b = inst.pin_info(&b.pin).unwrap();
    for k in ["head", "version", "latest", "seq", "private", "generation", "versions"] {
        assert_eq!(before_a[k], after_a[k], "{k}");
        assert_eq!(before_b[k], after_b[k], "{k}");
    }
    assert_eq!(refs_before, refs(), "references rebuilt");
    assert_eq!(after_a["versions"][2]["removed"], true, "version 1 stays removed");
    assert_eq!(http().get(format!("{}/p/{}/v/3/raw", srv.base, a.pin)).send().unwrap().text().unwrap(), "a1");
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
    assert!(html.contains(r#"<span class="hl-k">fn</span>"#), "code highlighted on the server");
    for bad in ["<script>alert", "onerror", "javascript:", "<img", "<b>title"] {
        assert!(!html.contains(bad), "{bad} reached the page");
    }
    assert!(html.contains("Demo &lt;b&gt;title&lt;/b&gt;"), "title escaped");
    assert!(!html.contains("<script>") && html.matches("<script").count() == html.matches(r#"src="/static/"#).count(), "only kunai's own scripts, by address");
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
    assert!(old.contains(r#"data-n="1""#));
    let new = page(&latest).text().unwrap();
    assert!(!new.contains(r#"id="newer""#) && new.contains(r#"data-n="2""#) && new.contains("Hello again"));
    let (i2, i1) = (new.find(r#"<li data-n="2""#).unwrap(), new.find(&format!(r#"href="/p/{pin}/v/1""#)).unwrap());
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
    for path in ["publish", "revoke", "unpin", "have", "stage", "usage", "claim"] {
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
    let prep = |i: u64, n: usize| {
        kunai_core::build::prepare_publish(&seed, i, None, &kunai_core::build::Draft { text: &vec![b'x'; n], meta: meta_for("text", None), private: false }, kunai_cli::now()).unwrap()
    };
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
        kunai_cli::publish_new(&inst, &seed, format!("{i}\n").as_bytes(), meta_for("text", None), false).unwrap();
    }
    let srv = start(|c| {
        c.rate_ip_burst = 1.0;
        c.rate_ip_per_min = 0.001;
    });
    let inst = Instance::new(&srv.base);
    kunai_cli::publish_new(&inst, &seed, b"a\n", meta_for("text", None), false).unwrap();
    let t = std::time::Instant::now();
    let e = kunai_cli::publish_new(&inst, &seed, b"b\n", meta_for("text", None), false).unwrap_err().to_string();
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
    for path in ["revoke", "unpin"] {
        assert_eq!(c.post(format!("{}/api/v1/{path}", srv.base)).body(vec![1u8; 10]).send().unwrap().status(), 429);
    }
    let r = c.post(format!("{}/api/v1/alias", srv.base)).json(&serde_json::json!({ "pin": "x" })).send().unwrap();
    assert_eq!(r.status(), 429);
}

#[test]
fn client_address_from_a_trusted_header_and_ipv6_by_64() {
    assert_eq!(kunai_server::api::bucket_key("2001:db8:1:2:aaaa::1".parse().unwrap()), "2001:db8:1:2::/64");
    assert_eq!(kunai_server::api::bucket_key("::ffff:192.0.2.7".parse().unwrap()), "192.0.2.7");
    assert_eq!(kunai_server::api::bucket_key("192.0.2.7".parse().unwrap()), "192.0.2.7");
    let srv = start(|c| {
        c.rate_ip_burst = 2.0;
        c.rate_ip_per_min = 0.0001;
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

#[test]
fn keys_on_any_route_are_never_cached() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let p = kunai_cli::publish_new(&inst, &Seed::generate(), b"public\n", meta_for("text", None), false).unwrap();
    let c = http();
    let key = "A".repeat(43);
    let page = c.get(&srv.base).send().unwrap().text().unwrap();
    let app = page.split('"').find(|s| s.starts_with("/static/") && s.ends_with("/app.js")).unwrap().to_string();
    for (path, cached) in [
        (format!("/api/v1/blocks/{}", p.content), "public, max-age=31536000, immutable"),
        (format!("/api/v1/pins/{}", p.pin), "public, max-age=5"),
        (format!("/api/v1/ipns/{}", p.pin), "public, max-age=5"),
        (app.clone(), "public, max-age=31536000, immutable"),
    ] {
        let r = c.get(format!("{}{path}", srv.base)).send().unwrap();
        assert_eq!(h(&r, "cache-control"), cached, "{path} without a key");
        for q in [format!("?k={key}"), format!("?x=1&k={key}"), "?k".to_string()] {
            let r = c.get(format!("{}{path}{q}", srv.base)).send().unwrap();
            assert_eq!(h(&r, "cache-control"), "no-store", "{path}{q}");
        }
    }
    // Since D62 any query string makes a response uncacheable, key or not.
    let r = c.get(format!("{}/api/v1/blocks/{}?bk=1", srv.base, p.content)).send().unwrap();
    assert_eq!(h(&r, "cache-control"), "no-store");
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
    let mut buf = [0u8; 64];
    let n = s.read(&mut buf).unwrap();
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
                axum::routing::post(move |axum::extract::Path(zone): axum::extract::Path<String>, headers: axum::http::HeaderMap, body: axum::Json<serde_json::Value>| {
                    let s2 = s2.clone();
                    async move {
                        assert_eq!(zone, "zone1");
                        assert_eq!(headers.get("authorization").unwrap(), "Bearer tok");
                        for f in body["files"].as_array().unwrap() {
                            s2.lock().unwrap().push(f.as_str().unwrap().to_string());
                        }
                        axum::Json(serde_json::json!({ "success": true }))
                    }
                }),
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
    let p1 = kunai_cli::publish_new(&inst, &seed, b"one\n", meta_for("text", None), false).unwrap();
    let pin = PinId::parse(&p1.pin).unwrap();
    let head1 = inst.pin_info(&pin).unwrap()["head"].as_str().unwrap().to_string();
    let p2 = kunai_cli::update(&inst, &seed, &pin, b"two\n", None).unwrap();
    let latest = |pin: &str| vec![format!("{b}/p/{pin}/raw"), format!("{b}/api/v1/pins/{pin}"), format!("{b}/api/v1/ipns/{pin}")];
    let mut want = latest(&p1.pin);
    want.push(format!("{b}/api/v1/blocks/{head1}"));
    wait_for(&seen, &want);
    // Unpinning version 1: every URL that served its bytes.
    seen.lock().unwrap().clear();
    kunai_cli::unpin(&inst, &seed, &pin, Some(1)).unwrap();
    let v1 = [format!("{b}/v/{}/raw", p1.version), format!("{b}/p/{}/v/1/raw", p1.pin), format!("{b}/api/v1/blocks/{}", p1.version), format!("{b}/api/v1/blocks/{}", p1.content)];
    wait_for(&seen, &v1);
    // Denying (an operator command, which must not exit before the purge is sent).
    seen.lock().unwrap().clear();
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &p2.version, "test")).unwrap();
    let got = seen.lock().unwrap().clone();
    for w in [format!("{b}/v/{}/raw", p2.version), format!("{b}/p/{}/v/2/raw", p2.pin), format!("{b}/api/v1/blocks/{}", p2.content), format!("{b}/p/{}/raw", p2.pin)] {
        assert!(got.contains(&w), "deny did not purge {w}: {got:?}");
    }
    // Whole pin.
    seen.lock().unwrap().clear();
    kunai_cli::unpin(&inst, &seed, &pin, None).unwrap();
    let mut want = latest(&p1.pin);
    want.extend([format!("{b}/v/{}/raw", p2.version), format!("{b}/p/{}/v/2/raw", p2.pin), format!("{b}/api/v1/blocks/{}", p2.content)]);
    wait_for(&seen, &want);
}

#[test]
fn denylist_covers_every_path() {
    let srv = start(|_| {});
    let b = srv.base.clone();
    let inst = Instance::new(&b);
    let seed = Seed::generate();
    let c = http();
    let code = |u: String| c.get(&u).send().unwrap().status().as_u16();
    let p1 = kunai_cli::publish_new(&inst, &seed, b"first\n", meta_for("text", Some("Title one".into())), false).unwrap();
    let pin = PinId::parse(&p1.pin).unwrap();
    let p2 = kunai_cli::update(&inst, &seed, &pin, b"second\n", None).unwrap();
    let alias = inst.alias(&pin).unwrap();

    // Deny version 1 by its version CID: its content goes with it.
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &p1.version, "takedown")).unwrap();
    for u in [format!("{b}/v/{}", p1.version), format!("{b}/v/{}/raw", p1.version), format!("{b}/p/{}/v/1", p1.pin), format!("{b}/p/{}/v/1/raw", p1.pin), format!("{b}/api/v1/blocks/{}", p1.version), format!("{b}/api/v1/blocks/{}", p1.content)] {
        assert_eq!(code(u.clone()), 451, "{u}");
    }
    assert_eq!(code(format!("{b}/p/{}/raw", p1.pin)), 200, "version 2 is not denied");
    let info = inst.pin_info(&pin).unwrap();
    let v1 = info["versions"].as_array().unwrap().iter().find(|v| v["n"] == 1).unwrap();
    assert_eq!((v1["denied"].as_bool(), v1["title"].is_null()), (Some(true), true), "{v1}");

    // Deny the whole pin: nothing of it is served, nothing new is accepted.
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &p1.pin, "takedown")).unwrap();
    for u in [format!("{b}/p/{}", p1.pin), format!("{b}/p/{}/raw", p1.pin), format!("{b}/v/{}/raw", p2.version), format!("{b}/api/v1/pins/{}", p1.pin), format!("{b}/api/v1/ipns/{}", p1.pin), format!("{b}/api/v1/blocks/{}", p2.content)] {
        assert_eq!(code(u.clone()), 451, "{u}");
    }
    let r = reqwest::blocking::get(&alias).unwrap();
    assert_eq!(r.status(), 451, "alias");
    assert!(kunai_cli::update(&inst, &seed, &pin, b"third\n", None).is_err());
    let r = c.post(format!("{b}/api/v1/alias")).json(&serde_json::json!({ "pin": p1.pin })).send().unwrap();
    assert_eq!(r.status(), 451, "new alias for a denied pin");

    // Revoking a denied private pin is refused too.
    let q = kunai_cli::publish_new(&inst, &seed, b"private\n", meta_for("text", None), true).unwrap();
    let qpin = PinId::parse(&q.pin).unwrap();
    // Signed before the deny (a client that already had the state), posted after.
    let (index, state, _, _) = kunai_cli::owned_state(&inst, &seed, &qpin).unwrap();
    let rv = kunai_core::build::prepare_revoke(&seed, index, &state, kunai_cli::now()).unwrap();
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &q.pin, "takedown")).unwrap();
    let r = c.post(format!("{b}/api/v1/revoke")).body(rv.body.encode()).send().unwrap();
    assert_eq!(r.status(), 451, "revoke of a denied pin");
}

#[test]
fn backup_and_restore() {
    let srv = start(|_| {});
    let b = srv.base.clone();
    let inst = Instance::new(&b);
    let seed = Seed::generate();
    let p = kunai_cli::publish_new(&inst, &seed, b"keep me\n", meta_for("text", None), true).unwrap();
    let pin = PinId::parse(&p.pin).unwrap();
    kunai_cli::update(&inst, &seed, &pin, b"keep me too\n", None).unwrap();
    let alias = inst.alias(&pin).unwrap();
    let pubp = kunai_cli::publish_new(&inst, &seed, b"public\n", meta_for("text", None), false).unwrap();
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &pubp.pin, "test")).unwrap();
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
    cfg2.data = srv2_dir.path().to_str().unwrap().to_string();
    rt().block_on(kunai_server::admin::restore(cfg2.clone(), &dir, false)).unwrap();
    assert!(rt().block_on(kunai_server::admin::restore(cfg2.clone(), &dir, false)).is_err(), "restore over an existing index needs --force");
    // A corrupted block in the backup is caught.
    let victim = std::fs::read_dir(bk.path().join("store/blocks")).unwrap().next().unwrap().unwrap().path();
    let good = std::fs::read(&victim).unwrap();
    std::fs::write(&victim, b"tampered").unwrap();
    assert!(rt().block_on(kunai_server::admin::restore(cfg2.clone(), &dir, true)).is_err());
    std::fs::write(&victim, good).unwrap();
    rt().block_on(kunai_server::admin::restore(cfg2.clone(), &dir, true)).unwrap();

    let srv2 = start(move |c| c.data = cfg2.data.clone());
    let b2 = srv2.base.clone();
    let inst2 = Instance::new(&b2);
    let info_after = inst2.pin_info(&pin).unwrap();
    for k in ["head", "version", "latest", "seq", "generation", "versions"] {
        assert_eq!(info_before[k], info_after[k], "{k}");
    }
    let l = links::parse(&p.link.replace(&b, &b2)).unwrap();
    assert_eq!(kunai_cli::get(&inst2, &b2, &l).unwrap().text, "keep me too\n");
    // Aliases and the denylist live only in the database: both came back.
    let a2 = alias.replace(&b, &b2);
    assert_eq!(http().get(&a2).send().unwrap().status(), 302);
    assert_eq!(http().get(format!("{b2}/p/{}/raw", pubp.pin)).send().unwrap().status(), 451);
    // And the owner can keep publishing on the restored instance.
    kunai_cli::update(&inst2, &seed, &pin, b"after restore\n", None).unwrap();
    drop(srv2_dir);
}

// --- Shared blocks: one block, several pins or versions ------------------------------------

/// A private pin by `seed` whose version record names someone else's
/// ciphertext block as its content: correctly signed by its own key, so the
/// server accepts it, though its owner cannot decrypt it.
fn forge_private_copy(seed: &Seed, victim_ciphertext: &[u8]) -> kunai_core::build::Prepared {
    use kunai_core::records::{HeadRecord, Signed, VersionRecord, from_cbor_strict};
    let mut p = kunai_core::build::prepare_publish(seed, 0, None, &kunai_core::build::Draft { text: b"decoy", meta: meta_for("text", None), private: true }, kunai_cli::now()).unwrap();
    let key = seed.pin_key(0);
    let mut v: VersionRecord = from_cbor_strict(p.body.version.as_ref().unwrap()).unwrap();
    v.content = Some(kunai_core::cids::raw_cid(victim_ciphertext));
    v.sig.clear();
    let v = v.sign_with(&key);
    let (vcid, vbytes) = v.to_block();
    let mut h: HeadRecord = from_cbor_strict(&p.body.head).unwrap();
    h.head = vcid;
    h.sig.clear();
    let h = h.sign_with(&key);
    let (hcid, hbytes) = h.to_block();
    let ipns = kunai_core::ipns::IpnsRecord::sign(&key, &hcid, h.seq, kunai_cli::now() + kunai_core::ipns::DEFAULT_VALIDITY_SECS, kunai_core::ipns::DEFAULT_TTL_NS).encode();
    p.body.content = Some(victim_ciphertext.to_vec());
    p.body.version = Some(vbytes);
    p.body.head = hbytes;
    p.body.ipns = ipns;
    p.version_cid = vcid;
    p.content_cid = v.body_cid();
    p.head_cid = hcid;
    p
}

#[test]
fn shared_public_text_survives_the_other_pins_unpin() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let (a, b) = (Seed::generate(), Seed::generate());
    let pa = kunai_cli::publish_new(&inst, &a, b"same words\n", meta_for("text", None), false).unwrap();
    let pb = kunai_cli::publish_new(&inst, &b, b"same words\n", meta_for("text", None), false).unwrap();
    assert_eq!(pa.content, pb.content, "same text, same content block");
    kunai_cli::unpin(&inst, &b, &PinId::parse(&pb.pin).unwrap(), None).unwrap();
    let r = http().get(&pa.latest).send().unwrap();
    assert_eq!(r.status(), 200, "the first pin lost its content");
    assert_eq!(r.text().unwrap(), "same words\n");
    assert_eq!(http().get(format!("{}/api/v1/blocks/{}", srv.base, pa.content)).send().unwrap().status(), 200);
    assert_eq!(http().get(&pb.latest).send().unwrap().status(), 410);
    if let Some(k) = kubo() {
        kubo_done(&srv.base);
        assert!(rt().block_on(k.is_pinned(&pa.content)).unwrap(), "unpinned from Kubo while still in use");
    }
}

#[test]
fn copied_ciphertext_cannot_be_deleted_by_the_copier() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let victim = Seed::generate();
    let pv = kunai_cli::publish_new(&inst, &victim, b"victim's private text\n", meta_for("text", None), true).unwrap();
    let ciphertext = http().get(format!("{}/api/v1/blocks/{}", srv.base, pv.content)).send().unwrap().bytes().unwrap().to_vec();
    let attacker = Seed::generate();
    let forged = forge_private_copy(&attacker, &ciphertext);
    assert_eq!(forged.content_cid.to_string(), pv.content);
    inst.publish(&forged).unwrap();
    let cmd = kunai_core::build::prepare_unpin(&attacker, 0, &srv.base, None, kunai_cli::now()).unwrap();
    inst.unpin(cmd.encode()).unwrap();
    let l = links::parse(&pv.link).unwrap();
    assert_eq!(kunai_cli::get(&inst, &srv.base, &l).unwrap().text, "victim's private text\n", "the share link stopped working");
    assert_eq!(http().get(&pv.link).send().unwrap().status(), 200);
}

#[test]
fn repeated_text_in_one_pin_survives_unpinning_one_version() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let p1 = kunai_cli::publish_new(&inst, &seed, b"A\n", meta_for("text", None), false).unwrap();
    let pin = PinId::parse(&p1.pin).unwrap();
    kunai_cli::update(&inst, &seed, &pin, b"B\n", None).unwrap();
    let p3 = kunai_cli::update(&inst, &seed, &pin, b"A\n", None).unwrap();
    assert_eq!(p1.content, p3.content);
    kunai_cli::unpin(&inst, &seed, &pin, Some(1)).unwrap();
    assert_eq!(http().get(format!("{}/p/{}/v/1/raw", srv.base, p1.pin)).send().unwrap().status(), 410);
    let r = http().get(format!("{}/p/{}/v/3/raw", srv.base, p1.pin)).send().unwrap();
    assert_eq!(r.status(), 200, "version 3 lost its content");
    assert_eq!(r.text().unwrap(), "A\n");
    let r = http().get(format!("{}/raw", p3.latest)).send().unwrap();
    assert_eq!(r.text().unwrap(), "A\n");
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
    let pv = kunai_cli::publish_new(&inst, &victim, b"victim\n", meta_for("text", None), false).unwrap();
    let info = inst.pin_info(&PinId::parse(&pv.pin).unwrap()).unwrap();
    let head = info["head"].as_str().unwrap().to_string();
    let head_bytes = http().get(format!("{}/api/v1/blocks/{head}", srv.base)).send().unwrap().bytes().unwrap().to_vec();
    let attacker = Seed::generate();
    let forged = forge_private_copy(&attacker, &head_bytes);
    assert_eq!(forged.content_cid.hash(), kunai_core::cids::parse(&head).unwrap().hash());
    inst.publish(&forged).unwrap();
    inst.unpin(kunai_core::build::prepare_unpin(&attacker, 0, &srv.base, None, kunai_cli::now()).unwrap().encode()).unwrap();
    kubo_done(&srv.base);
    rt().block_on(k.collect()).unwrap();
    assert_eq!(rt().block_on(k.get_block(&head)).unwrap(), head_bytes, "the victim's head record left Kubo");
    // And the attacker's raw CID is unpinned.
    assert!(!rt().block_on(k.is_pinned(&forged.content_cid.to_string())).unwrap());
}

/// A block is denied if its CID is, or if every pin that references it is.
/// Denying (and purging) a copier's pin or version leaves the original.
#[test]
fn deny_spares_blocks_other_pins_use() {
    let srv = start(|c| c.deny_purge = true);
    let b = srv.base.clone();
    let inst = Instance::new(&b);
    let victim = Seed::generate();
    let pv = kunai_cli::publish_new(&inst, &victim, b"victim's private text\n", meta_for("text", None), true).unwrap();
    let block = format!("{b}/api/v1/blocks/{}", pv.content);
    let ciphertext = http().get(&block).send().unwrap().bytes().unwrap().to_vec();
    let attacker = Seed::generate();
    let forged = forge_private_copy(&attacker, &ciphertext);
    inst.publish(&forged).unwrap();
    let l = links::parse(&pv.link).unwrap();
    let works = || kunai_cli::get(&inst, &b, &l).map(|g| g.text).unwrap_or_default() == "victim's private text\n";

    // The operator denies the copier's version record, then its pin.
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &forged.version_cid.to_string(), "abuse")).unwrap();
    assert!(works(), "denying the copy's version took the original down");
    assert_eq!(http().get(&block).send().unwrap().status(), 200);
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &forged.pin.to_string(), "abuse")).unwrap();
    assert!(works(), "denying the copy's pin took the original down");
    assert_eq!(http().get(&block).send().unwrap().status(), 200);
    if let Some(k) = kubo() {
        kubo_done(&srv.base);
        assert!(rt().block_on(k.is_pinned(&pv.content)).unwrap(), "unpinned from Kubo while still in use");
    }

    // Now every pin that references it is denied: the block is denied and purged.
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &pv.pin, "abuse")).unwrap();
    assert_eq!(http().get(&block).send().unwrap().status(), 451);
    assert!(rt().block_on(kunai_server::store::Store::open(&srv.cfg).unwrap().get_block(&pv.content)).unwrap().is_none(), "purged");
    if let Some(k) = kubo() {
        kubo_done(&srv.base);
        assert!(!rt().block_on(k.is_pinned(&pv.content)).unwrap());
    }

    // Public text: denying one pin's version denies the text by CID, so
    // another pin with the same text is denied too (DECISIONS D55, D59).
    let (s1, s2) = (Seed::generate(), Seed::generate());
    let a = kunai_cli::publish_new(&inst, &s1, b"spam\n", meta_for("text", None), false).unwrap();
    let c = kunai_cli::publish_new(&inst, &s2, b"spam\n", meta_for("text", None), false).unwrap();
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &a.version, "spam")).unwrap();
    assert_eq!(http().get(format!("{}/raw", c.latest)).send().unwrap().status(), 451);
}

/// Backup, restore and resync-kubo copy each shared block once and keep
/// the tombstones that reindex needs.
#[test]
fn shared_blocks_survive_backup_restore_and_resync() {
    let srv = start(|_| {});
    let b = srv.base.clone();
    let inst = Instance::new(&b);
    let (s1, s2) = (Seed::generate(), Seed::generate());
    let a = kunai_cli::publish_new(&inst, &s1, b"A\n", meta_for("text", None), false).unwrap();
    let pin = PinId::parse(&a.pin).unwrap();
    kunai_cli::update(&inst, &s1, &pin, b"B\n", None).unwrap();
    kunai_cli::update(&inst, &s1, &pin, b"A\n", None).unwrap();
    kunai_cli::unpin(&inst, &s1, &pin, Some(1)).unwrap();
    let other = kunai_cli::publish_new(&inst, &s2, b"A\n", meta_for("text", None), false).unwrap();
    kunai_cli::unpin(&inst, &s2, &PinId::parse(&other.pin).unwrap(), None).unwrap();

    let bk = tempfile::tempdir().unwrap();
    let dir = bk.path().to_str().unwrap().to_string();
    rt().block_on(kunai_server::admin::backup(srv.cfg.clone(), &dir)).unwrap();
    assert!(bk.path().join("store/blocks").join(&a.content).exists(), "shared content backed up");
    assert!(bk.path().join("store/removed").join(&a.pin).join("1").exists(), "tombstone backed up");

    let d2 = tempfile::tempdir().unwrap();
    let mut cfg2 = srv.cfg.clone();
    cfg2.data = d2.path().to_str().unwrap().to_string();
    rt().block_on(kunai_server::admin::restore(cfg2.clone(), &dir, false)).unwrap();
    // Reindex the restored copy from its block store alone: version 1 stays removed.
    {
        let db = kunai_server::db::Db::open(&format!("{}/kunai.db", cfg2.data)).unwrap();
        db.conn().execute_batch("DELETE FROM versions; DELETE FROM held; DELETE FROM usage; DELETE FROM pins;").unwrap();
    }
    rt().block_on(kunai_server::admin::reindex(cfg2.clone())).unwrap();
    let c2 = cfg2.clone();
    let srv2 = start(move |c| c.data = c2.data.clone());
    let b2 = srv2.base.clone();
    assert_eq!(http().get(format!("{b2}/p/{}/v/1/raw", a.pin)).send().unwrap().status(), 410);
    assert_eq!(http().get(format!("{b2}/p/{}/v/3/raw", a.pin)).send().unwrap().text().unwrap(), "A\n");

    if let Some(k) = kubo() {
        // Remove the shared block from Kubo, then resync puts it back.
        kubo_done(&srv.base);
        rt().block_on(k.unpin(&a.content)).unwrap();
        assert!(!rt().block_on(k.is_pinned(&a.content)).unwrap());
        rt().block_on(kunai_server::admin::resync_kubo(srv.cfg.clone())).unwrap();
        assert!(rt().block_on(k.is_pinned(&a.content)).unwrap());
    }
}

/// Kubo pins are direct, so once one version is unpinned a collection takes
/// its content while the pin lives on. A Kubo node pinned recursively by an older
/// kunai is converted by resync-kubo.
#[test]
fn unpinned_version_leaves_kubo() {
    let Some(k) = kubo() else { return };
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let p1 = kunai_cli::publish_new(&inst, &seed, b"gone from ipfs\n", meta_for("text", None), false).unwrap();
    let pin = PinId::parse(&p1.pin).unwrap();
    let p2 = kunai_cli::update(&inst, &seed, &pin, b"still here\n", None).unwrap();
    kunai_cli::unpin(&inst, &seed, &pin, Some(1)).unwrap();
    rt().block_on(kunai_server::admin::collect(srv.cfg.clone())).unwrap();
    assert!(!rt().block_on(k.has_block(&p1.content)), "an unpinned version's content is still in Kubo");
    assert!(rt().block_on(k.has_block(&p2.content)));
    assert_eq!(rt().block_on(k.pin_type(&p2.content)).unwrap().as_deref(), Some("direct"));
    // The publish's own IPNS put is recorded once it lands in Kubo.
    let db = kunai_server::db::Db::open(&format!("{}/kunai.db", srv.cfg.data)).unwrap();
    let put = || db.conn().query_row("SELECT ipns_put FROM pins WHERE id = ?1", [&p1.pin], |r| r.get::<_, Option<i64>>(0)).unwrap();
    for _ in 0..100 {
        if put().is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(put().is_some(), "the publish path did not record its IPNS put");

    // Simulate an older kunai: the head pinned recursively (which keeps the
    // whole chain, including version 1's content), no direct pins.
    let info = inst.pin_info(&pin).unwrap();
    let head = info["head"].as_str().unwrap().to_string();
    let rpc = std::env::var("KUNAI_TEST_KUBO").unwrap();
    let c = reqwest::blocking::Client::new();
    let call = |path: &str, q: &[(&str, &str)]| c.post(format!("{rpc}/api/v0/{path}")).query(q).send().unwrap().error_for_status().unwrap();
    let blk = c.post(format!("{rpc}/api/v0/block/put")).query(&[("cid-codec", "raw")]).multipart(reqwest::blocking::multipart::Form::new().part("file", reqwest::blocking::multipart::Part::bytes(b"gone from ipfs\n".to_vec()))).send().unwrap();
    assert!(blk.status().is_success());
    for v in info["versions"].as_array().unwrap() {
        for cid in [v["cid"].as_str().unwrap(), v["content_cid"].as_str().unwrap()] {
            let _ = c.post(format!("{rpc}/api/v0/pin/rm")).query(&[("arg", cid)]).send();
        }
    }
    let _ = c.post(format!("{rpc}/api/v0/pin/rm")).query(&[("arg", head.as_str())]).send();
    call("pin/add", &[("arg", head.as_str()), ("recursive", "true")]);
    assert_eq!(rt().block_on(k.pin_type(&p1.content)).unwrap().as_deref().map(|t| t.starts_with("indirect")), Some(true));

    rt().block_on(kunai_server::admin::resync_kubo(srv.cfg.clone())).unwrap();
    assert!(!rt().block_on(k.has_block(&p1.content)), "resync left the unpinned content in Kubo");
    for cid in [head.as_str(), &p2.content, &p2.version, &p1.version] {
        assert_eq!(rt().block_on(k.pin_type(cid)).unwrap().as_deref(), Some("direct"), "{cid}");
    }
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

/// An index written by the previous release (schema 2, per-version
/// reference rows) is migrated to schema 3 (held blocks with counts) and
/// keeps serving and taking writes. Fixtures of older indexes (index-v0,
/// index-v1) were retired when the record format of schema 1 was amended
/// in place (D73): their blocks no longer verify.
#[test]
fn migrates_a_schema_2_index() {
    check_migration("index-v2");
}

fn check_migration(fixture: &str) {
    let fx = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(fixture);
    let m: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(fx.join("manifest.json")).unwrap()).unwrap();
    let data = tempfile::tempdir().unwrap();
    copy_dir(&fx.join("data"), data.path());
    let d = data.path().to_str().unwrap().to_string();
    let srv = start(move |c| c.data = d.clone());
    let b = srv.base.clone();
    let url = |k: &str| m[k].as_str().unwrap().replace(m["base"].as_str().unwrap(), &b);
    let code = |u: String| http().get(&u).send().unwrap().status().as_u16();
    let text = |u: String| http().get(&u).send().unwrap().text().unwrap();

    // The schema was upgraded and the references rebuilt.
    {
        let db = kunai_server::db::Db::open(&format!("{}/kunai.db", srv.cfg.data)).unwrap();
        let c = db.conn();
        assert_eq!(c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), kunai_server::db::SCHEMA_VERSION);
        assert_eq!(c.query_row("SELECT count(*) FROM sqlite_master WHERE name = 'blocks'", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        let rep = url("repeats");
        let rep_pin = rep.rsplit('/').next().unwrap();
        let content_refs: i64 = c.query_row("SELECT sum(count) FROM held WHERE pin = ?1 AND data = 1", [rep_pin], |r| r.get(0)).unwrap();
        assert_eq!(content_refs, 3, "one count per version on its content, even when two versions share a block");
        assert_eq!(c.query_row("SELECT count(*) FROM sqlite_master WHERE name = 'refs'", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        let unknown: i64 = c.query_row("SELECT count(*) FROM held WHERE size IS NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(unknown, 0, "sizes filled in from the store at startup");
        let (blocks, bytes): (i64, i64) =
            c.query_row("SELECT blocks, bytes FROM usage WHERE pin = ?1", [rep_pin], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        let (want_blocks, want_bytes): (i64, i64) =
            c.query_row("SELECT count(*), sum(size) FROM held WHERE pin = ?1", [rep_pin], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((blocks, bytes), (want_blocks, want_bytes), "usage recomputed");
        let never: i64 = c.query_row("SELECT count(*) FROM pins WHERE removed = 0 AND ipns_put IS NULL", [], |r| r.get(0)).unwrap();
        let live: i64 = c.query_row("SELECT count(*) FROM pins WHERE removed = 0", [], |r| r.get(0)).unwrap();
        assert_eq!(never, live, "no put is known for a migrated record");
        assert_eq!(c.query_row("SELECT count(*) FROM meta", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    }
    // Everything the old server served is still served.
    let inst = Instance::new(&b);
    let l = links::parse(&url("private_link")).unwrap();
    assert_eq!(kunai_cli::get(&inst, &b, &l).unwrap().text, "private text\n");
    assert_eq!(text(format!("{}/raw", url("repeats"))), "A\n");
    assert_eq!(text(format!("{}/v/1/raw", url("repeats"))), "A\n");
    assert_eq!(code(url("repeats_alias")), 302);
    assert_eq!(text(format!("{}/raw", url("shared_a"))), "same text\n");
    assert_eq!(code(format!("{}/v/1/raw", url("one_version_unpinned"))), 410);
    assert_eq!(text(format!("{}/v/2/raw", url("one_version_unpinned"))), "x2\n");
    assert_eq!(code(format!("{}/raw", url("unpinned"))), 410);
    assert_eq!(code(format!("{}/raw", url("denied"))), 451);

    // And the migrated index now handles shared blocks.
    let seed = |f: &str| Seed::from_text(&std::fs::read_to_string(fx.join(f)).unwrap()).unwrap();
    let (a, bk) = (seed("seed-a"), seed("seed-b"));
    let pin_of = |k: &str| PinId::parse(url(k).rsplit('/').next().unwrap()).unwrap();
    kunai_cli::unpin(&inst, &bk, &pin_of("shared_b"), None).unwrap();
    assert_eq!(text(format!("{}/raw", url("shared_a"))), "same text\n", "the other key's unpin removed shared text");
    kunai_cli::unpin(&inst, &a, &pin_of("repeats"), Some(1)).unwrap();
    assert_eq!(code(format!("{}/v/1/raw", url("repeats"))), 410);
    assert_eq!(text(format!("{}/v/3/raw", url("repeats"))), "A\n", "unpinning version 1 removed version 3's text");
    // The owner keeps publishing on the migrated index.
    kunai_cli::update(&inst, &a, &pin_of("repeats"), b"C\n", None).unwrap();
    assert_eq!(text(format!("{}/raw", url("repeats"))), "C\n");
    // Opening it again is a no-op.
    drop(kunai_server::db::Db::open(&format!("{}/kunai.db", srv.cfg.data)).unwrap());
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
    let p = kunai_cli::publish_new(&inst, &seed, b"cache me\n", meta_for("text", None), false).unwrap();
    let pin = PinId::parse(&p.pin).unwrap();
    let alias = inst.alias(&pin).unwrap();
    let alias_id = alias.rsplit('/').next().unwrap().to_string();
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
    add(format!("{b}/p/{pc}/raw"), pin_alt(&pc).iter().map(|x| format!("{b}/p/{x}/raw")).chain([format!("{b}/p/%6B{}/raw", &pc[1..])]).collect());
    add(
        format!("{b}/p/{pc}/v/1/raw"),
        pin_alt(&pc).iter().map(|x| format!("{b}/p/{x}/v/1/raw")).chain([format!("{b}/p/{pc}/v/01/raw"), format!("{b}/p/{pc}/v/+1/raw"), format!("{b}/p/{pc}/v/%31/raw")]).collect(),
    );
    add(format!("{b}/v/{vc}/raw"), cid_alt(&vc).iter().map(|x| format!("{b}/v/{x}/raw")).collect());
    add(format!("{b}/api/v1/blocks/{cc}"), cid_alt(&cc).iter().map(|x| format!("{b}/api/v1/blocks/{x}")).chain([format!("{b}/api/v1/blocks/%62{}", &cc[1..])]).collect());
    add(format!("{b}/api/v1/blocks/{vc}"), cid_alt(&vc).iter().map(|x| format!("{b}/api/v1/blocks/{x}")).collect());
    add(format!("{b}/api/v1/pins/{pc}"), pin_alt(&pc).iter().map(|x| format!("{b}/api/v1/pins/{x}")).collect());
    add(format!("{b}/api/v1/ipns/{pc}"), pin_alt(&pc).iter().map(|x| format!("{b}/api/v1/ipns/{x}")).collect());
    add(format!("{b}/s/{alias_id}"), vec![format!("{b}/s/{}", alias_id.to_uppercase()), format!("{b}/s/%{:02X}{}", alias_id.as_bytes()[0], &alias_id[1..])]);
    add(format!("{b}/static/{build}/style.css"), vec![format!("{b}/static/{build}/STYLE.CSS"), format!("{b}/static/{build}/style%2Ecss"), format!("{b}/static/{}/style.css", build.to_uppercase())]);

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
    async fn put(State(st): State<std::sync::Arc<std::sync::Mutex<FakeKuboState>>>, Query(q): Query<std::collections::HashMap<String, String>>) -> axum::response::Response {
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
        let _done = Done(st.clone());
        tokio::time::sleep(std::time::Duration::from_millis(if hang { 30_000 } else { delay })).await;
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
        let delay = st.lock().unwrap().delay_ms;
        let hang = body.windows(4).any(|w| w == b"HANG");
        tokio::time::sleep(std::time::Duration::from_millis(if hang { 30_000 } else { delay })).await;
        out
    }
    async fn ok() -> axum::Json<serde_json::Value> {
        axum::Json(serde_json::json!({}))
    }
    /// `pin/rm`: hangs for CIDs in `hang`, and records the others.
    async fn pin_rm(State(st): State<std::sync::Arc<std::sync::Mutex<FakeKuboState>>>, Query(q): Query<std::collections::HashMap<String, String>>) -> axum::Json<serde_json::Value> {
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
        let p = kunai_cli::publish_new(&inst, &Seed::generate(), format!("pin {i}\n").as_bytes(), meta_for("text", None), false).unwrap();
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
    expected.sort_by(|a, b| (a.0.is_some(), a.0).cmp(&(b.0.is_some(), b.0)));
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
    let h: serde_json::Value = http().get(format!("{}/healthz", srv.base)).send().unwrap().json().unwrap();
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
    let r = http().post(format!("{base}/api/v1/publish")).body(p.body.encode()).send().unwrap();
    let st = r.status().as_u16();
    (st, r.json().unwrap_or(serde_json::Value::Null))
}

/// Bytes are budgeted per client address and per pin, next to the write
/// counts, and new pins are refused once the disk is past a high-water mark.
#[test]
fn byte_budgets_and_disk_high_water() {
    let text = |c: u8| vec![c; 40_000];
    let prep = |seed: &Seed, prev: Option<&kunai_core::verify::PinState>, t: &[u8]| {
        kunai_core::build::prepare_publish(seed, 0, prev, &kunai_core::build::Draft { text: t, meta: meta_for("text", None), private: false }, kunai_cli::now()).unwrap()
    };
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
    let srv = start(move |c| c.data = d1.clone());
    let owner = Seed::generate();
    let p = prep(&owner, None, b"before");
    assert_eq!(publish_raw(&srv.base, &p).0, 201);
    drop(srv);
    let srv = start(move |c| {
        c.data = d.clone();
        c.disk_high_water_pct = 0.0;
    });
    let (code, body) = publish_raw(&srv.base, &prep(&Seed::generate(), None, b"new pin"));
    assert_eq!((code, body["error"].as_str()), (507, Some("instance_full")), "{body}");
    assert!(body["message"].as_str().unwrap().contains("new pins"), "{body}");
    let inst = Instance::new(&srv.base);
    let st = fetch::latest(&inst, &p.pin, kunai_cli::now()).unwrap().0;
    assert_eq!(publish_raw(&srv.base, &prep(&owner, Some(&st), b"after")).0, 200, "updates are still accepted");
    let h: serde_json::Value = http().get(format!("{}/healthz", srv.base)).send().unwrap().json().unwrap();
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
    let prep = |t: &[u8]| {
        kunai_core::build::prepare_publish(&Seed::generate(), 0, None, &kunai_core::build::Draft { text: t, meta: meta_for("text", None), private: false }, kunai_cli::now()).unwrap()
    };
    let quick = |what: &str, f: &mut dyn FnMut()| {
        let t = std::time::Instant::now();
        f();
        assert!(t.elapsed() < std::time::Duration::from_secs(1), "{what} waited {:?} for Kubo", t.elapsed());
    };
    let db = kunai_server::db::Db::open(&format!("{}/kunai.db", srv.cfg.data)).unwrap();
    let blocks_owed = || db.conn().query_row("SELECT count(*) FROM kubo_queue WHERE op != 'ipns'", [], |r| r.get::<_, i64>(0)).unwrap();
    // Pin A: Kubo never answers its block/put. Pin B meanwhile: published,
    // and pinned in Kubo.
    let stuck = prep(b"HANG in Kubo\n");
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
    wait("B is imported past A", &|| blocks_owed() == 1);

    // An unpin whose Kubo call hangs answers at once; the call is retried
    // until it goes through.
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let draft = kunai_core::build::Draft { text: b"to unpin\n", meta: meta_for("text", None), private: false };
    let p = kunai_core::build::prepare_publish(&seed, 0, None, &draft, kunai_cli::now()).unwrap();
    inst.publish(&p).unwrap();
    let content = p.content_cid.to_string();
    wait("the third import", &|| blocks_owed() == 1);
    st.lock().unwrap().hang.insert(content.clone());
    let command = kunai_core::build::prepare_unpin(&seed, 0, &srv.base, None, kunai_cli::now()).unwrap().encode();
    quick("unpin", &mut || {
        inst.unpin(command.clone()).unwrap();
    });
    std::thread::sleep(std::time::Duration::from_millis(1500));
    assert_eq!(blocks_owed(), 2, "the hung unpin is still queued");
    st.lock().unwrap().hang.clear();
    wait("the unpin is retried", &|| blocks_owed() == 1);
    assert!(st.lock().unwrap().arrivals.contains(&format!("pin/rm {content}")));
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
    let p1 = kunai_cli::publish_new(&inst, &seed, b"v1\n", meta_for("text", None), false).unwrap();
    let pin = PinId::parse(&p1.pin).unwrap();
    let old = http().get(format!("{b}/api/v1/ipns/{}", p1.pin)).send().unwrap().bytes().unwrap().to_vec();
    kunai_cli::update(&inst, &seed, &pin, b"v2\n", None).unwrap();

    let dir = tempfile::tempdir().unwrap();
    let seen = kunai_cli::SeenSeqs::at(dir.path().join("seen.json"));
    let l = links::parse(&p1.latest).unwrap();
    let checked = kunai_cli::Checked::new(&inst, seen.clone());
    assert_eq!(kunai_cli::get(&checked, &b, &l).unwrap().text, "v2\n");
    assert_eq!(seen.get(&pin), Some(2));

    let rolled = RolledBack { inner: &inst, old_ipns: old };
    let checked = kunai_cli::Checked::new(&rolled, seen.clone());
    let err = format!("{:#}", kunai_cli::get(&checked, &b, &l).unwrap_err());
    assert!(err.contains("rollback") && err.contains("sequence 1") && err.contains("sequence 2"), "{err}");
    let err = format!("{:#}", kunai_cli::history(&checked, &pin, None).unwrap_err());
    assert!(err.contains("rollback"), "{err}");
    assert_eq!(seen.get(&pin), Some(2), "a lower sequence is never recorded");
}

// --- Long histories --------------------------------------------------------------------------

/// A public pin with `n` versions, built directly (the CLI's `update`
/// searches for the key index each time).
fn long_pin(inst: &Instance, seed: &Seed, n: u64) -> kunai_cli::Published {
    fn draft(t: &[u8]) -> kunai_core::build::Draft<'_> {
        kunai_core::build::Draft { text: t, meta: meta_for("text", None), private: false }
    }
    let first = kunai_core::build::prepare_publish(seed, 0, None, &draft(b"v1\n"), kunai_cli::now()).unwrap();
    inst.publish(&first).unwrap();
    for i in 2..=n {
        let st = fetch::latest(inst, &first.pin, kunai_cli::now()).unwrap().0;
        let t = format!("v{i}\n");
        inst.publish(&kunai_core::build::prepare_publish(seed, 0, Some(&st), &draft(t.as_bytes()), kunai_cli::now()).unwrap()).unwrap();
    }
    kunai_cli::Published {
        pin: first.pin.to_string(),
        n: 1,
        version: first.version_cid.to_string(),
        content: first.content_cid.to_string(),
        private: false,
        link: format!("{}/p/{}", inst.base, first.pin),
        browser_link: None,
        latest: format!("{}/p/{}", inst.base, first.pin),
        permanent: format!("{}/v/{}", inst.base, first.version_cid),
    }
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
    let p = long_pin(&inst, &seed, 130);
    let get = |q: &str| {
        let r = http().get(format!("{b}/api/v1/pins/{}{q}", p.pin)).send().unwrap();
        (r.status().as_u16(), r.json::<serde_json::Value>().unwrap_or_default())
    };
    let ns = |v: &serde_json::Value| v["versions"].as_array().unwrap().iter().map(|x| x["n"].as_u64().unwrap()).collect::<Vec<_>>();
    let (st, first) = get("");
    assert_eq!(st, 200);
    assert_eq!(ns(&first), (31..=130).rev().collect::<Vec<_>>(), "the first page is the newest 100");
    assert_eq!(first["page"]["next"], format!("/api/v1/pins/{}?before=31", p.pin), "{}", first["page"]);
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
    let page = |path: &str| http().get(format!("{b}{path}")).header("accept", "text/html").send().unwrap().text().unwrap();
    let count = |html: &str| html.matches("<li data-n=").count();
    let html = page(&format!("/p/{}", p.pin));
    assert_eq!(count(&html), 50, "the pin page shows 50 versions");
    assert!(html.contains(&format!("href=\"/p/{}?before=81\"", p.pin)), "a link to older versions");
    let older = page(&format!("/p/{}?before=81", p.pin));
    assert_eq!(count(&older), 50);
    assert!(older.contains("data-n=\"80\"") && older.contains("data-n=\"31\"") && !older.contains("data-n=\"81\""));
    // An old version's page lists the page around it, so it is marked as shown.
    let v5 = page(&format!("/p/{}/v/5", p.pin));
    assert!(v5.contains("data-n=\"5\""), "the shown version is in the list on its own page");
}

// --- Revocation limit ------------------------------------------------------------------------

/// Should fix 5: a head record over the record size cap (a pin revoked more
/// times than its head can hold wrapped keys for) is refused with an error
/// that names the cap and the revocation limit.
#[test]
fn an_oversized_head_record_is_refused_clearly() {
    use kunai_core::records::{HeadRecord, Signed, WrappedKey};
    let srv = start(|_| {});
    let b = srv.base.clone();
    let inst = Instance::new(&b);
    let seed = Seed::generate();
    let q = kunai_cli::publish_new(&inst, &seed, b"private\n", meta_for("text", None), true).unwrap();
    let pin = PinId::parse(&q.pin).unwrap();
    let (index, state, _, _) = kunai_cli::owned_state(&inst, &seed, &pin).unwrap();

    // Forge correctly signed heads at generation 800, with a key per generation:
    // one for a revoke, one for a new version.
    let key = seed.pin_key(index);
    let now = kunai_cli::now();
    let draft = kunai_core::build::Draft { text: b"next\n", meta: meta_for("text", None), private: true };
    let next = kunai_core::build::prepare_publish(&seed, index, Some(&state), &draft, now).unwrap();
    let forge = |head: kunai_core::cids::Cid, content: Option<Vec<u8>>, version: Option<Vec<u8>>| {
        let g = 800u64;
        let seq = state.seq + 1;
        let record = HeadRecord {
            schema: kunai_core::SCHEMA,
            pin: pin.public().to_vec(),
            seq,
            head,
            generation: Some(g),
            keys: Some((0..=g).map(|epoch| WrappedKey { epoch, key: vec![7; 72] }).collect()),
            sig: vec![],
        }
        .sign_with(&key);
        let (head_cid, head_bytes) = record.to_block();
        assert!(head_bytes.len() > kunai_core::MAX_RECORD);
        let ipns = kunai_core::ipns::IpnsRecord::sign(&key, &head_cid, seq, now + 3600, kunai_core::ipns::DEFAULT_TTL_NS).encode();
        kunai_core::wire::PublishBody { schema: kunai_core::SCHEMA, content, version, head: head_bytes, ipns }
    };
    let revoke = forge(state.version, None, None);
    let publish = forge(next.version_cid, next.body.content.clone(), next.body.version.clone());
    for (path, body) in [("revoke", revoke), ("publish", publish)] {
        let r = http().post(format!("{b}/api/v1/{path}")).body(body.encode()).send().unwrap();
        assert_eq!(r.status(), 413, "{path}");
        let j: serde_json::Value = r.json().unwrap();
        let msg = j["message"].as_str().unwrap();
        assert_eq!(j["error"], "too_large");
        assert!(msg.contains("head record") && msg.contains("65536-byte record cap") && msg.contains("744"), "{path}: {msg}");
    }
    // The pin is unchanged.
    let (_, after, _, _) = kunai_cli::owned_state(&inst, &seed, &pin).unwrap();
    assert_eq!(after.seq, state.seq);
}

// --- Removed latest version ------------------------------------------------------------------

/// Should fix 6: when the newest version was removed, `/p/<pin>` shows a page
/// that says so and links to the newest version that remains.
#[test]
fn a_removed_latest_version_points_to_the_newest_remaining() {
    let srv = start(|_| {});
    let b = srv.base.clone();
    let inst = Instance::new(&b);
    let seed = Seed::generate();
    let p1 = kunai_cli::publish_new(&inst, &seed, b"one\n", meta_for("text", None), false).unwrap();
    let pin = PinId::parse(&p1.pin).unwrap();
    kunai_cli::update(&inst, &seed, &pin, b"two\n", None).unwrap();
    kunai_cli::update(&inst, &seed, &pin, b"three\n", None).unwrap();
    kunai_cli::unpin(&inst, &seed, &pin, Some(3)).unwrap();
    let c = http();

    let r = c.get(format!("{b}/p/{}", p1.pin)).header("accept", "text/html").send().unwrap();
    assert_eq!(r.status(), 410);
    assert_eq!(h(&r, "content-type"), "text/html; charset=utf-8");
    assert_eq!(h(&r, "cache-control"), "no-store");
    let page = r.text().unwrap();
    assert!(page.contains("Version 3 of this pin was removed by its author"), "{page}");
    assert!(page.contains(&format!("href=\"/p/{}/v/2\"", p1.pin)), "{page}");
    assert!(page.contains("Open version 2"), "{page}");

    // Plain-text clients get the same pointer.
    for u in [format!("{b}/p/{}", p1.pin), format!("{b}/p/{}/raw", p1.pin)] {
        let r = c.get(&u).send().unwrap();
        assert_eq!(r.status(), 410, "{u}");
        assert_eq!(h(&r, "cache-control"), "no-store");
        let t = r.text().unwrap();
        assert!(t.contains("version 3 was removed") && t.contains(&format!("/p/{}/v/2", p1.pin)), "{u}: {t}");
    }
    // Version 2 itself still serves.
    assert_eq!(c.get(format!("{b}/p/{}/v/2/raw", p1.pin)).send().unwrap().text().unwrap(), "two\n");

    // Remove 2 as well: the pointer moves to 1.
    kunai_cli::unpin(&inst, &seed, &pin, Some(2)).unwrap();
    let t = c.get(format!("{b}/p/{}/raw", p1.pin)).send().unwrap().text().unwrap();
    assert!(t.contains(&format!("/p/{}/v/1", p1.pin)), "{t}");

    // A version that is itself removed keeps the plain 410 page; with every
    // version gone, so does the pin.
    let r = c.get(format!("{b}/p/{}/v/3", p1.pin)).header("accept", "text/html").send().unwrap();
    assert_eq!(r.status(), 410);
    kunai_cli::unpin(&inst, &seed, &pin, None).unwrap();
    let r = c.get(format!("{b}/p/{}", p1.pin)).header("accept", "text/html").send().unwrap();
    assert_eq!(r.status(), 410);
    assert!(!r.text().unwrap().contains("remains"));
}

// --- Unpin replay ----------------------------------------------------------------------------

/// Should fix 7: an unpin command signed for one instance is refused by
/// another instance that holds the same pin.
#[test]
fn an_unpin_signed_for_another_origin_is_refused() {
    let a = start(|_| {});
    let b = start(|_| {});
    let seed = Seed::generate();
    let draft = kunai_core::build::Draft { text: b"mirrored\n", meta: meta_for("text", None), private: false };
    let p = kunai_core::build::prepare_publish(&seed, 0, None, &draft, kunai_cli::now()).unwrap();
    for s in [&a, &b] {
        assert_eq!(publish_raw(&s.base, &p).0, 201);
    }
    // The owner unpins at A. Someone who saw the command replays it at B.
    let cmd = kunai_core::build::prepare_unpin(&seed, 0, &a.base, None, kunai_cli::now()).unwrap().encode();
    let r = http().post(format!("{}/api/v1/unpin", a.base)).body(cmd.clone()).send().unwrap();
    assert_eq!(r.status(), 200);
    let r = http().post(format!("{}/api/v1/unpin", b.base)).body(cmd).send().unwrap();
    assert_eq!(r.status(), 400, "a replay at another instance is refused");
    let msg = r.json::<serde_json::Value>().unwrap()["message"].as_str().unwrap().to_string();
    assert!(msg.contains(&a.base) && msg.contains(&b.base), "{msg}");
    let r = http().get(format!("{}/p/{}/raw", b.base, p.pin)).send().unwrap();
    assert_eq!(r.text().unwrap(), "mirrored\n", "the pin is still served at B");

    // Any spelling of B's URL signs B's origin; the command carries it canonically.
    let spelled = format!("{}/some/path?x=1", b.base.replace("http://", "HTTP://"));
    let cmd = kunai_core::build::prepare_unpin(&seed, 0, &spelled, None, kunai_cli::now()).unwrap().encode();
    let c: kunai_core::records::Command = kunai_core::records::from_cbor_strict(&kunai_core::wire::CommandBody::decode(&cmd).unwrap().command).unwrap();
    assert_eq!(c.origin, b.base);

    // A command signed over a non-canonical origin string is refused.
    use kunai_core::records::Signed;
    let key = seed.pin_key(0);
    let raw = kunai_core::records::Command { schema: 1, op: "unpin".into(), origin: format!("{}/", b.base), pin: key.public().to_vec(), target: None, ts: kunai_cli::now(), sig: vec![] }
        .sign_with(&key);
    let body = kunai_core::wire::CommandBody { schema: 1, command: raw.encode() }.encode();
    assert_eq!(http().post(format!("{}/api/v1/unpin", b.base)).body(body).send().unwrap().status(), 400);

    // A command from an older client, with no origin, gets a clear error.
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
    let mut msg = kunai_core::records::DOMAIN_COMMAND.to_vec();
    msg.extend(kunai_core::records::to_cbor(&legacy));
    legacy.sig = key.sign(&msg).to_vec();
    let body = kunai_core::wire::CommandBody { schema: 1, command: kunai_core::records::to_cbor(&legacy) }.encode();
    let r = http().post(format!("{}/api/v1/unpin", b.base)).body(body).send().unwrap();
    assert_eq!(r.status(), 400);
    let m = r.json::<serde_json::Value>().unwrap()["message"].as_str().unwrap().to_string();
    assert!(m.contains("older kunai client"), "{m}");
    assert_eq!(http().get(format!("{}/p/{}/raw", b.base, p.pin)).send().unwrap().status(), 200);

    // B's owner, signing for B, can unpin there.
    let cmd = kunai_core::build::prepare_unpin(&seed, 0, &b.base, None, kunai_cli::now()).unwrap().encode();
    assert_eq!(http().post(format!("{}/api/v1/unpin", b.base)).body(cmd).send().unwrap().status(), 200);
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
    let p = kunai_cli::publish_new(&inst, &Seed::generate(), b"x\n", meta_for("text", None), false).unwrap();
    c.get(format!("{}/p/{}", srv.base, p.pin)).send().unwrap();
    let t = c.get(format!("{}/api/v1/stats", srv.base)).send().unwrap().text().unwrap();
    let v: serde_json::Value = serde_json::from_str(&t).unwrap();
    assert_eq!(v["routes"]["POST /api/v1/publish"]["calls"], 1);
    assert_eq!(v["routes"]["GET /p/{pin}"]["calls"], 1);
    assert_eq!(v["requests"], 3, "the probe, the publish and the page: {t}");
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
        let r = http().get(format!("{}/healthz", srv.base)).send().unwrap();
        (r.status().as_u16(), r.json::<serde_json::Value>().unwrap())
    };
    let (status, v) = get();
    assert_eq!(status, 200, "{v}");
    assert_eq!((&v["ok"], &v["status"], &v["kubo"]), (&true.into(), &"degraded".into(), &"down".into()), "{v}");
    assert_eq!(v["degraded"], serde_json::json!(["kubo"]));
    // It does accept writes.
    let inst = Instance::new(&srv.base);
    kunai_cli::publish_new(&inst, &Seed::generate(), b"while Kubo is down", meta_for("text", None), false).unwrap();
    // Another process holds the index's write lock: kunai cannot write.
    let other = rusqlite::Connection::open(format!("{}/kunai.db", srv.cfg.data)).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let (status, v) = get();
    assert_eq!((status, &v["ok"], &v["status"], &v["index"]), (503, &false.into(), &"down".into(), &"down".into()), "{v}");
    other.execute_batch("ROLLBACK").unwrap();
    assert_eq!(get().0, 200);

    let whole = start(|c| c.kubo_api = None);
    let v: serde_json::Value = http().get(format!("{}/healthz", whole.base)).send().unwrap().json().unwrap();
    assert_eq!((&v["status"], &v["degraded"]), (&"ok".into(), &serde_json::json!([])), "{v}");
}
