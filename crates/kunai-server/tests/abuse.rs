//! What an instance allows strangers, and what its operator can do about
//! them (session 9, milestone C): limits for pins without an account, the
//! report queue, removal and blocking. A real server process, the CLI, and the
//! operator's commands run beside it.

mod common;

use common::{Server, get, http, within};
use kunai_cli::share::{self, Ask, NewLink};
use kunai_cli::{Published, now, publish_new, update};
use kunai_core::build;
use kunai_core::grant::Token;
use kunai_core::keys::Seed;
use kunai_core::lang::meta_for;
use kunai_core::pinid::PinId;
use reqwest::header::ACCEPT;
use serde_json::{Value, json};

/// A server with these lines in its plans file, after the shipped plans.
fn with(top: &str, unclaimed: &str) -> Server {
    let mut s = Server::stopped(&[("KUNAI_RATE_REPORTS_PER_HOUR", "1000")]);
    let file = s.data().join("plans.toml");
    std::fs::create_dir_all(s.data()).unwrap();
    std::fs::write(&file, format!("default = \"free\"\n{top}\n[plans.free]\n[plans.pro]\n[unclaimed]\n{unclaimed}\n")).unwrap();
    s.run(&[("KUNAI_PLANS", file.to_str().unwrap())]);
    s
}

