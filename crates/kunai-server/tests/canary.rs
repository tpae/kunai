//! What tells the operator that it works: the canary, the hourly look at the
//! index and the store.

mod common;
#[path = "common/s3.rs"]
mod s3;

use common::{Server, get, within};
use kunai_core::keys::Seed;
use std::time::Duration;

fn metric(s: &Server, line: &str) -> Option<f64> {
    s.operator("/metrics").text().unwrap().lines().find_map(|l| l.strip_prefix(line)?.trim().parse().ok())
}

/// Every table with a pin in it, and the store.
fn traces(s: &Server) -> (i64, usize) {
    let n = ["pins", "versions", "usage", "held", "refs", "kept", "parents", "claims", "grants", "gc_queue", "removals", "kubo_queue", "staged"]
        .iter()
        .map(|t| s.count(&format!("SELECT count(*) FROM {t}")))
        .sum();
    fn files(d: &std::path::Path) -> usize {
        std::fs::read_dir(d).map_or(0, |r| r.flatten().map(|e| if e.path().is_dir() { files(&e.path()) } else { 1 }).sum())
    }
    (n, files(&s.data().join("store")))
}

#[test]
fn the_canary_runs_each_step_and_leaves_nothing() {
    // An instance that takes nobody's pins but those of accounts it knows,
    // and allows an address one write: neither is for the canary.
    let mut s = Server::stopped(&[]);
    let plans = s.dir.path().join("plans.toml");
    std::fs::write(&plans, "default = \"t\"\naccounts = \"listed\"\n[plans.t]\n[unclaimed]\npins_per_address_per_day = 1\n").unwrap();
    s.env.push(("KUNAI_PLANS".into(), plans.to_str().unwrap().into()));
    s.run(&[]);
    let before = traces(&s);
    assert_eq!(s.health()["canary"], "off");
    assert_eq!(metric(&s, "kunai_canary_ok_timestamp_seconds"), None);
    s.kill();

    let few: Vec<(&str, &str)> = ["IP", "PIN"]
        .iter()
        .flat_map(|w| {
            if *w == "IP" {
                [("KUNAI_RATE_IP_BURST", "1"), ("KUNAI_RATE_IP_PER_MIN", "0.001")]
            } else {
                [("KUNAI_RATE_PIN_BURST", "1"), ("KUNAI_RATE_PIN_PER_MIN", "0.001")]
            }
        })
        .chain([("KUNAI_CANARY_SECS", "1"), ("KUNAI_RATE_LINK_BURST", "1"), ("KUNAI_RATE_LINK_PER_MIN", "0.001")])
        .collect();
    s.run(&few);
    within("three runs", 20, || metric(&s, "kunai_canary_runs_total{result=\"ok\"}").unwrap_or(0.0) >= 3.0);
    let h = s.health();
    assert_eq!((&h["canary"]["ok"], &h["status"]), (&true.into(), &"ok".into()), "{h}");
    for step in ["publish", "share", "link", "block", "rekey", "unpin"] {
        assert_eq!(metric(&s, &format!("kunai_canary_step_ok{{step=\"{step}\"}}")), Some(1.0), "{step}");
        assert!(h["canary"]["secs"][step].as_f64().unwrap() > 0.0, "{h}");
    }
    assert_eq!(metric(&s, "kunai_canary_runs_total{result=\"failed\"}"), Some(0.0));
    // Nobody outside is told.
    assert!(!get(&s.url("/healthz")).text().unwrap().contains("canary"));
    s.kill();
    // A run may have been under way: the next one takes away what it left.
    s.run(&[("KUNAI_CANARY_SECS", "3")]);
    within("the last run", 20, || metric(&s, "kunai_canary_runs_total{result=\"ok\"}").unwrap_or(0.0) >= 1.0);
    assert_eq!(traces(&s), before);
    s.cli(&["fsck"]);
}

