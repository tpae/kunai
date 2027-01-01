//! What an agent with a shell uses: `kunai wait`, the first run on a machine
//! with no key, and the fields of `--json` that docs/agents.md lists.

mod common;

use common::{Machine, Srv, start, start_with, write};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn spawn(m: &Machine, args: &[&str]) -> Child {
    Command::new(env!("CARGO_BIN_EXE_kunai"))
        .args(["--instance", &m.base])
        .args(args)
        .env("KUNAI_CONFIG_DIR", m.dir.path().join("cfg"))
        .env("NO_PROXY", "127.0.0.1")
        .env_remove("KUNAI_SEED")
        .env("KUNAI_CALENDARS", "off")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

/// How it ended, what it printed, and its last words.
#[track_caller]
fn ended(mut c: Child, secs: u64) -> (Option<i32>, String, String) {
    let t = Instant::now();
    while c.try_wait().unwrap().is_none() {
        if t.elapsed() > Duration::from_secs(secs) {
            let _ = c.kill();
            panic!("still running after {secs} s: {:?}", c.wait_with_output());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let o = c.wait_with_output().unwrap();
    (o.status.code(), String::from_utf8(o.stdout).unwrap(), String::from_utf8(o.stderr).unwrap())
}

/// A pin with one version and a link to it.
fn shared(m: &Machine, text: &str) -> (String, String) {
    let j = m.json(&["publish", &m.file("a.txt", text), "--share", "1h"]);
    (j["pin"].as_str().unwrap().into(), j["share"]["link"].as_str().unwrap().into())
}

fn update(m: &Machine, pin: &str, text: &str) {
    m.ok(&["update", pin, &m.file("a.txt", text)]);
}

#[test]
fn wait_prints_the_next_version() {
    let s = start();
    let (m, other) = (Machine::new(&s), Machine::new(&s));
    let (pin, link) = shared(&m, "one\n");
    let w = spawn(&other, &["wait", &link]);
    std::thread::sleep(Duration::from_millis(700));
    update(&m, &pin, "two\n");
    let t = Instant::now();
    let (code, out, err) = ended(w, 5);
    assert_eq!((code, out.as_str()), (Some(0), "two\n"), "{err}");
    assert!(t.elapsed() < Duration::from_secs(1) && err.contains("version 2"), "{err}");
    assert!(!other.dir.path().join("cfg/seed").exists(), "it needs no key");

    // --after: one after another, at once for those that are there.
    update(&m, &pin, "three\n");
    assert_eq!(other.ok(&["wait", &link, "--after", "0"]), "one");
    assert_eq!(other.ok(&["wait", &link, "--after", "1"]), "two");
    let j = other.json(&["wait", &link, "--after", "2"]);
    assert_eq!((&j["changed"], &j["n"], &j["latest"], &j["kind"], &j["text"]), (&true.into(), &3.into(), &3.into(), &"text".into(), &"three\n".into()), "{j}");
    assert_eq!(j["pin"], pin.as_str());

    // One that was removed is passed over.
    m.ok(&["unpin", &pin, "--version", "2"]);
    assert_eq!(other.ok(&["wait", &link, "--after", "1"]), "three");
}

#[test]
fn the_end_of_the_time_is_not_a_failure_and_has_a_code_of_its_own() {
    let s = start();
    let (m, other) = (Machine::new(&s), Machine::new(&s));
    let (_, link) = shared(&m, "one\n");
    let t = Instant::now();
    let (code, out, err) = ended(spawn(&other, &["wait", &link, "--timeout", "1s"]), 5);
    assert_eq!((code, out.as_str(), err.lines().last()), (Some(3), "", Some("no newer version than 1 yet")));
    assert!((900..2500).contains(&t.elapsed().as_millis()), "{:?}", t.elapsed());
    let (code, out, _) = ended(spawn(&other, &["--json", "wait", &link, "--timeout", "0"]), 5);
    let j: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!((code, j), (Some(3), serde_json::json!({ "changed": false, "n": 1 })));
    assert!(other.err(&["wait", &link, "--timeout", "soon"]).contains("give 30s, 10m or 2h"));
}

#[test]
fn a_link_that_is_revoked_ends_the_wait() {
    let s = start();
    let (m, other) = (Machine::new(&s), Machine::new(&s));
    let (pin, link) = shared(&m, "one\n");
    let w = spawn(&other, &["wait", &link]);
    std::thread::sleep(Duration::from_millis(700));
    m.ok(&["unshare", &pin, &link]);
    let t = Instant::now();
    let (code, out, err) = ended(w, 5);
    assert!(t.elapsed() < Duration::from_secs(1));
    assert_eq!((code, out.as_str()), (Some(1), ""));
    // As a fresh request is told.
    assert_eq!(err, other.err(&["wait", &link]));
    assert!(err.contains("this link does not work: it may have expired or been turned off"), "{err}");
}

#[test]
fn what_cannot_change_is_not_waited_for() {
    let s = start();
    let (m, other) = (Machine::new(&s), Machine::new(&s));
    let (pin, link) = shared(&m, "one\n");
    let fixed = m.ok(&["share", &pin, "--version", "1"]);
    for l in [&fixed, &format!("{link}/v/1")] {
        assert!(other.err(&["wait", l]).contains("this link shows one version, which never changes"));
    }
    assert!(m.err(&["wait", &pin]).contains("takes a share link"));
}

/// Each version once, in order, with the content on its standard input and
/// nothing of the link in its surroundings.
#[test]
fn a_command_runs_for_each_version() {
    let s = start();
    let (m, other) = (Machine::new(&s), Machine::new(&s));
    let (pin, link) = shared(&m, "one\n");
    let log = other.dir.path().join("log");
    let l = log.display();
    let sh = format!(
        "(echo \"$KUNAI_NUMBER $KUNAI_PIN $KUNAI_VERSION\"; cat; env | grep -c -e {}) >> {l}; test $KUNAI_NUMBER != 4",
        link.rsplit('/').next().unwrap()
    );
    let w = spawn(&other, &["wait", &link, "--exec", &sh]);
    std::thread::sleep(Duration::from_millis(500));
    for t in ["two\n", "three\n", "four\n"] {
        update(&m, &pin, t);
    }
    let (code, _, err) = ended(w, 10);
    assert_eq!(code, Some(1), "it ends with a command that fails: {err}");
    assert!(err.contains("the command failed on version 4"), "{err}");
    let t = std::fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = t.lines().collect();
    assert_eq!(lines.len(), 9, "{t}");
    for (i, (n, text)) in [("2", "two"), ("3", "three"), ("4", "four")].iter().enumerate() {
        let who: Vec<&str> = lines[i * 3].split(' ').collect();
        assert_eq!((who[0], who[1], lines[i * 3 + 1], lines[i * 3 + 2]), (*n, &pin[..], *text, "0"), "{t}");
        assert!(who[2].starts_with("bafy"));
    }
    assert!(!std::fs::read_dir(other.dir.path().join("cfg")).unwrap().flatten().any(|f| f.file_name().to_string_lossy().contains("tmp")));
}

#[test]
fn a_folder_and_a_file_in_it() {
    let s = start();
    let (m, other) = (Machine::new(&s), Machine::new(&s));
    let dir = m.dir.path().join("src");
    write(&dir, &[("a.md", "a\n"), ("d/b.md", "b\n")]);
    let j = m.json(&["publish", dir.to_str().unwrap(), "--share", "1h"]);
    let link = j["share"]["link"].as_str().unwrap();
    assert_eq!(other.ok(&["wait", link, "--after", "0"]), "file\t2\ta.md\ndir\t2\td/");
    assert_eq!(other.ok(&["wait", &format!("{link}/files/d/b.md"), "--after", "0"]), "b");
    let j = other.json(&["wait", link, "--after", "0"]);
    assert_eq!((&j["kind"], &j["entries"][1]["name"], &j["n"]), (&"dir".into(), &"d".into(), &1.into()), "{j}");
    let j = other.json(&["wait", &format!("{link}/files/d/b.md"), "--after", "0"]);
    assert_eq!((&j["kind"], &j["text"], &j["path"]), (&"file".into(), &"b\n".into(), &"d/b.md".into()), "{j}");
}

/// Everything that passes between a client and the server.
fn relay(to: &str) -> (String, Arc<Mutex<Vec<u8>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let (at, to, seen) = (l.local_addr().unwrap().to_string(), to.trim_start_matches("http://").to_string(), Arc::new(Mutex::new(vec![])));
    let log = seen.clone();
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let s = TcpStream::connect(&to).unwrap();
            for (mut from, mut to) in [(c.try_clone().unwrap(), s.try_clone().unwrap()), (s, c)] {
                let log = log.clone();
                std::thread::spawn(move || {
                    let mut b = [0; 8192];
                    while let Ok(n @ 1..) = from.read(&mut b) {
                        log.lock().unwrap().extend(&b[..n]);
                        if to.write_all(&b[..n]).is_err() {
                            break;
                        }
                    }
                    let _ = to.shutdown(std::net::Shutdown::Both);
                });
            }
        }
    });
    (format!("http://{at}"), seen)
}

