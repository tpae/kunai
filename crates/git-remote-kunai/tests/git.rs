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
}

fn config_dir() -> PathBuf {
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    let d = DIR.get_or_init(|| tempfile::tempdir().unwrap());
    // SAFETY: the same value every time, set before any request.
    unsafe { std::env::set_var("KUNAI_CONFIG_DIR", d.path()) };
    d.path().to_path_buf()
}

fn start(record: bool, tweak: impl FnOnce(&mut Config)) -> Srv {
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
                    let Ok(s) = std::net::TcpStream::connect(server_addr) else { return };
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
    Srv { base, _state: state, cfg, log, _dir: dir }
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

    let (_a, _reader) = clone(&srv, &pin, &Who::reader().with("KUNAI_LINK_KEY", &key_s));
    let t = tempfile::tempdir().unwrap();
    git(t.path(), &Who::reader(), &["clone", "-q", &format!("{}#k={key_s}", url(&srv, &pin)), "r"]);
    let (_b, _owner) = clone(&srv, &pin, &Who::owner(&seed));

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
