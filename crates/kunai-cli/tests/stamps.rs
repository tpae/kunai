//! Timestamps end to end: the program, an instance, two calendars and two
//! sources of block headers, all on this machine.

mod common;
#[path = "common/sky.rs"]
mod sky;

use common::{Machine, Srv, start_with};
use kunai_core::cids;
use kunai_core::ots;
use serde_json::{Value, json};
use sky::{Mood, Sky};
use std::process::Command;
use std::time::{Duration, Instant};

/// 2026-05-04 12:00:00 UTC.
const MAY: u32 = 1_777_896_000;

struct Set {
    sky: Sky,
    srv: Srv,
    data: String,
    cfg: kunai_server::Config,
}

/// An instance that looks again after so many seconds.
fn set(pause: u64) -> Set {
    let sky = Sky::new();
    let (mut data, mut cfg) = (String::new(), None);
    let srv = start_with(|c| {
        (c.calendars, c.bitcoin_sources, c.stamp_pause_secs) = (sky.calendars(), sky.sources(), pause);
        data = c.data.clone();
        cfg = Some(c.clone());
    });
    Set { sky, srv, data, cfg: cfg.unwrap() }
}

impl Set {
    fn machine(&self) -> Clock<'_> {
        Clock { m: Machine::new(&self.srv), set: self }
    }
    fn srv_dir(&self) -> &std::path::Path {
        std::path::Path::new(&self.data)
    }
    fn count(&self, sql: &str) -> u64 {
        rusqlite::Connection::open(format!("{}/kunai.db", self.data)).unwrap().query_row(sql, [], |r| r.get(0)).unwrap()
    }
    fn text(&self, sql: &str) -> String {
        rusqlite::Connection::open(format!("{}/kunai.db", self.data)).unwrap().query_row(sql, [], |r| r.get(0)).unwrap()
    }
    fn sql(&self, sql: &str, p: &[&dyn rusqlite::ToSql]) -> usize {
        rusqlite::Connection::open(format!("{}/kunai.db", self.data)).unwrap().execute(sql, p).unwrap()
    }
}

/// A machine that has the calendars and sources of the set.
struct Clock<'a> {
    m: Machine,
    set: &'a Set,
}

struct Ran {
    ok: bool,
    out: String,
    err: String,
}

impl Clock<'_> {
    fn command(&self, args: &[&str]) -> Command {
        let mut c = self.m.command(args);
        c.env("KUNAI_CALENDARS", self.set.sky.calendars()).env("KUNAI_BITCOIN_SOURCES", self.set.sky.sources());
        c
    }
    fn ended(mut c: Command) -> Ran {
        let o = c.output().unwrap();
        let text = |b: Vec<u8>| String::from_utf8(b).unwrap().trim_end().to_string();
        Ran { ok: o.status.success(), out: text(o.stdout), err: text(o.stderr) }
    }
    fn run(&self, args: &[&str]) -> Ran {
        Self::ended(self.command(args))
    }
    #[track_caller]
    fn ok(&self, args: &[&str]) -> String {
        let r = self.run(args);
        assert!(r.ok, "{args:?}: {}", r.err);
        r.out
    }
    #[track_caller]
    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.ok(&[&["--json"], args].concat())).unwrap()
    }
    /// The code that `kunai proof` refuses with, the same in both of its forms.
    #[track_caller]
    fn code(&self, of: &str) -> String {
        let r = self.run(&["--json", "proof", of]);
        assert!(!r.ok, "{}", r.out);
        let v: Value = serde_json::from_str(&r.out).unwrap();
        let code = v["error"].as_str().unwrap().to_string();
        assert!(r.err.contains(&format!("{code}: ")) && !v["message"].as_str().unwrap().is_empty(), "{}", r.err);
        code
    }
    fn publish(&self, text: &str) -> Value {
        self.json(&["publish", &self.m.file("sealed-name.md", text)])
    }
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_else(|| panic!("{v} is no text"))
}

fn get(url: &str) -> reqwest::blocking::Response {
    reqwest::blocking::Client::builder().no_proxy().build().unwrap().get(url).send().unwrap()
}
fn header(r: &reqwest::blocking::Response, k: &str) -> String {
    r.headers().get(k).map(|v| v.to_str().unwrap().to_string()).unwrap_or_default()
}

