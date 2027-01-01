//! Small blocks in packs (docs/architecture.md, "Packs"): nobody outside can tell, what is
//! removed is gone, and a kill at any step loses nothing a client was told.

mod common;

use common::{Server, get, http, within};
use kunai_cli::repo::{FileNode, build_files, publish_tree_new, update_tree};
use kunai_core::keys::Seed;
use kunai_core::pinid::PinId;
use kunai_core::{MAX_BLOCK, cids};
use std::collections::BTreeMap;
use std::path::PathBuf;

const ON: (&str, &str) = ("KUNAI_PACKS", "on");

/// Bytes that no other `n` has and that do not compress.
fn noise(n: u32, len: usize) -> Vec<u8> {
    let mut x = n.wrapping_mul(0x9e37_79b9) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 24) as u8
        })
        .collect()
}

type Files = BTreeMap<String, FileNode>;

fn files(from: u32, n: u32) -> Files {
    (from..from + n).map(|i| (format!("d{}/f{i}", i % 7), FileNode::File { data: noise(i, 300 + i as usize * 7), exec: false })).collect()
}

fn publish(s: &Server, seed: &Seed, f: &Files) -> anyhow::Result<PinId> {
    let p = publish_tree_new(&s.inst(), seed, None, false, &|k| build_files(f, k), &|_, _, _, _| {})?;
    Ok(PinId::parse(&p.published.pin)?)
}

fn update(s: &Server, seed: &Seed, pin: &PinId, f: &Files) -> anyhow::Result<()> {
    update_tree(&s.inst(), seed, pin, None, &|k, _| build_files(f, k), &|_, _, _, _| {})?;
    Ok(())
}

fn sql<T: rusqlite::types::FromSql>(s: &Server, q: &str) -> Vec<T> {
    let c = rusqlite::Connection::open(s.data().join("kunai.db")).unwrap();
    c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    c.prepare(q).unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
}

fn held(s: &Server, pin: &PinId) -> Vec<String> {
    sql(s, &format!("SELECT cid FROM held WHERE pin = '{pin}' ORDER BY cid"))
}

fn objects(s: &Server, dir: &str) -> Vec<PathBuf> {
    std::fs::read_dir(s.data().join("store").join(dir)).map(|d| d.map(|e| e.unwrap().path()).collect()).unwrap_or_default()
}

/// A block as a stranger gets it.
fn block(s: &Server, cid: &str) -> Vec<u8> {
    let r = get(&s.url(&format!("/ipfs/{cid}?format=raw")));
    assert_eq!(r.status(), 200, "{cid}");
    let b = r.bytes().unwrap().to_vec();
    cids::check(&cids::parse(cid).unwrap(), &b).unwrap();
    b
}

fn in_store(s: &Server, what: &[u8]) -> bool {
    ["ipfs", "packs"].iter().flat_map(|d| objects(s, d)).any(|p| std::fs::read(p).is_ok_and(|b| b.windows(what.len()).any(|w| w == what)))
}

#[track_caller]
fn sound(s: &Server) {
    let o = s.output(&["fsck", "--read"]);
    assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
}

/// What the owner's `kunai get` writes is what went in.
#[track_caller]
fn reads(s: &Server, seed: &Seed, pin: &PinId, want: &Files) {
    let out = tempfile::tempdir().unwrap();
    let r = kunai_cli::Reader::owner(seed, pin, kunai_core::fetch::Which::Latest).unwrap();
    let inst = s.inst();
    let rv = kunai_cli::dir::open_version(&inst, &r).unwrap();
    kunai_cli::dir::write_tree(&inst, Some(&inst), &rv, "", &out.path().join("x")).unwrap();
    let (got, _) = kunai_cli::dir::read_dir(&out.path().join("x"), kunai_cli::dir::Keep::All).unwrap();
    assert_eq!(got.len(), want.len());
    for (p, f) in want {
        let FileNode::File { data, .. } = f else { continue };
        assert!(std::fs::read(out.path().join("x").join(p)).unwrap() == *data, "{p}");
    }
}

