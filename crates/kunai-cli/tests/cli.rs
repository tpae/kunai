//! The `kunai` command against a real kunai-server in-process: share links
//! made, listed and revoked, read on another machine, and what a folder
//! leaves out.

use kunai_server::{AppState, Config};
use std::path::Path;
use std::process::Command;

struct Srv {
    base: String,
    _dir: tempfile::TempDir,
}

fn start() -> Srv {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::for_tests(dir.path().to_str().unwrap(), None);
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    cfg.public_url = base.clone();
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
struct Machine {
    dir: tempfile::TempDir,
    base: String,
}

struct Out {
    ok: bool,
    out: String,
    err: String,
}

impl Machine {
    fn new(s: &Srv) -> Self {
        Machine { dir: tempfile::tempdir().unwrap(), base: s.base.clone() }
    }
    fn run(&self, args: &[&str]) -> Out {
        let o = Command::new(env!("CARGO_BIN_EXE_kunai"))
            .args(["--instance", &self.base])
            .args(args)
            .env("KUNAI_CONFIG_DIR", self.dir.path().join("cfg"))
            .env("NO_PROXY", "127.0.0.1")
            .env_remove("KUNAI_SEED")
            .output()
            .unwrap();
        Out { ok: o.status.success(), out: String::from_utf8_lossy(&o.stdout).trim_end().into(), err: String::from_utf8_lossy(&o.stderr).into() }
    }
    fn ok(&self, args: &[&str]) -> String {
        let o = self.run(args);
        assert!(o.ok, "{args:?}: {}", o.err);
        o.out
    }
    fn err(&self, args: &[&str]) -> String {
        let o = self.run(args);
        assert!(!o.ok, "{args:?} should fail, printed {}", o.out);
        o.err
    }
    fn json(&self, args: &[&str]) -> serde_json::Value {
        let mut a = vec!["--json"];
        a.extend(args);
        serde_json::from_str(&self.ok(&a)).unwrap()
    }
    fn file(&self, name: &str, text: &str) -> String {
        let p = self.dir.path().join(name);
        write(self.dir.path(), &[(name, text)]);
        p.to_str().unwrap().into()
    }
}

fn write(root: &Path, files: &[(&str, &str)]) {
    for (p, t) in files {
        let f = root.join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, t).unwrap();
    }
}

fn secret() -> String {
    format!("AKIA{}", "Q".repeat(16))
}

/// There is one kind of pin: the old flags and commands are gone.
#[test]
fn no_flag_makes_a_pin_public() {
    let s = start();
    let m = Machine::new(&s);
    let f = m.file("a.txt", "one\n");
    for args in [&["publish", "--public", &f][..], &["publish", "--private", &f], &["revoke", "x"], &["alias", "x"]] {
        let e = m.err(args);
        assert!(e.contains("unexpected argument") || e.contains("unrecognized subcommand"), "{args:?}: {e}");
    }
    let help = m.ok(&["publish", "--help"]).to_lowercase();
    assert!(!help.contains("public") && !help.contains("private"), "{help}");
    let pin = m.ok(&["publish", &f]);
    assert!(pin.starts_with(&format!("{}/p/k51", s.base)), "{pin}");
    assert!(Machine::new(&s).err(&["get", &pin]).contains("this pin is private. Its owner can create a share link for it."));
}

