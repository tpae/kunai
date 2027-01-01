//! The block address (docs/architecture.md, "The block store" and "The block address"):
//! blocks and records by hash, as IPFS's trustless gateway specification
//! has them, from the server and, with KUNAI_TEST_S3 set, from the store's
//! own public address with no server in the path.

use kunai_cli::Instance;
use kunai_core::cids;
use kunai_core::keys::Seed;
use kunai_core::lang::meta_for;
use kunai_core::pinid::PinId;
use kunai_server::store::Store;
use kunai_server::{AppState, Config};
use reqwest::blocking::{Client, Response};
use std::sync::{Arc, Mutex, OnceLock};

struct Srv {
    base: String,
    cfg: Config,
    _dir: tempfile::TempDir,
}

fn start(tweak: impl FnOnce(&mut Config)) -> Srv {
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    let d = DIR.get_or_init(|| tempfile::tempdir().unwrap());
    // SAFETY: the same value every time, set before any request.
    unsafe { std::env::set_var("KUNAI_CONFIG_DIR", d.path()) };
    let _ = tracing_subscriber::fmt().with_test_writer().with_max_level(tracing::Level::WARN).try_init();
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::for_tests(dir.path().to_str().unwrap(), None);
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    cfg.public_url = base.clone();
    tweak(&mut cfg);
    let c = cfg.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async move {
            let st = AppState::open(c).await.unwrap();
            tx.send(()).unwrap();
            kunai_server::serve(tokio::net::TcpListener::from_std(l).unwrap(), st).await.unwrap();
        });
    });
    rx.recv().unwrap();
    Srv { base, cfg, _dir: dir }
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Runtime::new().unwrap()
}

fn get(url: &str, headers: &[(&str, &str)]) -> Response {
    ask(reqwest::Method::GET, url, headers)
}

fn ask(m: reqwest::Method, url: &str, headers: &[(&str, &str)]) -> Response {
    let mut r = Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap().request(m, url);
    for (k, v) in headers {
        r = r.header(*k, *v);
    }
    r.send().unwrap()
}

fn h<'a>(r: &'a Response, k: &str) -> &'a str {
    r.headers().get(k).map(|v| v.to_str().unwrap()).unwrap_or("")
}

/// The store's own public address, when the tests run against one.
fn store_address(cfg: &Config) -> Option<String> {
    (cfg.blockstore == "s3").then(|| format!("{}/{}", cfg.s3_endpoint.as_ref().unwrap(), cfg.s3_bucket.as_ref().unwrap()))
}

const RAW: &str = "application/vnd.ipld.raw";