/// The instance is given the lookup ID and never the token, nor what it opens.
#[test]
fn waiting_shows_the_instance_the_lookup_id_alone() {
    let s = start();
    let (m, other) = (Machine::new(&s), Machine::new(&s));
    let (pin, link) = shared(&m, "a first text\n");
    let (at, seen) = relay(&s.base);
    let w = spawn(&other, &["wait", &link.replace(&s.base, &at)]);
    std::thread::sleep(Duration::from_millis(700));
    update(&m, &pin, "a second text\n");
    assert_eq!(ended(w, 5).1, "a second text\n");
    let seen = String::from_utf8_lossy(&seen.lock().unwrap()).into_owned();
    let token = link.rsplit('/').next().unwrap();
    let lookup = kunai_core::util::b64url(&kunai_core::grant::Token::parse(token).unwrap().lookup());
    assert!(seen.contains(&format!("GET /api/v1/grants/{lookup}/after/")), "{seen}");
    assert!(!seen.contains(token) && !seen.contains("second text") && !seen.contains("/s/"));
}

/// What the instance says is checked: one that says "changed" for nothing is
/// asked again, and one that serves another block is not believed.
#[test]
fn a_changed_block_is_refused() {
    let dir = Arc::new(Mutex::new(String::new()));
    let d = dir.clone();
    let s = start_with(move |c| *d.lock().unwrap() = c.data.clone());
    let (m, other) = (Machine::new(&s), Machine::new(&s));
    let (pin, link) = shared(&m, "one\n");
    let j = m.json(&["update", &pin, &m.file("a.txt", "two\n")]);
    let block = std::path::Path::new(&*dir.lock().unwrap()).join("store/ipfs").join(j["content"].as_str().unwrap());
    if !block.exists() {
        eprintln!("skipped: the blocks are not in files here (KUNAI_TEST_S3)");
        return;
    }
    let mut b = std::fs::read(&block).unwrap();
    *b.last_mut().unwrap() ^= 1;
    std::fs::write(&block, b).unwrap();
    let (code, out, err) = ended(spawn(&other, &["wait", &link, "--after", "1", "--timeout", "2s"]), 20);
    assert!(code == Some(1) && out.is_empty(), "{code:?} {out} {err}");
}

