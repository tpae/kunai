//! Repositories on a real kunai-server in-process: staged uploads, tree
//! publishes, reference counting that follows links, unpinning, plans and
//! accounts. With KUNAI_TEST_KUBO set, Kubo pins are checked too.

use kunai_cli::Instance;
use kunai_cli::repo::{self, FileNode, TreeDraft};
use kunai_core::cids::Cid;
use kunai_core::fetch::{self, Source};
use kunai_core::keys::Seed;
use kunai_core::links;
use kunai_core::pinid::PinId;
use kunai_core::tree::{self, Access};
use kunai_server::{AppState, Config};
use std::collections::{BTreeMap, HashSet};
use std::sync::OnceLock;

struct Srv {
    base: String,
    cfg: Config,
    state: AppState,
    _dir: tempfile::TempDir,
}

fn config_dir() {
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    let d = DIR.get_or_init(|| tempfile::tempdir().unwrap());
    // SAFETY: the same value every time, set before any request.
    unsafe { std::env::set_var("KUNAI_CONFIG_DIR", d.path()) };
}

fn start(tweak: impl FnOnce(&mut Config)) -> Srv {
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
    Srv { base, cfg, state, _dir: dir }
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Runtime::new().unwrap()
}

fn kubo() -> Option<kunai_server::kubo::Kubo> {
    std::env::var("KUNAI_TEST_KUBO").ok().map(|u| kunai_server::kubo::Kubo::new(&u, true))
}

fn no_progress(_: usize, _: usize, _: u64, _: u64) {}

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
    let big: Vec<u8> = (0..(2 * (1 << 20) + 12345)).map(|i: u32| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
    m.insert("assets/big.bin".into(), FileNode::File { data: big, exec: false });
    m.insert("bin/run.sh".into(), FileNode::File { data: b"#!/bin/sh\necho hi\n".to_vec(), exec: true });
    m.insert("latest".into(), FileNode::Symlink(b"d0/s0/f0.txt".to_vec()));
    m
}

fn draft(files: &BTreeMap<String, FileNode>, seal: Option<&tree::Sealing>) -> TreeDraft {
    repo::build_files(files, seal).unwrap()
}

fn publish_new(inst: &Instance, seed: &Seed, files: &BTreeMap<String, FileNode>, private: bool, account: bool) -> anyhow::Result<repo::TreePublished> {
    repo::publish_tree_new(inst, seed, private, Some("repo".into()), account, &|seal| Ok(draft(files, seal)), &no_progress)
}

fn update(inst: &Instance, seed: &Seed, pin: &PinId, files: &BTreeMap<String, FileNode>) -> anyhow::Result<repo::TreePublished> {
    repo::update_tree(inst, seed, pin, Some("repo".into()), &|seal, _| Ok(draft(files, seal)), &no_progress)
}

/// Read one file of the latest (or `n`th) version through the instance's
/// block API, verifying every block from the signed root.
fn read(inst: &Instance, pin: &PinId, key: Option<&[u8; 32]>, n: Option<u64>, path: &str) -> anyhow::Result<Vec<u8>> {
    let (state, head, latest) = fetch::latest(inst, pin, kunai_cli::now())?;
    let v = match n {
        None => latest,
        Some(n) => fetch::walk(inst, pin, (state.version, latest), Some(n))?.pop().unwrap().1,
    };
    let root = v.tree.ok_or_else(|| anyhow::anyhow!("not a repository"))?;
    let mut src = |c: &Cid| inst.block(c);
    let keys = |e: u64| kunai_core::verify::unwrap_content_key(&head, key.unwrap(), e);
    let access = match key {
        None => Access::Public,
        Some(_) => Access::Private { pin: *pin.public(), keys: &keys },
    };
    let epoch = v.enc.as_ref().map(|e| e.epoch);
    let r = tree::resolve(&access, &mut src, &root, epoch, path)?;
    let child = r.child.ok_or_else(|| anyhow::anyhow!("{path} not found"))?;
    Ok(tree::read_file(&access, &mut src, &child)?)
}

