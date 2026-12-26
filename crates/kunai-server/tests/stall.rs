//! A block store that does not answer: requests fail soon and say why, they
//! do not pile up, what needs no store goes on, and it is over when it is over.

mod common;
#[path = "common/s3.rs"]
mod s3;

use common::{Server, get, http};
use s3::{BREAKS_OFF, FAR, Fake, HANGS, REFUSES, WELL};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

fn timed<T>(f: impl FnOnce() -> T) -> (T, Duration) {
    let t = Instant::now();
    (f(), t.elapsed())
}

fn server(f: &Fake, more: &[(&str, &str)]) -> Server {
    let mut env: Vec<(String, String)> = f.env();
    env.extend(more.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    Server::start(&env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect::<Vec<_>>())
}

/// One client for all: making one takes longer than an answer.
fn client() -> &'static reqwest::blocking::Client {
    static C: std::sync::OnceLock<reqwest::blocking::Client> = std::sync::OnceLock::new();
    C.get_or_init(http)
}

/// The status and error code of a read of a block.
fn read(s: &Server, cid: &str) -> (u16, String) {
    let r = client().get(s.url(&format!("/ipfs/{cid}"))).timeout(Duration::from_secs(100)).send().unwrap();
    let code = r.status().as_u16();
    (code, r.json::<serde_json::Value>().ok().and_then(|v| v["error"].as_str().map(String::from)).unwrap_or_default())
}

#[test]
fn a_store_that_stalls_makes_requests_fail_soon_and_not_pile_up() {
    let f = Fake::start();
    let s = server(&f, &[("KUNAI_STORE_TIMEOUT_SECS", "2")]);
    let seed = kunai_core::keys::Seed::generate();
    let (_, p) = s.publish(&seed, "while it is well\n");
    let cid = p.version;
    assert_eq!(read(&s, &cid).0, 200);

    for (how, name) in [(HANGS, "hangs"), (BREAKS_OFF, "breaks off"), (REFUSES, "refuses")] {
        f.is(how);
        // The first ones wait as long as a request may, and no longer.
        let ((code, why), took) = timed(|| read(&s, &cid));
        assert_eq!((code, why.as_str()), (503, "store_unavailable"), "{name}");
        assert!(took < Duration::from_secs(5), "{name}: {took:?}");
        // Then many at once: each has its answer at once, the store is left
        // alone but for a look now and then.
        for _ in 0..3 {
            read(&s, &cid);
        }
        let asked = f.asked.load(Ordering::SeqCst);
        let (all, took) = timed(|| {
            std::thread::scope(|t| {
                let h: Vec<_> = (0..60).map(|_| t.spawn(|| timed(|| read(&s, &cid)))).collect();
                h.into_iter().map(|h| h.join().unwrap()).collect::<Vec<_>>()
            })
        });
        assert!(all.iter().all(|((c, _), _)| *c == 503), "{name}");
        assert!(took < Duration::from_secs(4), "{name}: 60 readers took {took:?}");
        let fast = all.iter().filter(|(_, t)| *t < Duration::from_millis(500)).count();
        assert!(fast >= 50, "{name}: only {fast} of 60 had their answer at once");
        let more = f.asked.load(Ordering::SeqCst) - asked;
        assert!(more <= 12, "{name}: the store was asked {more} times by 60 readers");
        // What needs no store works, and the operator sees it.
        let (r, took) = timed(|| http().get(s.url("/healthz")).send().unwrap().status().as_u16());
        assert!(r == 503 && took < Duration::from_secs(5), "{name}: health {r} after {took:?}");
        let (r, took) = timed(|| get(&s.url("/")).status().as_u16());
        assert!(r == 200 && took < Duration::from_secs(2), "{name}: a page {r} after {took:?}");
        let m = s.operator("/metrics").text().unwrap();
        let gone = m.lines().find_map(|l| l.strip_prefix("kunai_store_answers ")).map(str::to_string);
        assert_eq!(gone.as_deref(), Some("0"), "{name}: {m}");

        // Well again: within seconds, by itself.
        f.is(WELL);
        let t = Instant::now();
        while read(&s, &cid).0 != 200 {
            assert!(t.elapsed() < Duration::from_secs(8), "{name}: still not well");
            std::thread::sleep(Duration::from_millis(200));
        }
        common::within("publishing again", 8, || {
            kunai_cli::publish_new(&s.inst(), &seed, b"after it\n", kunai_core::lang::meta_for("text", None), &[]).is_ok()
        });
    }
    assert!(s.log().contains("does not answer"), "the operator is told: {}", s.log());
}

