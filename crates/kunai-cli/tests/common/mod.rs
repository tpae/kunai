//! A server in this process and machines that run the `kunai` command.
#![allow(dead_code, reason = "every test file has this module, and each uses a part of it")]

use kunai_server::{AppState, Config};
use std::path::Path;
use std::process::{Command, Stdio};

pub struct Srv {
    pub base: String,
    _dir: tempfile::TempDir,
}

pub fn start() -> Srv {
    start_with(|_| {})
}

pub fn start_with(set: impl FnOnce(&mut Config)) -> Srv {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::for_tests(dir.path().to_str().unwrap(), None);
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    cfg.public_url = base.clone();
    set(&mut cfg);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async move {
            let st = AppState::open(cfg).await.unwrap();
            tx.send(()).unwrap();
            kunai_server::serve(tokio::net::TcpListener::from_std(l).unwrap(), st).await.unwrap();
        });
    });
    rx.recv().unwrap();
    Srv { base, _dir: dir }
}

/// One machine: a key file of its own.
pub struct Machine {
    pub dir: tempfile::TempDir,
    pub base: String,
}

pub struct Out {
    pub ok: bool,
    pub out: String,
    pub err: String,
}

impl Machine {
    pub fn new(s: &Srv) -> Self {
        Machine { dir: tempfile::tempdir().unwrap(), base: s.base.clone() }
    }
    /// `kunai` as this machine runs it, with no calendar to stamp with.
    pub fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_kunai"));
        c.args(["--instance", &self.base]).args(args);
        self.surroundings(&mut c);
        c
    }
    pub fn surroundings(&self, c: &mut Command) {
        c.env("KUNAI_CONFIG_DIR", self.dir.path().join("cfg")).env("NO_PROXY", "127.0.0.1").env("KUNAI_CALENDARS", "off");
        for k in ["KUNAI_SEED", "KUNAI_LINK", "KUNAI_BITCOIN_SOURCES", "KUNAI_BITCOIN_NODE"] {
            c.env_remove(k);
        }
    }
    pub fn run(&self, args: &[&str]) -> Out {
        Self::ended(self.command(args).output().unwrap())
    }
    /// With this in KUNAI_LINK and on standard input.
    pub fn run_with(&self, args: &[&str], link: Option<&str>, input: &str) -> Out {
        use std::io::Write;
        let mut c = self.command(args);
        if let Some(l) = link {
            c.env("KUNAI_LINK", l);
        }
        let mut c = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        // It may not read it.
        let _ = c.stdin.take().unwrap().write_all(input.as_bytes());
        Self::ended(c.wait_with_output().unwrap())
    }
    #[track_caller]
    pub fn ok_with(&self, args: &[&str], link: Option<&str>, input: &str) -> String {
        let o = self.run_with(args, link, input);
        assert!(o.ok, "{args:?}: {}", o.err);
        o.out
    }
    fn ended(o: std::process::Output) -> Out {
        Out { ok: o.status.success(), out: String::from_utf8_lossy(&o.stdout).trim_end().into(), err: String::from_utf8_lossy(&o.stderr).into() }
    }
    pub fn ok(&self, args: &[&str]) -> String {
        let o = self.run(args);
        assert!(o.ok, "{args:?}: {}", o.err);
        o.out
    }
    pub fn err(&self, args: &[&str]) -> String {
        let o = self.run(args);
        assert!(!o.ok, "{args:?} should fail, printed {}", o.out);
        o.err
    }
    pub fn json(&self, args: &[&str]) -> serde_json::Value {
        let mut a = vec!["--json"];
        a.extend(args);
        serde_json::from_str(&self.ok(&a)).unwrap()
    }
    pub fn file(&self, name: &str, text: &str) -> String {
        let p = self.dir.path().join(name);
        write(self.dir.path(), &[(name, text)]);
        p.to_str().unwrap().into()
    }
}

pub fn write(root: &Path, files: &[(&str, &str)]) {
    for (p, t) in files {
        let f = root.join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, t).unwrap();
    }
}
