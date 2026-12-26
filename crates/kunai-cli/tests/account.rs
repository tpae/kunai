//! The account pin as the `kunai` command keeps it: `kunai pins` lists from
//! it, every command that changes a pin keeps it in step, and nothing that
//! goes wrong with it is a pin's problem.

mod common;
use common::{Machine, Srv, start, start_with};
use kunai_core::account;
use kunai_core::keys::Seed;
use kunai_core::records::Finding;
use serde_json::Value;

/// Another machine with the key of `m`.
fn twin(s: &Srv, m: &Machine) -> Machine {
    let t = Machine::new(s);
    kunai_cli::write_secret(&t.dir.path().join("cfg/seed"), &m.ok(&["key", "export"])).unwrap();
    t
}

fn seed(m: &Machine) -> Seed {
    Seed::from_text(&m.ok(&["key", "export"])).unwrap()
}

fn names(m: &Machine) -> Vec<String> {
    m.json(&["pins"]).as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().to_string()).collect()
}

fn put(m: &Machine, name: &str, text: &str) -> String {
    let f = m.file(name, text);
    m.ok(&["publish", "--title", name, &f])
}

/// Publish without the account pin hearing of it, as kunai did before there
/// was one.
fn unlisted(s: &Srv, seed: &Seed, name: &str) {
    // The library keeps its counter where the environment says: none here.
    let inst = kunai_cli::Instance::new(&s.base);
    for index in 0.. {
        let pin = seed.pin_key(index).pin_id();
        if inst.pin_exists(&pin).unwrap() {
            continue;
        }
        let draft = kunai_core::build::Draft { text: b"x\n", meta: kunai_core::lang::meta_for("text", Some(name.into())), findings: Vec::<Finding>::new() };
        let p = kunai_core::build::prepare_publish(seed, index, None, &draft, kunai_cli::now()).unwrap();
        inst.publish(&p).unwrap();
        return;
    }
}

#[test]
fn the_list_follows_every_command() {
    let s = start();
    let m = Machine::new(&s);
    assert!(m.run(&["pins"]).err.contains("no key file"));
    let a = put(&m, "a.md", "# one\n");
    m.file("d/x.txt", "x\n");
    let d = m.ok(&["publish", "--title", "tools", m.dir.path().join("d").to_str().unwrap()]);
    let l = m.json(&["pins"]);
    let row = |l: &Value, n: &str| l.as_array().unwrap().iter().find(|r| r["name"] == n).cloned().unwrap_or(Value::Null);
    let r = row(&l, "a.md");
    assert_eq!((r["kind"].as_str(), r["size"].as_u64(), r["n"].as_u64()), (Some("text"), Some(6), Some(1)), "{l}");
    assert!(a.ends_with(r["pin"].as_str().unwrap()) && r["created"].as_u64() > Some(0) && r["updated"].as_u64() > Some(0));
    assert_eq!(row(&l, "tools")["kind"], "folder");
    assert_eq!(l.as_array().unwrap().len(), 2, "the account pin does not list itself: {l}");

    // Another machine sees the same with no lookup of its own.
    let t = twin(&s, &m);
    assert_eq!(t.json(&["pins"]), l);

    // A rename, a new version there, a re-key, and a removal.
    let f = t.file("b.rs", "fn main() {}\n");
    t.ok(&["update", &a, &f, "--title", "b.rs"]);
    let r = row(&m.json(&["pins"]), "b.rs");
    assert_eq!((r["kind"].as_str(), r["size"].as_u64(), r["n"].as_u64()), (Some("code"), Some(13), Some(2)));
    m.ok(&["rekey", &d]);
    assert_eq!(row(&t.json(&["pins"]), "tools")["n"], 2);
    // An update that names no title keeps the one there was.
    m.ok(&["update", &d, m.dir.path().join("d").to_str().unwrap()]);
    assert_eq!(row(&t.json(&["pins"]), "tools")["n"], 3);
    m.ok(&["unpin", &a]);
    assert_eq!(names(&t), ["tools"]);
    assert_eq!(m.ok(&["pins", "--search", "TOO"]).lines().count(), 1);
    assert_eq!(m.ok(&["pins", "--search", "other"]), "");
}

#[test]
fn a_pin_does_not_wait_for_the_list() {
    // Two writes to one pin at once, then one a second: the account pin's
    // second change is refused, and the pins themselves are not.
    let s = start_with(|c| {
        c.rate_pin_burst = 2.0;
        c.rate_pin_per_min = 60.0;
    });
    let m = Machine::new(&s);
    put(&m, "one", "1\n");
    let f = m.file("two", "2\n");
    let o = m.run(&["publish", "--title", "two", &f]);
    assert!(o.ok && o.out.contains("/p/k51"), "{}", o.err);
    assert!(o.err.contains("list of pins"), "it says that the list is behind: {}", o.err);
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert_eq!(names(&m), ["two", "one"]);
    let o = m.run(&["pins"]);
    assert!(o.err.is_empty(), "{}", o.err);
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(names(&twin(&s, &m)), ["two", "one"], "it went up, and is not only on this machine");
}