#[test]
fn a_block_by_its_hash() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let p = kunai_cli::publish_new(&inst, &seed, b"some text\n", meta_for("text", None), &[]).unwrap();

    // From the server, and from the store with no server in the path.
    for base in [Some(srv.base.clone()), store_address(&srv.cfg)].into_iter().flatten() {
        for cid in [&p.content, &p.version] {
            let url = format!("{base}/ipfs/{cid}");
            for (u, hs) in [(format!("{url}?format=raw"), vec![]), (url.clone(), vec![("Accept", RAW)]), (url.clone(), vec![])] {
                let r = get(&u, &hs);
                assert_eq!(r.status(), 200, "{u}");
                assert_eq!(h(&r, "content-type"), RAW);
                assert_eq!(h(&r, "content-disposition"), format!("attachment; filename=\"{cid}.bin\""));
                assert_eq!(h(&r, "cache-control"), "public, max-age=31536000, immutable", "{u}");
                assert!(!h(&r, "etag").is_empty());
                let len = h(&r, "content-length").to_string();
                let b = r.bytes().unwrap();
                assert_eq!(len, b.len().to_string());
                cids::check(&cids::parse(cid).unwrap(), &b).unwrap();
                // HEAD says the same and sends nothing.
                let r = ask(reqwest::Method::HEAD, &u, &hs);
                assert_eq!((r.status().as_u16(), h(&r, "content-type"), h(&r, "content-length")), (200, RAW, len.as_str()));
                assert!(r.bytes().unwrap().is_empty());
                // A range of it.
                let mut some = hs.clone();
                some.push(("Range", "bytes=2-5"));
                let r = get(&u, &some);
                assert_eq!((r.status().as_u16(), h(&r, "content-range")), (206, format!("bytes 2-5/{len}").as_str()));
                assert_eq!(&r.bytes().unwrap()[..], &b[2..6]);
            }
            let etag = h(&get(&url, &[]), "etag").to_string();
            assert_eq!(get(&url, &[("If-None-Match", &etag)]).status(), 304);
        }
        // What an IPFS client asks first.
        let r = get(&format!("{base}/ipfs/bafkqaaa?format=raw"), &[("Accept", RAW)]);
        assert_eq!(r.status(), 200);
        assert_eq!(h(&r, "content-type"), RAW);
        assert!(r.bytes().unwrap().is_empty());
        // The signed record of the name.
        let r = get(&format!("{base}/ipns/{}?format=ipns-record", p.pin), &[]);
        assert_eq!((r.status().as_u16(), h(&r, "content-type")), (200, "application/vnd.ipfs.ipns-record"));
        assert_eq!(h(&r, "cache-control"), "public, max-age=300", "the record's own TTL");
        assert!(h(&r, "content-disposition").starts_with("attachment;"));
        let pin = PinId::parse(&p.pin).unwrap();
        kunai_core::verify::verify_ipns(&pin, &r.bytes().unwrap(), kunai_cli::now()).unwrap();
        // Unknown.
        let none = cids::raw_cid(b"nobody has this");
        assert_eq!(get(&format!("{base}/ipfs/{none}?format=raw"), &[]).status(), 404);
    }

    // Also where a web server hands out a local store.
    assert!(rt().block_on(Store::open_for_tests(&srv.cfg).unwrap().get_block("bafkqaaa")).unwrap().is_some_and(|b| b.is_empty()));

    // What only the server says.
    let url = format!("{}/ipfs/{}", srv.base, p.version);
    let r = get(&url, &[]);
    assert_eq!(h(&r, "x-content-type-options"), "nosniff");
    assert_eq!(h(&r, "x-ipfs-roots"), p.version);
    assert_eq!(h(&r, "access-control-allow-origin"), "*");
    let r = get(&format!("{url}?format=raw&filename=foobar.bin"), &[]);
    assert_eq!(h(&r, "content-disposition"), "attachment; filename=\"foobar.bin\"; filename*=UTF-8''foobar.bin");
    assert_eq!(h(&r, "cache-control"), "no-store", "only the spellings a purge names may be cached");
    // One block as a CAR.
    for u in [format!("{url}?format=car&dag-scope=block"), format!("{url}?format=car&dag-scope=entity")] {
        let r = get(&u, &[]);
        assert_eq!(r.status(), 200);
        assert!(h(&r, "content-type").starts_with("application/vnd.ipld.car; version=1"));
        assert_eq!(h(&r, "content-disposition"), format!("attachment; filename=\"{}.car\"", p.version));
        let mut d = kunai_core::car::Decoder::new(1024);
        d.feed(&r.bytes().unwrap());
        assert_eq!(d.next_block().unwrap().unwrap().0.to_string(), p.version);
        assert!(d.next_block().unwrap().is_none());
    }
    // The whole graph would be the whole history; nothing is a page here.
    for u in [format!("{url}?format=car"), format!("{url}?format=dag-json"), format!("{url}/links/0"), format!("{}/ipfs/{}", srv.base, "bafy")] {
        assert_eq!(get(&u, &[]).status(), 400, "{u}");
    }
    // Not at the old address, and nothing else is in the open.
    assert_eq!(get(&format!("{}/api/v1/blocks/{}", srv.base, p.version), &[]).status(), 404);
    if let Some(a) = store_address(&srv.cfg) {
        kunai_cli::update(&inst, &seed, &PinId::parse(&p.pin).unwrap(), b"more\n", None, &[]).unwrap();
        kunai_cli::unpin(&inst, &seed, &PinId::parse(&p.pin).unwrap(), Some(1)).unwrap();
        for u in ["", "?list-type=2", &format!("removed/{}/1", p.pin), "kunai.db"] {
            assert_eq!(get(&format!("{a}/{u}"), &[]).status(), 403, "{u}");
        }
    }
}

