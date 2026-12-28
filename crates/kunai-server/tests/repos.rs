//! Repositories on a real kunai-server in-process: staged uploads, tree
//! publishes, reference counting that follows links, unpinning, plans and
//! accounts. With KUNAI_TEST_KUBO set, Kubo pins are checked too.
//!
//! Longer than 1,000 lines on purpose: each file of tests is a program of its own
//! to link and has its helpers here, and the gates name tests by their file.

use kunai_cli::Instance;
use kunai_cli::repo::{self, FileNode, TreeDraft};
use kunai_core::access::Access;
use kunai_core::cids::Cid;
use kunai_core::fetch::{self, Source};
use kunai_core::keys::NodeKey;
use kunai_core::keys::Seed;
use kunai_core::links;
use kunai_core::pinid::PinId;
use kunai_core::tree;
use kunai_server::{AppState, Config};
use std::collections::{BTreeMap, HashSet};
use std::sync::OnceLock;

struct Srv {
    base: String,
    cfg: Config,
    state: AppState,
    _dir: tempfile::TempDir,
    _turn: Option<Turn>,
}

fn config_dir() {
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    let d = DIR.get_or_init(|| tempfile::tempdir().unwrap());
    // SAFETY: the same value every time, set before any request.
    unsafe { std::env::set_var("KUNAI_CONFIG_DIR", d.path()) };
}

/// Every server in this file shares the one Kubo that KUNAI_TEST_KUBO names,
/// and one server's garbage collection there deletes blocks another has put
/// but not pinned yet. An instance has its node to itself, so tests that use
/// Kubo take turns; without it they run side by side.
struct Turn(#[expect(dead_code, reason = "held until it is dropped")] std::sync::MutexGuard<'static, ()>);

thread_local!(static MY_TURN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

/// `None` without Kubo, and for a second server of the test whose turn it is.
fn turn() -> Option<Turn> {
    static KUBO: std::sync::Mutex<()> = std::sync::Mutex::new(());
    if std::env::var_os("KUNAI_TEST_KUBO").is_none() || MY_TURN.get() {
        return None;
    }
    let guard = KUBO.lock().unwrap_or_else(|e| e.into_inner());
    MY_TURN.set(true);
    Some(Turn(guard))
}

impl Drop for Turn {
    fn drop(&mut self) {
        MY_TURN.set(false);
    }
}

fn start(tweak: impl FnOnce(&mut Config)) -> Srv {
    let _turn = turn();
    config_dir();
    let _ = tracing_subscriber::fmt().with_test_writer().with_max_level(tracing::Level::WARN).try_init();
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::for_tests(dir.path().to_str().unwrap(), std::env::var("KUNAI_TEST_KUBO").ok());
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    cfg.public_url = base.clone();
    tweak(&mut cfg);
    let c = cfg.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async move {
            let st = AppState::open(c).await.unwrap();
            tx.send(st.clone()).unwrap();
            let l = tokio::net::TcpListener::from_std(l).unwrap();
            kunai_server::serve(l, st).await.unwrap();
        });
    });
    let state = rx.recv().unwrap();
    Srv { base, cfg, state, _dir: dir, _turn }
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Runtime::new().unwrap()
}

fn kubo() -> Option<kunai_server::kubo::Kubo> {
    std::env::var("KUNAI_TEST_KUBO").ok().map(|u| kunai_server::kubo::Kubo::new(&u, true))
}

fn no_progress(_: usize, _: usize, _: u64, _: u64) {}

/// Bytes that do not compress: limits and sizes count what is stored.
fn noise(n: usize, tag: u32) -> Vec<u8> {
    let mut x = u64::from(tag) * 2 + 0x9e37_79b9_7f4a_7c15;
    let mut step = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 32) as u32
    };
    std::iter::repeat_with(|| step().to_le_bytes()).flatten().take(n).collect()
}

/// A repository: `dirs` × `subs` directories of `per` small text files,
/// a chunked binary file, an executable and a symlink.
fn sample(dirs: usize, subs: usize, per: usize, tag: &str) -> BTreeMap<String, FileNode> {
    let mut m = BTreeMap::new();
    for d in 0..dirs {
        for s in 0..subs {
            for f in 0..per {
                let data = format!("{tag} file {d}/{s}/{f}\n").into_bytes();
                m.insert(format!("d{d}/s{s}/f{f}.txt"), FileNode::File { data, exec: false });
            }
        }
    }
    let big = noise(2 * (1 << 20) + 12345, 0);
    m.insert("assets/big.bin".into(), FileNode::File { data: big, exec: false });
    m.insert("bin/run.sh".into(), FileNode::File { data: b"#!/bin/sh\necho hi\n".to_vec(), exec: true });
    m.insert("latest".into(), FileNode::Symlink(b"d0/s0/f0.txt".to_vec()));
    m
}

fn draft(files: &BTreeMap<String, FileNode>, root: &NodeKey) -> TreeDraft {
    repo::build_files(files, root).unwrap()
}

/// The root key of a pin this seed made.
fn key(seed: &Seed, pin: &PinId) -> NodeKey {
    seed.root_key(kunai_cli::index_of(seed, pin).unwrap(), 0).squeezing(true)
}

/// The key of a path under `k`, all of one epoch.
fn below(k: &NodeKey, path: &str) -> NodeKey {
    path.split('/').fold(k.clone(), |k, name| k.child(name, 0))
}

/// A share link to the whole pin, without the instance's address.
fn share(inst: &Instance, seed: &Seed, pin: &PinId) -> String {
    let l = kunai_cli::share::create(inst, seed, pin, &Default::default()).unwrap().link;
    l[inst.base.len()..].to_string()
}

fn publish_new(inst: &Instance, seed: &Seed, files: &BTreeMap<String, FileNode>, account: bool) -> anyhow::Result<repo::TreePublished> {
    repo::publish_tree_new(inst, seed, Some("repo".into()), account, &|k| Ok(draft(files, k)), &no_progress)
}

fn update(inst: &Instance, seed: &Seed, pin: &PinId, files: &BTreeMap<String, FileNode>) -> anyhow::Result<repo::TreePublished> {
    repo::update_tree(inst, seed, pin, Some("repo".into()), &|k, _| Ok(draft(files, k)), &no_progress)
}

/// Read one file of the latest (or `n`th) version through the instance's
/// block API with the owner's key, verifying every block from the signed root.
fn read(inst: &Instance, seed: &Seed, pin: &PinId, n: Option<u64>, path: &str) -> anyhow::Result<Vec<u8>> {
    let which = n.map_or(fetch::Which::Latest, fetch::Which::Number);
    let at = fetch::at(inst, pin, which, kunai_cli::now())?;
    let access = Access::Owner { seed: seed.clone(), index: kunai_cli::index_of(seed, pin)? };
    let mut src = |c: &Cid| inst.block(c);
    let f = access.find(&mut src, &at.version, path)?.unwrap();
    Ok(tree::read_file(&mut src, &f.child)?)
}

fn stored(srv: &Srv, cid: &str) -> bool {
    rt().block_on(kunai_server::store::Store::open_for_tests(&srv.cfg).unwrap().get_block(cid)).unwrap().is_some()
}

fn db(srv: &Srv) -> kunai_server::db::Db {
    kunai_server::db::Db::open(&format!("{}/kunai.db", srv.cfg.data)).unwrap()
}

fn q(srv: &Srv, sql: &str, p: &str) -> i64 {
    db(srv).conn().query_row(sql, [p], |r| r.get(0)).unwrap()
}

/// Run the garbage collector to the end.
fn gc(srv: &Srv) {
    rt().block_on(async { while kunai_server::gc::run(&srv.state, 100_000).await.unwrap() {} });
}

/// Have Kubo told everything.
fn collect(srv: &Srv) {
    rt().block_on(kunai_server::kubo_queue::settle(&srv.state)).unwrap();
}

fn all_cids(d: &TreeDraft) -> HashSet<String> {
    d.blocks.keys().map(|c| c.to_string()).collect()
}

fn counters(srv: &Srv) -> (u64, u64, u64) {
    srv.state.store.counters.get()
}

