//! What `kunai` says while an instance holds it back, and when it gives up.

use std::io::{Read, Write};
use std::process::Command;
use std::time::{Duration, Instant};

/// An instance that answers every request with 429, or only the first
/// `refusals` of them and then with 404.
fn busy(refusals: usize, after: u32) -> String {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for (i, c) in l.incoming().enumerate() {
            let mut c = c.unwrap();
            let _ = c.read(&mut [0u8; 65536]);
            let body = r#"{"error":"rate_limited","message":"too many writes, slow down"}"#;
            let head = if i < refusals { format!("429 Too Many Requests\r\nRetry-After: {after}") } else { "404 Not Found".into() };
            let _ = write!(c, "HTTP/1.1 {head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    base
}

fn kunai(base: &str, wait: &str) -> (bool, String, Duration) {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("a.txt"), "one\n").unwrap();
    let t = Instant::now();
    let o = Command::new(env!("CARGO_BIN_EXE_kunai"))
        .args(["publish", "a.txt"])
        .current_dir(home.path())
        .env("KUNAI_INSTANCE", base)
        .env("KUNAI_CONFIG_DIR", home.path().join("cfg"))
        .env("KUNAI_WAIT", wait)
        .env_remove("KUNAI_SEED")
        .env("KUNAI_CALENDARS", "off")
        .output()
        .unwrap();
    (o.status.success(), String::from_utf8_lossy(&o.stderr).into(), t.elapsed())
}

/// Every wait is announced with its length, also a short one, and with how
/// long the command goes on waiting at most.
#[test]
fn a_wait_is_announced_with_its_length() {
    let (_, said, took) = kunai(&busy(1, 2), "60");
    assert!(took >= Duration::from_secs(2), "{took:?}");
    let line = said.lines().find(|l| l.contains("waiting")).unwrap_or_else(|| panic!("no word of the wait: {said}"));
    assert!(line.contains("waiting 2 s") && line.contains("too many writes") && line.contains("60 s"), "{line}");
}

/// An instance that goes on refusing is given up on, with an error that
/// says so, after the time that was allowed and no more.
#[test]
fn waiting_ends_with_a_clear_error() {
    let (ok, said, took) = kunai(&busy(usize::MAX, 1), "4");
    assert!(!ok && took < Duration::from_secs(8), "{took:?}: {said}");
    let e = said.lines().find(|l| l.contains("gave up")).unwrap_or_else(|| panic!("no word of giving up: {said}"));
    assert!(e.contains("too many writes") && e.contains("KUNAI_WAIT") && e.contains("4 s"), "{e}");
    // A wait that is too long from the start is not begun.
    let (ok, said, took) = kunai(&busy(usize::MAX, 3600), "30");
    assert!(!ok && took < Duration::from_secs(3), "{took:?}");
    assert!(said.contains("3600 s") && said.contains("30 s") && said.contains("gave up"), "{said}");
}
