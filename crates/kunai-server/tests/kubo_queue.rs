//! Kubo off the request path (D122) and its garbage collection (D124): the
//! real server binary behind a proxy that can refuse, hold or delay Kubo's
//! calls, or kill the server at any one of them. Needs KUNAI_TEST_KUBO.

use kunai_cli::Instance;
use kunai_cli::repo::{self, FileNode};
use kunai_core::keys::Seed;
use kunai_core::pinid::PinId;
use rusqlite::params;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------- the proxy

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Pass,
    /// Every call fails at once: Kubo is stopped.
    Down,
    /// Every call is taken and never answered: Kubo is paused.
    Hold,
    /// Every call is answered, this many milliseconds late.
    Slow(u64),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kill {
    /// Instead of passing the call on.
    Before(usize),
    /// Once Kubo has answered, before the server hears of it.
    After(usize),
}

struct ProxyState {
    mode: Mode,
    /// Milliseconds added to calls of one path.
    delay: BTreeMap<String, u64>,
    kill: Option<Kill>,
    pid: Option<i32>,
    /// Calls that change something, since the kill was set.
    changes: usize,
    killed: bool,
    /// (start, end, path, whether it succeeded).
    log: Vec<(Instant, Instant, String, bool)>,
    /// Run a collection in Kubo itself after this many more `block/put`s.
    foreign_gc: Option<usize>,
}

#[derive(Clone)]
struct Proxy {
    url: String,
    st: Arc<Mutex<ProxyState>>,
}

const CHANGES: [&str; 6] = ["block/put", "pin/add", "pin/update", "pin/rm", "routing/put", "repo/gc"];

fn proxy(to: &str) -> Proxy {
    use axum::extract::{Request, State};
    use axum::response::{IntoResponse, Response};
    let st = Arc::new(Mutex::new(ProxyState {
        mode: Mode::Pass,
        delay: BTreeMap::new(),
        kill: None,
        pid: None,
        changes: 0,
        killed: false,
        log: vec![],
        foreign_gc: None,
    }));
    type S = (Arc<Mutex<ProxyState>>, String, reqwest::Client);
    async fn pass(State((st, to, http)): State<S>, req: Request) -> Response {
        let start = Instant::now();
        let path = req.uri().path().trim_start_matches("/api/v0/").to_string();
        let full = req.uri().path_and_query().unwrap().to_string();
        let change = CHANGES.contains(&path.as_str());
        let (mode, delay, kill) = {
            let mut s = st.lock().unwrap();
            let delay = s.delay.get(&path).copied().unwrap_or(0);
            if change && s.mode == Mode::Pass {
                s.changes += 1;
            }
            let n = s.changes;
            (s.mode, delay, s.kill.filter(|k| change && !s.killed && matches!(k, Kill::Before(x) | Kill::After(x) if *x == n)))
        };
        let die = || {
            let mut s = st.lock().unwrap();
            s.killed = true;
            unsafe { libc::kill(s.pid.unwrap(), libc::SIGKILL) };
        };
        match mode {
            Mode::Down => return (axum::http::StatusCode::BAD_GATEWAY, "down").into_response(),
            Mode::Hold => std::future::pending::<()>().await,
            Mode::Slow(ms) => tokio::time::sleep(Duration::from_millis(ms)).await,
            Mode::Pass => {}
        }
        tokio::time::sleep(Duration::from_millis(delay)).await;
        if let Some(Kill::Before(_)) = kill {
            die();
            std::future::pending::<()>().await;
        }
        let ct = req.headers().get("content-type").cloned();
        let body = axum::body::to_bytes(req.into_body(), usize::MAX).await.unwrap();
        let mut out = http.post(format!("{to}{full}")).body(body);
        if let Some(ct) = ct {
            out = out.header("content-type", ct);
        }
        let r = out.send().await.unwrap();
        let code = r.status().as_u16();
        let bytes = r.bytes().await.unwrap();
        let foreign = {
            let mut s = st.lock().unwrap();
            s.log.push((start, Instant::now(), path.clone(), code == 200));
            match (&mut s.foreign_gc, path == "block/put") {
                (Some(n), true) => {
                    *n -= 1;
                    let now = *n == 0;
                    if now {
                        s.foreign_gc = None;
                    }
                    now
                }
                _ => false,
            }
        };
        if foreign {
            http.post(format!("{to}/api/v0/repo/gc")).send().await.unwrap().bytes().await.unwrap();
        }
        if let Some(Kill::After(_)) = kill {
            die();
            std::future::pending::<()>().await;
        }
        (axum::http::StatusCode::from_u16(code).unwrap(), bytes).into_response()
    }
    let app = axum::Router::new().fallback(pass).layer(axum::extract::DefaultBodyLimit::disable()).with_state((
        st.clone(),
        to.trim_end_matches('/').to_string(),
        reqwest::Client::new(),
    ));
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    l.set_nonblocking(true).unwrap();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(async move { axum::serve(tokio::net::TcpListener::from_std(l).unwrap(), app).await.unwrap() })
    });
    Proxy { url, st }
}

