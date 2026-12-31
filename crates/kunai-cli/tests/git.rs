//! Real git against a real kunai-server in-process, through the
//! git-remote-kunai binary: clone, fetch and push, with every object
//! checked against objects git makes itself. With KUNAI_TEST_KUBO and
//! KUNAI_TEST_GATEWAY set, clones from Kubo's gateway are compared too.
//!
//! Longer than 1,000 lines on purpose: each file of tests is a program of its own
//! to link and has its helpers here, and the gates name tests by their file.

use kunai_cli::Instance;
use kunai_cli::open::{DEAD_LINK, PRIVATE, Reader};
use kunai_cli::repo::{self, FileNode};
use kunai_cli::share::{self, Ask, NewLink};
use kunai_core::fetch::Which;
use kunai_core::keys::Seed;
use kunai_core::pinid::PinId;
use kunai_server::{AppState, Config};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

// ------------------------------------------------------------------ server

struct Srv {
    /// What clients talk to: the server, or the recording relay before it.
    base: String,
    _state: AppState,
    cfg: Config,
    /// Every byte clients sent, when started with `record`.
    log: Option<Arc<Mutex<Vec<u8>>>>,
    _dir: tempfile::TempDir,
    _turn: Option<std::sync::MutexGuard<'static, ()>>,
}

fn config_dir() -> PathBuf {
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    let d = DIR.get_or_init(|| tempfile::tempdir().unwrap());
    // SAFETY: the same value every time, set before any request.
    unsafe { std::env::set_var("KUNAI_CONFIG_DIR", d.path()) };
    d.path().to_path_buf()
}

/// Every server in this file shares the one Kubo that KUNAI_TEST_KUBO names,
/// and one server's garbage collection there deletes blocks another has put
/// but not pinned yet. An instance has its node to itself, so tests that use
/// Kubo take turns; without it they run side by side.
fn turn() -> Option<std::sync::MutexGuard<'static, ()>> {
    static KUBO: std::sync::Mutex<()> = std::sync::Mutex::new(());
    std::env::var_os("KUNAI_TEST_KUBO").map(|_| KUBO.lock().unwrap_or_else(|e| e.into_inner()))
}

fn start(record: bool, tweak: impl FnOnce(&mut Config)) -> Srv {
    let _turn = turn();
    config_dir();
    let _ = tracing_subscriber::fmt().with_test_writer().with_max_level(tracing::Level::WARN).try_init();
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::for_tests(dir.path().to_str().unwrap(), std::env::var("KUNAI_TEST_KUBO").ok());
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let server_addr = l.local_addr().unwrap();
    // With `record`, clients reach the server through a relay that keeps a
    // copy of every byte they send; the server's public URL is the relay's.
    let (base, log) = if record {
        let relay = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", relay.local_addr().unwrap());
        let log = Arc::new(Mutex::new(Vec::new()));
        let log2 = log.clone();
        std::thread::spawn(move || {
            for c in relay.incoming() {
                let Ok(c) = c else { continue };
                let log = log2.clone();
                std::thread::spawn(move || {
                    let Ok(s) = std::net::TcpStream::connect(server_addr) else {
                        return;
                    };
                    let (mut cr, mut sw) = (c.try_clone().unwrap(), s.try_clone().unwrap());
                    let t = std::thread::spawn(move || {
                        let mut buf = [0u8; 65536];
                        loop {
                            match cr.read(&mut buf) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => {
                                    log.lock().unwrap().extend_from_slice(&buf[..n]);
                                    if sw.write_all(&buf[..n]).is_err() {
                                        break;
                                    }
                                }
                            }
                        }
                        let _ = sw.shutdown(std::net::Shutdown::Write);
                    });
                    let (mut sr, mut cw) = (s, c);
                    let _ = std::io::copy(&mut sr, &mut cw);
                    let _ = cw.shutdown(std::net::Shutdown::Write);
                    let _ = t.join();
                });
            }
        });
        (base, Some(log))
    } else {
        (format!("http://{server_addr}"), None)
    };
    cfg.public_url = base.clone();
    tweak(&mut cfg);
    let c = cfg.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async move {
            let st = AppState::open(c).await.unwrap();
            tx.send(st.clone()).unwrap();
            let l = tokio::net::TcpListener::from_std(l).unwrap();
            kunai_server::serve(l, st).await.unwrap();
        });
    });
    let state = rx.recv().unwrap();
    Srv { base, _state: state, cfg, log, _dir: dir, _turn }
}

fn no_progress(_: usize, _: usize, _: u64, _: u64) {}

// ------------------------------------------------------------------ git

/// Who runs git: someone without a key, the owner (`KUNAI_SEED`), and extra
/// environment.
#[derive(Clone, Default)]
struct Who {
    seed: Option<String>,
    env: Vec<(String, String)>,
}

impl Who {
    fn reader() -> Self {
        Who::default()
    }
    fn owner(seed: &Seed) -> Self {
        Who { seed: Some(seed.to_text()), env: vec![] }
    }
    fn with(mut self, k: &str, v: &str) -> Self {
        self.env.push((k.into(), v.into()));
        self
    }
}

fn helper_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_git-remote-kunai")).parent().unwrap().to_path_buf()
}

struct Out {
    ok: bool,
    stdout: String,
    stderr: String,
}

fn git_in(dir: &Path, who: &Who, args: &[&str]) -> Out {
    // Each run gets its own kunai config directory: no key file, no
    // remembered sequences shared with the test process.
    static CFG: OnceLock<tempfile::TempDir> = OnceLock::new();
    let cfg = CFG.get_or_init(|| tempfile::tempdir().unwrap());
    let home = cfg.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let path = format!("{}:{}", helper_dir().display(), std::env::var("PATH").unwrap_or_default());
    let mut c = Command::new("git");
    c.current_dir(dir)
        .args(args)
        .env_clear()
        .env("PATH", path)
        .env("HOME", &home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        // git tidies up after a fetch, and does not wait for that: the next command, such as
        // fsck, would find packs that are being replaced.
        .envs([("GIT_CONFIG_COUNT", "2"), ("GIT_CONFIG_KEY_0", "maintenance.autoDetach"), ("GIT_CONFIG_VALUE_0", "false")])
        .envs([("GIT_CONFIG_KEY_1", "gc.autoDetach"), ("GIT_CONFIG_VALUE_1", "false")])
        .env("KUNAI_CONFIG_DIR", cfg.path().join(format!("kunai-{}", who.seed.is_some())))
        .env("GIT_AUTHOR_NAME", "A U Thor")
        .env("GIT_AUTHOR_EMAIL", "author@example.test")
        .env("GIT_COMMITTER_NAME", "C O Mitter")
        .env("GIT_COMMITTER_EMAIL", "committer@example.test")
        .env("GIT_TERMINAL_PROMPT", "0");
    if let Some(s) = &who.seed {
        c.env("KUNAI_SEED", s);
    }
    for (k, v) in &who.env {
        c.env(k, v);
    }
    let o = c.output().unwrap();
    Out { ok: o.status.success(), stdout: String::from_utf8_lossy(&o.stdout).into(), stderr: String::from_utf8_lossy(&o.stderr).into() }
}

#[track_caller]
fn git(dir: &Path, who: &Who, args: &[&str]) -> String {
    let o = git_in(dir, who, args);
    assert!(o.ok, "git {args:?} failed:\n{}\n{}", o.stdout, o.stderr);
    o.stdout.trim().to_string()
}

fn url(srv: &Srv, pin: &PinId) -> String {
    format!("kunai://{}/{pin}", srv.base.trim_start_matches("http://"))
}

/// A new share link for the whole pin.
fn share_all(srv: &Srv, seed: &Seed, pin: &PinId) -> NewLink {
    share::create(&Instance::new(&srv.base), seed, pin, &Ask::default()).unwrap()
}

/// A share link as a git remote.
fn remote(l: &NewLink) -> String {
    l.link.replacen("http://", "kunai://", 1)
}

/// The token in a share link: what no message and no request may hold.
fn token(l: &NewLink) -> &str {
    l.link.rsplit_once("/s/").unwrap().1
}

fn clone_url(url: &str, who: &Who) -> (tempfile::TempDir, PathBuf) {
    let t = tempfile::tempdir().unwrap();
    git(t.path(), who, &["clone", "-q", url, "r"]);
    let d = t.path().join("r");
    (t, d)
}

/// A clone from the pin's own address, for its owner.
fn clone(srv: &Srv, pin: &PinId, who: &Who) -> (tempfile::TempDir, PathBuf) {
    clone_url(&url(srv, pin), who)
}

/// A clone by someone without the seed, from a new share link.
fn clone_shared(srv: &Srv, seed: &Seed, pin: &PinId) -> (tempfile::TempDir, PathBuf) {
    clone_url(&remote(&share_all(srv, seed, pin)), &Who::reader())
}

/// Commit IDs of HEAD's history, newest first.
fn log(dir: &Path) -> Vec<String> {
    git(dir, &Who::reader(), &["log", "--format=%H"]).lines().map(String::from).collect()
}

/// The checked-out files, as git itself would store them: a new
/// repository built from the working tree by git must have the same tree.
fn rebuilt_tree(dir: &Path) -> String {
    let t = tempfile::tempdir().unwrap();
    let w = Who::reader();
    git(t.path(), &w, &["init", "-q", "x"]);
    let x = t.path().join("x");
    git(dir, &w, &["--work-tree", x.to_str().unwrap(), "checkout", "HEAD", "--", "."]);
    git(&x, &w, &["add", "-A"]);
    git(&x, &w, &["write-tree"])
}

/// Bytes that do not compress: limits and sizes count what is stored.
fn noise(n: usize) -> Vec<u8> {
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    let mut step = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 32) as u32
    };
    std::iter::repeat_with(|| step().to_le_bytes()).flatten().take(n).collect()
}

fn sample(dirs: usize, per: usize, tag: &str) -> BTreeMap<String, FileNode> {
    let mut m = BTreeMap::new();
    for d in 0..dirs {
        for f in 0..per {
            m.insert(format!("d{d}/sub/f{f}.txt"), FileNode::File { data: format!("{tag} {d}/{f}\n").into_bytes(), exec: false });
        }
    }
    let big = noise(2 * (1 << 20) + 12345);
    m.insert("assets/big.bin".into(), FileNode::File { data: big, exec: false });
    m.insert("bin/run.sh".into(), FileNode::File { data: b"#!/bin/sh\necho hi\n".to_vec(), exec: true });
    m.insert("latest".into(), FileNode::Symlink(b"d0/sub/f0.txt".to_vec()));
    m.insert("README.md".into(), FileNode::File { data: format!("# {tag}\n").into_bytes(), exec: false });
    m
}

fn publish(inst: &Instance, seed: &Seed, files: &BTreeMap<String, FileNode>) -> PinId {
    let p = repo::publish_tree_new(inst, seed, Some("repo".into()), false, &|root| repo::build_files(files, root), &no_progress).unwrap();
    PinId::parse(&p.published.pin).unwrap()
}

fn change(inst: &Instance, seed: &Seed, pin: &PinId, path: &str, data: &[u8]) {
    repo::apply_changes(inst, seed, pin, Some("change".into()), &[(path.into(), Some(FileNode::File { data: data.to_vec(), exec: false }))], &no_progress)
        .unwrap();
}