/// Many blocks in one request: the same bytes as one by one, and nothing that
/// one by one would not give.
#[test]
fn several_blocks_in_one_request() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let ps: Vec<_> = (0..5).map(|i| kunai_cli::publish_new(&inst, &seed, format!("text {i}\n").as_bytes(), meta_for("text", None), &[]).unwrap()).collect();
    let many = |cids: &[String]| {
        let r = Client::new().post(format!("{}/api/v1/blocks", srv.base)).json(&serde_json::json!({ "cids": cids })).send().unwrap();
        assert_eq!((r.status().as_u16(), h(&r, "cache-control")), (200, "no-store"));
        let b = r.bytes().unwrap();
        let mut c = kunai_core::car::Decoder::new(1024);
        c.feed(&b);
        // Each is checked against its hash there.
        let out: Vec<String> = std::iter::from_fn(|| c.next_block().unwrap()).map(|b| b.0.to_string()).collect();
        c.finish().unwrap();
        out
    };
    let all: Vec<String> = ps.iter().flat_map(|p| [p.version.clone(), p.content.clone()]).collect();
    assert_eq!(many(&all), all, "in the order asked");
    let twice: Vec<String> = all.iter().chain(&all).cloned().collect();
    assert_eq!(many(&twice), all, "each once");

    // Not here, removed, denied: left out, and the request for it alone says why.
    let none = cids::raw_cid(b"nobody has this").to_string();
    kunai_cli::unpin(&inst, &seed, &PinId::parse(&ps[0].pin).unwrap(), None).unwrap();
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &ps[1].content, "test")).unwrap();
    let left = many(&[vec![none.clone()], all.clone()].concat());
    assert_eq!(left, [&all[2..3], &all[4..]].concat());
    let status = |c: &str| get(&format!("{}/ipfs/{c}", srv.base), &[]).status().as_u16();
    assert_eq!((status(&none), status(&all[1]), status(&all[3])), (404, 404, 451));
    assert!(many(&[none]).is_empty());

    // An answer ends at 4 MiB; what is left is asked for again.
    let mut plain = Instance::new(&srv.base);
    plain.plain = true;
    let big: Vec<String> = (0..6)
        .map(|i| kunai_cli::publish_new(&plain, &seed, format!("{i} a line\n").repeat(100_000).as_bytes(), meta_for("text", None), &[]).unwrap().content)
        .collect();
    let first = many(&big);
    assert!(!first.is_empty() && first.len() < big.len() && first[..] == big[..first.len()], "{}", first.len());

    for bad in [
        serde_json::json!({}),
        serde_json::json!({"cids": []}),
        serde_json::json!({"cids": vec![&all[0]; 257]}),
        serde_json::json!({"cids": ["x"]}),
        serde_json::json!({"cids": [all[0]], "and": 1}),
    ] {
        let r = Client::new().post(format!("{}/api/v1/blocks", srv.base)).json(&bad).send().unwrap();
        assert_eq!(r.status(), 400, "{bad}");
    }
}

