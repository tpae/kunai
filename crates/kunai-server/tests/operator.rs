//! What the operator sees and the public does not, and purges that wait
//! for a CDN that is away.

mod common;
use common::{Server, get, within};
use kunai_core::keys::Seed;
use serde_json::Value;
use std::sync::{Arc, Mutex};

/// The public answer says whether the instance is up and accepts pins, in
/// two words; the detail is at the operator's address only.
#[test]
fn healthz_tells_the_public_two_things() {
    let mut s = Server::start(&[]);
    let public = |s: &Server| {
        let r = get(&s.url("/healthz"));
        (r.status().as_u16(), r.json::<Value>().unwrap())
    };
    assert_eq!(public(&s), (200, serde_json::json!({ "up": true, "accepting_pins": true })));
    let h = s.health();
    assert_eq!((&h["status"], &h["index"], &h["blockstore"], &h["kubo"]), (&"ok".into(), &"ok".into(), &"ok".into(), &"disabled".into()), "{h}");
    assert!(h["disk"]["used_pct"].is_number() && h["kubo_queue"]["depth"] == 0 && h["purge_queue"]["depth"] == 0, "{h}");
    // The operator's address serves nothing else, and the public one says
    // nothing more to someone who knows of it.
    assert_eq!(s.operator("/api/v1/pins/x").status(), 404);

    s.kill();
    s.run(&[("KUNAI_DISK_HIGH_WATER_PCT", "0")]);
    assert_eq!(public(&s), (200, serde_json::json!({ "up": true, "accepting_pins": false })));
    assert_eq!(s.health()["degraded"], serde_json::json!(["disk"]));

    // Another process holds the index: kunai cannot write, and does not say why.
    let other = rusqlite::Connection::open(s.data().join("kunai.db")).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    assert_eq!(public(&s), (503, serde_json::json!({ "up": false, "accepting_pins": false })));
    assert_eq!(s.health()["index"], "down");
    other.execute_batch("ROLLBACK").unwrap();
}

/// An address that answers purges with `status`, which a test changes.
struct Cdn {
    url: String,
    status: Arc<Mutex<u16>>,
    /// URLs it said yes to.
    done: Arc<Mutex<Vec<String>>>,
}

fn cdn() -> Cdn {
    let (status, done) = (Arc::new(Mutex::new(500)), Arc::new(Mutex::new(vec![])));
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let (st, d) = (status.clone(), done.clone());
    let take = move |axum::Json(b): axum::Json<Value>| {
        let (st, d) = (st.clone(), d.clone());
        async move {
            let urls: Vec<String> = b.get("urls").or(b.get("files")).unwrap().as_array().unwrap().iter().map(|u| u.as_str().unwrap().into()).collect();
            let mut st = *st.lock().unwrap();
            // A receiver that refuses one URL, and every request with it in it.
            if st == 400 && !urls.iter().any(|u| u.contains("/api/v1/pins/")) {
                st = 200;
            }
            if st == 200 {
                d.lock().unwrap().extend(urls);
            }
            axum::http::StatusCode::from_u16(st).unwrap()
        }
    };
    let app = axum::Router::new().route("/hook", axum::routing::post(take.clone())).route("/client/v4/zones/z/purge_cache", axum::routing::post(take));
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async move { axum::serve(tokio::net::TcpListener::from_std(l).unwrap(), app).await.unwrap() })
    });
    Cdn { url, status, done }
}