/// A new version uploads, writes and reads only the changed blocks and
/// the trees above them; unpinning a middle version deletes only the
/// blocks no other version uses; unpinning the pin deletes the rest.
#[test]
fn versions_cost_what_changed() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let mut files = sample(8, 5, 10, "v1"); // 400 small files
    let p1 = publish_new(&inst, &seed, &files, false).unwrap();
    let pin = PinId::parse(&p1.published.pin).unwrap();
    let k = key(&seed, &pin);
    let d1 = draft(&files, &k);
    assert_eq!(p1.sent.blocks, d1.blocks.len(), "a new pin uploads everything");
    assert_eq!(p1.summary.files, 403);
    assert_eq!(read(&inst, &seed, &pin, None, "d3/s2/f7.txt").unwrap(), b"v1 file 3/2/7\n");
    assert_eq!(read(&inst, &seed, &pin, None, "assets/big.bin").unwrap().len(), 2 * (1 << 20) + 12345);
    let info = inst.pin_info(&pin).unwrap();
    assert_eq!(info["versions"][0]["tree"], true);
    assert_eq!(info["versions"][0]["files"], 403);

    // Version 2: one file changes. Four blocks are new: the file, its two
    // directories and the root.
    files.insert("d3/s2/f7.txt".into(), FileNode::File { data: b"changed, in this test alone\n".to_vec(), exec: false });
    let d2 = draft(&files, &k);
    let (r0, w0, _) = counters(&srv);
    let rows0 = q(&srv, "SELECT count(*) FROM held WHERE pin = ?1", &pin.to_string());
    let head1 = inst.pin_info(&pin).unwrap()["head"].as_str().unwrap().to_string();
    let p2 = update(&inst, &seed, &pin, &files).unwrap();
    let (r1, w1, _) = counters(&srv);
    // The head record it replaced is refused at once; the background loop
    // deletes the bytes (D119).
    assert!(inst.block(&kunai_core::cids::parse(&head1).unwrap()).is_err(), "the old head is still served");
    assert!(stored(&srv, &head1));
    assert_eq!(p2.sent.blocks, 4, "only the changed file and the trees above it are uploaded");
    assert!(p2.sent.asked <= 4 + 3 * 15, "the client asked about {} blocks", p2.sent.asked);
    // Writes: 4 staged blocks (one pack, where there are packs), the version
    // record and the head record.
    assert_eq!(w1 - w0, if srv.cfg.packs() { 3 } else { 6 }, "server writes");
    // Reads: the 4 new blocks and the previous version record: a fixed
    // handful.
    // (and, with Kubo, the 4 new blocks and the two new records again, for
    // the import that follows the answer).
    // The client's own reads of the head and version records through the
    // block API count here too.
    assert!(r1 - r0 <= 14, "the publish read {} blocks", r1 - r0);
    let rows1 = q(&srv, "SELECT count(*) FROM held WHERE pin = ?1", &pin.to_string());
    assert_eq!(rows1 - rows0, 4 + 1, "rows: four blocks and a version record (the new head replaces the old)");
    assert_eq!(read(&inst, &seed, &pin, None, "d3/s2/f7.txt").unwrap(), b"changed, in this test alone\n");
    assert_eq!(read(&inst, &seed, &pin, Some(1), "d3/s2/f7.txt").unwrap(), b"v1 file 3/2/7\n");

    // Version 3: the same file changes again, so version 2's copy of it
    // and of the trees above it is used by no other version.
    files.insert("d3/s2/f7.txt".into(), FileNode::File { data: b"third\n".to_vec(), exec: false });
    let d3 = draft(&files, &k);
    update(&inst, &seed, &pin, &files).unwrap();

    // Unpin version 2 (the middle one): only blocks no other version uses go.
    let only_v2: HashSet<String> = all_cids(&d2).into_iter().filter(|c| !all_cids(&d1).contains(c) && !all_cids(&d3).contains(c)).collect();
    assert_eq!(only_v2.len(), 4);
    // First what the two updates left to delete: the heads they replaced.
    let (_, _, x0) = counters(&srv);
    gc(&srv);
    let (r0, _, x1) = counters(&srv);
    assert_eq!(x1 - x0, 2, "one replaced head record per update");
    assert!(!stored(&srv, &head1));
    let x0 = x1;
    kunai_cli::unpin(&inst, &seed, &pin, Some(2)).unwrap();
    gc(&srv);
    let (r1, _, x1) = counters(&srv);
    let pack = u64::from(srv.cfg.packs()); // which has nothing left in it
    assert_eq!(x1 - x0, 4 + pack, "deleted exactly the blocks only version 2 used");
    assert!(r1 - r0 <= 8, "the unpin read {} blocks", r1 - r0);
    for c in &only_v2 {
        assert!(!stored(&srv, c), "{c} should be gone");
    }
    for c in all_cids(&d1).union(&all_cids(&d3)) {
        assert!(stored(&srv, c), "{c} is still used");
    }
    assert_eq!(read(&inst, &seed, &pin, Some(1), "d3/s2/f7.txt").unwrap(), b"v1 file 3/2/7\n");
    assert!(read(&inst, &seed, &pin, Some(2), "d3/s2/f7.txt").is_err(), "version 2 is gone");
    assert_eq!(read(&inst, &seed, &pin, None, "d3/s2/f7.txt").unwrap(), b"third\n");
    if let Some(k) = kubo() {
        collect(&srv);
        rt().block_on(async {
            assert_eq!(k.pin_type(&d3.root.cid.to_string()).await.unwrap().as_deref(), Some("direct"));
            assert_eq!(k.pin_type(&d2.root.cid.to_string()).await.unwrap(), None, "version 2's root is unpinned");
            for c in &only_v2 {
                assert!(!k.has_block(c).await, "{c} removed from Kubo");
            }
            assert!(!k.has_block(&d1.root.cid.to_string()).await, "only what a branch points at is announced");
        });
    }

    // The whole pin: every block goes; usage drops to nothing.
    kunai_cli::unpin(&inst, &seed, &pin, None).unwrap();
    gc(&srv);
    for c in all_cids(&d1).union(&all_cids(&d3)) {
        assert!(!stored(&srv, c), "{c} should be gone");
    }
    assert_eq!(q(&srv, "SELECT count(*) FROM held WHERE pin = ?1", &pin.to_string()), 0);
    assert_eq!(q(&srv, "SELECT count(*) FROM usage WHERE pin = ?1", &pin.to_string()), 0);
    assert_eq!(q(&srv, "SELECT count(*) FROM gc_queue WHERE pin = ?1", &pin.to_string()), 0);
    if let Some(k) = kubo() {
        collect(&srv);
        rt().block_on(async {
            assert_eq!(k.pin_type(&d1.root.cid.to_string()).await.unwrap(), None);
            assert!(!k.has_block(&d1.root.cid.to_string()).await);
        });
    }
}

/// Two pins of the same files share no block: each has its own keys, so
/// nothing on the server says they hold the same thing. A pin cannot
/// publish blocks it did not upload, and one pin's unpin leaves the other
/// whole.
#[test]
fn the_same_files_in_two_pins() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let (a, b) = (Seed::generate(), Seed::generate());
    let files = sample(4, 4, 8, "shared");
    let pa = publish_new(&inst, &a, &files, false).unwrap();
    let pb = publish_new(&inst, &b, &files, false).unwrap();
    let (pin_a, pin_b) = (PinId::parse(&pa.published.pin).unwrap(), PinId::parse(&pb.published.pin).unwrap());
    let (da, d) = (draft(&files, &key(&a, &pin_a)), draft(&files, &key(&b, &pin_b)));
    assert_eq!(pb.sent.blocks, d.blocks.len(), "the second pin uploads everything too");
    assert!(all_cids(&da).is_disjoint(&all_cids(&d)));
    assert_eq!(q(&srv, "SELECT count(*) FROM held WHERE pin = ?1 AND cid IN (SELECT cid FROM held WHERE pin != ?1)", &pin_a.to_string()), 0);
    assert_eq!(q(&srv, "SELECT count(*) FROM held WHERE size IS NULL AND pin != ?1", ""), 0, "every held block has its size");
    assert_eq!(q(&srv, "SELECT count(*) FROM staged WHERE pin != ?1", ""), 0, "publishing used up the staged blocks");

    // A third pin names the same root without uploading: refused, and the
    // error says nothing about who holds the blocks.
    let c = Seed::generate();
    let mut root = d.root.clone();
    root.key = c.root_key(0, 0).squeezing(true);
    let p = kunai_core::build::prepare_publish_tree(&c, 0, None, &root, None, &[], kunai_cli::now()).unwrap();
    let e = format!("{:?}", inst.publish(&p).unwrap_err());
    assert!(e.contains("not staged for this pin"), "{e}");
    let (held, staged) = inst.have(&c, 0, &d.blocks.keys().copied().collect::<Vec<_>>()).unwrap();
    assert!(held.is_empty() && staged.is_empty(), "have answers for this pin only");

    // Unpin A entirely: A's blocks go, B is untouched.
    kunai_cli::unpin(&inst, &a, &pin_a, None).unwrap();
    gc(&srv);
    for c in all_cids(&da) {
        assert!(!stored(&srv, &c), "{c} was A's");
    }
    for c in all_cids(&d) {
        assert!(stored(&srv, &c), "{c} is still B's");
    }
    assert_eq!(read(&inst, &b, &pin_b, None, "d2/s3/f5.txt").unwrap(), b"shared file 2/3/5\n");
    assert_eq!(read(&inst, &b, &pin_b, None, "assets/big.bin").unwrap().len(), 2 * (1 << 20) + 12345);
    // Versions of one pin share subtrees: unpinning version 1 of B after
    // an update keeps everything version 2 still uses.
    let mut f2 = files.clone();
    f2.remove("d1/s1/f1.txt");
    let d2 = draft(&f2, &key(&b, &pin_b));
    update(&inst, &b, &pin_b, &f2).unwrap();
    kunai_cli::unpin(&inst, &b, &pin_b, Some(1)).unwrap();
    gc(&srv);
    for c in all_cids(&d2) {
        assert!(stored(&srv, &c), "{c} is used by version 2");
    }
    let gone: Vec<_> = all_cids(&d).difference(&all_cids(&d2)).cloned().collect();
    assert_eq!(gone.len(), 4, "file, two directories, root");
    for c in &gone {
        assert!(!stored(&srv, c), "{c} was only version 1's");
    }
}

