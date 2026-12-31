//! A server with a relay in front that counts its bytes, and a block address
//! that is a web server of its own over the same store.
#![allow(dead_code, reason = "every test file has this module, and each uses a part of it")]

use kunai_server::{AppState, Config};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const CHUNK: usize = kunai_core::tree::CHUNK;

#[derive(Default)]
pub struct Front {
    /// CIDs asked for, in order.
    pub asked: Mutex<Vec<String>>,
    /// Blocks answered with one byte changed.
    pub corrupt: Mutex<HashSet<String>>,
    /// Blocks this address says it does not have.
    pub lost: Mutex<HashSet<String>>,
    /// The first answer for each block is a 503.
    pub flaky: Mutex<Option<HashSet<String>>>,
    pub now: AtomicUsize,
    pub most: AtomicUsize,
}

impl Front {
    pub fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }
}

pub struct Srv {
    /// The relay's address, which is the server's public URL.
    pub base: String,
    pub cfg: Config,
    pub front: Arc<Front>,
    /// Bytes the server sent.
    pub sent: Arc<AtomicU64>,
    /// Bytes the server was sent.
    pub got: Arc<AtomicU64>,
    /// Connections to the server through which bytes may still come or go.
    pub open: Arc<AtomicUsize>,
    pub home: tempfile::TempDir,
}

/// A web server that knows nothing but blocks.
pub fn front(cfg: &Config, l: TcpListener) -> Arc<Front> {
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

/// Copies both ways. Counts what comes back from `to`, what goes there, and
/// the connections that are not over.
pub fn relay(l: TcpListener, to: std::net::SocketAddr) -> (Arc<AtomicU64>, Arc<AtomicU64>, Arc<AtomicUsize>) {
    /// Counted down when both directions have ended.
    struct Open(Arc<AtomicUsize>);
    impl Drop for Open {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }
    let (sent, got, open) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)), Arc::new(AtomicUsize::new(0)));
    let (s2, g2, o2) = (sent.clone(), got.clone(), open.clone());
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let Ok(s) = TcpStream::connect(to) else { continue };
            let (mut cr, mut sw) = (c.try_clone().unwrap(), s.try_clone().unwrap());
            let got = g2.clone();
            o2.fetch_add(1, Ordering::SeqCst);
            let up = Arc::new(Open(o2.clone()));
            let down = up.clone();
            std::thread::spawn(move || {
                let _up = up;
                let mut buf = [0u8; 65536];
                while let Ok(n) = cr.read(&mut buf) {
                    if n == 0 || sw.write_all(&buf[..n]).is_err() {
                        break;
                    }
                    got.fetch_add(n as u64, Ordering::SeqCst);
                }
                let _ = sw.shutdown(std::net::Shutdown::Write);
            });
            let (mut sr, mut cw, sent) = (s, c, s2.clone());
            std::thread::spawn(move || {
                let _down = down;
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
    (sent, got, open)
}

pub fn start(tweak: impl FnOnce(&mut Config)) -> Srv {
    let home = tempfile::tempdir().unwrap();
    let mut cfg = Config::for_tests(home.path().join("data").to_str().unwrap(), None);
    let bind = || TcpListener::bind("127.0.0.1:0").unwrap();
    let (server, public, blocks) = (bind(), bind(), bind());
    let base = format!("http://{}", public.local_addr().unwrap());
    cfg.public_url = base.clone();
    cfg.block_url = Some(format!("http://{}", blocks.local_addr().unwrap()));
    tweak(&mut cfg);
    std::fs::create_dir_all(&cfg.data).unwrap();
    let (sent, got, open) = relay(public, server.local_addr().unwrap());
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
    Srv { base, cfg, front, sent, got, open, home }
}

pub struct Out {
    pub ok: bool,
    pub out: Vec<u8>,
    pub err: String,
}

impl Srv {
    pub fn command(&self, who: &str, bin: &str, args: &[&str], env: &[(&str, &str)]) -> Command {
        let path = format!("{}:{}", Path::new(env!("CARGO_BIN_EXE_kunai")).parent().unwrap().display(), std::env::var("PATH").unwrap());
        let mut c = Command::new(bin);
        c.args(args)
            .current_dir(self.home.path())
            .env("PATH", path)
            .env("KUNAI_INSTANCE", &self.base)
            .env("KUNAI_CONFIG_DIR", self.home.path().join(who))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            // git tidies up after a fetch, and does not wait for that: the next command, such as
            // fsck, would find packs that are being replaced.
            .envs([("GIT_CONFIG_COUNT", "2"), ("GIT_CONFIG_KEY_0", "maintenance.autoDetach"), ("GIT_CONFIG_VALUE_0", "false")])
            .envs([("GIT_CONFIG_KEY_1", "gc.autoDetach"), ("GIT_CONFIG_VALUE_1", "false")])
            .env("GIT_TERMINAL_PROMPT", "0")
            .env_remove("KUNAI_SEED")
            .env("KUNAI_CALENDARS", "off")
            .envs(env.iter().copied());
        c
    }
    pub fn cmd(&self, who: &str, bin: &str, args: &[&str], env: &[(&str, &str)]) -> Out {
        let o = self.command(who, bin, args, env).output().unwrap();
        Out { ok: o.status.success(), out: o.stdout, err: String::from_utf8_lossy(&o.stderr).into() }
    }
    #[track_caller]
    pub fn ok(&self, args: &[&str]) -> Vec<u8> {
        let o = self.cmd("owner", "kunai", args, &[]);
        assert!(o.ok, "{args:?}: {}", o.err);
        o.out
    }
    #[track_caller]
    pub fn fails(&self, args: &[&str]) -> String {
        let o = self.cmd("owner", "kunai", args, &[]);
        assert!(!o.ok, "{args:?} should fail");
        o.err
    }
    #[track_caller]
    pub fn line(&self, args: &[&str]) -> String {
        String::from_utf8(self.ok(args)).unwrap().trim().to_string()
    }
    pub fn at(&self, p: &str) -> PathBuf {
        self.home.path().join(p)
    }
    /// A folder with a file of `chunks` whole chunks and a bit, and small ones.
    pub fn folder(&self, chunks: usize) -> (String, Vec<u8>) {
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
    pub fn counts(&self) -> (u64, Vec<String>) {
        std::thread::sleep(Duration::from_millis(50));
        (self.sent.swap(0, Ordering::SeqCst), self.front.take())
    }
}

pub fn noise(n: usize) -> Vec<u8> {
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
