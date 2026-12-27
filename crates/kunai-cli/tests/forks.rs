//! Forks: a copy under another key that says where it is from, when the link
//! allows it, and an instance that is not told that the two belong together.

mod common;

use common::{Machine, Srv, start_with, write};
use kunai_core::cids;
use kunai_core::pinid::PinId;
use serde_json::{Value, json};
use std::io::{Read, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

type Bytes = Arc<Mutex<Vec<u8>>>;

/// All that the server in this process logs, down to its debug lines.
fn logged() -> Bytes {
    static LOG: OnceLock<Bytes> = OnceLock::new();
    struct W(Bytes);
    impl std::io::Write for W {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    LOG.get_or_init(|| {
        let all = Bytes::default();
        let to = all.clone();
        tracing_subscriber::fmt().with_ansi(false).with_writer(move || W(to.clone())).with_max_level(tracing::Level::DEBUG).init();
        all
    })
    .clone()
}

struct Set {
    srv: Srv,
    data: String,
    /// What each connection sent, in the order of the connections.
    heard: Arc<Mutex<Vec<Bytes>>>,
}

/// An instance behind an address that writes down all that is sent to it.
fn set() -> Set {
    logged();
    let front = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", front.local_addr().unwrap());
    let (mut data, public) = (String::new(), base.clone());
    let mut srv = start_with(|c| {
        data = c.data.clone();
        c.public_url = public;
    });
    let to = srv.base.trim_start_matches("http://").to_string();
    srv.base = base;
    let heard: Arc<Mutex<Vec<Bytes>>> = Default::default();
    let all = heard.clone();
    std::thread::spawn(move || {
        for c in front.incoming().flatten() {
            let s = TcpStream::connect(&to).unwrap();
            let one = Bytes::default();
            all.lock().unwrap().push(one.clone());
            let (mut cr, mut sw, mut sr, mut cw) = (c.try_clone().unwrap(), s.try_clone().unwrap(), s, c);
            std::thread::spawn(move || {
                let mut buf = [0u8; 65536];
                while let Ok(n @ 1..) = cr.read(&mut buf) {
                    one.lock().unwrap().extend(&buf[..n]);
                    if sw.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
                let _ = sw.shutdown(std::net::Shutdown::Write);
            });
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut sr, &mut cw);
                let _ = cw.shutdown(std::net::Shutdown::Write);
            });
        }
    });
    Set { srv, data, heard }
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_else(|| panic!("{v} is no text"))
}