/// Once the unpin of a large pin has answered, the store holds none of its
/// blocks: what a public address of the store serves has stopped (D225).
#[test]
fn a_large_pin_is_gone_when_its_unpin_answers() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let files: BTreeMap<String, FileNode> =
        (0..7000).map(|i| (format!("f{i}.txt"), FileNode::File { data: format!("{i}\n").into_bytes(), exec: false })).collect();
    let p = publish_new(&inst, &seed, &files, false).unwrap();
    let held = || -> u64 { srv.state.db.conn().query_row("SELECT count(*) FROM held WHERE pin = ?1", [&p.published.pin], |r| r.get(0)).unwrap() };
    assert!(held() > 7000);
    kunai_cli::unpin(&inst, &seed, &PinId::parse(&p.published.pin).unwrap(), None).unwrap();
    let waiting: u64 = srv.state.db.conn().query_row("SELECT count(*) FROM gc_blocks", [], |r| r.get(0)).unwrap();
    assert_eq!((held(), waiting), (0, 0), "blocks still to be deleted after the answer");
}

/// An unpin does not answer for what others removed: it waited for every
/// release in the queue, up to 20 seconds (D258).
#[test]
fn an_unpin_waits_for_its_own_blocks_alone() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let files = BTreeMap::from([("a.txt".to_string(), FileNode::File { data: b"mine".to_vec(), exec: false })]);
    let p = publish_new(&inst, &seed, &files, false).unwrap();
    let count = |sql: &str| -> u64 { srv.state.db.conn().query_row(sql, [], |r| r.get(0)).unwrap() };
    {
        let mut c = srv.state.db.conn();
        let tx = c.transaction().unwrap();
        for i in 0..5000 {
            tx.execute("INSERT INTO gc_queue (pin, cid, op) VALUES ('another', ?1, 'dec')", [format!("c{i}")]).unwrap();
        }
        tx.commit().unwrap();
    }
    let pin = PinId::parse(&p.published.pin).unwrap();
    kunai_cli::unpin(&inst, &seed, &pin, None).unwrap();
    assert_eq!((count("SELECT count(*) FROM held"), count("SELECT count(*) FROM gc_blocks")), (0, 0), "its own blocks have gone");
    assert_eq!(count("SELECT count(*) FROM gc_queue"), 5000, "the others' releases were waited for");
}

/// Many unpins at once share the work of deleting. Each still answers only
/// when its own blocks have left the store.
#[test]
fn unpins_at_once_each_wait_for_their_blocks() {
    let srv = start(|_| {});
    let seeds: Vec<Seed> = (0..24).map(|_| Seed::generate()).collect();
    // Asked of the store itself, which may be a local one or an S3 one, on
    // connections that no other runtime has made or uses.
    let (asks, store) = (rt(), kunai_server::store::Store::open_for_tests(&srv.state.cfg).unwrap());
    let there = |cid: &str| asks.block_on(store.get_block(cid)).unwrap().is_some();
    std::thread::scope(|t| {
        for (i, seed) in seeds.iter().enumerate() {
            let (srv, there) = (&srv, &there);
            t.spawn(move || {
                let inst = Instance::new(&srv.base);
                for round in 0..4 {
                    let files = BTreeMap::from([("a.txt".to_string(), FileNode::File { data: format!("{i} {round}").into_bytes(), exec: false })]);
                    let p = publish_new(&inst, seed, &files, false).unwrap();
                    let pin = PinId::parse(&p.published.pin).unwrap();
                    let c = srv.state.db.read();
                    let held: Vec<String> = c
                        .prepare("SELECT cid FROM held WHERE pin = ?1")
                        .unwrap()
                        .query_map([pin.to_string()], |r| r.get(0))
                        .unwrap()
                        .map(|r| r.unwrap())
                        .collect();
                    drop(c);
                    assert!(held.len() >= 3 && held.iter().all(|c| there(c)), "{held:?}");
                    kunai_cli::unpin(&inst, seed, &pin, None).unwrap();
                    let left: Vec<_> = held.iter().filter(|c| there(c)).collect();
                    assert!(left.is_empty(), "the unpin answered and {left:?} are still in the store");
                }
            });
        }
    });
    let count = |sql: &str| -> u64 { srv.state.db.read().query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!((count("SELECT count(*) FROM gc_queue"), count("SELECT count(*) FROM gc_blocks")), (0, 0));
}

fn plans_file(dir: &std::path::Path) -> String {
    let p = dir.join("plans.toml");
    std::fs::write(
        &p,
        r#"default = "small"
[plans.small]
file_size = "3 MiB"
files_per_version = 60
bytes_per_version = "4 MiB"
live_bytes_per_pin = "1 MiB"
live_bytes_per_account = "2 MiB"
upload_burst = "64 MiB"
upload_per_hour = "64 MiB"

[plans.big]
"#,
    )
    .unwrap();
    p.to_str().unwrap().to_string()
}

/// Limits name the limit, the plan and the usage; an account's plan
/// applies to its linked pins; a downgrade makes a pin read-only without
/// deleting anything or blocking reads and unpins.
#[test]
fn plans_limits_and_downgrade() {
    let pdir = tempfile::tempdir().unwrap();
    let plans = plans_file(pdir.path());
    let srv = start(|c| c.plans = Some(plans.clone()));
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let account = seed.profile_key().pin_id().to_string();

    // Too many files for the default plan: the CLI refuses before uploading.
    let files = sample(2, 2, 20, "plan"); // 83 files
    let e = publish_new(&inst, &seed, &files, false).unwrap_err().to_string();
    assert!(e.contains("small plan's files_per_version limit") && e.contains("83 files") && e.contains("allows 60"), "{e}");
    // The server refuses it too, if a client skips the check. (Without the
    // large file, which would not even be staged: see below.)
    let idx = 900;
    let many: BTreeMap<_, _> = files.iter().filter(|(p, _)| *p != "assets/big.bin").map(|(p, f)| (p.clone(), f.clone())).collect();
    let d = draft(&many, &seed.root_key(idx, 0).squeezing(true));
    let blocks: Vec<(Cid, Vec<u8>)> = d.blocks.iter().map(|(c, b)| (*c, b.clone())).collect();
    for chunk in blocks.chunks(32) {
        inst.stage(&seed, idx, chunk).unwrap();
    }
    let p = kunai_core::build::prepare_publish_tree(&seed, idx, None, &d.root, None, &[], kunai_cli::now()).unwrap();
    let e = format!("{:?}", inst.publish(&p).unwrap_err());
    assert!(e.contains("403") && e.contains("82 files") && e.contains("small plan allows 60 files per version"), "{e}");

    // Linked to an account on the big plan, the same repository goes in.
    rt().block_on(kunai_server::admin::plan_set(srv.cfg.clone(), &account, "big")).unwrap();
    let p = publish_new(&inst, &seed, &files, true).unwrap();
    let pin = PinId::parse(&p.published.pin).unwrap();
    let u = repo::account(&inst, &seed).unwrap();
    assert_eq!((u["kind"].as_str(), u["plan"].as_str(), u["usage"]["pins"].as_u64()), (Some("account"), Some("big"), Some(1)), "{u}");
    let pu = inst.usage(&seed, Some(kunai_cli::index_of(&seed, &pin).unwrap())).unwrap();
    assert_eq!(pu["plan"], "big");
    assert!(pu["usage"]["bytes"].as_u64().unwrap() > 2 << 20, "{pu}");

    // Downgrade: over live_bytes_per_pin, so the pin is read-only.
    rt().block_on(kunai_server::admin::plan_set(srv.cfg.clone(), &account, "small")).unwrap();
    let pu = inst.usage(&seed, Some(kunai_cli::index_of(&seed, &pin).unwrap())).unwrap();
    assert_eq!(pu["read_only"], true, "{pu}");
    let mut f2 = files.clone();
    f2.retain(|k, _| !k.starts_with("d1/"));
    let e = update(&inst, &seed, &pin, &f2).unwrap_err().to_string();
    assert!(e.contains("small plan allows 1 MiB per pin") && e.contains("live_bytes_per_pin"), "{e}");
    // Skipping the client's check: the server refuses with the same reason.
    let d2 = draft(&f2, &key(&seed, &pin));
    let (st, _, _) = fetch::latest(&inst, &pin, kunai_cli::now()).unwrap();
    let i = kunai_cli::index_of(&seed, &pin).unwrap();
    let (need, _) = repo::missing(&inst, &seed, i, &d2.root.cid, &d2.blocks).unwrap();
    let stage = || repo::stage_all(&inst, &seed, i, &need, &d2.blocks, &inst.usage(&seed, Some(i)).unwrap(), &no_progress);
    let e = format!("{:#}", stage().unwrap_err());
    assert!(e.contains("403") && e.contains("live_bytes_per_pin"), "not even staged: {e}");
    // Blocks that were staged before the downgrade are refused at publish.
    let plan = |p: &str| rt().block_on(kunai_server::admin::plan_set(srv.cfg.clone(), &account, p)).unwrap();
    plan("big");
    stage().unwrap();
    plan("small");
    let p = kunai_core::build::prepare_publish_tree(&seed, i, Some(&st), &d2.root, None, &[], kunai_cli::now()).unwrap();
    let e = format!("{:?}", inst.publish(&p).unwrap_err());
    assert!(e.contains("read-only") && e.contains("reading, unpinning and unsharing still work"), "{e}");
    // Nothing was deleted, reads work, unpinning works.
    assert_eq!(read(&inst, &seed, &pin, None, "d1/s1/f3.txt").unwrap(), b"plan file 1/1/3\n");
    // Unpinning the pin's only version brings it under the limit... but
    // the pin would then have no live version; instead move it back up.
    rt().block_on(kunai_server::admin::plan_set(srv.cfg.clone(), &account, "big")).unwrap();
    update(&inst, &seed, &pin, &f2).unwrap();
    // Unlinking would put the pin back on the default plan, where it is
    // over the per-pin limit: refused (session 2, milestone 0), and the
    // pin stays on the account's plan.
    let e = repo::claim(&inst, &seed, &pin, "unclaim").unwrap_err().to_string();
    assert!(e.contains("small plan") && e.contains("keep it linked"), "{e}");
    kunai_cli::unpin(&inst, &seed, &pin, Some(1)).unwrap();
    gc(&srv);
    let pu = inst.usage(&seed, Some(i)).unwrap();
    assert_eq!(pu["plan"], "big");
    assert_eq!(pu["account"]["id"], account.as_str());
}

/// Staging is signed for this instance, counts against budgets, and
/// expires; a block staged by one pin is not usable by another.
#[test]
fn staging_rules() {
    let pdir = tempfile::tempdir().unwrap();
    let p = pdir.path().join("plans.toml");
    std::fs::write(&p, "default = \"tight\"\n[plans.tight]\nupload_burst = \"1 MiB\"\nupload_per_hour = \"1 KiB\"\n").unwrap();
    let plans = p.to_str().unwrap().to_string();
    let srv = start(|c| {
        c.plans = Some(plans.clone());
        c.staged_ttl_secs = 0;
    });
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let (c1, b1) = tree::build_file("a.txt", b"hello\n", false, &NodeKey::new([2; 32], 0, [1; 32])).unwrap();
    let blocks: Vec<(Cid, Vec<u8>)> = b1.clone();

    // Signed for another instance: refused.
    let other = Instance::new("http://other.example");
    let body = kunai_core::build::prepare_stage(&seed, 0, &other.base, &blocks, kunai_cli::now()).unwrap();
    let r = reqwest::blocking::Client::new().post(format!("{}/api/v1/stage", srv.base)).body(body.encode()).send().unwrap();
    assert_eq!(r.status(), 400);
    assert!(r.text().unwrap().contains("signed for"));
    // A block whose bytes do not match its CID: refused.
    let mut bad = blocks.clone();
    bad[0].1 = b"other".to_vec();
    assert!(inst.stage(&seed, 0, &bad).is_err());

    // Staged, then expired: deleted, and a publish naming it is refused.
    inst.stage(&seed, 0, &blocks).unwrap();
    assert!(stored(&srv, &c1.cid.to_string()));
    let (_, staged) = inst.have(&seed, 0, &[c1.cid]).unwrap();
    assert!(staged.contains(&c1.cid));
    std::thread::sleep(std::time::Duration::from_millis(1100));
    rt().block_on(async {
        kunai_server::gc::expire_staged(&srv.state).await.unwrap();
    });
    gc(&srv);
    assert!(!stored(&srv, &c1.cid.to_string()), "expired staged block deleted");
    let (_, staged) = inst.have(&seed, 0, &[c1.cid]).unwrap();
    assert!(staged.is_empty());

    // The plan's upload budget: 1 MiB at once.
    let (_, big) = tree::build_file("big", &vec![7u8; 900 << 10], false, &NodeKey::new([2; 32], 0, [1; 32])).unwrap();
    inst.stage(&seed, 1, &big).unwrap();
    let (_, big2) = tree::build_file("big", &vec![8u8; 900 << 10], false, &NodeKey::new([2; 32], 0, [1; 32])).unwrap();
    let e = inst.stage(&seed, 1, &big2).unwrap_err().to_string();
    assert!(e.contains("upload budget on the tight plan"), "{e}");
    // The refusal says how long the budget takes to refill: hours, here.
    let body = kunai_core::build::prepare_stage(&seed, 1, &srv.base, &big2, kunai_cli::now()).unwrap().encode();
    let r = reqwest::blocking::Client::new().post(format!("{}/api/v1/stage", srv.base)).body(body).send().unwrap();
    assert_eq!(r.status(), 429);
    let wait: u64 = r.headers().get("retry-after").expect("Retry-After").to_str().unwrap().parse().unwrap();
    assert!(wait > 700 * 3600 && wait < 800 * 3600, "{wait}");
}

/// A repository round-trips for its owner and for nobody else, and no file
/// name reaches the server's index or block store in the clear.
#[test]
fn names_are_never_stored_in_the_clear() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let mut files = sample(3, 2, 5, "secret");
    files.insert("zebra-unicorn-name.md".into(), FileNode::File { data: b"private notes\n".to_vec(), exec: false });
    let p = publish_new(&inst, &seed, &files, false).unwrap();
    let pin = PinId::parse(&p.published.pin).unwrap();
    assert_eq!(read(&inst, &seed, &pin, None, "zebra-unicorn-name.md").unwrap(), b"private notes\n");
    let at = fetch::at(&inst, &pin, fetch::Which::Latest, kunai_cli::now()).unwrap();
    let other = Access::Owner { seed: Seed::generate(), index: kunai_cli::index_of(&seed, &pin).unwrap() };
    assert!(other.find(&mut |c: &Cid| inst.block(c), &at.version, "zebra-unicorn-name.md").is_err(), "another seed opens nothing");
    let usage = inst.usage(&seed, Some(kunai_cli::index_of(&seed, &pin).unwrap())).unwrap();
    assert!(usage["usage"]["bytes"].as_u64().unwrap() > 2 << 20);

    let change = vec![("d0/s0/f0.txt".to_string(), Some(FileNode::File { data: b"after\n".to_vec(), exec: false }))];
    let p2 = repo::apply_changes(&inst, &seed, &pin, None, &change, &no_progress).unwrap();
    assert_eq!(p2.sent.blocks, 4, "unchanged blocks are not uploaded again");
    assert_eq!(read(&inst, &seed, &pin, None, "d0/s0/f0.txt").unwrap(), b"after\n");
    assert_eq!(read(&inst, &seed, &pin, None, "d2/s1/f4.txt").unwrap(), b"secret file 2/1/4\n");

    // No name or path in the clear anywhere on the server's disk.
    let mut hits = vec![];
    for e in walk(std::path::Path::new(&srv.cfg.data)) {
        let b = std::fs::read(&e).unwrap_or_default();
        if b.windows(18).any(|w| w == b"zebra-unicorn-name") {
            hits.push(e);
        }
    }
    assert!(hits.is_empty(), "file name found in {hits:?}");
}