fn stored(srv: &Srv, cid: &str) -> bool {
    std::path::Path::new(&srv.cfg.data).join("store/blocks").join(cid).exists()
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

fn all_cids(d: &TreeDraft) -> HashSet<String> {
    d.blocks.keys().map(|c| c.to_string()).collect()
}

fn counters(srv: &Srv) -> (u64, u64, u64) {
    srv.state.store.1.get()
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
    let d1 = draft(&files, None);
    let p1 = publish_new(&inst, &seed, &files, false, false).unwrap();
    let pin = PinId::parse(&p1.published.pin).unwrap();
    assert_eq!(p1.sent.blocks, d1.blocks.len(), "a new pin uploads everything");
    assert_eq!(p1.summary.files, 403);
    assert_eq!(read(&inst, &pin, None, None, "d3/s2/f7.txt").unwrap(), b"v1 file 3/2/7\n");
    assert_eq!(read(&inst, &pin, None, None, "assets/big.bin").unwrap().len(), 2 * (1 << 20) + 12345);
    let info = inst.pin_info(&pin).unwrap();
    assert_eq!(info["versions"][0]["tree"], true);
    assert_eq!(info["versions"][0]["files"], 403);

    // Version 2: one file changes. Four blocks are new: the file, its two
    // directories and the root.
    files.insert("d3/s2/f7.txt".into(), FileNode::File { data: b"changed\n".to_vec(), exec: false });
    let d2 = draft(&files, None);
    let (r0, w0, _) = counters(&srv);
    let rows0 = q(&srv, "SELECT count(*) FROM held WHERE pin = ?1", &pin.to_string());
    let p2 = update(&inst, &seed, &pin, &files).unwrap();
    let (r1, w1, _) = counters(&srv);
    assert_eq!(p2.sent.blocks, 4, "only the changed file and the trees above it are uploaded");
    assert!(p2.sent.asked <= 4 + 3 * 15, "the client asked about {} blocks", p2.sent.asked);
    // Writes: 4 staged blocks, the version record and the head record.
    assert_eq!(w1 - w0, 6, "server writes");
    // Reads: the 4 new blocks, the previous version record, and the
    // previous head deleted after it (no read): a fixed handful.
    // (and, with Kubo, the 4 new blocks again for its batch import).
    // The client's own reads of the head and version records through the
    // block API count here too.
    assert!(r1 - r0 <= 12, "the publish read {} blocks", r1 - r0);
    let rows1 = q(&srv, "SELECT count(*) FROM held WHERE pin = ?1", &pin.to_string());
    assert_eq!(rows1 - rows0, 4 + 1, "rows: four blocks and a version record (the new head replaces the old)");
    assert_eq!(read(&inst, &pin, None, None, "d3/s2/f7.txt").unwrap(), b"changed\n");
    assert_eq!(read(&inst, &pin, None, Some(1), "d3/s2/f7.txt").unwrap(), b"v1 file 3/2/7\n");

    // Version 3: the same file changes again, so version 2's copy of it
    // and of the trees above it is used by no other version.
    files.insert("d3/s2/f7.txt".into(), FileNode::File { data: b"third\n".to_vec(), exec: false });
    let d3 = draft(&files, None);
    update(&inst, &seed, &pin, &files).unwrap();

    // Unpin version 2 (the middle one): only blocks no other version uses go.
    let only_v2: HashSet<String> = all_cids(&d2).into_iter().filter(|c| !all_cids(&d1).contains(c) && !all_cids(&d3).contains(c)).collect();
    assert_eq!(only_v2.len(), 4);
    let (r0, _, x0) = counters(&srv);
    kunai_cli::unpin(&inst, &seed, &pin, Some(2)).unwrap();
    gc(&srv);
    let (r1, _, x1) = counters(&srv);
    assert_eq!(x1 - x0, 4, "deleted exactly the blocks only version 2 used");
    assert!(r1 - r0 <= 8, "the unpin read {} blocks", r1 - r0);
    for c in &only_v2 {
        assert!(!stored(&srv, c), "{c} should be gone");
    }
    for c in all_cids(&d1).union(&all_cids(&d3)) {
        assert!(stored(&srv, c), "{c} is still used");
    }
    assert_eq!(read(&inst, &pin, None, Some(1), "d3/s2/f7.txt").unwrap(), b"v1 file 3/2/7\n");
    assert!(read(&inst, &pin, None, Some(2), "d3/s2/f7.txt").is_err(), "version 2 is gone");
    assert_eq!(read(&inst, &pin, None, None, "d3/s2/f7.txt").unwrap(), b"third\n");
    if let Some(k) = kubo() {
        rt().block_on(async {
            assert_eq!(k.pin_type(&d3.root.cid.to_string()).await.unwrap().as_deref(), Some("recursive"));
            assert_eq!(k.pin_type(&d2.root.cid.to_string()).await.unwrap(), None, "version 2's root is unpinned");
            for c in &only_v2 {
                assert!(!k.has_block(c).await, "{c} removed from Kubo");
            }
            assert!(k.has_block(&d1.root.cid.to_string()).await);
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
        rt().block_on(async {
            assert_eq!(k.pin_type(&d1.root.cid.to_string()).await.unwrap(), None);
            assert!(!k.has_block(&d1.root.cid.to_string()).await);
        });
    }
}

/// Two pins hold the same repository. Each uploads it in full (the
/// instance does not say what other pins hold), a pin cannot publish
/// blocks it did not upload, and one pin's unpin leaves the other whole.
#[test]
fn shared_blocks_at_repository_scale() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let (a, b) = (Seed::generate(), Seed::generate());
    let files = sample(4, 4, 8, "shared");
    let d = draft(&files, None);
    let pa = publish_new(&inst, &a, &files, false, false).unwrap();
    let pb = publish_new(&inst, &b, &files, false, false).unwrap();
    assert_eq!(pb.sent.blocks, d.blocks.len(), "the second pin uploads everything too");
    let (pin_a, pin_b) = (PinId::parse(&pa.published.pin).unwrap(), PinId::parse(&pb.published.pin).unwrap());
    let shared = q(&srv, "SELECT count(*) FROM held WHERE pin = ?1 AND cid IN (SELECT cid FROM held WHERE pin != ?1)", &pin_a.to_string());
    assert!(shared as usize >= d.blocks.len(), "every block is held by both pins");
    assert_eq!(q(&srv, "SELECT count(*) FROM held WHERE size IS NULL AND pin != ?1", ""), 0, "every held block has its size");
    assert_eq!(q(&srv, "SELECT count(*) FROM staged WHERE pin != ?1", ""), 0, "publishing used up the staged blocks");

    // A third pin names the same root without uploading: refused, and the
    // error says nothing about who holds the blocks.
    let c = Seed::generate();
    let p = kunai_core::build::prepare_publish_tree(&c, 0, None, &d.root, None, false, kunai_cli::now()).unwrap();
    let e = format!("{:?}", inst.publish(&p).unwrap_err());
    assert!(e.contains("not staged for this pin"), "{e}");
    let (held, staged) = inst.have(&c, 0, &d.blocks.keys().copied().collect::<Vec<_>>()).unwrap();
    assert!(held.is_empty() && staged.is_empty(), "have answers for this pin only");

    // Unpin A entirely: B is untouched.
    kunai_cli::unpin(&inst, &a, &pin_a, None).unwrap();
    gc(&srv);
    for c in all_cids(&d) {
        assert!(stored(&srv, &c), "{c} is still B's");
    }
    assert_eq!(read(&inst, &pin_b, None, None, "d2/s3/f5.txt").unwrap(), b"shared file 2/3/5\n");
    assert_eq!(read(&inst, &pin_b, None, None, "assets/big.bin").unwrap().len(), 2 * (1 << 20) + 12345);
    // Versions of one pin share subtrees: unpinning version 1 of B after
    // an update keeps everything version 2 still uses.
    let mut f2 = files.clone();
    f2.remove("d1/s1/f1.txt");
    let d2 = draft(&f2, None);
    update(&inst, &b, &pin_b, &f2).unwrap();
    kunai_cli::unpin(&inst, &b, &pin_b, Some(1)).unwrap();
    gc(&srv);
    for c in all_cids(&d2) {
        assert!(stored(&srv, &c), "{c} is used by version 2");
    }
    let gone: Vec<_> = all_cids(&d).difference(&all_cids(&d2)).cloned().collect();
    assert_eq!(gone.len(), 4, "file, two directories, root");
    for c in &gone {
        let rows = db(&srv).conn().query_row("SELECT count(*) FROM held WHERE cid = ?1", [c], |r| r.get::<_, i64>(0)).unwrap();
        let q = db(&srv).conn().query_row("SELECT (SELECT count(*) FROM staged WHERE cid = ?1) * 100 + (SELECT count(*) FROM gc_blocks WHERE cid = ?1)", [c], |r| r.get::<_, i64>(0)).unwrap();
        assert!(!stored(&srv, c), "{c}: held rows {rows}, queue {q}");
    }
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
    let e = publish_new(&inst, &seed, &files, false, false).unwrap_err().to_string();
    assert!(e.contains("small plan's files_per_version limit") && e.contains("83 files") && e.contains("allows 60"), "{e}");
    // The server refuses it too, if a client skips the check.
    let d = draft(&files, None);
    let idx = 900;
    let blocks: Vec<(Cid, Vec<u8>)> = d.blocks.iter().map(|(c, b)| (*c, b.clone())).collect();
    for chunk in blocks.chunks(32) {
        inst.stage(&seed, idx, chunk).unwrap();
    }
    let p = kunai_core::build::prepare_publish_tree(&seed, idx, None, &d.root, None, false, kunai_cli::now()).unwrap();
    let e = format!("{:?}", inst.publish(&p).unwrap_err());
    assert!(e.contains("403") && e.contains("83 files") && e.contains("small plan allows 60 files per version"), "{e}");

    // Linked to an account on the big plan, the same repository goes in.
    rt().block_on(kunai_server::admin::plan_set(srv.cfg.clone(), &account, "big")).unwrap();
    let p = publish_new(&inst, &seed, &files, false, true).unwrap();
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
    let d2 = draft(&f2, None);
    let (st, _, _) = fetch::latest(&inst, &pin, kunai_cli::now()).unwrap();
    let i = kunai_cli::index_of(&seed, &pin).unwrap();
    let (need, _) = repo::missing(&inst, &seed, i, &d2.root.cid, &d2.blocks).unwrap();
    repo::stage_all(&inst, &seed, i, &need, &d2.blocks, &no_progress).unwrap();
    let p = kunai_core::build::prepare_publish_tree(&seed, i, Some(&st), &d2.root, None, false, kunai_cli::now()).unwrap();
    let e = format!("{:?}", inst.publish(&p).unwrap_err());
    assert!(e.contains("read-only") && e.contains("reading, unpinning and revoking still work"), "{e}");
    // Nothing was deleted, reads work, unpinning works.
    assert_eq!(read(&inst, &pin, None, None, "d1/s1/f3.txt").unwrap(), b"plan file 1/1/3\n");
    // Unpinning the pin's only version brings it under the limit... but
    // the pin would then have no live version; instead move it back up.
    rt().block_on(kunai_server::admin::plan_set(srv.cfg.clone(), &account, "big")).unwrap();
    update(&inst, &seed, &pin, &f2).unwrap();
    // Unlinking puts the pin back on the default plan.
    let r = repo::claim(&inst, &seed, &pin, "unclaim").unwrap();
    assert_eq!((r["linked"].as_bool(), r["plan"].as_str()), (Some(false), Some("small")), "{r}");
    kunai_cli::unpin(&inst, &seed, &pin, Some(1)).unwrap();
    gc(&srv);
    let pu = inst.usage(&seed, Some(i)).unwrap();
    assert_eq!(pu["plan"], "small");
    assert_eq!(pu["account"], serde_json::Value::Null);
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
    let (c1, b1) = tree::build_file("a.txt", b"hello\n", false, None).unwrap();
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
    let (_, big) = tree::build_file("big", &vec![7u8; 900 << 10], false, None).unwrap();
    inst.stage(&seed, 1, &big).unwrap();
    let (_, big2) = tree::build_file("big", &vec![8u8; 900 << 10], false, None).unwrap();
    let e = inst.stage(&seed, 1, &big2).unwrap_err().to_string();
    assert!(e.contains("upload budget on the tight plan"), "{e}");
}

/// A private repository round-trips, survives a revocation, and no file
/// name reaches the server's index or block store in the clear.
#[test]
fn private_repository() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let mut files = sample(3, 2, 5, "secret");
    files.insert("zebra-unicorn-name.md".into(), FileNode::File { data: b"private notes\n".to_vec(), exec: false });
    let p = publish_new(&inst, &seed, &files, true, false).unwrap();
    let pin = PinId::parse(&p.published.pin).unwrap();
    let key = links::parse(&p.published.link).unwrap().key.unwrap();
    assert_eq!(read(&inst, &pin, Some(&key), None, "zebra-unicorn-name.md").unwrap(), b"private notes\n");
    assert!(read(&inst, &pin, None, None, "zebra-unicorn-name.md").is_err(), "no key, no read");
    let usage = inst.usage(&seed, Some(kunai_cli::index_of(&seed, &pin).unwrap())).unwrap();
    assert!(usage["usage"]["bytes"].as_u64().unwrap() > 2 << 20);

    // Revoke, then update: new blocks under the new epoch, old ones kept.
    let rv = kunai_cli::revoke(&inst, &seed, &pin).unwrap();
    let key2 = links::parse(&rv.link).unwrap().key.unwrap();
    let change = vec![("d0/s0/f0.txt".to_string(), Some(FileNode::File { data: b"after revoke\n".to_vec(), exec: false }))];
    let p2 = repo::apply_changes(&inst, &seed, &pin, None, &change, &no_progress).unwrap();
    assert_eq!(p2.sent.blocks, 4, "unchanged blocks keep their old epoch and are not re-uploaded");
    assert_eq!(read(&inst, &pin, Some(&key2), None, "d0/s0/f0.txt").unwrap(), b"after revoke\n");
    assert_eq!(read(&inst, &pin, Some(&key2), None, "d2/s1/f4.txt").unwrap(), b"secret file 2/1/4\n");
    assert!(read(&inst, &pin, Some(&key), None, "d0/s0/f0.txt").is_err(), "the old link key stops working");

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
    let root1 = draft(&files, None).root.cid;
    let p = publish_new(&inst, &seed, &files, false, false).unwrap();
    let pin = PinId::parse(&p.published.pin).unwrap();
    files.insert("d1/s1/f1.txt".into(), FileNode::File { data: b"two\n".to_vec(), exec: false });
    update(&inst, &seed, &pin, &files).unwrap();
    files.insert("d2/s2/f2.txt".into(), FileNode::File { data: b"three\n".to_vec(), exec: false });
    let root3 = draft(&files, None).root.cid;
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
    assert_eq!(read(&inst, &pin, None, Some(1), "d1/s1/f1.txt").unwrap(), b"ops file 1/1/1\n");
    assert!(read(&inst, &pin, None, Some(2), "d1/s1/f1.txt").is_err(), "version 2 stays removed");

    // Backup and restore into a fresh data directory.
    let bk = tempfile::tempdir().unwrap();
    rt().block_on(kunai_server::admin::backup(srv.cfg.clone(), bk.path().to_str().unwrap())).unwrap();
    let d2 = tempfile::tempdir().unwrap();
    let mut cfg2 = srv.cfg.clone();
    cfg2.data = d2.path().to_str().unwrap().to_string();
    rt().block_on(kunai_server::admin::restore(cfg2.clone(), bk.path().to_str().unwrap(), false)).unwrap();
    let c2 = cfg2.clone();
    let srv2 = start(move |c| c.data = c2.data.clone());
    let inst2 = Instance::new(&srv2.base);
    assert_eq!(read(&inst2, &pin, None, None, "d2/s2/f2.txt").unwrap(), b"three\n");
    assert_eq!(read(&inst2, &pin, None, Some(1), "assets/big.bin").unwrap().len(), 2 * (1 << 20) + 12345);

    // Deny version 3: the blocks only it uses stop being served; blocks
    // version 1 shares are still served for version 1.
    let v3 = inst.pin_info(&pin).unwrap()["version"].as_str().unwrap().to_string();
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &v3, "test")).unwrap();
    let path = |root: &Cid, p: &str| -> anyhow::Result<Vec<u8>> {
        let mut src = |c: &Cid| inst.block(c);
        let r = tree::resolve(&Access::Public, &mut src, root, None, p)?;
        Ok(tree::read_file(&Access::Public, &mut src, &r.child.unwrap())?)
    };
    assert!(path(&root3, "d0/s0/f0.txt").is_err(), "the denied version's root is not served");
    let only3 = draft(&files, None).blocks.get(&kunai_core::cids::raw_cid(b"three\n")).is_some();
    assert!(only3);
    let r = reqwest::blocking::Client::new().get(format!("{}/api/v1/blocks/{}", srv.base, kunai_core::cids::raw_cid(b"three\n"))).send().unwrap();
    assert_eq!(r.status(), 451, "a file only the denied version uses is not served");
    assert_eq!(path(&root1, "d0/s0/f0.txt").unwrap(), b"ops file 0/0/0\n", "version 1's blocks are still served");
}