fn within(what: &str, f: impl Fn() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Stamped on the machine, completed by the instance, checked by a stranger.
#[test]
fn a_version_is_stamped_completed_and_checked() {
    let all = set(1);
    let a = all.machine();
    let p = a.publish("the words\n");
    let (pin, version) = (s(&p["pin"]), s(&p["version"]));
    assert_eq!(all.sky.requests(), 0, "publishing stamps nothing");
    let link = a.m.ok(&["share", pin]); // with no calendar set
    assert_eq!(all.sky.requests(), 0);
    let stranger = all.machine();
    assert_eq!(stranger.code(&link), "no_proof");
    let r = get(&format!("{link}/proof"));
    assert_eq!((r.status().as_u16(), header(&r, "kunai-error")), (404, "no_proof".into()));
    assert_eq!(header(&get(&link), "kunai-timestamp"), "none");

    let t = a.json(&["stamp", pin]);
    assert_eq!(
        (&t["state"], &t["sent"], &t["uploaded"], &t["n"], &t["version"]),
        (&json!("pending"), &json!(true), &json!(true), &json!(1), &json!(version)),
        "{t}"
    );
    assert_eq!((t["calendars"].as_array().unwrap().len(), &t["failed"], &t["existed_by"]), (2, &json!([]), &Value::Null));
    // Each got one value of 32 bytes, and it is not the digest in the version's CID.
    let digest = ots::digest_of(&cids::parse(version).unwrap()).unwrap().to_vec();
    let sent = all.sky.digests();
    assert_eq!((sent.len(), sent[0].len(), &sent[0]), (2, 32, &sent[1]));
    assert_ne!(sent[0], digest);
    assert!(!all.sky.heard().contains(&digest.iter().map(|b| format!("{b:02x}")).collect::<String>()));
    let again = a.json(&["stamp", pin]);
    assert_eq!((&again["sent"], &again["state"], all.sky.digests().len()), (&json!(false), &json!("pending"), 2), "it is not sent again");

    let r = get(&format!("{link}/proof"));
    assert_eq!((header(&r, "kunai-timestamp"), header(&r, "content-type"), header(&r, "etag")), ("pending".into(), ots::MIME.into(), "".into()));
    assert_eq!((header(&r, "cache-control"), header(&r, "kunai-version")), ("no-store".into(), version.into()));
    let bytes = r.bytes().unwrap().to_vec();
    assert_eq!(bytes, std::fs::read(s(&t["file"])).unwrap());
    let v = stranger.json(&["proof", &link]);
    assert_eq!((&v["state"], &v["existed_by"], &v["n"], &v["version"]), (&json!("pending"), &Value::Null, &json!(1), &json!(version)), "{v}");
    assert!(stranger.ok(&["proof", &link]).starts_with("Timestamp pending"));
    let tag = header(&get(&format!("{link}/about")), "etag");

    all.sky.confirm(900_000, MAY);
    within("the instance completes it", || header(&get(&link), "kunai-timestamp").starts_with("complete"));
    assert_eq!(header(&get(&link), "kunai-timestamp"), format!("complete; block=900000; time={MAY}"));
    let r = get(&format!("{link}/about"));
    assert_ne!(header(&r, "etag"), tag);
    let about: Value = r.json().unwrap();
    assert_eq!(about["timestamp"], json!({ "state": "complete", "block": 900_000, "time": MAY }), "{about}");
    assert_eq!(about["paths"]["proof"], format!("{link}/proof"));

    let v = stranger.json(&["proof", &link]);
    assert_eq!(
        (&v["state"], &v["block"], &v["time"], &v["existed_by"]),
        (&json!("complete"), &json!(900_000), &json!(MAY), &json!("2026-05-04T12:00:00Z")),
        "{v}"
    );
    assert_eq!((v["sources"].as_array().unwrap().len(), v["calendars"].as_array().unwrap().len(), s(&v["block_hash"]).len()), (2, 2, 64));
    assert!(s(&v["author_says"]).starts_with("20"));
    let text = stranger.ok(&["proof", &link]);
    assert!(text.starts_with("Existed by 2026-05-04T12:00:00Z, block 900000\n") && text.contains("\nAuthor says 20"), "{text}");

    // verify says it too, and what content the version holds.
    let v = stranger.json(&["verify", &link]);
    assert_eq!((&v["proof"]["state"], &v["proof"]["block"]), (&json!("complete"), &json!(900_000)));
    assert_eq!(
        v["content_id"],
        json!({ "id": kunai_core::git::blob_id(b"the words\n").iter().map(|b| format!("{b:02x}")).collect::<String>(), "kind": "blob", "read": true })
    );
    assert!(stranger.ok(&["verify", &link]).contains("  time     Existed by 2026-05-04T12:00:00Z, block 900000\n"));
    let v = stranger.json(&["verify", &link, "--gateway", &all.srv.base]);
    assert_eq!(v["proof"]["state"], "not asked");

    // Nobody but the instance was told anything of the pin.
    let (heard, token) = (all.sky.heard(), link.rsplit('/').next().unwrap());
    for x in [pin, version, token, "sealed-name", "the words", s(&p["address"])] {
        assert!(!heard.contains(x), "{x} in {heard}");
    }
    assert!(!String::from_utf8_lossy(&bytes).contains("/s/"));

    // The proof goes with its version.
    a.ok(&["unpin", pin]);
    assert!(stranger.run(&["proof", &link]).err.contains("this link does not work"));
    assert_eq!(all.sql("DELETE FROM proofs", &[]), 0);
}

/// The machine completes a proof itself, and all that it keeps at once.
#[test]
fn upgrade_from_the_machine() {
    let all = set(80_000);
    let a = all.machine();
    let (p, q) = (a.publish("one\n"), a.publish("two\n"));
    a.ok(&["stamp", s(&p["pin"])]);
    a.ok(&["stamp", s(&q["pin"]), "--version", "1"]);
    let r = a.run(&["stamp", s(&p["pin"]), "--upgrade"]);
    assert!(r.ok && r.out.contains("Timestamp pending") && r.err.contains("has not confirmed"), "{} {}", r.out, r.err);
    all.sky.confirm(900_001, MAY);
    let v = a.json(&["stamp", s(&p["pin"]), "--upgrade"]);
    assert_eq!(
        (&v["state"], &v["block"], &v["existed_by"], &v["uploaded"]),
        (&json!("complete"), &json!(900_001), &json!("2026-05-04T12:00:00Z"), &json!(true)),
        "{v}"
    );
    let v = a.json(&["stamp", "--upgrade"]);
    assert_eq!((v["proofs"].as_array().unwrap().len(), &v["proofs"][0]["version"], &v["proofs"][0]["uploaded"]), (1, &q["version"], &json!(true)), "{v}");
    assert_eq!(a.ok(&["stamp", "--upgrade"]), "no proof on this machine is pending");
    let v = a.json(&["proof", s(&q["pin"])]);
    assert_eq!((&v["state"], &v["block"]), (&json!("complete"), &json!(900_001)));
    let other = a.publish("three\n");
    assert!(a.run(&["stamp", s(&other["pin"]), "--upgrade"]).err.contains("no timestamp to complete"));
}

/// Each with a code of its own.
#[test]
fn what_is_not_right_is_refused() {
    let all = set(80_000);
    let a = all.machine();
    let (p, q) = (a.publish("one\n"), a.publish("two\n"));
    let (pin, version) = (s(&p["pin"]), s(&p["version"]));
    a.ok(&["stamp", pin]);
    a.ok(&["stamp", s(&q["pin"])]);
    all.sky.confirm(900_002, MAY);
    let file = s(&a.json(&["stamp", pin, "--upgrade"])["file"]).to_string();
    a.ok(&["stamp", s(&q["pin"]), "--upgrade"]);
    let (good, other) = (std::fs::read(&file).unwrap(), std::fs::read(file.replace(version, s(&q["version"]))).unwrap());
    let link = a.m.ok(&["share", pin]);
    let b = all.machine();
    assert!(b.run(&["proof", &link]).ok);

    // Whatever the instance hands out is checked.
    let gives = |x: &[u8]| assert_eq!(all.sql("UPDATE proofs SET proof = ?2 WHERE version = ?1", &[&version, &x]), 1);
    gives(&other);
    assert_eq!(b.code(&link), "proof_other_version");
    gives(&good[..good.len() - 1]);
    assert_eq!(b.code(&link), "proof_invalid");
    gives(&vec![8; ots::MAX_PROOF + 1]);
    assert_eq!(b.code(&link), "proof_invalid");
    let at = all.sky.calendars();
    let port = at.split(',').next().unwrap().rsplit(':').next().unwrap();
    let find = good.windows(port.len()).rposition(|w| w == port.as_bytes()).unwrap();
    let mut foreign = good.clone();
    foreign[find + port.len() - 1] ^= 1;
    gives(&foreign);
    let before = all.sky.requests();
    assert_eq!(b.code(&link), "proof_calendar");
    assert_eq!(all.sky.requests(), before, "nobody is asked for it");
    // One that leads to another root: a byte on the way is changed.
    // (The calendars' marks are "http", without what follows a pending one.)
    let mut bent = good.clone();
    for at in (1..good.len() - 4).filter(|i| good[*i..].starts_with(b"http") && good[i - 2] == 0xf1) {
        bent[at] = b'H';
    }
    gives(&bent);
    assert_eq!(b.code(&link), "proof_mismatch");
    // verify and compare tell it, and compare fails.
    let v = b.json(&["verify", &link]);
    assert_eq!((&v["proof"]["state"], &v["proof"]["error"]), (&json!("failed"), &json!("proof_mismatch")));
    let r = b.run(&["--json", "compare", &link, &link]);
    assert!(!r.ok && serde_json::from_str::<Value>(&r.out).unwrap()["earlier"].is_null());
    gives(&good);

    // The sources.
    all.sky.mood(3, Mood::Lies);
    assert_eq!(b.code(&link), "headers_disagree");
    for m in [Mood::Down, Mood::Redirects] {
        all.sky.mood(3, m);
        assert_eq!(b.code(&link), "headers_missing");
    }
    all.sky.mood(2, Mood::Down);
    assert_eq!(b.code(&link), "headers_missing");
    for i in [2, 3] {
        all.sky.mood(i, Mood::Well);
    }
    assert!(b.run(&["proof", &link]).ok);
    // The instance is no source of a header for what it holds itself.
    let one = all.sky.sources().split(',').next().unwrap().to_string();
    let mut c = b.command(&["--json", "proof", &link]);
    c.env("KUNAI_BITCOIN_SOURCES", format!("{one},{}/x", all.srv.base));
    let r = Clock::ended(c);
    assert!(!r.ok && r.out.contains("headers_missing"), "{}", r.out);
    for (k, v) in [("KUNAI_BITCOIN_SOURCES", one.as_str()), ("KUNAI_CALENDARS", "https://one.example")] {
        let mut c = b.command(&["proof", &link]);
        c.env(k, v);
        let r = Clock::ended(c);
        assert!(!r.ok && r.err.contains(k), "{}", r.err);
    }

    // The instance refuses the same from an owner.
    let seed = kunai_core::keys::Seed::from_text(&a.m.ok(&["key", "export"])).unwrap();
    let id = kunai_core::pinid::PinId::parse(pin).unwrap();
    let index = kunai_cli::index_of(&seed, &id);
    let index = index.unwrap_or(0);
    let post = |v: &str, proof: &[u8]| {
        let body = kunai_core::build::prepare_proof(&seed, index, &all.srv.base, &cids::parse(v).unwrap(), proof.to_vec(), kunai_cli::now()).unwrap().encode();
        let r = reqwest::blocking::Client::builder().no_proxy().build().unwrap().post(format!("{}/api/v1/proofs", all.srv.base)).body(body).send().unwrap();
        header(&r, "kunai-error")
    };
    all.sql("DELETE FROM proofs", &[]);
    assert_eq!(post(version, &other), "proof_other_version");
    assert_eq!(post(version, &good[..100]), "proof_invalid");
    assert_eq!(post(version, &foreign), "proof_calendar");
    assert_eq!(post(version, &bent), "proof_mismatch");
    assert_eq!(post(s(&q["version"]), &other), "not_found", "another pin's version");
    assert_eq!(all.sql("DELETE FROM proofs", &[]), 0);
    assert_eq!(post(version, &good), "");
}

/// One explorer and a node of one's own are two sources, for the instance and
/// for the machine.
#[test]
fn a_node_of_ones_own_is_a_source() {
    let sky = Sky::new();
    let both = sky.sources();
    let (one, node) = both.split_once(',').unwrap();
    let srv = start_with(|c| {
        (c.calendars, c.bitcoin_sources, c.stamp_pause_secs) = (sky.calendars(), one.into(), 1);
        c.bitcoin_node = Some(node.into());
    });
    let m = Machine::new(&srv);
    let run = |args: &[&str]| {
        let mut c = m.command(args);
        c.env("KUNAI_CALENDARS", sky.calendars()).env("KUNAI_BITCOIN_SOURCES", one).env("KUNAI_BITCOIN_NODE", node);
        Clock::ended(c)
    };
    let p: Value = serde_json::from_str(&run(&["--json", "publish", &m.file("a.md", "one\n")]).out).unwrap();
    let pin = s(&p["pin"]);
    assert!(run(&["stamp", pin]).ok);
    sky.confirm(900_030, MAY);
    let link = m.ok(&["share", pin]);
    within("the instance completes it", || header(&get(&link), "kunai-timestamp").contains("block=900030"));
    let r = run(&["--json", "proof", pin]);
    let v: Value = serde_json::from_str(&r.out).unwrap();
    assert_eq!((&v["state"], &v["sources"][1]), (&json!("complete"), &json!("your node")), "{v}");
    sky.mood(3, Mood::Lies);
    assert!(run(&["proof", pin]).err.contains("headers_disagree"));
    // Neither says the node's address, which may hold a password.
    sky.mood(3, Mood::Down);
    let r = run(&["proof", pin]);
    assert!(!r.ok && r.err.contains("headers_missing") && !r.err.contains(node), "{}", r.err);
}

/// A share is never late or lost for a calendar's sake.
#[test]
fn share_stamps_what_it_shares_once() {
    let all = set(80_000);
    let a = all.machine();
    let p = a.publish("one\n");
    let pin = s(&p["pin"]);
    let r = a.run(&["share", pin]);
    assert!(r.ok && r.out.contains("/s/") && r.out.lines().count() == 1, "{}", r.out);
    assert_eq!(all.sky.digests().len(), 2);
    assert_eq!(header(&get(&r.out), "kunai-timestamp"), "pending");
    a.ok(&["share", pin]);
    assert_eq!(all.sky.digests().len(), 2, "it has a proof");
    // Another version is another matter; one that is named is the one stamped.
    a.ok(&["update", pin, &a.m.file("sealed-name.md", "two\n")]);
    a.ok(&["share", pin, "--version", "1"]);
    assert_eq!(all.sky.digests().len(), 2);
    a.ok(&["share", pin]);
    assert_eq!(all.sky.digests().len(), 4);

    // One calendar is enough, and the other is named.
    all.sky.mood(1, Mood::Down);
    let v = a.run(&["--json", "publish", "--share", "1h", &a.m.file("b.md", "three\n")]);
    let j: Value = serde_json::from_str(&v.out).unwrap();
    assert!(v.ok && v.err.contains("warning: timestamp: http://"), "{}", v.err);
    assert_eq!(header(&get(s(&j["share"]["link"])), "kunai-timestamp"), "pending");
    // One that names a calendar that is not on the list is not used.
    all.sky.mood(0, Mood::Lies);
    let r = a.run(&["share", s(&a.publish("four\n")["pin"])]);
    assert!(r.ok && r.out.contains("/s/") && r.err.contains("elsewhere.example"), "{}", r.err);
    for (m, longest) in [(Mood::Down, 3), (Mood::Silent, 8)] {
        all.sky.mood(0, m);
        all.sky.mood(1, m);
        let pin = a.publish(&format!("{m:?}\n"));
        let t = Instant::now();
        let r = a.run(&["share", s(&pin["pin"])]);
        assert!(r.ok && r.out.contains("/s/") && r.err.contains("warning: the link works"), "{}", r.err);
        assert!(t.elapsed() < Duration::from_secs(longest), "{:?}", t.elapsed());
        assert_eq!(header(&get(&r.out), "kunai-timestamp"), "none");
    }
}

#[test]
fn compare_says_which_block_is_earlier_and_no_more() {
    let all = set(80_000);
    let (a, b) = (all.machine(), all.machine());
    let made = |c: &Clock, text: &str| {
        let p = c.publish(text);
        (s(&p["pin"]).to_string(), c.m.ok(&["share", s(&p["pin"])]))
    };
    let ((p, x), (q, y), (r, z)) = (made(&a, "same\n"), made(&b, "same\n"), made(&b, "other\n"));
    let c = all.machine();
    let of = |x: &str, y: &str| {
        let v = c.json(&["compare", x, y]);
        (v["earlier"].clone(), v["same_content"].as_bool().unwrap(), s(&v["says"]).to_string())
    };
    assert_eq!(of(&x, &y), (Value::Null, true, "Neither has a completed proof; the content IDs match".into()));
    b.ok(&["stamp", &q]);
    b.ok(&["stamp", &r]);
    all.sky.confirm(900_010, MAY);
    b.ok(&["stamp", "--upgrade"]);
    assert_eq!(of(&x, &y), (Value::Null, true, "A has no completed proof; the content IDs match".into()));
    a.ok(&["stamp", &p]);
    assert_eq!(of(&y, &x).2, "B has no completed proof; the content IDs match");
    all.sky.confirm(900_020, MAY + 6000);
    a.ok(&["stamp", "--upgrade"]);
    assert_eq!(of(&x, &y), (json!("b"), true, "B has the earlier block; the content IDs match".into()));
    assert_eq!(of(&y, &x).0, "a");
    assert_eq!(of(&y, &z), (json!("tie"), false, "They tie: both have the same block; the content IDs differ".into()));
    // Both on standard input or in the environment, and on no command line.
    let mut e = c.command(&["compare"]);
    e.env("KUNAI_LINK", format!("{x} {y}"));
    let text = Clock::ended(e).out;
    assert!(text.contains("A  Existed by 2026-05-04T13:40:00Z, block 900020") && text.ends_with("B has the earlier block; the content IDs match"), "{text}");
    for word in ["original", "first", "owner", "copied"] {
        assert!(!text.to_lowercase().contains(word), "{word}: {text}");
    }
    let i = c.m.run_with(&["compare", "-", "-"], None, &format!("{x}\n{y}\n"));
    assert!(i.out.contains("the content IDs match"), "{} {}", i.out, i.err);
}

/// The instance stamps when the owner asks, as the app does; within limits.
#[test]
fn the_instance_stamps_for_the_owner() {
    let sky = Sky::new();
    let srv = start_with(|c| {
        (c.calendars, c.bitcoin_sources, c.stamp_pause_secs) = (sky.calendars(), sky.sources(), 80_000);
        c.rate_pin_stamps_per_hour = 1.0;
    });
    let inst = kunai_cli::Instance::new(&srv.base);
    let seed = kunai_core::keys::Seed::generate();
    let dir = tempfile::tempdir().unwrap();
    // SAFETY: the only place in this file that reads it in this process.
    unsafe { std::env::set_var("KUNAI_CONFIG_DIR", dir.path()) };
    let p = kunai_cli::publish_new(&inst, &seed, b"x\n", kunai_core::lang::meta_for("text", None), &[]).unwrap();
    let pin = kunai_core::pinid::PinId::parse(&p.pin).unwrap();
    let index = kunai_cli::index_of(&seed, &pin).unwrap();
    let ask = |by: &kunai_core::keys::Seed, v: &str| {
        let body = kunai_core::build::prepare_stamp(by, index, &srv.base, &cids::parse(v).unwrap(), kunai_cli::now()).unwrap().encode();
        let c = reqwest::blocking::Client::builder().no_proxy().build().unwrap();
        let r = c.post(format!("{}/api/v1/proofs/stamp", srv.base)).header("Accept", "application/json").body(body).send().unwrap();
        (r.status().as_u16(), r.json::<Value>().unwrap())
    };
    assert_eq!(ask(&kunai_core::keys::Seed::generate(), &p.version).0, 404, "another key");
    assert_eq!(sky.requests(), 0);
    let (st, v) = ask(&seed, &p.version);
    assert_eq!((st, &v["state"], v["calendars"].as_array().unwrap().len()), (201, &json!("pending"), 2), "{v}");
    assert_eq!(ask(&seed, &p.version).0, 200);
    let (digest, sent) = (ots::digest_of(&cids::parse(&p.version).unwrap()).unwrap().to_vec(), sky.digests());
    assert_eq!((sent.len(), sent[0].len(), &sent[0]), (2, 32, &sent[1]), "once to each, and nothing else");
    assert_ne!(sent[0], digest);
    let two = kunai_cli::update(&inst, &seed, &pin, b"y\n", None, &[]).unwrap();
    let (st, v) = ask(&seed, &two.version);
    assert_eq!((st, &v["error"]), (429, &json!("rate_limited")));
    assert_eq!(sky.digests().len(), 2);
}

/// Two stamps of one version have nothing in common for a calendar.
#[test]
fn a_calendar_cannot_tell_two_stamps_of_one_version() {
    let all = set(80_000);
    let a = all.machine();
    let p = a.publish("one\n");
    let file = s(&a.json(&["stamp", s(&p["pin"])])["file"]).to_string();
    std::fs::remove_file(file).unwrap();
    all.sql("DELETE FROM proofs", &[]);
    a.ok(&["stamp", s(&p["pin"])]);
    let sent = all.sky.digests();
    assert_eq!(sent.len(), 4);
    assert_ne!(sent[0], sent[2]);
}

/// A stranger who knows a pin and its versions learns nothing of proofs.
#[test]
fn a_proof_is_for_the_owner_and_for_who_has_a_link() {
    let all = set(80_000);
    let a = all.machine();
    let p = a.publish("one\n");
    let (pin, version) = (s(&p["pin"]), s(&p["version"]));
    let said = || {
        ["api/v1/proofs/", "ipfs/", "v/"]
            .map(|at| format!("{}/{at}{version}", all.srv.base))
            .into_iter()
            .chain([format!("{}/api/v1/pins/{pin}", all.srv.base), format!("{}/p/{pin}", all.srv.base), format!("{}/api/v1/ipns/{pin}", all.srv.base)])
            .map(|u| {
                let r = get(&u);
                let mut h: Vec<String> = r.headers().iter().filter(|(k, _)| *k != "date").map(|(k, v)| format!("{k}: {v:?}")).collect();
                h.sort();
                (r.status().as_u16(), h, r.bytes().unwrap().to_vec())
            })
            .collect::<Vec<_>>()
    };
    let before = said();
    assert_eq!(before[0].0, 404);
    a.ok(&["stamp", pin]);
    assert_eq!(said(), before, "with a pending proof");
    all.sky.confirm(900_003, MAY);
    a.ok(&["stamp", pin, "--upgrade"]);
    assert_eq!(said(), before, "with a complete one");
    // Nor does it answer for what is no version of it.
    let none = get(&format!("{}/api/v1/proofs/{pin}", all.srv.base));
    assert_eq!(none.bytes().unwrap(), before[0].2);

    // The owner has it from any machine with the key.
    let key = a.m.ok(&["key", "export"]);
    let other = all.machine();
    let mut c = other.command(&["--json", "proof", pin]);
    c.env("KUNAI_SEED", &key);
    let r = Clock::ended(c);
    assert_eq!(serde_json::from_str::<Value>(&r.out).unwrap()["block"], 900_003, "{}", r.err);

    // A link shows the proofs of the versions that it shows, and no others.
    a.ok(&["update", pin, &a.m.file("sealed-name.md", "two\n")]);
    let (first, latest) = (a.m.ok(&["share", pin, "--version", "1"]), a.m.ok(&["share", pin]));
    assert_eq!(other.json(&["proof", &first])["block"], 900_003);
    assert_eq!(other.json(&["proof", &latest, "--version", "1"])["block"], 900_003);
    let two = s(&a.json(&["get", pin])["version"]).to_string();
    a.ok(&["stamp", pin]);
    let lookup = |l: &str| kunai_core::util::b64url(&kunai_core::grant::Token::parse(l.rsplit('/').next().unwrap()).unwrap().lookup());
    let ask = |l: &str, v: &str| get(&format!("{}/api/v1/grants/{}/proof/{v}", all.srv.base, lookup(l))).status().as_u16();
    assert_eq!((ask(&first, version), ask(&first, &two), ask(&latest, version), ask(&latest, &two)), (200, 404, 200, 200));
    let q = a.publish("three\n");
    a.ok(&["stamp", s(&q["pin"])]);
    assert_eq!(ask(&latest, s(&q["version"])), 404, "another pin's");
}

/// A block of May cannot hold a version that was made in December.
#[test]
fn a_proof_from_before_the_version_is_told() {
    let all = set(80_000);
    let a = all.machine();
    let p = a.publish("one\n");
    let pin = s(&p["pin"]);
    a.ok(&["stamp", pin]);
    all.sky.confirm(900_004, MAY);
    a.ok(&["stamp", pin, "--upgrade"]);
    let r = a.run(&["proof", pin]);
    assert!(r.ok && r.err.contains("both cannot be true"), "{} {}", r.out, r.err);
    let v = a.json(&["proof", pin]);
    assert!(s(&v["warning"]).contains("both cannot be true"), "{v}");
    // Miners' clocks may be off by some, and a block after it says nothing.
    let q = a.publish("two\n");
    a.ok(&["stamp", s(&q["pin"])]);
    all.sky.confirm(900_005, kunai_cli::now() as u32 - 7200);
    a.ok(&["stamp", s(&q["pin"]), "--upgrade"]);
    assert_eq!(a.json(&["proof", s(&q["pin"])])["warning"], Value::Null);
    assert_eq!(a.run(&["proof", s(&q["pin"])]).err, "");
}

/// A proof is found through the pin itself once its owner signed a head after
/// Bitcoin confirmed it, also where the instance has lost it.
#[test]
fn a_proof_travels_with_the_pin() {
    let all = set(80_000);
    let a = all.machine();
    let p = a.publish("one\n");
    let (pin, version) = (s(&p["pin"]), s(&p["version"]));
    a.ok(&["stamp", pin]);
    a.ok(&["update", pin, &a.m.file("sealed-name.md", "two\n")]);
    let held = || all.count("SELECT count(*) FROM aside");
    assert_eq!(held(), 0, "one that proves nothing yet stays where it is");
    all.sky.confirm(900_006, MAY);
    a.ok(&["stamp", pin, "--version", "1", "--upgrade"]);
    a.ok(&["update", pin, &a.m.file("sealed-name.md", "three\n")]);
    assert_eq!(held(), 1);
    a.ok(&["update", pin, &a.m.file("sealed-name.md", "four\n")]);
    assert_eq!(held(), 1, "it is not given twice");

    // What the instance has of its own is gone.
    all.sql("DELETE FROM proofs", &[]);
    let link = a.m.ok(&["share", pin]);
    let stranger = all.machine();
    for who in [stranger.json(&["proof", &link, "--version", "1"]), a.json(&["proof", pin, "--version", "1"])] {
        assert_eq!((&who["state"], &who["block"], &who["version"]), (&json!("complete"), &json!(900_006), &json!(version)), "{who}");
    }
    assert_eq!(stranger.code(&link), "no_proof", "the latest has none");
    // Through a gateway, with no kunai server asked.
    let v = stranger.json(&["verify", &link, "--version", "1", "--gateway", &all.srv.base]);
    assert_eq!(v["proof"]["block"], 900_006, "{v}");
    let before = all.sky.requests();
    let v = stranger.json(&["verify", &link, "--gateway", &all.srv.base]);
    assert_eq!((&v["proof"]["state"], all.sky.requests()), (&json!("not asked"), before), "{v}");

    // Its block is sealed and says nothing of what it is; a re-key and a push
    // of names carry it on.
    let block: String = all.text("SELECT cid FROM aside");
    let raw = get(&format!("{}/ipfs/{block}", all.srv.base)).bytes().unwrap().to_vec();
    assert!(!raw.windows(13).any(|w| w == b"OpenTimestamp") && !raw.windows(32).any(|w| w == cids::parse(version).unwrap().hash().digest()));
    a.ok(&["rekey", pin]);
    a.ok(&["compression", pin, "off"]);
    assert_eq!(a.json(&["proof", pin, "--version", "1"])["block"], 900_006);
}

/// The block of a proof is the pin's like any other: `fsck` counts it, a backup
/// carries it, a new index finds it, and it goes with the pin. Nobody else can
/// put one there.
#[test]
fn a_proof_in_the_pin_is_kept_as_the_pin_is() {
    let all = set(80_000);
    let a = all.machine();
    let p = a.publish("one\n");
    let pin = s(&p["pin"]);
    a.ok(&["stamp", pin]);
    all.sky.confirm(900_016, MAY);
    a.ok(&["stamp", pin, "--upgrade"]);
    a.ok(&["update", pin, &a.m.file("t.md", "two\n")]);
    let cfg = all.cfg.clone();
    let rt = |f: std::pin::Pin<Box<dyn Future<Output = anyhow::Result<()>>>>| tokio::runtime::Runtime::new().unwrap().block_on(f).unwrap();
    let sound = |c: &kunai_server::Config| {
        let o = kunai_server::fsck::Options { repair: false, read: true, all: true };
        let f = tokio::runtime::Runtime::new().unwrap().block_on(kunai_server::fsck::run(c.clone(), o)).unwrap();
        assert_eq!(f.left(), 0, "{:?}", f.lines);
    };
    sound(&cfg);
    let asides = |c: &kunai_server::Config| -> u64 {
        rusqlite::Connection::open(format!("{}/kunai.db", c.data))
            .unwrap()
            .query_row("SELECT count(*) FROM aside JOIN held USING (pin, cid)", [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(asides(&cfg), 1);
    // A new index over the old one.
    rt(Box::pin(kunai_server::admin::reindex(cfg.clone())));
    sound(&cfg);
    assert_eq!(asides(&cfg), 1);
    let (kept, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (at, to) = (kept.path().to_str().unwrap().to_string(), cfg.clone().at(dir.path().to_str().unwrap()));
    let (from, into) = (at.clone(), to.clone());
    rt(Box::pin(async move { kunai_server::admin::backup(cfg, &at).await }));
    rt(Box::pin(async move { kunai_server::admin::restore(into, &from, false, false).await }));
    sound(&to);
    assert_eq!(asides(&to), 1);

    // A key that is not a pin's puts nothing anywhere.
    let seed = kunai_core::keys::Seed::generate();
    let b = kunai_core::cids::raw_cid(b"x");
    let body = kunai_core::build::prepare_aside(&seed, 0, &all.srv.base, &[(b, b"x".to_vec())], kunai_cli::now()).unwrap();
    let bytes = kunai_core::records::to_cbor(&body);
    let r = reqwest::blocking::Client::builder().no_proxy().build().unwrap().post(format!("{}/api/v1/aside", all.srv.base)).body(bytes).send().unwrap();
    assert_eq!(r.status(), 404);

    a.ok(&["unpin", pin]);
    assert_eq!(all.count("SELECT count(*) FROM aside"), 0);
}

/// Whoever holds a link to one folder has the proof too: the instance gives it
/// for the version that the link shows, whatever part of it the link covers.
#[test]
fn a_link_to_a_folder_has_the_proof() {
    let all = set(80_000);
    let a = all.machine();
    a.m.file("dir/docs/a.txt", "a\n");
    a.m.file("dir/b.txt", "b\n");
    let p = a.json(&["publish", a.m.dir.path().join("dir").to_str().unwrap()]);
    let pin = s(&p["pin"]);
    a.ok(&["stamp", pin]);
    all.sky.confirm(900_007, MAY);
    a.ok(&["stamp", pin, "--upgrade"]);
    let link = a.m.ok(&["share", pin, "docs"]);
    assert_eq!(all.machine().json(&["proof", &link])["block"], 900_007);
    assert_eq!(header(&get(&format!("{link}/proof")), "kunai-timestamp"), format!("complete; block=900007; time={MAY}"));
}

/// A version can name a block that its maker saw.
#[test]
fn a_version_says_after_which_block_it_was_made() {
    let all = set(80_000);
    let a = all.machine();
    for (i, h) in (900_020..900_025).enumerate() {
        all.sky.confirm(h, MAY + 600 * i as u32);
    }
    let file = a.m.file("sealed-name.md", "one\n");
    a.publish("nothing is asked\n");
    assert_eq!(all.sky.requests(), 0);
    let p = a.json(&["publish", "--after", &file]);
    let pin = s(&p["pin"]);
    // Neither source hears of the pin, and the block is one that will stay.
    assert!(!all.sky.heard().contains(pin) && !all.sky.heard().contains(s(&p["version"])));
    let link = a.m.ok(&["share", pin]);
    let v = all.machine().json(&["proof", &link]);
    let time = MAY + 1200;
    assert_eq!((&v["after"]["block"], &v["after"]["time"], &v["after"]["not_before"]), (&json!(900_022), &json!(time), &json!("2026-05-04T12:20:00Z")), "{v}");
    assert_eq!(v["state"], "none");
    assert!(all.machine().ok(&["proof", &link]).contains("Not before 2026-05-04T12:20:00Z, block 900022"));
    // The next version is its own.
    a.ok(&["update", pin, &file]);
    assert_eq!(a.code(pin), "no_proof");
    a.ok(&["update", "--after", pin, &file]);
    assert_eq!(a.json(&["proof", pin])["after"]["block"], 900_022);

    // One source that lies stops both: making one, and checking one.
    all.sky.mood(2, Mood::Lies);
    assert!(a.run(&["publish", "--after", &file]).err.contains("disagree"), "{}", a.run(&["publish", "--after", &file]).err);
    assert_eq!(all.machine().code(&format!("{link}/v/1")), "headers_disagree");
    all.sky.mood(2, Mood::Down);
    assert!(!a.run(&["publish", "--after", &file]).ok);
}

/// What a version was made with, by pin and version and never by a link.
#[test]
fn sources_are_named_and_say_what_can_be_checked() {
    let all = set(80_000);
    let (a, b) = (all.machine(), all.machine());
    let p = a.publish("the source\n");
    a.ok(&["stamp", s(&p["pin"])]);
    all.sky.confirm(900_030, MAY);
    a.ok(&["stamp", s(&p["pin"]), "--upgrade"]);
    let link = a.m.ok(&["share", s(&p["pin"])]);
    let token = link.rsplit('/').next().unwrap();
    let mine = b.publish("my own notes\n");
    b.ok(&["stamp", s(&mine["pin"])]);
    all.sky.confirm(900_031, MAY);
    b.ok(&["stamp", s(&mine["pin"]), "--upgrade"]);

    let text = b.m.file("made.md", "made of both\n");
    let q = b.json(&["publish", "--source", &link, "--source", s(&mine["pin"]), &text]);
    let pin = s(&q["pin"]);
    // No time is shown by naming a source.
    assert_eq!(b.code(pin), "no_proof");
    assert!(b.run(&["proof", pin]).out.contains(s(&p["pin"])));
    b.ok(&["stamp", pin]);
    for of in ["proof", "verify"] {
        let v = b.json(&[of, pin]);
        let [x, y] = &v["named_sources"].as_array().unwrap()[..] else { panic!("{v}") };
        assert_eq!((&x["pin"], &x["version"], &x["signed"]), (&p["pin"], &p["version"], &json!(true)), "{v}");
        assert_eq!(s(&x["content"]).len(), 40);
        // Its timestamp is for who has a link to it, and that was not kept.
        assert_eq!((&x["proof"]["state"], &y["proof"]["block"]), (&json!("not asked"), &json!(900_031)), "{v}");
        assert!(!v.to_string().contains(token) && !v.to_string().contains("the source"));
    }
    let shown = b.ok(&["verify", pin]);
    assert!(shown.contains(&format!("source   {}", s(&p["pin"]))) && shown.contains("signed by that pin"), "{shown}");
    // Nothing in the clear, nothing with the link, nowhere on the instance.
    let raw = get(&format!("{}/ipfs/{}", all.srv.base, s(&q["version"]))).bytes().unwrap().to_vec();
    let origin = cids::parse(s(&p["version"])).unwrap();
    assert!(!raw.windows(32).any(|w| w == origin.hash().digest()));
    let found = walk(all.srv_dir()).into_iter().any(|f| std::fs::read(f).unwrap().windows(token.len()).any(|w| w == token.as_bytes()));
    assert!(!found, "the token is on the instance");
    let kept = walk(b.m.dir.path()).into_iter().any(|f| std::fs::read(f).unwrap().windows(token.len()).any(|w| w == token.as_bytes()));
    assert!(!kept, "the token is on the machine");
    // The next version names its own.
    b.ok(&["update", pin, &text]);
    assert_eq!(b.json(&["verify", pin])["named_sources"], json!([]));
    // One that is not there is refused before anything is published.
    a.ok(&["unshare", &link]);
    assert!(!b.run(&["publish", "--source", &link, &text]).ok);
}

fn walk(d: &std::path::Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(d).unwrap().flatten().flat_map(|e| if e.path().is_dir() { walk(&e.path()) } else { vec![e.path()] }).collect()
}