/// Make a link, read it on another machine, list it, revoke it.
#[test]
fn a_link_is_made_listed_and_revoked() {
    let s = start();
    let (m, other) = (Machine::new(&s), Machine::new(&s));
    let pin = m.ok(&["publish", &m.file("a.md", "# Notes\n\none\n"), "--title", "Notes"]);
    assert_eq!(m.ok(&["links", &pin]), "");
    let o = m.run(&["share", &pin, "--label", "for Ana"]);
    assert!(o.ok, "{}", o.err);
    let link = o.out;
    assert!(link.starts_with(&format!("{}/s/", s.base)) && !link.contains('\n'), "{link}");
    assert!(o.err.contains("the whole pin") && o.err.contains("7 days"), "what it covers and when it ends: {}", o.err);

    assert_eq!(other.ok(&["get", &link]), "# Notes\n\none");
    let v = other.ok(&["verify", &link]);
    assert!(v.contains("v1 of 1") && v.contains("read, hash and commit checked"), "{v}");
    assert!(!other.dir.path().join("cfg/seed").exists(), "reading a link needs no key");
    // It follows the pin.
    m.ok(&["update", &pin, &m.file("a.md", "two\n")]);
    assert_eq!(other.ok(&["get", &link]), "two");
    assert_eq!(other.ok(&["get", &format!("{link}/v/1")]), "# Notes\n\none");
    // It is not the pin: only its owner updates, shares and lists.
    for args in [&["update", &link, &m.file("b", "x")][..], &["share", &link], &["links", &link], &["unpin", &link]] {
        assert!(m.err(args).contains("not a share link"), "{args:?}");
    }

    let rows = m.json(&["links", &pin]);
    let r = &rows["links"][0];
    assert_eq!((r["label"].as_str(), r["path"].as_str()), (Some("for Ana"), Some("")), "{rows}");
    let left = r["ends"].as_u64().unwrap() - r["created"].as_u64().unwrap();
    assert_eq!(left, 7 * 86400);
    assert!(r["last_used"].is_u64(), "{rows}");
    let text = m.ok(&["links", &pin]);
    let short = r["short"].as_str().unwrap();
    assert!(text.contains(short) && text.contains("for Ana") && text.contains("whole pin"), "{text}");
    let token = link.rsplit('/').next().unwrap();
    assert!(!text.contains(token) && !rows.to_string().contains(token), "a list cannot give a link back");

    // Another one, then revoke each: by the link, and by its short ID.
    let second = m.ok(&["share", &pin]);
    m.ok(&["unshare", &pin, short]);
    assert!(other.err(&["get", &link]).contains("this link does not work: it may have expired or been turned off"));
    assert_eq!(other.ok(&["get", &second]), "two");
    m.ok(&["unshare", &pin, &second]);
    assert!(!other.run(&["get", &second]).ok);
    assert!(m.err(&["unshare", &pin, short]).contains("no such link"));
    assert_eq!(m.ok(&["links", &pin]), "");
}

/// `--expires`, `--window`, `--version` and a path.
#[test]
fn what_a_link_covers_and_when_it_ends() {
    let s = start();
    let (m, other) = (Machine::new(&s), Machine::new(&s));
    let dir = m.dir.path().join("src");
    write(&dir, &[("docs/a.md", "a\n"), ("docs/deep/b.md", "b\n"), ("other.txt", "o\n")]);
    let pin = m.ok(&["publish", dir.to_str().unwrap()]);
    let span = |args: &[&str]| {
        let mut a = vec!["share", &pin];
        a.extend(args);
        let j = m.json(&a);
        (j["link"].as_str().unwrap().to_string(), j["expires"].as_u64().map(|e| e.abs_diff(kunai_cli::now())), j["window"].as_u64())
    };
    for (e, secs) in [("1h", 3600), ("1d", 86400), ("30d", 30 * 86400)] {
        assert!(span(&["--expires", e]).1.unwrap().abs_diff(secs) < 30, "{e}");
    }
    assert_eq!(span(&["--expires", "never"]).1, None);
    assert_eq!(span(&["--window", "10m"]).2, Some(600));
    for bad in ["7", "x", "-1d", "0h", ""] {
        assert!(m.err(&["share", &pin, &format!("--expires={bad}")]).contains("1h, 7d or never"), "{bad:?}");
    }

    let (folder, ..) = span(&["docs"]);
    assert_eq!(other.ok(&["get", &folder]), "file\t2\ta.md\ndir\t2\tdeep/");
    assert_eq!(other.ok(&["get", &format!("{folder}/raw/deep/b.md")]), "b");
    let out = other.dir.path().join("copy");
    other.ok(&["get", &folder, "-o", out.to_str().unwrap()]);
    assert_eq!(std::fs::read_to_string(out.join("deep/b.md")).unwrap(), "b\n");
    assert!(other.ok(&["verify", &folder]).contains("names above it were not checked"));
    assert!(!other.run(&["get", &format!("{folder}/raw/other.txt")]).ok);
    let (file, ..) = span(&["docs/a.md"]);
    assert_eq!(other.ok(&["get", &file]), "a");
    assert!(m.err(&["share", &pin, "docs/none.md"]).contains("docs/none.md"));

    // A link to one version stays there, and answers for no other.
    let (fixed, ..) = span(&["--version", "1"]);
    write(&dir, &[("other.txt", "changed\n")]);
    m.ok(&["update", &pin, dir.to_str().unwrap()]);
    assert_eq!(other.ok(&["get", &format!("{fixed}/raw/other.txt")]), "o");
    assert_eq!(other.ok(&["get", &format!("{fixed}/v/1/raw/other.txt")]), "o");
    assert!(other.err(&["get", &format!("{fixed}/v/2/raw/other.txt")]).contains("this link is for version 1 only"));
}

