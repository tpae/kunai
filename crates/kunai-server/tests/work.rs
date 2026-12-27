//! Proof of work for pins without an account (KUNAI_WORK_BITS).

mod common;

use common::{Server, http};
use kunai_cli::now;
use kunai_core::build::{self, Draft};
use kunai_core::keys::Seed;
use kunai_core::work;
use serde_json::Value;

fn body(seed: &Seed, index: u64) -> (String, Vec<u8>) {
    let meta = kunai_core::lang::meta_for("text", None);
    let p = build::prepare_publish(seed, index, None, &Draft { text: b"hi\n", meta, findings: vec![] }, now()).unwrap();
    (seed.pin_key(index).pin_id().to_string(), p.body.encode())
}

fn post(s: &Server, path: &str, body: &[u8], answer: Option<&str>) -> (u16, Value) {
    let mut r = http().post(s.url(path)).header("Accept", "application/json").body(body.to_vec());
    if let Some(a) = answer {
        r = r.header(work::HEADER, a);
    }
    let r = r.send().unwrap();
    (r.status().as_u16(), r.json().unwrap_or_default())
}

#[test]
fn a_pin_without_an_account_needs_work_and_one_answer_does_for_it() {
    let s = Server::start(&[("KUNAI_WORK_BITS", "10"), ("KUNAI_CANARY_SECS", "1")]);
    let seed = Seed::generate();
    let (pin, b) = body(&seed, 0);
    let (code, v) = post(&s, "/api/v1/publish", &b, None);
    assert_eq!((code, &v["error"], &v["work"]["bits"]), (428, &"work_required".into(), &10.into()), "{v}");
    let challenge = v["work"]["challenge"].as_str().unwrap();
    assert!(challenge.starts_with(&format!("{pin}.")));
    let answer = work::solve(challenge, 10).unwrap();

    // Another pin's, a wrong number, fewer bits, a later hour: none will do.
    let (_, other) = body(&seed, 1);
    let bad = (0..).map(|n| format!("{challenge}.{n}")).find(|a| work::check(a, 10).is_none()).unwrap();
    let p: Vec<&str> = challenge.split('.').collect();
    let easy = work::solve(&format!("{}.{}.0.{}", p[0], p[1], p[3]), 0).unwrap();
    let later = work::solve(&format!("{}.{}.10.{}", p[0], p[1].parse::<u64>().unwrap() + 3600, p[3]), 10).unwrap();
    assert_eq!(post(&s, "/api/v1/publish", &other, Some(&answer)).0, 428);
    for a in [bad.as_str(), &easy, &later, "", ".", "a.b"] {
        assert_eq!(post(&s, "/api/v1/publish", &b, Some(a)).0, 428, "{a}");
    }
    assert_eq!(post(&s, "/api/v1/publish", &b, Some(&answer)).0, 201);

    // An account is no way around it: linking the first pin to one asks too.
    let claim = |index| build::prepare_claim(&seed, index, &s.base, "claim", now()).unwrap().encode();
    let (code, v) = post(&s, "/api/v1/claim", &claim(1), None);
    assert_eq!(code, 428, "{v}");
    let a = work::solve(v["work"]["challenge"].as_str().unwrap(), 10).unwrap();
    assert_eq!(post(&s, "/api/v1/claim", &claim(1), Some(&a)).0, 200);
    // Then there is an account, and no more work for its pins.
    assert_eq!(post(&s, "/api/v1/publish", &other, None).0, 201);
    assert_eq!(post(&s, "/api/v1/claim", &claim(2), None).0, 200);
    assert_eq!(post(&s, "/api/v1/publish", &body(&seed, 2).1, None).0, 201);
    // To unpin costs nothing.
    let gone = build::prepare_unpin(&seed, 0, &s.base, None, now()).unwrap().encode();
    assert_eq!(post(&s, "/api/v1/unpin", &gone, None).0, 200);
    // The canary is let through.
    common::within("the canary", 20, || s.health()["canary"]["ok"] == true);
    let m = s.operator("/metrics").text().unwrap();
    assert!(m.contains("kunai_work_total{result=\"asked\"}") && m.contains("kunai_work_total{result=\"done\"} 2"), "{m}");
}

#[test]
fn it_is_off_unless_asked_for() {
    let s = Server::start(&[]);
    assert_eq!(post(&s, "/api/v1/publish", &body(&Seed::generate(), 0).1, None).0, 201);
}
