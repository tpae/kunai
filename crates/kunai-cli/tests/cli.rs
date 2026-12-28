//! The `kunai` command against a real kunai-server in-process: share links
//! made, listed and revoked, read on another machine, and what a folder
//! leaves out.

mod common;
use common::{Machine, start, write};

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
    // The CLI reads its clock for the end, then for the rest of the record.
    assert!((7 * 86400 - 5..=7 * 86400).contains(&left), "{left}");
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

/// The link says which pin it is of: nothing else is needed to end it.
#[test]
fn a_link_is_revoked_with_the_link_alone() {
    let s = start();
    let (m, other) = (Machine::new(&s), Machine::new(&s));
    let j = m.json(&["publish", &m.file("a.txt", "one"), "--share", "1h"]);
    let (pin, link) = (j["pin"].as_str().unwrap(), j["share"]["link"].as_str().unwrap());
    let second = m.ok(&["share", pin]);
    // Only for the one who made it.
    other.ok(&["publish", &other.file("b.txt", "b")]);
    assert!(other.err(&["unshare", link]).contains("not made with this key"));
    assert_eq!(other.ok(&["get", link]), "one");

    let r = m.json(&["unshare", link]);
    assert_eq!(r["revoked"], j["share"]["id"]);
    assert!(other.err(&["get", link]).contains("this link does not work"));
    assert_eq!(other.ok(&["get", &second]), "one", "the other one goes on");
    assert!(m.err(&["unshare", link]).contains("this link does not work"));
    // A pin alone names no link.
    assert!(m.err(&["unshare", pin]).contains("give the link itself, or the pin and the link's ID"));
    // From where nobody sees it.
    let third = m.ok(&["share", pin]);
    m.ok_with(&["unshare", "-"], None, &format!("{second}\n"));
    m.ok_with(&["unshare"], Some(&third), "");
    assert_eq!(m.json(&["links", pin])["links"].as_array().unwrap().len(), 0);
}

/// Every command that takes a link takes it from standard input and from
/// KUNAI_LINK too, and says the same.
#[test]
fn a_link_need_not_be_an_argument() {
    let s = start();
    let (m, other) = (Machine::new(&s), Machine::new(&s));
    let j = m.json(&["publish", &m.file("a.txt", "one\n"), "--share", "1h"]);
    let (pin, link) = (j["pin"].as_str().unwrap(), j["share"]["link"].as_str().unwrap());
    m.ok(&["update", pin, &m.file("a.txt", "two\n")]);
    for args in [&["get"][..], &["history"], &["diff"], &["verify"], &["wait", "--after", "1"], &["--json", "get"]] {
        let mut with = args.to_vec();
        with.push(link);
        let said = other.ok(&with);
        assert_eq!(other.ok_with(args, Some(link), ""), said, "{args:?}");
        *with.last_mut().unwrap() = "-";
        assert_eq!(other.ok_with(&with, None, &format!("  {link}\n")), said, "{args:?}");
        let e = other.err(args);
        assert!(e.contains("give a link, - to read it from standard input, or set KUNAI_LINK"), "{args:?}: {e}");
    }
    // An argument comes before the setting.
    assert_eq!(other.ok_with(&["get", link], Some("nonsense"), ""), "two");
    // What --exec runs is not told it.
    let o = other.run_with(&["wait", "--after", "1", "--timeout", "1s", "--exec", "env | grep -c KUNAI_LINK; true"], Some(link), "");
    assert_eq!(o.out, "0", "{}", o.err);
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
        (".env", "A=1\n"),
        ("sub/.env.local", "A=1\n"),
        (".env.example", "A=\n"),
        ("deploy.pem", "x\n"),
        (".DS_Store", "x\n"),
        ("node_modules/x/index.js", "x\n"),
        ("web/node_modules/y/index.js", "x\n"),
        ("target/debug/app", "x\n"),
        ("src/main.rs", "fn main() {}\n"),
        (".gitignore", "*.log\n"),
        ("a.log", "x\n"),
        (".git/config", "x\n"),
        (".github/ci.yml", "x\n"),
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
    for w in ["version 2 seals docs under new keys", "version 1 stays readable with the old key", "1 share link to it ended", "to the whole pin still opens it"]
    {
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

/// `kunai links | head -1`: a reader that has enough ends the command, which
/// says nothing about it.
#[cfg(unix)]
#[test]
fn a_reader_that_leaves_ends_the_command_quietly() {
    use std::os::unix::process::ExitStatusExt;
    let dir = tempfile::tempdir().unwrap();
    let kunai = |args: &[&str]| {
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_kunai"));
        c.args(args).env("KUNAI_CONFIG_DIR", dir.path()).env_remove("KUNAI_SEED").env("KUNAI_CALENDARS", "off");
        c
    };
    assert!(kunai(&["key", "init"]).output().unwrap().status.success());
    let (gone, out) = std::io::pipe().unwrap();
    drop(gone);
    let o = kunai(&["key", "export"]).stdout(out).stderr(std::process::Stdio::piped()).spawn().unwrap().wait_with_output().unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stderr), "");
    assert_eq!(o.status.signal(), Some(libc::SIGPIPE));
}

