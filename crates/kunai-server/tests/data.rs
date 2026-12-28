//! Stored data (session 9, milestone D): it is brought up to date and never
//! refused, a backup restores it and says what is lost, `fsck` finds damage,
//! and a server that is stopped leaves nothing half-written.

mod common;

use common::{Server, get, http, within};
use kunai_cli::names::Named;
use kunai_cli::repo::{FileNode, build_files, publish_tree_new};
use kunai_cli::share::{self, Ask};
use kunai_cli::{Reader, now, publish_new, update};
use kunai_core::build;
use kunai_core::fetch::{Source, Which};
use kunai_core::keys::Seed;
use kunai_core::lang::meta_for;
use kunai_core::pinid::PinId;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::{Duration, Instant};

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_dir() {
            copy(&e.path(), &to.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

fn said(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

/// A server whose blocks are in an S3 store when the tests are run with one
/// (KUNAI_TEST_S3).
fn stopped() -> Server {
    let probe = kunai_server::Config::for_tests("", None).at(&format!("{:?}-{}", Instant::now(), std::process::id()));
    match (probe.s3_bucket, probe.s3_endpoint) {
        (Some(b), Some(e)) => Server::stopped(&[("KUNAI_BLOCKSTORE", "s3"), ("KUNAI_S3_BUCKET", &b), ("KUNAI_S3_ENDPOINT", &e)]),
        _ => Server::stopped(&[]),
    }
}

fn started() -> Server {
    let mut s = stopped();
    s.run(&[]);
    s
}

fn text(s: &Server, seed: &Seed, t: &str) -> PinId {
    PinId::parse(&publish_new(&s.inst(), seed, t.as_bytes(), meta_for("text", None), &[]).unwrap().pin).unwrap()
}

/// What the pin's owner reads.
fn read(s: &Server, seed: &Seed, pin: &PinId) -> anyhow::Result<String> {
    Ok(kunai_cli::get(&s.inst(), &s.base, &Reader::owner(seed, pin, Which::Latest)?)?.text)
}

/// `fsck` finds nothing, reading everything.
#[track_caller]
fn sound(s: &Server) {
    let o = s.output(&["fsck", "--read"]);
    assert!(o.status.success(), "{}", said(&o));
}

// ------------------------------------------------------------- old layouts

/// The data directory of the start of this session, in `s`.
fn as_it_was(s: &Server) -> Value {
    let f = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/layout-1");
    copy(&f.join("data"), &s.data());
    serde_json::from_slice(&std::fs::read(f.join("manifest.json")).unwrap()).unwrap()
}

fn fixture_seed() -> Seed {
    Seed::from_text(std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/layout-1/seed")).unwrap().trim()).unwrap()
}

/// Everything that was in it is there and as it was.
fn check_fixture(s: &Server, m: &Value) {
    let seed = fixture_seed();
    let pin = |k: &str| PinId::parse(m[k].as_str().unwrap()).unwrap();
    let info = |k: &str| get(&s.url(&format!("/api/v1/pins/{}", pin(k)))).json::<Value>().unwrap();
    assert_eq!(read(s, &seed, &pin("text")).unwrap(), "two\n");
    for l in ["used", "unused"] {
        assert_eq!(get(&s.url(&format!("/s/{}", m[l].as_str().unwrap()))).text().unwrap(), "two\n", "{l}");
    }
    assert_eq!(info("folder")["versions"].as_array().unwrap().len(), 2);
    let l = share::create(&s.inst(), &seed, &pin("folder"), &Ask::default()).unwrap();
    assert_eq!(get(&format!("{}/files/sub/main.rs", l.link)).text().unwrap(), "fn main() {}\nmore\n");
    assert_eq!(s.count("SELECT count(*) FROM claims"), 1);
    assert_eq!(read(s, &seed, &pin("cut")).unwrap(), "cut two\n");
    assert_eq!((info("cut")["versions"][1]["removed"].as_bool(), info("cut")["versions"][1].get("by_instance")), (Some(true), None));
    assert_eq!(info("gone")["removed"], true);
    assert_eq!(get(&s.url(&format!("/api/v1/pins/{}", pin("denied")))).status(), 451);
    // Its branch has a name, though nothing signed says so yet: a link can
    // follow it by that name.
    let main = Ask { follow: Some(Named::Branch("main".into())), ..Default::default() };
    for (k, at) in [("folder", "/files/sub/main.rs"), ("text", "")] {
        let l = share::create(&s.inst(), &seed, &pin(k), &main).unwrap().link;
        assert_eq!(get(&format!("{l}{at}")).status(), 200, "{k}");
    }
    // And it goes on.
    update(&s.inst(), &seed, &pin("text"), b"three\n", None, &[]).unwrap();
    assert_eq!(read(s, &seed, &pin("text")).unwrap(), "three\n");
}

#[test]
fn data_from_the_start_of_this_session_is_brought_up_to_date() {
    let mut s = Server::stopped(&[]);
    let m = as_it_was(&s);
    assert_eq!(s.count("PRAGMA user_version"), 6);
    assert!(!s.data().join("store/meta/layout").exists());
    s.run(&[]);
    assert_eq!(s.count("PRAGMA user_version"), kunai_server::db::SCHEMA_VERSION);
    assert_eq!(std::fs::read_to_string(s.data().join("store/meta/layout")).unwrap().trim(), kunai_server::store::LAYOUT.to_string());
    let gone = m["gone"].as_str().unwrap();
    assert!(s.data().join(format!("store/removed/{gone}/all")).exists(), "the store knows what was removed");
    // Known from before: the link that somebody used counts as opened.
    assert_eq!(s.count(&format!("SELECT opened IS NOT NULL FROM pins WHERE id = '{}'", m["text"].as_str().unwrap())), 1);
    check_fixture(&s, &m);
    sound(&s);
}

/// A file that an older kunai stored, and that did not change, keeps its
/// block in a version that this one makes, though what is new is made
/// another way (SPEC.md, "Layout 4").
#[test]
fn what_an_older_kunai_stored_is_used_again() {
    let mut s = Server::stopped(&[]);
    let m = as_it_was(&s);
    s.run(&[]);
    let (seed, inst) = (fixture_seed(), s.inst());
    let pin = PinId::parse(m["folder"].as_str().unwrap()).unwrap();
    let held = || -> std::collections::BTreeSet<String> {
        let c = rusqlite::Connection::open(s.data().join("kunai.db")).unwrap();
        let mut q = c.prepare("SELECT cid FROM held WHERE pin = ?1").unwrap();
        q.query_map([pin.to_string()], |r| r.get::<_, String>(0)).unwrap().map(Result::unwrap).collect()
    };
    let out = s.data().join("out");
    let r = Reader::owner(&seed, &pin, Which::Latest).unwrap();
    kunai_cli::dir::write_tree(&inst, Some(&inst), &kunai_cli::dir::open_version(&inst, &r).unwrap(), "", &out).unwrap();
    let (mut files, _) = kunai_cli::dir::read_dir(&out, kunai_cli::dir::Keep::All).unwrap();
    assert!(files.len() > 1);
    let before = held();
    // Long, and the same line again and again: it would be compressed.
    files.insert("new.txt".into(), FileNode::File { data: b"a line that is new\n".repeat(500), exec: false });
    // As `kunai update` does it.
    let build = |k: &_, state: &kunai_core::verify::PinState| {
        let floors = kunai_cli::rekey::floors(&seed, &pin, state)?;
        kunai_cli::dir::build_update(&mut |c| inst.block(c), state.record.tree, &floors, &files, k)
    };
    kunai_cli::repo::update_tree(&inst, &seed, &pin, None, &build, &|_, _, _, _| {}).unwrap();
    // The new file, the root, the version and the head: no other folder.
    let new: Vec<_> = held().difference(&before).cloned().collect();
    assert_eq!(new.len(), 4, "{new:?}");
    let stored = |c: &String| inst.block(&kunai_core::cids::parse(c).unwrap()).unwrap().len();
    assert!(new.iter().map(stored).sum::<usize>() < 5_000, "what is new is compressed");
    sound(&s);
}

/// Cut short at any step, the next start goes on from there.
#[test]
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build: a release server has no kill points (cargo test without --release runs it)")]
fn a_migration_can_be_cut_short_anywhere() {
    let mut steps: Vec<String> = (7..=kunai_server::db::SCHEMA_VERSION).flat_map(|v| [format!("migrate.index.{v}"), format!("migrated.index.{v}")]).collect();
    steps.extend(["migrate.store.begun".into(), "migrate.store.written".into()]);
    // Each alone, then all of them one after the other on the same data.
    let mut one = Server::stopped(&[]);
    let m = as_it_was(&one);
    for step in &steps {
        let killed = |s: &Server| {
            let o = s.command().args(["removals"]).env("KUNAI_TEST_KILL_AT", step).output().unwrap();
            assert_eq!(std::os::unix::process::ExitStatusExt::signal(&o.status), Some(9), "{step} was not reached: {}", said(&o));
        };
        let mut s = Server::stopped(&[]);
        as_it_was(&s);
        killed(&s);
        s.run(&[]);
        check_fixture(&s, &m);
        sound(&s);
        killed(&one);
    }
    one.run(&[]);
    check_fixture(&one, &m);
    sound(&one);
}

#[test]
fn old_data_is_not_changed_under_a_running_server() {
    let s = Server::stopped(&[]);
    as_it_was(&s);
    let lock = kunai_server::state::serving(s.data().to_str().unwrap()).unwrap().expect("nobody else has it");
    let o = s.output(&["removals"]);
    assert!(!o.status.success() && said(&o).contains("stop it"), "{}", said(&o));
    assert_eq!(s.count("PRAGMA user_version"), 6);
    drop(lock);
    s.cli(&["removals"]);
    assert_eq!(s.count("PRAGMA user_version"), kunai_server::db::SCHEMA_VERSION);
}

#[test]
fn a_store_from_a_newer_kunai_is_left_alone() {
    let s = Server::stopped(&[]);
    std::fs::create_dir_all(s.data().join("store/meta")).unwrap();
    std::fs::write(s.data().join("store/meta/layout"), "99\n").unwrap();
    let o = s.output(&["removals"]);
    assert!(!o.status.success() && said(&o).contains("layout 99"), "{}", said(&o));
    assert_eq!(std::fs::read_to_string(s.data().join("store/meta/layout")).unwrap(), "99\n");
}

// --------------------------------------------------------- backup, restore

/// The `kunai` program on a device of its own.
struct Device(tempfile::TempDir);

impl Device {
    fn new(seed: &Seed) -> Self {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("seed"), format!("{}\n", seed.to_text())).unwrap();
        Device(d)
    }
    fn kunai(&self, s: &Server, args: &[&str], stdin: &str) -> Output {
        use std::io::Write;
        let mut c = std::process::Command::new(common::bins().join("kunai"))
            .args(args)
            .env("KUNAI_INSTANCE", &s.base)
            .env("KUNAI_CONFIG_DIR", self.0.path())
            .env_remove("KUNAI_SEED")
            .env("KUNAI_CALENDARS", "off")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
        c.wait_with_output().unwrap()
    }
}

struct Drill {
    device: Device,
    s: Server,
    seed: Seed,
    kept: PinId,
    unpinned: PinId,
    revoked: String,
    late: PinId,
    backup: PathBuf,
    _dir: tempfile::TempDir,
}

/// Publish, back up, and go on: a new version, a new pin, an unpin, a link
/// turned off. Then the server is stopped.
fn drill() -> Drill {
    let mut s = started();
    let seed = Seed::generate();
    let kept = text(&s, &seed, "kept, version one");
    let unpinned = text(&s, &seed, "unpinned after the backup");
    let l = share::create(&s.inst(), &seed, &kept, &Ask::default()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let backup = dir.path().join("backup");
    let out = s.cli(&["backup", backup.to_str().unwrap()]);
    assert!(out.contains("missing from the store 0"), "{out}");
    let device = Device::new(&seed);
    let o = device.kunai(&s, &["update", &kept.to_string(), "-"], "kept, version two");
    assert!(o.status.success(), "{}", said(&o));
    let late = text(&s, &seed, "published after the backup");
    s.inst().unpin(build::prepare_unpin(&seed, kunai_cli::index_of(&seed, &unpinned).unwrap(), &s.base, None, now()).unwrap().encode()).unwrap();
    share::revoke(&s.inst(), &seed, &kept, &kunai_core::cids::parse(&l.id).unwrap()).unwrap();
    s.kill();
    Drill { device, s, seed, kept, unpinned, revoked: l.link, late, backup, _dir: dir }
}

/// Everything is lost, and the backup is all there is. What was published
/// after it is gone, and clients say so instead of showing an older version as
/// the newest.
#[test]
fn a_restore_drill_with_everything_lost() {
    let mut d = drill();
    std::fs::remove_dir_all(d.s.data()).unwrap();
    // An empty store too: another bucket, if it is one.
    let fresh = stopped();
    d.s.env = fresh.env.clone();
    let out = d.s.cli(&["restore", d.backup.to_str().unwrap()]);
    assert!(out.contains("dropped 1 share links"), "{out}");
    d.s.run(&[]);
    sound(&d.s);
    // The device that published version two refuses to read or to build on
    // version one, until its owner says that the loss is accepted.
    let kept = d.kept.to_string();
    for args in [&["get", &kept][..], &["update", &kept, "-"]] {
        let o = d.device.kunai(&d.s, args, "version two, again");
        assert!(!o.status.success() && said(&o).contains("restored from a backup") && said(&o).contains("--accept-rollback"), "{}", said(&o));
    }
    // One that remembers nothing sees version one, signed and valid.
    let info = d.s.inst().pin_info(&d.kept).unwrap();
    assert_eq!((info["latest"].as_u64(), info["removed"].as_bool()), (Some(1), Some(false)));
    let o = d.device.kunai(&d.s, &["update", &kept, "-", "--accept-rollback"], "version two, again");
    assert!(o.status.success() && said(&o).contains("are lost on this instance"), "{}", said(&o));
    assert_eq!(read(&d.s, &d.seed, &d.kept).unwrap(), "version two, again");
    // The pin published after the backup is not known here.
    assert_eq!(get(&d.s.url(&format!("/api/v1/pins/{}", d.late))).status(), 404);
    assert_eq!(get(&d.s.url(&format!("/p/{}", d.late))).status(), 403);
    let e = d.s.inst().pin_info(&d.late).unwrap_err().to_string();
    assert!(e.contains("404"), "{e}");
    // The unpin was after the backup: the pin is back, and its owner has to
    // unpin it again. The link that was turned off is not.
    assert_eq!(d.s.inst().pin_info(&d.unpinned).unwrap()["removed"], false);
    assert_eq!(get(&d.revoked).status(), 404);
    // Another pin under the lost one's key works.
    text(&d.s, &Seed::generate(), "life goes on");
    sound(&d.s);
}

/// The index is lost and the store is not, as with a bucket: everything that
/// was published and removed since the backup is as it was.
#[test]
fn a_restore_drill_with_the_store_left() {
    let mut d = drill();
    for f in ["kunai.db", "kunai.db-wal", "kunai.db-shm"] {
        let _ = std::fs::remove_file(d.s.data().join(f));
    }
    let out = d.s.cli(&["restore", d.backup.to_str().unwrap()]);
    assert!(out.contains("published or updated since the backup were in the store") && out.contains("1 removal(s) made since"), "{out}");
    d.s.run(&[]);
    sound(&d.s);
    assert_eq!(read(&d.s, &d.seed, &d.kept).unwrap(), "kept, version two");
    assert_eq!(read(&d.s, &d.seed, &d.late).unwrap(), "published after the backup");
    assert_eq!(d.s.inst().pin_info(&d.unpinned).unwrap()["removed"], true);
    assert_eq!(get(&d.revoked).status(), 404);
    update(&d.s.inst(), &d.seed, &d.kept, b"three", None, &[]).unwrap();
}

/// `--exact`: the same, but as at the backup.
#[test]
fn a_restore_can_go_back_exactly() {
    let mut d = drill();
    assert!(!d.s.output(&["restore", d.backup.to_str().unwrap()]).status.success(), "an index that is there needs --force");
    d.s.cli(&["restore", d.backup.to_str().unwrap(), "--force", "--exact"]);
    d.s.run(&[]);
    assert_eq!(d.s.inst().pin_info(&d.kept).unwrap()["latest"], 1);
    assert_eq!(d.s.inst().pin_info(&d.unpinned).unwrap()["removed"], false);
    assert_eq!(get(&d.s.url(&format!("/api/v1/pins/{}", d.late))).status(), 404);
}

#[test]
fn a_restore_needs_the_server_stopped() {
    let s = started();
    let dir = tempfile::tempdir().unwrap();
    s.cli(&["backup", dir.path().to_str().unwrap()]);
    let o = s.output(&["restore", dir.path().to_str().unwrap(), "--force"]);
    assert!(!o.status.success() && said(&o).contains("stop it first"), "{}", said(&o));
}

/// A backup or a restore that is cut short leaves what was there before.
#[test]
#[cfg_attr(not(debug_assertions), ignore = "needs a debug build: a release server has no kill points (cargo test without --release runs it)")]
fn a_backup_and_a_restore_can_be_cut_short() {
    let mut s = started();
    let seed = Seed::generate();
    let one = text(&s, &seed, "one");
    let dir = tempfile::tempdir().unwrap();
    let to = dir.path().to_str().unwrap();
    let killed = |s: &Server, step: &str, args: &[&str]| {
        let o = s.command().args(args).env("KUNAI_TEST_KILL_AT", step).output().unwrap();
        assert_eq!(std::os::unix::process::ExitStatusExt::signal(&o.status), Some(9), "{step}: {}", said(&o));
    };
    s.cli(&["backup", to]);
    let two = text(&s, &seed, "two");
    killed(&s, "backup.written", &["backup", to]);
    // Only the server knows this one: its index must not go before the new one
    // can take its place.
    let three = text(&s, &seed, "three");
    s.kill();
    let whole = |s: &mut Server| {
        s.run(&[]);
        for (pin, t) in [(&one, "one"), (&two, "two"), (&three, "three")] {
            assert_eq!(read(s, &seed, pin).unwrap(), t);
        }
        sound(s);
        s.kill();
    };
    killed(&s, "restore.blocks", &["restore", to, "--force"]);
    whole(&mut s);
    // Cut short after the index is in place, it is the backup's; fsck says what
    // the store has besides, and another run takes it in.
    killed(&s, "restore.index", &["restore", to, "--force"]);
    assert!(said(&s.output(&["fsck"])).contains(&format!("pins only in the store: {three}")));
    s.cli(&["restore", to, "--force"]);
    whole(&mut s);
    std::fs::remove_file(s.data().join("kunai.db")).unwrap();
    s.cli(&["restore", to]);
    whole(&mut s);
}

/// What was removed leaves the backup when no index kept there names it, and
/// a report's token is never in one.
#[test]
fn a_backup_forgets_what_it_should() {
    let s = started();
    let seed = Seed::generate();
    let pin = text(&s, &seed, "to be removed");
    let l = share::create(&s.inst(), &seed, &pin, &Ask::default()).unwrap();
    let body = serde_json::json!({ "link": l.link, "reason": "spam" });
    assert_eq!(http().post(s.url("/api/v1/reports")).json(&body).send().unwrap().status(), 202);
    let content = s.inst().pin_info(&pin).unwrap()["versions"][0]["content_cid"].as_str().unwrap().to_string();
    let dir = tempfile::tempdir().unwrap();
    let to = dir.path().to_str().unwrap();
    s.cli(&["backup", to, "--keep", "2"]);
    let token = l.link.rsplit('/').next().unwrap().as_bytes();
    assert!(!std::fs::read(dir.path().join("kunai.db")).unwrap().windows(token.len()).any(|w| w == token), "a token is in the backup");
    let has = || dir.path().join("store/ipfs").join(&content).exists();
    assert!(has());
    s.cli(&["remove", &pin.to_string(), "--reason", "spam"]);
    // Snapshots are named by the second they were made in.
    for (n, there) in [(1, true), (2, false)] {
        std::thread::sleep(Duration::from_millis(1100));
        s.cli(&["backup", to, "--keep", "2"]);
        assert_eq!(std::fs::read_dir(dir.path().join("older")).unwrap().count(), 1, "run {n}");
        assert_eq!(has(), there, "run {n}");
    }
    assert!(dir.path().join(format!("store/removed/{pin}/all")).exists());
}

/// A bucket as the place of a backup, with a key of its own.
#[test]
fn a_backup_in_a_bucket() {
    if std::env::var_os("KUNAI_TEST_S3").is_none() {
        eprintln!("skipped: needs KUNAI_TEST_S3 (scripts/minio.sh)");
        return;
    }
    let mut s = started();
    let seed = Seed::generate();
    let pin = text(&s, &seed, "in a bucket");
    let bucket = stopped().env.iter().find(|e| e.0 == "KUNAI_S3_BUCKET").unwrap().1.clone();
    let to = format!("s3://{bucket}/nightly");
    assert!(s.cli(&["backup", &to]).contains("missing from the store 0"));
    assert!(s.cli(&["backup", &to]).contains("blocks copied 0,"));
    s.kill();
    std::fs::remove_dir_all(s.data()).unwrap();
    s.env = stopped().env.clone();
    s.cli(&["restore", &to]);
    s.run(&[]);
    assert_eq!(read(&s, &seed, &pin).unwrap(), "in a bucket");
    sound(&s);
}

// -------------------------------------------------------------------- fsck

/// A server with some of everything, stopped.
fn varied() -> (Server, Seed, PinId, PinId) {
    let mut s = Server::start(&[]);
    let seed = Seed::generate();
    let pin = text(&s, &seed, "a text");
    update(&s.inst(), &seed, &pin, b"a text, again", None, &[]).unwrap();
    share::create(&s.inst(), &seed, &pin, &Ask::default()).unwrap();
    let mut x = 9u32; // a block of over 500 kB is looked for below, so nothing that compresses
    let big: Vec<u8> = (0..3 << 20)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 24) as u8
        })
        .collect();
    let files: std::collections::BTreeMap<String, FileNode> = [("sub/a", &b"the same"[..]), ("sub/b", b"the same"), ("big", &big)]
        .into_iter()
        .map(|(p, d)| (p.to_string(), FileNode::File { data: d.to_vec(), exec: false }))
        .collect();
    let folder = publish_tree_new(&s.inst(), &seed, None, false, &|k| build_files(&files, k), &|_, _, _, _| {}).unwrap();
    let folder = PinId::parse(&folder.published.pin).unwrap();
    let gone = text(&s, &seed, "gone");
    s.cli(&["remove", &gone.to_string(), "--reason", "x"]);
    let bad = text(&s, &seed, "denied");
    s.cli(&["deny", &bad.to_string(), "--reason", "x"]);
    let half = text(&s, &seed, "one");
    let v1 = s.inst().pin_info(&half).unwrap()["version"].as_str().unwrap().to_string();
    update(&s.inst(), &seed, &half, b"two", None, &[]).unwrap();
    s.cli(&["remove", &v1, "--reason", "x"]);
    // A block of an upload that waits.
    let b = b"waiting".to_vec();
    s.inst().stage(&seed, 1_000_000, &[(kunai_core::cids::raw_cid(&b), b)]).unwrap();
    within("no work is left", 10, || s.count("SELECT (SELECT count(*) FROM gc_queue) + (SELECT count(*) FROM gc_blocks)") == 0);
    sound(&s);
    s.kill();
    sound(&s);
    (s, seed, pin, folder)
}

#[test]
fn fsck_finds_damage_and_repairs_what_it_can() {
    let (mut s, seed, pin, folder) = varied();
    let store = s.data().join("store");
    let sql = |q: &str| rusqlite::Connection::open(s.data().join("kunai.db")).unwrap().execute_batch(q).unwrap();
    let old = |f: &Path| {
        let t = std::time::SystemTime::now() - Duration::from_secs(7200);
        std::fs::File::options().write(true).open(f).unwrap().set_modified(t).unwrap();
    };

    // Each by its name, then put right.
    let orphan = b"nothing names this".to_vec();
    let orphan_at = store.join("ipfs").join(kunai_core::cids::raw_cid(&orphan).to_string());
    std::fs::write(&orphan_at, &orphan).unwrap();
    old(&orphan_at);
    std::fs::write(store.join("ipfs/bafkunfinished#7"), "x").unwrap();
    std::fs::write(store.join(format!("ipns/{pin}")), "not its record").unwrap();
    let removed = std::fs::read_dir(store.join("removed")).unwrap().next().unwrap().unwrap().path();
    std::fs::remove_dir_all(&removed).unwrap();
    sql(&format!(
        "UPDATE held SET count = count + 5 WHERE rowid = (SELECT min(rowid) FROM held WHERE pin = '{folder}' AND data = 1);
         DELETE FROM held WHERE rowid = (SELECT max(rowid) FROM held WHERE pin = '{folder}' AND data = 1);
         UPDATE usage SET bytes = 1 WHERE pin = '{pin}';
         UPDATE unclaimed SET pins = 99;
         INSERT INTO staged VALUES ('{pin}', 'bafkreigh2akiscaildcqabsyg3dfr6chu3fgpregiymsck7e7aqa4s52zy', '00', 5, 9999999999);
         INSERT INTO grants (lookup, id, pin, record, created) VALUES (x'00', 'stray', 'nobody', x'', 0);"
    ));
    let o = s.output(&["fsck", "--all"]);
    let out = said(&o);
    assert_eq!(o.status.code(), Some(1), "{out}");
    let kinds = [
        "blocks that nothing names",
        "unfinished files",
        "signed records that are not the index's",
        "removals the store does not know",
        "wrong counts",
        "wrong sums",
        "uploads without their block",
        "share links without a pin",
    ];
    for k in kinds {
        assert!(out.contains(k), "{k}: {out}");
    }
    assert!(out.contains(&orphan_at.file_name().unwrap().to_string_lossy().to_string()));
    assert!(orphan_at.exists(), "looking changes nothing");
    let o = s.output(&["fsck", "--repair", "--read"]);
    assert!(o.status.success(), "{}", said(&o));
    assert!(!orphan_at.exists());
    sound(&s);

    // What only a backup has: a lost block, and one that rotted in place.
    let held = |q: &str| -> String { rusqlite::Connection::open(s.data().join("kunai.db")).unwrap().query_row(q, [], |r| r.get(0)).unwrap() };
    let rotten = held(&format!("SELECT cid FROM held WHERE pin = '{folder}' AND size > 500000 AND cid LIKE 'bafk%' LIMIT 1"));
    let lost = held(&format!("SELECT content_cid FROM versions WHERE pin = '{pin}' AND n = 1"));
    let mut b = std::fs::read(store.join("ipfs").join(&rotten)).unwrap();
    b[1000] ^= 1;
    std::fs::write(store.join("ipfs").join(&rotten), b).unwrap();
    std::fs::remove_file(store.join("ipfs").join(&lost)).unwrap();
    let quick = said(&s.output(&["fsck"]));
    assert!(quick.contains(&format!("missing blocks: {lost}")) && !quick.contains(&rotten), "{quick}");
    let o = s.output(&["fsck", "--read", "--repair"]);
    let out = said(&o);
    assert_eq!(o.status.code(), Some(1), "{out}");
    assert!(out.contains(&format!("damaged blocks: {rotten}")) && out.contains(&lost) && out.contains("2 disagreement(s) remain"), "{out}");
    s.run(&[]);
    assert_eq!(read(&s, &seed, &pin).unwrap(), "a text, again", "the rest goes on");
}

/// No instance ever took such a record. One that got into a store some other
/// way is reported, and nothing is taken away for it.
#[test]
fn fsck_reports_a_record_that_does_not_check_out() {
    use kunai_core::records::{HeadRecord, SigEntry, Signed, from_cbor_strict};
    let (s, _, pin, _) = varied();
    let store = s.data().join("store/ipfs");
    let db = || rusqlite::Connection::open(s.data().join("kunai.db")).unwrap();
    let was: String = db().query_row("SELECT head_cid FROM pins WHERE id = ?1", [pin.to_string()], |r| r.get(0)).unwrap();
    let mut h: HeadRecord = from_cbor_strict(&std::fs::read(store.join(&was)).unwrap()).unwrap();
    h.sigs.push(SigEntry { alg: "x".into(), sig: vec![1].into() });
    let (cid, bytes) = h.to_block();
    std::fs::write(store.join(cid.to_string()), &bytes).unwrap();
    let c = db();
    c.execute("UPDATE pins SET head_cid = ?2 WHERE id = ?1", rusqlite::params![pin.to_string(), cid.to_string()]).unwrap();
    c.execute("UPDATE held SET cid = ?2, size = ?3 WHERE cid = ?1", rusqlite::params![was, cid.to_string(), bytes.len() as i64]).unwrap();
    drop(c);
    let o = s.output(&["fsck", "--read"]);
    let out = said(&o);
    assert_eq!(o.status.code(), Some(1), "{out}");
    assert!(out.contains(&format!("records that do not check out: {cid}")) && out.contains("exactly one signature"), "{out}");
    assert!(store.join(cid.to_string()).exists());
}

#[test]
fn fsck_repairs_only_a_server_that_is_stopped() {
    let s = Server::start(&[]);
    let o = s.output(&["fsck", "--repair"]);
    assert!(!o.status.success() && said(&o).contains("stop it"), "{}", said(&o));
    assert!(s.output(&["fsck"]).status.success());
}

/// The index lost, no backup: what was removed stays removed.
#[test]
fn a_rebuilt_index_keeps_removals() {
    let (mut s, seed, pin, _) = varied();
    std::fs::remove_file(s.data().join("kunai.db")).unwrap();
    let out = s.cli(&["reindex"]);
    assert!(out.contains("1 removed pins stay removed"), "{out}");
    s.run(&[]);
    assert_eq!(read(&s, &seed, &pin).unwrap(), "a text, again");
    assert_eq!(s.count("SELECT count(*) FROM pins WHERE removed = 2"), 1);
    assert_eq!(s.count("SELECT count(*) FROM versions WHERE removed = 2"), 1);
}

// ---------------------------------------------------------------- stopping

fn tell(s: &Server) {
    // SAFETY: the process this test started.
    unsafe { libc::kill(s.child.as_ref().unwrap().id() as i32, libc::SIGTERM) };
}

fn ended(s: &mut Server) -> std::process::ExitStatus {
    let mut c = s.child.take().unwrap();
    let t = Instant::now();
    loop {
        if let Some(st) = c.try_wait().unwrap() {
            return st;
        }
        assert!(t.elapsed() < Duration::from_secs(40), "it does not stop: {}", s.log());
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Told to stop in the middle of many publishes, uploads and unpins. What was
/// answered is there after the next start; what was not is there whole or not at all.
#[test]
fn a_server_that_is_stopped_leaves_nothing_half_written() {
    let mut s = Server::start(&[]);
    for round in 0..4u64 {
        let answered = std::sync::atomic::AtomicUsize::new(0);
        let done: Vec<(Seed, PinId, String)> = std::thread::scope(|scope| {
            let (s, answered) = (&s, &answered);
            let clients: Vec<_> = (0..8)
                .map(|n| {
                    scope.spawn(move || {
                        let seed = Seed::generate();
                        let mut out: Vec<(Seed, PinId, String)> = vec![];
                        // One request after another until the server is gone.
                        for i in 0u64.. {
                            let body = format!("client {n} pin {i} {}", "x".repeat(20_000));
                            let d = build::Draft { text: body.as_bytes(), meta: meta_for("text", None), findings: vec![] };
                            let p = build::prepare_publish(&seed, i, None, &d, now()).unwrap();
                            let sent = http().post(s.url("/api/v1/publish")).body(p.body.encode()).send();
                            match sent.and_then(|r| r.error_for_status()) {
                                Ok(_) => {
                                    answered.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                    out.push((seed.clone(), p.pin, body))
                                }
                                Err(_) => return out,
                            }
                            if i % 3 == 2 {
                                let (_, gone, _) = out.pop().unwrap();
                                let u = build::prepare_unpin(&seed, i, &s.base, None, now()).unwrap().encode();
                                match http().post(s.url("/api/v1/unpin")).body(u).send() {
                                    Ok(r) if r.status() == 200 => out.push((seed.clone(), gone, String::new())),
                                    _ => return out,
                                }
                            }
                            let blocks: Vec<_> =
                                (0..8u8).map(|b| vec![b ^ n as u8 ^ i as u8; 60_000 + i as usize]).map(|b| (kunai_core::cids::raw_cid(&b), b)).collect();
                            let _ = http()
                                .post(s.url("/api/v1/stage"))
                                .body(build::prepare_stage(&seed, 5000 + i, &s.base, &blocks, now()).unwrap().encode())
                                .send();
                        }
                        out
                    })
                })
                .collect();
            // In the middle of the work, however slow this machine is.
            let t = Instant::now();
            while answered.load(std::sync::atomic::Ordering::Relaxed) < 24 && t.elapsed() < Duration::from_secs(60) {
                std::thread::sleep(Duration::from_millis(5));
            }
            std::thread::sleep(Duration::from_millis(130 * round));
            tell(s);
            clients.into_iter().flat_map(|c| c.join().unwrap()).collect()
        });
        let st = ended(&mut s);
        assert_eq!(st.code(), Some(0), "{}", s.log());
        assert!(done.len() > 8, "{} writes: nothing was going on", done.len());
        assert!(s.log().contains("finishing what is under way"));
        // Nothing left over, not even a block, and the log of the index is in it.
        sound(&s);
        assert!(!s.data().join("kunai.db-wal").exists() || std::fs::metadata(s.data().join("kunai.db-wal")).unwrap().len() == 0);
        s.run(&[]);
        for (seed, pin, body) in &done {
            let info = s.inst().pin_info(pin).unwrap();
            assert_eq!(info["removed"], body.is_empty(), "{pin}");
            if !body.is_empty() {
                assert_eq!(&read(&s, seed, pin).unwrap(), body);
            }
        }
    }
}

/// A client that sends without end does not keep the server from stopping.
#[test]
fn a_slow_client_does_not_hold_up_a_stop() {
    use std::io::Write;
    let mut s = Server::start(&[("KUNAI_SHUTDOWN_SECS", "2")]);
    let mut c = std::net::TcpStream::connect(s.base.trim_start_matches("http://")).unwrap();
    write!(c, "POST /api/v1/publish HTTP/1.1\r\nHost: x\r\nContent-Length: 100000\r\n\r\nabc").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let t = Instant::now();
    tell(&s);
    assert_eq!(ended(&mut s).code(), Some(0));
    assert!((Duration::from_millis(1500)..Duration::from_secs(8)).contains(&t.elapsed()), "{:?}", t.elapsed());
    assert!(s.log().contains("1 connection(s) cut off"), "{}", s.log());
    sound(&s);
}

/// A client that hangs up in the middle of its publish does not leave the
/// store changed and the index not.
#[test]
fn a_client_that_hangs_up_cuts_nothing_in_half() {
    use std::io::Write;
    let mut s = Server::start(&[]);
    let seed = Seed::generate();
    for i in 0..60u64 {
        let text = vec![b'a'; 100_000];
        let d = build::Draft { text: &text, meta: meta_for("text", None), findings: vec![] };
        let body = build::prepare_publish(&seed, i, None, &d, now()).unwrap().body.encode();
        let mut c = std::net::TcpStream::connect(s.base.trim_start_matches("http://")).unwrap();
        write!(c, "POST /api/v1/publish HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n", body.len()).unwrap();
        c.write_all(&body).unwrap();
        std::thread::sleep(Duration::from_micros(150 * i));
        drop(c);
    }
    tell(&s);
    assert_eq!(ended(&mut s).code(), Some(0));
    assert!(s.count("SELECT count(*) FROM pins") > 0);
    sound(&s);
}
