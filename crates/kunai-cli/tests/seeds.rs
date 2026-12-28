//! Agent seeds: a key of its own for each agent, derived from the owner's, which
//! the owner can always derive again, and an instance that is not told.

mod common;
#[path = "common/watch.rs"]
mod watch;

use common::Machine;
use kunai_core::account;
use kunai_core::keys::Seed;
use serde_json::Value;
use watch::{apart, has, set};

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_else(|| panic!("{v} is no text"))
}

fn seed(m: &Machine) -> Seed {
    Seed::from_text(&m.ok(&["key", "export"])).unwrap()
}

fn id(address: &str) -> String {
    address.rsplit('/').next().unwrap().to_string()
}

#[test]
fn an_agent_has_a_key_of_its_own_and_its_owner_opens_its_pins() {
    let set = set();
    let owner = Machine::new(&set.srv);
    let (one, two) = (owner.file("one", "1\n"), owner.file("two", "2\n"));
    let first = id(&owner.ok(&["publish", &one]));
    // Linked to the owner's account, so that its key is on the instance too.
    owner.ok(&["publish", "--account", &two]);

    // The key goes to a file for its owner alone, and to no screen.
    let agent = Machine::new(&set.srv);
    let file = agent.dir.path().join("cfg/seed");
    let path = file.to_str().unwrap();
    let o = owner.run(&["key", "agent", "reviewer", path]);
    assert!(o.ok, "{}", o.err);
    let theirs = std::fs::read_to_string(&file).unwrap().trim().to_string();
    assert!(!o.out.contains(&theirs) && !o.err.contains(&theirs), "printed");
    assert!(o.err.contains("cannot be taken back") && o.err.contains("re-key") && o.err.contains("KUNAI_CONFIG_DIR"), "{}", o.err);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
    assert_eq!(Seed::from_text(&theirs).unwrap().as_bytes(), seed(&owner).agent("reviewer").unwrap().as_bytes());

    // It never writes over a file, and never prints by itself.
    assert!(owner.err(&["key", "agent", "reviewer", path]).contains("exists"));
    assert!(owner.err(&["key", "agent", "other", "--print", path]).contains("--print"));
    assert!(owner.err(&["key", "agent", "Bad Name", owner.dir.path().join("x").to_str().unwrap()]).contains("lowercase"));
    assert!(!owner.dir.path().join("x").exists());
    assert_eq!(owner.ok(&["key", "agent", "reviewer", "--print"]), theirs);
    assert_eq!(owner.ok(&["key", "agent"]), "reviewer");
    let l = owner.json(&["key", "agent"]);
    assert_eq!(s(&l[0]["agent"]), "reviewer", "{l}");

    // The agent works as anybody does, with a list of its own.
    let theirs_first = id(&agent.ok(&["publish", &one]));
    let theirs_second = id(&agent.ok(&["publish", "--account", "--title", "second", &two]));
    agent.ok(&["update", &theirs_first, &two]);
    assert_eq!(agent.json(&["pins"]).as_array().unwrap().len(), 2);
    assert!(!agent.run(&["get", &first]).ok, "it does not open its owner's");

    // The owner lists and opens them, and not among their own.
    let own = owner.json(&["pins"]);
    assert!(own.as_array().unwrap().len() == 2 && !own.to_string().contains(&theirs_first), "{own}");
    let l = owner.json(&["pins", "--agent", "reviewer"]);
    let mut pins: Vec<&str> = l.as_array().unwrap().iter().map(|p| s(&p["pin"])).collect();
    pins.sort_unstable();
    let mut want = vec![theirs_first.as_str(), &theirs_second];
    want.sort_unstable();
    assert_eq!(pins, want);
    assert_eq!(owner.ok(&["--agent", "reviewer", "get", &theirs_second]), "2");
    assert!(!owner.run(&["get", &theirs_second]).ok, "only when the agent is named");
    owner.ok(&["--agent", "reviewer", "rekey", &theirs_second]);
    // Pins that the owner makes for it follow on its own, without a gap.
    owner.ok(&["--agent", "reviewer", "publish", "--title", "third", &one]);
    assert_eq!(agent.json(&["pins"]).as_array().unwrap().len(), 3);
    let theirs_key = Seed::from_text(&theirs).unwrap();
    let third = theirs_key.pin_key(2).pin_id().to_string();
    assert!(agent.json(&["pins"]).to_string().contains(&third));

    // A name nobody gave is a mistake, not an agent without pins.
    let e = owner.err(&["pins", "--agent", "reviwer"]);
    assert!(e.contains("no agent named reviwer") && e.contains("reviewer"), "{e}");
    assert!(!owner.run(&["--agent", "reviwer", "publish", &one]).ok);

    // Nothing says that the two belong together, the name least of all.
    let mine = seed(&owner);
    let accounts = [&mine, &theirs_key].map(|k| k.pin_key(account::FIRST).pin_id().to_string());
    let keys = [&mine, &theirs_key].map(|k| k.profile_key().pin_id().to_string());
    for a in [&first, &accounts[0], &keys[0]] {
        for b in [&theirs_first, &accounts[1], &keys[1]] {
            let seen = apart(&set, (a, &[]), (b, &[]));
            assert!(seen.0 > 0 && seen.1 > 0, "both are there at all: {seen:?}");
        }
    }
    let name = b"reviewer";
    for c in set.heard.lock().unwrap().iter() {
        assert!(!has(&c.lock().unwrap(), name), "the name was sent");
    }
    for f in watch::files(std::path::Path::new(&set.data)) {
        assert!(!has(&std::fs::read(&f).unwrap(), name), "{}", f.display());
    }
    assert!(!has(&watch::logged().lock().unwrap(), name));
}

