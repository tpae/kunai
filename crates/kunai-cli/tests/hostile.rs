//! What a stranger's link or a hostile instance can do to who reads it.

mod common;

use common::{Machine, start};
use std::io::{Read, Write};
use std::process::Command;
use std::time::{Duration, Instant};

const ESC: char = '\u{1b}';

/// A name or a title may hold what a terminal obeys: it is shown, not sent.
#[test]
fn names_do_not_reach_the_terminal_as_commands() {
    let s = start();
    let (owner, reader) = (Machine::new(&s), Machine::new(&s));
    let d = tempfile::tempdir().unwrap();
    let name = format!("a{ESC}]0;x\u{7}b\nc\u{202e}.txt");
    std::fs::write(d.path().join(&name), "one\n").unwrap();
    std::fs::write(d.path().join("plain é.txt"), "one\n").unwrap();
    let title = format!("t{ESC}[2Jitle");
    let dir = d.path().to_str().unwrap();
    let p = owner.run(&["publish", dir, "--title", &title]);
    assert!(p.ok, "{}", p.err);
    std::fs::write(d.path().join(&name), "two\n").unwrap();
    assert!(owner.run(&["update", p.out.trim(), dir]).ok);
    let link = owner.run(&["share", p.out.trim(), "--expires", "1d"]);
    assert!(link.ok, "{}", link.err);
    let link = link.out.trim();
    let missing = format!("{link}/files/{}", "no%1B%5B2J");
    for args in [vec!["get", link], vec!["history", link], vec!["diff", link], vec!["diff", link, "--name-only"], vec!["verify", link], vec!["get", &missing]] {
        let o = reader.run(&args);
        for text in [&o.out, &o.err] {
            assert!(!text.contains([ESC, '\u{7}', '\u{202e}']), "{args:?}: {text:?}");
        }
    }
    let list = reader.run(&["get", link]).out;
    assert!(list.contains("plain é.txt") && list.contains("\\x1b]0;x\\x07b\\nc\\u{202e}.txt"), "{list}");
    assert_eq!(list.lines().count(), 2);
    // Programs get the name as it is.
    assert!(reader.run(&["--json", "get", link]).out.contains("\\u001b]0;x"));
    assert!(!owner.run(&["pins"]).out.contains(ESC));
}

/// An instance that answers everything with `head` and then `body`, for ever
/// if `endless`.
fn instance(head: &'static str, body: &'static [u8], endless: bool) -> String {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for c in l.incoming() {
            let mut c = c.unwrap();
            std::thread::spawn(move || {
                let _ = c.read(&mut [0u8; 65536]);
                let length = if endless { String::new() } else { format!("Content-Length: {}\r\n", body.len()) };
                let _ = write!(c, "HTTP/1.1 {head}\r\n{length}Connection: close\r\n\r\n");
                let _ = c.write_all(body);
                while endless && c.write_all(&[b' '; 65536]).is_ok() {}
            });
        }
    });
    base
}

/// `kunai` or the git helper against that instance, as (error text, time).
fn ask(git: bool, base: &str) -> (String, Duration) {
    let home = tempfile::tempdir().unwrap();
    let pin = kunai_core::keys::Seed::from_bytes([1; 32]).pin_key(0).pin_id();
    let mut c = if git {
        let mut c = Command::new(env!("CARGO_BIN_EXE_git-remote-kunai"));
        c.args(["origin", &format!("{base}/{pin}")]);
        c
    } else {
        let mut c = Command::new(env!("CARGO_BIN_EXE_kunai"));
        c.args(["--instance", base, "get", &format!("{base}/p/{pin}")]);
        c
    };
    c.env("KUNAI_CONFIG_DIR", home.path()).env("KUNAI_SEED", kunai_core::keys::Seed::from_bytes([1; 32]).to_text()).env("NO_PROXY", "127.0.0.1");
    c.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped());
    let at = Instant::now();
    let mut c = c.spawn().unwrap();
    c.stdin.take().unwrap().write_all(b"list\n").unwrap();
    while c.try_wait().unwrap().is_none() {
        if at.elapsed() > Duration::from_secs(10) {
            let _ = c.kill();
            let _ = c.wait();
            return ("it goes on without end".into(), at.elapsed());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut text = String::new();
    c.stderr.take().unwrap().read_to_string(&mut text).unwrap();
    (text, at.elapsed())
}

#[test]
fn an_answer_without_end_is_cut_off() {
    for (what, base) in [("a record", instance("200 OK", b"x", true)), ("an error", instance("400 Bad Request", b"{", true))] {
        for git in [false, true] {
            let (e, _) = ask(git, &base);
            assert!(!e.contains("without end") && !e.is_empty(), "{what}, git {git}: {e}");
        }
    }
}

#[test]
fn an_instances_words_are_not_commands_either() {
    let base = instance("400 Bad Request", b"{\"error\":\"x\",\"message\":\"no \\u001b[2J\"}", false);
    let o = Command::new(env!("CARGO_BIN_EXE_kunai"))
        .args(["--instance", &base, "account"])
        .env("KUNAI_SEED", kunai_core::keys::Seed::from_bytes([1; 32]).to_text())
        .env("KUNAI_CONFIG_DIR", tempfile::tempdir().unwrap().path())
        .env("NO_PROXY", "127.0.0.1")
        .output()
        .unwrap();
    let e = String::from_utf8_lossy(&o.stderr);
    assert!(!o.status.success() && e.contains("no \\x1b[2J") && !e.contains(ESC), "{e:?}");
}
