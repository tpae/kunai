//! An instance that asks for proof of work (KUNAI_WORK_BITS): `kunai` and the
//! git helper do it without being told to.

mod common;
use common::{Machine, start_with, write};
use std::process::Command;

#[test]
fn files_folders_versions_and_pushes_go_through() {
    let s = start_with(|c| c.work_bits = 12);
    let m = Machine::new(&s);
    let file = m.file("a.txt", "one\n");
    let link = m.ok(&["publish", &file]);
    let link = link.lines().last().unwrap();
    m.file("a.txt", "two\n");
    m.ok(&["update", link, &file]);
    assert_eq!(m.ok(&["get", link]), "two");
    // Enough for several streams at once.
    let dir = m.dir.path().join("folder");
    for n in 0..12u32 {
        let noise: String = (0..150_000u32).map(|i| char::from(33 + (i.wrapping_mul(2_654_435_761).wrapping_add(n * 7919) >> 25) as u8 % 90)).collect();
        write(&dir, &[(&format!("{n}.txt"), &noise.repeat(8))]);
    }
    m.ok(&["publish", dir.to_str().unwrap()]);
    let git = |args: &[&str]| {
        let path = format!("{}:{}", std::path::Path::new(env!("CARGO_BIN_EXE_kunai")).parent().unwrap().display(), std::env::var("PATH").unwrap());
        let o = Command::new("git")
            .current_dir(&dir)
            .args(["-c", "user.name=a", "-c", "user.email=a@b.c"])
            .args(args)
            .env("PATH", path)
            .env("KUNAI_CONFIG_DIR", m.dir.path().join("cfg"))
            .env("KUNAI_INSTANCE", &s.base)
            .env("NO_PROXY", "127.0.0.1")
            .env_remove("KUNAI_SEED")
            .env("KUNAI_CALENDARS", "off")
            .output()
            .unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "one"]);
    let new = m.ok(&["new"]);
    git(&["push", "-q", new.lines().last().unwrap(), "main"]);
    // With an account from the start.
    m.ok(&["publish", "--account", &file]);
}

#[test]
fn more_work_than_is_reasonable_is_not_done() {
    // An instance that wants a client to burn an hour.
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        for c in l.incoming() {
            let mut c = c.unwrap();
            let mut b = [0u8; 65536];
            let n = c.read(&mut b).unwrap_or(0);
            let (code, body) = if b[..n].starts_with(b"POST") {
                ("428 Precondition Required", r#"{"error":"work_required","work":{"challenge":"k.1.60.x","bits":60}}"#)
            } else {
                ("404 Not Found", "{}")
            };
            let _ = write!(c, "HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    let m = Machine { dir: tempfile::tempdir().unwrap(), base };
    let file = m.file("a.txt", "one\n");
    let e = m.err(&["publish", &file]);
    assert!(e.contains("60 bits") && e.contains("26"), "{e}");
}