impl Proxy {
    fn set(&self, mode: Mode) {
        self.st.lock().unwrap().mode = mode;
    }
    fn delay(&self, path: &str, ms: u64) {
        self.st.lock().unwrap().delay.insert(path.into(), ms);
    }
    fn calls(&self, path: &str) -> usize {
        self.st.lock().unwrap().log.iter().filter(|l| l.2 == path).count()
    }
}

// --------------------------------------------------------------- the server

struct Server {
    child: Option<std::process::Child>,
    dir: tempfile::TempDir,
    port: u16,
    base: String,
    kubo: Proxy,
    env: Vec<(String, String)>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A port for a server that is started, and started again, as a process of
/// its own. Below the range the system gives out for port 0, so no other
/// listener or connection can take it in between.
fn own_port() -> u16 {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    loop {
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let port = 20_000 + ((std::process::id() * 101 + n) % 12_000) as u16;
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

impl Server {
    fn command(&self) -> std::process::Command {
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_kunai-server"));
        c.env("KUNAI_DATA", self.data())
            .env("KUNAI_BIND", format!("127.0.0.1:{}", self.port))
            .env("KUNAI_PUBLIC_URL", &self.base)
            .env("KUNAI_KUBO_API", &self.kubo.url)
            .env("KUNAI_KUBO_OFFLINE", "true")
            .env("RUST_LOG", "error");
        for w in ["IP", "PIN"] {
            for k in ["BURST", "PER_MIN", "BYTES_BURST", "BYTES_PER_MIN"] {
                c.env(format!("KUNAI_RATE_{w}_{k}"), "1000000000000");
            }
        }
        c.envs(self.env.iter().cloned());
        c
    }
    fn start(env: &[(&str, &str)]) -> Option<Server> {
        static CFG: OnceLock<tempfile::TempDir> = OnceLock::new();
        let d = CFG.get_or_init(|| tempfile::tempdir().unwrap());
        // SAFETY: the same value every time, set before any request.
        unsafe { std::env::set_var("KUNAI_CONFIG_DIR", d.path()) };
        let Ok(kubo) = std::env::var("KUNAI_TEST_KUBO") else {
            eprintln!("skipped: set KUNAI_TEST_KUBO");
            return None;
        };
        let port = own_port();
        let mut s = Server {
            child: None,
            dir: tempfile::tempdir().unwrap(),
            port,
            base: format!("http://127.0.0.1:{port}"),
            kubo: proxy(&kubo),
            env: env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        };
        s.run();
        Some(s)
    }
    fn spawn(&mut self) {
        // Held across both, so that no call comes in before the pid is known.
        let mut st = self.kubo.st.lock().unwrap();
        let child = self.command().arg("serve").spawn().unwrap();
        st.pid = Some(child.id() as i32);
        self.child = Some(child);
    }
    fn run(&mut self) {
        self.spawn();
        for _ in 0..400 {
            assert!(self.child.as_mut().unwrap().try_wait().unwrap().is_none(), "kunai-server ended at its start");
            if std::net::TcpStream::connect(("127.0.0.1", self.port)).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("kunai-server did not start");
    }
    fn stop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
    fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }
    fn db(&self) -> kunai_server::db::Db {
        kunai_server::db::Db::open(self.data().join("kunai.db").to_str().unwrap()).unwrap()
    }
    fn cli(&self, args: &[&str]) -> String {
        let o = self.command().args(args).output().unwrap();
        assert!(o.status.success(), "kunai-server {args:?}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).into_owned()
    }
    fn health(&self) -> Value {
        reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap()
            .get(format!("{}/healthz", self.base))
            .send()
            .unwrap()
            .json()
            .unwrap()
    }
    fn status(&self, path: &str) -> u16 {
        reqwest::blocking::Client::new().get(format!("{}{path}", self.base)).send().unwrap().status().as_u16()
    }
    /// Wait until nothing is queued for Kubo.
    fn drained(&self, secs: u64) -> Duration {
        let t = Instant::now();
        loop {
            let q = self.health()["kubo_queue"].clone();
            if q["depth"] == 0 {
                return t.elapsed();
            }
            assert!(t.elapsed() < Duration::from_secs(secs), "still queued for Kubo after {secs} s: {q}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    /// What Kubo should pin by the index, and what it must not: every
    /// record and body of every version there ever was, sorted into two.
    fn check_kubo(&self) {
        let k = real_kubo();
        let db = self.db();
        let (mut want, mut gone): (HashSet<(String, bool)>, HashSet<String>) = Default::default();
        {
            let c = db.conn();
            let mut st =
                c.prepare("SELECT v.cid, v.content_cid, v.tree, v.removed, p.removed FROM versions v JOIN pins p ON p.id = v.pin").unwrap();
            for r in st
                .query_map([], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, bool>(2)?, r.get::<_, bool>(3)?, r.get::<_, bool>(4)?))
                })
                .unwrap()
            {
                let (v, content, tree, removed, pin_removed) = r.unwrap();
                if pin_removed {
                    gone.insert(v);
                } else {
                    want.insert((v, false));
                }
                if removed || pin_removed {
                    gone.insert(content);
                } else {
                    want.insert((content, tree));
                }
            }
            let mut st = c.prepare("SELECT head_cid, removed FROM pins").unwrap();
            for r in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))).unwrap() {
                let (h, removed) = r.unwrap();
                if removed {
                    gone.insert(h);
                } else {
                    want.insert((h, false));
                }
            }
        }
        want.retain(|(c, _)| db.block_servable(c).unwrap() == Some(true));
        rt().block_on(async {
            for (c, tree) in &want {
                let t = k.pin_type(c).await.unwrap();
                assert_eq!(t.as_deref(), Some(if *tree { "recursive" } else { "direct" }), "{c} should be pinned in Kubo");
            }
            for c in gone.iter().filter(|c| !want.iter().any(|w| &w.0 == *c)) {
                assert_eq!(k.pin_type(c).await.unwrap(), None, "{c} is still pinned in Kubo");
            }
            for c in db.live_cids().unwrap() {
                if db.block_servable(&c).unwrap() == Some(true) {
                    assert!(k.has_block(&c).await, "{c} is missing from Kubo");
                }
            }
        });
    }
}

fn real_kubo() -> kunai_server::kubo::Kubo {
    kunai_server::kubo::Kubo::new(&std::env::var("KUNAI_TEST_KUBO").unwrap(), true)
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Runtime::new().unwrap()
}

fn has(cid: &str) -> bool {
    rt().block_on(real_kubo().has_block(cid))
}

/// Content no other test, or earlier run on this Kubo node, has.
fn unique() -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    format!("{:?} {}", std::time::SystemTime::now(), N.fetch_add(1, Ordering::Relaxed))
}

