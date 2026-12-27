//! The whole loop of two agents, each a process of its own, and one instance:
//! one publishes and hands over a link, the other reads it with plain HTTP and
//! waits, sees every revision in order, and is told when the link is revoked.
//! With KUNAI_TEST_S3 set (scripts/minio.sh) the blocks are in that store.

mod common;

use common::{Machine, start};
use std::io::BufRead;
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn now_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()
}

/// The reader: it has the link and an HTTP client, and nothing of kunai. It
/// is this test program again, run by the test below.
#[test]
#[ignore = "the reader's process, which the_whole_loop starts"]
fn reader() {
    let Ok(link) = std::env::var("LOOP_LINK") else { return };
    let http = reqwest::blocking::Client::builder().no_proxy().timeout(Duration::from_secs(90)).build().unwrap();
    let mut url = link.clone();
    loop {
        let r = http.get(&url).send().unwrap();
        let (status, at) = (r.status().as_u16(), now_ms());
        let number = r.headers().get("kunai-number").map(|v| v.to_str().unwrap().split(';').next().unwrap().to_string());
        println!("READER {status} {} {at} {:?}", number.as_deref().unwrap_or("-"), r.text().unwrap());
        match number {
            Some(n) if status == 200 || status == 204 => url = format!("{link}/after/{n}"),
            _ => return,
        }
    }
}

#[test]
fn the_whole_loop() {
    let s = start();
    let writer = Machine::new(&s);
    let first = writer.json(&["publish", &writer.file("context.md", "revision 1\n"), "--share", "1h"]);
    let (pin, link) = (first["pin"].as_str().unwrap(), first["share"]["link"].as_str().unwrap());

    let mut reader = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "reader", "--ignored", "--nocapture"])
        .env("LOOP_LINK", link)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let out = std::io::BufReader::new(reader.stdout.take().unwrap());
    std::thread::spawn(move || {
        for l in out.lines().map_while(Result::ok) {
            // The first may follow the test runner's own words on one line.
            if let Some((_, l)) = l.split_once("READER ") {
                let mut f = l.splitn(4, ' ').map(String::from);
                let mut f = || f.next().unwrap();
                let _ = tx.send((f(), f(), f().parse::<u128>().unwrap(), f()));
            }
        }
    });
    let next = || rx.recv_timeout(Duration::from_secs(20)).expect("the reader says nothing");
    let (status, number, _, text) = next();
    assert_eq!((&status[..], &number[..], &text[..]), ("200", "1", r#""revision 1\n""#));

    // Let it get to its wait, then three revisions with nothing between them.
    std::thread::sleep(Duration::from_millis(500));
    let mut published = vec![];
    for n in 2..=4 {
        writer.ok(&["update", pin, &writer.file("context.md", &format!("revision {n}\n"))]);
        published.push(now_ms());
    }
    for (n, done) in (2..=4).zip(published) {
        let (status, number, at, text) = next();
        assert_eq!((status, number, text), ("200".into(), n.to_string(), format!("\"revision {n}\\n\"")), "every one, in order");
        assert!(at < done + 1000, "revision {n} came {} ms after it was published", at - done);
        println!("revision {n}: read {} ms after `kunai update` ended", at as i128 - done as i128);
    }

    std::thread::sleep(Duration::from_millis(500));
    writer.ok(&["unshare", pin, link]);
    let done = now_ms();
    let (status, _, at, text) = next();
    assert_eq!(status, "404", "{text}");
    assert!(text.starts_with("\"link: this link does not work"), "{text}");
    assert!(at < done + 1000, "the wait ended {} ms after the link did", at - done);
    println!("revoked: told {} ms after `kunai unshare` ended", at as i128 - done as i128);
    assert!(reader.wait().unwrap().success());
}
