//! The recovery phrase in the CLI: offered with a new key, checked, and good
//! for the same key on another machine.
#![expect(clippy::unwrap_used, reason = "a test fails by it")]

mod common;
use common::{Machine, start};
use kunai_core::keys::Seed;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};

fn kunai(m: &Machine, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_kunai"));
    c.args(args)
        .env("KUNAI_CONFIG_DIR", m.dir.path().join("cfg"))
        .env_remove("KUNAI_SEED")
        .env("KUNAI_CALENDARS", "off")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}

/// Run with this on stdin: whether it worked, stdout, stderr.
fn with(m: &Machine, args: &[&str], input: &str) -> (bool, String, String) {
    let mut c = kunai(m, args).spawn().unwrap();
    let _ = c.stdin.take().unwrap().write_all(input.as_bytes());
    let o = c.wait_with_output().unwrap();
    (o.status.success(), String::from_utf8(o.stdout).unwrap(), String::from_utf8(o.stderr).unwrap())
}

/// Answer the questions of `kunai key new --phrase` like somebody who wrote
/// the words down, or with `wrong` first. Returns the phrase, and the rest.
fn write_down(m: &Machine, args: &[&str], wrong: usize) -> (String, bool, String) {
    let mut c = kunai(m, args).spawn().unwrap();
    let mut to = c.stdin.take().unwrap();
    let mut from = BufReader::new(c.stderr.take().unwrap());
    let mut words = vec![String::new(); 24];
    let (mut all, mut line, mut missed) = (String::new(), Vec::new(), 0);
    loop {
        // A question has no newline after it.
        let mut b = [0];
        if from.read(&mut b).unwrap() == 0 {
            break;
        }
        line.push(b[0]);
        let text = String::from_utf8_lossy(&line).to_string();
        if b[0] == b'\n' {
            for part in text.split("  ").map(str::trim).filter(|p| !p.is_empty()) {
                if let Some((n, w)) = part.split_once(". ")
                    && let Ok(n @ 1..=24) = n.parse::<usize>()
                {
                    words[n - 1] = w.to_string();
                }
            }
        } else if text.ends_with("press Enter: ") {
            to.write_all(b"\n").unwrap();
        } else if let Some(n) = text.strip_prefix("Word ").and_then(|t| t.strip_suffix(": ")) {
            let n: usize = n.parse().unwrap();
            let say = if missed < wrong {
                missed += 1;
                "zebra"
            } else {
                &words[n - 1]
            };
            writeln!(to, "{say}").unwrap();
        } else {
            continue;
        }
        all += &text;
        line.clear();
    }
    drop(to);
    let mut out = String::new();
    BufReader::new(c.stdout.take().unwrap()).read_line(&mut out).unwrap();
    (words.join(" "), c.wait().unwrap().success(), format!("{out}{all}"))
}

#[test]
fn a_new_key_comes_with_a_phrase_that_brings_it_back() {
    let s = start();
    let m = Machine::new(&s);
    let (phrase, ok, said) = write_down(&m, &["key", "new", "--phrase"], 1);
    assert!(ok, "{said}");
    assert!(said.contains("not a second password") && said.contains("that is not word"), "{said}");
    assert!(said.contains("your phrase is right"), "{said}");
    let seed = m.ok(&["key", "export"]);
    assert_eq!(Seed::from_phrase(&phrase).unwrap().to_text(), seed.trim(), "the same seed, not another secret");
    let pin = m.ok(&["publish", &m.file("a.txt", "one\n")]);

    // Another machine, with nothing but the paper.
    let n = Machine::new(&s);
    let (ok, out, err) = with(&n, &["key", "restore"], &format!("{}\n", phrase.to_uppercase()));
    assert!(ok && out.trim().ends_with("seed"), "{out}{err}");
    assert_eq!(n.ok(&["key", "export"]), seed);
    assert_eq!(n.ok(&["get", &pin]), "one");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(n.dir.path().join("cfg/seed")).unwrap().permissions().mode() & 0o777, 0o600);
    }
    // Again, with the same words over several lines: nothing to do.
    let lines = phrase.replace(' ', "\n");
    assert!(with(&n, &["key", "restore"], &lines).0);
    // For a key that is there already, the phrase can be had later.
    let (again, ok, _) = write_down(&m, &["key", "phrase"], 0);
    assert!(ok);
    assert_eq!(again, phrase);
}

#[test]
fn a_phrase_never_replaces_a_key_and_says_what_is_wrong() {
    let s = start();
    let m = Machine::new(&s);
    let (ok, _, err) = with(&m, &["key", "new"], "");
    assert!(ok && err.contains("kunai key phrase"), "without a terminal it asks nothing and says how: {err}");
    let seed = m.ok(&["key", "export"]);
    let other = Seed::from_bytes([7; 32]).to_phrase();
    let (ok, _, err) = with(&m, &["key", "restore"], &other);
    assert!(!ok && err.contains("holds another key"), "{err}");
    assert_eq!(m.ok(&["key", "export"]), seed);

    let n = Machine::new(&s);
    let mut words: Vec<&str> = other.split(' ').collect();
    words[4] = "aple";
    let (ok, _, err) = with(&n, &["key", "restore"], &words.join(" "));
    assert!(!ok && err.contains("word 5 (\"aple\")"), "{err}");
    assert!(!with(&n, &["key", "restore"], &words[..20].join(" ")).0);
    assert!(!n.dir.path().join("cfg/seed").exists());
    // Whoever gives up is told that nothing is on paper; the key stays.
    let (_, ok, said) = write_down(&n, &["key", "new", "--phrase"], 99);
    assert!(!ok && said.contains("nothing to go by"), "{said}");
    assert!(n.dir.path().join("cfg/seed").exists());
    // A phrase goes in through stdin, where no list of processes shows it.
    assert!(!with(&n, &["key", "restore", "abandon"], "").0);
}