/// The operator's command, which reads the same plans file.
fn op(s: &Server, args: &[&str]) -> (bool, String) {
    let mut c = s.command();
    let file = s.data().join("plans.toml");
    if file.exists() {
        c.env("KUNAI_PLANS", file);
    }
    let o = c.args(args).env("RUST_LOG", "warn").output().unwrap();
    (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

fn ok(s: &Server, args: &[&str]) -> String {
    let (good, out) = op(s, args);
    assert!(good, "{args:?}: {out}");
    out
}

fn publish(s: &Server, seed: &Seed, text: &str) -> anyhow::Result<(PinId, Published)> {
    let p = publish_new(&s.inst(), seed, text.as_bytes(), meta_for("text", Some("a note".into())), &[])?;
    Ok((PinId::parse(&p.pin)?, p))
}

fn link(s: &Server, seed: &Seed, pin: &PinId) -> NewLink {
    share::create(&s.inst(), seed, pin, &Ask::default()).unwrap()
}

fn claim(s: &Server, seed: &Seed, pin: &PinId) -> anyhow::Result<Value> {
    kunai_cli::repo::claim(&s.inst(), seed, pin, "claim")
}

fn sql(s: &Server, q: &str) {
    let c = rusqlite::Connection::open(s.data().join("kunai.db")).unwrap();
    c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    c.execute_batch(q).unwrap();
}

fn index(seed: &Seed, pin: &PinId) -> u64 {
    kunai_cli::index_of(seed, pin).unwrap()
}

fn unpin(s: &Server, seed: &Seed, pin: &PinId) {
    s.inst().unpin(build::prepare_unpin(seed, index(seed, pin), &s.base, None, now()).unwrap().encode()).unwrap();
}

/// Post what a client would, once, without its patience.
fn post(s: &Server, path: &str, body: Vec<u8>) -> (u16, Value, Option<u64>) {
    let r = http().post(s.url(path)).header("content-type", "application/cbor").header("Accept", "application/json").body(body).send().unwrap();
    let wait = r.headers().get("retry-after").and_then(|v| v.to_str().ok()?.parse().ok());
    (r.status().as_u16(), r.json().unwrap_or(Value::Null), wait)
}

/// Text that takes `n` bytes when stored, a little more or less: limits count
/// what is stored, and 64 symbols in no order compress to three quarters.
fn dense(n: usize) -> Vec<u8> {
    let mut x = 88_172_645_463_325_252u64;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        b' ' + 1 + (x >> 58) as u8
    };
    (0..n / 3 * 4).map(|_| next()).collect()
}

fn first_version(seed: &Seed, index: u64, text: &[u8]) -> Vec<u8> {
    let d = build::Draft { text, meta: meta_for("text", None), findings: vec![] };
    build::prepare_publish(seed, index, None, &d, now()).unwrap().body.encode()
}

// ------------------------------------------------------------------ limits

#[test]
fn an_address_gets_so_many_new_pins_a_day_without_an_account() {
    let s = with("", "pins_per_address_per_day = 2");
    let seed = Seed::generate();
    for i in 0..2 {
        assert_eq!(post(&s, "/api/v1/publish", first_version(&seed, i, b"x")).0, 201);
    }
    let (status, e, wait) = post(&s, "/api/v1/publish", first_version(&seed, 2, b"x"));
    assert_eq!((status, e["error"].as_str()), (429, Some("unclaimed_limit")), "{e}");
    assert!(e["message"].as_str().unwrap().contains("2 new pins a day") && e["message"].as_str().unwrap().contains("--account"), "{e}");
    assert!((40_000..=43_200).contains(&wait.unwrap()), "half a day for one of two a day: {wait:?}");
    assert_eq!(s.count("SELECT count(*) FROM pins"), 2);
    // A new version of a pin that is there is no new pin.
    let pin = seed.pin_key(0).pin_id();
    update(&s.inst(), &seed, &pin, b"y", None, &[]).unwrap();
    // One in an account does not count.
    s.inst().claim(&seed, 2, "claim").unwrap();
    assert_eq!(post(&s, "/api/v1/publish", first_version(&seed, 2, b"x")).0, 201);
}

#[test]
fn an_address_gets_so_many_bytes_a_day_without_an_account() {
    let s = with("", "bytes_per_address_per_day = \"300 KiB\"");
    let seed = Seed::generate();
    let big = dense(210 << 10);
    assert_eq!(post(&s, "/api/v1/publish", first_version(&seed, 0, &big)).0, 201);
    let (status, e, _) = post(&s, "/api/v1/publish", first_version(&seed, 1, &big));
    assert_eq!((status, e["error"].as_str()), (429, Some("unclaimed_limit")), "{e}");
    // Staged blocks count the same, and are refused before they are read.
    let block = vec![7u8; 200 << 10];
    let cid = kunai_core::cids::raw_cid(&block);
    let body = build::prepare_stage(&seed, 2, &s.base, &[(cid, block)], now()).unwrap().encode();
    let (status, e, _) = post(&s, "/api/v1/stage", body);
    assert_eq!((status, e["error"].as_str()), (429, Some("unclaimed_limit")), "{e}");
    // More than a day's worth never fits: that is no matter of waiting.
    let (status, e, _) = post(&s, "/api/v1/publish", first_version(&seed, 3, &dense(400 << 10)));
    assert_eq!((status, e["error"].as_str()), (403, Some("plan_limit")), "{e}");
    s.inst().claim(&seed, 1, "claim").unwrap();
    assert_eq!(post(&s, "/api/v1/publish", first_version(&seed, 1, &big)).0, 201);
}

#[test]
fn pins_without_an_account_share_one_total() {
    let s = with("", "total_bytes = \"300 KiB\"");
    let seed = Seed::generate();
    let big = dense(210 << 10);
    let (a, _) = publish(&s, &seed, std::str::from_utf8(&big).unwrap()).unwrap();
    let total = "SELECT bytes FROM unclaimed";
    let real = "SELECT coalesce(sum(bytes), 0) FROM usage WHERE pin NOT IN (SELECT pin FROM claims)";
    assert_eq!(s.count(total), s.count(real));
    assert!(s.count(total) > 200 << 10);
    let (status, e, _) = post(&s, "/api/v1/publish", first_version(&Seed::generate(), 1, &big));
    assert_eq!((status, e["error"].as_str()), (507, Some("unclaimed_full")), "{e}");
    // An account takes a pin out of the total, and leaving it brings it back.
    claim(&s, &seed, &a).unwrap();
    assert_eq!((s.count(total), s.count("SELECT pins FROM unclaimed")), (0, 0));
    kunai_cli::repo::claim(&s.inst(), &seed, &a, "unclaim").unwrap();
    assert_eq!((s.count(total), s.count("SELECT pins FROM unclaimed")), (s.count(real), 1));
    // So does an unpin.
    unpin(&s, &seed, &a);
    assert_eq!((s.count(total), s.count("SELECT pins FROM unclaimed")), (0, 0));
    assert_eq!(post(&s, "/api/v1/publish", first_version(&Seed::generate(), 1, &big)).0, 201);
}

#[test]
fn an_address_starts_so_many_accounts_a_day() {
    let s = with("", "accounts_per_address_per_day = 1");
    let (a, b) = (Seed::generate(), Seed::generate());
    s.inst().claim(&a, 0, "claim").unwrap();
    s.inst().claim(&a, 1, "claim").unwrap();
    let body = build::prepare_claim(&b, 0, &s.base, "claim", now()).unwrap().encode();
    let (status, e, _) = post(&s, "/api/v1/claim", body);
    assert_eq!((status, e["error"].as_str()), (429, Some("new_accounts")), "{e}");
}

/// An agent's key links its pins unasked. An instance that starts no more
/// accounts today is no reason not to publish, and is one when it was asked for.
#[test]
fn an_agent_publishes_also_when_no_account_can_be_started() {
    let s = with("", "accounts_per_address_per_day = 1");
    s.inst().claim(&Seed::generate(), 0, "claim").unwrap();
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("a.txt"), "hello").unwrap();
    let publish = |more: &[&str]| {
        let mut c = std::process::Command::new(common::bins().join("kunai"));
        c.arg("publish").args(more).arg("a.txt").current_dir(home.path());
        c.env("KUNAI_INSTANCE", &s.base).env("KUNAI_CONFIG_DIR", home.path().join("cfg")).env("KUNAI_SEED", Seed::generate().to_agent_text());
        let o = c.output().unwrap();
        (o.status.success(), String::from_utf8(o.stderr).unwrap())
    };
    let (ok, err) = publish(&[]);
    assert!(ok && err.contains("no more new accounts") && err.contains("will not be kept"), "{err}");
    let (ok, err) = publish(&["--account"]);
    assert!(!ok && err.contains("too many new accounts"), "{err}");
}