fn walk(d: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = vec![];
    for e in std::fs::read_dir(d).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

/// Reindex rebuilds a repository's held blocks with the same counts;
/// backup and restore carry them; deny of a version stops what only it
/// uses.
#[test]
fn reindex_backup_and_deny_handle_trees() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let mut files = sample(3, 3, 6, "ops");
    let p = publish_new(&inst, &seed, &files, false).unwrap();
    let pin = PinId::parse(&p.published.pin).unwrap();
    let k = key(&seed, &pin);
    files.insert("d1/s1/f1.txt".into(), FileNode::File { data: b"two\n".to_vec(), exec: false });
    update(&inst, &seed, &pin, &files).unwrap();
    files.insert("d2/s2/f2.txt".into(), FileNode::File { data: b"three\n".to_vec(), exec: false });
    let d3 = draft(&files, &k);
    update(&inst, &seed, &pin, &files).unwrap();
    kunai_cli::unpin(&inst, &seed, &pin, Some(2)).unwrap();
    gc(&srv);
    let held = || {
        let d = db(&srv);
        let c = d.conn();
        let mut st = c.prepare("SELECT pin, cid, count, data, size FROM held ORDER BY pin, cid").unwrap();
        st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, bool>(3)?, r.get::<_, Option<i64>>(4)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    let before = held();
    let usage_before = q(&srv, "SELECT bytes FROM usage WHERE pin = ?1", &pin.to_string());
    db(&srv).conn().execute_batch("DELETE FROM versions; DELETE FROM held; DELETE FROM usage; DELETE FROM pins;").unwrap();
    rt().block_on(kunai_server::admin::reindex(srv.cfg.clone())).unwrap();
    assert_eq!(before, held(), "held blocks rebuilt with the same counts");
    assert_eq!(usage_before, q(&srv, "SELECT bytes FROM usage WHERE pin = ?1", &pin.to_string()));
    assert_eq!(read(&inst, &seed, &pin, Some(1), "d1/s1/f1.txt").unwrap(), b"ops file 1/1/1\n");
    assert!(read(&inst, &seed, &pin, Some(2), "d1/s1/f1.txt").is_err(), "version 2 stays removed");

    // Backup and restore into a fresh data directory.
    let bk = tempfile::tempdir().unwrap();
    rt().block_on(kunai_server::admin::backup(srv.cfg.clone(), bk.path().to_str().unwrap())).unwrap();
    let d2 = tempfile::tempdir().unwrap();
    let mut cfg2 = srv.cfg.clone();
    cfg2 = cfg2.at(d2.path().to_str().unwrap());
    rt().block_on(kunai_server::admin::restore(cfg2.clone(), bk.path().to_str().unwrap(), false, false)).unwrap();
    let c2 = cfg2.clone();
    let srv2 = start(move |c| *c = c.clone().at(&c2.data));
    let inst2 = Instance::new(&srv2.base);
    assert_eq!(read(&inst2, &seed, &pin, None, "d2/s2/f2.txt").unwrap(), b"three\n");
    assert_eq!(read(&inst2, &seed, &pin, Some(1), "assets/big.bin").unwrap().len(), 2 * (1 << 20) + 12345);

    // Deny version 3: the blocks only it uses stop being served; blocks
    // version 1 shares are still served for version 1.
    let v1 = fetch::at(&inst, &pin, fetch::Which::Number(1), kunai_cli::now()).unwrap();
    let v3 = inst.pin_info(&pin).unwrap()["version"].as_str().unwrap().to_string();
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &v3, "test")).unwrap();
    assert!(inst.block(&d3.root.cid).is_err(), "the denied version's root is not served");
    let (three, _) = tree::build_file("f2.txt", b"three\n", false, &below(&k, "d2/s2/f2.txt")).unwrap();
    assert!(d3.blocks.contains_key(&three.cid));
    let r = reqwest::blocking::Client::new().get(format!("{}/ipfs/{}", srv.base, three.cid)).send().unwrap();
    assert_eq!(r.status(), 451, "a file only the denied version uses is not served");
    // The pin's address stops with its latest version; version 1's record
    // and blocks are still served to who asks for them.
    let access = Access::Owner { seed: seed.clone(), index: kunai_cli::index_of(&seed, &pin).unwrap() };
    let f = access.find(&mut |c: &Cid| inst.block(c), &v1.version, "d0/s0/f0.txt").unwrap().unwrap();
    assert_eq!(tree::read_file(&mut |c: &Cid| inst.block(c), &f.child).unwrap(), b"ops file 0/0/0\n", "version 1's blocks are still served");
}