fn has(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// Every way in which a pin and its versions could be written.
fn marks(pin: &str, versions: &[&str]) -> Vec<Vec<u8>> {
    let mut out = vec![];
    let mut add = |raw: &[u8]| {
        let hex: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        out.extend([raw.to_vec(), hex.into_bytes(), kunai_core::util::b64url(raw).into_bytes()]);
    };
    add(PinId::parse(pin).unwrap().public());
    versions.iter().for_each(|v| add(cids::parse(v).unwrap().hash().digest()));
    out.push(pin.as_bytes().to_vec());
    out.extend(versions.iter().map(|v| v.as_bytes().to_vec()));
    out
}

fn any(hay: &[u8], of: &[Vec<u8>]) -> bool {
    of.iter().any(|m| has(hay, m))
}

/// The requests of one connection. A body has a length or comes in chunks, and
/// no body here holds the first line of a request.
fn requests(all: &[u8]) -> Vec<&[u8]> {
    let starts: Vec<usize> = (0..all.len())
        .filter(|&i| {
            (i == 0 || all[..i].ends_with(b"\n") || all[i - 1] != b' ')
                && [&b"GET /"[..], b"POST /", b"HEAD /", b"PUT /", b"DELETE /"].iter().any(|m| all[i..].starts_with(m))
        })
        .collect();
    starts.iter().zip(starts.iter().skip(1).chain([&all.len()])).map(|(a, b)| &all[*a..*b]).collect()
}

/// No request, no log line, no row and no block has marks of both.
#[track_caller]
fn unrelated(set: &Set, a: (&str, &[&str]), b: (&str, &[&str])) {
    let (x, y) = (marks(a.0, a.1), marks(b.0, b.1));
    let mut seen = (0, 0);
    let mut check = |what: &str, bytes: &[u8]| {
        let (p, q) = (any(bytes, &x), any(bytes, &y));
        seen = (seen.0 + p as usize, seen.1 + q as usize);
        assert!(!(p && q), "{what} has both: {}", String::from_utf8_lossy(bytes).chars().take(600).collect::<String>());
    };
    for c in set.heard.lock().unwrap().iter() {
        for r in requests(&c.lock().unwrap()) {
            check("a request", r);
        }
    }
    for l in logged().lock().unwrap().split(|b| *b == b'\n') {
        check("a log line", l);
    }
    let db = rusqlite::Connection::open(format!("{}/kunai.db", set.data)).unwrap();
    let tables: Vec<String> =
        db.prepare("SELECT name FROM sqlite_master WHERE type = 'table'").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
    for t in tables {
        let mut q = db.prepare(&format!("SELECT * FROM \"{t}\"")).unwrap();
        let n = q.column_count();
        let mut rows = q.query([]).unwrap();
        while let Some(r) = rows.next().unwrap() {
            let row: Vec<u8> = (0..n)
                .flat_map(|i| match r.get_ref(i).unwrap() {
                    rusqlite::types::ValueRef::Text(b) | rusqlite::types::ValueRef::Blob(b) => [b, b"|"].concat(),
                    v => format!("{v:?}|").into_bytes(),
                })
                .collect();
            check(&format!("a row of {t}"), &row);
        }
    }
    drop(db);
    for f in files(Path::new(&set.data)) {
        if !f.file_name().unwrap().to_string_lossy().starts_with("kunai.db") {
            check(&format!("{}", f.display()), &std::fs::read(&f).unwrap());
        }
    }
    assert!(seen.0 > 5 && seen.1 > 5, "the marks are found at all: {seen:?}");
}

fn files(d: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(d).unwrap().flatten().flat_map(|e| if e.path().is_dir() { files(&e.path()) } else { vec![e.path()] }).collect()
}

/// The versions of a pin, the newest first.
fn versions(m: &Machine, pin: &str) -> Vec<String> {
    m.json(&["history", pin]).as_array().unwrap().iter().map(|v| s(&v["version"]).to_string()).collect()
}

#[test]
fn a_text_is_forked_when_its_link_allows_it() {
    let all = set();
    let (a, b) = (Machine::new(&all.srv), Machine::new(&all.srv));
    let p = a.json(&["publish", "--title", "The plan", &a.file("plan.md", "# one\n")]);
    let (pin, version) = (s(&p["pin"]), s(&p["version"]));

    // Off unless it is asked for, and the refusal says whom to ask.
    let no = a.ok(&["share", pin]);
    let e = b.err(&["fork", &no]);
    assert!(e.contains("does not allow") && e.contains("--allow-fork") && e.contains("who gave you the link"), "{e}");
    assert!(!e.contains(no.rsplit('/').next().unwrap()));
    assert_eq!(b.json(&["pins"]), json!([]));

    let yes = a.ok(&["share", "--allow-fork", pin]);
    let f = b.json(&["fork", &yes]);
    let fork = s(&f["pin"]);
    assert!(fork != pin && f["n"] == 1);
    assert_eq!((&f["forked_from"]["pin"], &f["forked_from"]["version"]), (&p["pin"], &p["version"]));
    let got = b.json(&["get", fork]);
    assert_eq!((&got["text"], &got["title"]), (&json!("# one\n"), &json!("The plan")));

    // It says so from every version, to whoever can read it.
    b.ok(&["update", fork, &b.file("plan.md", "# two\n")]);
    let link = b.ok(&["share", fork]);
    let c = Machine::new(&all.srv);
    for n in ["1", "2"] {
        for (who, of) in [(&b, fork), (&c, &*link)] {
            let v = who.json(&["verify", of, "--version", n]);
            assert_eq!((&v["forked_from"]["pin"], &v["forked_from"]["version"]), (&p["pin"], &p["version"]), "{v}");
            // Without a link to the origin: that it is there, and who signed it.
            assert_eq!((&v["forked_from"]["signed"], &v["forked_from"]["proof"]["state"]), (&json!(true), &json!("not asked")));
            assert!(
                who.ok(&["verify", of, "--version", n]).contains(&format!("forked from  {pin}, version {version}: its record is there and signed by that pin"))
            );
        }
    }
    let about: Value = get(&format!("{link}/about"));
    assert_eq!((&about["forked_from"]["pin"], &about["fork"]), (&p["pin"], &json!(false)));
    assert_eq!(get(&format!("{yes}/about"))["fork"], true);
    // The origin says nothing of it.
    assert_eq!(a.json(&["verify", pin])["forked_from"], Value::Null);
    // No option leaves it out.
    assert!(!b.ok(&["fork", "--help"]).to_lowercase().contains("without saying"));
}

fn get(url: &str) -> Value {
    reqwest::blocking::Client::builder().no_proxy().build().unwrap().get(url).send().unwrap().json().unwrap()
}

#[test]
fn a_folder_is_forked_whole_or_in_part() {
    let all = set();
    let (a, b) = (Machine::new(&all.srv), Machine::new(&all.srv));
    let big: String = (0..90_000).map(|i| format!("line {i}\n")).collect();
    write(&a.dir.path().join("d"), &[("docs/a.md", "a\n"), ("docs/deep/b.txt", "b\n"), ("big.txt", &big), ("run.sh", "#!/bin/sh\n")]);
    let p = a.json(&["publish", a.dir.path().join("d").to_str().unwrap()]);
    let pin = s(&p["pin"]);
    write(&a.dir.path().join("d"), &[("later.md", "later\n")]);
    a.ok(&["update", pin, a.dir.path().join("d").to_str().unwrap()]);
    let whole = a.ok(&["share", "--allow-fork", pin]);
    let f = b.json(&["fork", &whole]);
    let fork = s(&f["pin"]);
    // The version that the link shows, and not those before it.
    assert_eq!(versions(&b, fork).len(), 1);
    assert_eq!(b.json(&["verify", fork])["content_id"]["id"], a.json(&["verify", pin])["content_id"]["id"], "the same files have the same git ID");
    let out = b.dir.path().join("out");
    b.ok(&["get", fork, "-o", out.to_str().unwrap()]);
    assert_eq!(std::fs::read_to_string(out.join("big.txt")).unwrap(), big);

    let part = a.ok(&["share", "--allow-fork", pin, "docs"]);
    let g = b.json(&["fork", &part]);
    assert_eq!(b.json(&["get", s(&g["pin"])]).as_array().unwrap().len(), 2);
    assert_eq!(b.json(&["verify", s(&g["pin"])])["forked_from"]["pin"], p["pin"]);
    let one = a.ok(&["share", "--allow-fork", pin, "docs/a.md"]);
    let h = b.json(&["fork", &one]);
    assert_eq!(b.json(&["get", s(&h["pin"])])["text"], "a\n");
    // A link to a part of a fork says it too, and a link to one of a fork's
    // folders is no way to hide it.
    let l = b.ok(&["share", fork, "docs"]);
    assert_eq!(Machine::new(&all.srv).json(&["verify", &l])["forked_from"]["pin"], p["pin"]);

    // A fork of a fork names what it was made from.
    let l = b.ok(&["share", "--allow-fork", fork]);
    let c = Machine::new(&all.srv);
    let i = c.json(&["fork", &l]);
    assert_eq!(i["forked_from"]["pin"], f["pin"]);

    // Nothing here ties the one to the other.
    let (x, y) = (versions(&a, pin), versions(&b, fork));
    unrelated(&all, (pin, &x.iter().map(|v| &**v).collect::<Vec<_>>()), (fork, &y.iter().map(|v| &**v).collect::<Vec<_>>()));
}

fn git(m: &Machine, dir: &Path, link: Option<&str>, args: &[&str]) -> String {
    let mut c = Command::new("git");
    m.surroundings(&mut c);
    let bin = Path::new(env!("CARGO_BIN_EXE_git-remote-kunai")).parent().unwrap();
    c.current_dir(dir).args(args).env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()));
    for (k, v) in [("GIT_CONFIG_NOSYSTEM", "1"), ("GIT_CONFIG_GLOBAL", "/dev/null"), ("GIT_TERMINAL_PROMPT", "0")] {
        c.env(k, v);
    }
    for who in ["AUTHOR", "COMMITTER"] {
        c.env(format!("GIT_{who}_NAME"), "Ada").env(format!("GIT_{who}_EMAIL"), "ada@example.com");
    }
    if let Some(l) = link {
        c.env("KUNAI_LINK", l);
    }
    let o = c.output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim_end().to_string()
}