#[test]
fn small_blocks_share_an_object_and_nobody_can_tell() {
    let s = Server::start(&[ON]);
    let seed = Seed::generate();
    let mut f = files(0, 200);
    f.insert("big".into(), FileNode::File { data: noise(9999, 3 * MAX_BLOCK), exec: false });
    let pin = publish(&s, &seed, &f).unwrap();
    let cids = held(&s, &pin);
    assert!(cids.len() > 200);
    let (alone, packs) = (objects(&s, "ipfs"), objects(&s, "packs"));
    assert!(alone.len() < 12 && (1..=4).contains(&packs.len()), "{} objects and {} packs for {} blocks", alone.len(), packs.len(), cids.len());
    let large = alone.iter().filter(|p| p.metadata().unwrap().len() > 64 << 10).count();
    assert!(large >= 3, "large blocks are objects of their own");

    for c in &cids {
        let b = block(&s, c);
        let url = s.url(&format!("/ipfs/{c}"));
        let h = http().head(&url).send().unwrap();
        assert_eq!((h.status().as_u16(), h.headers()["content-length"].to_str().unwrap()), (200, b.len().to_string().as_str()));
        assert!(h.headers()["cache-control"].to_str().unwrap().contains("immutable"));
        let r = http().get(&url).header("range", "bytes=2-5").send().unwrap();
        assert_eq!((r.status().as_u16(), &r.bytes().unwrap()[..]), (206, &b[2..6]));
    }
    // A pack has no address.
    let name = packs[0].file_name().unwrap().to_string_lossy().to_string();
    for p in [format!("/packs/{name}"), format!("/ipfs/{name}"), format!("/ipfs/../packs/{name}")] {
        assert!(get(&s.url(&p)).status().is_client_error(), "{p}");
    }
    reads(&s, &seed, &pin, &f);
    sound(&s);

    // What did not change keeps its blocks, and is not sent again.
    f.insert("d0/f0".into(), FileNode::File { data: b"changed".to_vec(), exec: false });
    update(&s, &seed, &pin, &f).unwrap();
    let after = held(&s, &pin);
    let same = cids.iter().filter(|c| after.contains(c)).count();
    assert!(same + 1 >= cids.len() && after.len() <= cids.len() + 6, "{same} of {} blocks kept, {} now", cids.len(), after.len());
    reads(&s, &seed, &pin, &f);
}

#[test]
fn what_is_removed_leaves_its_pack() {
    let s = Server::start(&[ON]);
    let seed = Seed::generate();
    let f = files(0, 60);
    let pin = publish(&s, &seed, &f).unwrap();
    let mut g = f.clone();
    g.insert("d1/f1".into(), FileNode::File { data: noise(7777, 900), exec: false });
    update(&s, &seed, &pin, &g).unwrap();
    let was: Vec<String> = sql(&s, "SELECT cid FROM packed");
    let bytes: BTreeMap<String, Vec<u8>> = was.iter().map(|c| (c.clone(), block(&s, c))).collect();
    // Version 1 goes: the blocks that only it had, from a pack that stays.
    kunai_cli::unpin(&s.inst(), &seed, &pin, Some(1)).unwrap();
    let left: Vec<String> = held(&s, &pin);
    let gone: Vec<&String> = was.iter().filter(|c| !left.contains(c)).collect();
    assert!(!gone.is_empty() && gone.len() < 8, "{}", gone.len());
    for c in &gone {
        assert!([404, 410].contains(&get(&s.url(&format!("/ipfs/{c}"))).status().as_u16()), "at once");
        assert!(in_store(&s, &bytes[*c]), "this test looks for the right bytes");
    }
    let m = s.operator("/metrics").text().unwrap();
    assert!(m.contains("kunai_packs_oldest_seconds"), "{m}");
    // The sweep comes a minute later, and here at once.
    let c = rusqlite::Connection::open(s.data().join("kunai.db")).unwrap();
    c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    c.execute("UPDATE packs SET wasted = 1 WHERE wasted IS NOT NULL", []).unwrap();
    let other = publish(&s, &Seed::generate(), &files(5000, 5)).unwrap();
    kunai_cli::unpin(&s.inst(), &seed, &pin, Some(1)).err();
    s.cli(&["deny", &other.to_string(), "--reason", "it sweeps"]);
    for c in &gone {
        assert!(!in_store(&s, &bytes[*c]), "{c} is still in the store");
    }
    for c in &left {
        block(&s, c);
    }
    reads(&s, &seed, &pin, &g);
    // The whole pin: its packs go with it, now.
    kunai_cli::unpin(&s.inst(), &seed, &pin, None).unwrap();
    within("no pack is left", 5, || objects(&s, "packs").is_empty());
    assert_eq!(s.count("SELECT count(*) FROM packed") + s.count("SELECT count(*) FROM packs"), 0);
    sound(&s);
}

