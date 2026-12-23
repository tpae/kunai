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
    let mut s = Server::start(&[
        ("KUNAI_PURGE_HOOK", &format!("{}/hook", hook.url)),
        ("KUNAI_CF_API", &cf.url),
        ("KUNAI_CF_ZONE", "z"),
        ("KUNAI_CF_TOKEN", "t"),
    ]);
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