/// An unpin and a takedown delete the blocks from the store, which is what
/// a public block address serves, and only then is the CDN told.
#[test]
fn removed_blocks_leave_the_store_before_the_purge() {
    let hook = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}/purge", hook.local_addr().unwrap());
    let state: Arc<OnceLock<Config>> = Default::default();
    // (url, whether the store still had the block when the hook was called)
    let seen: Arc<Mutex<Vec<(String, bool)>>> = Default::default();
    {
        let (state, seen, reads) = (state.clone(), seen.clone(), state.clone());
        // The block address: the store and nothing else.
        let block = axum::routing::get(move |axum::extract::Path(c): axum::extract::Path<String>| async move {
            let store = Store::open_for_tests(reads.get().unwrap()).unwrap();
            store.get_block(&c).await.unwrap().ok_or(axum::http::StatusCode::NOT_FOUND)
        });
        let app = axum::Router::new().route("/ipfs/{cid}", block).route(
            "/purge",
            axum::routing::post(move |axum::Json(b): axum::Json<serde_json::Value>| {
                let (state, seen) = (state.clone(), seen.clone());
                async move {
                    // A client of its own: connections belong to a runtime.
                    let store = Store::open_for_tests(state.get().unwrap()).unwrap();
                    let mut batch = vec![];
                    for u in b["urls"].as_array().unwrap() {
                        let u = u.as_str().unwrap().to_string();
                        let there = match u.split("/ipfs/").nth(1) {
                            Some(c) => store.get_block(c.split('?').next().unwrap()).await.unwrap().is_some(),
                            None => false,
                        };
                        batch.push((u, there));
                    }
                    seen.lock().unwrap().extend(batch);
                }
            }),
        );
        hook.set_nonblocking(true).unwrap();
        std::thread::spawn(move || rt().block_on(async move { axum::serve(tokio::net::TcpListener::from_std(hook).unwrap(), app).await.unwrap() }));
    }
    let blocks = addr.trim_end_matches("/purge").to_string();
    let srv = start(|c| {
        c.purge_hook = Some(addr.clone());
        c.block_url = Some(blocks.clone());
    });
    let _ = state.set(srv.cfg.clone());
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let there = |cid: &str| rt().block_on(Store::open_for_tests(&srv.cfg).unwrap().get_block(cid)).unwrap().is_some();
    // Whether the store still had it, each time the hook was told of it.
    let told = |cid: &str| {
        let want = [format!("{blocks}/ipfs/{cid}"), format!("{blocks}/ipfs/{cid}?format=raw")];
        for _ in 0..100 {
            let s = seen.lock().unwrap().clone();
            if want.iter().all(|w| s.iter().any(|(u, _)| u == w)) {
                return s.into_iter().filter(|(u, _)| want.contains(u)).map(|(_, there)| there).collect::<Vec<_>>();
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("{cid} was not purged: {:?}", seen.lock().unwrap());
    };
    let purged = |cid: &str| assert!(told(cid).iter().all(|there| !there), "purged while the store still served {cid}");

    let p = kunai_cli::publish_new(&inst, &seed, b"one\n", meta_for("text", None), &[]).unwrap();
    let pin = PinId::parse(&p.pin).unwrap();
    let p2 = kunai_cli::update(&inst, &seed, &pin, b"two\n", None, &[]).unwrap();
    assert!(there(&p.content) && there(&p2.content));
    kunai_cli::unpin(&inst, &seed, &pin, Some(1)).unwrap();
    assert!(!there(&p.content) && there(&p.version) && there(&p2.content));
    purged(&p.content);
    // The version's signed record stays while its pin does, so what was
    // said of it above does not count: once it was said, which is in another
    // request than the content's.
    told(&p.version);
    seen.lock().unwrap().clear();
    kunai_cli::unpin(&inst, &seed, &pin, None).unwrap();
    for c in [&p.version, &p2.version, &p2.content] {
        assert!(!there(c));
        purged(c);
    }

    // A takedown, without any setting that asks for it.
    let bad = kunai_cli::publish_new(&inst, &seed, b"bad\n", meta_for("text", None), &[]).unwrap();
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &bad.pin, "abuse")).unwrap();
    for c in [&bad.version, &bad.content] {
        assert!(!there(c));
        purged(c);
        assert_eq!(get(&format!("{}/ipfs/{c}", srv.base), &[]).status(), 451);
    }
}

#[test]
fn a_store_of_an_older_kunai_is_refused_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config::for_tests(dir.path().to_str().unwrap(), None);
    let store = Store::open(&cfg).unwrap();
    rt().block_on(store.put_raw_for_tests("blocks/bafyold", &b"x"[..])).unwrap();
    let e = rt().block_on(AppState::open(cfg)).err().expect("refused").to_string();
    assert!(e.contains("older kunai") && e.contains("blocks/"), "{e}");
}

