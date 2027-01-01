//! Stores that older kunais wrote (scripts/make-store-fixture.sh), with records
//! of schema 3 and of schema 4: this one opens each, checks it, reads every pin
//! and link in it, and writes on top. With KUNAI_TEST_S3 the blocks are in an
//! object store.

mod common;

use common::{Machine, Srv, start_with, write};
use kunai_core::fetch::Source;
use kunai_core::pinid::PinId;
use kunai_core::records::{HeadRecord, Signed, VersionRecord};
use kunai_server::{Config, admin, fsck};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

/// By the schema of its records.
fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn manifest(name: &str) -> Value {
    serde_json::from_slice(&std::fs::read(fixture(name).join("manifest.json")).unwrap()).unwrap()
}

/// Put it where a server is about to start: as it lies on the disk, or carried
/// into a bucket by a backup.
fn place(name: &str, c: &Config) {
    if c.blockstore == "local" {
        return copy(&fixture(name).join("data"), Path::new(&c.data));
    }
    let (old, kept) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    copy(&fixture(name).join("data"), old.path());
    let mut from = Config::for_tests(old.path().to_str().unwrap(), None);
    (from.blockstore, from.s3_bucket, from.s3_endpoint) = ("local".into(), None, None);
    rt(admin::backup(from, kept.path().to_str().unwrap())).unwrap();
    rt(admin::restore(c.clone(), kept.path().to_str().unwrap(), false, true)).unwrap();
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        if e.path().is_dir() { copy(&e.path(), &to.join(e.file_name())) } else { std::fs::copy(e.path(), to.join(e.file_name())).map(drop).unwrap() }
    }
}

fn rt<T>(f: impl Future<Output = T>) -> T {
    tokio::runtime::Runtime::new().unwrap().block_on(f)
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_else(|| panic!("{v} is no text"))
}

/// The store has no day on which it is too old for this test.
fn for_ever(c: &mut Config) {
    std::fs::create_dir_all(&c.data).unwrap();
    let p = format!("{}/plans.toml", c.data);
    std::fs::write(&p, "default = \"free\"\n[plans.free]\n[unclaimed]\nunopened_days = \"unlimited\"\n").unwrap();
    c.plans = Some(p);
}

/// A fixture holds a block that was uploaded and never published. An instance
/// deletes one a day after the upload, which is right, and here has nothing to
/// do with reading: in this copy it was uploaded just now.
fn uploaded_today(data: &Path) {
    let c = rusqlite::Connection::open(data.join("kunai.db")).unwrap();
    assert_eq!(c.execute("UPDATE staged SET expires = unixepoch() + 86400", []).unwrap(), 1);
}

/// `fsck` reads everything and finds nothing.
#[track_caller]
fn sound(c: &Config) {
    let f = rt(fsck::run(c.clone(), fsck::Options { repair: false, read: true, all: true })).unwrap();
    assert_eq!(f.left(), 0, "{:?}", f.lines);
}

fn git(m: &Machine, dir: &Path, args: &[&str]) -> String {
    let bin = Path::new(env!("CARGO_BIN_EXE_kunai")).parent().unwrap();
    let mut c = Command::new("git");
    c.args(args).current_dir(dir);
    m.surroundings(&mut c);
    c.env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap())).env("KUNAI_INSTANCE", &m.base);
    c.env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_SYSTEM", "/dev/null").env("GIT_TERMINAL_PROMPT", "0");
    for k in ["GIT_AUTHOR_NAME", "GIT_COMMITTER_NAME", "GIT_AUTHOR_EMAIL", "GIT_COMMITTER_EMAIL"] {
        c.env(k, "a@example.com");
    }
    let o = c.output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim_end().into()
}

/// The schemas of a pin's head and of its versions, the newest first.
fn schemas(srv: &Srv, m: &Machine, pin: &str) -> (u64, Vec<u64>) {
    let inst = kunai_cli::Instance::new(&srv.base);
    let info = inst.pin_info(&PinId::parse(pin).unwrap()).unwrap();
    let block = |v: &Value| inst.block(&kunai_core::cids::parse(s(v)).unwrap()).unwrap();
    let head: HeadRecord = HeadRecord::read(&block(&info["head"])).unwrap();
    let all = m.json(&["history", pin]);
    let of = |v: &Value| kunai_core::records::from_cbor_strict::<VersionRecord>(&block(&v["version"])).unwrap().schema;
    (head.schema, all.as_array().unwrap().iter().map(of).collect())
}

