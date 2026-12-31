//! A pin as a complete git repository: every kind of ref and history, pushed
//! and fetched by real `git` through two clones. Whatever is pushed to the
//! pin is pushed to a plain bare repository as well, and the two must hold
//! the same names and the same objects. All traffic passes a relay that
//! keeps what clients send, and no name may be in it.
//!
//! Longer than 1,000 lines on purpose: each file of tests is a program of its own
//! to link and has its helpers here, and the gates name tests by their file.

use kunai_cli::share::{self, Ask};
use kunai_cli::{Instance, names, repo};
use kunai_core::keys::Seed;
use kunai_core::pinid::PinId;
use kunai_server::{AppState, Config};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// What clients sent, and a place to stop at.
#[derive(Default)]
struct Wire {
    sent: Mutex<Vec<u8>>,
    posts: AtomicUsize,
    /// Hang at the POST with this number (from 1), before it is passed on or
    /// after the server got it.
    stop: Mutex<Option<(usize, bool)>>,
    stopped: Mutex<bool>,
    changed: std::sync::Condvar,
}

struct World {
    t: tempfile::TempDir,
    base: String,
    data: PathBuf,
    seed: Seed,
    pin: PinId,
    wire: Arc<Wire>,
}

fn relay(l: TcpListener, to: std::net::SocketAddr, wire: Arc<Wire>) {
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let Ok(s) = TcpStream::connect(to) else { continue };
            let (mut cr, mut sw) = (c.try_clone().unwrap(), s.try_clone().unwrap());
            let w = wire.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 65536];
                while let Ok(n) = cr.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    w.sent.lock().unwrap().extend_from_slice(&buf[..n]);
                    let hang = || {
                        *w.stopped.lock().unwrap() = true;
                        w.changed.notify_all();
                    };
                    if buf[..n].starts_with(b"POST ") {
                        let k = w.posts.fetch_add(1, Ordering::SeqCst) + 1;
                        match *w.stop.lock().unwrap() {
                            Some((at, false)) if k == at => return hang(),
                            Some((at, true)) if k == at => {
                                let _ = sw.write_all(&buf[..n]);
                                // The rest of the body follows; the answer is not waited for.
                                cr.set_read_timeout(Some(std::time::Duration::from_millis(300))).unwrap();
                                while let Ok(n) = cr.read(&mut buf) {
                                    if n == 0 || sw.write_all(&buf[..n]).is_err() {
                                        break;
                                    }
                                }
                                return hang();
                            }
                            _ => {}
                        }
                    }
                    if sw.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
                let _ = sw.shutdown(Shutdown::Write);
            });
            let (mut sr, mut cw) = (s, c);
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut sr, &mut cw);
                let _ = cw.shutdown(Shutdown::Write);
            });
        }
    });
}

struct Out {
    ok: bool,
    out: String,
    err: String,
}

impl World {
    fn new() -> World {
        Self::with(|_| {})
    }
    fn with(set: impl FnOnce(&mut Config)) -> World {
        let t = tempfile::tempdir().unwrap();
        let data = t.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let mut cfg = Config::for_tests(data.to_str().unwrap(), None);
        let bind = || TcpListener::bind("127.0.0.1:0").unwrap();
        let (server, public) = (bind(), bind());
        let base = format!("http://{}", public.local_addr().unwrap());
        cfg.public_url = base.clone();
        set(&mut cfg);
        let wire = Arc::new(Wire::default());
        relay(public, server.local_addr().unwrap(), wire.clone());
        server.set_nonblocking(true).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            tokio::runtime::Runtime::new().unwrap().block_on(async move {
                let st = AppState::open(cfg).await.unwrap();
                tx.send(()).unwrap();
                kunai_server::serve(tokio::net::TcpListener::from_std(server).unwrap(), st).await.unwrap();
            });
        });
        rx.recv().unwrap();
        let seed = Seed::generate();
        let pin = seed.pin_key(3).pin_id();
        let w = World { t, base, data, seed, pin, wire };
        w.git(w.t.path(), &["init", "-q", "--bare", "-b", "main", "bare"]);
        w
    }
    fn url(&self) -> String {
        format!("kunai://{}/{}", self.base.trim_start_matches("http://"), self.pin)
    }
    fn bare(&self) -> String {
        self.t.path().join("bare").to_str().unwrap().into()
    }
    fn inst(&self) -> Instance {
        Instance::new(&self.base)
    }
    fn command(&self, owner: bool, dir: &Path, bin: &str, args: &[&str]) -> Command {
        let bins = Path::new(env!("CARGO_BIN_EXE_git-remote-kunai")).parent().unwrap();
        let mut c = Command::new(bin);
        // Dates in step: the same commands make the same commits.
        let tick = 1_700_000_000 + CLOCK.fetch_add(1, Ordering::SeqCst);
        c.current_dir(dir)
            .args(args)
            .env_clear()
            .env("PATH", format!("{}:{}", bins.display(), std::env::var("PATH").unwrap()))
            .env("HOME", self.t.path())
            .env("KUNAI_INSTANCE", &self.base)
            .env("KUNAI_CALENDARS", "off")
            .env("KUNAI_CONFIG_DIR", self.t.path().join(if owner { "owner" } else { "reader" }))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            // git tidies up after a fetch, and does not wait for that: the next command, such as
            // fsck, would find packs that are being replaced.
            .envs([("GIT_CONFIG_COUNT", "2"), ("GIT_CONFIG_KEY_0", "maintenance.autoDetach"), ("GIT_CONFIG_VALUE_0", "false")])
            .envs([("GIT_CONFIG_KEY_1", "gc.autoDetach"), ("GIT_CONFIG_VALUE_1", "false")])
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_AUTHOR_DATE", format!("{tick} +0200"))
            .env("GIT_COMMITTER_DATE", format!("{tick} -0330"));
        for who in ["AUTHOR", "COMMITTER"] {
            c.env(format!("GIT_{who}_NAME"), "A U Thor").env(format!("GIT_{who}_EMAIL"), "a@example.test");
        }
        if owner {
            c.env("KUNAI_SEED", self.seed.to_text());
        }
        c
    }
    fn run(&self, owner: bool, dir: &Path, args: &[&str]) -> Out {
        let o = self.command(owner, dir, "git", args).output().unwrap();
        let s = |b: Vec<u8>| String::from_utf8_lossy(&b).trim_end().to_string();
        Out { ok: o.status.success(), out: s(o.stdout), err: s(o.stderr) }
    }
    #[track_caller]
    fn git(&self, dir: &Path, args: &[&str]) -> String {
        let o = self.run(true, dir, args);
        assert!(o.ok, "git {args:?}:\n{}\n{}", o.out, o.err);
        o.out
    }
    #[track_caller]
    fn kunai(&self, args: &[&str]) -> String {
        let o = self.command(true, self.t.path(), "kunai", args).stdin(Stdio::null()).output().unwrap();
        assert!(o.status.success(), "kunai {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim_end().into()
    }
    /// A new repository whose `origin` is the pin and `bare` the other.
    fn init(&self, name: &str) -> PathBuf {
        self.git(self.t.path(), &["init", "-q", "-b", "main", name]);
        let d = self.t.path().join(name);
        self.git(&d, &["remote", "add", "origin", &self.url()]);
        self.git(&d, &["remote", "add", "bare", &self.bare()]);
        d
    }
    fn clone(&self, name: &str) -> PathBuf {
        self.git(self.t.path(), &["clone", "-q", &self.url(), name]);
        let d = self.t.path().join(name);
        self.git(&d, &["remote", "add", "bare", &self.bare()]);
        d
    }
    fn commit(&self, d: &Path, file: &str, text: &str) -> String {
        let p = d.join(file);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
        self.git(d, &["add", "-A"]);
        self.git(d, &["commit", "-q", "-m", &format!("{file}: {text}")]);
        self.git(d, &["rev-parse", "HEAD"])
    }
    /// The same push to the pin and to the bare repository.
    #[track_caller]
    fn push(&self, d: &Path, args: &[&str]) {
        for remote in ["origin", "bare"] {
            let mut a = vec!["push", "-q"];
            a.extend(args.iter().filter(|a| a.starts_with('-')));
            a.push(remote);
            a.extend(args.iter().filter(|a| !a.starts_with('-')));
            self.git(d, &a);
        }
    }
    /// The pin and the bare repository hold the same: the same names for the
    /// same objects, and in new mirrors of both every object the same.
    #[track_caller]
    fn same(&self) {
        let here = self.t.path();
        let sorted = |s: String| {
            let mut v: Vec<String> = s.lines().map(Into::into).collect();
            v.sort();
            v
        };
        assert_eq!(sorted(self.git(here, &["ls-remote", &self.url()])), sorted(self.git(here, &["ls-remote", &self.bare()])));
        let mut all = vec![];
        for (from, to) in [(self.url(), "m-pin"), (format!("file://{}", self.bare()), "m-bare")] {
            let _ = std::fs::remove_dir_all(here.join(to));
            self.git(here, &["clone", "-q", "--mirror", &from, to]);
            let m = here.join(to);
            let o = self.git(&m, &["fsck", "--full", "--strict"]);
            assert_eq!(o, "", "{to}");
            all.push((sorted(self.git(&m, &["rev-list", "--all", "--objects"])), self.git(&m, &["for-each-ref"]), self.git(&m, &["symbolic-ref", "HEAD"])));
        }
        assert!(all[0] == all[1], "the mirrors differ:\n{}\n\n{}", all[0].1, all[1].1);
    }
    /// The request lines clients sent since the last call.
    fn requests(&self) -> Vec<String> {
        let b = std::mem::take(&mut *self.wire.sent.lock().unwrap());
        let s = String::from_utf8_lossy(&b).into_owned();
        s.lines().filter(|l| l.starts_with("GET ") || l.starts_with("POST ")).map(Into::into).collect()
    }
    /// None of these words was sent, or is anywhere the server keeps data.
    #[track_caller]
    fn never_said(&self, words: &[&str]) {
        fn has(b: &[u8], w: &str) -> bool {
            b.windows(w.len()).any(|x| x == w.as_bytes())
        }
        let sent = self.wire.sent.lock().unwrap().clone();
        assert!(sent.len() > 1000);
        let (mut todo, mut files) = (vec![self.data.clone()], 0);
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                if e.file_type().unwrap().is_dir() {
                    todo.push(e.path());
                    continue;
                }
                let b = std::fs::read(e.path()).unwrap_or_default();
                files += 1;
                words.iter().for_each(|w| assert!(!has(&b, w), "{w} is in {}", e.path().display()));
            }
        }
        assert!(files > 3);
        words.iter().for_each(|w| assert!(!has(&sent, w), "{w} was sent"));
    }
    fn stored(&self) -> u64 {
        kunai_cli::Instance::new(&self.base).pin_info(&self.pin).unwrap()["page"]["total"].as_u64().unwrap()
    }
}