#[test]
fn a_publish_into_a_store_that_stalls_says_so_and_can_be_sent_again() {
    let f = Fake::start();
    let s = server(&f, &[("KUNAI_STORE_TIMEOUT_SECS", "2")]);
    let seed = kunai_core::keys::Seed::generate();
    f.is(HANGS);
    let draft = kunai_core::build::Draft { text: b"one\n", meta: kunai_core::lang::meta_for("text", None), findings: vec![] };
    let p = kunai_core::build::prepare_publish(&seed, 0, None, &draft, kunai_cli::now()).unwrap();
    let send = || http().post(s.url("/api/v1/publish")).body(p.body.encode()).timeout(Duration::from_secs(60)).send().unwrap();
    let (r, took) = timed(send);
    assert_eq!(r.status().as_u16(), 503);
    assert!(r.headers().contains_key("retry-after"));
    assert!(took < Duration::from_secs(6), "{took:?}");
    assert_eq!(s.count("SELECT count(*) FROM pins"), 0, "nothing half done is in the index");
    f.is(WELL);
    let t = Instant::now();
    while !send().status().is_success() {
        assert!(t.elapsed() < Duration::from_secs(8));
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Each version has a record of its own in the store, and a push of a few files a pack
/// of its own. A stream of a history asks for the next ones ahead: one after
/// the other they would take two round trips for each version.
#[test]
fn a_history_leaves_a_far_store_in_few_round_trips() {
    use kunai_cli::repo::{FileNode, build_files, publish_tree_new, update_tree};
    const N: usize = 40;
    let f = Fake::start();
    let mut s = server(&f, &[]);
    let seed = kunai_core::keys::Seed::generate();
    let files =
        |i: usize| std::collections::BTreeMap::from([("a/b/c.txt".to_string(), FileNode::File { data: format!("change {i}\n").into_bytes(), exec: false })]);
    let p = publish_tree_new(&s.inst(), &seed, None, false, &|k| build_files(&files(0), k), &|_, _, _, _| {}).unwrap();
    let pin = kunai_core::pinid::PinId::parse(&p.published.pin).unwrap();
    for i in 1..N {
        update_tree(&s.inst(), &seed, &pin, None, &|k, _| build_files(&files(i), k), &|_, _, _, _| {}).unwrap();
    }
    // Nothing is remembered of the writes.
    s.kill();
    s.run(&[]);
    let info = s.inst().pin_info(&pin).unwrap();
    let cids: Vec<&str> = info["versions"].as_array().unwrap().iter().map(|v| v["cid"].as_str().unwrap()).collect();
    assert_eq!(cids.len(), N);
    let ask: Vec<Vec<&str>> = cids.iter().enumerate().map(|(i, c)| std::iter::once(*c).chain(cids.get(i + 1).copied()).collect()).collect();
    f.is(FAR);
    let ask = serde_json::json!({ "versions": ask, "send": "all" });
    let (n, took) = timed(|| {
        let r = client().post(s.url("/api/v1/car")).json(&ask).send().unwrap();
        assert_eq!(r.status(), 200);
        r.bytes().unwrap().len()
    });
    assert!(n > N * 200, "{n} bytes");
    assert!(took < Duration::from_millis(50 * N as u64 / 2), "{took:?} for {N} versions");
}