fn commit(m: &Machine, dir: &Path, file: &str, text: &str) {
    write(dir, &[(file, text)]);
    git(m, dir, None, &["add", "-A"]);
    git(m, dir, None, &["commit", "-qm", file]);
}

/// The whole way round: fork, change, the origin goes on, merge, push.
#[test]
fn a_repository_is_forked_with_its_history_and_merged_with_git() {
    let all = set();
    let (a, b) = (Machine::new(&all.srv), Machine::new(&all.srv));
    let (theirs, ours) = (a.dir.path().join("theirs"), b.dir.path().join("ours"));
    std::fs::create_dir_all(&theirs).unwrap();
    git(&a, &theirs, None, &["init", "-qb", "main"]);
    for i in 0..5 {
        commit(&a, &theirs, &format!("f{i}.txt"), &format!("{i}\n"));
    }
    let at = |m: &Machine, pin: &str| kunai_cli::remote_helper::remote::address(&m.base, &PinId::parse(pin).unwrap());
    git(&a, &theirs, None, &["remote", "add", "origin", &a.ok(&["new"])]);
    git(&a, &theirs, None, &["push", "-q", "origin", "main"]);
    let pin = s(&a.json(&["pins"])[0]["pin"]).to_string();
    let link = a.ok(&["share", "--allow-fork", &pin]);
    let head = git(&a, &theirs, None, &["rev-parse", "HEAD"]);

    let f = b.json(&["fork", &link]);
    let fork = s(&f["pin"]).to_string();
    assert_eq!((&f["n"], &f["forked_from"]["pin"]), (&json!(5), &json!(pin)));
    git(&b, b.dir.path(), None, &["clone", "-q", &at(&b, &fork), "ours"]);
    assert_eq!(git(&b, &ours, None, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&b, &ours, None, &["log", "--format=%H"]), git(&a, &theirs, None, &["log", "--format=%H"]));

    // Both go on, and the origin is another remote.
    commit(&b, &ours, "mine.txt", "mine\n");
    commit(&a, &theirs, "more.txt", "more\n");
    git(&a, &theirs, None, &["push", "-q", "origin", "main"]);
    git(&b, &ours, None, &["remote", "add", "upstream", "kunai::link"]);
    git(&b, &ours, Some(&link), &["fetch", "-q", "upstream"]);
    assert_eq!(git(&b, &ours, None, &["rev-parse", "upstream/main"]), git(&a, &theirs, None, &["rev-parse", "main"]));
    git(&b, &ours, None, &["merge", "-q", "-m", "both", "upstream/main"]);
    git(&b, &ours, None, &["push", "-q", "origin", "main"]);
    let merged = git(&b, &ours, None, &["rev-parse", "HEAD"]);

    // The other way: a link to the fork is a remote of the origin's owner.
    let back = b.ok(&["share", &fork]);
    git(&a, &theirs, Some(&back), &["pull", "-q", "--ff-only", "kunai::link", "main"]);
    git(&a, &theirs, None, &["push", "-q", "origin", "main"]);
    assert_eq!(git(&a, &theirs, None, &["rev-parse", "HEAD"]), merged);
    assert_eq!(a.json(&["verify", &pin])["content_id"]["id"], b.json(&["verify", &fork])["content_id"]["id"]);
    // What was pushed says it too.
    assert_eq!(b.json(&["verify", &fork])["forked_from"]["pin"], json!(pin));
    assert_eq!(b.json(&["verify", &fork, "--version", "3"])["forked_from"]["pin"], json!(pin));
    assert!(!files(b.dir.path()).iter().any(|p| p.to_string_lossy().contains("forking")), "the copy it was made from is gone");

    // Only what the link shows, without its history, when that is asked for.
    let g = b.json(&["fork", "--no-history", &link]);
    assert_eq!(versions(&b, s(&g["pin"])).len(), 1);

    let (x, y) = (versions(&a, &pin), versions(&b, &fork));
    unrelated(&all, (&pin, &x.iter().map(|v| &**v).collect::<Vec<_>>()), (&fork, &y.iter().map(|v| &**v).collect::<Vec<_>>()));
}