/// An instance from before there was waiting is told from a link that ended.
#[test]
fn an_old_instance_is_said_to_be_one() {
    let s = start();
    let m = Machine::new(&s);
    let (_, link) = shared(&m, "one\n");
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("http://{}", l.local_addr().unwrap());
    let base = s.base.clone();
    std::thread::spawn(move || {
        let http = reqwest::blocking::Client::builder().no_proxy().build().unwrap();
        for mut c in l.incoming().flatten() {
            let mut b = [0; 8192];
            let n = c.read(&mut b).unwrap_or(0);
            let path = String::from_utf8_lossy(&b[..n]).split(' ').nth(1).unwrap_or("/").to_string();
            let (status, body) = if path.contains("/after/") {
                (404, vec![])
            } else {
                let r = http.get(format!("{base}{path}")).send().unwrap();
                (r.status().as_u16(), r.bytes().unwrap().to_vec())
            };
            let _ = write!(c, "HTTP/1.1 {status} x\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
            let _ = c.write_all(&body);
        }
    });
    let (code, _, err) = ended(spawn(&m, &["wait", &link.replace(&s.base, &at)]), 20);
    assert!(code == Some(1) && err.contains("is an instance from before links could be waited on"), "{err}");
}

// ------------------------------------------------------------- the first run

fn key_file(m: &Machine) -> std::path::PathBuf {
    m.dir.path().join("cfg/seed")
}

/// Nothing to set up: the key is made, where it is and how to keep it is said
/// once, and what the key is never.
#[test]
fn the_first_publish_makes_a_key_and_says_where() {
    let s = start();
    let m = Machine::new(&s);
    let f = m.file("a.txt", "one\n");
    let first = m.run(&["publish", &f]);
    assert!(first.ok, "{}", first.err);
    let path = key_file(&m);
    assert!(first.err.contains(path.to_str().unwrap()) && first.err.contains("copy that") && first.err.contains("kunai key phrase"), "{}", first.err);
    assert!(first.out.starts_with(&format!("{}/p/", s.base)) && first.out.lines().count() == 1, "the address alone: {}", first.out);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }
    let seed = std::fs::read_to_string(&path).unwrap();
    let again = m.run(&["--json", "publish", &f, "--share", "1h"]);
    let more = m.run(&["update", &first.out, &f]);
    assert!(again.ok && more.ok && !again.err.contains("key file") && !more.err.contains("key file"), "once: {} {}", again.err, more.err);
    for o in [&first, &again, &more] {
        assert!(!o.out.contains(seed.trim()) && !o.err.contains(seed.trim()), "the seed was printed");
    }
}