/// Read a tar stream: (path, type flag, bytes or link target).
fn untar(b: &[u8]) -> Vec<(String, u8, Vec<u8>)> {
    let mut out = vec![];
    let (mut i, mut long_name, mut long_link): (usize, Option<String>, Option<String>) = (0, None, None);
    let field = |h: &[u8], a: usize, n: usize| -> String { String::from_utf8_lossy(&h[a..a + n]).trim_end_matches('\0').to_string() };
    while i + 512 <= b.len() {
        let h = &b[i..i + 512];
        if h.iter().all(|&x| x == 0) {
            break;
        }
        let sum: u32 = h.iter().enumerate().map(|(j, &x)| if (148..156).contains(&j) { 32 } else { x as u32 }).sum();
        assert_eq!(u32::from_str_radix(field(h, 148, 6).trim(), 8).unwrap(), sum, "tar header checksum");
        let size = u64::from_str_radix(field(h, 124, 11).trim(), 8).unwrap() as usize;
        let kind = h[156];
        let data = b[i + 512..i + 512 + size].to_vec();
        i += 512 + size.div_ceil(512) * 512;
        match kind {
            b'L' => long_name = Some(String::from_utf8(data).unwrap().trim_end_matches('\0').to_string()),
            b'K' => long_link = Some(String::from_utf8(data).unwrap().trim_end_matches('\0').to_string()),
            _ => {
                let name = long_name.take().unwrap_or_else(|| field(h, 0, 100));
                let link = long_link.take().unwrap_or_else(|| field(h, 157, 100));
                out.push((name, kind, if kind == b'2' { link.into_bytes() } else { data }));
            }
        }
    }
    out
}

/// Paths under a share link: listings, pages, raw files with safe content
/// types and byte ranges, JSON, bundles; no answer may be kept; the pin's
/// own address reads nothing.
#[test]
fn serving_repository_paths() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let mut files = sample(2, 2, 3, "srv");
    let deep = format!("{}/leaf.txt", (0..12).map(|i| format!("directory-number-{i:02}")).collect::<Vec<_>>().join("/"));
    let add = |m: &mut BTreeMap<String, FileNode>, p: &str, d: &[u8]| m.insert(p.into(), FileNode::File { data: d.to_vec(), exec: false });
    add(&mut files, "docs/a b é.md", b"# Notes\n\nHello *there*.\n");
    add(&mut files, "web/page.html", b"<script>alert(1)</script>\n");
    add(&mut files, "web/logo.svg", b"<svg xmlns=\"http://www.w3.org/2000/svg\" onload=\"alert(1)\"/>\n");
    add(&mut files, "web/blob.dat", b"\x00\x01\x02binary\n");
    add(&mut files, &deep, b"deep\n");
    let p = publish_new(&inst, &seed, &files, false).unwrap();
    let pin = p.published.pin.clone();
    let id = PinId::parse(&pin).unwrap();
    let l = share(&inst, &seed, &id);
    let vcid = inst.pin_info(&PinId::parse(&pin).unwrap()).unwrap()["version"].as_str().unwrap().to_string();
    let c = reqwest::blocking::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
    let get = |path: &str, html: bool, range: Option<&str>| {
        let mut r = c.get(format!("{}{path}", srv.base));
        if html {
            r = r.header("accept", "text/html");
        }
        if let Some(x) = range {
            r = r.header("range", x);
        }
        r.send().unwrap()
    };
    let hd = |r: &reqwest::blocking::Response, k: &str| r.headers().get(k).map(|v| v.to_str().unwrap().to_string()).unwrap_or_default();
    let not_public = |r: &reqwest::blocking::Response| {
        assert_eq!((hd(r, "cache-control").as_str(), hd(r, "referrer-policy").as_str()), ("no-store", "no-referrer"));
    };

    // The root: a page for browsers, a plain-text index otherwise.
    let r = get(&l.to_string(), true, None);
    assert_eq!(r.status(), 200);
    assert_eq!(hd(&r, "vary"), "Accept");
    not_public(&r);
    let page = r.text().unwrap();
    assert!(
        page.contains("id=\"listing\"") && page.contains(r#"data-kind="dir" data-name="d0""#) && page.contains(r#"data-kind="symlink" data-name="latest""#),
        "root listing"
    );
    let r = get(&l.to_string(), false, None);
    assert!(hd(&r, "content-type").starts_with("text/plain"));
    let idx = r.text().unwrap();
    assert!(idx.contains("dir\t") && idx.contains("\td0/\n") && idx.contains("symlink\t12\tlatest\n"), "{idx}");
    assert_eq!(get(&format!("{l}/raw"), true, None).text().unwrap(), idx, "raw on a directory is the index");

    // A text file, under every version form.
    for base in [l.clone(), format!("{l}/v/1")] {
        let r = get(&format!("{base}/raw/d1/s0/f2.txt"), false, None);
        assert_eq!(r.status(), 200, "{base}");
        assert_eq!(hd(&r, "content-type"), "text/plain; charset=utf-8");
        assert_eq!(hd(&r, "x-content-type-options"), "nosniff");
        not_public(&r);
        assert_eq!(r.text().unwrap(), "srv file 1/0/2\n");
        let r = get(&format!("{base}/files/d1/s0/f2.txt"), false, None);
        assert_eq!(r.text().unwrap(), "srv file 1/0/2\n", "negotiated: bytes without text/html");
    }
    // Names are percent-encoded in URLs; Markdown renders on the page.
    let r = get(&format!("{l}/files/docs/a%20b%20%C3%A9.md"), true, None);
    assert_eq!(r.status(), 200);
    assert!(r.text().unwrap().contains("<em>there</em>"));
    assert_eq!(get(&format!("{l}/raw/{}", links::encode_path(&deep)), false, None).text().unwrap(), "deep\n");

    // User bytes are never served as something a browser renders or runs.
    for (path, ctype) in
        [("web/page.html", "text/plain; charset=utf-8"), ("web/logo.svg", "text/plain; charset=utf-8"), ("web/blob.dat", "application/octet-stream")]
    {
        for html in [false, true] {
            let r = get(&format!("{l}/raw/{path}"), html, None);
            assert_eq!(hd(&r, "content-type"), ctype, "{path}");
            assert_eq!(hd(&r, "x-content-type-options"), "nosniff");
            assert!(hd(&r, "content-security-policy").contains("default-src 'none'"));
        }
    }
    assert!(hd(&get(&format!("{l}/raw/web/blob.dat"), false, None), "content-disposition").starts_with("attachment; filename=\"blob.dat\""));
    let page = get(&format!("{l}/files/web/page.html"), true, None).text().unwrap();
    assert!(!page.contains("<script>alert") && page.contains("&lt;script&gt;"), "text is escaped on the page");
    assert!(get(&format!("{l}/files/web/blob.dat"), true, None).text().unwrap().contains("id=\"binary\""));

    // A large binary file: streamed whole, or by range across a chunk boundary.
    let big = match &files["assets/big.bin"] {
        FileNode::File { data, .. } => data.clone(),
        _ => unreachable!(),
    };
    let r = get(&format!("{l}/raw/assets/big.bin"), false, None);
    assert_eq!(hd(&r, "content-type"), "application/octet-stream");
    assert!(hd(&r, "content-disposition").starts_with("attachment"));
    assert_eq!(hd(&r, "accept-ranges"), "bytes");
    assert_eq!(r.bytes().unwrap().as_ref(), &big[..]);
    let r = get(&format!("{l}/raw/assets/big.bin"), false, Some("bytes=1048570-1048585"));
    assert_eq!(r.status(), 206);
    assert_eq!(hd(&r, "content-range"), format!("bytes 1048570-1048585/{}", big.len()));
    assert_eq!(r.bytes().unwrap().as_ref(), &big[1048570..1048586]);
    let r = get(&format!("{l}/raw/assets/big.bin"), false, Some("bytes=-10"));
    assert_eq!(r.bytes().unwrap().as_ref(), &big[big.len() - 10..]);
    let r = get(&format!("{l}/raw/d0/s0/f0.txt"), false, Some("bytes=4-7"));
    assert_eq!((r.status().as_u16(), r.text().unwrap()), (206, "file".to_string()));
    let r = get(&format!("{l}/raw/assets/big.bin"), false, Some(&format!("bytes={}-", big.len())));
    assert_eq!(r.status(), 416);
    assert_eq!(hd(&r, "content-range"), format!("bytes */{}", big.len()));

    // JSON listing of one directory, and of one file.
    let j: serde_json::Value = get(&format!("{l}/v/1/ls/d0"), false, None).json().unwrap();
    assert_eq!(j["kind"], "dir");
    let names: Vec<&str> = j["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["s0", "s1"]);
    let j: serde_json::Value = get(&format!("{l}/ls/bin/run.sh"), false, None).json().unwrap();
    assert_eq!((j["kind"].as_str(), j["entry"]["size"].as_u64()), (Some("exec"), Some(18)));
    let j: serde_json::Value = get(&format!("{l}/ls"), false, None).json().unwrap();
    assert!(j["entries"].as_array().unwrap().iter().any(|e| e["name"] == "latest" && e["kind"] == "symlink"));

    // Bundle: every file, mode and symlink, under one directory.
    let r = get(&format!("{l}/v/1/bundle"), false, None);
    assert_eq!(hd(&r, "content-type"), "application/x-tar");
    assert!(hd(&r, "content-disposition").starts_with("attachment"));
    not_public(&r);
    let entries = untar(&r.bytes().unwrap());
    let prefix = format!("{}-v1/", &pin[pin.len() - 8..]);
    let get_e = |p: &str| entries.iter().find(|e| e.0 == format!("{prefix}{p}")).unwrap_or_else(|| panic!("{p} in bundle"));
    assert_eq!(get_e("assets/big.bin").2, big);
    assert_eq!(get_e("d1/s1/f0.txt").2, b"srv file 1/1/0\n");
    assert_eq!(get_e(&deep).2, b"deep\n", "long names use GNU long-name entries");
    assert_eq!((get_e("latest").1, get_e("latest").2.as_slice()), (b'2', &b"d0/s0/f0.txt"[..]));
    assert_eq!(entries.iter().filter(|e| e.1 == b'0').count(), files.len() - 1, "every file but the symlink");

    // Errors: a missing path, a path below a file, paths of a single file.
    assert_eq!(get(&format!("{l}/raw/nope.txt"), false, None).status(), 404);
    assert_eq!(get(&format!("{l}/raw/bin/run.sh/x"), false, None).status(), 404);
    let single = kunai_cli::publish_new(&inst, &seed, b"one file", kunai_core::lang::meta_for("text", None), &[]).unwrap();
    let one = share(&inst, &seed, &PinId::parse(&single.pin).unwrap());
    assert_eq!(get(&format!("{one}/raw/x"), false, None).status(), 404);
    assert_eq!(get(&format!("{one}/bundle"), false, None).status(), 404);

    // A denied file stops being served on every path route.
    let (notes, _) = tree::build_file("a b é.md", b"# Notes\n\nHello *there*.\n", false, &below(&key(&seed, &id), "docs/a b é.md")).unwrap();
    let target = notes.cid.to_string();
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &target, "test")).unwrap();
    assert_eq!(get(&format!("{l}/raw/docs/a%20b%20%C3%A9.md"), false, None).status(), 451);
    assert_eq!(get(&format!("{l}/bundle"), false, None).status(), 200, "the stream starts before the denied block");

    // The pin's own address reads nothing, whatever is asked under it.
    for path in ["", "/raw/d0/s0/f0.txt", "/ls", "/bundle", "/raw", "/v/1/files/d0"] {
        for base in [format!("/p/{pin}"), format!("/v/{vcid}")] {
            for html in [false, true] {
                let r = get(&format!("{base}{path}"), html, None);
                assert_eq!(r.status(), 403, "{base}{path}");
                not_public(&r);
                // These IDs are random, and so are the hashes of the app's files:
                // they can contain "s0".
                let body: String = r
                    .text()
                    .unwrap()
                    .replace(&pin, "")
                    .replace(&vcid, "")
                    .split("sha256-")
                    .map(|p| p.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || "+/=".contains(c)))
                    .collect();
                assert!(body.contains("private") && !body.contains("s0") && !body.contains("f0.txt"), "{body}");
            }
        }
    }
}