/// The server sweeps by itself.
#[test]
fn a_running_server_rewrites_a_pack_that_waited() {
    let mut s = Server::start(&[ON]);
    let seed = Seed::generate();
    let f = files(0, 40);
    let pin = publish(&s, &seed, &f).unwrap();
    let gone = f["d1/f1"].clone();
    let mut g = f.clone();
    g.remove("d1/f1");
    update(&s, &seed, &pin, &g).unwrap();
    kunai_cli::unpin(&s.inst(), &seed, &pin, Some(1)).unwrap();
    assert!(s.count("SELECT count(*) FROM packs WHERE wasted IS NOT NULL") > 0);
    drop(gone);
    s.kill();
    rusqlite::Connection::open(s.data().join("kunai.db")).unwrap().execute("UPDATE packs SET wasted = wasted - 61", []).unwrap_or(0);
    s.run(&[]);
    within("the pack is written again", 10, || s.count("SELECT count(*) FROM packs WHERE wasted IS NOT NULL") == 0);
    reads(&s, &seed, &pin, &g);
    sound(&s);
}

#[test]
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build: a release server has no kill points (cargo test without --release runs it)")]
fn a_kill_at_any_step_loses_nothing() {
    let mut s = Server::start(&[ON]);
    let seed = Seed::generate();
    let f = files(0, 30);
    let pin = publish(&s, &seed, &f).unwrap();
    let whole = |s: &mut Server, want: &Files| {
        s.kill();
        s.run(&[]);
        reads(s, &seed, &pin, want);
        s.kill();
        s.cli(&["fsck", "--repair", "--read"]);
        s.run(&[]);
        reads(s, &seed, &pin, want);
        sound(s);
    };
    // While a pack is written.
    let mut now = f.clone();
    for (i, step) in ["pack.named", "pack.stored", "pack.indexed"].into_iter().enumerate() {
        s.kill();
        s.run(&[("KUNAI_TEST_KILL_AT", step)]);
        let mut next = now.clone();
        next.extend(files(1000 * (i as u32 + 1), 20));
        assert!(update(&s, &seed, &pin, &next).is_err(), "{step}");
        whole(&mut s, &now);
        update(&s, &seed, &pin, &next).unwrap();
        now = next;
        reads(&s, &seed, &pin, &now);
    }
    // While one is written again, and while blocks go.
    for (i, step) in ["unpack.indexed", "repack.stored", "repack.indexed", "pack.deleted"].into_iter().enumerate() {
        // One version alone has a file that lies in a pack with others.
        let new = files(10_000 + 100 * i as u32, 20);
        let gone = new.keys().next().unwrap().clone();
        now.extend(new);
        update(&s, &seed, &pin, &now).unwrap();
        let last: Vec<u64> = sql(&s, &format!("SELECT latest_n FROM pins WHERE id = '{pin}'"));
        now.remove(&gone);
        update(&s, &seed, &pin, &now).unwrap();
        s.kill();
        s.cli(&["fsck", "--repair"]); // nothing else waits to be deleted
        s.run(&[("KUNAI_TEST_KILL_AT", if step == "unpack.indexed" { step } else { "" })]);
        let r = kunai_cli::unpin(&s.inst(), &seed, &pin, Some(last[0]));
        assert_eq!(r.is_err(), step == "unpack.indexed", "{step}");
        s.kill();
        if step != "unpack.indexed" {
            let o = s.command().args(["fsck", "--repair"]).env("KUNAI_TEST_KILL_AT", step).output().unwrap();
            assert_eq!(std::os::unix::process::ExitStatusExt::signal(&o.status), Some(9), "{step}: {}", String::from_utf8_lossy(&o.stderr));
        }
        whole(&mut s, &now);
    }
    assert!(s.count("SELECT count(*) FROM packed") > 40);
}