/// Several agents that start on one new machine get one key between them.
#[test]
fn a_key_is_made_once_by_many_at_once() {
    let s = start();
    for _ in 0..3 {
        let m = Machine::new(&s);
        let f = m.file("a.txt", "one\n");
        let all: Vec<_> = (0..6).map(|_| spawn(&m, &["publish", &f])).collect();
        let done: Vec<_> = all.into_iter().map(|c| ended(c, 30)).collect();
        assert!(done.iter().all(|d| d.0 == Some(0)), "{done:?}");
        assert_eq!(done.iter().filter(|d| d.2.contains("created a new key file")).count(), 1, "{done:?}");
        // One key: it opens all of them.
        for d in &done {
            assert_eq!(m.ok(&["get", d.1.trim()]), "one");
        }
    }
}

#[test]
fn a_key_that_cannot_be_kept_is_not_made() {
    let s = start();
    let m = Machine::new(&s);
    let f = m.file("a.txt", "one\n");
    std::fs::write(m.dir.path().join("cfg"), "a file, where the directory would be").unwrap();
    let e = m.err(&["publish", &f]);
    assert!(e.contains("KUNAI_CONFIG_DIR names another directory"), "{e}");
}

fn piped(m: &Machine, args: &[&str], input: &str) -> String {
    let mut c = Command::new(env!("CARGO_BIN_EXE_kunai"))
        .args(["--instance", &m.base])
        .args(args)
        .env("KUNAI_CONFIG_DIR", m.dir.path().join("cfg"))
        .env("NO_PROXY", "127.0.0.1")
        .env_remove("KUNAI_SEED")
        .env("KUNAI_CALENDARS", "off")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let o = c.wait_with_output().unwrap();
    assert!(o.status.success());
    String::from_utf8(o.stdout).unwrap().trim_end().into()
}

#[test]
fn publish_and_update_read_standard_input() {
    let s = start();
    let m = Machine::new(&s);
    let pin = piped(&m, &["publish", "-"], "from a pipe\n");
    piped(&m, &["update", &pin, "-"], "and again\n");
    assert_eq!(m.ok(&["get", &pin]), "and again");
    assert_eq!(m.json(&["get", &pin])["n"], 2);
}

/// The fields that docs/agents.md promises, for a text and for a folder.
#[test]
fn json_has_the_fields_that_are_listed() {
    let s: Srv = start();
    let m = Machine::new(&s);
    let dir = m.dir.path().join("src");
    write(&dir, &[("a.md", "a\n")]);
    let file = m.file("a.txt", "one\n");
    #[track_caller]
    fn has(what: &str, v: &serde_json::Value, fields: &str) {
        for f in fields.split(' ') {
            assert!(v.get(f).is_some(), "{what} lacks {f}: {v}");
        }
        let spec = include_str!("../../../docs/agents.md");
        let section = spec.split("### JSON output").nth(1).expect("docs/agents.md lists the fields").split("\n## ").next().unwrap();
        for f in fields.split(' ') {
            assert!(section.contains(&format!("`{f}`")), "docs/agents.md does not list {f} ({what})");
        }
    }
    let published = "pin n version content address permanent removed_after";
    for f in [&file[..], dir.to_str().unwrap()] {
        let j = m.json(&["publish", f, "--share", "1h"]);
        has("publish", &j, published);
        has("publish", &j, "share");
        has("share", &j["share"], "link id short path expires window");
        let pin = j["pin"].as_str().unwrap();
        has("update", &m.json(&["update", pin, f]), published);
        let j = m.json(&["share", pin]);
        has("share", &j, "link id short path expires window");
        let link = j["link"].as_str().unwrap();
        let l = m.json(&["links", pin]);
        has("links", &l, "links limit");
        has("links", &l["links"][0], "id short path follows version created ends last_used label");
        has("history", &m.json(&["history", pin])[0], "n version created title available");
        has("verify", &m.json(&["verify", link]), "source pin signer version n latest content checked history");
        has("wait", &m.json(&["wait", link, "--after", "1"]), "changed pin n latest version created kind path");
        has("pins", &m.json(&["pins"])[0], "pin kind n size updated name favorite");
        has("unshare", &m.json(&["unshare", pin, link]), "revoked");
    }
    let pin = m.ok(&["publish", &file]);
    has("get", &m.json(&["get", &pin]), "pin n latest version content signer title mime lang created permalink text");
    let pin = m.ok(&["publish", dir.to_str().unwrap()]);
    has("get", &m.json(&["get", &pin])[0], "name kind size cid");
    has("get", &m.json(&["get", &format!("{pin}/files/a.md")]), "path kind size text");
}