fn no_progress(_: usize, _: usize, _: u64, _: u64) {}

type Files = BTreeMap<String, FileNode>;

fn files(n: usize) -> Files {
    let u = unique();
    (0..n).map(|i| (format!("d{}/f{i}.txt", i % 5), FileNode::File { data: format!("{u} file {i}\n").into_bytes(), exec: false })).collect()
}

fn change(f: &mut Files, path: &str) {
    f.insert(path.into(), FileNode::File { data: format!("changed {}\n", unique()).into_bytes(), exec: false });
}

fn new_repo(inst: &Instance, seed: &Seed, f: &Files) -> PinId {
    let p = repo::publish_tree_new(inst, seed, Some("r".into()), false, &|k| repo::build_files(f, k), &no_progress).unwrap();
    PinId::parse(&p.published.pin).unwrap()
}

fn update_repo(inst: &Instance, seed: &Seed, pin: &PinId, f: &Files) {
    repo::update_tree(inst, seed, pin, None, &|k, _| repo::build_files(f, k), &no_progress).unwrap();
}

fn meta() -> kunai_core::records::Meta {
    kunai_core::lang::meta_for("text", None)
}

fn root_of(inst: &Instance, pin: &PinId, n: u64) -> String {
    let info = inst.pin_info(pin).unwrap();
    info["versions"].as_array().unwrap().iter().find(|v| v["n"] == n).unwrap()["content_cid"].as_str().unwrap().to_string()
}