/// `publish --share` publishes and prints a link in one step.
#[test]
fn publish_and_share_at_once() {
    let s = start();
    let (m, other) = (Machine::new(&s), Machine::new(&s));
    let f = m.file("a.txt", "one\n");
    let j = m.json(&["publish", "--share", "1h", &f]);
    let link = j["share"]["link"].as_str().unwrap();
    assert_eq!(other.ok(&["get", link]), "one");
    let link = m.ok(&["publish", "--share", "never", &f]);
    assert!(link.contains("/s/"), "the link alone, to copy: {link}");
    assert_eq!(other.ok(&["get", &link]), "one");
    // A bad time is refused before anything is published.
    let e = m.err(&["publish", "--share", "soon", &f]);
    assert!(e.contains("1h, 7d or never"), "{e}");
}

/// A pin with a secret in it is published with a warning. A link that
/// reaches the secret is refused until it is asked for by name.
#[test]
fn secrets_are_asked_about_when_a_link_is_made() {
    let s = start();
    let m = Machine::new(&s);
    let dir = m.dir.path().join("src");
    write(&dir, &[("docs/a.md", "a\n"), ("conf/keys.txt", &format!("x\nkey = {}\n", secret()))]);
    let o = m.run(&["publish", dir.to_str().unwrap()]);
    assert!(o.ok && o.err.contains("conf/keys.txt:2 looks like a AWS access key ID") && !o.err.contains(&secret()), "{}", o.err);
    let pin = o.out;
    // The secret is gone from the latest version, but not from the pin.
    write(&dir, &[("conf/keys.txt", "none\n")]);
    m.ok(&["update", &pin, dir.to_str().unwrap()]);
    for path in ["", "conf", "conf/keys.txt"] {
        let args: Vec<&str> = ["share", &pin, path].into_iter().filter(|a| !a.is_empty()).collect();
        let e = m.err(&args);
        assert!(e.contains("conf/keys.txt:2") && e.contains("version 1") && e.contains("--allow-secrets"), "{path}: {e}");
    }
    assert_eq!(m.ok(&["links", &pin]), "", "nothing was made");
    m.ok(&["share", &pin, "docs"]);
    m.ok(&["share", &pin, "--allow-secrets"]);
    // One text, and `publish --share`: published, not shared.
    let f = m.file("k.txt", &secret());
    let o = m.run(&["publish", "--share", "7d", &f]);
    assert!(!o.ok && o.err.contains("--allow-secrets") && o.err.contains("/p/k51"), "says where the pin is: {}", o.err);
    m.ok(&["publish", "--share", "7d", "--allow-secrets", &f]);
}