fn owner(srv: &Srv, name: &str) -> Machine {
    let a = Machine::new(srv);
    write(a.dir.path(), &[("cfg/seed", &std::fs::read_to_string(fixture(name).join("seed")).unwrap())]);
    #[cfg(unix)]
    std::fs::set_permissions(a.dir.path().join("cfg/seed"), std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    a
}

/// Every pin and link of the fixture opens and verifies.
fn all_there(srv: &Srv, name: &str, m: &Value) {
    let (a, b) = (owner(srv, name), Machine::new(srv));
    let link = |k: &str| format!("{}/s/{}", srv.base, s(&m[k]));
    for k in ["text", "folder", "repo", "keyed", "left"] {
        let v = a.json(&["verify", s(&m[k])]);
        assert_eq!((&v["pin"], &v["forked_from"], &v["named_sources"]), (&m[k], &json!(null), &json!([])), "{k}: {v}");
    }
    assert_eq!(a.json(&["pins"]).as_array().unwrap().len(), 5);
    assert_eq!(a.ok(&["get", s(&m["left"])]), "cut");
    assert_eq!(a.ok(&["get", s(&m["keyed"])]), "before");
    assert_eq!(b.ok(&["get", &link("text_link")]), "two");
    let o = b.command(&["--json", "proof", &link("text_link")]).env("KUNAI_CALENDARS", "http://127.0.0.1:8094,http://127.0.0.1:8095").output().unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&o.stdout).unwrap()["state"], "pending", "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(b.ok(&["get", &format!("{}/files/a.md", link("folder_link"))]), "inside\nmore");
    for (l, at) in [("repo_link", "main"), ("dev_link", "dev")] {
        b.ok(&["verify", &link(l)]);
        let d = tempfile::tempdir().unwrap();
        git(&b, d.path(), &["clone", "-q", &format!("kunai::{}", link(l)), "c"]);
        assert_eq!(git(&b, &d.path().join("c"), &["rev-parse", "HEAD"]), s(&m[at]), "{l}");
    }
}