/// The `kunai` binary, built on first use.
fn kunai_bin() -> std::path::PathBuf {
    static BIN: OnceLock<std::path::PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let st = std::process::Command::new(cargo).args(["build", "-q", "-p", "kunai-cli", "--bin", "kunai"]).status().unwrap();
        assert!(st.success(), "building the kunai binary");
        let target = std::env::var("CARGO_TARGET_DIR").unwrap_or_else(|_| format!("{}/../../target", env!("CARGO_MANIFEST_DIR")));
        std::path::Path::new(&target).join("debug/kunai")
    })
    .clone()
}

/// Run the CLI with its own key file; Ok(stdout) or Err(stderr).
fn cli(cfg: &std::path::Path, base: &str, args: &[&str]) -> Result<String, String> {
    let out = std::process::Command::new(kunai_bin()).args(["--instance", base]).args(args).env("KUNAI_CONFIG_DIR", cfg).output().unwrap();
    let (o, e) = (String::from_utf8_lossy(&out.stdout).to_string(), String::from_utf8_lossy(&out.stderr).to_string());
    if out.status.success() { Ok(o) } else { Err(e) }
}

/// What a successful run says on standard error.
fn cli_err(cfg: &std::path::Path, base: &str, args: &[&str]) -> String {
    let out = std::process::Command::new(kunai_bin()).args(["--instance", base]).args(args).env("KUNAI_CONFIG_DIR", cfg).output().unwrap();
    let e = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(out.status.success(), "{e}");
    e
}

fn json(s: &str) -> serde_json::Value {
    serde_json::from_str(s).unwrap_or_else(|e| panic!("{e}: {s}"))
}

/// Files of a directory as path -> (kind, bytes, exec), symlinks not followed.
fn snapshot(root: &std::path::Path) -> BTreeMap<String, (char, Vec<u8>, bool)> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;
    let mut m = BTreeMap::new();
    fn rec(root: &std::path::Path, d: &std::path::Path, m: &mut BTreeMap<String, (char, Vec<u8>, bool)>) {
        for e in std::fs::read_dir(d).unwrap() {
            let e = e.unwrap();
            let p = e.path();
            let rel = p.strip_prefix(root).unwrap().to_str().unwrap().to_string();
            let ft = e.file_type().unwrap();
            if ft.is_symlink() {
                m.insert(rel, ('l', std::fs::read_link(&p).unwrap().as_os_str().as_bytes().to_vec(), false));
            } else if ft.is_dir() {
                rec(root, &p, m);
            } else {
                let exec = e.metadata().unwrap().permissions().mode() & 0o111 != 0;
                m.insert(rel, ('f', std::fs::read(&p).unwrap(), exec));
            }
        }
    }
    rec(root, root, &mut m);
    m
}

