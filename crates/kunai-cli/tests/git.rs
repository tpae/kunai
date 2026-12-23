//! Real git against a real kunai-server in-process, through the
//! git-remote-kunai binary: clone, fetch and push, with every object
//! checked against objects git makes itself. With KUNAI_TEST_KUBO and
//! KUNAI_TEST_GATEWAY set, clones from Kubo's gateway are compared too.

use kunai_cli::Instance;
use kunai_cli::repo::{self, FileNode};
use kunai_core::keys::Seed;
use kunai_core::pinid::PinId;
use kunai_server::{AppState, Config};
use std::collections::BTreeMap;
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

/// Who runs git: a reader (no key), the owner (`KUNAI_SEED`), and extra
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

fn clone(srv: &Srv, pin: &PinId, who: &Who) -> (tempfile::TempDir, PathBuf) {
    let t = tempfile::tempdir().unwrap();
    git(t.path(), who, &["clone", "-q", &url(srv, pin), "r"]);
    let d = t.path().join("r");
    (t, d)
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

fn sample(dirs: usize, per: usize, tag: &str) -> BTreeMap<String, FileNode> {
    let mut m = BTreeMap::new();
    for d in 0..dirs {
        for f in 0..per {
            m.insert(format!("d{d}/sub/f{f}.txt"), FileNode::File { data: format!("{tag} {d}/{f}\n").into_bytes(), exec: false });
        }
    }
    let big: Vec<u8> = (0..(2 * (1 << 20) + 12345)).map(|i: u32| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
    m.insert("assets/big.bin".into(), FileNode::File { data: big, exec: false });
    m.insert("bin/run.sh".into(), FileNode::File { data: b"#!/bin/sh\necho hi\n".to_vec(), exec: true });
    m.insert("latest".into(), FileNode::Symlink(b"d0/sub/f0.txt".to_vec()));
    m.insert("README.md".into(), FileNode::File { data: format!("# {tag}\n").into_bytes(), exec: false });
    m
}

fn publish(inst: &Instance, seed: &Seed, files: &BTreeMap<String, FileNode>, private: bool) -> PinId {
    let p = repo::publish_tree_new(inst, seed, private, Some("repo".into()), false, &|seal| Ok(repo::build_files(files, seal)?), &no_progress)
        .unwrap();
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
    let pin = publish(&inst, &seed, &files, false);

    let (_t, d) = clone(&srv, &pin, &Who::reader());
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
    };
    let p = kunai_cli::publish_new(&inst, &seed, b"# Notes\n\nfirst\n", meta, false).unwrap();
    let pin = PinId::parse(&p.pin).unwrap();
    kunai_cli::update(&inst, &seed, &pin, b"# Notes\n\nsecond\n", None).unwrap();
    let (_t, d) = clone(&srv, &pin, &Who::reader());
    let names: Vec<String> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|n| n != ".git").collect();
    assert_eq!(names, vec!["pin.md".to_string()]);
    assert_eq!(std::fs::read(d.join("pin.md")).unwrap(), b"# Notes\n\nsecond\n");
    assert_eq!(log(&d).len(), 2);
    git(&d, &Who::reader(), &["fsck", "--full", "--strict"]);
    assert_eq!(rebuilt_tree(&d), git(&d, &Who::reader(), &["rev-parse", "HEAD^{tree}"]));
}