#[test]
fn a_store_of_schema_3_goes_on() {
    let m = manifest("schema-3");
    let mut cfg = None;
    let srv = start_with(|c| {
        for_ever(c);
        place("schema-3", c);
        sound(c);
        cfg = Some(c.clone());
    });
    let cfg = cfg.unwrap();
    all_there(&srv, "schema-3", &m);

    // Schema 4 on top of schema 3, in every pin.
    let (a, b) = (owner(&srv, "schema-3"), Machine::new(&srv));
    let id = |k: &str| s(&m[k]).to_string();
    a.ok(&["update", &id("text"), &a.file("t.txt", "three\n")]);
    a.ok(&["update", &id("keyed"), &a.file("t.txt", "after\n")]);
    a.ok(&["update", &id("left"), &a.file("t.txt", "third\n")]);
    let d = a.dir.path().join("d");
    write(&d, &[("README.md", "# Read me\n"), ("docs/a.md", "new\n")]);
    a.ok(&["update", &id("folder"), d.to_str().unwrap()]);
    git(&a, a.dir.path(), &["clone", "-q", &format!("kunai::{}/p/{}", srv.base, id("repo")), "work"]);
    let work = a.dir.path().join("work");
    write(&work, &[("d.txt", "d\n")]);
    git(&a, &work, &["add", "."]);
    git(&a, &work, &["commit", "-qm", "four"]);
    git(&a, &work, &["push", "-q", "origin", "main"]);
    let tip = git(&a, &work, &["rev-parse", "HEAD"]);
    for (k, want) in [("text", vec![4, 3, 3]), ("folder", vec![4, 3, 3]), ("left", vec![4, 3, 3])] {
        assert_eq!(schemas(&srv, &a, &id(k)), (4, want), "{k}");
    }
    let (head, vs) = schemas(&srv, &a, &id("repo"));
    assert!(head == 4 && vs[0] == 4 && vs[1..].iter().all(|v| *v == 3), "{vs:?}");

    // The links from before show it.
    let link = |k: &str| format!("{}/s/{}", srv.base, id(k));
    assert_eq!(b.ok(&["get", &link("text_link")]), "three");
    assert_eq!(b.ok(&["get", &format!("{}/files/a.md", link("folder_link"))]), "new");
    assert_eq!(b.ok(&["get", &format!("{}/v/2", link("text_link"))]), "two");

    // Share, fork, re-key, prune.
    let open = |k: &str| a.ok(&["share", "--allow-fork", &id(k)]);
    assert!(b.err(&["fork", &link("text_link")]).contains("does not allow"), "a grant from before allows nothing new");
    for k in ["text", "folder", "left"] {
        let f = b.json(&["fork", &open(k)]);
        assert_eq!(b.json(&["verify", s(&f["pin"])])["forked_from"]["pin"], m[k], "{k}");
    }
    let f = b.json(&["fork", &open("repo")]);
    let there = tempfile::tempdir().unwrap();
    git(&b, there.path(), &["clone", "-q", &format!("kunai::{}/p/{}", srv.base, s(&f["pin"])), "c"]);
    assert_eq!(git(&b, &there.path().join("c"), &["rev-parse", "HEAD"]), tip);
    assert_eq!(git(&b, &there.path().join("c"), &["rev-parse", "HEAD~1"]), id("main"), "commits from schema 3 versions keep their IDs");

    a.ok(&["rekey", &id("text")]);
    assert_eq!(a.ok(&["get", &id("text")]), "three");
    assert!(!b.run(&["get", &link("text_link")]).ok);
    a.ok(&["rekey", &id("folder"), "docs"]);
    a.ok(&["verify", &id("folder")]);

    git(&a, &work, &["checkout", "-qb", "wild"]);
    write(&work, &[("e.txt", "e\n")]);
    git(&a, &work, &["add", "."]);
    git(&a, &work, &["commit", "-qm", "other"]);
    git(&a, &work, &["push", "-q", "origin", "wild"]);
    git(&a, &work, &["push", "-q", "origin", ":wild", ":dev"]);
    let was = schemas(&srv, &a, &id("repo")).1.len();
    a.ok(&["prune", "--yes", &id("repo")]);
    assert_eq!(schemas(&srv, &a, &id("repo")).1.len(), was, "the branch that is gone was in no history");
    a.ok(&["verify", &id("repo")]);
    sound(&cfg);

    // Both schemas go through a backup, a restore and a rebuilt index.
    // Sizes of a folder were said by its client; no record has them.
    let was = |srv: &Srv, k: &str| {
        let mut v = kunai_cli::Instance::new(&srv.base).pin_info(&PinId::parse(&id(k)).unwrap()).unwrap()["versions"].take();
        v.as_array_mut().unwrap().iter_mut().for_each(|v| ["bytes", "files"].iter().for_each(|k| drop(v.as_object_mut().unwrap().remove(*k))));
        v
    };
    let before: Vec<Value> = ["text", "folder", "repo", "keyed", "left"].iter().map(|k| was(&srv, k)).collect();
    let kept = tempfile::tempdir().unwrap();
    rt(admin::backup(cfg.clone(), kept.path().to_str().unwrap())).unwrap();
    for rebuilt in [false, true] {
        let mut to = None;
        let next = start_with(|c| {
            rt(admin::restore(c.clone(), kept.path().to_str().unwrap(), false, true)).unwrap();
            for_ever(c);
            if rebuilt {
                for f in ["kunai.db", "kunai.db-wal", "kunai.db-shm"] {
                    let _ = std::fs::remove_file(format!("{}/{f}", c.data));
                }
                rt(admin::reindex(c.clone())).unwrap();
            }
            sound(c);
            to = Some(c.clone());
        });
        let after: Vec<Value> = ["text", "folder", "repo", "keyed", "left"].iter().map(|k| was(&next, k)).collect();
        assert_eq!(before, after, "rebuilt: {rebuilt}");
        let a = owner(&next, "schema-3");
        for k in ["text", "folder", "repo", "keyed", "left"] {
            a.ok(&["verify", &id(k)]);
        }
        a.ok(&["update", &id("text"), &a.file("t.txt", "on it goes\n")]);
        sound(&to.unwrap());
    }
}

/// Reading changes nothing that is stored.
#[test]
fn a_fixture_is_left_as_it_was_by_a_look() {
    let m = manifest("schema-3");
    let mut cfg = None;
    let srv = start_with(|c| {
        for_ever(c);
        if c.blockstore == "local" {
            copy(&fixture("schema-3").join("data"), Path::new(&c.data));
            uploaded_today(Path::new(&c.data));
        }
        cfg = Some(c.clone());
    });
    let cfg = cfg.unwrap();
    if cfg.blockstore != "local" {
        return;
    }
    let blocks = |d: &Path| {
        let mut l: Vec<_> =
            std::fs::read_dir(d.join("store/ipfs")).unwrap().flatten().map(|e| (e.file_name(), std::fs::read(e.path()).unwrap_or_default())).collect();
        l.sort();
        l
    };
    all_there(&srv, "schema-3", &m);
    let (was, is) = (blocks(&fixture("schema-3").join("data")), blocks(Path::new(&cfg.data)));
    assert!(was.iter().all(|b| is.contains(b)), "a record that was signed is as it was signed");
}