/// Days ago, for a pin and for the day the instance got this limit.
fn age(s: &Server, pin: &PinId, days: u64) {
    sql(
        s,
        &format!(
            "UPDATE pins SET updated = updated - {0} WHERE id = '{pin}'; UPDATE meta SET value = CAST(value - {0} AS TEXT) WHERE key = 'unclaimed_since' AND value > strftime('%s','now') - 100000;",
            days * 86_400
        ),
    );
}

#[test]
fn a_pin_that_nobody_opens_and_nobody_keeps_goes_when_its_time_is_up() {
    let mut s = with("", "unopened_days = 30");
    let seed = Seed::generate();
    let (lost, p) = publish(&s, &seed, "nobody opens this").unwrap();
    let after = p.removed_after.expect("its owner is told when");
    assert!(after.abs_diff(now() + 30 * 86_400) < 60, "{after}");
    let (opened, _) = publish(&s, &seed, "somebody opens this").unwrap();
    let l = link(&s, &seed, &opened);
    assert_eq!(get(&l.link).status(), 200);
    share::revoke(&s.inst(), &seed, &opened, &kunai_core::cids::parse(&l.id).unwrap()).unwrap();
    let (kept, _) = publish(&s, &seed, "this is in an account").unwrap();
    claim(&s, &seed, &kept).unwrap();
    let (young, _) = publish(&s, &seed, "this has time left").unwrap();
    // A link that nobody opened keeps nothing.
    let unused = link(&s, &seed, &lost);
    for (pin, days) in [(&lost, 31), (&opened, 31), (&kept, 31), (&young, 29)] {
        age(&s, pin, days);
    }
    // It looks when it starts, and then every ten minutes.
    s.kill();
    let plans = s.data().join("plans.toml");
    s.run(&[("KUNAI_PLANS", plans.to_str().unwrap())]);
    within("the pin is removed", 10, || s.count("SELECT count(*) FROM removals") == 1);
    let info: Value = get(&s.url(&format!("/api/v1/pins/{lost}"))).json().unwrap();
    assert_eq!((info["removed"].as_bool(), info["by_instance"].as_bool()), (Some(true), Some(true)));
    for pin in [&opened, &kept, &young] {
        assert_eq!(get(&s.url(&format!("/api/v1/pins/{pin}"))).json::<Value>().unwrap()["removed"], false);
    }
    within("its blocks go", 10, || get(&s.url(&format!("/ipfs/{}", p.content))).status() == 404);
    let log = ok(&s, &["removals"]);
    assert!(log.contains("lifetime") && log.contains(&lost.to_string()) && log.contains("30 days"), "{log}");
    assert_eq!(get(&unused.link).status(), 410);
}