#[test]
fn clone_a_private_repository_as_owner_and_reader_and_fetch_after_revocation() {
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let files = sample(2, 3, "secret");
    let p = repo::publish_tree_new(&inst, &seed, true, None, false, &|seal| Ok(repo::build_files(&files, seal)?), &no_progress).unwrap();
    let pin = PinId::parse(&p.published.pin).unwrap();
    let key = kunai_core::links::parse(&p.published.link).unwrap().key.unwrap();
    let key_s = kunai_core::util::b64url(&key);

    // No key: a clear error.
    let t = tempfile::tempdir().unwrap();
    let o = git_in(t.path(), &Who::reader(), &["clone", "-q", &url(&srv, &pin), "r"]);
    assert!(!o.ok && o.stderr.contains("KUNAI_LINK_KEY"), "{}", o.stderr);

    let (_a, owner) = clone(&srv, &pin, &Who::owner(&seed));
    let (_b, reader) = clone(&srv, &pin, &Who::reader().with("KUNAI_LINK_KEY", &key_s));
    let t2 = tempfile::tempdir().unwrap();
    git(t2.path(), &Who::reader(), &["clone", "-q", &format!("{}#k={key_s}", url(&srv, &pin)), "r"]);
    let frag = t2.path().join("r");
    assert_eq!(std::fs::read(owner.join("d1/sub/f2.txt")).unwrap(), b"secret 1/2\n");
    assert_eq!(log(&owner), log(&reader));
    assert_eq!(log(&owner), log(&frag));
    git(&reader, &Who::reader(), &["fsck", "--full", "--strict"]);
    assert_eq!(rebuilt_tree(&reader), git(&reader, &Who::reader(), &["rev-parse", "HEAD^{tree}"]));

    // The owner revokes the link and publishes: the old key cannot fetch.
    let r = kunai_cli::revoke(&inst, &seed, &pin).unwrap();
    change(&inst, &seed, &pin, "after.txt", b"after the revocation\n");
    let o = git_in(&reader, &Who::reader().with("KUNAI_LINK_KEY", &key_s), &["fetch"]);
    assert!(!o.ok && o.stderr.contains("revocation"), "{}", o.stderr);
    let new_key = kunai_core::links::parse(&r.link).unwrap().key.unwrap();
    git(&reader, &Who::reader().with("KUNAI_LINK_KEY", &kunai_core::util::b64url(&new_key)), &["pull", "-q", "--ff-only"]);
    assert_eq!(std::fs::read(reader.join("after.txt")).unwrap(), b"after the revocation\n");
    git(&owner, &Who::owner(&seed), &["pull", "-q", "--ff-only"]);
    assert_eq!(log(&owner), log(&reader));
}