/// The canary writes schema 4 into a store from before it, and takes away the
/// pin of schema 3 that an older kunai's canary left when it was cut off.
#[test]
fn the_canary_runs_on_a_store_of_schema_3() {
    let m = manifest("schema-3");
    let dir = tempfile::tempdir().unwrap();
    copy(&fixture("schema-3").join("data"), dir.path());
    let mut c = Config::for_tests(dir.path().to_str().unwrap(), None);
    (c.blockstore, c.s3_bucket, c.s3_endpoint) = ("local".into(), None, None);
    for_ever(&mut c);
    let left = rt(async {
        let st = kunai_server::AppState::open(c.clone()).await.unwrap();
        st.db.set_meta("canary_pin", s(&m["left"])).unwrap();
        for _ in 0..2 {
            let r = kunai_server::canary::run(&st).await;
            assert!(r.failed.is_none() && r.took.len() == 6, "{:?}", r.failed);
        }
        let there = |k: &str| st.db.pin(s(&m[k])).unwrap().is_some();
        assert!(there("text") && there("repo") && there("keyed"));
        there("left")
    });
    assert!(!left);
    sound(&c);
}

/// Every signed record of schema 4 that the first kunai with schema 4 stored, and of the
/// vectors, has one signature: refusing a second one refuses nothing that is there.
#[test]
fn what_the_first_schema_4_wrote_has_one_signature_each() {
    use kunai_core::grant::Grant;
    use kunai_core::records::from_cbor_strict;
    let n = std::cell::RefCell::new([0; 3]);
    let look = |b: &[u8]| {
        let sigs = if let Ok(v) = from_cbor_strict::<VersionRecord>(b) {
            n.borrow_mut()[0] += 1;
            assert_eq!(v.schema, 4);
            v.sigs
        } else if let Ok(h) = from_cbor_strict::<HeadRecord>(b) {
            n.borrow_mut()[1] += 1;
            assert_eq!(h.schema, 4);
            h.sigs
        } else if let Ok(g) = from_cbor_strict::<Grant>(b) {
            n.borrow_mut()[2] += 1;
            assert_eq!(g.schema, 4);
            g.sigs
        } else {
            return;
        };
        assert_eq!(sigs.iter().map(|s| (s.alg.as_str(), s.sig.len())).collect::<Vec<_>>(), [("ed25519", 64)]);
    };
    let data = fixture("schema-4").join("data");
    for e in std::fs::read_dir(data.join("store/ipfs")).unwrap().flatten() {
        look(&std::fs::read(e.path()).unwrap());
    }
    // A copy: opening one in place writes beside it.
    let t = tempfile::tempdir().unwrap();
    std::fs::copy(data.join("kunai.db"), t.path().join("kunai.db")).unwrap();
    let c = rusqlite::Connection::open(t.path().join("kunai.db")).unwrap();
    let mut q = c.prepare("SELECT record FROM grants").unwrap();
    for g in q.query_map([], |r| r.get::<_, Vec<u8>>(0)).unwrap() {
        look(&g.unwrap());
    }
    let v: Value = serde_json::from_str(include_str!("../../kunai-core/vectors/schema4.json")).unwrap();
    for k in ["version", "head", "grant"] {
        let h = s(&v[k]["record"]);
        look(&(0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect::<Vec<_>>());
    }
    let n = n.into_inner();
    assert!(n[0] > 10 && n[1] > 5 && n[2] >= 6, "{n:?}");
}

/// The records that this kunai writes too, by the first binaries with schema 4.
#[test]
fn a_store_of_the_first_schema_4_goes_on() {
    let m = manifest("schema-4");
    let mut cfg = None;
    let srv = start_with(|c| {
        for_ever(c);
        place("schema-4", c);
        sound(c);
        cfg = Some(c.clone());
    });
    all_there(&srv, "schema-4", &m);
    let (a, b) = (owner(&srv, "schema-4"), Machine::new(&srv));
    let link = |k: &str| format!("{}/s/{}", srv.base, s(&m[k]));
    // The fork that an agent of the owner made, and the source its version names.
    assert_eq!(a.json(&["pins", "--agent", "bot"]).as_array().unwrap().len(), 1);
    let v = b.json(&["verify", &link("fork_link")]);
    assert_eq!((&v["forked_from"]["pin"], &v["named_sources"][0]["pin"]), (&m["text"], &m["text"]), "{v}");
    assert_eq!(b.ok(&["get", &link("fork_link")]), "forked");
    for (k, more) in [("text", None), ("keyed", None), ("left", None), ("fork", Some(["--agent", "bot"]))] {
        let f = a.file("t.txt", &format!("{k} again\n"));
        let mut args: Vec<&str> = more.iter().flatten().copied().collect();
        args.extend(["update", s(&m[k]), &f]);
        a.ok(&args);
        assert!(schemas(&srv, &a, s(&m["text"])).1.iter().all(|v| *v == 4));
    }
    assert_eq!(b.ok(&["get", &link("text_link")]), "text again");
    assert_eq!(b.ok(&["get", &link("fork_link")]), "fork again");
    b.ok(&["fork", &link("open_link")]);
    a.ok(&["rekey", s(&m["text"])]);
    assert!(!b.run(&["get", &link("text_link")]).ok);
    sound(&cfg.unwrap());
}