/// New content is compressed unless the owner turns that off for the pin.
/// The switch changes what is made from then on: nothing that is stored, and
/// no block of a file that did not change.
#[test]
fn compression_is_a_switch_of_each_pin() {
    let s = start();
    let m = Machine::new(&s);
    let text = |w: &str| (0..4_000).map(|i| format!("{w} line {i}\n")).collect::<String>();
    let dir = m.dir.path().join("d");
    write(&dir, &[("a.txt", &text("first")), ("sub/b.txt", &text("second"))]);
    let d = dir.to_str().unwrap();
    // Bytes that a pin's blocks take on the instance.
    m.ok(&["key", "new"]);
    let seed = kunai_core::keys::Seed::from_text(&m.ok(&["key", "export"])).unwrap();
    let inst = kunai_cli::Instance::new(&s.base);
    let stored = |pin: &str| {
        let id = kunai_core::pinid::PinId::parse(pin.rsplit('/').next().unwrap()).unwrap();
        let index = kunai_cli::index_of(&seed, &id).unwrap();
        inst.usage(&seed, Some(index)).unwrap()["usage"]["bytes"].as_u64().unwrap()
    };
    let small = m.ok(&["publish", d]);
    let plain = m.ok(&["publish", "--no-compress", d]);
    assert!(stored(&small) * 3 < stored(&plain), "{} and {}", stored(&small), stored(&plain));
    assert_eq!((m.ok(&["compression", &small]), m.ok(&["compression", &plain])), ("on".into(), "off".into()));
    let f = m.file("one.txt", &text("alone"));
    let one = m.ok(&["publish", "--no-compress", &f]);
    assert!(stored(&one) > text("alone").len() as u64);
    // It stays off for the next version.
    std::fs::write(&f, text("again")).unwrap();
    let was = stored(&one);
    m.ok(&["update", &one, &f]);
    assert!(stored(&one) > was + text("again").len() as u64);

    // Off, for a pin that was compressed: one file changes and grows to its
    // size, the other keeps its block, and all of it is read as before.
    assert_eq!(m.ok(&["compression", &small, "off"]), "off");
    let was = stored(&small);
    std::fs::write(dir.join("a.txt"), text("third")).unwrap();
    m.ok(&["update", &small, d]);
    let grown = stored(&small) - was;
    let (n, rest) = (text("third").len() as u64, 6_000);
    assert!((n..n + rest).contains(&grown), "{grown} for a file of {n}");
    assert_eq!(m.ok(&["get", &format!("{small}/files/sub/b.txt")]), text("second").trim_end());
    m.ok(&["rekey", &small]);
    assert_eq!(m.ok(&["compression", &small]), "off");
    assert_eq!(m.ok(&["get", &format!("{small}/files/a.txt")]), text("third").trim_end());
    assert_eq!(m.ok(&["compression", &small, "on"]), "on");
    let was = stored(&small);
    std::fs::write(dir.join("a.txt"), text("fourth")).unwrap();
    m.ok(&["update", &small, d]);
    assert!(stored(&small) - was < n / 3);
}