/// Purges that fail stay queued, across a kill of the server, are counted
/// for the operator, and are sent once the CDN answers again.
#[test]
fn a_failed_purge_is_kept_and_sent_later() {
    let (hook, cf) = (cdn(), cdn());
    let mut s =
        Server::start(&[("KUNAI_PURGE_HOOK", &format!("{}/hook", hook.url)), ("KUNAI_CF_API", &cf.url), ("KUNAI_CF_ZONE", "z"), ("KUNAI_CF_TOKEN", "t")]);
    let seed = Seed::generate();
    let (pin, p) = s.publish(&seed, "one\n");
    kunai_cli::unpin(&s.inst(), &seed, &pin, None).unwrap();
    within("the failed purges are counted", 10, || {
        let q = s.health()["purge_queue"].clone();
        q["depth"].as_u64().unwrap() >= 12 && q["failed_before"].as_u64().unwrap() > 0
    });
    let h = s.health();
    assert_eq!((&h["status"], &h["degraded"]), (&"degraded".into(), &serde_json::json!(["purge"])), "{h}");
    // A command, which cannot wait for the CDN, leaves its purges too.
    let (denied, d) = s.publish(&seed, "two\n");
    let said = s.cli(&["deny", &denied.to_string()]);
    assert!(said.contains("stay queued"), "{said}");

    s.kill();
    for c in [&hook, &cf] {
        *c.status.lock().unwrap() = 200;
    }
    s.run(&[]);
    within("the queue is empty", 20, || s.health()["purge_queue"]["depth"] == 0);
    for c in [&hook, &cf] {
        let done = c.done.lock().unwrap();
        for want in [format!("/ipfs/{}?format=raw", p.content), format!("/ipfs/{}", d.content), format!("/api/v1/ipns/{pin}"), format!("/ipns/{denied}")] {
            assert!(done.contains(&s.url(&want)), "{want} was not purged: {done:?}");
        }
    }
    assert_eq!(s.health()["status"], "ok");
}

/// One URL that the CDN refuses does not hold up the others.
#[test]
fn a_refused_url_does_not_hold_up_the_rest() {
    let hook = cdn();
    *hook.status.lock().unwrap() = 400;
    let s = Server::start(&[("KUNAI_PURGE_HOOK", &format!("{}/hook", hook.url))]);
    let (pin, _) = s.publish(&Seed::generate(), "one\n");
    within("every other URL is purged", 10, || s.health()["purge_queue"]["depth"] == 1);
    assert!(hook.done.lock().unwrap().contains(&s.url(&format!("/ipns/{pin}"))));
    *hook.status.lock().unwrap() = 200;
    within("the last one is tried again", 15, || s.health()["purge_queue"]["depth"] == 0);
}

/// `name{labels} value` lines of `/metrics`, by all before the value.
fn metrics(s: &Server) -> std::collections::HashMap<String, f64> {
    let r = s.operator("/metrics");
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "text/plain; version=0.0.4; charset=utf-8");
    let text = r.text().unwrap();
    let mut out = std::collections::HashMap::new();
    let mut kinds = std::collections::HashSet::new();
    for l in text.lines() {
        if let Some(t) = l.strip_prefix("# TYPE ") {
            assert!(kinds.insert(t.split(' ').next().unwrap().to_string()), "declared twice: {t}");
            continue;
        }
        if l.starts_with('#') {
            continue;
        }
        let (name, v) = l.rsplit_once(' ').unwrap_or_else(|| panic!("no value: {l}"));
        let family = name.split('{').next().unwrap();
        let base = ["_bucket", "_sum", "_count"].iter().find_map(|x| family.strip_suffix(x)).unwrap_or(family);
        assert!(kinds.contains(family) || kinds.contains(base), "no TYPE for {l}");
        assert!(out.insert(name.to_string(), v.parse().unwrap_or_else(|_| panic!("no number: {l}"))).is_none(), "twice: {l}");
    }
    out
}

