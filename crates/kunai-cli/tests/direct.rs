//! Direct reads: blocks come from the block address, in parallel, and the
//! server is asked for records and grants only. The block address here is a
//! small web server of its own that hands out the store's blocks, counts
//! what it is asked for, and can be told to lie. The kunai server sits behind
//! a relay that counts the bytes it sends.

use kunai_server::{AppState, Config};
use std::collections::{BTreeMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const CHUNK: usize = kunai_core::tree::CHUNK;

#[derive(Default)]
struct Front {
    /// CIDs asked for, in order.
    asked: Mutex<Vec<String>>,
    /// Blocks answered with one byte changed.
    corrupt: Mutex<HashSet<String>>,
    /// Blocks this address says it does not have.
    lost: Mutex<HashSet<String>>,
    /// The first answer for each block is a 503.
    flaky: Mutex<Option<HashSet<String>>>,
    now: AtomicUsize,
    most: AtomicUsize,
}

impl Front {
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }
}

struct Srv {
    /// The relay's address, which is the server's public URL.
    base: String,
    cfg: Config,
    front: Arc<Front>,
    /// Bytes the server sent.
    sent: Arc<AtomicU64>,
    home: tempfile::TempDir,
}

/// A web server that knows nothing but blocks.
fn front(cfg: &Config, l: TcpListener) -> Arc<Front> {
    let f = Arc::new(Front::default());
    let (f2, cfg) = (f.clone(), cfg.clone());
    std::thread::spawn(move || {
        let rt = Box::leak(Box::new(tokio::runtime::Runtime::new().unwrap()));
        let store = Arc::new(kunai_server::store::Store::open(&cfg).unwrap());
        for c in l.incoming().flatten() {
            let (f, store) = (f2.clone(), store.clone());
            let rt = rt.handle().clone();
            std::thread::spawn(move || {
                let mut r = BufReader::new(c.try_clone().unwrap());
                let mut w = c;
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let mut h = String::new();
                    while r.read_line(&mut h).unwrap_or(0) > 2 {
                        h.clear();
                    }
                    let path = line.split(' ').nth(1).unwrap_or_default().to_string();
                    let cid = path.trim_start_matches("/ipfs/").split('?').next().unwrap().to_string();
                    f.asked.lock().unwrap().push(cid.clone());
                    f.most.fetch_max(f.now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                    // As far away as another city.
                    std::thread::sleep(Duration::from_millis(5));
                    let again = f.flaky.lock().unwrap().as_mut().is_some_and(|s| s.insert(cid.clone()));
                    let found = if f.lost.lock().unwrap().contains(&cid) { None } else { rt.block_on(store.get_block(&cid)).unwrap().map(|b| b.to_vec()) };
                    let (status, mut body) = match found {
                        _ if again => ("503 Slow Down", vec![]),
                        Some(b) => ("200 OK", b),
                        None => ("404 Not Found", vec![]),
                    };
                    if f.corrupt.lock().unwrap().contains(&cid) && !body.is_empty() {
                        let last = body.len() - 1;
                        body[last] ^= 1;
                    }
                    f.now.fetch_sub(1, Ordering::SeqCst);
                    if write!(w, "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n", body.len()).and_then(|_| w.write_all(&body)).is_err() {
                        return;
                    }
                }
            });
        }
    });
    f
}

/// Copies both ways, counting what comes back from `to`.
fn relay(l: TcpListener, to: std::net::SocketAddr) -> Arc<AtomicU64> {
    let sent = Arc::new(AtomicU64::new(0));
    let s2 = sent.clone();
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let Ok(s) = TcpStream::connect(to) else { continue };
            let (mut cr, mut sw) = (c.try_clone().unwrap(), s.try_clone().unwrap());
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut cr, &mut sw);
                let _ = sw.shutdown(std::net::Shutdown::Write);
            });
            let (mut sr, mut cw, sent) = (s, c, s2.clone());
            std::thread::spawn(move || {
                let mut buf = [0u8; 65536];
                while let Ok(n) = sr.read(&mut buf) {
                    if n == 0 || cw.write_all(&buf[..n]).is_err() {
                        break;
                    }
                    sent.fetch_add(n as u64, Ordering::SeqCst);
                }
                let _ = cw.shutdown(std::net::Shutdown::Write);
            });
        }
    });
    sent
}