#[test]
fn another_machine_of_the_owner_finds_the_agents() {
    let set = set();
    let (a, b) = (Machine::new(&set.srv), Machine::new(&set.srv));
    a.ok(&["key", "new"]);
    let agent = Machine::new(&set.srv);
    a.ok(&["key", "agent", "ci-1", agent.dir.path().join("cfg/seed").to_str().unwrap()]);
    let f = agent.file("x.txt", "x\n");
    let pin = id(&agent.ok(&["publish", &f]));
    kunai_cli::write_secret(&b.dir.path().join("cfg/seed"), &a.ok(&["key", "export"])).unwrap();
    assert_eq!(b.ok(&["key", "agent"]), "ci-1");
    assert_eq!(s(&b.json(&["pins", "--agent", "ci-1"])[0]["pin"]), pin);
    // The names outlive a list that is made again.
    b.ok(&["pins", "--rebuild"]);
    assert_eq!(b.ok(&["key", "agent"]), "ci-1");
    // An agent may have agents, whom it can tell nobody else of.
    let c = Machine::new(&set.srv);
    agent.ok(&["key", "agent", "helper", c.dir.path().join("cfg/seed").to_str().unwrap()]);
    assert_eq!(a.ok(&["key", "agent"]), "ci-1");
    assert_eq!(a.ok(&["--agent", "ci-1", "key", "agent"]), "helper");
}

const GOES: &str = "This pin will not be kept";
const STAYS: &str = "This pin will be kept";

/// The one line that says whether what was published is kept.
#[track_caller]
fn said<'a>(err: &'a str, what: &str) -> &'a str {
    let all: Vec<&str> = err.lines().filter(|l| l.contains(GOES) || l.contains(STAYS)).collect();
    assert!(all.len() == 1 && all[0].contains(what), "one line, with {what:?}: {err}");
    all[0]
}

/// A machine that holds the seed of the owner's agent `name`.
fn machine_of(set: &watch::Set, owner: &Machine, name: &str) -> Machine {
    let m = Machine::new(&set.srv);
    owner.ok(&["key", "agent", name, m.dir.path().join("cfg/seed").to_str().unwrap()]);
    m
}

#[test]
fn what_a_first_publish_does_with_the_pin() {
    let set = set();
    let publish = |m: &Machine, more: &[&str]| -> (Value, String) {
        let f = m.file("a.txt", "a\n");
        let o = m.run(&[&["--json", "publish"], more, &[&f]].concat());
        assert!(o.ok, "{}", o.err);
        (serde_json::from_str(&o.out).unwrap(), o.err)
    };
    // A key that this machine made itself: the pin goes, unless --account.
    let (v, err) = publish(&Machine::new(&set.srv), &[]);
    let days = (v["removed_after"].as_u64().expect("a day") - kunai_cli::now()) / 86_400;
    assert!((89..=90).contains(&days), "{days}");
    let keep = format!("To keep it: kunai claim {}", s(&v["address"]));
    assert!(said(&err, GOES).contains(&keep), "{err}");
    let (v, err) = publish(&Machine::new(&set.srv), &["--account"]);
    assert_eq!(v["removed_after"], Value::Null);
    said(&err, "linked to the account of this key");

    // The key of somebody's agent: the pin is kept, unless it is not to be.
    let owner = Machine::new(&set.srv);
    owner.ok(&["key", "new"]);
    let agent = machine_of(&set, &owner, "bot");
    let (first, err) = publish(&agent, &[]);
    assert_eq!(first["removed_after"], Value::Null);
    said(&err, "linked to the account of this key");
    let (second, err) = publish(&agent, &["--account=false"]);
    assert!(second["removed_after"].is_u64());
    said(&err, GOES);
    // Its owner sees both, linked or not.
    let l = owner.json(&["pins", "--agent", "bot"]).to_string();
    assert!(l.contains(s(&first["pin"])) && l.contains(s(&second["pin"])), "{l}");
    // The owner who publishes for the agent does as the agent does.
    let f = owner.file("b.txt", "b\n");
    assert_eq!(owner.json(&["--agent", "bot", "publish", &f])["removed_after"], Value::Null);
    assert!(owner.json(&["publish", &f])["removed_after"].is_u64(), "their own key is theirs");
}