/// What a kill left of a pack that no answer named goes after an hour.
#[test]
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build: a release server has no kill points (cargo test without --release runs it)")]
fn a_pack_that_was_never_finished_goes() {
    let mut s = Server::start(&[ON]);
    let seed = Seed::generate();
    let f = files(0, 30);
    let pin = publish(&s, &seed, &f).unwrap();
    s.kill();
    let before = objects(&s, "packs").len();
    s.run(&[("KUNAI_TEST_KILL_AT", "pack.stored")]);
    assert!(update(&s, &seed, &pin, &files(100, 20)).is_err());
    s.kill();
    assert!(objects(&s, "packs").len() > before);
    let index = || rusqlite::Connection::open(s.data().join("kunai.db")).unwrap();
    assert!(index().execute("UPDATE packs SET created = created - 3601 WHERE finished = 0", []).unwrap() > 0);
    s.run(&[]);
    // The object goes first, and then what names it.
    within("it is gone", 10, || objects(&s, "packs").len() == before && s.count("SELECT count(*) FROM packs WHERE finished = 0") == 0);
    reads(&s, &seed, &pin, &f);
    sound(&s);
}

#[test]
fn a_backup_goes_into_either_kind_of_store_and_an_index_is_found_again() {
    let mut s = Server::start(&[ON]);
    let seed = Seed::generate();
    let f = files(0, 80);
    let pin = publish(&s, &seed, &f).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let to = dir.path().join("b").to_str().unwrap().to_string();
    s.cli(&["backup", &to]);
    let late = files(2000, 30);
    let second = publish(&s, &seed, &late).unwrap();
    s.kill();

    // The store survived, the index did not: with a backup, and with none.
    std::fs::remove_file(s.data().join("kunai.db")).unwrap();
    s.cli(&["restore", &to]);
    s.run(&[]);
    reads(&s, &seed, &pin, &f);
    reads(&s, &seed, &second, &late);
    sound(&s);
    s.kill();
    std::fs::remove_file(s.data().join("kunai.db")).unwrap();
    s.cli(&["reindex"]);
    s.run(&[]);
    reads(&s, &seed, &pin, &f);
    reads(&s, &seed, &second, &late);
    sound(&s);

    // All is lost.
    for (kind, packed) in [("on", true), ("off", false)] {
        let mut t = Server::stopped(&[("KUNAI_PACKS", kind)]);
        t.cli(&["restore", &to]);
        assert_eq!(!objects(&t, "packs").is_empty(), packed, "{kind}");
        t.run(&[]);
        reads(&t, &seed, &pin, &f);
        sound(&t);
        t.kill();
        // Turned off or on later, what is there is read.
        t.run(&[("KUNAI_PACKS", if packed { "off" } else { "on" })]);
        reads(&t, &seed, &pin, &f);
    }
}

#[test]
fn fsck_knows_packs() {
    let mut s = Server::start(&[ON]);
    let seed = Seed::generate();
    let f = files(0, 50);
    let pin = publish(&s, &seed, &f).unwrap();
    s.kill();
    // Forgotten by the index: the blocks are there again after a repair.
    rusqlite::Connection::open(s.data().join("kunai.db")).unwrap().execute_batch("DELETE FROM packed; DELETE FROM packs;").unwrap();
    let said = |args: &[&str]| {
        let o = s.output(args);
        (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned())
    };
    let (ok, out) = said(&["fsck"]);
    assert!(!ok && out.contains("packs the index does not know") && out.contains("missing blocks"), "{out}");
    let (ok, out) = said(&["fsck", "--repair", "--read"]);
    assert!(ok, "{out}");
    // One damaged byte is found by reading, and a lost pack at once.
    let p = objects(&s, "packs")[0].clone();
    let whole = std::fs::read(&p).unwrap();
    let mut b = whole.clone();
    let at = b.len() - 20;
    b[at] ^= 1;
    std::fs::write(&p, &b).unwrap();
    let (ok, out) = said(&["fsck", "--read"]);
    assert!(!ok && out.contains("damaged blocks"), "{out}");
    std::fs::remove_file(&p).unwrap();
    let (ok, out) = said(&["fsck"]);
    assert!(!ok && out.contains("packs that are gone or damaged") && out.contains("missing blocks"), "{out}");
    std::fs::write(&p, &whole).unwrap();
    s.run(&[]);
    reads(&s, &seed, &pin, &f);
    sound(&s);
}