fn start(tweak: impl FnOnce(&mut Config)) -> Srv {
    let home = tempfile::tempdir().unwrap();
    let mut cfg = Config::for_tests(home.path().join("data").to_str().unwrap(), None);
    let bind = || TcpListener::bind("127.0.0.1:0").unwrap();
    let (server, public, blocks) = (bind(), bind(), bind());
    let base = format!("http://{}", public.local_addr().unwrap());
    cfg.public_url = base.clone();
    cfg.block_url = Some(format!("http://{}", blocks.local_addr().unwrap()));
    tweak(&mut cfg);
    std::fs::create_dir_all(&cfg.data).unwrap();
    let sent = relay(public, server.local_addr().unwrap());
    server.set_nonblocking(true).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let c = cfg.clone();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async move {
            let st = AppState::open(c).await.unwrap();
            tx.send(()).unwrap();
            kunai_server::serve(tokio::net::TcpListener::from_std(server).unwrap(), st).await.unwrap();
        });
    });
    rx.recv().unwrap();
    let front = front(&cfg, blocks);
    Srv { base, cfg, front, sent, home }
}

struct Out {
    ok: bool,
    out: Vec<u8>,
    err: String,
}

impl Srv {
    fn cmd(&self, who: &str, bin: &str, args: &[&str], env: &[(&str, &str)]) -> Out {
        let path = format!("{}:{}", Path::new(env!("CARGO_BIN_EXE_kunai")).parent().unwrap().display(), std::env::var("PATH").unwrap());
        let mut c = Command::new(bin);
        c.args(args)
            .current_dir(self.home.path())
            .env("PATH", path)
            .env("KUNAI_INSTANCE", &self.base)
            .env("KUNAI_CONFIG_DIR", self.home.path().join(who))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env_remove("KUNAI_SEED")
            .envs(env.iter().copied());
        let o = c.output().unwrap();
        Out { ok: o.status.success(), out: o.stdout, err: String::from_utf8_lossy(&o.stderr).into() }
    }
    #[track_caller]
    fn ok(&self, args: &[&str]) -> Vec<u8> {
        let o = self.cmd("owner", "kunai", args, &[]);
        assert!(o.ok, "{args:?}: {}", o.err);
        o.out
    }
    #[track_caller]
    fn fails(&self, args: &[&str]) -> String {
        let o = self.cmd("owner", "kunai", args, &[]);
        assert!(!o.ok, "{args:?} should fail");
        o.err
    }
    #[track_caller]
    fn line(&self, args: &[&str]) -> String {
        String::from_utf8(self.ok(args)).unwrap().trim().to_string()
    }
    fn at(&self, p: &str) -> PathBuf {
        self.home.path().join(p)
    }
    /// A folder with a file of `chunks` whole chunks and a bit, and small ones.
    fn folder(&self, chunks: usize) -> (String, Vec<u8>) {
        let big = noise(chunks * CHUNK + 1234);
        let d = self.at("in");
        std::fs::create_dir_all(d.join("sub/deep")).unwrap();
        std::fs::write(d.join("weights.bin"), &big).unwrap();
        for i in 0..40 {
            std::fs::write(d.join(format!("sub/{i}.txt")), format!("file {i}\n")).unwrap();
        }
        std::fs::write(d.join("sub/deep/z.txt"), "deep\n").unwrap();
        (self.line(&["publish", "in"]), big)
    }
    /// What the server sent and which blocks the address was asked for
    /// since the last call.
    fn counts(&self) -> (u64, Vec<String>) {
        std::thread::sleep(Duration::from_millis(50));
        (self.sent.swap(0, Ordering::SeqCst), self.front.take())
    }
}

fn noise(n: usize) -> Vec<u8> {
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    let mut v = Vec::with_capacity(n + 8);
    while v.len() < n {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        v.extend_from_slice(&x.to_le_bytes());
    }
    v.truncate(n);
    v
}

fn files(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            if e.file_name() == ".git" {
            } else if e.file_type().unwrap().is_dir() {
                todo.push(e.path());
            } else {
                out.insert(e.path().strip_prefix(root).unwrap().to_str().unwrap().to_string(), std::fs::read(e.path()).unwrap());
            }
        }
    }
    out
}