/// A plan can say how large a fork may be. Nothing is sent before that is known.
#[test]
fn a_fork_over_the_plans_size_is_refused_before_it_is_sent() {
    logged();
    let mut db = String::new();
    let srv = start_with(|c| {
        db = format!("{}/kunai.db", c.data);
        let plans = format!("{}/plans.toml", c.data);
        std::fs::create_dir_all(&c.data).unwrap();
        std::fs::write(&plans, "default = \"free\"\n[plans.free]\nfork_size = 1000\n").unwrap();
        c.plans = Some(plans);
    });
    let (a, b) = (Machine::new(&srv), Machine::new(&srv));
    let count = || {
        rusqlite::Connection::open(&db)
            .unwrap()
            .query_row("SELECT (SELECT count(*) FROM held) + (SELECT count(*) FROM staged)", [], |r| r.get::<_, u64>(0))
            .unwrap()
    };
    write(&a.dir.path().join("d"), &[("a.txt", &"x".repeat(900)), ("b.txt", &"y".repeat(900))]);
    let repo = a.dir.path().join("r");
    std::fs::create_dir_all(&repo).unwrap();
    git(&a, &repo, None, &["init", "-qb", "main"]);
    commit(&a, &repo, "a.txt", &"x".repeat(900));
    commit(&a, &repo, "a.txt", &"y".repeat(900));
    git(&a, &repo, None, &["push", "-q", &a.ok(&["new"]), "main"]);
    let pushed = s(&a.json(&["pins"])[0]["pin"]).to_string();
    for pin in [
        s(&a.json(&["publish", &a.file("t.md", &"z".repeat(1100))])["pin"]).to_string(),
        s(&a.json(&["publish", a.dir.path().join("d").to_str().unwrap()])["pin"]).to_string(),
        pushed.clone(),
    ] {
        let link = a.ok(&["share", "--allow-fork", &pin]);
        let before = count();
        let e = b.err(&["fork", &link]);
        assert!(e.contains("fork_size") && e.contains("1000 bytes"), "{e}");
        assert_eq!(count(), before);
    }
    // One version of it is under the limit.
    let link = a.ok(&["share", "--allow-fork", &pushed]);
    b.ok(&["fork", "--no-history", &link]);
}

/// The words of the link's maker, and nothing that a reader could not do anyway.
#[test]
fn a_link_after_a_rekey_forks_without_what_it_does_not_open() {
    let all = set();
    let (a, b) = (Machine::new(&all.srv), Machine::new(&all.srv));
    let repo = a.dir.path().join("r");
    std::fs::create_dir_all(&repo).unwrap();
    git(&a, &repo, None, &["init", "-qb", "main"]);
    commit(&a, &repo, "a.txt", "1\n");
    commit(&a, &repo, "a.txt", "2\n");
    git(&a, &repo, None, &["push", "-q", &a.ok(&["new"]), "main"]);
    let pin = s(&a.json(&["pins"])[0]["pin"]).to_string();
    a.ok(&["rekey", &pin]);
    let link = a.ok(&["share", "--allow-fork", &pin]);
    let e = b.err(&["fork", &link]);
    assert!(e.contains("--no-history"), "{e}");
    let f = b.json(&["fork", "--no-history", &link]);
    assert_eq!(versions(&b, s(&f["pin"])).len(), 1);
}