/// The CLI on directories: publish skips .git and honours .gitignore,
/// update uploads only the change, get -o writes a verified tree, history
/// and diff work per path, secret scanning covers every text file, and an
/// interrupted upload resumes from what was staged.
#[test]
fn cli_publishes_directories() {
    use std::os::unix::fs::PermissionsExt;
    let srv = start(|_| {});
    let b = srv.base.clone();
    let cfg = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("project");
    let w = |p: &str, d: &[u8]| {
        let f = src.join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, d).unwrap();
    };
    w("README.md", b"# Project\n\nSome words.\n");
    w("src/main.rs", b"fn main() {\n    println!(\"one\");\n}\n");
    w("src/lib.rs", b"pub fn f() {}\n");
    w(".gitignore", b"target/\n*.log\n");
    w("target/out.bin", b"build output\n");
    w("debug.log", b"log\n");
    w(".git/config", b"[core]\n");
    w("sub/.gitignore", b"local.txt\n");
    w("sub/local.txt", b"ignored\n");
    w("sub/kept.txt", b"kept\n");
    w("bin/run.sh", b"#!/bin/sh\necho hi\n");
    std::fs::set_permissions(src.join("bin/run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let big: Vec<u8> = (0..3 * (1 << 20) + 7).map(|i: u32| (i.wrapping_mul(2246822519) >> 11) as u8).collect();
    w("assets/big.bin", &big);
    std::os::unix::fs::symlink("README.md", src.join("readme-link")).unwrap();
    std::fs::create_dir_all(src.join("empty")).unwrap();
    let s = src.to_str().unwrap();

    // Publish: .git, ignored files and empty directories are left out.
    let p = json(&cli(cfg.path(), &b, &["--json", "publish", s, "--title", "proj"]).unwrap());
    let link = p["address"].as_str().unwrap().to_string();
    assert_eq!(p["summary"]["files"], 9, "{p}");
    let listing = cli(cfg.path(), &b, &["get", &link]).unwrap();
    assert!(listing.contains("dir\t") && listing.contains("src/") && !listing.contains("target") && !listing.contains("debug.log"), "{listing}");
    assert!(cli(cfg.path(), &b, &["get", &format!("{link}/files/sub/local.txt")]).is_err(), "sub/.gitignore is honoured");
    assert_eq!(cli(cfg.path(), &b, &["get", &format!("{link}/raw/src/main.rs")]).unwrap(), "fn main() {\n    println!(\"one\");\n}\n");

    // get -o writes the same tree, verified; refuses an existing directory.
    let out = work.path().join("copy");
    cli(cfg.path(), &b, &["get", &link, "-o", out.to_str().unwrap()]).unwrap();
    let (mut want, got) = (snapshot(&src), snapshot(&out));
    want.retain(|k, _| !k.starts_with(".git/") && !k.starts_with("target/") && k != "debug.log" && k != "sub/local.txt");
    assert_eq!(want, got);
    assert!(cli(cfg.path(), &b, &["get", &link, "-o", out.to_str().unwrap()]).unwrap_err().contains("already exists"));
    let one = work.path().join("one-dir");
    cli(cfg.path(), &b, &["get", &format!("{link}/files/src"), "-o", one.to_str().unwrap()]).unwrap();
    assert_eq!(snapshot(&one).keys().collect::<Vec<_>>(), ["lib.rs", "main.rs"]);

    // Update: one file changed, one added, one deleted. Only those files and
    // the directories above them are uploaded.
    w("src/main.rs", b"fn main() {\n    println!(\"two\");\n}\n");
    w("src/new.rs", b"// new\n");
    std::fs::remove_file(src.join("src/lib.rs")).unwrap();
    let u = json(&cli(cfg.path(), &b, &["--json", "update", &link, s]).unwrap());
    assert_eq!(u["sent"]["blocks"], 4, "two files, src/ and the root: {u}");
    assert_eq!(u["summary"]["files"], 9);

    // Per-path history and diff.
    let h = json(&cli(cfg.path(), &b, &["--json", "history", &link, "--path", "src/main.rs"]).unwrap());
    let changes: Vec<&str> = h.as_array().unwrap().iter().map(|e| e["change"].as_str().unwrap()).collect();
    assert_eq!(changes, ["added", "modified"]);
    let h = json(&cli(cfg.path(), &b, &["--json", "history", &format!("{link}/files/src/lib.rs")]).unwrap());
    assert_eq!(h[1]["change"], "deleted");
    let d = json(&cli(cfg.path(), &b, &["--json", "diff", &link]).unwrap());
    let names: Vec<String> = d.as_array().unwrap().iter().map(|e| format!("{} {}", e["change"].as_str().unwrap(), e["path"].as_str().unwrap())).collect();
    assert_eq!(names, ["D src/lib.rs", "M src/main.rs", "A src/new.rs"]);
    assert!(d[1]["hunks"].as_array().unwrap().iter().any(|l| l == "+    println!(\"two\");"), "{d}");
    let d = cli(cfg.path(), &b, &["diff", &link, "--from", "1", "--to", "2", "--path", "assets", "--name-only"]).unwrap();
    assert_eq!(d, "", "nothing changed under assets/");

    // Secrets: every text file is scanned. Nobody else can open the pin, so
    // it is published with a warning that names the place.
    w("config/deep/settings.txt", b"aws = AKIAI44QH8DHBF3KP2XY\n");
    let found = cli_err(cfg.path(), &b, &["publish", s]);
    assert!(found.contains("config/deep/settings.txt:1") && found.contains("--allow-secrets"), "{found}");
    assert!(!found.contains("AKIAI44QH8DHBF3KP2XY"), "a warning never repeats the secret");
    std::fs::remove_dir_all(src.join("config")).unwrap();

    // --include-all publishes ignored files and build output (never .git).
    let p = json(&cli(cfg.path(), &b, &["--json", "publish", s, "--include-all"]).unwrap());
    assert_eq!(p["summary"]["files"], 12, "debug.log, target/out.bin and sub/local.txt too: {p}");

    // Only the owner's key opens it.
    let p = json(&cli(cfg.path(), &b, &["--json", "publish", s]).unwrap());
    let plink = p["address"].as_str().unwrap().to_string();
    let pout = work.path().join("private-copy");
    cli(cfg.path(), &b, &["get", &plink, "-o", pout.to_str().unwrap()]).unwrap();
    assert_eq!(snapshot(&pout).len(), 9);
    let nobody = tempfile::tempdir().unwrap();
    assert!(cli(nobody.path(), &b, &["get", &plink]).unwrap_err().contains("this pin is private"));
    w("README.md", b"# Project\n\nChanged.\n");
    let u = json(&cli(cfg.path(), &b, &["--json", "update", &plink, s]).unwrap());
    assert_eq!(u["sent"]["blocks"], 2, "the file and the root: {u}");

    // Resume: blocks staged by an interrupted upload are not sent again.
    w("src/new.rs", b"// newer\n");
    let seed = Seed::from_text(std::fs::read_to_string(cfg.path().join("seed")).unwrap().trim()).unwrap();
    let inst = Instance::new(&b);
    let pin = PinId::parse(link.rsplit('/').next().unwrap()).unwrap();
    let index = kunai_cli::index_of(&seed, &pin).unwrap();
    let (files, _) = kunai_cli::dir::read_dir(&src, kunai_cli::dir::Keep::Source).unwrap();
    let state = kunai_core::fetch::latest(&inst, &pin, kunai_cli::now()).unwrap().0;
    let mut fetch = |c: &Cid| inst.block(c);
    let draft = kunai_cli::dir::build_update(&mut fetch, state.record.tree, &Default::default(), &files, &seed.root_key(index, 0).squeezing(true)).unwrap();
    let (need, _) = repo::missing(&inst, &seed, index, &draft.root.cid, &draft.blocks).unwrap();
    assert_eq!(need.len(), 4, "README.md (changed for the pin above), src/new.rs, src/ and the root");
    repo::stage_all(&inst, &seed, index, &need[..2], &draft.blocks, &serde_json::Value::Null, &no_progress).unwrap();
    let u = json(&cli(cfg.path(), &b, &["--json", "update", &link, s]).unwrap());
    assert_eq!((u["sent"]["blocks"].as_u64(), u["sent"]["skipped"].as_u64().unwrap() >= 2), (Some(2), true), "{u}");
}

// ------------------------------------------------------------ milestone 0 (session 2): the plan bypass

/// Plans for the bypass tests: a default plan of 4 MiB per pin and a paid
/// plan capped at 8 MiB per account (the review's reproduction).
fn bypass_plans(dir: &std::path::Path) -> String {
    let p = dir.join("plans.toml");
    std::fs::write(
        &p,
        r#"default = "free"
[plans.free]
file_size = "1 MiB"
live_bytes_per_pin = "4 MiB"
[plans.paid]
file_size = "2 MiB"
live_bytes_per_pin = "8 MiB"
live_bytes_per_account = "8 MiB"
"#,
    )
    .unwrap();
    p.to_str().unwrap().to_string()
}

/// About 5 MB of incompressible files: five files of 1,000,000 bytes.
fn five_mb(tag: u32) -> BTreeMap<String, FileNode> {
    let mut m = BTreeMap::new();
    for f in 0..5u32 {
        let data = noise(1_000_000, f * 7919 + tag * 104_729);
        m.insert(format!("f{f}.bin"), FileNode::File { data, exec: false });
    }
    m
}

/// A claim signed by a pin key of one seed and the account key of another
/// (moving a pin to someone else's account needs both).
fn claim_body(pin_seed: &Seed, index: u64, account_seed: &Seed, base: &str, op: &str) -> Vec<u8> {
    let (pk, ak) = (pin_seed.pin_key(index), account_seed.profile_key());
    let c = kunai_core::records::Claim {
        schema: kunai_core::SCHEMA,
        op: op.into(),
        origin: kunai_core::util::origin(base).unwrap(),
        pin: pk.public().to_vec(),
        account: ak.public().to_vec(),
        ts: kunai_cli::now(),
        sig: vec![],
        account_sig: vec![],
    }
    .sign_with(&pk, &ak);
    kunai_core::wire::ClaimBody { schema: kunai_core::SCHEMA, claim: c.encode() }.encode()
}

fn post_claim(base: &str, body: Vec<u8>) -> (u16, serde_json::Value) {
    let r = reqwest::blocking::Client::new().post(format!("{base}/api/v1/claim")).header("Accept", "application/json").body(body).send().unwrap();
    (r.status().as_u16(), r.json().unwrap_or_default())
}

/// The review's reproduction: an account capped at 8 MiB publishes a 5 MB
/// repository, unlinks it, and repeats. Unlinking must not take the pin
/// over the default plan, so the account cannot park storage outside its
/// cap.
#[test]
fn unclaim_cannot_park_storage_outside_the_account() {
    let pdir = tempfile::tempdir().unwrap();
    let plans = bypass_plans(pdir.path());
    let srv = start(|c| c.plans = Some(plans.clone()));
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let account = seed.profile_key().pin_id().to_string();
    rt().block_on(kunai_server::admin::plan_set(srv.cfg.clone(), &account, "paid")).unwrap();

    let p = publish_new(&inst, &seed, &five_mb(1), true).unwrap();
    let pin = PinId::parse(&p.published.pin).unwrap();
    let e = repo::claim(&inst, &seed, &pin, "unclaim").unwrap_err().to_string();
    assert!(e.contains("403"), "{e}");
    assert!(e.contains("free") && e.contains("live_bytes_per_pin") && e.contains("4 MiB"), "names the limit: {e}");
    assert!(e.contains("Unpin versions") && e.contains("keep it linked"), "says what to do: {e}");
    // Still linked: the account still counts the pin.
    let u = repo::account(&inst, &seed).unwrap();
    assert_eq!(u["usage"]["pins"].as_u64(), Some(1), "{u}");
    assert!(u["usage"]["bytes"].as_u64().unwrap() > 4_900_000, "{u}");
    // So the second round is refused by the account's cap, not parked.
    let e = publish_new(&inst, &seed, &five_mb(2), true).unwrap_err().to_string();
    assert!(e.contains("live_bytes_per_account"), "{e}");

    // A pin that fits the default plan may be unlinked.
    let small = sample(1, 1, 3, "small");
    let mut small: BTreeMap<_, _> = small.into_iter().filter(|(k, _)| !k.starts_with("assets/")).collect();
    small.insert("x.txt".into(), FileNode::File { data: b"x\n".to_vec(), exec: false });
    let p2 = publish_new(&inst, &seed, &small, true).unwrap();
    let pin2 = PinId::parse(&p2.published.pin).unwrap();
    let r = repo::claim(&inst, &seed, &pin2, "unclaim").unwrap();
    assert_eq!((r["linked"].as_bool(), r["plan"].as_str()), (Some(false), Some("free")), "{r}");

    // A pin with a file over the default plan's file size cannot be
    // unlinked either, though it is under the per-pin bytes.
    let mut one = BTreeMap::new();
    one.insert("big.bin".to_string(), FileNode::File { data: noise(1_500_000, 9), exec: false });
    let p3 = publish_new(&inst, &seed, &one, true).unwrap();
    let pin3 = PinId::parse(&p3.published.pin).unwrap();
    let e = repo::claim(&inst, &seed, &pin3, "unclaim").unwrap_err().to_string();
    assert!(e.contains("file_size") && e.contains("keep it linked"), "{e}");

    // Unpinning a whole pin still removes its claim.
    kunai_cli::unpin(&inst, &seed, &pin, None).unwrap();
    assert_eq!(q(&srv, "SELECT count(*) FROM claims WHERE pin = ?1", &pin.to_string()), 0);
}

/// A claim may not put the receiving account over its limits, including
/// a claim that moves a pin from one account to another.
#[test]
fn claims_check_the_receiving_account() {
    let pdir = tempfile::tempdir().unwrap();
    let plans = bypass_plans(pdir.path());
    let srv = start(|c| c.plans = Some(plans.clone()));
    let inst = Instance::new(&srv.base);
    let (a, b) = (Seed::generate(), Seed::generate());
    for s in [&a, &b] {
        let acct = s.profile_key().pin_id().to_string();
        rt().block_on(kunai_server::admin::plan_set(srv.cfg.clone(), &acct, "paid")).unwrap();
    }
    // B holds 5 MB already.
    publish_new(&inst, &b, &five_mb(3), true).unwrap();
    // A's 5 MB pin, linked to A.
    let pa = publish_new(&inst, &a, &five_mb(4), true).unwrap();
    let pin_a = PinId::parse(&pa.published.pin).unwrap();
    let ia = kunai_cli::index_of(&a, &pin_a).unwrap();

    // Moving it to B would take B to 10 MB of an 8 MiB cap: refused.
    let (st, v) = post_claim(&srv.base, claim_body(&a, ia, &b, &srv.base, "claim"));
    assert_eq!(st, 403, "{v}");
    let m = v["message"].as_str().unwrap_or_default();
    assert!(m.contains("live_bytes_per_account") && m.contains("paid") && m.contains("8 MiB"), "{v}");
    assert_eq!(v["current"]["limit"], "live_bytes_per_account", "{v}");
    // Nothing moved.
    let ua = repo::account(&inst, &a).unwrap();
    assert_eq!(ua["usage"]["pins"].as_u64(), Some(1), "{ua}");
    let ub = repo::account(&inst, &b).unwrap();
    assert_eq!(ub["usage"]["pins"].as_u64(), Some(1), "{ub}");

    // An unlinked pin claimed into a full account: refused the same way.
    let small = {
        let mut m = BTreeMap::new();
        m.insert("a.bin".to_string(), FileNode::File { data: noise(900_000, 101), exec: false });
        m.insert("b.bin".to_string(), FileNode::File { data: noise(900_000, 102), exec: false });
        m.insert("c.bin".to_string(), FileNode::File { data: noise(900_000, 103), exec: false });
        m.insert("d.bin".to_string(), FileNode::File { data: noise(900_000, 104), exec: false });
        m
    };
    let pu = publish_new(&inst, &a, &small, false).unwrap(); // 3.6 MB on the free plan
    let pin_u = PinId::parse(&pu.published.pin).unwrap();
    let iu = kunai_cli::index_of(&a, &pin_u).unwrap();
    let (st, v) = post_claim(&srv.base, claim_body(&a, iu, &a, &srv.base, "claim"));
    assert_eq!(st, 403, "A holds 5 MB, plus 3.6 MB is over 8 MiB: {v}");
    // Into an empty account it fits.
    let c = Seed::generate();
    rt().block_on(kunai_server::admin::plan_set(srv.cfg.clone(), &c.profile_key().pin_id().to_string(), "paid")).unwrap();
    let (st, v) = post_claim(&srv.base, claim_body(&a, iu, &c, &srv.base, "claim"));
    assert_eq!(st, 200, "{v}");
    // Claiming again into the same account does not count the pin twice.
    let (st, v) = post_claim(&srv.base, claim_body(&a, iu, &c, &srv.base, "claim"));
    assert_eq!(st, 200, "{v}");

    // A per-pin limit of the receiving plan counts too: an account on the
    // default plan (unassigned) cannot take a 5 MB pin (4 MiB per pin).
    let d = Seed::generate();
    let (st, v) = post_claim(&srv.base, claim_body(&a, ia, &d, &srv.base, "claim"));
    assert_eq!((st, v["current"]["limit"].as_str()), (403, Some("live_bytes_per_pin")), "{v}");
}

/// A claim made before a pin's first version links it, but the pin does
/// not count as one of the account's pins until it is published.
#[test]
fn unpublished_claims_do_not_count_as_pins() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    // Claim index 7 before anything is published under it.
    inst.claim(&seed, 7, "claim").unwrap();
    let u = repo::account(&inst, &seed).unwrap();
    assert_eq!((u["kind"].as_str(), u["usage"]["pins"].as_u64()), (Some("account"), Some(0)), "{u}");
    // Once published, it counts.
    let p = publish_new(&inst, &seed, &sample(1, 1, 2, "u"), true).unwrap();
    let pin = PinId::parse(&p.published.pin).unwrap();
    let u = repo::account(&inst, &seed).unwrap();
    assert_eq!(u["usage"]["pins"].as_u64(), Some(1), "{u}");
    assert_eq!(q(&srv, "SELECT count(*) FROM claims WHERE pin = ?1", &pin.to_string()), 1);
}