#[test]
fn two_machines_at_once() {
    let s = start();
    let m = Machine::new(&s);
    put(&m, "first", "0\n");
    let t = twin(&s, &m);
    std::thread::scope(|sc| {
        for (who, k) in [(&m, "m"), (&t, "t")] {
            sc.spawn(move || (0..4).for_each(|i| drop(put(who, &format!("{k}{i}"), &format!("{k} {i}\n")))));
        }
    });
    let mut l = names(&m);
    l.sort();
    assert_eq!(l, ["first", "m0", "m1", "m2", "m3", "t0", "t1", "t2", "t3"]);
}

#[test]
fn a_missing_list_is_found_again() {
    let s = start();
    let m = Machine::new(&s);
    m.ok(&["key", "init"]);
    let seed = seed(&m);
    unlisted(&s, &seed, "old one");
    unlisted(&s, &seed, "old two");
    let t = twin(&s, &m);
    let o = t.run(&["pins"]);
    assert!(o.err.contains("looking for your pins"), "it says what it does: {}", o.err);
    assert!(o.out.contains("old one") && o.out.contains("old two"), "{}", o.out);
    // It is written down: nobody has to look again.
    assert!(!twin(&s, &m).run(&["pins"]).err.contains("looking"));
    // Asked for, it looks again and finds what the list never heard of.
    unlisted(&s, &seed, "old three");
    assert_eq!(names(&t).len(), 2);
    t.ok(&["pins", "--rebuild"]);
    assert_eq!(names(&t).len(), 3);
}

/// Without its list, a machine new to a key counted up from pin 0 and gave
/// up after 64.
#[test]
fn a_new_machine_goes_on_where_the_others_are() {
    let s = start();
    let m = Machine::new(&s);
    for i in 0..70 {
        put(&m, &format!("p{i}"), "x\n");
    }
    let t = twin(&s, &m);
    put(&t, "after", "y\n");
    let l = t.json(&["pins"]);
    assert_eq!((l.as_array().unwrap().len(), l[0]["name"].as_str(), l[0]["index"].as_u64()), (71, Some("after"), Some(70)));
}

#[test]
fn the_account_pin_is_not_an_ordinary_pin() {
    let s = start();
    let m = Machine::new(&s);
    let a = put(&m, "a", "a\n");
    let pin = seed(&m).pin_key(account::index(0).unwrap()).pin_id().to_string();
    let f = m.file("x", "x\n");
    for args in [&["claim", &pin][..], &["unpin", &pin], &["update", &pin, &f], &["share", &pin], &["share", &pin, "index"]] {
        let e = m.err(args);
        assert!(e.contains("account pin"), "{args:?}: {e}");
    }
    // To anybody else it is a private pin like any other.
    let other = Machine::new(&s);
    other.ok(&["key", "init"]);
    assert_eq!(other.err(&["get", &pin]), other.err(&["get", &a]).replace(a.rsplit('/').next().unwrap(), &pin));
    // Its history is kept short.
    for i in 0..8 {
        put(&m, &format!("n{i}"), "x\n");
    }
    let info = kunai_cli::Instance::new(&s.base).pin_info(&kunai_core::pinid::PinId::parse(&pin).unwrap()).unwrap();
    let live = info["versions"].as_array().unwrap().iter().filter(|v| v["removed"] != true).count();
    assert!((1..=account::KEEP as usize + 1).contains(&live), "{live} versions are live");
}

/// How large the account pin's blocks are says how long a title is, as ever,
/// and nothing of what is in it: it holds the tokens of share links beside
/// names that others may have chosen.
#[test]
fn the_account_pin_is_never_compressed() {
    let s = start();
    let bytes = |title: &str| {
        let m = Machine::new(&s);
        let f = m.file("f", "x\n");
        let pin = m.ok(&["publish", "--title", title, &f]);
        m.ok(&["share", &pin]);
        assert_eq!(names(&m), [title]);
        kunai_cli::Instance::new(&s.base).usage(&seed(&m), Some(account::FIRST)).unwrap()["usage"]["bytes"].as_u64().unwrap()
    };
    let noise: String = (0..150u32).map(|i| char::from(b'a' + (i.wrapping_mul(2_654_435_761) >> 13) as u8 % 26)).collect();
    assert_eq!(bytes(&"a".repeat(150)), bytes(&noise));
}