#[test]
fn whatever_an_agent_makes_a_pin_with_is_kept_and_says_so() {
    let set = set();
    let owner = Machine::new(&set.srv);
    owner.ok(&["key", "new"]);
    let agent = machine_of(&set, &owner, "bot");
    let dir = agent.dir.path().join("work");
    common::write(&dir, &[("a.md", "# a\n"), ("b.md", "# b\n")]);

    let o = agent.run(&["publish", dir.to_str().unwrap()]);
    said(&o.err, STAYS);
    let folder = id(&o.out);
    let o = agent.run(&["update", &folder, dir.to_str().unwrap()]);
    said(&o.err, STAYS);
    let text = agent.ok(&["publish", dir.join("a.md").to_str().unwrap()]);
    let o = agent.run(&["update", &text, dir.join("b.md").to_str().unwrap()]);
    said(&o.err, STAYS);

    // From the variable too, which is where a CI job has it.
    let key = std::fs::read_to_string(agent.dir.path().join("cfg/seed")).unwrap();
    let mut c = Machine::new(&set.srv).command(&["publish", dir.join("a.md").to_str().unwrap()]);
    let o = c.env("KUNAI_SEED", key.trim()).output().unwrap();
    said(&String::from_utf8_lossy(&o.stderr), STAYS);

    // A fork, of a text and of a repository, and a first push.
    let link = owner.ok(&["publish", "--share", "1d", dir.join("a.md").to_str().unwrap()]);
    assert!(link.contains("/s/"));
    let pin = s(&owner.json(&["pins"])[0]["pin"]).to_string();
    let link = owner.ok(&["share", &pin, "--allow-fork"]);
    let o = agent.run_with(&["fork"], Some(&link), "");
    said(&o.err, STAYS);
    let o = agent.run_with(&["fork", "--account=false"], Some(&link), "");
    said(&o.err, GOES);

    let git = |args: &[&str]| {
        let mut c = std::process::Command::new("git");
        c.current_dir(&dir).args(["-c", "user.name=a", "-c", "user.email=a@example.com"]).args(args);
        agent.surroundings(&mut c);
        let bin = std::path::Path::new(env!("CARGO_BIN_EXE_kunai")).parent().unwrap().to_path_buf();
        let path = std::env::var_os("PATH").unwrap();
        c.env("PATH", std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&path))).unwrap());
        let o = c.output().unwrap();
        assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stderr).into_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "one"]);
    let remote = agent.ok(&["new"]);
    // A dry run links nothing.
    let count = || -> u64 {
        let db = rusqlite::Connection::open(std::path::Path::new(&set.data).join("kunai.db")).unwrap();
        db.query_row("SELECT count(*) FROM claims WHERE pin != account", [], |r| r.get(0)).unwrap()
    };
    let before = count();
    git(&["push", "-n", &remote, "main"]);
    assert_eq!(count(), before);
    said(&git(&["push", &remote, "main"]), STAYS);
    assert_eq!(count(), before + 1);
    git(&["commit", "-q", "--allow-empty", "-m", "two"]);
    said(&git(&["push", &remote, "main"]), STAYS);
    let repo = remote.rsplit('/').next().unwrap();
    let link = agent.ok(&["share", repo, "--allow-fork"]);
    let o = agent.run_with(&["fork"], Some(&link), "");
    said(&o.err, STAYS);
    let o = agent.run_with(&["--json", "fork", "--account=false"], Some(&link), "");
    said(&o.err, GOES);
    let v: Value = serde_json::from_str(&o.out).unwrap();
    assert!(v["removed_after"].is_u64(), "a fork that git made says so too: {v}");
}