/// `kunai get`, `verify`, a share link on another machine and `git clone`
/// take every block from the address, several at a time; the server sends
/// under 1% of what is read.
#[test]
fn blocks_come_from_the_block_address() {
    let s = start(|_| {});
    let (addr, big) = s.folder(24);
    let link = s.line(&["share", &addr]);
    let want = files(&s.at("in"));
    let one = big.len() as u64 / 100;
    s.counts();
    s.front.most.store(0, Ordering::SeqCst);

    s.ok(&["get", &addr, "-o", "all"]);
    assert_eq!(files(&s.at("all")), want);
    let (sent, asked) = s.counts();
    assert!(sent < one, "the server sent {sent} bytes for a file of {}", big.len());
    assert!(asked.len() >= 25 + 41, "{} blocks", asked.len());
    let most = s.front.most.load(Ordering::SeqCst);
    assert!((6..=16).contains(&most), "{most} requests at once");

    let file = format!("{addr}/files/weights.bin");
    s.ok(&["get", &file, "-o", "one"]);
    assert!(std::fs::read(s.at("one")).unwrap() == big);
    let (sent, asked) = s.counts();
    assert!(sent < one, "{sent}");
    let leaves = asked.iter().filter(|c| c.starts_with("bafk")).count();
    assert_eq!(leaves, 25, "each chunk once");
    assert!(s.ok(&["get", &file]) == big, "to stdout");

    let o = s.cmd("other", "kunai", &["get", &link, "-o", "shared"], &[]);
    assert!(o.ok, "{}", o.err);
    assert_eq!(files(&s.at("shared")), want);
    s.counts();
    s.ok(&["verify", &addr]);
    let (sent, asked) = s.counts();
    assert!(sent < 20_000 && !asked.is_empty(), "verify: {sent} bytes, {} blocks", asked.len());

    let seed = s.line(&["key", "export"]);
    let url = addr.replace("http://", "kunai://").replace("/p/", "/");
    let o = s.cmd("git", "git", &["clone", "-q", &url, "clone"], &[("KUNAI_SEED", &seed)]);
    assert!(o.ok, "{}", o.err);
    assert_eq!(files(&s.at("clone")), want);
    let (sent, asked) = s.counts();
    assert!(sent < one, "clone: the server sent {sent}");
    assert!(asked.len() >= 25 + 41);
}

/// A range costs the trees on its path, the chunk list and the chunks it
/// touches.
#[test]
fn a_range_reads_only_its_blocks() {
    let s = start(|_| {});
    let (addr, big) = s.folder(12);
    let file = format!("{addr}/files/weights.bin");
    s.counts();
    let c = CHUNK;
    for (range, from, to, leaves) in [
        (format!("{}-{}", 5 * c + 10, 5 * c + 19), 5 * c + 10, 5 * c + 20, 1),
        (format!("{}-{}", 3 * c - 1, 3 * c), 3 * c - 1, 3 * c + 1, 2),
        (format!("{}-", 11 * c), 11 * c, big.len(), 2),
        ("-100".to_string(), big.len() - 100, big.len(), 1),
        (format!("{}-{}", big.len() - 1, big.len() + 500), big.len() - 1, big.len(), 1),
    ] {
        let got = s.ok(&["get", &file, &format!("--range={range}")]);
        assert!(got == big[from..to], "{range}: {} bytes", got.len());
        let (_, asked) = s.counts();
        assert_eq!(asked.iter().filter(|c| c.starts_with("bafk")).count(), leaves, "{range}");
        assert!(asked.len() <= leaves + 5, "{range}: {asked:?}");
    }
    s.ok(&["get", &file, "--range", "7-9", "-o", "part"]);
    assert_eq!(std::fs::read(s.at("part")).unwrap(), big[7..10]);
    assert!(s.fails(&["get", &file, "--range", &format!("{}-", big.len())]).contains("range"));
    assert!(s.fails(&["get", &file, "--range", "9-7"]).contains("range"));
    assert!(s.fails(&["get", &addr, "--range", "0-1"]).contains("file"), "a folder has no bytes");
    // A pin of one text.
    std::fs::write(s.at("t.txt"), "hello range\n").unwrap();
    let text = s.line(&["publish", "t.txt"]);
    assert_eq!(s.ok(&["get", &text, "--range", "6-10"]), b"range");

    // The library's call.
    let inst = kunai_cli::Instance::new(&s.base);
    let seed = kunai_core::keys::Seed::from_text(&s.line(&["key", "export"])).unwrap();
    let pin = kunai_core::pinid::PinId::parse(addr.rsplit('/').next().unwrap()).unwrap();
    let r = kunai_cli::Reader::owner(&seed, &pin, kunai_core::fetch::Which::Latest).unwrap();
    let mut out = vec![];
    kunai_cli::read_range(&inst, &r, "weights.bin", 2 * c as u64 + 5..2 * c as u64 + 25, &mut out).unwrap();
    assert!(out == big[2 * c + 5..2 * c + 25]);
}