static CLOCK: AtomicUsize = AtomicUsize::new(0);

/// A tag object that is made, not asked of git: signed ones without a key.
fn raw_tag(w: &World, d: &Path, name: &str, target: &str, kind: &str, body: &str) {
    let text = format!("object {target}\ntype {kind}\ntag {name}\ntagger A U Thor <a@example.test> 1700000000 +0000\n\n{body}");
    let mut c = w.command(true, d, "git", &["hash-object", "-t", "tag", "-w", "--stdin"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    c.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
    let id = String::from_utf8(c.wait_with_output().unwrap().stdout).unwrap();
    w.git(d, &["update-ref", &format!("refs/tags/{name}"), id.trim()]);
}

const SIGNED: &str = "signed\n-----BEGIN PGP SIGNATURE-----\n\niQEzBAABCAAdFiEE\n=abcd\n-----END PGP SIGNATURE-----\n";

#[test]
fn branches_merges_and_tags_through_two_clones() {
    let w = World::new();
    let a = w.init("a");
    w.commit(&a, "base.txt", "base\n");
    w.push(&a, &["main"]);
    let b = w.clone("b");

    // A branch made in one clone, fetched and moved on by the other.
    w.git(&a, &["checkout", "-q", "-b", "feature/zebra"]);
    w.commit(&a, "zebra/one.txt", "1\n");
    w.push(&a, &["feature/zebra"]);
    w.git(&b, &["fetch", "-q", "origin"]);
    w.git(&b, &["checkout", "-q", "feature/zebra"]);
    w.commit(&b, "zebra/two.txt", "2\n");
    w.push(&b, &["feature/zebra"]);
    w.git(&a, &["pull", "-q", "--ff-only", "origin", "feature/zebra"]);
    assert!(a.join("zebra/two.txt").exists());
    w.same();

    // A merge that is only a move forward, and one that is a commit.
    w.git(&a, &["checkout", "-q", "main"]);
    w.git(&a, &["merge", "-q", "--ff-only", "feature/zebra"]);
    w.push(&a, &["main"]);
    w.git(&b, &["checkout", "-q", "main"]);
    w.git(&b, &["pull", "-q", "--ff-only", "origin", "main"]);
    w.git(&b, &["checkout", "-q", "-b", "side"]);
    w.commit(&b, "side.txt", "side\n");
    w.git(&b, &["checkout", "-q", "main"]);
    w.commit(&b, "main.txt", "main\n");
    w.git(&b, &["merge", "-q", "--no-edit", "side"]);
    w.push(&b, &["main", "side"]);
    w.same();

    // Four parents.
    w.git(&a, &["fetch", "-q", "origin"]);
    w.git(&a, &["merge", "-q", "--ff-only", "origin/main"]);
    for x in ["o1", "o2", "o3"] {
        w.git(&a, &["checkout", "-q", "-b", x, "main"]);
        w.commit(&a, &format!("octopus/{x}.txt"), x);
    }
    w.git(&a, &["checkout", "-q", "main"]);
    w.commit(&a, "octopus/main.txt", "m");
    w.git(&a, &["merge", "-q", "--no-edit", "o1", "o2", "o3"]);
    assert_eq!(w.git(&a, &["log", "-1", "--format=%P"]).split(' ').count(), 4);
    w.push(&a, &["main"]);
    w.same();
    w.git(&b, &["pull", "-q", "--ff-only", "origin", "main"]);

    // Two branches that merged each other.
    w.git(&b, &["checkout", "-q", "-b", "x1"]);
    let x1 = w.commit(&b, "x1.txt", "1");
    w.git(&b, &["checkout", "-q", "-b", "x2", "main"]);
    let x2 = w.commit(&b, "x2.txt", "2");
    w.git(&b, &["merge", "-q", "--no-edit", &x1]);
    w.git(&b, &["checkout", "-q", "x1"]);
    w.git(&b, &["merge", "-q", "--no-edit", &x2]);
    w.push(&b, &["x1", "x2"]);
    w.same();
    w.git(&a, &["fetch", "-q", "origin"]);
    assert_eq!(w.git(&a, &["merge-base", "--all", "origin/x1", "origin/x2"]).lines().count(), 2);

    // Tags: plain, annotated, signed, of a tag, of a tree and of a blob.
    w.git(&a, &["tag", "plain"]);
    w.git(&a, &["tag", "-a", "-m", "notes on it", "v1.0"]);
    let head = w.git(&a, &["rev-parse", "HEAD"]);
    raw_tag(&w, &a, "v1.0-signed", &head, "commit", SIGNED);
    raw_tag(&w, &a, "of-a-tag", &w.git(&a, &["rev-parse", "v1.0"]), "tag", "again\n");
    raw_tag(&w, &a, "of-a-tree", &w.git(&a, &["rev-parse", "HEAD:octopus"]), "tree", "a tree\n");
    w.git(&a, &["tag", "blob", "HEAD:base.txt"]);
    w.push(&a, &["--tags"]);
    w.same();
    w.git(&b, &["fetch", "-q", "--tags", "origin"]);
    assert_eq!(w.git(&b, &["show-ref", "--tags"]), w.git(&a, &["show-ref", "--tags"]));
    // A tag that exists does not move, unless forced.
    w.git(&a, &["tag", "-f", "plain", "HEAD~1"]);
    let o = w.run(true, &a, &["push", "origin", "plain"]);
    assert!(!o.ok && o.err.contains("already exists"), "{}", o.err);
    w.push(&a, &["-f", "plain"]);
    w.same();

    // Deleting.
    w.push(&a, &["--delete", "side", "plain", "v1.0", "blob"]);
    w.same();
    w.git(&b, &["fetch", "-q", "--prune", "origin"]);
    assert!(!w.git(&b, &["branch", "-r"]).contains("origin/side"));
    w.never_said(&["zebra", "octopus", "v1.0", "refs/heads", "refs/tags", "of-a-tree", "origin/"]);
}

#[test]
fn signed_commits_and_odd_ones_keep_their_ids() {
    let w = World::new();
    let a = w.init("a");
    w.commit(&a, "f.txt", "f\n");
    let tree = w.git(&a, &["rev-parse", "HEAD^{tree}"]);
    let parent = w.git(&a, &["rev-parse", "HEAD"]);
    // A signature, a mergetag as `git merge <signed tag>` writes, a message
    // without a final newline and one that is not UTF-8.
    let raws: [&[u8]; 3] = [
        b"gpgsig -----BEGIN PGP SIGNATURE-----\n \n iQEz\n =abcd\n -----END PGP SIGNATURE-----\n\nsigned\n",
        b"mergetag object 1111111111111111111111111111111111111111\n type commit\n tag t\n tagger T <t@t> 1 +0000\n \n msg\nencoding ISO-8859-1\n\ncaf\xe9",
        b"\n",
    ];
    let mut at = parent;
    for raw in raws {
        let mut body = format!("tree {tree}\nparent {at}\nauthor Ann <> 1 -0000\ncommitter Bob <b@c> 1700000000 +0545\n").into_bytes();
        body.extend_from_slice(raw);
        let mut c = w.command(true, &a, "git", &["hash-object", "-t", "commit", "-w", "--stdin"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        c.stdin.take().unwrap().write_all(&body).unwrap();
        at = String::from_utf8(c.wait_with_output().unwrap().stdout).unwrap().trim().into();
    }
    w.git(&a, &["reset", "-q", "--hard", &at]);
    w.push(&a, &["main"]);
    w.same();
    assert_eq!(w.git(&w.clone("b"), &["rev-parse", "HEAD"]), at);
}

#[test]
fn forced_pushes_and_the_default_branch() {
    let w = World::new();
    let a = w.init("a");
    for i in 0..3 {
        w.commit(&a, "n.txt", &format!("{i}\n"));
    }
    w.git(&a, &["branch", "dev"]);
    w.push(&a, &["main", "dev"]);
    let b = w.clone("b");
    w.git(&b, &["checkout", "-q", "dev"]);
    w.git(&b, &["reset", "-q", "--hard", "HEAD~2"]);
    w.commit(&b, "other.txt", "o\n");
    let stored = w.stored();
    // Not without force, and never on the default branch.
    let o = w.run(true, &b, &["push", "origin", "dev"]);
    assert!(!o.ok && o.err.contains("non-fast-forward"), "{}", o.err);
    for f in [&["push", "-f", "origin", "dev:main"][..], &["push", "origin", "+dev:main"]] {
        let o = w.run(true, &b, f);
        assert!(!o.ok && o.err.contains("no forced push to the default branch"), "{}", o.err);
    }
    let o = w.run(true, &b, &["push", "origin", ":main"]);
    assert!(!o.ok && o.err.contains("cannot be deleted"), "{}", o.err);
    assert_eq!(w.stored(), stored);
    let old = w.git(&b, &["rev-parse", "origin/dev"]);
    w.push(&b, &["-f", "dev"]);
    w.same();
    // Safe force: with what the clone knows, and refused when it is behind.
    w.git(&a, &["checkout", "-q", "dev"]);
    w.commit(&a, "mine.txt", "a\n");
    let o = w.run(true, &a, &["push", "--force-with-lease", "origin", "dev"]);
    assert!(!o.ok, "a stale lease: {}", o.err);
    w.git(&a, &["fetch", "-q", "origin"]);
    w.push(&a, &["-f", "dev"]);
    w.same();
    // Nothing was removed: main still leads to the first; and what no name
    // leads to is kept.
    assert_eq!(w.stored(), stored + 2);
    assert_eq!(w.git(&a, &["rev-parse", "main"]), old);

    // Another default branch, then the old one goes: a rename.
    w.git(&a, &["branch", "-m", "main", "trunk"]);
    w.push(&a, &["trunk"]);
    w.kunai(&["branches", &w.pin.to_string(), "--default", "trunk"]);
    w.git(Path::new(&w.bare()), &["symbolic-ref", "HEAD", "refs/heads/trunk"]);
    w.push(&a, &[":main"]);
    w.same();
    let c = w.clone("c");
    assert_eq!(w.git(&c, &["symbolic-ref", "HEAD"]), "refs/heads/trunk");
    let rows = w.kunai(&["branches", &w.pin.to_string()]);
    assert!(rows.contains("* trunk") && rows.contains("  dev") && !rows.contains("main"), "{rows}");
    // One command for several names, all or none.
    w.git(&a, &["branch", "extra", "trunk"]);
    let o = w.run(true, &a, &["push", "--atomic", "origin", "extra", "+trunk~1:trunk"]);
    assert!(!o.ok, "{}", o.err);
    assert!(!w.kunai(&["branches", &w.pin.to_string()]).contains("extra"));
}

#[test]
fn a_branch_whose_base_the_remote_lacks_and_unrelated_ones() {
    let w = World::new();
    let a = w.init("a");
    w.commit(&a, "f", "0");
    w.push(&a, &["main"]);
    w.git(&a, &["checkout", "-q", "-b", "base"]);
    w.commit(&a, "f", "1");
    w.commit(&a, "f", "2");
    w.git(&a, &["checkout", "-q", "-b", "top"]);
    w.commit(&a, "g", "3");
    w.push(&a, &["top"]);
    w.same();
    // Its base afterwards: nothing to send but the name.
    w.requests();
    w.git(&a, &["push", "-q", "origin", "base"]);
    // The account's list follows after the publish.
    let sent: Vec<_> = w.requests().into_iter().take_while(|l| !l.contains("/publish/batch")).collect();
    assert!(sent.iter().any(|l| l.contains("/usage")) && !sent.iter().any(|l| l.contains("/stage") || l.contains("/car")), "{sent:?}");
    w.git(&a, &["push", "-q", "bare", "base"]);
    w.same();
    // A history of its own.
    w.git(&a, &["checkout", "-q", "--orphan", "pages"]);
    w.commit(&a, "index.html", "<p>");
    w.push(&a, &["pages"]);
    w.same();
    // From a clone that has only one branch and has never seen the others.
    w.git(w.t.path(), &["clone", "-q", "--single-branch", &w.url(), "s"]);
    let s = w.t.path().join("s");
    w.git(&s, &["remote", "add", "bare", &w.bare()]);
    w.git(&s, &["checkout", "-q", "-b", "from-s"]);
    w.commit(&s, "s", "s");
    w.push(&s, &["from-s"]);
    w.same();
}

#[test]
fn other_refs_round_trip_and_are_fetched_when_asked() {
    let w = World::new();
    let a = w.init("a");
    w.commit(&a, "f", "0");
    w.git(&a, &["notes", "add", "-m", "a note"]);
    w.git(&a, &["update-ref", "refs/tool/state/1", "HEAD^{tree}"]);
    w.push(&a, &["main", "refs/notes/*:refs/notes/*", "refs/tool/state/1"]);
    w.same();
    let b = w.clone("b");
    assert_eq!(w.git(&b, &["for-each-ref", "--format=%(refname)", "refs/notes", "refs/tool"]), "", "not taken by default");
    w.git(&b, &["fetch", "-q", "origin", "refs/notes/*:refs/notes/*"]);
    assert_eq!(w.git(&b, &["notes", "show", "HEAD"]), "a note");
    w.never_said(&["refs/notes", "refs/tool", "a note"]);
}

#[test]
fn a_fetch_takes_what_it_lacks_and_no_more() {
    let w = World::new();
    let a = w.init("a");
    for i in 0..12 {
        w.commit(&a, &format!("d{}/f.txt", i % 3), &format!("{i}\n"));
    }
    w.push(&a, &["main"]);
    let b = w.clone("b");
    w.git(&a, &["checkout", "-q", "-b", "one"]);
    w.commit(&a, "d1/f.txt", "new\n");
    w.git(&a, &["checkout", "-q", "-b", "two", "main"]);
    for i in 0..8 {
        w.commit(&a, "two.txt", &format!("{i}\n"));
    }
    w.push(&a, &["one", "two"]);
    // Streams, and what the helper says that it got: of each version its
    // record, and the directories and files that the one before it lacks.
    let streams = |r: &[String]| r.iter().filter(|l| l.contains("/api/v1/car")).count();
    let got = |what: &[&str], versions: usize, blocks: usize| {
        let o = w.run(true, &b, &[&["fetch", "--progress", "origin"], what].concat());
        assert!(o.ok && o.err.contains(&format!("fetching {versions} version(s)")), "{}", o.err);
        assert!(o.err.contains(&format!("{blocks} blocks came on 1 stream(s)")), "{}", o.err);
    };
    w.requests();
    got(&["one"], 1, 4);
    let r = w.requests();
    assert_eq!(streams(&r), 1, "{r:#?}");
    assert!(r.iter().filter(|l| l.contains("/ipfs/")).count() <= 10, "{r:#?}");
    assert!(!w.run(true, &b, &["cat-file", "-e", &w.git(&a, &["rev-parse", "two"])]).ok);
    got(&[], 8, 24);
    assert_eq!(streams(&w.requests()), 2, "the records, read ahead, and what they hold");
    w.git(&b, &["fetch", "-q", "origin"]);
    assert_eq!(streams(&w.requests()), 0);
    w.git(&b, &["fsck", "--full", "--strict"]);
}

/// Branches that began long before they were merged: their versions are read
/// together too, not a round trip for each.
#[test]
fn old_branches_are_read_ahead() {
    let w = World::new();
    let a = w.init("a");
    for i in 0..25 {
        w.commit(&a, "main.txt", &format!("{i}\n"));
        w.git(&a, &["branch", &format!("b{i}")]);
    }
    for i in 0..25 {
        w.git(&a, &["checkout", "-q", &format!("b{i}")]);
        w.commit(&a, &format!("b{i}.txt"), "x\n");
        w.commit(&a, &format!("b{i}.txt"), "y\n");
    }
    w.git(&a, &["checkout", "-q", "main"]);
    w.push(&a, &["--all"]);
    for i in 0..60 {
        w.commit(&a, "main.txt", &format!("more {i}\n"));
    }
    for i in 0..25 {
        w.git(&a, &["merge", "-q", "--no-ff", "--no-edit", &format!("b{i}")]);
    }
    w.push(&a, &["main"]);
    w.requests();
    // Merges with the root of a parent, which is one block of two versions.
    for i in 0..25 {
        w.git(&a, &["checkout", "-q", "-b", &format!("c{i}")]);
        w.commit(&a, "c.txt", &format!("{i}\n"));
        w.git(&a, &["checkout", "-q", "main"]);
        w.git(&a, &["merge", "-q", "--no-ff", "--no-edit", &format!("c{i}")]);
    }
    w.push(&a, &["main"]);
    w.requests();
    let b = w.clone("b");
    let r = w.requests();
    let alone = r.iter().filter(|l| l.contains("GET /ipfs/")).count();
    assert!(alone <= 25, "{alone} blocks asked for alone, of 210 versions: {r:#?}");
    assert_eq!(w.git(&a, &["rev-list", "main"]), w.git(&b, &["rev-list", "main"]));
    w.git(&b, &["fsck", "--full", "--strict"]);
}

#[test]
fn shallow_clones_deepen_and_push() {
    let w = World::new();
    let a = w.init("a");
    for i in 0..10 {
        w.commit(&a, "f.txt", &format!("{i}\n"));
    }
    // A merge, so that depth counts over both parents.
    w.git(&a, &["checkout", "-q", "-b", "side", "HEAD~3"]);
    w.commit(&a, "side.txt", "s\n");
    w.git(&a, &["checkout", "-q", "main"]);
    w.git(&a, &["merge", "-q", "--no-edit", "side"]);
    w.push(&a, &["main"]);
    let here = w.t.path();
    let ids = |d: &Path| {
        let mut v: Vec<String> = w.git(d, &["log", "--format=%H"]).lines().map(Into::into).collect();
        v.sort();
        v
    };
    for (from, to) in [(w.url(), "k"), (format!("file://{}", w.bare()), "g")] {
        w.git(here, &["clone", "-q", "--depth", "2", &from, to]);
    }
    let (k, g) = (here.join("k"), here.join("g"));
    let agree = |what: &str| {
        assert_eq!(ids(&k), ids(&g), "{what}");
        w.git(&k, &["fsck", "--full", "--strict"]);
        assert_eq!(w.git(&k, &["rev-parse", "--is-shallow-repository"]), w.git(&g, &["rev-parse", "--is-shallow-repository"]), "{what}");
    };
    agree("depth 2");
    assert_eq!(ids(&k).len(), 3);
    for step in [&["fetch", "-q", "--depth", "4"][..], &["fetch", "-q", "--deepen", "2"], &["fetch", "-q", "--depth", "1"], &["fetch", "-q", "--depth", "3"]] {
        w.git(&k, step);
        w.git(&g, step);
        agree(&format!("{step:?}"));
    }
    // A push from a shallow clone, on top of what it has.
    w.commit(&k, "top.txt", "from a shallow clone\n");
    w.git(&k, &["push", "-q", "origin", "main"]);
    w.git(&k, &["push", "-q", &w.bare(), "main"]);
    w.same();
    w.git(&g, &["pull", "-q", "--ff-only"]);
    for d in [&k, &g] {
        w.git(d, &["fetch", "-q", "--unshallow"]);
    }
    agree("unshallow");
    assert_eq!(ids(&k).len(), 13);
    // What the pin lacks below the edge of a shallow clone cannot be pushed.
    w.git(here, &["clone", "-q", "--depth", "1", &format!("file://{}", w.bare()), "cut"]);
    let seed = Seed::generate();
    let to = format!("kunai://{}/{}", w.base.trim_start_matches("http://"), seed.pin_key(1).pin_id());
    let o = w.command(true, &here.join("cut"), "git", &["push", &to, "main"]).env("KUNAI_SEED", seed.to_text()).output().unwrap();
    let e = String::from_utf8_lossy(&o.stderr);
    assert!(!o.status.success() && e.contains("shallow"), "{e}");
}

#[test]
fn submodules_are_pointers() {
    let w = World::new();
    let a = w.init("a");
    w.commit(&a, "f", "0");
    let there = "1234567890123456789012345678901234567890";
    std::fs::write(a.join(".gitmodules"), "[submodule \"lib\"]\n\tpath = vendor/lib\n\turl = https://example.test/lib.git\n").unwrap();
    w.git(&a, &["add", ".gitmodules"]);
    w.git(&a, &["update-index", "--add", "--cacheinfo", &format!("160000,{there},vendor/lib")]);
    w.git(&a, &["commit", "-q", "-m", "a submodule"]);
    w.push(&a, &["main"]);
    w.same();
    let b = w.clone("b");
    assert!(w.git(&b, &["ls-tree", "-r", "HEAD"]).contains(&format!("160000 commit {there}\tvendor/lib")));
    // It moves, and goes.
    let next = "2234567890123456789012345678901234567890";
    w.git(&b, &["update-index", "--cacheinfo", &format!("160000,{next},vendor/lib")]);
    w.git(&b, &["commit", "-q", "-m", "moved"]);
    w.push(&b, &["main"]);
    w.git(&b, &["rm", "-q", "--cached", "vendor/lib"]);
    w.git(&b, &["commit", "-q", "-m", "gone"]);
    w.push(&b, &["main"]);
    w.same();
    let sent = w.requests();
    assert!(!sent.iter().any(|l| l.contains("example.test")));
}

/// Two clones push to different branches at once, again and again: both go
/// in. To the same branch: one does, and the other is told to fetch.
#[test]
fn pushes_at_the_same_time() {
    let w = World::new();
    let a = w.init("a");
    w.commit(&a, "f", "0");
    w.push(&a, &["main"]);
    let b = w.clone("b");
    for (d, n) in [(&a, "from-a"), (&b, "from-b")] {
        w.git(d, &["checkout", "-q", "-b", n]);
    }
    let at_once = |x: (&Path, &str), y: (&Path, &str)| {
        let mut kids: Vec<_> = [x, y]
            .iter()
            .map(|(d, r)| w.command(true, d, "git", &["push", "origin", r]).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap())
            .collect();
        let y = kids.pop().unwrap().wait_with_output().unwrap();
        let x = kids.pop().unwrap().wait_with_output().unwrap();
        (x, y)
    };
    for i in 0..8 {
        w.commit(&a, "a.txt", &format!("{i}"));
        w.commit(&b, "b.txt", &format!("{i}"));
        let (x, y) = at_once((&a, "from-a"), (&b, "from-b"));
        for o in [x, y] {
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        }
        w.git(&a, &["push", "-q", "bare", "from-a"]);
        w.git(&b, &["push", "-q", "bare", "from-b"]);
    }
    w.same();
    let versions = w.stored();
    assert_eq!(versions, 17);
    let mut both = 0;
    for i in 0..6 {
        for d in [&a, &b] {
            w.git(d, &["fetch", "-q", "origin"]);
            w.git(d, &["checkout", "-q", "-B", "shared", "origin/main"]);
        }
        let ids = [w.commit(&a, "s.txt", &format!("a{i}")), w.commit(&b, "s.txt", &format!("b{i}"))];
        let (x, y) = at_once((&a, "shared:main"), (&b, "shared:main"));
        let ok = [x.status.success(), y.status.success()];
        assert!(ok[0] != ok[1], "one of two: {ok:?}\n{}\n{}", String::from_utf8_lossy(&x.stderr), String::from_utf8_lossy(&y.stderr));
        let (lost, won) = if ok[0] { (&y, &ids[0]) } else { (&x, &ids[1]) };
        let e = String::from_utf8_lossy(&lost.stderr);
        assert!(e.contains("fetch first") || e.contains("non-fast-forward"), "{e}");
        both += usize::from(e.contains("fetch first"));
        w.git(&a, &["fetch", "-q", "origin"]);
        assert_eq!(w.git(&a, &["rev-parse", "origin/main"]), *won);
    }
    assert!(both > 0, "the two pushes never met");
    // Whatever lost may come later.
    w.git(&b, &["fetch", "-q", "origin"]);
    w.git(&b, &["rebase", "-q", "-X", "theirs", "origin/main"]);
    w.git(&b, &["push", "-q", "origin", "shared:main"]);
    w.git(&w.clone("c"), &["fsck", "--full", "--strict"]);
}

/// A push is killed at each request it sends, before the instance has it or
/// after. The pin is whole each time, the other clone can push, and the same
/// push made again finishes it.
#[test]
fn a_push_killed_at_any_request() {
    let w = World::with(|c| c.max_batch_versions = 2);
    let a = w.init("a");
    w.commit(&a, "f", "0");
    w.push(&a, &["main"]);
    let b = w.clone("b");
    let mut cut = 0;
    'steps: for step in 1.. {
        for after in [false, true] {
            let name = format!("k{step}{after}");
            w.git(&a, &["checkout", "-q", "-b", &name, "main"]);
            for i in 0..4 {
                w.commit(&a, &format!("{name}/{i}.txt"), &format!("{name} {i}\n"));
            }
            let from = w.wire.posts.load(Ordering::SeqCst);
            *w.wire.stopped.lock().unwrap() = false;
            *w.wire.stop.lock().unwrap() = Some((from + step, after));
            let mut kid = w.command(true, &a, "git", &["push", "origin", &name]).stderr(Stdio::null()).process_group(0).spawn().unwrap();
            let mut done = false;
            while !*w.wire.stopped.lock().unwrap() && !done {
                done = kid.try_wait().unwrap().is_some();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            *w.wire.stop.lock().unwrap() = None;
            if done {
                assert!(cut >= 10, "stopped at {cut} requests only");
                w.git(&a, &["push", "-q", "bare", &name]);
                break 'steps;
            }
            cut += 1;
            assert!(Command::new("kill").args(["-s", "KILL", "--", &format!("-{}", kid.id())]).status().unwrap().success());
            // The last request is the account's list, after the push itself.
            kid.wait().unwrap();
            // Whole, for the other clone, which moves another branch meanwhile.
            w.commit(&b, "b.txt", &name);
            w.git(&b, &["pull", "-q", "--rebase", "origin", "main"]);
            w.push(&b, &["main"]);
            let seen = w.git(&a, &["ls-remote", "origin", &format!("refs/heads/{name}")]);
            let tip = w.git(&a, &["rev-parse", &name]);
            assert!(seen.is_empty() || seen.starts_with(&tip), "a name moves with the last version: {seen}");
            w.push(&a, &[&name]);
            w.git(&a, &["checkout", "-q", "main"]);
            w.git(&a, &["pull", "-q", "--ff-only", "origin", "main"]);
        }
    }
    w.same();
    // Each commit is one version, however often its push was cut.
    let commits: u64 = w.git(&w.t.path().join("m-pin"), &["rev-list", "--all", "--count"]).parse().unwrap();
    assert_eq!(w.stored(), commits);
}

/// What no name leads to stays until its owner prunes it.
#[test]
fn prune_removes_what_no_name_leads_to_and_nothing_else_does() {
    let w = World::new();
    let a = w.init("a");
    w.commit(&a, "f", "0");
    w.git(&a, &["checkout", "-q", "-b", "dev"]);
    for i in 0..3 {
        w.commit(&a, "secret.txt", &format!("{i}"));
    }
    w.git(&a, &["checkout", "-q", "-b", "gone", "main"]);
    w.commit(&a, "gone.txt", "g");
    w.git(&a, &["checkout", "-q", "main"]);
    w.push(&a, &["main", "dev", "gone"]);
    let pin = w.pin.to_string();
    assert_eq!(w.kunai(&["prune", &pin]), "");
    // A forced push leaves two, a deleted branch one.
    w.git(&a, &["checkout", "-q", "dev"]);
    w.git(&a, &["reset", "-q", "--hard", "HEAD~2"]);
    w.commit(&a, "kept.txt", "k");
    w.push(&a, &["-f", "dev"]);
    w.push(&a, &["--delete", "gone"]);
    assert_eq!(w.stored(), 6);
    let (inst, seed) = (w.inst(), &w.seed);
    let left = names::unreached(&inst, seed, &w.pin).unwrap();
    assert_eq!(left.iter().map(|u| u.n).collect::<Vec<_>>(), [5, 4, 3]);
    // Without a yes nothing goes.
    let o = w.command(true, w.t.path(), "kunai", &["prune", &pin]).stdin(Stdio::null()).output().unwrap();
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stdout).lines().count() == 3);
    assert_eq!(w.stored(), 6);
    let mut kid = w.command(true, w.t.path(), "kunai", &["prune", &pin]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    kid.stdin.take().unwrap().write_all(b"y\n").unwrap();
    let o = kid.wait_with_output().unwrap();
    assert!(o.status.success() && String::from_utf8_lossy(&o.stdout).contains("removed 3 versions"));
    assert_eq!(w.stored(), 3);
    w.same();
    assert_eq!(names::unreached(&inst, seed, &w.pin).unwrap().len(), 0);
    // Pushed again after all: a clone that remembers the version is not
    // misled by it, and numbers are not used twice.
    w.git(&a, &["branch", "gone-again", "gone"]);
    w.push(&a, &["gone-again"]);
    w.same();
    assert_eq!(names::list(&inst, seed, &w.pin, false).unwrap().iter().map(|r| r.n).max(), Some(7));
    // A version that got a name since it was listed is refused as a whole.
    w.push(&a, &["--delete", "gone-again"]);
    let left = names::unreached(&inst, seed, &w.pin).unwrap();
    w.push(&a, &["gone-again"]);
    let e = names::prune(&inst, seed, &w.pin, &left).unwrap_err().to_string();
    assert!(e.contains("still leads"), "{e}");
    w.same();
}

/// The default branch becomes one that was last changed before a re-key:
/// what is published on it afterwards is out of reach of the old key.
#[test]
fn a_default_branch_from_before_a_rekey() {
    use kunai_core::access::{Access, Shared};
    use kunai_core::fetch::{Source, Which, at};
    let w = World::new();
    let a = w.init("a");
    w.commit(&a, "team/plan.txt", "0\n");
    w.git(&a, &["branch", "old"]);
    w.push(&a, &["main", "old"]);
    let inst = w.inst();
    let top = |name: Option<&str>| {
        let v = at(&inst, &w.pin, Which::Latest, 0).unwrap().version;
        let owner = Access::Owner { seed: w.seed.clone(), index: 3 };
        let key = match name {
            None => {
                return Access::Shared(Shared {
                    key: owner.root_key(&v).unwrap(),
                    name: None,
                    route: vec![],
                    version: None,
                    follow: None,
                    fork: false,
                    forked: None,
                });
            }
            Some(p) => owner.find(&mut |c| inst.block(c), &v, p).unwrap().unwrap(),
        };
        Access::Shared(Shared {
            name: Some(key.child.entry.name.clone()),
            key: key.child.key,
            route: key.route,
            version: None,
            follow: None,
            fork: false,
            forked: None,
        })
    };
    let opens = |x: &Access| {
        let v = at(&inst, &w.pin, Which::Latest, 0).unwrap().version;
        matches!(x.top(&mut |c| inst.block(c), &v), Ok(Some(_)))
    };
    let (whole, team) = (top(None), top(Some("team")));
    let quiet: &(dyn Fn(usize, usize, u64, u64) + Sync) = &|_, _, _, _| {};
    kunai_cli::rekey::rekey(&inst, &w.seed, &w.pin, "team", quiet).unwrap();
    kunai_cli::rekey::rekey(&inst, &w.seed, &w.pin, "", quiet).unwrap();
    names::set_default(&inst, &w.seed, &w.pin, "old").unwrap();
    // By the app's way of changing files, not by git.
    repo::apply_changes(&inst, &w.seed, &w.pin, None, &[("note.txt".into(), Some(repo::FileNode::File { data: b"n\n".to_vec(), exec: false }))], quiet)
        .unwrap();
    assert!(!opens(&whole) && !opens(&team), "an old key opens a version made after the re-key");
    // And by git, on the same branch, in a clone.
    let b = w.clone("b");
    assert_eq!(std::fs::read(b.join("note.txt")).unwrap(), b"n\n");
    w.commit(&b, "note.txt", "2\n");
    w.git(&b, &["push", "-q", "origin", "HEAD:old"]);
    assert!(!opens(&whole) && !opens(&team));
    // A share link made now opens it, though what came before is older.
    let l = share::create(&inst, &w.seed, &w.pin, &Ask::default()).unwrap();
    let o = w.run(false, w.t.path(), &["clone", "-q", &l.link.replacen("http://", "kunai://", 1), "r"]);
    assert!(o.ok, "{}", o.err);
    assert_eq!(std::fs::read(w.t.path().join("r/note.txt")).unwrap(), b"2\n");
}

/// Whoever clones by a share link gets the branch it follows, and learns of
/// no other name.
#[test]
fn a_share_link_shows_one_branch() {
    let w = World::new();
    let a = w.init("a");
    w.commit(&a, "f", "0");
    w.git(&a, &["checkout", "-q", "-b", "hidden-zebra"]);
    w.commit(&a, "h", "1");
    w.push(&a, &["main", "hidden-zebra"]);
    let l = share::create(&w.inst(), &w.seed, &w.pin, &Ask::default()).unwrap();
    let from = l.link.replacen("http://", "kunai://", 1);
    let o = w.run(false, w.t.path(), &["ls-remote", &from]);
    assert!(o.ok && o.out.lines().count() == 2 && !o.out.contains("zebra"), "{}\n{}", o.out, o.err);
    let o = w.run(false, w.t.path(), &["clone", "-q", &from, "r"]);
    assert!(o.ok, "{}", o.err);
    let r = w.t.path().join("r");
    assert_eq!(w.git(&r, &["rev-parse", "HEAD"]), w.git(&a, &["rev-parse", "main"]));
    let o = w.run(false, &r, &["push", "origin", "main:x"]);
    assert!(!o.ok && o.err.contains("only be read"), "{}", o.err);
}

/// A pin that is a single file has one branch.
#[test]
fn a_single_file_pin_has_one_branch() {
    let w = World::new();
    let inst = w.inst();
    let p = kunai_cli::publish_new(&inst, &w.seed, b"one\n", kunai_core::lang::meta_for("text", None), &[]).unwrap();
    let from = format!("kunai://{}/{}", w.base.trim_start_matches("http://"), p.pin);
    w.git(w.t.path(), &["clone", "-q", &from, "s"]);
    let s = w.t.path().join("s");
    std::fs::write(s.join("pin.txt"), "two\n").unwrap();
    w.git(&s, &["commit", "-q", "-am", "two"]);
    for name in ["main:dev", "main:refs/tags/v1"] {
        let o = w.run(true, &s, &["push", "origin", name]);
        assert!(!o.ok && o.err.contains("one branch"), "{}", o.err);
    }
    w.git(&s, &["push", "-q", "origin", "main"]);
    // A merge is kept as it is.
    w.git(&s, &["checkout", "-q", "-b", "other", "HEAD~1"]);
    std::fs::write(s.join("pin.txt"), "three\n").unwrap();
    w.git(&s, &["commit", "-q", "-am", "three"]);
    w.git(&s, &["checkout", "-q", "main"]);
    w.git(&s, &["merge", "-q", "--no-edit", "-X", "theirs", "other"]);
    w.git(&s, &["push", "-q", "origin", "main"]);
    w.git(w.t.path(), &["clone", "-q", &from, "s2"]);
    let s2 = w.t.path().join("s2");
    assert_eq!(w.git(&s2, &["log", "--format=%H"]), w.git(&s, &["log", "--format=%H"]));
    w.git(&s2, &["fsck", "--full", "--strict"]);
}

/// `kunai new` gives the address to push an existing repository to. It
/// takes nothing: until something is pushed there it is the same again.
#[test]
fn an_existing_repository_goes_to_a_new_pin() {
    let w = World::new();
    w.git(w.t.path(), &["init", "-q", "-b", "master", "a"]);
    let a = w.t.path().join("a");
    w.commit(&a, "f", "0");
    w.commit(&a, "f", "1");
    w.git(&a, &["tag", "v1"]);
    let to = w.kunai(&["new"]);
    assert!(to.starts_with(&format!("kunai://{}/k51", w.base.trim_start_matches("http://"))), "{to}");
    assert_eq!(w.kunai(&["new"]), to);
    w.git(&a, &["remote", "add", "origin", &to]);
    w.git(&a, &["push", "-q", "origin", "--all"]);
    w.git(&a, &["push", "-q", "origin", "--tags"]);
    assert_ne!(w.kunai(&["new"]), to);
    let names = |of: &str| w.git(w.t.path(), &["ls-remote", "--heads", "--tags", of]);
    assert_eq!(names(&to), names(a.to_str().unwrap()));
    assert!(w.kunai(&["pins"]).contains(to.rsplit('/').next().unwrap()), "it is in the account's list");
}

fn status(url: &str) -> (u16, String) {
    let r = reqwest::blocking::Client::builder().no_proxy().build().unwrap().get(url).send().unwrap();
    (r.status().as_u16(), r.text().unwrap())
}

/// Every kind of link, for the pin and for a path, by `curl`, by `kunai get`
/// and by git, and no name in anything that is sent.
#[test]
fn links_follow_a_branch_a_tag_or_a_version() {
    let w = World::new();
    let a = w.init("a");
    w.commit(&a, "d/f", "main 1");
    w.git(&a, &["checkout", "-q", "-b", "topic-zebra"]);
    w.commit(&a, "d/f", "topic 2");
    w.git(&a, &["tag", "-a", "-m", "x", "rel-okapi"]);
    w.commit(&a, "d/f", "topic 3");
    w.git(&a, &["checkout", "-q", "main"]);
    w.commit(&a, "d/f", "main 4");
    w.push(&a, &["main", "topic-zebra", "rel-okapi"]);
    let pin = w.pin.to_string();
    let n = |b: &str| {
        w.kunai(&["--json", "branches", &pin]).parse::<serde_json::Value>().unwrap().as_array().unwrap().iter().find(|r| r["name"] == b).unwrap()["n"]
            .to_string()
    };
    let (n_topic, n_main) = (n("topic-zebra"), n("main"));
    w.requests();
    let link = |args: &[&str]| w.kunai(&[&["share", &pin][..], args].concat());
    let read = |l: &str, whole: bool| {
        let by_curl = status(&format!("{l}/raw/{}f", if whole { "d/" } else { "" }));
        assert_eq!(by_curl.0, 200, "{l}: {}", by_curl.1);
        let o = w.command(false, w.t.path(), "kunai", &["get", &format!("{l}/files/{}f", if whole { "d/" } else { "" })]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&o.stdout), by_curl.1, "{}", String::from_utf8_lossy(&o.stderr));
        by_curl.1
    };
    let kinds: [&[&str]; 4] = [&[], &["--branch", "topic-zebra"], &["--tag", "rel-okapi"], &["--version", &n_topic]];
    let mut links = vec![];
    for k in kinds {
        links.push((link(k), link(&[&["d"], k].concat())));
    }
    let show = |links: &[(String, String)]| links.iter().map(|(all, d)| (read(all, true), read(d, false))).collect::<Vec<_>>();
    let both = |s: &str| (s.to_string(), s.to_string());
    assert_eq!(show(&links), [both("main 4"), both("topic 3"), both("topic 2"), both("topic 3")]);
    // They move with what they follow.
    w.git(&a, &["checkout", "-q", "topic-zebra"]);
    let tip = w.commit(&a, "d/f", "topic 5");
    w.git(&a, &["tag", "-f", "rel-okapi"]);
    w.push(&a, &["-f", "topic-zebra", "rel-okapi"]);
    assert_eq!(show(&links), [both("main 4"), both("topic 5"), both("topic 5"), both("topic 3")]);
    // By number only what the branch followed leads to.
    assert_eq!(status(&format!("{}/v/{n_topic}/raw/d/f", links[1].0)), (200, "topic 3".into()));
    assert_eq!(status(&format!("{}/v/{n_main}/raw/d/f", links[1].0)).0, 404);
    let o = w.command(false, w.t.path(), "kunai", &["get", &format!("{}/v/{n_main}/files/d/f", links[1].0)]).output().unwrap();
    assert!(!o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
    // git: the one branch, under its own name; a tag's link has the tag.
    let from = |l: &str| l.replacen("http://", "kunai://", 1);
    let o = w.run(false, w.t.path(), &["ls-remote", &from(&links[1].0)]);
    assert!(o.ok && o.out.contains(&format!("{tip}\trefs/heads/topic-zebra")) && !o.out.contains("main") && !o.out.contains("okapi"), "{}{}", o.out, o.err);
    let o = w.run(false, w.t.path(), &["clone", "-q", &from(&links[1].0), "r"]);
    assert!(o.ok, "{}", o.err);
    let o = w.run(false, w.t.path(), &["ls-remote", &from(&links[2].0)]);
    assert!(o.ok && o.out.contains("okapi") && !o.out.contains("zebra"), "{}{}", o.out, o.err);
    // The owner's list says what each follows.
    let list = w.kunai(&["links", &pin]);
    for want in ["(topic-zebra)", "(tags/rel-okapi)", "(one version)"] {
        assert_eq!(list.matches(want).count(), 2, "{want}: {list}");
    }
    // What a link follows is deleted: it answers like any that has ended.
    w.push(&a, &["--delete", "topic-zebra", "rel-okapi"]);
    let ended = status(&format!("{}/s/{}", w.base, kunai_core::util::b64url(&[7; 32])));
    assert_eq!(ended.0, 404);
    for (all, d) in &links[1..3] {
        for l in [all, d] {
            assert_eq!(status(l), ended);
            assert_eq!(status(&format!("{l}/v/{n_topic}")).0, 404);
            let o = w.command(false, w.t.path(), "kunai", &["get", l]).output().unwrap();
            assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("may have expired"), "{}", String::from_utf8_lossy(&o.stderr));
        }
    }
    assert_eq!((read(&links[0].0, true), read(&links[3].0, true)), ("main 4".into(), "topic 3".into()));
    // Made again, the name works again.
    w.push(&a, &["topic-zebra"]);
    assert_eq!(read(&links[1].1, false), "topic 5");
    w.never_said(&["zebra", "okapi"]);
}

/// `get`, `history` and `verify` at a branch, a tag or a version.
#[test]
fn commands_take_a_branch_a_tag_or_a_version() {
    let w = World::new();
    let a = w.init("a");
    w.commit(&a, "f", "1");
    w.git(&a, &["checkout", "-q", "-b", "topic-zebra"]);
    w.commit(&a, "f", "2");
    w.git(&a, &["tag", "rel-okapi"]);
    w.commit(&a, "f", "3");
    w.push(&a, &["main", "topic-zebra", "rel-okapi"]);
    let pin = format!("{}/p/{}", w.base, w.pin);
    let file = format!("{pin}/files/f");
    assert_eq!(w.kunai(&["get", &file]), "1");
    assert_eq!(w.kunai(&["get", &file, "--branch", "topic-zebra"]), "3");
    assert_eq!(w.kunai(&["get", &file, "--tag", "rel-okapi"]), "2");
    assert_eq!(w.kunai(&["get", &file, "--version", "2"]), "2");
    // A number is one version, whatever branch it is on.
    assert_eq!(w.kunai(&["get", &format!("{pin}/v/3/files/f")]), "3");
    let lines = |args: &[&str]| w.kunai(&[&["history", &pin][..], args].concat()).lines().count();
    assert_eq!((lines(&[]), lines(&["--branch", "topic-zebra"]), lines(&["--tag", "rel-okapi"]), lines(&["--version", "2"])), (1, 3, 2, 2));
    assert!(w.kunai(&["verify", &pin, "--branch", "topic-zebra"]).contains("3 versions, each signed and linked"));
    let fails = |args: &[&str]| {
        let o = w.command(true, w.t.path(), "kunai", args).output().unwrap();
        assert!(!o.status.success());
        String::from_utf8_lossy(&o.stderr).to_string()
    };
    assert!(fails(&["get", &file, "--branch", "nope"]).contains("no branch nope"));
    assert!(fails(&["get", &file, "--tag", "a", "--branch", "b"]).contains("cannot be used with"));
    let l = w.kunai(&["share", &pin]);
    assert!(fails(&["get", &l, "--branch", "topic-zebra"]).contains("need a pin of yours"));
    w.never_said(&["zebra", "okapi"]);
}

/// A link to a branch that has not moved since a re-key: the branch gets the
/// new keys first, so that the link also opens what is pushed to it later.
#[test]
fn a_link_to_a_branch_from_before_a_rekey() {
    let w = World::new();
    let a = w.init("a");
    w.commit(&a, "d/f", "1");
    w.git(&a, &["checkout", "-q", "-b", "old"]);
    w.commit(&a, "d/f", "2");
    w.push(&a, &["main", "old"]);
    let pin = w.pin.to_string();
    let before = w.kunai(&["share", &pin, "d", "--branch", "old"]);
    w.kunai(&["rekey", &pin]);
    assert_eq!(status(&format!("{before}/raw/f")).0, 404);
    let (all, d) = (w.kunai(&["share", &pin, "--branch", "old"]), w.kunai(&["share", &pin, "d", "--branch", "old"]));
    let read = || (status(&format!("{all}/raw/d/f")), status(&format!("{d}/raw/f")));
    assert_eq!(read(), ((200, "2".into()), (200, "2".into())));
    w.git(&a, &["pull", "-q", "--ff-only", "origin", "old"]);
    w.commit(&a, "d/f", "3");
    w.git(&a, &["push", "-q", "origin", "old"]);
    assert_eq!(read(), ((200, "3".into()), (200, "3".into())));
    w.git(&w.clone("c"), &["fsck", "--full", "--strict"]);
}

/// Every commit that kunai adds of its own accord is announced as it is made,
/// and says in git's own log that no person wrote it, and why it is there.
#[test]
fn a_commit_kunai_adds_is_announced_and_signed_as_its_own() {
    let w = World::new();
    let a = w.init("a");
    w.commit(&a, "f", "1");
    w.git(&a, &["branch", "old"]);
    w.git(&a, &["branch", "older"]);
    w.push(&a, &["main", "old", "older"]);
    let pin = w.pin.to_string();
    let kunai = |args: &[&str]| {
        let o = w.command(true, w.t.path(), "kunai", args).stdin(Stdio::null()).output().unwrap();
        assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stderr).into_owned()
    };
    let says = |said: &str, branch: &str| {
        assert!(said.contains(&format!("kunai added a commit of its own to {branch}")) && said.contains("re-key"), "{said}");
    };
    says(&kunai(&["rekey", &pin]), "main");
    says(&kunai(&["share", &pin, "--branch", "old"]), "old");
    says(&kunai(&["branches", &pin, "--default", "older"]), "older");
    // Once is enough, and nothing is said when nothing was added.
    for again in [&["share", &pin, "--branch", "old"][..], &["branches", &pin, "--default", "main"]] {
        assert!(!kunai(again).contains("of its own"));
    }
    let c = w.clone("c");
    for branch in ["main", "old", "older"] {
        let log = |f: &str| w.git(&c, &["log", "-1", &format!("--format={f}"), &format!("origin/{branch}")]);
        assert_eq!((log("%an"), log("%cn")), ("kunai (automatic)".into(), "kunai (automatic)".into()), "{branch}");
        assert_eq!(log("%s"), "Re-key: the same files under new keys", "{branch}");
        let why = log("%b").replace('\n', " ");
        assert!(why.contains("kunai made this commit, not a person") && why.contains("re-keyed"), "{why}");
        assert_eq!(w.git(&c, &["diff", "--stat", &format!("origin/{branch}~1"), &format!("origin/{branch}")]), "");
        assert_eq!(log("%an %P").split(' ').count(), 3, "it has the branch's last commit as its one parent");
    }
}

/// What a version changed is told against its parents, not against the
/// number before its own.
#[test]
fn changes_are_against_the_parent() {
    let w = World::new();
    let a = w.init("a");
    w.commit(&a, "f", "1");
    w.push(&a, &["main"]);
    w.git(&a, &["checkout", "-q", "-b", "topic"]);
    w.commit(&a, "f", "2");
    w.push(&a, &["topic"]);
    w.git(&a, &["checkout", "-q", "main"]);
    w.commit(&a, "g", "3");
    w.push(&a, &["main"]);
    w.git(&a, &["merge", "-q", "--no-edit", "topic"]);
    w.push(&a, &["main"]);
    let pin = w.pin.to_string();
    let h: serde_json::Value = w.kunai(&["--json", "history", &pin, "--path", "f"]).parse().unwrap();
    let h: Vec<_> = h.as_array().unwrap().iter().map(|e| (e["n"].as_u64().unwrap(), e["change"].as_str().unwrap())).collect();
    assert_eq!(h, [(1, "added"), (2, "modified"), (3, "unchanged"), (4, "unchanged")]);
    let diff = |args: &[&str]| w.kunai(&[&["diff", &pin, "--name-only"][..], args].concat());
    assert_eq!(diff(&["--version", "3"]), "A\tg");
    assert_eq!(diff(&["--branch", "topic"]), "M\tf");
    // A merge against its first parent, as git shows it with -m.
    assert_eq!(diff(&[]), "M\tf");
    assert_eq!(diff(&["--from", "2", "--to", "3"]), "M\tf\nA\tg");
}

/// Trees that old tools wrote: a folder's mode with a zero in front, and a
/// file its group may write. Many repositories have some in their history.
#[test]
fn modes_that_old_tools_wrote() {
    use std::io::Write;
    let w = World::new();
    let a = w.init("a");
    let object = |kind: &str, body: &[u8]| {
        let mut p = w
            .command(true, &a, "git", &["hash-object", "-w", "-t", kind, "--literally", "--stdin"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        p.stdin.take().unwrap().write_all(body).unwrap();
        String::from_utf8(p.wait_with_output().unwrap().stdout).unwrap().trim().to_string()
    };
    let tree = |entries: &[(&str, &str, &str)]| {
        let mut b = vec![];
        for (mode, name, id) in entries {
            b.extend(format!("{mode} {name}\0").bytes());
            b.extend(kunai_core::git::parse_oid(id).unwrap());
        }
        object("tree", &b)
    };
    let (f, g) = (object("blob", b"f\n"), object("blob", b"g\n"));
    let sub = tree(&[("100664", "f", &f)]);
    let trees = [
        tree(&[("040000", "d", &sub), ("40000", "e", &sub)]),
        // The mode stays as something in the folder changes; then only modes change.
        tree(&[("040000", "d", &tree(&[("100664", "f", &g)])), ("40000", "e", &sub)]),
        tree(&[("40000", "d", &tree(&[("100664", "f", &g)])), ("040000", "e", &tree(&[("100644", "f", &f)]))]),
    ];
    let mut tip = String::new();
    for t in &trees {
        let mut args = vec!["commit-tree", t.as_str(), "-m", "x"];
        if !tip.is_empty() {
            args.extend(["-p", &tip]);
        }
        tip = w.git(&a, &args);
    }
    w.push(&a, &[&format!("{tip}:refs/heads/main")]);
    let c = w.clone("c");
    assert_eq!(w.git(&c, &["rev-parse", "HEAD"]), tip);
    assert_eq!(w.git(&c, &["log", "--format=%T", "--reverse"]).lines().collect::<Vec<_>>(), trees);
    // git's own word on it: a warning about each, and nothing else.
    w.git(&c, &["fsck", "--full"]);
    // A commit made with today's git goes on top.
    let next = w.commit(&c, "d/new", "x");
    w.git(&c, &["push", "-q", "origin", "main"]);
    assert_eq!(w.git(&w.clone("c2"), &["rev-parse", "HEAD"]), next);
}

/// The push of docs/examples/kunai-mirror.yml, as it is written there, from
/// a checkout as GitHub's action leaves it: branches under `origin`, tags
/// beside them, and a runner that knows nothing from before.
#[test]
fn the_mirroring_example_mirrors() {
    let yml = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/examples/kunai-mirror.yml")).unwrap();
    let push = yml.lines().map(str::trim).find(|l| l.starts_with("git push")).unwrap();
    let w = World::new();
    let hub = w.init("hub");
    w.commit(&hub, "a.txt", "1\n");
    w.git(&hub, &["tag", "-a", "-m", "one", "v1"]);
    w.git(&hub, &["checkout", "-qb", "dev"]);
    w.commit(&hub, "b.txt", "1\n");
    w.git(&hub, &["branch", "old"]);
    w.git(&hub, &["checkout", "-q", "main"]);
    let mut runs = 0;
    let mut mirror = |ok: bool| {
        runs += 1;
        let d = w.t.path().join(format!("runner{runs}"));
        w.git(w.t.path(), &["init", "-q", d.to_str().unwrap()]);
        w.git(&d, &["remote", "add", "origin", hub.to_str().unwrap()]);
        w.git(&d, &["fetch", "-q", "origin", "+refs/heads/*:refs/remotes/origin/*", "+refs/tags/*:refs/tags/*"]);
        // Newer versions of git leave this one too.
        w.git(&d, &["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"]);
        let mut c = w.command(true, &d, "bash", &["-e", "-c", push]);
        let o = c.env("KUNAI_PIN", w.url()).env("KUNAI_CONFIG_DIR", d.join("config")).output().unwrap();
        assert_eq!(o.status.success(), ok, "{}", String::from_utf8_lossy(&o.stderr));
    };
    let names = |of: &str| -> Vec<String> {
        let o = w.git(&hub, &["ls-remote", of]);
        o.lines().filter(|l| !l.ends_with("HEAD")).map(Into::into).collect()
    };
    let here = hub.to_str().unwrap().to_string();
    mirror(true);
    assert_eq!(names(&w.url()), names(&here));

    // More work, a branch rewritten, one deleted, a tag moved and one gone.
    w.commit(&hub, "a.txt", "2\n");
    w.git(&hub, &["tag", "-f", "v1"]);
    w.git(&hub, &["branch", "-D", "old"]);
    w.git(&hub, &["checkout", "-q", "dev"]);
    w.git(&hub, &["reset", "-q", "--hard", "HEAD~1"]);
    w.commit(&hub, "b.txt", "other\n");
    mirror(true);
    assert_eq!(names(&w.url()), names(&here));

    // The default branch rewritten: refused, and the rest goes on.
    w.git(&hub, &["checkout", "-q", "main"]);
    let before = w.git(&hub, &["rev-parse", "main"]);
    w.git(&hub, &["reset", "-q", "--hard", "HEAD~1"]);
    w.commit(&hub, "a.txt", "3\n");
    w.git(&hub, &["branch", "new"]);
    mirror(false);
    assert!(names(&w.url()).contains(&format!("{before}\trefs/heads/main")));
    assert!(names(&w.url()).iter().any(|l| l.ends_with("refs/heads/new")));
    // As docs/mirroring.md says to do when it was meant.
    w.kunai(&["branches", &w.url(), "--default", "new"]);
    mirror(true);
    w.kunai(&["branches", &w.url(), "--default", "main"]);
    mirror(true);
    assert_eq!(names(&w.url()), names(&here));
}