fn head_seq(inst: &Instance, pin: &PinId) -> u64 {
    kunai_core::fetch::latest(inst, pin, kunai_cli::now()).unwrap().0.seq
}

fn latest_n(inst: &Instance, pin: &PinId) -> u64 {
    kunai_core::fetch::latest(inst, pin, kunai_cli::now()).unwrap().0.latest_n
}

// ------------------------------------------------------------------ clone and fetch

#[test]
fn clone_and_fetch_a_repository() {
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let files = sample(3, 4, "v1");
    let pin = publish(&inst, &seed, &files);

    let (_t, d) = clone_shared(&srv, &seed, &pin);
    assert_eq!(std::fs::read(d.join("d1/sub/f2.txt")).unwrap(), b"v1 1/2\n");
    assert_eq!(std::fs::read_link(d.join("latest")).unwrap(), Path::new("d0/sub/f0.txt"));
    let FileNode::File { data: big, .. } = &files["assets/big.bin"] else { panic!() };
    assert_eq!(&std::fs::read(d.join("assets/big.bin")).unwrap(), big);
    use std::os::unix::fs::PermissionsExt;
    assert!(std::fs::metadata(d.join("bin/run.sh")).unwrap().permissions().mode() & 0o111 != 0);
    git(&d, &Who::reader(), &["fsck", "--full", "--strict"]);
    // The objects are exactly git's.
    assert_eq!(rebuilt_tree(&d), git(&d, &Who::reader(), &["rev-parse", "HEAD^{tree}"]));
    let v1 = log(&d);
    assert_eq!(v1.len(), 1);
    assert_eq!(git(&d, &Who::reader(), &["rev-parse", "--abbrev-ref", "HEAD"]), "main");

    // A new version, made with the CLI, arrives with git fetch.
    change(&inst, &seed, &pin, "d2/sub/new.txt", b"new file\n");
    git(&d, &Who::reader(), &["pull", "-q", "--ff-only"]);
    let v2 = log(&d);
    assert_eq!(v2.len(), 2);
    assert_eq!(v2[1], v1[0], "the new commit's parent is the previous version's commit");
    assert_eq!(std::fs::read(d.join("d2/sub/new.txt")).unwrap(), b"new file\n");
    git(&d, &Who::reader(), &["fsck", "--full", "--strict"]);
    assert_eq!(rebuilt_tree(&d), git(&d, &Who::reader(), &["rev-parse", "HEAD^{tree}"]));
    // Nothing new: a fetch writes nothing.
    let o = git_in(&d, &Who::reader(), &["fetch"]);
    assert!(o.ok, "{}", o.stderr);
}

#[test]
fn clone_a_single_file_pin() {
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let meta = kunai_core::records::Meta {
        title: Some("Notes".into()),
        mime: "text/markdown".into(),
        lang: Some("markdown".into()),
        git: kunai_core::git::unstamped(),
        ..Default::default()
    };
    let p = kunai_cli::publish_new(&inst, &seed, b"# Notes\n\nfirst\n", meta, &[]).unwrap();
    let pin = PinId::parse(&p.pin).unwrap();
    kunai_cli::update(&inst, &seed, &pin, b"# Notes\n\nsecond\n", None, &[]).unwrap();
    let (_t, d) = clone_shared(&srv, &seed, &pin);
    let names: Vec<String> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|n| n != ".git").collect();
    assert_eq!(names, vec!["pin.md".to_string()]);
    assert_eq!(std::fs::read(d.join("pin.md")).unwrap(), b"# Notes\n\nsecond\n");
    assert_eq!(log(&d).len(), 2);
    git(&d, &Who::reader(), &["fsck", "--full", "--strict"]);
    assert_eq!(rebuilt_tree(&d), git(&d, &Who::reader(), &["rev-parse", "HEAD^{tree}"]));
}

/// The owner and whoever has a share link get the same commits; anyone else
/// gets nothing. A revoked link fetches nothing more; a new one continues
/// the same clone.
#[test]
fn clone_with_a_share_link_and_fetch_until_it_is_revoked() {
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let pin = publish(&inst, &seed, &sample(2, 3, "secret"));

    // The pin's own address opens for its seed only.
    let t = tempfile::tempdir().unwrap();
    for who in [Who::reader(), Who::owner(&Seed::generate())] {
        let o = git_in(t.path(), &who, &["clone", "-q", &url(&srv, &pin), "r"]);
        assert!(!o.ok && o.stderr.contains(PRIVATE), "{}", o.stderr);
        assert!(!t.path().join("r").exists());
    }

    let link = share_all(&srv, &seed, &pin);
    let me = Who::owner(&seed);
    let (_a, owner) = clone(&srv, &pin, &me);
    let (_b, reader) = clone_url(&remote(&link), &Who::reader());
    // The instance's URL as it is, after `kunai::`.
    let (_c, by_url) = clone_url(&format!("kunai::{}", link.link), &Who::reader());
    assert_eq!(std::fs::read(reader.join("d1/sub/f2.txt")).unwrap(), b"secret 1/2\n");
    assert_eq!(log(&owner), log(&reader), "identical commit IDs");
    assert_eq!(log(&owner), log(&by_url));
    git(&reader, &Who::reader(), &["fsck", "--full", "--strict"]);
    assert_eq!(rebuilt_tree(&reader), git(&reader, &Who::reader(), &["rev-parse", "HEAD^{tree}"]));

    // New versions reach the link: from the CLI, and from the owner's push.
    change(&inst, &seed, &pin, "second.txt", b"second\n");
    git(&owner, &me, &["pull", "-q", "--ff-only"]);
    write(&owner, "third.txt", b"third\n");
    git(&owner, &me, &["add", "-A"]);
    git(&owner, &me, &["commit", "-q", "-m", "third"]);
    git(&owner, &me, &["push", "-q", "origin", "main"]);
    git(&reader, &Who::reader(), &["pull", "-q", "--ff-only"]);
    assert_eq!(std::fs::read(reader.join("third.txt")).unwrap(), b"third\n");
    assert_eq!(log(&reader).len(), 3);
    assert_eq!(log(&owner), log(&reader));

    // Revoked: the clone keeps what it has and gets nothing more.
    share::revoke(&inst, &seed, &pin, &kunai_core::cids::parse(&link.id).unwrap()).unwrap();
    change(&inst, &seed, &pin, "after.txt", b"after the revocation\n");
    let before = git(&reader, &Who::reader(), &["rev-parse", "origin/main"]);
    let o = git_in(&reader, &Who::reader(), &["fetch"]);
    assert!(!o.ok && o.stderr.contains(DEAD_LINK), "{}", o.stderr);
    assert_eq!(git(&reader, &Who::reader(), &["rev-parse", "origin/main"]), before);
    let o = git_in(t.path(), &Who::reader(), &["clone", "-q", &remote(&link), "r"]);
    assert!(!o.ok && o.stderr.contains(DEAD_LINK), "{}", o.stderr);

    // A new link continues the same clone.
    git(&reader, &Who::reader(), &["remote", "set-url", "origin", &remote(&share_all(&srv, &seed, &pin))]);
    git(&reader, &Who::reader(), &["pull", "-q", "--ff-only"]);
    assert_eq!(std::fs::read(reader.join("after.txt")).unwrap(), b"after the revocation\n");
    git(&owner, &me, &["pull", "-q", "--ff-only"]);
    assert_eq!(log(&owner), log(&reader));
}

/// Git starts the helper with the remote's address as an argument and keeps
/// it in the clone: this address has no token in it.
#[test]
fn clone_with_the_link_in_the_environment() {
    let srv = start(false, |_| {});
    let seed = Seed::generate();
    let pin = publish(&Instance::new(&srv.base), &seed, &sample(1, 2, "x"));
    let link = share_all(&srv, &seed, &pin);
    let who = Who::reader().with("KUNAI_LINK", &link.link);
    for address in ["kunai::link", "kunai://link"] {
        let (_t, d) = clone_url(address, &who);
        assert_eq!(log(&d).len(), 1);
        assert!(!std::fs::read_to_string(d.join(".git/config")).unwrap().contains(token(&link)));
        git(&d, &who, &["fetch"]);
        let o = git_in(&d, &Who::reader(), &["fetch"]);
        assert!(!o.ok && o.stderr.contains("KUNAI_LINK"), "{}", o.stderr);
    }
}