#[test]
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build: a release server has no kill points (cargo test without --release runs it)")]
fn the_next_canary_takes_away_what_a_kill_left() {
    let mut s = Server::start(&[]);
    let before = traces(&s);
    s.kill();
    s.run(&[("KUNAI_CANARY_SECS", "3600"), ("KUNAI_TEST_KILL_AT", "publish.committed")]);
    within("the end of a server that is killed", 20, || s.child.as_mut().unwrap().try_wait().unwrap().is_some());
    assert_ne!(traces(&s), before, "it was not cut off in the middle");
    s.run(&[("KUNAI_CANARY_SECS", "3")]);
    within("a run after that", 20, || metric(&s, "kunai_canary_runs_total{result=\"ok\"}").unwrap_or(0.0) >= 1.0);
    assert_eq!(traces(&s), before);
    s.cli(&["fsck"]);
}

#[test]
fn a_canary_that_fails_says_which_step() {
    let f = s3::Fake::start();
    let env = f.env();
    let mut s = Server::stopped(&env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect::<Vec<_>>());
    s.run(&[("KUNAI_CANARY_SECS", "1"), ("KUNAI_STORE_TIMEOUT_SECS", "1")]);
    within("a run", 20, || metric(&s, "kunai_canary_runs_total{result=\"ok\"}").unwrap_or(0.0) >= 1.0);
    f.is(s3::REFUSES);
    within("a failure", 20, || metric(&s, "kunai_canary_runs_total{result=\"failed\"}").unwrap_or(0.0) >= 2.0);
    assert_eq!(s.health()["canary"]["ok"], false);
    f.is(s3::WELL);
    within("well again", 20, || s.health()["canary"]["ok"] == true);
    // A block address that is not there: that step and no other.
    s.kill();
    s.run(&[("KUNAI_CANARY_SECS", "1"), ("KUNAI_BLOCK_URL", "http://127.0.0.1:9")]);
    within("a failure of the block address", 20, || metric(&s, "kunai_canary_step_ok{step=\"block\"}") == Some(0.0));
    let h = s.health();
    assert_eq!((h["canary"]["failed"].as_str(), h["status"].as_str()), (Some("block"), Some("degraded")), "{h}");
    assert!(s.log().contains("the canary's step `block` failed"));
}

#[test]
fn a_sample_finds_what_the_store_lost() {
    let mut s = Server::start(&[]);
    let seed = Seed::generate();
    let (pin, p) = s.publish(&seed, "one\n");
    for n in 0..30 {
        s.publish(&seed, &format!("more {n}\n"));
    }
    s.kill();
    // Seven at a time: it takes several to see all.
    s.run(&[("KUNAI_SAMPLE_SECS", "1"), ("KUNAI_SAMPLE_BLOCKS", "7")]);
    within("two rounds of nothing wrong", 60, || metric(&s, "kunai_sample_looked_at_total").unwrap_or(0.0) > 200.0);
    assert_eq!(metric(&s, "kunai_sample_disagreements"), Some(0.0));
    let store = s.data().join("store");
    let block = store.join("ipfs").join(&p.content);
    let kept = std::fs::read(&block).unwrap();
    std::fs::remove_file(&block).unwrap();
    std::fs::remove_file(store.join("ipns").join(pin.to_string())).unwrap();
    within("both are found", 60, || metric(&s, "kunai_sample_disagreements") == Some(2.0));
    let h = s.health();
    assert_eq!(h["status"], "degraded");
    assert!(h["sample"]["such_as"].to_string().contains(&p.content), "{h}");
    // It is put back, and no longer counts.
    std::fs::write(&block, kept).unwrap();
    within("the block is right again", 10, || metric(&s, "kunai_sample_disagreements") == Some(1.0));
    // What its owner removes is no disagreement.
    kunai_cli::unpin(&s.inst(), &seed, &pin, None).unwrap();
    within("nothing left", 10, || metric(&s, "kunai_sample_disagreements") == Some(0.0));
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(metric(&s, "kunai_sample_disagreements"), Some(0.0));
}