/// A folder leaves out what the browser's chooser leaves out, and says so.
#[test]
fn a_folder_leaves_out_what_is_not_source() {
    let s = start();
    let m = Machine::new(&s);
    let dir = m.dir.path().join("src");
    let all = [
        (".env", "A=1\n"), ("sub/.env.local", "A=1\n"), (".env.example", "A=\n"), ("deploy.pem", "x\n"), (".DS_Store", "x\n"),
        ("node_modules/x/index.js", "x\n"), ("web/node_modules/y/index.js", "x\n"), ("target/debug/app", "x\n"), ("src/main.rs", "fn main() {}\n"),
        (".gitignore", "*.log\n"), ("a.log", "x\n"), (".git/config", "x\n"), (".github/ci.yml", "x\n"),
    ];
    write(&dir, &all);
    let d = dir.to_str().unwrap();
    let names = |pin: &str| -> Vec<String> {
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("o");
        m.ok(&["get", pin, "-o", to.to_str().unwrap()]);
        kunai_cli::dir::read_dir(&to, kunai_cli::dir::Keep::All).unwrap().0.into_keys().collect()
    };
    let o = m.run(&["publish", d]);
    assert!(o.ok);
    let source = [".env.example", ".github/ci.yml", ".gitignore", "src/main.rs"];
    assert_eq!(names(&o.out), source);
    for part in ["left out", ".env", "node_modules", "--include-all"] {
        assert!(o.err.contains(part), "{part}: {}", o.err);
    }
    // Everything but git's own folder.
    let p = m.ok(&["publish", "--include-all", d]);
    assert_eq!(names(&p).len(), all.len() - 1);
    // Only what .gitignore names comes back.
    let p = m.ok(&["publish", "--no-ignore", d]);
    assert_eq!(names(&p), [".env.example", ".github/ci.yml", ".gitignore", "a.log", "src/main.rs"]);
    // An update uses the same rules.
    write(&dir, &[("src/main.rs", "fn main() { }\n")]);
    m.ok(&["update", &o.out, d]);
    assert_eq!(names(&o.out), source);
    // A file named alone is what was asked for.
    assert!(m.run(&["publish", dir.join(".env").to_str().unwrap()]).ok);
    // A folder that has nothing else says why it is refused.
    let only = m.dir.path().join("only");
    write(&only, &[(".env", "A=1\n")]);
    let e = m.err(&["publish", only.to_str().unwrap()]);
    assert!(e.contains("no files to publish") && e.contains("--include-all"), "{e}");
}

/// After an instance was restored from a backup, `share` refuses the older
/// state, and the way out that it names works on `share` itself.
#[test]
fn a_link_can_be_made_after_a_rollback() {
    let s = start();
    let m = Machine::new(&s);
    let pin = m.ok(&["publish", &m.file("a.txt", "one\n")]);
    let id = pin.rsplit('/').next().unwrap();
    std::fs::write(m.dir.path().join("cfg/seen.json"), format!("{{\"{id}\": 9}}")).unwrap();
    let e = m.err(&["share", &pin]);
    assert!(e.contains("rollback") && e.contains("--accept-rollback"), "{e}");
    let link = m.ok(&["share", &pin, "--accept-rollback"]);
    assert_eq!(m.ok(&["get", &link]), "one");
}

/// `kunai rekey` says what it does, what it ends and what it cannot undo.
#[test]
fn a_rekey_says_what_it_does_and_does_not() {
    let s = start();
    let (m, other) = (Machine::new(&s), Machine::new(&s));
    let dir = m.dir.path().join("p");
    write(&dir, &[("docs/a.md", "a\n"), ("docs/b.md", "b\n"), ("top.md", "top\n")]);
    let pin = m.ok(&["publish", dir.to_str().unwrap(), "--title", "Project"]);
    let (docs, all) = (m.ok(&["share", &pin, "docs"]), m.ok(&["share", &pin]));
    assert_eq!(other.ok(&["get", &format!("{docs}/files/a.md")]), "a");
    let o = m.run(&["rekey", &pin, "docs"]);
    assert!(o.ok, "{}", o.err);
    assert!(o.out.starts_with(&format!("{}/v/bafy", s.base)), "{}", o.out);
    for w in ["version 2 seals docs under new keys", "version 1 stays readable with the old key", "1 share link to it ended", "to the whole pin still opens it"] {
        assert!(o.err.contains(w), "{w}: {}", o.err);
    }
    assert!(other.err(&["get", &docs]).contains("this link does not work"));
    assert_eq!(other.ok(&["get", &format!("{all}/files/docs/a.md")]), "a");
    let j = m.json(&["rekey", &pin]);
    assert_eq!((j["n"].as_u64(), j["path"].as_str(), j["ended"].as_array().unwrap().len()), (Some(3), Some(""), 1), "{j}");
    assert!(!j.to_string().contains("/s/"), "no link is printed");
    assert!(other.err(&["get", &all]).contains("this link does not work"));
    assert_eq!(m.ok(&["get", &format!("{pin}/files/docs/b.md")]), "b");
    assert!(m.ok(&["history", &pin]).lines().all(|l| l.contains("Project")), "the title stays");
    assert!(m.err(&["rekey", &pin, "nope"]).contains("no such path"));
    assert!(other.err(&["rekey", &pin]).contains("no key file"));
}