/// How long `f` took, which must be under `ms`.
fn within<T>(ms: u64, what: &str, f: impl FnOnce() -> T) -> T {
    let t = Instant::now();
    let r = f();
    let took = t.elapsed();
    println!("{what}: {} ms", took.as_millis());
    assert!(took < Duration::from_millis(ms), "{what} took {took:?}");
    r
}

/// All servers here share one Kubo node, and a collection one of them
/// starts takes the garbage of all. Tests that look at when garbage goes,
/// or at what a collection interrupts, need the node to themselves.
static NODE: std::sync::RwLock<()> = std::sync::RwLock::new(());

fn alone() -> std::sync::RwLockWriteGuard<'static, ()> {
    NODE.write().unwrap_or_else(|e| e.into_inner())
}

fn shared() -> std::sync::RwLockReadGuard<'static, ()> {
    NODE.read().unwrap_or_else(|e| e.into_inner())
}

// ------------------------------------------------------------------- tests

/// With Kubo stopped, paused or slow, every kind of write succeeds and
/// answers quickly, removed content is refused at once, /healthz says what
/// is waiting, and once Kubo is back it ends up with exactly the right pins.
#[test]
fn writes_do_not_wait_for_kubo() {
    let _node = shared();
    for mode in [Mode::Down, Mode::Hold, Mode::Slow(4000)] {
        // A held call is given up after two seconds, so the test ends.
        let Some(srv) = Server::start(&[("KUNAI_KUBO_WRITE_TIMEOUT_SECS", "2")]) else {
            return;
        };
        let inst = Instance::new(&srv.base);
        let (a, b, c, d) = (Seed::generate(), Seed::generate(), Seed::generate(), Seed::generate());
        // Something Kubo has already, to take away while it is not there.
        let mut f = files(20);
        let old_repo = new_repo(&inst, &a, &f);
        let old = kunai_cli::publish_new(&inst, &b, unique().as_bytes(), meta(), &[]).unwrap();
        let old_pin = PinId::parse(&old.pin).unwrap();
        let old_deny = kunai_cli::publish_new(&inst, &d, unique().as_bytes(), meta(), &[]).unwrap();
        srv.drained(30);
        srv.check_kubo();
        srv.kubo.set(mode);
        println!("--- {mode:?}");

        // A debug build on a busy machine; one call to Kubo takes longer.
        let ms = 3000;
        within(ms, "first publish of a file", || {
            kunai_cli::publish_new(&inst, &Seed::generate(), unique().as_bytes(), meta(), &[]).unwrap()
        });
        change(&mut f, "d1/f1.txt");
        within(ms, "update of a repository", || update_repo(&inst, &a, &old_repo, &f));
        let g = files(30);
        within(ms, "first publish of a repository", || new_repo(&inst, &Seed::generate(), &g));
        let p = within(ms, "publish of a file", || kunai_cli::publish_new(&inst, &c, unique().as_bytes(), meta(), &[]).unwrap());
        let single = PinId::parse(&p.pin).unwrap();
        let old_head = inst.pin_info(&single).unwrap()["head"].as_str().unwrap().to_string();
        within(ms, "update of a file", || kunai_cli::update(&inst, &c, &single, unique().as_bytes(), None, &[]).unwrap());
        assert_eq!(srv.status(&format!("/api/v1/blocks/{old_head}")), 404, "the old head is still served");
        let v1 = root_of(&inst, &old_repo, 1);
        within(ms, "unpin of a version", || kunai_cli::unpin(&inst, &a, &old_repo, Some(1)).unwrap());
        assert_eq!(srv.status(&format!("/api/v1/blocks/{v1}")), 404);
        within(ms, "unpin of a pin", || kunai_cli::unpin(&inst, &b, &old_pin, None).unwrap());
        assert_eq!(srv.status(&format!("/api/v1/ipns/{}", old.pin)), 404);
        within(ms, "deny", || srv.cli(&["deny", &old_deny.version]));
        assert_eq!(srv.status(&format!("/api/v1/blocks/{}", old_deny.version)), 451);
        std::thread::sleep(Duration::from_millis(1100));
        let h = within(5000, "healthz", || srv.health());
        assert!(h["kubo_queue"]["depth"].as_u64().unwrap() > 0, "{h}");
        assert!(h["kubo_queue"]["oldest_secs"].as_u64().unwrap() >= 1, "{h}");

        srv.kubo.set(Mode::Pass);
        println!("Kubo caught up {:?} after it was back", srv.drained(60));
        assert_eq!(rt().block_on(real_kubo().pin_type(&old_deny.content)).unwrap(), None, "denied content is still pinned");
        srv.check_kubo();
    }
}