/// A link is of use once whoever asked for it has it, and an agent's reader does
/// not see what a command printed: the last thing said is to pass it on.
#[test]
fn a_new_link_is_to_be_passed_on_at_once() {
    let s = start();
    let m = Machine::new(&s);
    let f = m.file("a.txt", "one\n");
    let last = |args: &[&str]| {
        let o = m.run(args);
        assert!(o.ok, "{}", o.err);
        let l = o.err.lines().last().unwrap().to_string();
        assert!(l.starts_with("Pass the link on now") && l.contains("does not see what this command printed"), "{}", o.err);
        assert!(!holds(&o.err), "{}", o.err);
        o.out
    };
    last(&["publish", &f, "--share", "1h"]);
    let v: serde_json::Value = serde_json::from_str(&last(&["--json", "publish", &f, "--share", "1h"])).unwrap();
    let pin = v["pin"].as_str().unwrap();
    let link = last(&["share", pin, "--allow-fork"]);
    let o = m.run_with(&["fork", "--share", "1h"], Some(&link), "");
    assert!(o.err.lines().last().unwrap().starts_with("Pass the link on now"), "{}", o.err);
    assert!(!m.run(&["publish", &f]).err.contains("Pass the link on"));
}

fn holds(text: &str) -> bool {
    kunai_cli::given::holds_share_link(text)
}

/// A link among the arguments works, and the command says once what is better.
#[test]
fn a_link_as_an_argument_works_and_says_how_to_avoid_it() {
    let s = start();
    let m = Machine::new(&s);
    let f = m.file("a.txt", "one\n");
    let pin = m.ok(&["publish", &f]);
    let link = || m.ok(&["share", &pin, "--allow-fork"]);
    let (a, b) = (link(), link());
    let other = Machine::new(&s);
    const SAID: &str = "every user of this machine";
    for args in [
        &["get", &a][..],
        &["wait", &a, "--after", "0"],
        &["verify", &a],
        &["history", &a],
        &["compare", &a, &b],
        &["fork", &a],
        &["publish", &f, "--source", &a, "--source", &b],
    ] {
        let o = other.run(args);
        assert!(o.err.matches(SAID).count() == 1 && o.err.contains("KUNAI_LINK") && o.err.contains(" - < "), "{args:?}: {}", o.err);
        assert!(!holds(&o.err), "{args:?}: {}", o.err);
        assert!(o.ok || args[0] == "compare", "{args:?}: {}", o.err);
    }
    let quiet = [other.run_with(&["get", "-"], None, &a), other.run_with(&["get"], Some(&a), ""), m.run(&["get", &pin])];
    for o in quiet {
        assert!(o.ok && !o.err.contains(SAID), "{}", o.err);
    }
    let o = m.run(&["unshare", &a]);
    assert!(o.ok && o.err.matches(SAID).count() == 1, "{}", o.err);
}

/// What this machine makes for a fork it makes when there is one to make.
#[test]
fn a_fork_that_is_not_allowed_says_who_to_ask_and_makes_no_key() {
    let s = start();
    let m = Machine::new(&s);
    let link = m.ok(&["publish", &m.file("a.txt", "one\n"), "--share", "1h"]);
    let other = Machine::new(&s);
    let o = other.run_with(&["fork"], Some(&link), "");
    assert!(!o.ok && o.err.contains("Ask who gave you the link") && o.err.contains("Do not publish a copy"), "{}", o.err);
    assert!(!o.err.contains("created a new key file") && !other.dir.path().join("cfg/seed").exists(), "{}", o.err);
}