#[test]
fn a_removed_version_is_a_shallow_boundary() {
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let pin = publish(&inst, &seed, &sample(1, 2, "one"), false);
    change(&inst, &seed, &pin, "two.txt", b"2\n");
    change(&inst, &seed, &pin, "three.txt", b"3\n");
    let (_a, before) = clone(&srv, &pin, &Who::reader());
    let full = log(&before);
    assert_eq!(full.len(), 3);

    kunai_cli::unpin(&inst, &seed, &pin, Some(1)).unwrap();
    let (_b, after) = clone(&srv, &pin, &Who::reader());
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

#[test]
fn clones_from_the_instance_and_from_a_gateway_are_identical() {
    let Ok(gw) = std::env::var("KUNAI_TEST_GATEWAY") else {
        eprintln!("skipped: set KUNAI_TEST_KUBO and KUNAI_TEST_GATEWAY");
        return;
    };
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let pin = publish(&inst, &seed, &sample(2, 3, "gw"), false);
    change(&inst, &seed, &pin, "x.txt", b"x\n");
    let (_a, a) = clone(&srv, &pin, &Who::reader());
    let (_b, b) = clone(&srv, &pin, &Who::reader().with("KUNAI_GATEWAY", &gw));
    assert_eq!(log(&a), log(&b));
    git(&b, &Who::reader(), &["fsck", "--full", "--strict"]);
}

#[test]
fn the_helper_never_sends_a_link_key_or_a_seed() {
    let srv = start(true, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let files = sample(1, 2, "rec");
    let p = repo::publish_tree_new(&inst, &seed, true, None, false, &|seal| Ok(repo::build_files(&files, seal)?), &no_progress).unwrap();
    let pin = PinId::parse(&p.published.pin).unwrap();
    let key = kunai_core::links::parse(&p.published.link).unwrap().key.unwrap();
    let key_s = kunai_core::util::b64url(&key);
    // Only the helper's own requests count.
    srv.log.as_ref().unwrap().lock().unwrap().clear();

    let (_a, reader) = clone(&srv, &pin, &Who::reader().with("KUNAI_LINK_KEY", &key_s));
    let t = tempfile::tempdir().unwrap();
    git(t.path(), &Who::reader(), &["clone", "-q", &format!("{}#k={key_s}", url(&srv, &pin)), "r"]);
    let (_b, owner) = clone(&srv, &pin, &Who::owner(&seed));
    std::fs::write(owner.join("pushed.txt"), "pushed\n").unwrap();
    git(&owner, &Who::owner(&seed), &["add", "-A"]);
    git(&owner, &Who::owner(&seed), &["commit", "-q", "-m", "push"]);
    git(&owner, &Who::owner(&seed), &["push", "-q", "origin", "main"]);
    git(&reader, &Who::reader().with("KUNAI_LINK_KEY", &key_s), &["pull", "-q", "--ff-only"]);

    let sent = srv.log.as_ref().unwrap().lock().unwrap().clone();
    assert!(sent.len() > 1000, "requests were recorded");
    let index = kunai_cli::index_of(&seed, &pin).unwrap();
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let mut secrets: Vec<(String, Vec<u8>)> = vec![
        ("seed text".into(), seed.to_text().into_bytes()),
        ("link key".into(), key.to_vec()),
        ("link key b64url".into(), key_s.clone().into_bytes()),
        ("link key hex".into(), hex(&key).into_bytes()),
    ];
    for e in 0..2 {
        let ck = seed.content_key(index, e);
        secrets.push((format!("content key {e}"), ck.to_vec()));
        secrets.push((format!("content key {e} b64url"), kunai_core::util::b64url(&ck).into_bytes()));
    }
    for g in 0..2 {
        let lk = seed.link_key(index, g);
        secrets.push((format!("link key {g}"), lk.to_vec()));
        secrets.push((format!("link key {g} b64url"), kunai_core::util::b64url(&lk).into_bytes()));
    }
    for (what, s) in secrets {
        assert!(!sent.windows(s.len()).any(|w| w == s.as_slice()), "the helper sent the {what}");
    }
    // And nothing private in the clear.
    assert!(!String::from_utf8_lossy(&sent).contains("pushed\n"));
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
    let pin = publish(&inst, &seed, &sample(2, 2, "base"), false);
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

    let (_b, e) = clone(&srv, &pin, &Who::reader());
    assert_eq!(log(&e), local, "identical commit IDs after a round trip");
    git(&e, &Who::reader(), &["fsck", "--full", "--strict"]);
    assert_eq!(std::fs::read(e.join("assets/large.bin")).unwrap(), large);
    assert_eq!(
        git(&e, &Who::reader(), &["cat-file", "commit", &local[1]]),
        git(&d, &Who::reader(), &["cat-file", "commit", &local[1]]),
    );
    // The CLI reads what git pushed.
    let (st, _, _) = kunai_core::fetch::latest(&inst, &pin, kunai_cli::now()).unwrap();
    assert_eq!(st.latest_n, 4);
    // A further push from the second clone, then fetch in the first.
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
    let pin = publish(&inst, &seed, &sample(1, 2, "r"), false);
    let me = Who::owner(&seed);
    let (_a, d) = clone(&srv, &pin, &me);
    let seq = head_seq(&inst, &pin);
    let refused = |d: &Path, args: &[&str], rule: &str| {
        let o = git_in(d, &me, args);
        assert!(!o.ok, "{args:?} should be refused");
        assert!(o.stderr.contains(rule), "{args:?}: expected {rule:?} in\n{}", o.stderr);
        assert_eq!(head_seq(&inst, &pin), seq, "{args:?} published something");
    };

    // A merge commit.
    git(&d, &me, &["checkout", "-q", "-b", "side"]);
    write(&d, "side.txt", b"side\n");
    git(&d, &me, &["add", "-A"]);
    git(&d, &me, &["commit", "-q", "-m", "side"]);
    git(&d, &me, &["checkout", "-q", "main"]);
    write(&d, "main.txt", b"main\n");
    git(&d, &me, &["add", "-A"]);
    git(&d, &me, &["commit", "-q", "-m", "main"]);
    git(&d, &me, &["merge", "-q", "--no-edit", "side"]);
    refused(&d, &["push", "origin", "main"], "no merges");
    git(&d, &me, &["reset", "-q", "--hard", "origin/main"]);
    // Another branch, and a tag.
    refused(&d, &["push", "origin", "side"], "main only");
    git(&d, &me, &["tag", "v1"]);
    refused(&d, &["push", "origin", "v1"], "no tags");
    // Deleting main.
    refused(&d, &["push", "origin", ":main"], "no deletes");
    // A submodule.
    let sub = git(&d, &me, &["rev-parse", "HEAD"]);
    git(&d, &me, &["update-index", "--add", "--cacheinfo", &format!("160000,{sub},vendor/lib")]);
    git(&d, &me, &["commit", "-q", "-m", "submodule"]);
    refused(&d, &["push", "origin", "main"], "no submodules");
    git(&d, &me, &["reset", "-q", "--hard", "origin/main"]);
    // A file over the plan's file size, in the second of two commits: the
    // first is not published either.
    write(&d, "ok.txt", b"fine\n");
    git(&d, &me, &["add", "-A"]);
    git(&d, &me, &["commit", "-q", "-m", "fine"]);
    write(&d, "huge.bin", &vec![7u8; 5 << 20]);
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
    refused(&d, &["push", "-f", "origin", "main"], "no force pushes");
    git(&d, &me, &["reset", "-q", "--hard", "origin/main"]);
    // Someone without the key.
    write(&d, "x.txt", b"x\n");
    git(&d, &me, &["add", "-A"]);
    git(&d, &me, &["commit", "-q", "-m", "x"]);
    let o = git_in(&d, &Who::reader(), &["push", "origin", "main"]);
    assert!(!o.ok && o.stderr.contains("KUNAI_SEED"), "{}", o.stderr);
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
    };
    for private in [false, true] {
        let p = kunai_cli::publish_new(&inst, &seed, b"# Notes\n", meta.clone(), private).unwrap();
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
        let g = kunai_cli::get(&inst, &srv.base, &kunai_core::links::parse(&p.link).unwrap()).unwrap();
        assert_eq!(g.text, "# Notes\n\nthird\n");
    }
}

#[test]
fn a_new_pin_starts_from_one_commit() {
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
    // Two commits to a new pin: refused, with what to do instead.
    let pin = seed.pin_key(5).pin_id();
    git(&d, &me, &["remote", "add", "origin", &url(&srv, &pin)]);
    let o = git_in(&d, &me, &["push", "origin", "main"]);
    assert!(!o.ok && o.stderr.contains("kunai publish") && o.stderr.contains("no history import"), "{}", o.stderr);
    assert!(!inst.pin_exists(&pin).unwrap());
    // One parentless commit: a new pin.
    git(&d, &me, &["checkout", "-q", "--orphan", "fresh"]);
    git(&d, &me, &["commit", "-q", "-m", "only"]);
    git(&d, &me.clone().with("KUNAI_PUBLIC", "1"), &["push", "-q", "origin", "fresh:main"]);
    let (_b, e) = clone(&srv, &pin, &Who::reader());
    assert_eq!(log(&e), vec![git(&d, &me, &["rev-parse", "fresh"])]);
    assert_eq!(std::fs::read(e.join("two.txt")).unwrap(), b"two\n");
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

/// Session 3, milestone 0: a public pin cannot be taken back, so a new pin
/// from git push is private unless `KUNAI_PUBLIC=1` asks for a public one.
#[test]
fn a_new_pin_from_git_push_is_private_by_default() {
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let me = Who::owner(&seed);

    let private = |pin: &PinId| kunai_core::fetch::latest(&inst, pin, kunai_cli::now()).unwrap().0.private;
    let (_t, d, pin) = unpublished(&srv, &seed, 0);
    let o = git_in(&d, &me, &["push", "origin", "main"]);
    assert!(o.ok, "{}", o.stderr);
    assert!(private(&pin), "a new pin from git push must be private:\n{}", o.stderr);
    assert!(o.stderr.contains(&format!("new pin {pin}: private")), "{}", o.stderr);
    assert!(o.stderr.contains(&format!("kunai link {}/p/{pin}", srv.base)), "{}", o.stderr);
    // Without the key: refused. With the link `kunai link` prints: read.
    let t = tempfile::tempdir().unwrap();
    assert!(!git_in(t.path(), &Who::reader(), &["clone", "-q", &url(&srv, &pin), "r"]).ok);
    let link = kunai_cli::share_link(&inst, &seed, &pin).unwrap();
    let key = kunai_core::links::parse(&link.link).unwrap().key.unwrap();
    assert!(!o.stderr.contains(&kunai_core::util::b64url(&key)), "the push output must not show the link key");
    let (_b, e) = clone(&srv, &pin, &Who::reader().with("KUNAI_LINK_KEY", &kunai_core::util::b64url(&key)));
    assert_eq!(log(&e), log(&d));
    // It stays private, and later pushes say nothing about a new pin.
    write(&d, "more.txt", b"more\n");
    git(&d, &me, &["add", "-A"]);
    git(&d, &me, &["commit", "-q", "-m", "second"]);
    let o = git_in(&d, &me.clone().with("KUNAI_PUBLIC", "1"), &["push", "origin", "main"]);
    assert!(o.ok && !o.stderr.contains("new pin"), "{}", o.stderr);
    assert!(private(&pin));

    // Public only when asked, and KUNAI_PRIVATE=1 wins.
    let (_t, d, pin) = unpublished(&srv, &seed, 1);
    let o = git_in(&d, &me.clone().with("KUNAI_PUBLIC", "1"), &["push", "origin", "main"]);
    assert!(o.ok && o.stderr.contains(&format!("new pin {pin}: public")), "{}", o.stderr);
    assert!(!private(&pin));
    let (_t, d, pin) = unpublished(&srv, &seed, 2);
    git(&d, &me.clone().with("KUNAI_PUBLIC", "1").with("KUNAI_PRIVATE", "1"), &["push", "-q", "origin", "main"]);
    assert!(private(&pin));
}

/// A push to a public pin is scanned for secrets like `kunai publish`,
/// before anything is staged: every new or changed file of every pushed
/// commit. `KUNAI_ALLOW_SECRETS=1` lets it through; a private pin is not
/// scanned.
#[test]
fn a_secret_stops_a_push_to_a_public_pin() {
    let srv = start(true, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let me = Who::owner(&seed);
    let key = "aws_key = AKIAIOSFODNN7EXAMPLQ\n";
    let commit = |d: &Path, path: &str, text: &str| {
        write(d, path, text.as_bytes());
        git(d, &me, &["add", "-A"]);
        git(d, &me, &["commit", "-q", "-m", path]);
    };
    let staged = |srv: &Srv| requests(srv, "/api/v1/stage") + requests(srv, "/api/v1/publish");
    let refused = |srv: &Srv, d: &Path, who: &Who, args: &[&str], what: &[&str]| {
        let before = staged(srv);
        let o = git_in(d, who, args);
        assert!(!o.ok, "{}", o.stderr);
        for w in what {
            assert!(o.stderr.contains(w), "{w:?} is not in:\n{}", o.stderr);
        }
        assert!(!o.stderr.contains("AKIAIOSFODNN7EXAMPLQ"), "the secret itself is printed:\n{}", o.stderr);
        assert_eq!(staged(srv), before, "something was sent");
    };

    // An existing public repository.
    let pin = publish(&inst, &seed, &sample(2, 2, "scan"), false);
    let (_t, d) = clone(&srv, &pin, &me);
    commit(&d, "conf/deploy.env", &format!("# settings\n{key}"));
    let found = ["conf/deploy.env:2", "AWS access key", "KUNAI_ALLOW_SECRETS=1"];
    refused(&srv, &d, &me, &["push", "origin", "main"], &found);
    refused(&srv, &d, &me, &["push", "--dry-run", "origin", "main"], &found);
    // Taking it out in a later commit does not help: the first commit
    // would be published too, as a version of its own.
    commit(&d, "conf/deploy.env", "# settings\n");
    refused(&srv, &d, &me, &["push", "origin", "main"], &found);
    assert_eq!(latest_n(&inst, &pin), 1);
    // The override says what it lets through.
    let o = git_in(&d, &me.clone().with("KUNAI_ALLOW_SECRETS", "1"), &["push", "origin", "main"]);
    assert!(o.ok && o.stderr.contains("conf/deploy.env:2"), "{}", o.stderr);
    assert_eq!(latest_n(&inst, &pin), 3);
    // What is published already and unchanged is not looked at again.
    commit(&d, "conf/deploy.env", &format!("# settings\n{key}"));
    git(&d, &me.clone().with("KUNAI_ALLOW_SECRETS", "1"), &["push", "-q", "origin", "main"]);
    commit(&d, "other.txt", "nothing here\n");
    let o = git_in(&d, &me, &["push", "origin", "main"]);
    assert!(o.ok && !o.stderr.contains("deploy.env"), "{}", o.stderr);

    // Files that are not text are left alone, as in the CLI.
    let mut bin = key.as_bytes().to_vec();
    bin.push(0);
    write(&d, "blob.bin", &bin);
    git(&d, &me, &["add", "-A"]);
    git(&d, &me, &["commit", "-q", "-m", "binary"]);
    git(&d, &me, &["push", "-q", "origin", "main"]);

    // A new pin: refused if public, not looked at if private. Its index is
    // far from the one `publish` took above, which depends on what other
    // tests have published: they share the CLI's next index.
    let (_t, d, pin) = unpublished(&srv, &seed, 1000);
    write(&d, "key.txt", key.as_bytes());
    git(&d, &me, &["add", "-A"]);
    git(&d, &me, &["commit", "-q", "--amend", "-m", "first"]);
    refused(&srv, &d, &me.clone().with("KUNAI_PUBLIC", "1"), &["push", "origin", "main"], &["key.txt:1", "AWS access key"]);
    git(&d, &me, &["push", "-q", "origin", "main"]);
    assert_eq!(latest_n(&inst, &pin), 1);

    // A public pin of a single file.
    let p = kunai_cli::publish_new(&inst, &seed, b"plain\n", kunai_core::lang::meta_for("text", None), false).unwrap();
    let (_t, d) = clone(&srv, &PinId::parse(&p.pin).unwrap(), &me);
    commit(&d, "pin.txt", key);
    refused(&srv, &d, &me, &["push", "origin", "main"], &["pin.txt:1", "AWS access key"]);
    git(&d, &me.clone().with("KUNAI_ALLOW_SECRETS", "1"), &["push", "-q", "origin", "main"]);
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
    for private in [false, true] {
        let pin = publish(&inst, &seed, &sample(2, 3, "one"), private);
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
        assert!(o.stderr.contains("git reset --keep") && o.stderr.contains("signature"), "{}", o.stderr);
        assert_eq!((latest_n(&inst, &pin), head_seq(&inst, &pin)), (7, 5), "three versions, one publish");
        // What was published builds on the removed version's commit, and
        // origin/main names it.
        let (_d, check) = clone(&srv, &pin, &Who { env: vec![], ..me.clone() });
        let got = log(&check);
        assert_eq!(got.len(), 3, "three versions, then the removed one");
        assert_eq!(git(&fresh, &me, &["rev-parse", "origin/main"]), got[0]);
        let bottom = git(&check, &me, &["cat-file", "commit", &got[2]]);
        assert!(bottom.contains(&format!("parent {before}")), "{bottom}");
        assert_eq!(git(&fresh, &me, &["rev-parse", "main^{tree}"]), git(&check, &me, &["rev-parse", "HEAD^{tree}"]));
        // The advice works, and the next push is an ordinary one.
        git(&fresh, &me, &["reset", "-q", "--keep", "origin/main"]);
        git(&fresh, &me, &["fsck", "--full"]);
        assert_eq!(log(&fresh), got);
        commit(&fresh, "seven.txt", b"7\n");
        let o = git_in(&fresh, &me, &["push", "origin", "main"]);
        assert!(o.ok && !o.stderr.contains("reset --keep"), "{}", o.stderr);
        assert_eq!((latest_n(&inst, &pin), head_seq(&inst, &pin)), (8, 6));

        // A commit on an older version is still not a fast-forward.
        git(&fresh, &me, &["checkout", "-q", "--detach", "HEAD~1"]);
        commit(&fresh, "side.txt", b"x\n");
        assert!(!git_in(&fresh, &me, &["push", "origin", "HEAD:main"]).ok);
        assert_eq!((latest_n(&inst, &pin), head_seq(&inst, &pin)), (8, 6));
    }
}

/// The same for a pin that holds a single file, and for a pin all of whose
/// versions were removed.
#[test]
fn push_after_the_latest_version_of_a_single_file_was_removed() {
    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let me = Who::owner(&seed);
    let p = kunai_cli::publish_new(&inst, &seed, b"one\n", kunai_core::lang::meta_for("text", None), true).unwrap();
    let pin = PinId::parse(&p.pin).unwrap();
    kunai_cli::update(&inst, &seed, &pin, b"two\n", None).unwrap();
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
    let pin = publish(&inst, &seed, &files, false);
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
    let (_b, e) = clone(&srv, &pin, &Who::reader());
    assert_eq!(log(&e), log(&d));
}

// ------------------------------------------------------------------ bulk transfer

/// How many requests the client sent whose line starts with `what`.
fn requests(srv: &Srv, what: &str) -> usize {
    let log = srv.log.as_ref().unwrap().lock().unwrap();
    String::from_utf8_lossy(&log).lines().filter(|l| l.contains(what)).count()
}

/// Clones and fetches use one stream per version, bring the objects that
/// single block requests bring, and leave out what git has already.
#[test]
fn clone_and_fetch_by_stream() {
    let srv = start(true, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    for private in [false, true] {
        let mut files = sample(3, 6, "stream");
        let pin = publish(&inst, &seed, &files, private);
        let who = Who::owner(&seed);
        let (by_stream, by_block) = (who.clone().with("KUNAI_TRANSFER", "stream"), who.with("KUNAI_TRANSFER", "per-block"));
        let count = || (requests(&srv, "/car"), requests(&srv, "GET /api/v1/blocks/"));
        let c0 = count();
        let (_a, a) = clone(&srv, &pin, &by_stream);
        let c1 = count();
        assert_eq!(c1.0 - c0.0, 1, "one stream for the one version");
        assert!(c1.1 - c0.1 <= 3, "head and version records only: {}", c1.1 - c0.1);
        let (_b, b) = clone(&srv, &pin, &by_block);
        let c2 = count();
        assert_eq!(c2.0, c1.0);
        assert!(c2.1 - c1.1 > 18);
        assert_eq!(log(&a), log(&b));

        // Two more versions, fetched together: two streams, each with what
        // the version before it lacks.
        for i in 0..2 {
            files.insert(format!("d1/sub/f{i}.txt"), FileNode::File { data: format!("edit {i}\n").into_bytes(), exec: false });
            change(&inst, &seed, &pin, &format!("d1/sub/f{i}.txt"), format!("edit {i}\n").as_bytes());
        }
        let (c3, h3) = (count(), requests(&srv, "/car?have="));
        git(&a, &by_stream, &["pull", "-q", "--ff-only"]);
        let c4 = count();
        assert_eq!(c4.0 - c3.0, 2);
        assert_eq!(requests(&srv, "/car?have=") - h3, 2);
        git(&b, &by_block, &["pull", "-q", "--ff-only"]);
        assert_eq!(log(&a), log(&b));
        for d in [&a, &b] {
            git(d, &by_block, &["fsck", "--full", "--strict"]);
            assert_eq!(rebuilt_tree(d), git(d, &by_block, &["rev-parse", "HEAD^{tree}"]));
        }
        // Everything at once, into a new clone.
        let (_c, c) = clone(&srv, &pin, &by_stream);
        assert_eq!(log(&c), log(&a));
        git(&c, &by_stream, &["fsck", "--full", "--strict"]);
    }
}

/// A push of several commits is one publish request; one of more commits
/// than a batch holds is as many as it needs.
#[test]
fn a_push_of_several_commits_is_one_batch() {
    let srv = start(true, |c| c.max_batch_versions = 4);
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    for private in [false, true] {
        let pin = publish(&inst, &seed, &sample(2, 2, "batch"), private);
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
        // 4, 4 and the last one alone.
        assert_eq!((requests(&srv, "POST /api/v1/publish/batch") - b0, requests(&srv, "POST /api/v1/publish HTTP") - s0), (3, 1));
        assert_eq!(head_seq(&inst, &pin), seq + 4);
        let (_b, e) = clone(&srv, &pin, &me);
        assert_eq!(log(&e), log(&d));
        assert_eq!(log(&e).len(), 13);
        git(&e, &me, &["fsck", "--full", "--strict"]);
    }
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
    let (files, _) = kunai_cli::dir::read_dir(&src, true).unwrap();
    assert_eq!(files.len(), 10_000);

    let srv = start(false, |_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let account = seed.profile_key().pin_id().to_string();
    tokio::runtime::Runtime::new().unwrap().block_on(kunai_server::admin::plan_set(srv.cfg.clone(), &account, "pro")).unwrap();
    let p = repo::publish_tree_new(&inst, &seed, false, Some("scale".into()), true, &|seal| repo::build_files(&files, seal), &no_progress).unwrap();
    let pin = PinId::parse(&p.published.pin).unwrap();
    let me = Who::owner(&seed);

    let t = std::time::Instant::now();
    let (_a, d) = clone(&srv, &pin, &me);
    let clone_s = t.elapsed().as_secs_f64();
    assert_eq!(git(&d, &me, &["ls-files"]).lines().count(), 10_000);
    git(&d, &me, &["fsck", "--full"]);
    assert_eq!(rebuilt_tree(&d), git(&d, &me, &["rev-parse", "HEAD^{tree}"]));
    let (_b, e) = clone(&srv, &pin, &Who::reader());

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
    let (_c, f) = clone(&srv, &pin, &Who::reader());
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
    let pin = publish(&inst, &seed, &files, false);
    // Corrupt the stored block of one file.
    for (name, data) in [("README.md", b"# bad\n".to_vec())] {
        let (c, _) = kunai_core::tree::build_file(name, &data, false, None).unwrap();
        let p = Path::new(&srv.cfg.data).join("store/blocks").join(c.cid.to_string());
        assert!(p.exists(), "{p:?}");
        std::fs::write(&p, b"# not what was published\n").unwrap();
    }
    let t = tempfile::tempdir().unwrap();
    let o = git_in(t.path(), &Who::reader(), &["init", "-q", "r"]);
    assert!(o.ok);
    let d = t.path().join("r");
    git(&d, &Who::reader(), &["remote", "add", "origin", &url(&srv, &pin)]);
    let o = git_in(&d, &Who::reader(), &["fetch", "origin"]);
    assert!(!o.ok, "a corrupted block must fail the fetch");
    assert!(o.stderr.to_lowercase().contains("hash") || o.stderr.contains("does not match"), "{}", o.stderr);
    // No object, no pack and no ref were written.
    assert_eq!(git(&d, &Who::reader(), &["count-objects", "-v"]).lines().filter(|l| l.starts_with("count:") || l.starts_with("in-pack:")).collect::<Vec<_>>(), vec!["count: 0", "in-pack: 0"]);
    let packs: Vec<_> = std::fs::read_dir(d.join(".git/objects/pack")).unwrap().collect();
    assert!(packs.is_empty(), "{packs:?}");
    assert!(git_in(&d, &Who::reader(), &["rev-parse", "--verify", "origin/main"]).ok == false);
}