/// A server process, killed (SIGKILL) when the test lets go of it.
struct Process(std::process::Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A port for a server that is started, and started again, as a process of
/// its own. Below the range the system gives out for port 0, so no other
/// listener or connection can take it in between.
fn own_port() -> u16 {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    loop {
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let port = 20_000 + ((std::process::id() * 101 + n) % 12_000) as u16;
        // Not by listening: see common/mod.rs.
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
            return port;
        }
    }
}

/// Deletion a publish leaves to the background loop survives the server
/// being killed: the real binary, SIGKILL, and a new process. (What Kubo is
/// owed: `kubo_queue.rs`.)
#[test]
fn pending_deletes_survive_a_restart() {
    config_dir();
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let port = own_port();
    let base = format!("http://127.0.0.1:{port}");
    let serve = || {
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_kunai-server"));
        c.arg("serve").env("KUNAI_DATA", &data).env("KUNAI_BIND", format!("127.0.0.1:{port}")).env("KUNAI_PUBLIC_URL", &base).env("RUST_LOG", "warn");
        if let Ok(k) = std::env::var("KUNAI_TEST_KUBO") {
            c.env("KUNAI_KUBO_API", k).env("KUNAI_KUBO_OFFLINE", "true");
        }
        let child = Process(c.spawn().unwrap());
        for _ in 0..200 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                return child;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("kunai-server did not start");
    };
    let sql = |q: &str| -> Vec<String> {
        let d = kunai_server::db::Db::open(data.join("kunai.db").to_str().unwrap()).unwrap();
        let c = d.conn();
        let mut st = c.prepare(q).unwrap();
        st.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
    };
    let on_disk = |cid: &str| data.join("store/ipfs").join(cid).exists();

    let server = serve();
    let inst = Instance::new(&base);
    let seed = Seed::generate();
    let mut files = sample(2, 2, 3, &format!("restart {port} {:?}", std::time::SystemTime::now()));
    let pin = PinId::parse(&publish_new(&inst, &seed, &files, false).unwrap().published.pin).unwrap();
    let mut heads = vec![];
    for i in 0..2 {
        heads.push(inst.pin_info(&pin).unwrap()["head"].as_str().unwrap().to_string());
        files.insert("d0/s0/f0.txt".into(), FileNode::File { data: format!("change {i}\n").into_bytes(), exec: false });
        update(&inst, &seed, &pin, &files).unwrap();
    }
    drop(server);

    // Both replaced heads are waiting; nothing has deleted them.
    let mut waiting = sql("SELECT cid FROM gc_blocks");
    waiting.sort();
    let mut want = heads.clone();
    want.sort();
    assert_eq!(waiting, want);
    assert!(heads.iter().all(|h| on_disk(h)));

    let server = serve();
    let left = || heads.iter().any(|h| on_disk(h));
    // The file goes first, then its entry in the list, so that a kill between
    // the two forgets nothing. Wait for both.
    let listed = || sql("SELECT cid FROM gc_blocks");
    for _ in 0..200 {
        if !left() && listed().is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(!left(), "a replaced head is still stored after the restart");
    assert_eq!(listed(), Vec::<String>::new());
    assert_eq!(read(&inst, &seed, &pin, None, "d0/s0/f0.txt").unwrap(), b"change 1\n");
    drop(server);
}