/// The server is killed before and after every single call it makes to
/// Kubo while it works through a queue of every kind of write. Restarted,
/// it always finishes: the right pins, no block missing, nothing queued.
#[test]
fn a_kill_at_any_step_loses_nothing() {
    let _node = shared();
    if std::env::var("KUNAI_TEST_KUBO").is_err() {
        eprintln!("skipped: set KUNAI_TEST_KUBO");
        return;
    }
    // Returns whether the kill came before the queue was done.
    let run = |kill: Kill| -> bool {
        let mut srv = Server::start(&[]).unwrap();
        srv.kubo.set(Mode::Down);
        let inst = Instance::new(&srv.base);
        let (a, b, c) = (Seed::generate(), Seed::generate(), Seed::generate());
        let mut f = files(6);
        let r = new_repo(&inst, &a, &f);
        change(&mut f, "d1/f1.txt");
        update_repo(&inst, &a, &r, &f);
        change(&mut f, "d1/f1.txt");
        update_repo(&inst, &a, &r, &f);
        kunai_cli::unpin(&inst, &a, &r, Some(2)).unwrap();
        let p = kunai_cli::publish_new(&inst, &b, unique().as_bytes(), meta(), &[]).unwrap();
        kunai_cli::update(&inst, &b, &PinId::parse(&p.pin).unwrap(), unique().as_bytes(), None, &[]).unwrap();
        let p = kunai_cli::publish_new(&inst, &c, unique().as_bytes(), meta(), &[]).unwrap();
        kunai_cli::unpin(&inst, &c, &PinId::parse(&p.pin).unwrap(), None).unwrap();
        // A fresh start, so that it begins with the queue at once.
        srv.stop();
        {
            let mut s = srv.kubo.st.lock().unwrap();
            (s.kill, s.mode) = (Some(kill), Mode::Pass);
        }
        srv.spawn(); // may be killed before it listens
        let t = Instant::now();
        loop {
            if srv.kubo.st.lock().unwrap().killed {
                srv.child.as_mut().unwrap().wait().unwrap();
                srv.run();
                srv.drained(60);
                srv.check_kubo();
                return true;
            }
            // Finished without reaching the call: there were fewer.
            let depth: i64 = srv.db().conn().query_row("SELECT count(*) FROM kubo_queue", [], |r| r.get(0)).unwrap();
            if depth == 0 && srv.kubo.calls("repo/gc") > 0 {
                srv.check_kubo();
                return false;
            }
            assert!(t.elapsed() < Duration::from_secs(60), "{kill:?}: not done");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let next = AtomicU64::new(0);
    let steps = AtomicU64::new(0);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed) as usize;
                    let n = i / 2 + 1;
                    let kill = if i.is_multiple_of(2) { Kill::Before(n) } else { Kill::After(n) };
                    if !run(kill) {
                        break;
                    }
                    steps.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
    });
    let steps = steps.load(Ordering::Relaxed);
    println!("killed at {steps} different points");
    assert!(steps >= 20, "only {steps} kills: the queue did less than expected");
}