/// A share link is read-only, even on the owner's machine.
#[test]
fn a_push_to_a_share_link_is_refused() {
    let srv = start(true, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let pin = publish(&inst, &seed, &sample(1, 2, "ro"));
    let (_a, d) = clone_shared(&srv, &seed, &pin);
    write(&d, "mine.txt", b"mine\n");
    git(&d, &Who::reader(), &["add", "-A"]);
    git(&d, &Who::reader(), &["commit", "-q", "-m", "mine"]);
    let (seq, n) = (head_seq(&inst, &pin), latest_n(&inst, &pin));
    srv.log.as_ref().unwrap().lock().unwrap().clear();
    for who in [Who::reader(), Who::owner(&seed)] {
        for args in [&["push", "origin", "main"][..], &["push", "-f", "origin", "main"], &["push", "--dry-run", "origin", "main"]] {
            let o = git_in(&d, &who, args);
            assert!(!o.ok, "{args:?} should be refused");
            assert!(o.stderr.contains("this remote is a share link, which can only be read"), "{args:?}: {}", o.stderr);
        }
    }
    assert_eq!(requests(&srv, "POST "), 0, "nothing was sent");
    assert_eq!((head_seq(&inst, &pin), latest_n(&inst, &pin)), (seq, n));
    // The same commit goes through at the pin's own address, with the key.
    git(&d, &Who::owner(&seed), &["push", "-q", &url(&srv, &pin), "main"]);
    assert_eq!(latest_n(&inst, &pin), n + 1);
    git(&d, &Who::reader(), &["fetch", "-q"]);
    assert_eq!(git(&d, &Who::reader(), &["rev-parse", "origin/main"]), log(&d)[0]);
}

/// A commit covers a whole pin, so a link to one path is no remote.
#[test]
fn a_share_link_for_one_path_is_not_a_remote() {
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let pin = publish(&inst, &seed, &sample(2, 2, "path"));
    let t = tempfile::tempdir().unwrap();
    for path in ["d1/sub", "README.md"] {
        let l = share::create(&inst, &seed, &pin, &Ask { path: path.into(), ..Ask::default() }).unwrap();
        for who in [Who::reader(), Who::owner(&seed)] {
            let o = git_in(t.path(), &who, &["clone", "-q", &remote(&l), "r"]);
            assert!(!o.ok && o.stderr.contains("covers one path") && o.stderr.contains("kunai get") && o.stderr.contains(" -o "), "{}", o.stderr);
            assert!(!t.path().join("r").exists());
        }
    }
}

/// A link that names a version clones the history up to it, and stays there.
#[test]
fn a_share_link_for_one_version_clones_up_to_it() {
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let pin = publish(&inst, &seed, &sample(1, 2, "at"));
    change(&inst, &seed, &pin, "two.txt", b"2\n");
    change(&inst, &seed, &pin, "three.txt", b"3\n");
    let l = share::create(&inst, &seed, &pin, &Ask { version: Some(2), ..Ask::default() }).unwrap();
    let (_a, all) = clone(&srv, &pin, &Who::owner(&seed));
    let (_b, two) = clone_url(&remote(&l), &Who::reader());
    assert_eq!(log(&two), log(&all)[1..].to_vec());
    assert!(two.join("two.txt").exists() && !two.join("three.txt").exists());
    change(&inst, &seed, &pin, "four.txt", b"4\n");
    git(&two, &Who::reader(), &["pull", "-q", "--ff-only"]);
    assert_eq!(log(&two), log(&all)[1..].to_vec());
}

/// Run the helper as git does, in the repository `dir`, and return what it
/// prints. Git's own messages repeat the remote's address; the helper's must
/// not repeat its token.
fn helper(dir: &Path, who: &Who, url: &str, commands: &str) -> Out {
    let mut c = Command::new(env!("CARGO_BIN_EXE_git-remote-kunai"));
    let cfg = tempfile::tempdir().unwrap();
    c.args(["origin", url])
        .current_dir(dir)
        .env("GIT_DIR", dir.join(".git"))
        .env("KUNAI_CONFIG_DIR", cfg.path())
        .env_remove("KUNAI_SEED")
        .env("KUNAI_CALENDARS", "off");
    if let Some(s) = &who.seed {
        c.env("KUNAI_SEED", s);
    }
    c.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    let mut child = c.spawn().unwrap();
    // The helper may have refused the address before it reads this.
    let _ = child.stdin.take().unwrap().write_all(commands.as_bytes());
    let o = child.wait_with_output().unwrap();
    Out { ok: o.status.success(), stdout: String::from_utf8_lossy(&o.stdout).into(), stderr: String::from_utf8_lossy(&o.stderr).into() }
}

#[test]
fn the_helper_never_prints_a_token() {
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let pin = publish(&inst, &seed, &sample(1, 2, "quiet"));
    let l = share_all(&srv, &seed, &pin);
    let part = share::create(&inst, &seed, &pin, &Ask { path: "d0".into(), ..Ask::default() }).unwrap();
    let (_a, d) = clone_url(&remote(&l), &Who::reader());
    let list = "option verbosity 2\nlist\n\n";
    let push = "option verbosity 2\nlist for-push\npush refs/heads/main:refs/heads/main\n\n";
    let run = |url: &str, commands: &str, l: &NewLink, says: &str| {
        let o = helper(&d, &Who::reader(), url, commands);
        let all = format!("{}{}", o.stdout, o.stderr);
        assert!(all.contains(says), "{says:?} is not in:\n{all}");
        assert!(!all.contains(token(l)), "the token is printed:\n{all}");
        o.ok
    };
    assert!(run(&remote(&l), list, &l, "refs/heads/main"));
    // A refused push is an answer; the rest end the helper.
    write(&d, "x.txt", b"x\n");
    git(&d, &Who::reader(), &["add", "-A"]);
    git(&d, &Who::reader(), &["commit", "-q", "-m", "x"]);
    assert!(run(&remote(&l), push, &l, "error refs/heads/main this remote is a share link"));
    assert!(!run(&remote(&part), list, &part, "covers one path"));
    for (bad, says) in [
        (format!("{}/files/README.md", remote(&l)), "whole share link"),
        (format!("{}/v/1", remote(&l)), "whole share link"),
        (format!("{}x", remote(&l)), "a share link ends in 43"),
        (format!("{}#frag", remote(&l)), "older kunai"),
        (remote(&l).replace("/s/", "/"), "does not name a pin"),
        (remote(&l).replace("kunai://", "ftp://"), "a kunai remote is"),
    ] {
        assert!(!run(&bad, list, &l, says));
    }
    share::revoke(&inst, &seed, &pin, &kunai_core::cids::parse(&l.id).unwrap()).unwrap();
    assert!(!run(&remote(&l), list, &l, DEAD_LINK));
    // No instance at all.
    let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    assert!(!run(&format!("kunai://{gone}/s/{}", token(&l)), list, &l, "error"));
}

#[test]
fn a_removed_version_is_a_shallow_boundary() {
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let pin = publish(&inst, &seed, &sample(1, 2, "one"));
    change(&inst, &seed, &pin, "two.txt", b"2\n");
    change(&inst, &seed, &pin, "three.txt", b"3\n");
    let (_a, before) = clone_shared(&srv, &seed, &pin);
    let full = log(&before);
    assert_eq!(full.len(), 3);

    kunai_cli::unpin(&inst, &seed, &pin, Some(1)).unwrap();
    let (_b, after) = clone_shared(&srv, &seed, &pin);
    let cut = log(&after);
    assert_eq!(cut, full[..2].to_vec(), "the commits both clones have are equal");
    assert_eq!(git(&after, &Who::reader(), &["rev-parse", "--is-shallow-repository"]), "true");
    git(&after, &Who::reader(), &["fsck", "--full"]);
    // Fetching on top of a shallow clone works, and so does the old clone.
    change(&inst, &seed, &pin, "four.txt", b"4\n");
    git(&after, &Who::reader(), &["pull", "-q", "--ff-only"]);
    git(&before, &Who::reader(), &["pull", "-q", "--ff-only"]);
    assert_eq!(log(&after), log(&before)[..3].to_vec());
}

/// Give a node every block an instance has: some other IPFS node that has
/// fetched the pins, and whose gateway a reader may use. (The instance's own
/// node holds no content.)
fn fetched_by(kubo: &str, cfg: &Config) {
    let db = kunai_server::db::Db::open(&format!("{}/kunai.db", cfg.data)).unwrap();
    let store = kunai_server::store::Store::open_for_tests(cfg).unwrap();
    let k = kunai_server::kubo::Kubo::new(kubo, true);
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        for cid in db.live_cids().unwrap() {
            let b = store.get_block(&cid).await.unwrap().unwrap();
            let codec = if cid.starts_with("bafk") { "raw" } else { "dag-cbor" };
            k.put_blocks(codec, &[(cid, &b[..])]).await.unwrap();
        }
    });
}

#[test]
fn clones_from_the_instance_and_from_a_gateway_are_identical() {
    let Ok(gw) = std::env::var("KUNAI_TEST_GATEWAY") else {
        eprintln!("skipped: set KUNAI_TEST_KUBO and KUNAI_TEST_GATEWAY");
        return;
    };
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let pin = publish(&inst, &seed, &sample(2, 3, "gw"));
    change(&inst, &seed, &pin, "x.txt", b"x\n");
    let (_a, a) = clone_shared(&srv, &seed, &pin);
    fetched_by(&std::env::var("KUNAI_TEST_KUBO").unwrap(), &srv.cfg);
    let (_b, b) = clone(&srv, &pin, &Who::owner(&seed).with("KUNAI_GATEWAY", &gw));
    // A share link's grant comes from the instance, its blocks from the gateway.
    let (_c, c) = clone_url(&remote(&share_all(&srv, &seed, &pin)), &Who::reader().with("KUNAI_GATEWAY", &gw));
    for d in [&b, &c] {
        assert_eq!(log(&a), log(d));
        git(d, &Who::reader(), &["fsck", "--full", "--strict"]);
    }
}