/// A block that does not match its hash is refused by every reader, and is
/// not asked for elsewhere.
#[test]
fn a_block_that_does_not_match_is_refused() {
    let s = start(|_| {});
    let (addr, _) = s.folder(6);
    let file = format!("{addr}/files/weights.bin");
    s.counts();
    s.ok(&["get", &file, "--range", &format!("{}-{}", 4 * CHUNK, 4 * CHUNK + 1)]);
    let (_, asked) = s.counts();
    let leaf = asked.iter().rfind(|c| c.starts_with("bafk")).unwrap().clone();
    let root = {
        let v: serde_json::Value = serde_json::from_slice(&s.ok(&["--json", "verify", &addr])).unwrap();
        v["content"].as_str().unwrap().to_string()
    };
    let seed = s.line(&["key", "export"]);
    let url = addr.replace("http://", "kunai://").replace("/p/", "/");
    let clone = |to: &str| s.cmd("git", "git", &["clone", "-q", &url, to], &[("KUNAI_SEED", &seed)]);
    let says = |what: &str, err: &str, cid: &str| assert!(err.contains("hash") && err.contains(cid), "{what}: {err}");
    s.counts();

    s.front.corrupt.lock().unwrap().insert(leaf.clone());
    says("get -o of all", &s.fails(&["get", &addr, "-o", "x1"]), &leaf);
    says("get -o of the file", &s.fails(&["get", &file, "-o", "x2"]), &leaf);
    says("get", &s.fails(&["get", &file]), &leaf);
    says("range", &s.fails(&["get", &file, "--range", &format!("{}-{}", 4 * CHUNK, 4 * CHUNK + 1)]), &leaf);
    let o = clone("x3");
    assert!(!o.ok);
    says("clone", &o.err, &leaf);
    for x in ["x1", "x2", "x3"] {
        assert!(!s.at(x).exists(), "{x} was written");
    }
    assert!(s.sent.load(Ordering::SeqCst) < CHUNK as u64, "the block was not taken from the server instead");
    s.front.corrupt.lock().unwrap().clear();

    s.front.corrupt.lock().unwrap().insert(root.clone());
    says("verify", &s.fails(&["verify", &addr]), &root);
    says("a listing", &s.fails(&["get", &addr]), &root);
    s.front.corrupt.lock().unwrap().clear();

    // A store that went bad: the server does not read it out through a link,
    // and a reader who takes it as one stream or block by block sees it.
    let link = s.line(&["share", &addr]);
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let store = kunai_server::store::Store::open(&s.cfg).unwrap();
        let mut b = store.get_block(&leaf).await.unwrap().unwrap().to_vec();
        b[100] ^= 1;
        store.put_raw_for_tests(&format!("ipfs/{leaf}"), b).await.unwrap();
    });
    let http = reqwest::blocking::Client::new();
    let whole = http.get(format!("{link}/raw/weights.bin")).send().unwrap().bytes();
    assert!(whole.is_err(), "a clean end after a bad block");
    let part = http.get(format!("{link}/raw/weights.bin")).header("Range", format!("bytes={}-{}", 4 * CHUNK, 4 * CHUNK + 1)).send().unwrap();
    assert_eq!(part.status(), 500);
    for how in ["stream", "per-block"] {
        let o = s.cmd("owner", "kunai", &["get", &addr, "-o", "x4"], &[("KUNAI_TRANSFER", how)]);
        assert!(!o.ok && o.err.contains(&leaf) && !s.at("x4").exists(), "{how}: {}", o.err);
    }
}

/// 404 from the address: the server is asked for the reason, and only that.
/// A 503 is tried again.
#[test]
fn a_missing_block_has_a_reason() {
    let s = start(|_| {});
    let (addr, big) = s.folder(3);
    let file = format!("{addr}/files/weights.bin");
    *s.front.flaky.lock().unwrap() = Some(HashSet::new());
    s.ok(&["get", &file, "-o", "one"]);
    assert!(std::fs::read(s.at("one")).unwrap() == big);
    *s.front.flaky.lock().unwrap() = None;
    let (_, asked) = s.counts();
    let leaf = asked.iter().rfind(|c| c.starts_with("bafk")).unwrap().clone();
    s.front.lost.lock().unwrap().insert(leaf.clone());
    let e = s.fails(&["get", &file, "-o", "two"]);
    assert!(e.contains(&leaf) && e.contains("404"), "{e}");
    assert!(s.counts().0 < CHUNK as u64);

    std::fs::write(s.at("t.txt"), "one\n").unwrap();
    let text = s.line(&["publish", "t.txt"]);
    std::fs::write(s.at("t.txt"), "two\n").unwrap();
    s.line(&["update", &text, "t.txt"]);
    s.ok(&["unpin", &text, "--version", "1"]);
    let e = s.fails(&["get", &format!("{text}/v/1")]);
    assert!(e.contains("removed"), "{e}");
}