/// Publishing while collections run all the time: no import is ever cut in
/// two by a collection, no pin fails, and no block goes missing. Uploads to
/// Kubo are slowed down so that an import is half applied most of the time.
#[test]
fn a_publish_racing_a_collection_loses_no_block() {
    let _node = alone();
    let Some(srv) = Server::start(&[("KUNAI_KUBO_GC_MIN_GAP_SECS", "0"), ("KUNAI_KUBO_GC_CEILING_SECS", "1")]) else {
        return;
    };
    srv.kubo.delay("block/put", 60);
    srv.kubo.delay("pin/add", 60);
    srv.kubo.delay("pin/update", 60);
    let stop = Instant::now() + Duration::from_secs(12);
    std::thread::scope(|s| {
        for _ in 0..3 {
            s.spawn(|| {
                let inst = Instance::new(&srv.base);
                let seed = Seed::generate();
                let mut f = files(12);
                let pin = new_repo(&inst, &seed, &f);
                let mut n = 1;
                while Instant::now() < stop {
                    change(&mut f, "d1/f1.txt");
                    update_repo(&inst, &seed, &pin, &f);
                    n += 1;
                    if n % 2 == 0 {
                        kunai_cli::unpin(&inst, &seed, &pin, Some(n - 1)).unwrap();
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            });
        }
    });
    srv.drained(60);
    srv.check_kubo();
    let log = std::mem::take(&mut srv.kubo.st.lock().unwrap().log);
    let gcs: Vec<_> = log.iter().filter(|l| l.2 == "repo/gc").collect();
    let puts = log.iter().filter(|l| l.2 == "block/put").count();
    println!("{} collections among {puts} uploads", gcs.len());
    assert!(gcs.len() >= 5, "only {} collections ran", gcs.len());
    assert!(log.iter().filter(|l| l.2 == "pin/add" || l.2 == "pin/update").all(|l| l.3), "a pin failed: its blocks had been collected");
    for g in &gcs {
        for l in log.iter().filter(|l| CHANGES.contains(&l.2.as_str()) && l.2 != "repo/gc" && l.2 != "routing/put") {
            assert!(l.1 <= g.0 || l.0 >= g.1, "{} ran during a collection", l.2);
        }
    }
}

/// A collection kunai did not start (an operator's `ipfs repo gc`) lands
/// between an import's upload and its pin: the import starts over from the
/// block store, and nothing is missing.
#[test]
fn a_foreign_collection_in_the_middle_of_an_import_is_repaired() {
    let _node = shared();
    let Some(srv) = Server::start(&[]) else {
        return;
    };
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let mut f = files(10);
    let pin = new_repo(&inst, &seed, &f);
    srv.drained(30);
    for _ in 0..3 {
        srv.kubo.st.lock().unwrap().foreign_gc = Some(2);
        change(&mut f, "d2/f2.txt");
        update_repo(&inst, &seed, &pin, &f);
        srv.drained(60);
        srv.check_kubo();
    }
}

/// Removed content leaves Kubo within the ceiling even though imports
/// never stop, and /healthz reports the collection.
#[test]
fn removed_blocks_leave_kubo_within_the_ceiling() {
    let _node = alone();
    let Some(srv) = Server::start(&[("KUNAI_KUBO_GC_MIN_GAP_SECS", "2"), ("KUNAI_KUBO_GC_CEILING_SECS", "8")]) else {
        return;
    };
    srv.kubo.delay("block/put", 400);
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let p1 = kunai_cli::publish_new(&inst, &seed, unique().as_bytes(), meta(), &[]).unwrap();
    let pin = PinId::parse(&p1.pin).unwrap();
    kunai_cli::update(&inst, &seed, &pin, unique().as_bytes(), None, &[]).unwrap();
    srv.drained(30);
    assert!(has(&p1.content));
    let stop = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    kunai_cli::publish_new(&Instance::new(&srv.base), &Seed::generate(), unique().as_bytes(), meta(), &[]).unwrap();
                    std::thread::sleep(Duration::from_millis(100));
                }
            });
        }
        std::thread::sleep(Duration::from_secs(1));
        kunai_cli::unpin(&inst, &seed, &pin, Some(1)).unwrap();
        let t = Instant::now();
        assert_eq!(srv.status(&format!("/api/v1/blocks/{}", p1.content)), 404);
        while has(&p1.content) && t.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let took = t.elapsed();
        stop.store(true, Ordering::Relaxed);
        println!("left Kubo after {took:?}");
        assert!(took < Duration::from_secs(8), "a removed block stayed in Kubo for {took:?}, over the ceiling");
    });
    let h = srv.health();
    assert!(h["kubo_gc"]["last_finished"].as_u64().is_some_and(|t| t + 30 > kunai_cli::now()), "{h}");
}