/// What the instance does is counted, at the operator's address alone:
/// requests by route and status, time, bytes, queues, limits, removals.
#[test]
fn metrics_count_what_happens() {
    let hook = cdn();
    let mut s = Server::start(&[("KUNAI_PURGE_HOOK", &format!("{}/hook", hook.url))]);
    assert_eq!(get(&s.url("/metrics")).status(), 404, "the public address has no metrics");
    let seed = Seed::generate();
    let (pin, _) = s.publish(&seed, "counted\n");
    get(&s.url(&format!("/api/v1/pins/{pin}")));
    get(&s.url("/api/v1/pins/x"));
    get(&s.url("/no/such/page"));
    let m = metrics(&s);
    let at = |k: &str| *m.get(k).unwrap_or_else(|| panic!("no {k}: {:#?}", m.keys()));
    assert_eq!(at(r#"kunai_requests_total{method="POST",route="/api/v1/publish",status="201"}"#), 1.0);
    assert_eq!(at(r#"kunai_requests_total{method="GET",route="/api/v1/pins/{pin}",status="200"}"#), 1.0);
    assert_eq!(at(r#"kunai_requests_total{method="GET",route="/api/v1/pins/{pin}",status="400"}"#), 1.0);
    assert!(at(r#"kunai_requests_total{method="GET",route="(no route)",status="404"}"#) >= 1.0);
    assert_eq!(at(r#"kunai_request_seconds_bucket{method="POST",route="/api/v1/publish",le="+Inf"}"#), 1.0);
    assert_eq!(at(r#"kunai_request_seconds_count{method="POST",route="/api/v1/publish"}"#), 1.0);
    assert!(at(r#"kunai_request_seconds_sum{method="POST",route="/api/v1/publish"}"#) > 0.0);
    assert!(at("kunai_received_bytes_total") > 300.0 && at("kunai_sent_bytes_total") > 300.0);
    assert!(at(r#"kunai_queue_depth{queue="purge"}"#) >= 1.0, "the hook answers 500, so purges wait");
    assert_eq!(at(r#"kunai_queue_depth{queue="kubo"}"#), 0.0);
    assert!(at(r#"kunai_store_operations_total{op="write"}"#) >= 3.0);
    assert_eq!((at(r#"kunai_store_errors_total{op="write"}"#), at("kunai_up"), at("kunai_accepting_pins")), (0.0, 1.0, 1.0));
    assert_eq!((at("kunai_unclaimed_pins"), at("kunai_panics_total")), (1.0, 0.0));
    assert!(at("kunai_resident_memory_bytes") > 1e6);

    kunai_cli::unpin(&s.inst(), &seed, &pin, None).unwrap();
    let (other, _) = s.publish(&seed, "for the operator\n");
    s.cli(&["remove", &other.to_string(), "--reason", "test"]);
    let m = metrics(&s);
    assert_eq!(m[r#"kunai_removals{by="operator"}"#], 1.0, "{m:#?}");
    s.kill();
    s.run(&[("KUNAI_RATE_IP_BURST", "1"), ("KUNAI_RATE_IP_PER_MIN", "1")]);
    let post = || common::http().post(s.url("/api/v1/publish")).body("x").send().unwrap().status().as_u16();
    assert_eq!((post(), post(), post()), (400, 429, 429));
    assert_eq!(metrics(&s)[r#"kunai_limit_hits_total{limit="rate_limited"}"#], 2.0);
    // What the store fails is counted, with the operation.
    s.kill();
    s.run(&[]);
    let (cid, store) = (s.publish(&seed, "broken\n").1.content, s.data().join("store"));
    let at = store.join("ipfs").join(&cid);
    std::fs::remove_file(&at).unwrap();
    // A file that is a link to itself cannot be opened.
    std::os::unix::fs::symlink(&cid, &at).unwrap();
    assert_eq!(get(&s.url(&format!("/ipfs/{cid}?format=raw"))).status(), 500);
    std::fs::rename(&store, s.data().join("away")).unwrap();
    std::fs::write(&store, "").unwrap();
    let m = metrics(&s);
    assert!(m[r#"kunai_store_errors_total{op="read"}"#] == 1.0 && m[r#"kunai_store_errors_total{op="list"}"#] == 1.0 && m["kunai_up"] == 0.0, "{m:#?}");
}

/// Whoever sees the public address answer finds the operator's there too.
#[test]
fn the_operators_address_is_there_first() {
    for _ in 0..10 {
        let mut s = Server::stopped(&[]);
        s.child = Some(s.command().arg("serve").stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap());
        while std::net::TcpStream::connect(("127.0.0.1", s.port)).is_err() {}
        assert!(std::net::TcpStream::connect(("127.0.0.1", s.operator)).is_ok());
    }
}

/// A method is a word a stranger makes up: it names no counter of its own,
/// or anyone could fill the server's memory with them.
#[test]
fn made_up_methods_share_one_counter() {
    use std::io::{Read, Write};
    let s = Server::start(&[]);
    for i in 0..50 {
        let mut c = std::net::TcpStream::connect(("127.0.0.1", s.port)).unwrap();
        write!(c, "SECRET{i} /plans HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").unwrap();
        let mut said = String::new();
        c.read_to_string(&mut said).unwrap();
        assert!(said.starts_with("HTTP/1.1 405"), "{said}");
    }
    let m = metrics(&s);
    assert_eq!(m[r#"kunai_requests_total{method="other",route="/plans",status="405"}"#], 50.0, "{m:#?}");
    assert!(!m.keys().any(|k| k.contains("SECRET")) && !s.log().contains("SECRET"));
}

/// A block store whose directory is gone (a disk that was not mounted, a
/// folder that was moved) is a failure that the operator sees and readers can
/// tell from a block that never was. Nothing is written into its place.
#[test]
fn a_store_that_is_gone_is_an_error_and_not_a_missing_block() {
    if std::env::var_os("KUNAI_TEST_S3").is_some() {
        return; // The directory is a local store's.
    }
    let mut s = Server::start(&[]);
    let seed = Seed::generate();
    let (_, p) = s.publish(&seed, "here\n");
    let block = s.url(&format!("/ipfs/{}", p.content));
    let never = s.url(&format!("/ipfs/{}", kunai_core::cids::raw_cid(b"never here")));
    assert_eq!((get(&block).status(), get(&never).status()), (reqwest::StatusCode::OK, reqwest::StatusCode::NOT_FOUND));

    let (at, away) = (s.data().join("store"), s.data().join("away"));
    std::fs::rename(&at, &away).unwrap();
    let r = get(&block);
    assert_eq!(r.status(), 503, "{:?}", r.text());
    let said = r.text().unwrap();
    assert!(said.contains("store_unavailable"), "{said}");
    assert_eq!(common::http().head(&block).send().unwrap().status(), 503);
    assert_eq!(get(&never).status(), 404, "the index still knows what it never had");
    let h = s.health();
    assert_eq!((&h["status"], &h["blockstore"]), (&"down".into(), &"down".into()), "{h}");
    assert!(s.operator("/metrics").text().unwrap().contains("kunai_store_errors_total{op=\"read\"} "));
    assert!(s.log().contains("the block store"), "{}", s.log());
    kunai_cli::publish_new(&s.inst(), &seed, b"not now\n", kunai_core::lang::meta_for("text", None), &[]).unwrap_err();
    assert!(!at.exists(), "a new store took the place of the one that is gone");

    // Nor does a start take an empty directory for the store of these pins.
    s.kill();
    let o = s.output(&["check"]);
    let said = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(!o.status.success() && said.contains("empty"), "{said}");
    let o = common::ended(s.command().arg("serve").stderr(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap(), 20)
        .expect("it started on an empty store");
    assert!(!o.status.success());
    let said = [o.stdout, o.stderr].concat();
    assert!(String::from_utf8_lossy(&said).contains("block store is empty"), "{}", String::from_utf8_lossy(&said));

    let _ = std::fs::remove_dir_all(&at);
    std::fs::rename(&away, &at).unwrap();
    s.run(&[]);
    assert_eq!(get(&block).status(), 200);
    assert_eq!(s.health()["status"], "ok");
}