#[test]
fn the_helper_never_sends_a_token_or_a_key() {
    let srv = start(true, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let pin = publish(&inst, &seed, &sample(1, 2, "rec"));
    let link = share_all(&srv, &seed, &pin);
    // Only the helper's own requests count.
    srv.log.as_ref().unwrap().lock().unwrap().clear();

    let me = Who::owner(&seed);
    let (_a, reader) = clone_url(&remote(&link), &Who::reader());
    let (_b, owner) = clone(&srv, &pin, &me);
    write(&owner, "pushed.txt", b"pushed\n");
    git(&owner, &me, &["add", "-A"]);
    git(&owner, &me, &["commit", "-q", "-m", "push"]);
    git(&owner, &me, &["push", "-q", "origin", "main"]);
    git(&reader, &Who::reader(), &["pull", "-q", "--ff-only"]);
    assert_eq!(log(&reader), log(&owner));

    let sent = srv.log.as_ref().unwrap().lock().unwrap().clone();
    let has = |s: &[u8]| sent.windows(s.len()).any(|w| w == s);
    assert!(sent.len() > 1000, "requests were recorded");
    let t = kunai_core::grant::Token::parse(token(&link)).unwrap();
    assert!(has(kunai_core::util::b64url(&t.lookup()).as_bytes()), "the link was asked for by its lookup ID");
    let index = kunai_cli::index_of(&seed, &pin).unwrap();
    let root = seed.root_key(index, 0);
    let mut keys: Vec<(&str, Vec<u8>)> = vec![
        ("token", kunai_core::util::from_b64url(token(&link)).unwrap()),
        ("wrapping key", t.wrap().to_vec()),
        ("seed", seed.as_bytes().to_vec()),
        ("owner key", seed.owner_key(index).to_vec()),
        ("root key", root.secret().to_vec()),
        ("root's sealing key", root.seal_key().to_vec()),
        ("metadata key", root.meta_key().to_vec()),
    ];
    for path in ["d0", "d0/sub", "d0/sub/f0.txt", "README.md", "pushed.txt"] {
        let k = kunai_core::tree::path_key(&root, path).unwrap();
        keys.push(("key of a path", k.secret().to_vec()));
        keys.push(("sealing key of a path", k.seal_key().to_vec()));
    }
    for (what, k) in keys {
        let hex: String = k.iter().map(|x| format!("{x:02x}")).collect();
        for s in [k.clone(), kunai_core::util::b64url(&k).into_bytes(), hex.into_bytes()] {
            assert!(!has(&s), "the helper sent the {what}");
        }
    }
    assert!(!has(seed.to_text().as_bytes()), "the helper sent the seed's text");
    // And no text or name in the clear.
    for s in ["pushed\n", "pushed.txt", "README.md", "A U Thor"] {
        assert!(!has(s.as_bytes()), "{s:?} was sent in the clear");
    }
}

// ------------------------------------------------------------------ push

fn write(dir: &Path, path: &str, data: &[u8]) {
    let p = dir.join(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, data).unwrap();
}

/// A commit with a gpgsig header, made with `git hash-object` (no GPG
/// needed: kunai stores the header's bytes, it does not check them).
fn signed_commit(dir: &Path, who: &Who, message: &str) -> String {
    let tree = git(dir, who, &["write-tree"]);
    let parent = git(dir, who, &["rev-parse", "HEAD"]);
    let body = format!(
        "tree {tree}\nparent {parent}\nauthor A U Thor <author@example.test> 1700000000 +0530\n\
         committer C O Mitter <committer@example.test> 1700000100 -0800\n\
         gpgsig -----BEGIN PGP SIGNATURE-----\n \n iQEzBAABCAAdFiEE\n =abcd\n -----END PGP SIGNATURE-----\n\n{message}"
    );
    let f = dir.join(".git/commit-body");
    std::fs::write(&f, body).unwrap();
    let id = git(dir, who, &["hash-object", "-t", "commit", "-w", f.to_str().unwrap()]);
    std::fs::remove_file(f).unwrap();
    git(dir, who, &["update-ref", "refs/heads/main", &id]);
    id
}

#[test]
fn pushed_commits_round_trip_exactly() {
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let pin = publish(&inst, &seed, &sample(2, 2, "base"));
    let me = Who::owner(&seed);
    let (_a, d) = clone(&srv, &pin, &me);

    // 1: nested directories, an executable, a symlink, a binary file and a
    // file over 1 MiB, with a non-UTC time zone and a multi-line message.
    write(&d, "a/b/c/deep.txt", b"deep\n");
    write(&d, "tools/build.sh", b"#!/bin/sh\nexit 0\n");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(d.join("tools/build.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink("a/b/c/deep.txt", d.join("deep-link")).unwrap();
    write(&d, "bin/blob.dat", &(0..=255u8).cycle().take(5000).collect::<Vec<u8>>());
    let large: Vec<u8> = (0..(3 << 20) + 7).map(|i: u32| (i.wrapping_mul(2246822519) >> 11) as u8).collect();
    write(&d, "assets/large.bin", &large);
    std::fs::remove_file(d.join("d1/sub/f0.txt")).unwrap();
    git(&d, &me, &["add", "-A"]);
    let tz = me.clone().with("GIT_AUTHOR_DATE", "2024-03-01T10:00:00+0530").with("GIT_COMMITTER_DATE", "2024-03-01T11:00:00-0700");
    git(&d, &tz, &["commit", "-q", "-m", "First line\n\nA body\nover two lines.\n\nTrailer: yes"]);
    // 2: a commit with a gpgsig header.
    write(&d, "signed.txt", b"signed\n");
    git(&d, &me, &["add", "-A"]);
    signed_commit(&d, &me, "Signed commit\n\nwith a body\n");
    // 3: a directory becomes a file, a file becomes a directory, a mode
    // change, a deletion of a whole directory.
    std::fs::remove_dir_all(d.join("d0")).unwrap();
    write(&d, "d0", b"now a file\n");
    std::fs::remove_file(d.join("README.md")).unwrap();
    write(&d, "README.md/inside.txt", b"now a directory\n");
    std::fs::set_permissions(d.join("bin/run.sh"), std::fs::Permissions::from_mode(0o644)).unwrap();
    git(&d, &me, &["add", "-A"]);
    git(&d, &me, &["commit", "-q", "-m", "reshape"]);
    let local = log(&d);
    assert_eq!(local.len(), 4);

    let seq = head_seq(&inst, &pin);
    git(&d, &me, &["push", "-q", "origin", "main"]);
    assert_eq!(latest_n(&inst, &pin), 4, "one version per commit");
    assert_eq!(head_seq(&inst, &pin), seq + 1, "in one publish with one head record");

    let (_b, e) = clone_shared(&srv, &seed, &pin);
    assert_eq!(log(&e), local, "identical commit IDs after a round trip");
    git(&e, &Who::reader(), &["fsck", "--full", "--strict"]);
    assert_eq!(std::fs::read(e.join("assets/large.bin")).unwrap(), large);
    assert_eq!(git(&e, &Who::reader(), &["cat-file", "commit", &local[1]]), git(&d, &Who::reader(), &["cat-file", "commit", &local[1]]),);
    // The CLI reads what git pushed.
    let (st, _, _) = kunai_core::fetch::latest(&inst, &pin, kunai_cli::now()).unwrap();
    assert_eq!(st.latest_n, 4);
    // A further push from the second clone, once its remote is the pin's own
    // address, then fetch in the first.
    git(&e, &me, &["remote", "set-url", "origin", &url(&srv, &pin)]);
    write(&e, "more.txt", b"more\n");
    git(&e, &me, &["add", "-A"]);
    git(&e, &me, &["commit", "-q", "-m", "more"]);
    git(&e, &me, &["push", "-q"]);
    git(&d, &me, &["pull", "-q", "--ff-only"]);
    assert_eq!(log(&d), log(&e));
    // Pushing what the pin has is a no-op.
    git(&d, &me, &["push", "-q", "origin", "main"]);
    assert_eq!(head_seq(&inst, &pin), seq + 2);
}

#[test]
fn refused_pushes_publish_nothing() {
    let srv = start(false, |c| {
        let p = c.data.clone() + "/plans.toml";
        std::fs::write(
            &p,
            "default = \"small\"\n[plans.small]\nfile_size = \"4 MiB\"\nfiles_per_version = 1000\nbytes_per_version = \"32 MiB\"\nlive_bytes_per_pin = \"64 MiB\"\n",
        )
        .unwrap();
        c.plans = Some(p);
    });
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let pin = publish(&inst, &seed, &sample(1, 2, "r"));
    let me = Who::owner(&seed);
    let (_a, d) = clone(&srv, &pin, &me);
    let seq = head_seq(&inst, &pin);
    let refused = |d: &Path, args: &[&str], rule: &str| {
        let o = git_in(d, &me, args);
        assert!(!o.ok, "{args:?} should be refused");
        assert!(o.stderr.contains(rule), "{args:?}: expected {rule:?} in\n{}", o.stderr);
        assert_eq!(head_seq(&inst, &pin), seq, "{args:?} published something");
    };

    // The default branch is not deleted.
    refused(&d, &["push", "origin", ":main"], "is the default branch and cannot be deleted");
    // A file over the plan's file size, in the second of two commits: the
    // first is not published either.
    write(&d, "ok.txt", b"fine\n");
    git(&d, &me, &["add", "-A"]);
    git(&d, &me, &["commit", "-q", "-m", "fine"]);
    write(&d, "huge.bin", &noise(5 << 20));
    git(&d, &me, &["add", "-A"]);
    git(&d, &me, &["commit", "-q", "-m", "huge"]);
    refused(&d, &["push", "origin", "main"], "file_size");
    git(&d, &me, &["reset", "-q", "--hard", "origin/main"]);
    // An empty directory cannot round-trip... git never stores one, but a
    // non-NFC name can't either.
    // Both names below go straight into the index: a Mac's file system and
    // git's settings there would turn them into names that are allowed.
    git(&d, &me, &["config", "core.precomposeunicode", "false"]);
    git(&d, &me, &["config", "core.ignorecase", "false"]);
    let blob = git(&d, &me, &["hash-object", "-w", ".git/HEAD"]);
    let index = |name: &str| git(&d, &me, &["update-index", "--add", "--cacheinfo", &format!("100644,{blob},{name}")]);
    index("cafe\u{0301}.txt");
    git(&d, &me, &["commit", "-q", "-m", "nfd"]);
    refused(&d, &["push", "origin", "main"], "NFC");
    git(&d, &me, &["reset", "-q", "--hard", "origin/main"]);
    // Two names that differ only in case.
    index("Case.txt");
    index("case.txt");
    git(&d, &me, &["commit", "-q", "-m", "case"]);
    refused(&d, &["push", "origin", "main"], "differ only in case");
    git(&d, &me, &["reset", "-q", "--hard", "origin/main"]);
    // A message too large for a version record.
    write(&d, "msg.txt", b"m\n");
    git(&d, &me, &["add", "-A"]);
    let msg = d.join(".git/big-message");
    std::fs::write(&msg, "subject\n\n".to_string() + &"long line of text\n".repeat(20_000)).unwrap();
    git(&d, &me, &["commit", "-q", "-F", msg.to_str().unwrap()]);
    refused(&d, &["push", "origin", "main"], "record cap");
    git(&d, &me, &["reset", "-q", "--hard", "origin/main"]);
    // A force push: rewrite the pin's head commit.
    git(&d, &me, &["commit", "-q", "--amend", "-m", "rewritten"]);
    refused(&d, &["push", "-f", "origin", "main"], "no forced push to the default branch");
    git(&d, &me, &["reset", "-q", "--hard", "origin/main"]);
    // Someone without the key.
    write(&d, "x.txt", b"x\n");
    git(&d, &me, &["add", "-A"]);
    git(&d, &me, &["commit", "-q", "-m", "x"]);
    let o = git_in(&d, &Who::reader(), &["push", "origin", "main"]);
    assert!(!o.ok && o.stderr.contains(PRIVATE) && o.stderr.contains("KUNAI_SEED"), "{}", o.stderr);
    let o = git_in(&d, &Who::owner(&Seed::generate()), &["push", "origin", "main"]);
    assert!(!o.ok && o.stderr.contains(PRIVATE), "{}", o.stderr);
    assert_eq!(head_seq(&inst, &pin), seq);
    // And then the same push with the key works.
    git(&d, &me, &["push", "-q", "origin", "main"]);
    assert_eq!(head_seq(&inst, &pin), seq + 1);
}

#[test]
fn push_to_a_single_file_pin() {
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let meta = kunai_core::records::Meta {
        title: Some("Notes".into()),
        mime: "text/markdown".into(),
        lang: Some("markdown".into()),
        git: kunai_core::git::unstamped(),
        ..Default::default()
    };
    let p = kunai_cli::publish_new(&inst, &seed, b"# Notes\n", meta, &[]).unwrap();
    let pin = PinId::parse(&p.pin).unwrap();
    let me = Who::owner(&seed);
    let (_a, d) = clone(&srv, &pin, &me);
    let seq = head_seq(&inst, &pin);
    // A second file: refused, nothing published.
    write(&d, "other.txt", b"x\n");
    git(&d, &me, &["add", "-A"]);
    git(&d, &me, &["commit", "-q", "-m", "two files"]);
    let o = git_in(&d, &me, &["push", "origin", "main"]);
    assert!(!o.ok && o.stderr.contains("single-file pin stays one file"), "{}", o.stderr);
    assert_eq!(head_seq(&inst, &pin), seq);
    git(&d, &me, &["reset", "-q", "--hard", "origin/main"]);
    // Two edits of the one file: two versions, exact IDs.
    write(&d, "pin.md", b"# Notes\n\nsecond\n");
    git(&d, &me, &["commit", "-q", "-am", "second"]);
    write(&d, "pin.md", b"# Notes\n\nthird\n");
    git(&d, &me.clone().with("GIT_COMMITTER_DATE", "2024-01-01T00:00:00+0900"), &["commit", "-q", "-am", "third\n\nbody"]);
    git(&d, &me, &["push", "-q", "origin", "main"]);
    assert_eq!((latest_n(&inst, &pin), head_seq(&inst, &pin)), (3, seq + 1), "two versions, one publish");
    let (_b, e) = clone(&srv, &pin, &me);
    assert_eq!(log(&e), log(&d));
    // The CLI reads the text, with the title kept.
    let g = kunai_cli::get(&inst, &srv.base, &Reader::owner(&seed, &pin, Which::Latest).unwrap()).unwrap();
    assert_eq!((g.text.as_str(), g.title.as_deref()), ("# Notes\n\nthird\n", Some("Notes")));
    // And so does a share link's clone.
    let (_c, f) = clone_shared(&srv, &seed, &pin);
    assert_eq!(log(&f), log(&d));
}

/// A new pin takes the whole history a repository has, in one push.
#[test]
fn a_new_pin_starts_with_a_whole_history() {
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let me = Who::owner(&seed);
    let t = tempfile::tempdir().unwrap();
    let d = t.path().join("new");
    git(t.path(), &me, &["init", "-q", "-b", "main", "new"]);
    write(&d, "hello.txt", b"hello\n");
    git(&d, &me, &["add", "-A"]);
    git(&d, &me, &["commit", "-q", "-m", "first"]);
    write(&d, "two.txt", b"two\n");
    git(&d, &me, &["add", "-A"]);
    git(&d, &me, &["commit", "-q", "-m", "second"]);
    let pin = seed.pin_key(5).pin_id();
    git(&d, &me, &["remote", "add", "origin", &url(&srv, &pin)]);
    git(&d, &me, &["push", "-q", "origin", "main"]);
    assert_eq!((latest_n(&inst, &pin), head_seq(&inst, &pin)), (2, 1), "two versions, one publish");
    let (_b, e) = clone_shared(&srv, &seed, &pin);
    assert_eq!(log(&e), log(&d));
    assert_eq!(log(&e).len(), 2);
    assert_eq!(std::fs::read(e.join("two.txt")).unwrap(), b"two\n");
}

/// The files of many commits are sealed at once, before the commits are
/// built. What comes out is what the same files give when they are published
/// as they are, block for block: also after a rename, a change of mode, a
/// change that was taken back, and with equal files at two paths.
#[test]
fn a_history_is_sealed_as_its_files_are() {
    use std::os::unix::fs::PermissionsExt;
    let seed = Seed::generate();
    let me = Who::owner(&seed);

    let file = |data: Vec<u8>, exec| FileNode::File { data, exec };
    let text = b"one line of text\n".repeat(40);
    let files = BTreeMap::from([
        ("hello.txt".to_string(), file(b"hello\n".to_vec(), false)),
        ("a/one.txt".into(), file(text.clone(), false)),
        ("c/one.txt".into(), file(text.clone(), true)),
        ("large.bin".into(), file(noise(2 << 20), false)),
    ]);
    // One server after the other: with Kubo they take turns.
    let (pin, same) = {
        let srv = start(false, |_| {});
        let inst = Instance::new(&srv.base);
        let pin = publish(&inst, &seed, &files);
        (pin, kunai_core::fetch::at(&inst, &pin, Which::Latest, kunai_cli::now()).unwrap())
    };
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);

    let index = kunai_cli::index_of(&seed, &pin).unwrap();
    let (_t, d, again) = unpublished(&srv, &seed, index);
    assert_eq!(again, pin);
    let commit = |what: &str| {
        git(&d, &me, &["add", "-A"]);
        git(&d, &me, &["commit", "-q", "-m", what]);
    };
    write(&d, "a/one.txt", &text);
    write(&d, "b/one.txt", &text);
    commit("equal files");
    write(&d, "a/one.txt", b"changed\n");
    write(&d, "large.bin", &noise(2 << 20));
    commit("a change and a large file");
    write(&d, "a/one.txt", &text);
    git(&d, &me, &["mv", "b", "c"]);
    commit("taken back, and a folder renamed");
    std::fs::set_permissions(d.join("c/one.txt"), std::fs::Permissions::from_mode(0o755)).unwrap();
    commit("a mode");
    git(&d, &me, &["push", "-q", "origin", "main"]);
    let at = kunai_core::fetch::at(&inst, &pin, Which::Latest, kunai_cli::now()).unwrap();
    assert_eq!(at.version.n, 5);
    assert_eq!(at.version.body_cid(), same.version.body_cid());
}

/// Each version's folders are read when a history arrives. They lie together
/// in a few packs, so the store is asked a few times and not for each version:
/// a store far away would take two round trips for each.
#[test]
fn a_history_arrives_with_few_questions_to_the_store() {
    let srv = start(false, |c| c.packs = "on".into());
    let seed = Seed::generate();
    let me = Who::owner(&seed);
    let (_t, d, _) = unpublished(&srv, &seed, 0);
    const N: usize = 60;
    for i in 0..N {
        write(&d, &format!("a/b/{}.txt", i % 5), format!("change {i}\n").as_bytes());
        git(&d, &me, &["add", "-A"]);
        git(&d, &me, &["commit", "-q", "-m", &format!("change {i}")]);
    }
    git(&d, &me, &["push", "-q", "origin", "main"]);
    let asked = srv._state.store.counters.pack_reads.load(std::sync::atomic::Ordering::Relaxed);
    assert!(asked > 0 && asked < N as u64 / 4, "{asked} reads of packs for {N} versions");
}

/// A repository with one commit, and `origin` set to a pin that does not
/// exist yet.
fn unpublished(srv: &Srv, seed: &Seed, index: u64) -> (tempfile::TempDir, PathBuf, PinId) {
    let me = Who::owner(seed);
    let t = tempfile::tempdir().unwrap();
    let d = t.path().join("new");
    git(t.path(), &me, &["init", "-q", "-b", "main", "new"]);
    write(&d, "hello.txt", b"hello\n");
    git(&d, &me, &["add", "-A"]);
    git(&d, &me, &["commit", "-q", "-m", "first"]);
    let pin = seed.pin_key(index).pin_id();
    git(&d, &me, &["remote", "add", "origin", &url(srv, &pin)]);
    (t, d, pin)
}

/// A new pin from git push opens for its owner only: the push makes no
/// share link and says how to make one.
#[test]
fn a_new_pin_from_git_push_opens_for_its_owner_only() {
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let me = Who::owner(&seed);

    let (_t, d, pin) = unpublished(&srv, &seed, 0);
    let o = git_in(&d, &me, &["push", "origin", "main"]);
    assert!(o.ok, "{}", o.stderr);
    assert!(o.stderr.contains(&format!("new pin {pin}: nobody else can open it")), "{}", o.stderr);
    assert!(o.stderr.contains(&format!("kunai share {}/p/{pin}", srv.base)), "{}", o.stderr);
    assert!(!o.stderr.contains("/s/"), "a push makes no link:\n{}", o.stderr);
    assert!(share::list(&inst, &seed, &pin).unwrap().0.is_empty());
    // Without the key: refused, by git and on the web. With a share link: read.
    let t = tempfile::tempdir().unwrap();
    let o = git_in(t.path(), &Who::reader(), &["clone", "-q", &url(&srv, &pin), "r"]);
    assert!(!o.ok && o.stderr.contains(PRIVATE), "{}", o.stderr);
    let r = reqwest::blocking::get(format!("{}/p/{pin}", srv.base)).unwrap();
    assert_eq!((r.status().as_u16(), r.text().unwrap().trim_end()), (403, PRIVATE));
    let (_b, e) = clone_shared(&srv, &seed, &pin);
    assert_eq!(log(&e), log(&d));
    // Later pushes say nothing about a new pin, and make no link either.
    write(&d, "more.txt", b"more\n");
    git(&d, &me, &["add", "-A"]);
    git(&d, &me, &["commit", "-q", "-m", "second"]);
    let o = git_in(&d, &me, &["push", "origin", "main"]);
    assert!(o.ok && !o.stderr.contains("new pin"), "{}", o.stderr);
    assert_eq!(share::list(&inst, &seed, &pin).unwrap().0.len(), 1);
}

/// A push is scanned for secrets like `kunai publish`: every new or changed
/// file of every pushed commit. Nobody else can open the pin, so the push
/// warns and goes on, and what was found is kept in the owner's note.
#[test]
fn a_secret_in_a_push_is_named_and_remembered() {
    let srv = start(true, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let me = Who::owner(&seed);
    let secret = "AKIAIOSFODNN7EXAMPLQ";
    let key = format!("aws_key = {secret}\n");
    let commit = |d: &Path, path: &str, text: &str| {
        write(d, path, text.as_bytes());
        git(d, &me, &["add", "-A"]);
        git(d, &me, &["commit", "-q", "-m", path]);
    };
    let writes = |srv: &Srv| requests(srv, "/api/v1/stage") + requests(srv, "/api/v1/publish");
    let pushed = |d: &Path, args: &[&str]| {
        let o = git_in(d, &me, args);
        assert!(o.ok, "{}", o.stderr);
        assert!(!o.stderr.contains(secret), "the secret itself is printed:\n{}", o.stderr);
        o.stderr
    };
    let found = |pin: &PinId| -> Vec<(u64, String, u64)> {
        share::findings(&inst, &seed, pin, &Default::default()).unwrap().into_iter().map(|f| (f.n, f.path, f.line)).collect()
    };
    let warning = "warning: conf/deploy.env:2 looks like a AWS access key";

    // An existing repository. A dry run warns too, and sends nothing.
    let pin = publish(&inst, &seed, &sample(2, 2, "scan"));
    let (_t, d) = clone(&srv, &pin, &me);
    commit(&d, "conf/deploy.env", &format!("# settings\n{key}"));
    let before = writes(&srv);
    let e = pushed(&d, &["push", "--dry-run", "origin", "main"]);
    assert!(e.contains(warning), "{e}");
    assert_eq!((writes(&srv), latest_n(&inst, &pin)), (before, 1));
    // Taking it out in a later commit does not help: the first commit is
    // published too, as a version of its own.
    commit(&d, "conf/deploy.env", "# settings\n");
    let e = pushed(&d, &["push", "origin", "main"]);
    assert!(e.contains(warning) && e.contains("kunai share"), "{e}");
    assert_eq!(latest_n(&inst, &pin), 3);
    let first = (2, "conf/deploy.env".to_string(), 2);
    assert_eq!(found(&pin), vec![first.clone()]);

    // A link to the file or above it reaches it; one beside it does not.
    let f = share::findings(&inst, &seed, &pin, &Default::default()).unwrap();
    for (path, n) in [("", 1), ("conf", 1), ("conf/deploy.env", 1), ("con", 0), ("d0", 0)] {
        assert_eq!(kunai_core::build::reached(&f, path, None).len(), n, "{path:?}");
    }

    // What is published already and unchanged is not looked at again; what
    // was found stays in the note.
    commit(&d, "conf/deploy.env", &format!("# settings\n\n{key}"));
    assert!(pushed(&d, &["push", "origin", "main"]).contains("conf/deploy.env:3"));
    commit(&d, "other.txt", "nothing here\n");
    let e = pushed(&d, &["push", "origin", "main"]);
    assert!(!e.contains("warning") && !e.contains("deploy.env"), "{e}");
    let all = vec![first, (4, "conf/deploy.env".to_string(), 3)];
    assert_eq!(found(&pin), all);

    // Files that are not text are left alone, as in the CLI.
    let mut bin = key.as_bytes().to_vec();
    bin.push(0);
    write(&d, "blob.bin", &bin);
    git(&d, &me, &["add", "-A"]);
    git(&d, &me, &["commit", "-q", "-m", "binary"]);
    let e = pushed(&d, &["push", "origin", "main"]);
    assert!(!e.contains("warning"), "{e}");
    assert_eq!(found(&pin), all);

    // A new pin. (An index that the counter all tests share does not reach.)
    let (_t, d, pin) = unpublished(&srv, &seed, 200);
    write(&d, "key.txt", key.as_bytes());
    git(&d, &me, &["add", "-A"]);
    git(&d, &me, &["commit", "-q", "--amend", "-m", "first"]);
    let e = pushed(&d, &["push", "origin", "main"]);
    assert!(e.contains("warning: key.txt:1 looks like a AWS access key"), "{e}");
    assert_eq!(found(&pin), vec![(1, "key.txt".to_string(), 1)]);

    // A pin of a single file.
    let p = kunai_cli::publish_new(&inst, &seed, b"plain\n", kunai_core::lang::meta_for("text", None), &[]).unwrap();
    let pin = PinId::parse(&p.pin).unwrap();
    let (_t, d) = clone(&srv, &pin, &me);
    commit(&d, "pin.txt", &key);
    let e = pushed(&d, &["push", "origin", "main"]);
    assert!(e.contains("warning: pin.txt:1 looks like a AWS access key"), "{e}");
    assert_eq!(found(&pin), vec![(2, String::new(), 1)]);
}

/// `kunai share` refuses a link that reaches a secret a push brought, says
/// where it is, and makes the link with `--allow-secrets`.
#[test]
fn a_secret_that_was_pushed_stops_kunai_share() {
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let me = Who::owner(&seed);
    let secret = "AKIAIOSFODNN7EXAMPLQ";
    let pin = publish(&inst, &seed, &sample(1, 2, "share"));
    let (_t, d) = clone(&srv, &pin, &me);
    write(&d, "conf/deploy.env", format!("# settings\naws_key = {secret}\n").as_bytes());
    git(&d, &me, &["add", "-A"]);
    git(&d, &me, &["commit", "-q", "-m", "settings"]);
    git(&d, &me, &["push", "-q", "origin", "main"]);

    let cfg = tempfile::tempdir().unwrap();
    let kunai_share = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_kunai"))
            .arg("share")
            .arg(format!("{}/p/{pin}", srv.base))
            .args(args)
            .env("KUNAI_CONFIG_DIR", cfg.path())
            .env("KUNAI_SEED", seed.to_text())
            .output()
            .unwrap();
        (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
    };
    let links = || share::list(&inst, &seed, &pin).unwrap().0.len();
    for args in [&[][..], &["conf"]] {
        let (ok, text) = kunai_share(args);
        assert!(!ok && text.contains("conf/deploy.env:2") && !text.contains(secret), "{args:?}: {text}");
    }
    assert_eq!(links(), 0);
    let (ok, text) = kunai_share(&["d0"]);
    assert!(ok && text.contains("/s/"), "{text}");
    let (ok, text) = kunai_share(&["--allow-secrets"]);
    assert!(ok && text.contains("/s/"), "{text}");
    assert_eq!(links(), 2);
}

/// Session 3, milestone 0: the author removes the latest version, then
/// pushes: from the clone that made it, and from a clone made afterwards,
/// which has never seen its commit.
#[test]
fn push_after_the_latest_version_was_removed() {
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let me = Who::owner(&seed);
    let commit = |d: &Path, path: &str, text: &[u8]| {
        write(d, path, text);
        git(d, &me, &["add", "-A"]);
        git(d, &me, &["commit", "-q", "-m", path]);
    };
    let pin = publish(&inst, &seed, &sample(2, 3, "one"));
    change(&inst, &seed, &pin, "two.txt", b"2\n");
    change(&inst, &seed, &pin, "secret.txt", b"should not have been published\n");
    let (_a, old) = clone(&srv, &pin, &me);
    let removed = log(&old)[0].clone();
    kunai_cli::unpin(&inst, &seed, &pin, Some(3)).unwrap();

    // The old clone still has the removed commit: a plain fast-forward.
    git(&old, &me, &["rm", "-q", "secret.txt"]);
    commit(&old, "note.txt", b"the secret is gone\n");
    let o = git_in(&old, &me, &["push", "origin", "main"]);
    assert!(o.ok, "from the old clone:\n{}", o.stderr);
    assert_eq!(head_seq(&inst, &pin), 4);
    let (_b, e) = clone(&srv, &pin, &me);
    assert_eq!(log(&e), log(&old)[..1].to_vec(), "history starts after the removed version");
    assert!(!e.join("secret.txt").exists());

    // Removed again: a fresh clone has version 2 as main.
    let before = log(&old)[0].clone();
    kunai_cli::unpin(&inst, &seed, &pin, Some(4)).unwrap();
    let (_c, fresh) = clone(&srv, &pin, &me);
    assert_eq!(log(&fresh)[0], git(&old, &me, &["rev-parse", &format!("{removed}~1")]));
    commit(&fresh, "five.txt", b"5\n");
    signed_commit(&fresh, &me, "signed\n");
    commit(&fresh, "six.txt", b"6\n");
    let o = git_in(&fresh, &me, &["push", "origin", "main"]);
    assert!(o.ok, "from a fresh clone:\n{}", o.stderr);
    assert_eq!((latest_n(&inst, &pin), head_seq(&inst, &pin)), (7, 5), "three versions, one publish");
    // What was published is what was committed: on the version the clone had.
    let (_d, check) = clone(&srv, &pin, &me);
    let got = log(&check);
    assert_eq!(got, log(&fresh));
    assert_eq!(got.len(), 5, "three new commits on the two versions that are left");
    assert!(!got.contains(&before) && !got.contains(&removed));
    git(&check, &me, &["fsck", "--full"]);
    commit(&fresh, "seven.txt", b"7\n");
    let o = git_in(&fresh, &me, &["push", "origin", "main"]);
    assert!(o.ok, "{}", o.stderr);
    assert_eq!((latest_n(&inst, &pin), head_seq(&inst, &pin)), (8, 6));

    // A commit on an older version is still not a fast-forward.
    git(&fresh, &me, &["checkout", "-q", "--detach", "HEAD~1"]);
    commit(&fresh, "side.txt", b"x\n");
    assert!(!git_in(&fresh, &me, &["push", "origin", "HEAD:main"]).ok);
    assert_eq!((latest_n(&inst, &pin), head_seq(&inst, &pin)), (8, 6));
}

/// The same for a pin that holds a single file, and for a pin all of whose
/// versions were removed.
#[test]
fn push_after_the_latest_version_of_a_single_file_was_removed() {
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let me = Who::owner(&seed);
    let p = kunai_cli::publish_new(&inst, &seed, b"one\n", kunai_core::lang::meta_for("text", None), &[]).unwrap();
    let pin = PinId::parse(&p.pin).unwrap();
    kunai_cli::update(&inst, &seed, &pin, b"two\n", None, &[]).unwrap();
    kunai_cli::unpin(&inst, &seed, &pin, Some(2)).unwrap();
    let (_a, d) = clone(&srv, &pin, &me);
    assert_eq!(std::fs::read(d.join("pin.txt")).unwrap(), b"one\n");
    write(&d, "pin.txt", b"three\n");
    git(&d, &me, &["commit", "-q", "-am", "three"]);
    let o = git_in(&d, &me, &["push", "origin", "main"]);
    assert!(o.ok, "{}", o.stderr);
    let (_b, e) = clone(&srv, &pin, &me);
    assert_eq!(std::fs::read(e.join("pin.txt")).unwrap(), b"three\n");
    assert_eq!(git(&d, &me, &["rev-parse", "origin/main"]), log(&e)[0]);

    // Every version removed: a new repository with one commit continues the pin.
    // Not the pin above: its index comes from a counter all tests share.
    let free = if pin == seed.pin_key(7).pin_id() { 8 } else { 7 };
    let (_t, d, pin) = unpublished(&srv, &seed, free);
    git(&d, &me, &["push", "-q", "origin", "main"]);
    kunai_cli::unpin(&inst, &seed, &pin, Some(1)).unwrap();
    let t = tempfile::tempdir().unwrap();
    git(t.path(), &me, &["init", "-q", "-b", "main", "again"]);
    let d = t.path().join("again");
    write(&d, "clean.txt", b"clean\n");
    git(&d, &me, &["add", "-A"]);
    git(&d, &me, &["commit", "-q", "-m", "clean"]);
    let o = git_in(&d, &me, &["push", &url(&srv, &pin), "main"]);
    assert!(o.ok, "{}", o.stderr);
    assert_eq!(head_seq(&inst, &pin), 2);
}

/// Session 3, milestone 0: a 429 says when to come back, and the CLI and
/// the git helper wait that long and no less.
#[test]
fn clients_honour_retry_after() {
    // A stand-in instance: 429 with Retry-After: 2, then the answer.
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let times: Arc<Mutex<Vec<std::time::Instant>>> = Arc::default();
    let t2 = times.clone();
    std::thread::spawn(move || {
        for c in l.incoming() {
            let mut c = c.unwrap();
            let mut buf = [0u8; 65536];
            let _ = c.read(&mut buf);
            let mut t = t2.lock().unwrap();
            t.push(std::time::Instant::now());
            let a: &[u8] = if t.len() % 2 == 1 {
                b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 2\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
            } else {
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
            };
            let _ = c.write_all(a);
        }
    });
    let pin = Seed::generate().pin_key(0).pin_id();
    assert!(!Instance::new(&base).pin_exists(&pin).unwrap());
    let blocks = kunai_cli::remote_helper::remote::InstanceBlocks::new(&base);
    assert!(kunai_cli::remote_helper::remote::Blocks::ipns(&blocks, &pin).unwrap().is_none());
    let t = times.lock().unwrap();
    assert_eq!(t.len(), 4);
    assert!(t[1] - t[0] >= std::time::Duration::from_secs(2) && t[3] - t[2] >= std::time::Duration::from_secs(2), "{t:?}");
}

#[test]
fn a_long_push_is_paced_and_can_be_retried() {
    let srv = start(false, |c| {
        c.rate_pin_burst = 10.0;
        c.rate_pin_per_min = 30.0;
        // One request per commit: a batch would need no pacing.
        c.max_batch_versions = 1;
    });
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let files: BTreeMap<String, FileNode> = [("a.txt".to_string(), FileNode::File { data: b"a\n".to_vec(), exec: false })].into();
    let pin = publish(&inst, &seed, &files);
    let me = Who::owner(&seed);
    let (_a, d) = clone(&srv, &pin, &me);
    for i in 0..12 {
        write(&d, &format!("n{i}.txt"), format!("{i}\n").as_bytes());
        git(&d, &me, &["add", "-A"]);
        git(&d, &me, &["commit", "-q", "-m", &format!("c{i}")]);
    }
    let seq = head_seq(&inst, &pin);
    // No waiting allowed: the push stops partway, at the first refusal.
    let o = git_in(&d, &me.clone().with("KUNAI_PUSH_WAIT", "0"), &["push", "origin", "main"]);
    assert!(!o.ok && o.stderr.contains("run git push again"), "{}", o.stderr);
    let partial = head_seq(&inst, &pin) - seq;
    assert!(partial < 12, "stopped partway");
    // Retried with pacing: it resumes and completes.
    git(&d, &me, &["push", "-q", "origin", "main"]);
    assert_eq!(head_seq(&inst, &pin), seq + 12);
    let (_b, e) = clone_shared(&srv, &seed, &pin);
    assert_eq!(log(&e), log(&d));
}

// ------------------------------------------------------------------ bulk transfer

/// The lines clients sent.
fn sent(srv: &Srv) -> Vec<String> {
    String::from_utf8_lossy(&srv.log.as_ref().unwrap().lock().unwrap()).lines().map(str::to_owned).collect()
}

/// How many requests the client sent whose line starts with `what`.
fn requests(srv: &Srv, what: &str) -> usize {
    sent(srv).iter().filter(|l| l.contains(what)).count()
}

/// Clones and fetches use one stream, however many versions there are (D284),
/// bring the objects that single block requests bring, and leave out what git
/// has already.
#[test]
fn clone_and_fetch_by_stream() {
    let srv = start(true, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    for shared in [false, true] {
        let mut files = sample(3, 6, "stream");
        let pin = publish(&inst, &seed, &files);
        // The owner at the pin's address, and a reader with a share link.
        let (who, from) = if shared { (Who::reader(), remote(&share_all(&srv, &seed, &pin))) } else { (Who::owner(&seed), url(&srv, &pin)) };
        let (by_stream, by_block) = (who.clone().with("KUNAI_TRANSFER", "stream"), who.with("KUNAI_TRANSFER", "per-block"));
        let count = || (requests(&srv, "GET /api/v1/car/") + requests(&srv, "POST /api/v1/car "), requests(&srv, "GET /ipfs/"));
        let c0 = count();
        let (_a, a) = clone_url(&from, &by_stream);
        let c1 = count();
        assert_eq!(c1.0 - c0.0, 1, "one stream for the one version");
        assert!(c1.1 - c0.1 <= 3, "head and version records only: {}", c1.1 - c0.1);
        let (_b, b) = clone_url(&from, &by_block);
        let c2 = count();
        assert_eq!(c2.0, c1.0);
        assert!(c2.1 - c1.1 > 18);
        assert_eq!(log(&a), log(&b));

        // Two more versions, fetched together: one stream, of each what the
        // version before it lacks.
        for i in 0..2 {
            files.insert(format!("d1/sub/f{i}.txt"), FileNode::File { data: format!("edit {i}\n").into_bytes(), exec: false });
            change(&inst, &seed, &pin, &format!("d1/sub/f{i}.txt"), format!("edit {i}\n").as_bytes());
        }
        let c3 = count();
        git(&a, &by_stream, &["pull", "-q", "--ff-only"]);
        let c4 = count();
        assert_eq!(c4.0 - c3.0, 1);
        assert!(c4.1 - c3.1 <= 8, "head and version records only: {}", c4.1 - c3.1);
        git(&b, &by_block, &["pull", "-q", "--ff-only"]);
        assert_eq!(log(&a), log(&b));
        for d in [&a, &b] {
            git(d, &by_block, &["fsck", "--full", "--strict"]);
            assert_eq!(rebuilt_tree(d), git(d, &by_block, &["rev-parse", "HEAD^{tree}"]));
        }
        // Everything at once, into a new clone.
        let (_c, c) = clone_url(&from, &by_stream);
        assert_eq!(log(&c), log(&a));
        git(&c, &by_stream, &["fsck", "--full", "--strict"]);
    }
}

/// The walk back through a long history reads versions ahead, side by side,
/// and finds what it finds one by one: the same commits, the same end at a
/// removed version, and no block asked for twice on the way (D259).
#[test]
fn a_long_history_is_read_ahead() {
    let srv = start(true, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let pin = publish(&inst, &seed, &sample(1, 2, "long"));
    for i in 0..29 {
        change(&inst, &seed, &pin, "n.txt", format!("{i}\n").as_bytes());
    }
    let who = Who::owner(&seed).with("KUNAI_TRANSFER", "stream");
    let from = url(&srv, &pin);
    let (blocks, lists) = (requests(&srv, "GET /ipfs/"), requests(&srv, "?before="));
    let (_a, a) = clone_url(&from, &who);
    assert_eq!(log(&a).len(), 30);
    assert!(requests(&srv, "?before=") > lists, "nothing was read ahead");
    let asked = requests(&srv, "GET /ipfs/") - blocks;
    assert!(asked <= 2 * 30 + 3, "{asked} blocks asked for, of 30 records, 30 roots and a head");
    git(&a, &who, &["fsck", "--full", "--strict"]);
    assert_eq!(rebuilt_tree(&a), git(&a, &who, &["rev-parse", "HEAD^{tree}"]));

    // One new version: nothing is read ahead for it.
    change(&inst, &seed, &pin, "n.txt", b"new\n");
    let lists = requests(&srv, "?before=");
    git(&a, &who, &["pull", "-q", "--ff-only"]);
    assert_eq!(requests(&srv, "?before="), lists);
    let full = log(&a);

    kunai_cli::unpin(&inst, &seed, &pin, Some(7)).unwrap();
    let (_b, b) = clone_url(&from, &who);
    assert_eq!(log(&b), full[..24].to_vec(), "the history starts after the removed version");
    assert_eq!(git(&b, &who, &["rev-parse", "--is-shallow-repository"]), "true");
}

/// A push of several commits is one publish request; one of more commits
/// than a batch holds is as many as it needs.
#[test]
fn a_push_of_several_commits_is_one_batch() {
    let srv = start(true, |c| c.max_batch_versions = 4);
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let pin = publish(&inst, &seed, &sample(2, 2, "batch"));
    let me = Who::owner(&seed);
    let (_a, d) = clone(&srv, &pin, &me);
    let commit = |n: usize| {
        for i in 0..n {
            write(&d, &format!("n/{i}.txt"), format!("{i} {}\n", log(&d).len()).as_bytes());
            git(&d, &me, &["add", "-A"]);
            git(&d, &me, &["commit", "-q", "-m", &format!("c{i}")]);
        }
    };
    let seq = head_seq(&inst, &pin);
    let (b0, s0) = (requests(&srv, "POST /api/v1/publish/batch"), requests(&srv, "POST /api/v1/publish HTTP"));
    commit(3);
    git(&d, &me, &["push", "-q", "origin", "main"]);
    assert_eq!(requests(&srv, "POST /api/v1/publish/batch") - b0, 1);
    assert_eq!(head_seq(&inst, &pin), seq + 1);
    commit(9);
    git(&d, &me, &["push", "-q", "origin", "main"]);
    // 4, 4 and the last one; and the list of pins after each push.
    assert_eq!((requests(&srv, "POST /api/v1/publish/batch") - b0, requests(&srv, "POST /api/v1/publish HTTP") - s0), (4, 2));
    let (mut book, late) = kunai_cli::account::sync(&inst, &seed, kunai_cli::account::Look::Lost).unwrap();
    let rows = kunai_cli::account::list(&mut book, &srv.base, "", false).unwrap();
    assert!(late.is_none());
    assert_eq!((rows.len(), rows[0].n, rows[0].kind.as_str()), (1, 13, "folder"), "a push keeps the list in step");
    assert_eq!(head_seq(&inst, &pin), seq + 4);
    let (_b, e) = clone(&srv, &pin, &me);
    assert_eq!(log(&e), log(&d));
    assert_eq!(log(&e).len(), 13);
    git(&e, &me, &["fsck", "--full", "--strict"]);
}

/// A push and `kunai update` ask for each block of the version before
/// once: every one is a round trip. Git's listing before a push is apart:
/// the push reads the record, the body and the root again, to build on what
/// the pin is now.
#[test]
fn no_block_is_fetched_twice() {
    let srv = start(true, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let pin = publish(&inst, &seed, &sample(2, 2, "once"));
    let me = Who::owner(&seed);
    let (_a, d) = clone(&srv, &pin, &me);
    let again = |from: usize| {
        // The line after a body that ends in no newline begins with that body.
        let line = |l: &String| l.find("GET /ipfs/").map(|at| l[at..].to_string());
        let mut asked: Vec<String> = sent(&srv)[from..].iter().filter_map(line).collect();
        assert!(asked.len() > 2, "{asked:?}");
        asked.sort();
        asked.windows(2).filter(|w| w[0] == w[1]).map(|w| w[0].clone()).collect::<Vec<_>>()
    };
    write(&d, "deep/a/b/one.txt", b"1\n");
    git(&d, &me, &["add", "-A"]);
    git(&d, &me, &["commit", "-q", "-m", "one"]);
    git(&d, &me, &["push", "-q", "origin", "main"]);
    write(&d, "deep/a/b/one.txt", b"2\n");
    git(&d, &me, &["commit", "-qam", "two"]);
    let from = sent(&srv).len();
    git(&d, &me, &["push", "-q", "origin", "main"]);
    assert_eq!(again(from).len(), 3, "{:?}", again(from));
    let from = sent(&srv).len();
    change(&inst, &seed, &pin, "deep/a/b/one.txt", b"3\n");
    assert_eq!(again(from), Vec::<String>::new());
}

// ------------------------------------------------------------------ scale

/// The generator of session 1's scale test (kunai-server/tests/scale.rs),
/// unchanged: xorshift64*.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn fill(&mut self, b: &mut [u8]) {
        for c in b.chunks_mut(8) {
            let v = self.next().to_le_bytes();
            c.copy_from_slice(&v[..c.len()]);
        }
    }
    fn text(&mut self, n: usize) -> Vec<u8> {
        const A: &[u8] = b"abcdefghijklmnopqrstuvwxyz      \n";
        (0..n).map(|_| A[(self.next() % A.len() as u64) as usize]).collect()
    }
}

const SMALL: usize = 9994;

fn small_path(i: usize) -> String {
    format!("pkg{:02}/mod{}/sub{}/file{i:05}.txt", i / 1000, i / 100 % 10, i / 10 % 10)
}

/// Session 1's synthetic repository: 9,994 generated files (40 of them
/// over one chunk), a README, a 50 MiB binary and 4 symlinks: 10,000
/// entries, about 200 MiB.
fn generate(root: &Path) {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for i in 0..SMALL {
        let data = if i % 250 == 0 {
            let mut b = vec![0u8; (3 << 19) + (rng.next() % (1 << 20)) as usize];
            rng.fill(&mut b);
            b
        } else {
            let n = 2048 + (rng.next() % 10240) as usize;
            rng.text(n)
        };
        write(root, &small_path(i), &data);
    }
    let mut big = vec![0u8; 50 << 20];
    rng.fill(&mut big);
    write(root, "assets/model.bin", &big);
    write(root, "README.md", b"# Scale test\n\nA synthetic repository.\n");
    for (name, target) in [("latest", "pkg09/mod9/sub9"), ("docs", "pkg00"), ("readme", "README.md"), ("pkg05/up", "../pkg04")] {
        std::os::unix::fs::symlink(target, root.join(name)).unwrap();
    }
}

/// Session 1's synthetic repository through git: clone, a push of ten
/// changed files, a fetch of that version, and a push of ten commits.
/// Prints the times: the baseline for later performance work.
#[test]
#[ignore = "builds a 200 MiB repository; run scripts/git-scale-test.sh"]
fn session_1_scale_repository() {
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("repo");
    generate(&src);
    let (files, _) = kunai_cli::dir::read_dir(&src, kunai_cli::dir::Keep::Source).unwrap();
    assert_eq!(files.len(), 10_000);

    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let account = seed.profile_key().pin_id().to_string();
    tokio::runtime::Runtime::new().unwrap().block_on(kunai_server::admin::plan_set(srv.cfg.clone(), &account, "pro")).unwrap();
    let p = repo::publish_tree_new(&inst, &seed, Some("scale".into()), true, &|root| repo::build_files(&files, root), &no_progress).unwrap();
    let pin = PinId::parse(&p.published.pin).unwrap();
    let me = Who::owner(&seed);

    let t = std::time::Instant::now();
    let (_a, d) = clone(&srv, &pin, &me);
    let clone_s = t.elapsed().as_secs_f64();
    assert_eq!(git(&d, &me, &["ls-files"]).lines().count(), 10_000);
    git(&d, &me, &["fsck", "--full"]);
    assert_eq!(rebuilt_tree(&d), git(&d, &me, &["rev-parse", "HEAD^{tree}"]));
    let (_b, e) = clone_shared(&srv, &seed, &pin);

    let mut rng = Rng(42);
    let mut edit = |d: &Path, v: usize| {
        for k in 0..10 {
            let i = (rng.next() % SMALL as u64) as usize;
            let p = d.join(small_path(i));
            let mut b = std::fs::read(&p).unwrap();
            b.extend_from_slice(format!("\nversion {v}.{k}\n").as_bytes());
            std::fs::write(&p, b).unwrap();
        }
        git(d, &me, &["commit", "-q", "-am", &format!("version {v}")]);
    };
    edit(&d, 2);
    let t = std::time::Instant::now();
    git(&d, &me, &["push", "-q", "origin", "main"]);
    let push1_s = t.elapsed().as_secs_f64();
    let t = std::time::Instant::now();
    git(&e, &Who::reader(), &["pull", "-q", "--ff-only"]);
    let fetch1_s = t.elapsed().as_secs_f64();
    assert_eq!(log(&e), log(&d));

    for v in 3..13 {
        edit(&d, v);
    }
    let t = std::time::Instant::now();
    git(&d, &me, &["push", "-q", "origin", "main"]);
    let push10_s = t.elapsed().as_secs_f64();
    let t = std::time::Instant::now();
    git(&e, &Who::reader(), &["pull", "-q", "--ff-only"]);
    let fetch10_s = t.elapsed().as_secs_f64();
    assert_eq!(log(&e), log(&d));
    assert_eq!(log(&e).len(), 12);

    let t = std::time::Instant::now();
    let (_c, f) = clone_shared(&srv, &seed, &pin);
    let clone12_s = t.elapsed().as_secs_f64();
    assert_eq!(log(&f), log(&d));
    let report = format!(
        "{{\"files\": 10000, \"clone_secs\": {clone_s:.2}, \"push_1_commit_secs\": {push1_s:.2}, \"fetch_1_version_secs\": {fetch1_s:.2}, \
         \"push_10_commits_secs\": {push10_s:.2}, \"fetch_10_versions_secs\": {fetch10_s:.2}, \"clone_12_versions_secs\": {clone12_s:.2}}}"
    );
    eprintln!("BASELINE {report}");
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/git-scale-report.json");
    std::fs::write(out, report + "\n").unwrap();
}

#[test]
fn a_corrupted_block_fails_the_clone_and_writes_nothing() {
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let files = sample(1, 2, "bad");
    let pin = publish(&inst, &seed, &files);
    // Corrupt the stored block of one file.
    let at = kunai_core::fetch::at(&inst, &pin, Which::Latest, kunai_cli::now()).unwrap();
    let access = Reader::owner(&seed, &pin, Which::Latest).unwrap().access;
    let readme = access.find(&mut |c| kunai_core::fetch::Source::block(&inst, c), &at.version, "README.md").unwrap().unwrap();
    tokio::runtime::Runtime::new().unwrap().block_on(srv._state.store.damage_for_tests(&readme.child.cid.to_string())).unwrap();
    let t = tempfile::tempdir().unwrap();
    let o = git_in(t.path(), &Who::reader(), &["init", "-q", "r"]);
    assert!(o.ok);
    let d = t.path().join("r");
    git(&d, &Who::reader(), &["remote", "add", "origin", &remote(&share_all(&srv, &seed, &pin))]);
    let o = git_in(&d, &Who::reader(), &["fetch", "origin"]);
    assert!(!o.ok, "a corrupted block must fail the fetch");
    assert!(o.stderr.to_lowercase().contains("hash") || o.stderr.contains("does not match"), "{}", o.stderr);
    // No object, no pack and no ref were written.
    assert_eq!(
        git(&d, &Who::reader(), &["count-objects", "-v"]).lines().filter(|l| l.starts_with("count:") || l.starts_with("in-pack:")).collect::<Vec<_>>(),
        vec!["count: 0", "in-pack: 0"]
    );
    let packs: Vec<_> = std::fs::read_dir(d.join(".git/objects/pack")).unwrap().collect();
    assert!(packs.is_empty(), "{packs:?}");
    assert!(!git_in(&d, &Who::reader(), &["rev-parse", "--verify", "origin/main"]).ok);
}

/// Of a large fetch git gets the files in parts, while the rest still comes.
/// One that breaks off then leaves files and nothing that names them, so that
/// the next does not take a commit or a folder for complete.
#[test]
fn a_large_fetch_that_breaks_off_leaves_nothing_half_done() {
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let mut files = sample(1, 2, "large");
    for (i, d) in noise(40 << 20).chunks(1_000_000).enumerate() {
        files.insert(format!("m/{i}"), FileNode::File { data: d.to_vec(), exec: false });
    }
    let pin = publish(&inst, &seed, &files);
    let me = Who::owner(&seed);
    let packs =
        |d: &Path| std::fs::read_dir(d.join(".git/objects/pack")).unwrap().filter(|e| e.as_ref().unwrap().path().extension() == Some("pack".as_ref())).count();
    let kinds =
        |d: &Path| git(d, &me, &["cat-file", "--batch-all-objects", "--batch-check=%(objecttype)"]).lines().map(str::to_string).collect::<BTreeSet<_>>();
    let (_a, a) = clone(&srv, &pin, &me);
    assert_eq!(packs(&a), 3, "two of files, and one that names them");
    git(&a, &me, &["fsck", "--full", "--strict"]);

    // The one large file is the last to be written.
    let at = kunai_core::fetch::at(&inst, &pin, Which::Latest, kunai_cli::now()).unwrap();
    let access = Reader::owner(&seed, &pin, Which::Latest).unwrap().access;
    let big = access.find(&mut |c| kunai_core::fetch::Source::block(&inst, c), &at.version, "assets/big.bin").unwrap().unwrap();
    tokio::runtime::Runtime::new().unwrap().block_on(srv._state.store.damage_for_tests(&big.child.cid.to_string())).unwrap();
    let t = tempfile::tempdir().unwrap();
    git(t.path(), &me, &["init", "-q", "r"]);
    let d = t.path().join("r");
    git(&d, &me, &["remote", "add", "origin", &url(&srv, &pin)]);
    let o = git_in(&d, &me, &["fetch", "origin"]);
    assert!(!o.ok && o.stderr.contains("does not match"), "{}", o.stderr);
    assert_eq!(kinds(&d), BTreeSet::from(["blob".to_string()]));
    assert!(std::fs::read_dir(d.join(".git/objects")).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().starts_with("tmp")));

    change(&inst, &seed, &pin, "assets/big.bin", b"small now\n");
    git(&d, &me, &["fetch", "-q", "--depth", "1", "origin"]);
    git(&d, &me, &["fsck", "--full", "--strict"]);
    git(&d, &me, &["checkout", "-q", "main"]);
    assert_eq!(std::fs::read(d.join("m/7")).unwrap(), std::fs::read(a.join("m/7")).unwrap());
}

/// A push honours a re-key: a folder that was locked, deleted and made again
/// by git stays out of reach of an old key, and so does what is built when
/// the re-keyed version itself was removed.
#[test]
fn a_push_after_a_rekey_does_not_bring_an_old_key_back() {
    use kunai_core::access::{Access, Shared};
    use kunai_core::fetch::{Source, Which, at};
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let me = Who::owner(&seed);
    let pin = publish(&inst, &seed, &sample(2, 3, "one"));
    change(&inst, &seed, &pin, "team/plan.txt", b"plan\n");
    // Tests in one process share the counter of indices.
    let owner = Access::Owner { seed: seed.clone(), index: kunai_cli::index_of(&seed, &pin).unwrap() };
    let key_of = |path: &str| {
        let v = at(&inst, &pin, Which::Latest, 0).unwrap().version;
        if path.is_empty() {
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
        let f = owner.find(&mut |c| inst.block(c), &v, path).unwrap().unwrap();
        Access::Shared(Shared {
            name: Some(f.child.entry.name.clone()),
            key: f.child.key,
            route: f.route,
            version: None,
            follow: None,
            fork: false,
            forked: None,
        })
    };
    let opens = |a: &Access| {
        let v = at(&inst, &pin, Which::Latest, 0).unwrap().version;
        matches!(a.top(&mut |c| inst.block(c), &v), Ok(Some(_)))
    };
    let rekey = |path: &str| kunai_cli::rekey::rekey(&inst, &seed, &pin, path, &|_, _, _, _| {}).unwrap().published.n;
    let push = |d: &Path, what: &str| {
        git(d, &me, &["add", "-A"]);
        git(d, &me, &["commit", "-q", "-m", what]);
        let o = git_in(d, &me, &["push", "origin", "main"]);
        assert!(o.ok, "{what}: {}", o.stderr);
    };
    let old = key_of("team");
    assert!(opens(&old));
    rekey("team");
    let (_a, d) = clone(&srv, &pin, &me);
    assert_eq!(std::fs::read(d.join("team/plan.txt")).unwrap(), b"plan\n");
    std::fs::remove_dir_all(d.join("team")).unwrap();
    push(&d, "delete");
    write(&d, "team/plan.txt", b"plan again\n");
    push(&d, "make again");
    assert!(!opens(&old), "made again with git, the old key opens it");

    // The version that re-keyed is unpinned: the next one is built from the
    // files, not from the tree before the re-key.
    let old = key_of("team");
    let n = rekey("team");
    kunai_cli::unpin(&inst, &seed, &pin, Some(n)).unwrap();
    let (_b, d) = clone(&srv, &pin, &me);
    write(&d, "note.txt", b"1\n");
    push(&d, "on top of a removed re-key");
    assert!(!opens(&old), "built on the version before the re-key");
    let whole = key_of("");
    let n = rekey("");
    kunai_cli::unpin(&inst, &seed, &pin, Some(n)).unwrap();
    let (_c, d) = clone(&srv, &pin, &me);
    write(&d, "note.txt", b"2\n");
    push(&d, "on top of a removed re-key of the whole pin");
    assert!(!opens(&whole) && opens(&key_of("team")));
    let (_e, d) = clone(&srv, &pin, &me);
    assert_eq!(std::fs::read(d.join("note.txt")).unwrap(), b"2\n");

    // Share links made after a re-key clone too: their history starts at it.
    let (_f, d) = clone_shared(&srv, &seed, &pin);
    assert_eq!(std::fs::read(d.join("note.txt")).unwrap(), b"2\n");
    git(&d, &Who::reader(), &["fsck", "--full"]);
}

/// An everyday push starts git once, to read objects. Each more would cost
/// it as much as a round trip.
#[test]
fn an_everyday_push_starts_few_programs() {
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let pin = publish(&inst, &seed, &sample(2, 2, "few"));
    let me = Who::owner(&seed);
    let (t, d) = clone(&srv, &pin, &me);
    let trace = t.path().join("trace");
    for (n, merge) in [(1, false), (3, false), (1, true)] {
        if merge {
            git(&d, &me, &["checkout", "-qb", "side"]);
            write(&d, "side.txt", b"side\n");
            git(&d, &me, &["add", "-A"]);
            git(&d, &me, &["commit", "-qm", "side"]);
            git(&d, &me, &["checkout", "-q", "main"]);
        }
        for i in 0..n {
            write(&d, "n.txt", format!("{n} {i} {merge}\n").as_bytes());
            git(&d, &me, &["add", "-A"]);
            git(&d, &me, &["commit", "-qm", "more"]);
        }
        if merge {
            git(&d, &me, &["merge", "-q", "--no-ff", "-m", "merge", "side"]);
        }
        let _ = std::fs::remove_file(&trace);
        git(&d, &me.clone().with("GIT_TRACE", trace.to_str().unwrap()), &["push", "-q", "origin", "main"]);
        let trace = std::fs::read_to_string(&trace).unwrap();
        let ran: Vec<&str> = trace.lines().filter(|l| l.contains("trace: built-in: git") && !l.contains("git push")).collect();
        assert_eq!(ran.len(), 1, "{ran:#?}");
    }
    let (_b, e) = clone(&srv, &pin, &me);
    assert_eq!(git(&d, &me, &["rev-list", "main"]), git(&e, &me, &["rev-list", "main"]));
}