/// Collections keep their minimum gap: a second removal waits, /healthz
/// says for how long, and an operator can force a collection at once, with
/// the server running or not.
#[test]
fn an_operator_can_force_a_collection() {
    let _node = alone();
    let Some(mut srv) = Server::start(&[("KUNAI_KUBO_GC_MIN_GAP_SECS", "600")]) else {
        return;
    };
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let ps: Vec<_> =
        (0..3).map(|_| kunai_cli::publish_new(&inst, &Seed::generate(), unique().as_bytes(), meta(), &[]).unwrap()).collect();
    let first = kunai_cli::publish_new(&inst, &seed, unique().as_bytes(), meta(), &[]).unwrap();
    srv.drained(30);
    // The first removal is collected soon: there was no collection before it.
    kunai_cli::unpin(&inst, &seed, &PinId::parse(&first.pin).unwrap(), None).unwrap();
    let t = Instant::now();
    while has(&first.content) || srv.health()["kubo_gc"]["last_finished"].is_null() {
        assert!(t.elapsed() < Duration::from_secs(20), "never collected: {}", srv.health());
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(srv.health()["kubo_gc"]["oldest_removal_secs"], Value::Null);
    let n = srv.kubo.calls("repo/gc");
    // A takedown after it.
    srv.cli(&["deny", &ps[0].version]);
    srv.drained(30);
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(srv.kubo.calls("repo/gc"), n, "collected again within the minimum gap");
    assert!(has(&ps[0].content));
    let h = srv.health();
    assert!(h["kubo_gc"]["oldest_removal_secs"].as_u64().unwrap() >= 2, "{h}");
    println!("{}", srv.cli(&["collect"]));
    assert!(!has(&ps[0].content), "denied content is in Kubo after a forced collection");
    assert!(has(&ps[1].content));
    assert_eq!(srv.health()["kubo_gc"]["oldest_removal_secs"], Value::Null);
    // Right after a deny, before the queue has run, and with no server.
    srv.cli(&["deny", &ps[1].version]);
    srv.cli(&["collect"]);
    assert!(!has(&ps[1].content));
    srv.stop();
    srv.cli(&["deny", &ps[2].version]);
    srv.cli(&["collect"]);
    assert!(!has(&ps[2].content));
    srv.run();
    srv.drained(10);
    srv.check_kubo();
}

/// A denied file inside a repository leaves Kubo too, though the versions
/// that hold it are still served without it; and stays out when a later
/// version keeps the directory it is in.
#[test]
fn a_denied_block_inside_a_repository_leaves_kubo() {
    let _node = shared();
    let Some(srv) = Server::start(&[]) else {
        return;
    };
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let mut f = files(10);
    let bad = unique();
    f.insert("d3/bad.txt".into(), FileNode::File { data: bad.clone().into_bytes(), exec: false });
    let pin = new_repo(&inst, &seed, &f);
    let other = new_repo(&inst, &Seed::generate(), &files(5));
    srv.drained(30);
    let key = seed.root_key(kunai_cli::index_of(&seed, &pin).unwrap(), 0).child("d3", 0).child("bad.txt", 0);
    let cid = kunai_core::tree::build_file("bad.txt", bad.as_bytes(), false, &key).unwrap().0.cid.to_string();
    assert!(has(&cid));
    srv.cli(&["deny", &cid]);
    assert_eq!(srv.status(&format!("/api/v1/blocks/{cid}")), 451);
    srv.cli(&["collect"]);
    assert!(!has(&cid), "a denied file is still in Kubo");
    assert!(has(&root_of(&inst, &other, 1)));
    // The directory d3 is unchanged in the next version.
    change(&mut f, "d1/f1.txt");
    update_repo(&inst, &seed, &pin, &f);
    srv.drained(30);
    assert!(!has(&cid), "a denied file came back to Kubo with the next version");
    let n: i64 =
        srv.db().conn().query_row("SELECT count(*) FROM kubo_queue WHERE pin = ?1", params![pin.to_string()], |r| r.get(0)).unwrap();
    assert_eq!(n, 0);
}