/// Every answer of the API names the block address, and pages may connect to it.
#[test]
fn clients_are_told_the_block_address() {
    let srv = start(|c| c.block_url = Some("https://blocks.example/".into()));
    let inst = Instance::new(&srv.base);
    let p = kunai_cli::publish_new(&inst, &Seed::generate(), b"x\n", meta_for("text", None), &[]);
    let pin = match p {
        Ok(p) => p.pin,
        Err(e) => panic!("{e}"),
    };
    for path in [format!("/api/v1/ipns/{pin}"), format!("/api/v1/pins/{pin}")] {
        assert_eq!(h(&get(&format!("{}{path}", srv.base), &[]), "kunai-blocks"), "https://blocks.example");
    }
    let r = get(&format!("{}/", srv.base), &[("Accept", "text/html")]);
    assert!(h(&r, "content-security-policy").contains("connect-src 'self' https://blocks.example;"));
    // By default the server itself.
    let srv = start(|_| {});
    let r = get(&format!("{}/", srv.base), &[("Accept", "text/html")]);
    assert!(h(&r, "content-security-policy").contains("connect-src 'self';"));
    // An address with a path or a query cannot be a gateway.
    for bad in ["https://x.example/a", "https://x.example?a", "ftp://x.example", "x.example"] {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::for_tests(dir.path().to_str().unwrap(), None);
        cfg.block_url = Some(bad.into());
        assert!(rt().block_on(AppState::open(cfg)).err().expect(bad).to_string().contains("KUNAI_BLOCK_URL"));
    }
}

/// `kunai-server check-block-url` says what a public address gets wrong.
#[test]
fn the_block_address_can_be_checked() {
    use kunai_server::admin::check_block_url;
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let p = kunai_cli::publish_new(&inst, &seed, b"x\n", meta_for("text", None), &[]).unwrap();
    // The server, and the store's own address: right but for TLS and HTTP/2,
    // which IPFS nodes need and a test has not.
    for base in [Some(srv.base.clone()), store_address(&srv.cfg)].into_iter().flatten() {
        let found = rt().block_on(check_block_url(&srv.cfg, &base)).unwrap();
        assert!(found.iter().all(|l| l.ok || l.what.contains("HTTPS")), "{base}: {found:?}");
        assert!(found.iter().any(|l| l.ok && l.what.contains("matches its hash")), "{found:?}");
    }
    // An address that serves a listing, the tombstones and wrong bytes.
    let app = axum::Router::new().fallback(|| async { "<ListBucketResult>" });
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let bad = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || rt().block_on(async move { axum::serve(tokio::net::TcpListener::from_std(l).unwrap(), app).await.unwrap() }));
    let found = rt().block_on(check_block_url(&srv.cfg, &bad)).unwrap();
    for w in ["matches its hash", "no listing", "removed/", "bafkqaaa", "unknown block"] {
        assert!(found.iter().any(|l| !l.ok && l.what.contains(w)), "{w}: {found:?}");
    }
    let _ = p;
}

/// A takedown deletes a version's record from the store. Rebuilding the
/// index without a backup keeps the versions after it, and every other pin.
#[test]
fn reindex_after_a_takedown() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let p = kunai_cli::publish_new(&inst, &seed, b"one\n", meta_for("text", None), &[]).unwrap();
    let pin = PinId::parse(&p.pin).unwrap();
    let p2 = kunai_cli::update(&inst, &seed, &pin, b"two\n", None, &[]).unwrap();
    kunai_cli::update(&inst, &seed, &pin, b"three\n", None, &[]).unwrap();
    // The latest version of this one goes, so nothing of it can be rebuilt.
    let bad = kunai_cli::publish_new(&inst, &seed, b"bad\n", meta_for("text", None), &[]).unwrap();
    let other = kunai_cli::publish_new(&inst, &seed, b"other\n", meta_for("text", None), &[]).unwrap();
    for v in [&p2.version, &bad.version] {
        rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), v, "abuse")).unwrap();
    }
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = srv.cfg.clone();
    // The same store, and an empty index.
    if cfg.blockstore == "local" {
        std::process::Command::new("cp").args(["-R", &format!("{}/store", cfg.data)]).arg(dir.path()).status().unwrap();
    }
    cfg.data = dir.path().to_str().unwrap().into();
    rt().block_on(kunai_server::admin::reindex(cfg.clone())).unwrap();
    let db = kunai_server::db::Db::open(&format!("{}/kunai.db", cfg.data)).unwrap();
    assert_eq!(db.versions(&p.pin).unwrap().iter().map(|v| v.n).collect::<Vec<_>>(), [3]);
    assert_eq!(db.versions(&other.pin).unwrap().len(), 1);
    assert!(db.pin(&bad.pin).unwrap().is_none());
}
