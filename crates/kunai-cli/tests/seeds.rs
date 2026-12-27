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
