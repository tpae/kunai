//! A `kunai-server` process of its own, with its operator address, so that
//! a test can stop, kill and start it again and read all it wrote.
#![allow(dead_code, reason = "every test file has this module, and each uses a part of it")]

use kunai_cli::Instance;
use kunai_core::keys::Seed;
use kunai_core::lang::meta_for;
use kunai_core::pinid::PinId;
use reqwest::blocking::{Client, Response};
use serde_json::Value;
use std::path::PathBuf;
use std::process::{Child, Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

pub struct Server {
    pub child: Option<Child>,
    pub dir: tempfile::TempDir,
    pub port: u16,
    pub operator: u16,
    pub base: String,
    pub env: Vec<(String, String)>,
}

impl Drop for Server {
    fn drop(&mut self) {
        // What the server said goes with its directory.
        if std::thread::panicking() {
            let ended = self.child.as_mut().and_then(|c| c.try_wait().ok().flatten());
            eprintln!("the server on port {} (ended: {ended:?}) wrote:\n{}", self.port, self.log());
        }
        self.kill();
    }
}

pub fn own_port() -> u16 {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let port = 20_000 + ((std::process::id() * 101 + 3_000 + n) % 12_000) as u16;
        // Not by listening: a process that another thread starts just then holds
        // the listener for a moment, and looks like the server of this test.
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
            return port;
        }
    }
}

impl Server {
    pub fn start(env: &[(&str, &str)]) -> Server {
        let mut s = Server::stopped(env);
        s.run(&[]);
        s
    }
    /// One with an empty data directory that does not run yet.
    pub fn stopped(env: &[(&str, &str)]) -> Server {
        static CFG: OnceLock<tempfile::TempDir> = OnceLock::new();
        let d = CFG.get_or_init(|| tempfile::tempdir().unwrap());
        // SAFETY: the same value every time, set before any request.
        unsafe { std::env::set_var("KUNAI_CONFIG_DIR", d.path()) };
        let port = own_port();
        Server {
            child: None,
            dir: tempfile::tempdir().unwrap(),
            port,
            operator: own_port(),
            base: format!("http://127.0.0.1:{port}"),
            env: env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        }
    }
    pub fn command(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_kunai-server"));
        c.env("KUNAI_DATA", self.data())
            .env("KUNAI_BIND", format!("127.0.0.1:{}", self.port))
            .env("KUNAI_OPERATOR_BIND", format!("127.0.0.1:{}", self.operator))
            .env("KUNAI_PUBLIC_URL", &self.base)
            .env("RUST_LOG", "info")
            .env_remove("KUNAI_KUBO_API");
        for w in ["IP", "PIN"] {
            for k in ["BURST", "PER_MIN", "BYTES_BURST", "BYTES_PER_MIN"] {
                c.env(format!("KUNAI_RATE_{w}_{k}"), "1000000000000");
            }
        }
        for k in ["LINK_BURST", "LINK_PER_MIN", "LINK_MISS_BURST", "LINK_MISS_PER_MIN"] {
            c.env(format!("KUNAI_RATE_{k}"), "1000000");
        }
        c.envs(self.env.iter().cloned());
        c
    }
    pub fn run(&mut self, extra: &[(&str, &str)]) {
        let log = std::fs::OpenOptions::new().create(true).append(true).open(self.log_path()).unwrap();
        let mut c = self.command();
        c.envs(extra.iter().copied()).arg("serve").stdout(log.try_clone().unwrap()).stderr(log);
        self.child = Some(c.spawn().unwrap());
        for _ in 0..800 {
            assert!(self.child.as_mut().unwrap().try_wait().unwrap().is_none(), "kunai-server ended at its start: {}", self.log());
            if std::net::TcpStream::connect(("127.0.0.1", self.port)).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("kunai-server did not start: {}", self.log());
    }
    pub fn kill(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
    pub fn output(&self, args: &[&str]) -> Output {
        self.command().args(args).output().unwrap()
    }
    #[track_caller]
    pub fn cli(&self, args: &[&str]) -> String {
        let o = self.output(args);
        assert!(o.status.success(), "kunai-server {args:?}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).into_owned()
    }
    pub fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }
    pub fn log_path(&self) -> PathBuf {
        self.dir.path().join("server.log")
    }
    pub fn log(&self) -> String {
        String::from_utf8_lossy(&std::fs::read(self.log_path()).unwrap_or_default()).into_owned()
    }
    pub fn count(&self, sql: &str) -> i64 {
        let c = rusqlite::Connection::open(self.data().join("kunai.db")).unwrap();
        c.busy_timeout(Duration::from_secs(5)).unwrap();
        c.query_row(sql, [], |r| r.get(0)).unwrap()
    }
    pub fn inst(&self) -> Instance {
        Instance::new(&self.base)
    }
    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }
    /// What the operator's address answers.
    pub fn operator(&self, path: &str) -> Response {
        get(&format!("http://127.0.0.1:{}{path}", self.operator))
    }
    pub fn health(&self) -> Value {
        self.operator("/healthz").json().unwrap()
    }
    pub fn publish(&self, seed: &Seed, text: &str) -> (PinId, kunai_cli::Published) {
        let p = kunai_cli::publish_new(&self.inst(), seed, text.as_bytes(), meta_for("text", None), &[]).unwrap();
        (PinId::parse(&p.pin).unwrap(), p)
    }
}

pub fn http() -> Client {
    Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(20)).build().unwrap()
}

pub fn get(url: &str) -> Response {
    http().get(url).send().unwrap()
}

#[track_caller]
pub fn within(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(secs), "not within {secs} s: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The directory with the `kunai` and `git-remote-kunai` binaries.
pub fn bins() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        assert!(std::process::Command::new(cargo).args(["build", "-q", "-p", "kunai-cli", "--bins"]).status().unwrap().success());
        let target = std::env::var("CARGO_TARGET_DIR").unwrap_or_else(|_| format!("{}/../../target", env!("CARGO_MANIFEST_DIR")));
        std::path::Path::new(&target).join("debug")
    })
    .clone()
}

/// What a program said, if it ended within `secs`; else it is stopped.
pub fn ended(mut c: Child, secs: u64) -> Option<Output> {
    let t = Instant::now();
    while c.try_wait().unwrap().is_none() {
        if t.elapsed() > Duration::from_secs(secs) {
            let _ = c.kill();
            let _ = c.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Some(c.wait_with_output().unwrap())
}