/// Above KUNAI_LINK_MAX_BYTES a share link's address answers with the
/// command that reads the file.
#[test]
fn a_large_file_behind_a_link_is_read_with_the_cli() {
    let s = start(|c| c.link_max_bytes = 2 * CHUNK as u64);
    let (addr, big) = s.folder(3);
    let link = s.line(&["share", &addr]);
    let http = reqwest::blocking::Client::new();
    for (path, range) in [("/raw/weights.bin", None), ("/raw/weights.bin", Some("bytes=0-9")), ("/files/weights.bin", None), ("/bundle", None)] {
        let mut rq = http.get(format!("{link}{path}"));
        if let Some(r) = range {
            rq = rq.header("Range", r);
        }
        let r = rq.send().unwrap();
        assert_eq!(r.status(), 413, "{path}");
        assert!(r.headers()["content-type"].to_str().unwrap().starts_with("text/plain"));
        let t = r.text().unwrap();
        let command = if path == "/bundle" { format!("kunai get '{link}' -o ") } else { format!("kunai get '{link}/files/weights.bin' -o 'weights.bin'") };
        assert!(t.contains(&command), "{path}: {t}");
    }
    assert_eq!(http.get(format!("{link}/raw/sub/3.txt")).send().unwrap().text().unwrap(), "file 3\n");
    let o = s.cmd("other", "kunai", &["get", &format!("{link}/files/weights.bin"), "-o", "w"], &[]);
    assert!(o.ok && std::fs::read(s.at("w")).unwrap() == big, "{}", o.err);
}

/// Without a separate address the server is the block address: nothing
/// else is asked, and a large file still comes block by block.
#[test]
fn the_server_can_be_the_block_address() {
    let s = start(|c| c.block_url = None);
    let (addr, big) = s.folder(5);
    s.ok(&["get", &format!("{addr}/files/weights.bin"), "-o", "one"]);
    assert!(std::fs::read(s.at("one")).unwrap() == big);
    s.ok(&["get", &addr, "-o", "all"]);
    assert_eq!(files(&s.at("all")), files(&s.at("in")));
    assert!(s.front.take().is_empty());
}

/// Somebody publishes between a reader's request for the IPNS record and the
/// one for the head record it names, which is gone by then.
#[test]
fn a_reader_that_met_a_publish_asks_again() {
    use kunai_core::{cids::Cid, fetch::Source, keys::Seed, pinid::PinId};
    struct Late(kunai_cli::Instance, Mutex<Option<Vec<u8>>>);
    impl Source for Late {
        fn ipns(&self, pin: &PinId) -> kunai_core::Result<Vec<u8>> {
            match self.1.lock().unwrap().take() {
                Some(old) => Ok(old),
                None => self.0.ipns(pin),
            }
        }
        fn block(&self, c: &Cid) -> kunai_core::Result<Vec<u8>> {
            self.0.block(c)
        }
    }
    let s = start(|_| {});
    let inst = kunai_cli::Instance::new(&s.base);
    let seed = Seed::generate();
    let meta = || kunai_core::lang::meta_for("one", None);
    let p = kunai_cli::publish_new(&inst, &seed, b"one\n", meta(), &[]).unwrap();
    let pin = PinId::parse(&p.pin).unwrap();
    let old = inst.ipns(&pin).unwrap();
    kunai_cli::update(&inst, &seed, &pin, b"two\n", None, &[]).unwrap();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    // The store deletes it a moment later.
    s.front.lost.lock().unwrap().insert(kunai_core::verify::verify_ipns(&pin, &old, now).unwrap().head.to_string());
    let late = Late(inst, Mutex::new(Some(old)));
    assert_eq!(kunai_core::fetch::latest(&late, &pin, now).unwrap().0.latest_n, 2);
}