/// The instance has pins from before it had this limit: they get all of it.
#[test]
fn the_time_of_an_old_pin_starts_with_the_limit() {
    let s = with("", "unopened_days = 30");
    let seed = Seed::generate();
    let (pin, _) = publish(&s, &seed, "old").unwrap();
    sql(&s, &format!("UPDATE pins SET updated = 1000 WHERE id = '{pin}'"));
    let u: Value = post(&s, "/api/v1/usage", build::prepare_usage(&seed.pin_key(index(&seed, &pin)), &s.base, now()).unwrap().encode()).1;
    let after = u["unclaimed"]["removed_after"].as_u64().unwrap();
    assert!(after.abs_diff(now() + 30 * 86_400) < 60, "{u}");
}

#[test]
fn the_cli_says_when_a_pin_goes_and_how_to_keep_it() {
    let s = with("", "unopened_days = 30");
    let (dir, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(dir.path().join("a.txt"), "hello").unwrap();
    let kunai = |args: &[&str]| {
        let o = std::process::Command::new(common::bins().join("kunai"))
            .args(args)
            .current_dir(dir.path())
            .env("KUNAI_INSTANCE", &s.base)
            .env("KUNAI_CONFIG_DIR", home.path())
            .output()
            .unwrap();
        assert!(o.status.success(), "{o:?}");
        (String::from_utf8(o.stdout).unwrap(), String::from_utf8(o.stderr).unwrap())
    };
    let day = kunai_core::util::rfc3339(now() + 30 * 86_400)[..10].to_string();
    for what in ["a.txt", "."] {
        let (out, err) = kunai(&["publish", what]);
        let address = out.trim();
        assert!(err.contains(&day) && err.contains(&format!("kunai claim {address}")), "{err}");
        kunai(&["claim", address]);
        let (_, err) = kunai(&["update", address, what]);
        assert!(!err.contains("removes it"), "{err}");
    }
    let (_, err) = kunai(&["publish", "--account", "a.txt"]);
    assert!(!err.contains("removes it"), "{err}");
    // The list of pins keeps itself, and names no account but itself.
    let own = s.count("SELECT count(*) FROM claims WHERE pin = account");
    assert_eq!((own, s.count("SELECT count(*) FROM claims")), (1, 4));
}

// ---------------------------------------------------------------- accounts

#[test]
fn an_instance_can_ask_for_an_account() {
    let s = with("accounts = \"required\"", "");
    let seed = Seed::generate();
    let (status, e, _) = post(&s, "/api/v1/publish", first_version(&seed, 0, b"x"));
    assert_eq!((status, e["error"].as_str()), (403, Some("account_required")), "{e}");
    let block = vec![7u8; 100];
    let body = build::prepare_stage(&seed, 0, &s.base, &[(kunai_core::cids::raw_cid(&block), block)], now()).unwrap().encode();
    assert_eq!(post(&s, "/api/v1/stage", body).0, 403);
    s.inst().claim(&seed, 0, "claim").unwrap();
    assert_eq!(post(&s, "/api/v1/publish", first_version(&seed, 0, b"x")).0, 201);
}

#[test]
fn an_instance_can_take_only_accounts_it_knows() {
    let s = with("accounts = \"listed\"", "");
    let seed = Seed::generate();
    s.inst().claim(&seed, 0, "claim").unwrap();
    let (status, e, _) = post(&s, "/api/v1/publish", first_version(&seed, 0, b"x"));
    assert_eq!((status, e["error"].as_str()), (403, Some("account_required")), "{e}");
    ok(&s, &["plan", "set", &seed.profile_key().pin_id().to_string(), "pro"]);
    assert_eq!(post(&s, "/api/v1/publish", first_version(&seed, 0, b"x")).0, 201);
}

// ----------------------------------------------------------------- reports

fn report(s: &Server, link: &str, reason: &str) -> (u16, Value) {
    let r = http().post(s.url("/api/v1/reports")).header("Accept", "application/json").json(&json!({ "link": link, "reason": reason })).send().unwrap();
    (r.status().as_u16(), r.json().unwrap_or(Value::Null))
}

/// What a browser sends for the form.
fn form(s: &Server, link: &str, reason: &str) -> reqwest::blocking::Response {
    let enc = |t: &str| t.bytes().map(|b| format!("%{b:02X}")).collect::<String>();
    let body = format!("link={}&reason={}", enc(link), enc(reason));
    http().post(s.url("/report")).header("content-type", "application/x-www-form-urlencoded").body(body).send().unwrap()
}

#[test]
fn anyone_can_report_a_link_and_the_operator_can_open_it() {
    let s = with("", "");
    let seed = Seed::generate();
    let (pin, p) = publish(&s, &seed, "something bad").unwrap();
    let l = link(&s, &seed, &pin);
    let used = s.count("SELECT count(*) FROM grants WHERE first_used IS NOT NULL");
    assert_eq!(report(&s, &format!("{}/files/x?y#z", l.link), " it is spam \u{1b}[31m ").0, 202);
    // The form does the same without JavaScript.
    let page = http().get(s.url("/report")).header(ACCEPT, "text/html").send().unwrap().text().unwrap();
    assert!(page.contains("action=\"/report\"") && page.contains("name=\"link\"") && page.contains("name=\"reason\""));
    let sent = form(&s, &l.link, "<b>phishing</b>");
    assert_eq!(sent.status(), 202);
    // What is no live link of this instance is not kept.
    for (bad, status) in [("https://example.com/s/x", 400), (&s.url("/s/short"), 400), (&s.url(&format!("/s/{}", Token::generate().text())), 404), ("", 400)] {
        assert_eq!(report(&s, bad, "why").0, status, "{bad}");
    }
    assert_eq!(report(&s, &l.link, " ").0, 400);
    assert_eq!(report(&s, &l.link, &"x".repeat(2001)).0, 400);
    let sent = form(&s, "<script>", "\"><script>");
    assert_eq!(sent.status(), 400);
    assert!(!sent.text().unwrap().contains("<script>\""), "what was typed comes back as text");
    assert_eq!(s.count("SELECT count(*) FROM reports"), 2);

    let list = ok(&s, &["report", "list"]);
    assert!(list.contains(&l.link) && list.contains("it is spam \\x1b[31m") && list.contains(&pin.to_string()), "{list}");
    let out = tempfile::tempdir().unwrap();
    let to = out.path().join("seen");
    let shown = ok(&s, &["report", "open", "1", "--to", to.to_str().unwrap()]);
    for want in [&p.version, &pin.to_string(), "account  none", "a note", "1 file(s)"] {
        assert!(shown.contains(want), "{want}: {shown}");
    }
    assert_eq!(std::fs::read_to_string(to.join("content")).unwrap(), "something bad");
    assert_eq!(s.count("SELECT count(*) FROM grants WHERE first_used IS NOT NULL"), used, "looking at it is not a use");

    // Closed: the token is gone from the queue and from the files.
    let token = l.link.rsplit('/').next().unwrap().as_bytes().to_vec();
    let on_disk = || ["kunai.db", "kunai.db-wal"].iter().any(|f| std::fs::read(s.data().join(f)).unwrap_or_default().windows(token.len()).any(|w| w == token));
    assert!(on_disk(), "a report holds the link, or this shows nothing");
    ok(&s, &["report", "close", "1"]);
    assert_eq!(s.count("SELECT count(*) FROM reports"), 0);
    assert!(!on_disk(), "the token stayed on disk");
    assert!(!s.log().as_bytes().windows(token.len()).any(|w| w == token), "the token is in the log");
}

#[test]
fn reports_have_a_limit() {
    let mut s = Server::stopped(&[("KUNAI_RATE_REPORTS_PER_HOUR", "3")]);
    s.run(&[]);
    let codes: Vec<u16> = (0..5).map(|_| report(&s, "nonsense", "x").0).collect();
    assert_eq!(codes, [400, 400, 400, 429, 429]);
}

// ----------------------------------------------------------------- removal

#[test]
fn a_removed_pin_says_that_the_instance_removed_it() {
    let s = with("", "");
    let seed = Seed::generate();
    let (pin, p) = publish(&s, &seed, "bad").unwrap();
    claim(&s, &seed, &pin).unwrap();
    let l = link(&s, &seed, &pin);
    let (never, _) = (Seed::generate().pin_key(0).pin_id(), ());
    assert!(!op(&s, &["remove", &pin.to_string(), "--reason", " "]).0, "a reason is needed");
    ok(&s, &["remove", &pin.to_string(), "--reason", "spam, report 7"]);
    assert!(!op(&s, &["remove", &pin.to_string(), "--reason", "again"]).0);

    // A visitor, at every address it had.
    for path in [format!("/p/{pin}"), format!("/p/{pin}/v/1"), format!("/v/{}", p.version)] {
        let r = get(&s.url(&path));
        assert_eq!(r.status(), 410, "{path}");
        assert!(r.text().unwrap().contains("removed by the instance"), "{path}");
        let page = http().get(s.url(&path)).header(ACCEPT, "text/html").send().unwrap();
        assert_eq!(page.status(), 410);
        assert!(page.text().unwrap().contains("the instance removed it"));
    }
    assert_eq!(get(&s.url(&format!("/p/{never}"))).status(), 403, "one that never was says nothing");
    let r = get(&l.link);
    assert_eq!(r.status(), 410);
    assert!(r.text().unwrap().contains("removed by the instance"));
    let e = s.inst().grant(&Token::parse(l.link.rsplit('/').next().unwrap()).unwrap()).unwrap_err().to_string();
    assert!(e.contains("removed by the instance"), "{e}");
    // A link nobody made is a dead one, as before.
    assert_eq!(get(&s.url(&format!("/s/{}", Token::generate().text()))).status(), 404);

    // The owner is told the same, and cannot bring it back under this key.
    let info: Value = get(&s.url(&format!("/api/v1/pins/{pin}"))).json().unwrap();
    assert_eq!(info["by_instance"], true);
    let e = update(&s.inst(), &seed, &pin, b"again", None, &[]).unwrap_err().to_string();
    assert!(e.contains("removed by the instance") || e.contains("410"), "{e}");
    let (status, e, _) = post(&s, "/api/v1/publish", first_version(&seed, index(&seed, &pin), b"again"));
    assert_eq!(status, 410);
    assert!(e["message"].as_str().unwrap().contains("removed by the instance"), "{e}");

    // The bytes are gone from the store, and the log has it.
    within("the block goes", 10, || get(&s.url(&format!("/ipfs/{}", p.content))).status() == 404);
    let log = ok(&s, &["removals"]);
    let account = seed.profile_key().pin_id().to_string();
    assert!(log.contains("operator") && log.contains(&pin.to_string()) && log.contains(&account) && log.contains("spam, report 7"), "{log}");
}

#[test]
fn one_version_can_be_removed() {
    let s = with("", "");
    let seed = Seed::generate();
    let (pin, one) = publish(&s, &seed, "bad").unwrap();
    let l = link(&s, &seed, &pin);
    let two = update(&s.inst(), &seed, &pin, b"good", None, &[]).unwrap();
    ok(&s, &["remove", &one.version, "--reason", "that version"]);
    assert_eq!(get(&l.link).text().unwrap(), "good");
    let r = get(&format!("{}/v/1", l.link));
    assert_eq!(r.status(), 410);
    assert!(r.text().unwrap().contains("removed by the instance"));
    let info: Value = get(&s.url(&format!("/api/v1/pins/{pin}"))).json().unwrap();
    assert_eq!(info["removed"], false);
    assert_eq!((&info["versions"][1]["by_instance"], &info["versions"][0]["by_instance"]), (&json!(true), &Value::Null));
    // The pin goes on.
    update(&s.inst(), &seed, &pin, b"better", None, &[]).unwrap();
    // The newest removed too: the link then says why it shows nothing.
    ok(&s, &["remove", &two.version, "--reason", "that too"]);
    let three = get(&s.url(&format!("/api/v1/pins/{pin}"))).json::<Value>().unwrap()["version"].as_str().unwrap().to_string();
    ok(&s, &["remove", &three, "--reason", "and that"]);
    assert_eq!(get(&l.link).status(), 410);
}

#[test]
fn an_owner_who_unpins_is_not_the_instance() {
    let s = with("", "");
    let seed = Seed::generate();
    let (pin, _) = publish(&s, &seed, "mine").unwrap();
    let l = link(&s, &seed, &pin);
    unpin(&s, &seed, &pin);
    assert_eq!(get(&s.url(&format!("/p/{pin}"))).status(), 403);
    assert_eq!(get(&l.link).status(), 404);
    let (_, e, _) = post(&s, "/api/v1/publish", first_version(&seed, index(&seed, &pin), b"again"));
    assert!(e["message"].as_str().unwrap().contains("removed by its author"), "{e}");
    let log = ok(&s, &["removals"]);
    assert!(log.contains("owner") && log.contains(&pin.to_string()));
}

#[test]
fn the_log_of_removals_only_grows() {
    let s = with("", "");
    let seed = Seed::generate();
    let (pin, _) = publish(&s, &seed, "x").unwrap();
    ok(&s, &["remove", &pin.to_string(), "--reason", "r"]);
    let c = rusqlite::Connection::open(s.data().join("kunai.db")).unwrap();
    for q in ["DELETE FROM removals", "UPDATE removals SET reason = ''"] {
        assert!(c.execute(q, []).unwrap_err().to_string().contains("only grows"), "{q}");
    }
}

// ------------------------------------------------------------------- block

#[test]
fn a_blocked_key_publishes_nothing_and_its_account_can_be_listed() {
    let s = with("", "");
    let (seed, other) = (Seed::generate(), Seed::generate());
    let (a, p) = publish(&s, &seed, "one").unwrap();
    let (b, _) = publish(&s, &seed, "two").unwrap();
    let (alone, _) = publish(&s, &seed, "three").unwrap();
    let (theirs, _) = publish(&s, &other, "not mine").unwrap();
    for (sd, pin) in [(&seed, &a), (&seed, &b), (&other, &theirs)] {
        claim(&s, sd, pin).unwrap();
    }
    let account = seed.profile_key().pin_id().to_string();

    let said = ok(&s, &["block", &a.to_string(), "--reason", "spam"]);
    assert!(said.contains(&account), "{said}");
    let refused = |pin: &PinId| {
        let e = update(&s.inst(), &seed, pin, b"more", None, &[]).unwrap_err().to_string();
        assert!(e.contains("may not publish"), "{e}");
    };
    refused(&a);
    update(&s.inst(), &seed, &b, b"more", None, &[]).unwrap();
    let e = share::create(&s.inst(), &seed, &a, &Ask::default()).unwrap_err().to_string();
    assert!(e.contains("may not publish"), "no new links either: {e}");
    assert_eq!(get(&s.url(&format!("/ipfs/{}", p.content))).status(), 200, "what is there can be read");

    // By any of its pins, everything of the same account and nothing else.
    for key in [a.to_string(), account.clone()] {
        let list = ok(&s, &["owned", &key]);
        assert!(list.contains(&a.to_string()) && list.contains(&b.to_string()), "{list}");
        assert!(!list.contains(&alone.to_string()) && !list.contains(&theirs.to_string()), "{list}");
    }
    ok(&s, &["block", &account, "--reason", "all of it"]);
    refused(&b);
    let e = claim(&s, &seed, &alone).unwrap_err().to_string();
    assert!(e.contains("may not publish"), "{e}");
    assert!(ok(&s, &["blocked"]).contains("all of it"));
    // It can still take its own things away, and be let in again.
    unpin(&s, &seed, &a);
    ok(&s, &["unblock", &account]);
    update(&s.inst(), &seed, &b, b"even more", None, &[]).unwrap();
}

// ----------------------------------------------------------------- privacy

/// Everything above, then a search of what the server keeps and says: no
/// seed, no text, no title, and no token but in an open report.
#[test]
fn none_of_this_lets_the_server_read_a_pin() {
    let s = with("", "unopened_days = 30");
    let seed = Seed::generate();
    let secret = "the text that nobody may read";
    let (quiet, _) = publish(&s, &seed, secret).unwrap();
    let (loud, _) = publish(&s, &seed, "reported text").unwrap();
    let (q, l) = (link(&s, &seed, &quiet), link(&s, &seed, &loud));
    assert_eq!(report(&s, &l.link, "look at this").0, 202);
    claim(&s, &seed, &quiet).unwrap();
    ok(&s, &["owned", &quiet.to_string()]);
    ok(&s, &["block", &quiet.to_string(), "--reason", "x"]);
    ok(&s, &["report", "open", "1"]);
    ok(&s, &["report", "close", "1"]);
    ok(&s, &["remove", &loud.to_string(), "--reason", "y"]);
    // Nothing the operator has opens the pin that nobody reported.
    assert!(!op(&s, &["report", "open", &quiet.to_string()]).0);
    let token = |n: &NewLink| n.link.rsplit('/').next().unwrap().to_string();
    let mut files = vec![s.data()];
    let mut seen = 0;
    while let Some(f) = files.pop() {
        if f.is_dir() {
            files.extend(std::fs::read_dir(&f).unwrap().map(|e| e.unwrap().path()));
            continue;
        }
        let b = std::fs::read(&f).unwrap();
        seen += b.len();
        for want in [secret.to_string(), "a note".into(), token(&q), token(&l), seed.to_text().to_string()] {
            assert!(!b.windows(want.len()).any(|w| w == want.as_bytes()), "{} holds {want:?}", f.display());
        }
    }
    assert!(seen > 10_000);
    for want in [secret.to_string(), "a note".into(), token(&q), token(&l), "look at this".into()] {
        assert!(!s.log().contains(&want), "the log holds {want:?}");
    }
}
