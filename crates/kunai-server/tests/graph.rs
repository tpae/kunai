//! A pin with several names over a history with merges, on the server: every
//! step of a publish and of a prune can be the last one, plans limit names
//! and versions, and the index can be rebuilt from the store alone. The
//! pushes are real `git` pushes.

mod common;

use common::*;
use kunai_cli::names;
use kunai_cli::share::{self, Ask};
use kunai_core::build;
use kunai_core::cids::Cid;
use kunai_core::keys::Seed;
use kunai_core::pinid::PinId;
use serde_json::Value;
use std::collections::BTreeSet;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const INDEX: u64 = 2;

struct Repo {
    dir: tempfile::TempDir,
    seed: Seed,
    pin: PinId,
    to: String,
}

fn said(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

impl Repo {
    fn new(s: &Server) -> Repo {
        let seed = Seed::generate();
        let pin = seed.pin_key(INDEX).pin_id();
        let r = Repo { dir: tempfile::tempdir().unwrap(), seed, pin, to: format!("kunai://127.0.0.1:{}/{pin}", s.port) };
        std::fs::create_dir(r.at("w")).unwrap();
        r.git(&["init", "-q", "-b", "main"]);
        r
    }
    fn at(&self, p: &str) -> PathBuf {
        self.dir.path().join(p)
    }
    fn run(&self, dir: &Path, args: &[&str]) -> Output {
        let path = format!("{}:{}", bins().display(), std::env::var("PATH").unwrap());
        Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("PATH", path)
            .env("HOME", self.dir.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "A")
            .env("GIT_AUTHOR_EMAIL", "a@b")
            .env("GIT_COMMITTER_NAME", "A")
            .env("GIT_COMMITTER_EMAIL", "a@b")
            .env("KUNAI_CONFIG_DIR", self.at("cfg"))
            .env("KUNAI_SEED", self.seed.to_text())
            .output()
            .unwrap()
    }
    #[track_caller]
    fn git(&self, args: &[&str]) -> String {
        let o = self.run(&self.at("w"), args);
        assert!(o.status.success(), "git {args:?}: {}", said(&o));
        String::from_utf8_lossy(&o.stdout).trim_end().into()
    }
    fn commit(&self, file: &str, text: &str) -> String {
        std::fs::write(self.at("w").join(file), text).unwrap();
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", &format!("{file} {text}")]);
        self.git(&["rev-parse", "HEAD"])
    }
    fn push(&self, args: &[&str]) -> Output {
        let mut a = vec!["push", "-q"];
        a.extend(args.iter().filter(|a| a.starts_with('-')));
        a.push(&self.to);
        a.extend(args.iter().filter(|a| !a.starts_with('-')));
        self.run(&self.at("w"), &a)
    }
    #[track_caller]
    fn pushed(&self, args: &[&str]) {
        let o = self.push(args);
        assert!(o.status.success(), "{args:?}: {}", said(&o));
    }
    /// What a new clone has: every name and every commit, checked by git.
    fn seen(&self) -> BTreeSet<String> {
        let _ = std::fs::remove_dir_all(self.at("m"));
        let o = self.run(self.dir.path(), &["clone", "-q", "--mirror", &self.to, "m"]);
        assert!(o.status.success(), "{}", said(&o));
        let m = self.at("m");
        let o = self.run(&m, &["fsck", "--full", "--strict"]);
        assert!(o.status.success() && said(&o).is_empty(), "{}", said(&o));
        let o = self.run(&m, &["for-each-ref", "--format=%(refname) %(objectname)"]);
        said(&o).lines().map(Into::into).collect()
    }
    fn info(&self, s: &Server) -> Value {
        s.inst().pin_info(&self.pin).unwrap()
    }
    fn stored(&self, s: &Server) -> u64 {
        self.info(s)["page"]["total"].as_u64().unwrap()
    }
    /// A merge on `main`, `dev`, a tag, and what a forced push left behind.
    fn with_history(s: &Server) -> Repo {
        let r = Repo::new(s);
        r.commit("a", "1");
        r.git(&["checkout", "-q", "-b", "dev"]);
        r.commit("d", "1");
        r.commit("d", "2");
        r.git(&["checkout", "-q", "main"]);
        r.commit("a", "2");
        r.git(&["merge", "-q", "--no-edit", "dev"]);
        r.git(&["tag", "-a", "-m", "one", "v1"]);
        r.pushed(&["main", "dev", "v1"]);
        r.git(&["checkout", "-q", "-b", "left"]);
        r.commit("l", "1");
        r.commit("l", "2");
        r.pushed(&["left"]);
        r.git(&["reset", "-q", "--hard", "HEAD~2"]);
        r.commit("l", "3");
        r.pushed(&["-f", "left"]);
        r
    }
}

#[track_caller]
fn sound(s: &Server) {
    let o = s.output(&["fsck", "--read"]);
    assert!(o.status.success(), "{}", said(&o));
}

/// The same after a crash, which may leave blocks of what it cut short in
/// the store that nothing names, and nothing else.
#[track_caller]
fn sound_after_a_crash(s: &Server) {
    for l in said(&s.output(&["fsck", "--read"])).lines() {
        assert!(
            l.contains("that nothing names")
                || l.contains("disagreement(s) remain")
                || l.contains("WARN")
                || l.contains("no disagreement")
                || l.starts_with("checked"),
            "{l}"
        );
    }
    s.cli(&["fsck", "--repair"]);
    sound(s);
}

/// The server is killed at each step of a publish that makes versions, moves
/// one name, makes one and deletes one. Afterwards all of it happened or
/// none, and the same push made again finishes it.
#[test]
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build: a release server has no kill points (cargo test without --release runs it)")]
fn a_kill_at_any_step_of_a_push() {
    let mut s = Server::start(&[]);
    for (at, done) in [
        ("stage.stored", false),
        ("stage.committed", false),
        ("publish.received", false),
        ("publish.stored", false),
        ("publish.written", false),
        ("publish.committed", true),
    ] {
        let r = Repo::with_history(&s);
        let (before, stored) = (r.seen(), r.stored(&s));
        r.git(&["checkout", "-q", "dev"]);
        r.commit("d", "3");
        r.commit("d", "4");
        r.git(&["checkout", "-q", "-b", "new", "main"]);
        r.commit("n", "1");
        s.kill();
        s.run(&[("KUNAI_TEST_KILL_AT", at)]);
        let mut push = {
            let (dir, to) = (r.at("w"), r.to.clone());
            let (seed, cfg) = (r.seed.to_text(), r.at("cfg"));
            Command::new("git")
                .args(["push", "-q", &to, "dev", "new", ":left"])
                .current_dir(dir)
                .env("PATH", format!("{}:{}", bins().display(), std::env::var("PATH").unwrap()))
                .env("KUNAI_SEED", seed)
                .env("KUNAI_CONFIG_DIR", cfg)
                .stderr(std::process::Stdio::null())
                .process_group(0)
                .spawn()
                .unwrap()
        };
        let st = s.child.as_mut().unwrap().wait().unwrap();
        assert_eq!(std::os::unix::process::ExitStatusExt::signal(&st), Some(9), "{at}");
        // The client goes with it, and its helper: it would only try again.
        // SAFETY: a signal to the process group made above.
        unsafe { libc::kill(-(push.id() as i32), libc::SIGKILL) };
        let _ = push.wait();
        s.child = None;
        s.run(&[]);
        let after = r.seen();
        assert_eq!(after != before, done, "{at}: {after:?}");
        assert_eq!(r.stored(&s), stored + if done { 3 } else { 0 }, "{at}");
        r.pushed(&["dev", "new"]);
        if !done {
            r.pushed(&[":left"]);
        }
        let end = r.seen();
        assert_eq!(end.len(), 4, "main, dev, new and v1: {end:?}");
        // What `left` was is still there: a push removes nothing.
        assert_eq!(r.stored(&s), stored + 3, "{at}");
        assert_eq!(names::unreached(&s.inst(), &r.seed, &r.pin).unwrap().len(), 3, "{at}");
    }
    s.kill();
    sound_after_a_crash(&s);
}

#[test]
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build: a release server has no kill points (cargo test without --release runs it)")]
fn a_kill_at_any_step_of_a_prune() {
    let mut s = Server::start(&[]);
    for (at, done) in
        [("publish.received", false), ("publish.written", false), ("publish.committed", false), ("prune.written", false), ("prune.committed", true)]
    {
        let r = Repo::with_history(&s);
        let (before, stored) = (r.seen(), r.stored(&s));
        let left = names::unreached(&s.inst(), &r.seed, &r.pin).unwrap();
        assert_eq!(left.len(), 2);
        s.kill();
        s.run(&[("KUNAI_TEST_KILL_AT", at)]);
        assert!(names::prune(&s.inst(), &r.seed, &r.pin, &left).is_err());
        let _ = s.child.as_mut().unwrap().wait();
        s.child = None;
        s.run(&[]);
        assert_eq!(r.stored(&s), stored - if done { 2 } else { 0 }, "{at}");
        assert_eq!(r.seen(), before, "{at}");
        // Again, with the list from before and with a new one.
        names::prune(&s.inst(), &r.seed, &r.pin, &left).unwrap();
        assert_eq!(names::unreached(&s.inst(), &r.seed, &r.pin).unwrap().len(), 0);
        assert_eq!((r.stored(&s), r.seen()), (stored - 2, before), "{at}");
    }
    s.kill();
    sound_after_a_crash(&s);
}

/// The server removes only what the pin's key asks for, and nothing that is
/// in use.
#[test]
fn what_a_prune_is_refused_for() {
    let s = Server::start(&[]);
    let r = Repo::with_history(&s);
    let inst = s.inst();
    let left: Vec<Cid> = names::unreached(&inst, &r.seed, &r.pin).unwrap().iter().map(|u| u.version).collect();
    let stored = r.stored(&s);
    let send = |seed: &Seed, base: &str, v: &[Cid]| {
        let b = build::prepare_prune(seed, INDEX, base, v, kunai_cli::now()).unwrap().encode();
        http().post(s.url("/api/v1/prune")).header("content-type", "application/cbor").body(b).send().unwrap().status().as_u16()
    };
    // Still kept by the signed head; for another instance; by another key.
    assert_eq!(send(&r.seed, &s.base, &left), 409);
    assert_ne!(send(&r.seed, "https://elsewhere.example", &left), 200);
    // Another key's command is for its own pin, which has none of these.
    assert_ne!(send(&Seed::generate(), &s.base, &left), 200);
    // A version in use among them: none goes.
    let (_, names) = names::read(&inst, &r.seed, &r.pin).unwrap();
    let mut with = left.clone();
    with.push(names.refs["refs/heads/dev"].at);
    names::change(&inst, &r.seed, &r.pin, &mut |_, n| {
        n.kept.clear();
        Ok(true)
    })
    .unwrap();
    assert_eq!(send(&r.seed, &s.base, &with), 409);
    // The older of two without the newer that follows from it.
    assert_eq!(send(&r.seed, &s.base, &left[1..]), 409);
    assert_eq!(r.stored(&s), stored);
    assert_eq!(send(&r.seed, &s.base, &left), 200);
    assert_eq!(r.stored(&s), stored - 2);
    assert_eq!(send(&r.seed, &s.base, &left), 200, "again does no harm");
    for c in &left {
        assert_eq!(get(&s.url(&format!("/ipfs/{c}?format=raw"))).status(), 404);
    }
}

#[test]
fn plans_limit_names_and_versions() {
    let mut s = Server::stopped(&[]);
    let plans = s.dir.path().join("plans.toml");
    std::fs::write(&plans, "default = \"small\"\n[plans.small]\nnames_per_pin = 3\nversions_per_pin = 8\n").unwrap();
    s.env.push(("KUNAI_PLANS".into(), plans.to_str().unwrap().into()));
    s.run(&[]);
    let r = Repo::new(&s);
    r.commit("a", "1");
    r.git(&["branch", "b1"]);
    r.git(&["branch", "b2"]);
    r.git(&["branch", "b3"]);
    r.pushed(&["main", "b1", "b2"]);
    let o = r.push(&["b3"]);
    assert!(!o.status.success() && said(&o).contains("allows 3"), "{}", said(&o));
    r.pushed(&[":b2"]);
    r.pushed(&["b3"]);
    // Versions, also those nothing leads to, until they are pruned.
    r.git(&["checkout", "-q", "b1"]);
    for i in 0..5 {
        r.commit("b", &i.to_string());
    }
    r.pushed(&["b1"]);
    r.git(&["reset", "-q", "--hard", "main"]);
    for i in 0..3 {
        r.commit("c", &i.to_string());
    }
    let o = r.push(&["-f", "b1"]);
    assert!(!o.status.success() && said(&o).contains("allows 8 per pin"), "{}", said(&o));
    assert_eq!(r.stored(&s), 6);
    // One goes, the other branch's go with prune, and then there is room.
    r.pushed(&["-f", "main:b1"]);
    let left = names::unreached(&s.inst(), &r.seed, &r.pin).unwrap();
    assert_eq!(left.len(), 5);
    names::prune(&s.inst(), &r.seed, &r.pin, &left).unwrap();
    r.pushed(&["b1"]);
    assert_eq!(r.seen().len(), 3);
}

/// The index is lost: from the signed heads in the store it is as it was,
/// names, graph, what is kept, and what was pruned stays away.
#[test]
fn a_rebuilt_index_has_the_whole_graph() {
    let mut s = Server::start(&[]);
    let r = Repo::with_history(&s);
    let left = names::unreached(&s.inst(), &r.seed, &r.pin).unwrap();
    names::prune(&s.inst(), &r.seed, &r.pin, &left).unwrap();
    // And something that is kept now.
    r.pushed(&[":left"]);
    let strip = |v: Value| -> Vec<(u64, String, String)> {
        v["versions"].as_array().unwrap().iter().map(|v| (v["n"].as_u64().unwrap(), v["cid"].as_str().unwrap().into(), v["parents"].to_string())).collect()
    };
    let (info, seen) = (r.info(&s), r.seen());
    let backup = s.dir.path().join("backup");
    s.cli(&["backup", backup.to_str().unwrap()]);
    s.kill();
    sound(&s);
    for f in ["kunai.db", "kunai.db-wal", "kunai.db-shm"] {
        let _ = std::fs::remove_file(s.data().join(f));
    }
    s.cli(&["reindex"]);
    s.run(&[]);
    let again = r.info(&s);
    for k in ["seq", "head", "version", "last", "names"] {
        assert_eq!(again[k], info[k], "{k}");
    }
    assert_eq!(strip(again), strip(info.clone()));
    assert_eq!(r.seen(), seen);
    // The next version gets a number no other had.
    r.git(&["checkout", "-q", "main"]);
    r.commit("a", "9");
    r.pushed(&["main"]);
    assert_eq!(r.info(&s)["last"].as_u64().unwrap(), info["last"].as_u64().unwrap() + 1);
    s.kill();
    // What was staged or about to be deleted was only in the lost index.
    s.cli(&["fsck", "--repair"]);
    sound(&s);
    // From the backup alone.
    std::fs::remove_dir_all(s.data()).unwrap();
    s.cli(&["restore", backup.to_str().unwrap()]);
    s.run(&[]);
    assert_eq!(strip(r.info(&s)), strip(info));
    // The clone's memory of a newer head is one of its device: a new device.
    std::fs::remove_dir_all(r.at("cfg")).unwrap();
    assert_eq!(r.seen(), seen);
}

/// A number names the same version for ever, on whatever branch. A link to
/// the default branch reaches what that branch is built on and nothing else.
#[test]
fn numbers_and_links_over_branches() {
    let s = Server::start(&[]);
    let r = Repo::with_history(&s);
    let l = share::create(&s.inst(), &r.seed, &r.pin, &Ask::default()).unwrap().link;
    // 1 a1, 2 and 3 on dev, 4 a2, 5 the merge (in some order that git gives),
    // 6 and 7 left behind, 8 on `left`.
    let v = r.info(&s);
    assert_eq!((v["latest"].as_u64(), v["last"].as_u64(), v["names"].as_u64()), (Some(5), Some(8), Some(4)));
    for n in 1..=5 {
        assert_eq!(get(&format!("{l}/v/{n}")).status(), 200, "{n}");
    }
    for n in 6..=9 {
        assert_eq!(get(&format!("{l}/v/{n}")).status(), 404, "version {n} is not on this branch");
    }
    assert_eq!(get(&format!("{l}/raw/d")).text().unwrap(), "2");
}
