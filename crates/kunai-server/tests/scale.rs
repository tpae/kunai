//! Milestone D: a repository at scale, on a real kunai-server in-process,
//! with offline Kubo when KUNAI_TEST_KUBO is set. Ignored by default (it
//! moves a few GiB); run with scripts/scale-test.sh, which builds in
//! release mode and writes the measurements to target/scale-report.json.
//!
//! The repository: 10,000 files in nested directories, about 200 MiB, one
//! 50 MiB binary and four symlinks. It is published on the pro plan, then
//! 20 versions each change 10 files. Each version must upload only the
//! changed blocks and the trees above them, and the server must write in
//! proportion to that. Then a middle version is unpinned, the index is
//! rebuilt, backed up and restored, and a share link gives the whole
//! repository until it is revoked. The same repository is refused on the free plan.

use kunai_cli::Instance;
use kunai_cli::dir;
use kunai_cli::open::{self, Reader};
use kunai_cli::repo::{self, FileNode};
use kunai_core::cids::{Cid, DAG_CBOR};
use kunai_core::fetch::{Source, Which};
use kunai_core::keys::Seed;
use kunai_core::pinid::PinId;
use kunai_core::tree::{ChunkList, TreeBlock, decode_block};
use kunai_server::{AppState, Config};
use serde_json::json;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

struct Srv {
    base: String,
    cfg: Config,
    state: AppState,
    _dir: tempfile::TempDir,
}

fn start(tweak: impl FnOnce(&mut Config)) -> Srv {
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

fn no_progress(_: usize, _: usize, _: u64, _: u64) {}

/// A fast deterministic generator (xorshift64*).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn fill(&mut self, b: &mut [u8]) {
        for c in b.chunks_mut(8) {
            let v = self.next().to_le_bytes();
            c.copy_from_slice(&v[..c.len()]);
        }
    }
    fn text(&mut self, n: usize) -> Vec<u8> {
        const A: &[u8] = b"abcdefghijklmnopqrstuvwxyz      \n";
        (0..n).map(|_| A[(self.next() % A.len() as u64) as usize]).collect()
    }
}

const BIG: &str = "assets/model.bin";
const BIG_SIZE: usize = 50 << 20;
const SMALL: usize = 9994;

fn small_path(i: usize) -> String {
    format!("pkg{:02}/mod{}/sub{}/file{i:05}.txt", i / 1000, i / 100 % 10, i / 10 % 10)
}

/// Write the synthetic repository: 9,994 generated files (40 of them over
/// one chunk), a README, the 50 MiB binary, and 4 symlinks: 10,000 entries.
fn generate(root: &Path) -> u64 {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut total = 0u64;
    for i in 0..SMALL {
        let data = if i % 250 == 0 {
            let mut b = vec![0u8; (3 << 19) + (rng.next() % (1 << 20)) as usize];
            rng.fill(&mut b);
            b
        } else {
            let n = 2048 + (rng.next() % 10240) as usize;
            rng.text(n)
        };
        total += data.len() as u64;
        write(root, &small_path(i), &data);
    }
    let mut big = vec![0u8; BIG_SIZE];
    rng.fill(&mut big);
    total += big.len() as u64;
    write(root, BIG, &big);
    write(root, "README.md", b"# Scale test\n\nA synthetic repository.\n");
    for (name, target) in [("latest", "pkg09/mod9/sub9"), ("docs", "pkg00"), ("readme", "README.md"), ("pkg05/up", "../pkg04")] {
        std::os::unix::fs::symlink(target, root.join(name)).unwrap();
    }
    total
}

fn write(root: &Path, p: &str, d: &[u8]) {
    let f = root.join(p);
    std::fs::create_dir_all(f.parent().unwrap()).unwrap();
    std::fs::write(f, d).unwrap();
}

fn du(p: &Path) -> u64 {
    let mut n = 0;
    if let Ok(rd) = std::fs::read_dir(p) {
        for e in rd.flatten() {
            let m = e.metadata().unwrap();
            n += if m.is_dir() { du(&e.path()) } else { m.len() };
        }
    }
    n
}

fn mib(n: u64) -> f64 {
    (n as f64 / (1u64 << 20) as f64 * 10.0).round() / 10.0
}

/// Every block of a version, from the block store. Only tree
/// blocks and chunk lists are read; file blocks are named by their links.
fn all_blocks(srv: &Srv, root: &Cid) -> HashSet<Cid> {
    let mut out = HashSet::new();
    let mut stack = vec![*root];
    while let Some(c) = stack.pop() {
        if !out.insert(c) || c.codec() != DAG_CBOR {
            continue;
        }
        let b = block_of(srv, &c).unwrap();
        if let Ok(t) = decode_block::<TreeBlock>(&b) {
            stack.extend(t.links);
        } else if let Ok(l) = decode_block::<ChunkList>(&b) {
            stack.extend(l.chunks);
        }
    }
    out
}

fn block_of(srv: &Srv, cid: &Cid) -> Option<bytes::Bytes> {
    tokio::runtime::Runtime::new().unwrap().block_on(kunai_server::store::Store::open_for_tests(&srv.cfg).unwrap().get_block(&cid.to_string())).unwrap()
}

fn stored(srv: &Srv, cid: &Cid) -> bool {
    block_of(srv, cid).is_some()
}

fn held_rows(data: &str) -> Vec<(String, String, i64, bool, Option<i64>)> {
    let d = kunai_server::db::Db::open(&format!("{data}/kunai.db")).unwrap();
    let c = d.conn();
    let mut st = c.prepare("SELECT pin, cid, count, data, size FROM held ORDER BY pin, cid").unwrap();
    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).unwrap().collect::<Result<Vec<_>, _>>().unwrap()
}

fn kubo_repo_size() -> Option<u64> {
    let url = std::env::var("KUNAI_TEST_KUBO").ok()?;
    let r = reqwest::blocking::Client::new().post(format!("{url}/api/v0/repo/stat?size-only=true")).send().ok()?;
    r.json::<serde_json::Value>().ok()?["RepoSize"].as_u64()
}

/// Change 10 files of the working tree for version `v`. Version 5 also
/// flips one byte in the middle of the 50 MiB binary; version 12 adds a
/// file in a new directory and deletes one.
fn change(root: &Path, v: u64, rng: &mut Rng) -> Vec<String> {
    let mut changed = vec![];
    let mut n = 10;
    if v == 5 {
        let p = root.join(BIG);
        let mut b = std::fs::read(&p).unwrap();
        b[BIG_SIZE / 2 + 12345] ^= 0xFF;
        std::fs::write(&p, b).unwrap();
        changed.push(BIG.to_string());
        n -= 1;
    }
    if v == 12 {
        write(root, "new/area/added.txt", b"added in version 12\n");
        std::fs::remove_file(root.join(small_path(4321))).unwrap();
        changed.push("new/area/added.txt".into());
        changed.push(small_path(4321));
        n -= 2;
    }
    while changed.len() < 10 && n > 0 {
        let i = (rng.next() % SMALL as u64) as usize;
        if i == 4321 || i.is_multiple_of(250) {
            continue;
        }
        let p = small_path(i);
        if changed.contains(&p) {
            continue;
        }
        let mut d = std::fs::read(root.join(&p)).unwrap();
        d.extend_from_slice(format!("\nversion {v}\n").as_bytes());
        write(root, &p, &d);
        changed.push(p);
        n -= 1;
    }
    changed
}

/// Wait until nothing is queued for Kubo (D122).
fn kubo_done(s: &kunai_server::state::AppState) {
    let left = || s.db.conn().query_row("SELECT count(*) FROM kubo_queue", [], |r| r.get::<_, i64>(0)).unwrap();
    let t = Instant::now();
    while left() > 0 {
        assert!(t.elapsed().as_secs() < 120, "{} still queued for Kubo", left());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[test]
#[ignore = "moves a few GiB; run scripts/scale-test.sh"]
fn scale_repository() {
    let report_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/scale-report.json");
    let mut report = json!({ "kubo": std::env::var("KUNAI_TEST_KUBO").is_ok() });
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("repo");
    let t = Instant::now();
    let bytes = generate(&src);
    report["generate_secs"] = json!(t.elapsed().as_secs_f64());
    let (files, _) = dir::read_dir(&src, dir::Keep::Source).unwrap();
    assert_eq!(files.len(), 10_000);
    report["files"] = json!(files.len());
    report["mib"] = json!(mib(bytes));

    let srv = start(|_| {});
    let data = srv.cfg.data.clone();
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let account = seed.profile_key().pin_id().to_string();
    rt().block_on(kunai_server::admin::plan_set(srv.cfg.clone(), &account, "pro")).unwrap();

    // Version 1, on the pro plan through the account.
    let t = Instant::now();
    let p = repo::publish_tree_new(&inst, &seed, Some("scale".into()), true, &|k| repo::build_files(&files, k), &no_progress).unwrap();
    let publish_secs = t.elapsed().as_secs_f64();
    let pin = PinId::parse(&p.published.pin).unwrap();
    let index = kunai_cli::index_of(&seed, &pin).unwrap();
    let store_after_v1 = du(&Path::new(&data).join("store"));
    println!("v1: {} blocks, {:.1} MiB in {publish_secs:.1}s", p.sent.blocks, mib(p.sent.bytes));
    kubo_done(&srv.state);
    report["v1"] = json!({
        "secs": publish_secs, "blocks": p.sent.blocks, "mib": mib(p.sent.bytes),
        "store_mib": mib(store_after_v1), "db_mib": mib(std::fs::metadata(format!("{data}/kunai.db")).unwrap().len()),
        "kubo_repo_mib": kubo_repo_size().map(mib),
    });

    // Twenty more versions of ten changed files each.
    let mut rng = Rng(42);
    let mut versions = vec![];
    let mut roots = vec![(1u64, kunai_core::cids::parse(inst.pin_info(&pin).unwrap()["versions"][0]["content_cid"].as_str().unwrap_or_default()).ok())];
    let mut per_version = vec![];
    for v in 2..=21u64 {
        let changed = change(&src, v, &mut rng);
        let t0 = Instant::now();
        let (files, _) = dir::read_dir(&src, dir::Keep::Source).unwrap();
        let read_secs = t0.elapsed().as_secs_f64();
        kubo_done(&srv.state);
        let (r0, w0, _) = srv.state.store.counters.get();
        let rows0 = held_rows(&data).len();
        let t = Instant::now();
        let mut built = 0usize;
        let up = repo::update_tree(
            &inst,
            &seed,
            &pin,
            None,
            &|root, state| {
                let mut fetch = |c: &Cid| inst.block(c);
                let d = dir::build_update(&mut fetch, state.record.tree, &Default::default(), &files, root)?;
                Ok(d)
            },
            &no_progress,
        )
        .unwrap();
        let secs = t.elapsed().as_secs_f64();
        // Counted with what the version costs after the answer: its import.
        kubo_done(&srv.state);
        let (r1, w1, _) = srv.state.store.counters.get();
        let rows1 = held_rows(&data).len();
        built += up.sent.blocks;
        // Only the changed files and the directories above them: at most
        // 4 directory levels plus the root per changed file, plus (version
        // 5) one chunk and the chunk list of the large binary.
        let dirs_above: HashSet<String> = changed
            .iter()
            .flat_map(|p| {
                let segs: Vec<&str> = p.split('/').collect();
                (0..segs.len()).map(move |k| segs[..k].join("/")).collect::<Vec<_>>()
            })
            .collect();
        let expect = changed.len() + dirs_above.len() + usize::from(v == 5) - usize::from(v == 12);
        assert_eq!(up.sent.blocks, expect, "v{v}: changed {changed:?}");
        assert!(up.sent.bytes < 2 << 20, "v{v}: {} bytes uploaded", up.sent.bytes);
        // The server writes the new blocks, the version and head records:
        // nothing in proportion to the 10,000 files.
        assert_eq!(w1 - w0, up.sent.blocks as u64 + 2, "v{v}: block store writes");
        assert!(r1 - r0 <= 6 * up.sent.blocks as u64 + 40, "v{v}: {} block store reads", r1 - r0);
        assert!(rows1.abs_diff(rows0) <= up.sent.blocks + 2, "v{v}: held rows {rows0} -> {rows1}");
        println!("v{v}: {} blocks, {} bytes, {secs:.2}s (+{read_secs:.2}s reading the directory)", up.sent.blocks, up.sent.bytes);
        per_version.push(json!({
            "n": v, "blocks": up.sent.blocks, "bytes": up.sent.bytes, "asked": up.sent.asked,
            "secs": secs, "read_dir_secs": read_secs, "store_writes": w1 - w0, "store_reads": r1 - r0,
        }));
        let info = inst.pin_info(&pin).unwrap();
        let root = info["versions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["n"] == v)
            .and_then(|x| x["content_cid"].as_str())
            .map(|c| kunai_core::cids::parse(c).unwrap());
        roots.push((v, root));
        versions.push(changed);
        let _ = built;
    }
    report["versions"] = json!(per_version);
    let store_after_v21 = du(&Path::new(&data).join("store"));
    kubo_done(&srv.state);
    report["after_21_versions"] = json!({
        "store_mib": mib(store_after_v21), "db_mib": mib(std::fs::metadata(format!("{data}/kunai.db")).unwrap().len()),
        "kubo_repo_mib": kubo_repo_size().map(mib),
    });

    // Every version is readable and verified, including the first.
    let rv = dir::open_version(&inst, &Reader::owner(&seed, &pin, Which::Number(1)).unwrap()).unwrap();
    let dir::At::File(c) = dir::resolve(&inst, &rv, BIG).unwrap() else { panic!() };
    assert_eq!(dir::read_file(&inst, &c).unwrap().len(), BIG_SIZE);

    // Unpin version 11: exactly the blocks no other version uses go.
    let root_of = |n: u64| roots.iter().find(|r| r.0 == n).unwrap().1.unwrap();
    let mut others = HashSet::new();
    for n in (1..=21).filter(|&n| n != 11) {
        others.extend(all_blocks(&srv, &root_of(n)));
    }
    let v11 = all_blocks(&srv, &root_of(11));
    let only11: Vec<&Cid> = v11.iter().filter(|c| !others.contains(c)).collect();
    assert!(!only11.is_empty() && only11.len() < 60, "{} blocks only in version 11", only11.len());
    let gc = || rt().block_on(async { while kunai_server::gc::run(&srv.state, 100_000).await.unwrap() {} });
    // First what the 20 updates left to delete: the heads they replaced. The
    // background loop may have deleted some already.
    gc();
    let (_, _, d0) = srv.state.store.counters.get();
    let t = Instant::now();
    kunai_cli::unpin(&inst, &seed, &pin, Some(11)).unwrap();
    gc();
    let unpin_secs = t.elapsed().as_secs_f64();
    let (_, _, d1) = srv.state.store.counters.get();
    assert_eq!(d1 - d0, only11.len() as u64, "deletes: exactly the blocks only version 11 used");
    assert!(only11.iter().all(|c| !stored(&srv, c)));
    assert!(others.iter().all(|c| stored(&srv, c)), "every block another version uses stays");
    if let Some(k) = std::env::var("KUNAI_TEST_KUBO").ok().map(|u| kunai_server::kubo::Kubo::new(&u, true)) {
        let t = Instant::now();
        rt().block_on(kunai_server::kubo_queue::settle(&srv.state)).unwrap();
        println!("Kubo: queue worked off in {:.2}s", t.elapsed().as_secs_f64());
        rt().block_on(async {
            assert_eq!(k.pin_type(&root_of(11).to_string()).await.unwrap(), None, "version 11's root is unpinned");
            assert_eq!(k.pin_type(&root_of(21).to_string()).await.unwrap().as_deref(), Some("direct"));
            for c in &only11 {
                assert!(!k.has_block(&c.to_string()).await, "{c} left Kubo");
            }
            assert!(!k.has_block(&root_of(10).to_string()).await, "only what a branch points at is announced");
        });
    }
    println!("unpin v11: {} blocks deleted in {unpin_secs:.2}s", only11.len());
    report["unpin_middle"] = json!({ "deleted_blocks": only11.len(), "secs": unpin_secs, "store_deletes": d1 - d0 });

    // Reindex from the block store gives the same index.
    let before = held_rows(&data);
    {
        let d = kunai_server::db::Db::open(&format!("{data}/kunai.db")).unwrap();
        d.conn().execute_batch("DELETE FROM versions; DELETE FROM held; DELETE FROM usage; DELETE FROM pins;").unwrap();
    }
    let t = Instant::now();
    rt().block_on(kunai_server::admin::reindex(srv.cfg.clone())).unwrap();
    let reindex_secs = t.elapsed().as_secs_f64();
    assert_eq!(before, held_rows(&data), "reindex rebuilds the same held counts");

    // Backup, restore into a fresh data directory, read from it.
    let bk = tempfile::tempdir().unwrap();
    let t = Instant::now();
    rt().block_on(kunai_server::admin::backup(srv.cfg.clone(), bk.path().to_str().unwrap())).unwrap();
    let backup_secs = t.elapsed().as_secs_f64();
    let d2 = tempfile::tempdir().unwrap();
    let mut cfg2 = srv.cfg.clone();
    cfg2 = cfg2.at(d2.path().to_str().unwrap());
    let t = Instant::now();
    rt().block_on(kunai_server::admin::restore(cfg2.clone(), bk.path().to_str().unwrap(), false, false)).unwrap();
    let restore_secs = t.elapsed().as_secs_f64();
    let c2 = cfg2.clone();
    let srv2 = start(move |c| *c = c.clone().at(&c2.data));
    let inst2 = Instance::new(&srv2.base);
    let out2 = work.path().join("restored-copy");
    let rv = dir::open_version(&inst2, &Reader::owner(&seed, &pin, Which::Latest).unwrap()).unwrap();
    let t = Instant::now();
    let w = dir::write_tree(&inst2, Some(&inst2), &rv, "", &out2).unwrap();
    let get_secs = t.elapsed().as_secs_f64();
    assert_eq!(w.files, 9996, "9,994 generated files, README and the binary; version 12 added one and deleted one");
    assert_eq!(std::fs::read(out2.join(BIG)).unwrap(), std::fs::read(src.join(BIG)).unwrap());
    println!("reindex {reindex_secs:.1}s, backup {backup_secs:.1}s, restore {restore_secs:.1}s, get -o {get_secs:.1}s");
    report["reindex_secs"] = json!(reindex_secs);
    report["backup"] = json!({ "secs": backup_secs, "mib": mib(du(bk.path())) });
    report["restore_secs"] = json!(restore_secs);
    report["get_secs"] = json!(get_secs);
    drop(srv2);

    // A share link gives all of it, read and checked on this machine, and
    // through the server; revoked, it gives nothing.
    let made = kunai_cli::share::create(&inst, &seed, &pin, &Default::default()).unwrap();
    let link = kunai_core::links::parse(&made.link).unwrap();
    let t = Instant::now();
    let rv = dir::open_version(&inst, &open::open(&inst, &link).unwrap()).unwrap();
    let out = work.path().join("shared-copy");
    dir::write_tree(&inst, Some(&inst), &rv, "", &out).unwrap();
    let shared_secs = t.elapsed().as_secs_f64();
    assert_eq!(std::fs::read(out.join(BIG)).unwrap(), std::fs::read(src.join(BIG)).unwrap());
    assert_eq!(std::fs::read_link(out.join("pkg05/up")).unwrap(), Path::new("../pkg04"));
    let t = Instant::now();
    let http = reqwest::blocking::Client::builder().timeout(None).build().unwrap();
    let tar = http.get(format!("{}/bundle", made.link)).send().unwrap().bytes().unwrap();
    let bundle_secs = t.elapsed().as_secs_f64();
    assert!(tar.len() as u64 > 190 << 20, "{} bytes", tar.len());
    kunai_cli::share::revoke(&inst, &seed, &pin, &kunai_core::cids::parse(&made.id).unwrap()).unwrap();
    assert!(open::open(&inst, &link).is_err());
    assert_eq!(http.get(format!("{}/bundle", made.link)).send().unwrap().status(), 404);
    println!("by share link: get -o {shared_secs:.1}s, bundle {bundle_secs:.1}s");
    report["share_link"] = json!({ "get_secs": shared_secs, "bundle_secs": bundle_secs });
    let _ = index;

    report["final"] = json!({
        "data_mib": mib(du(Path::new(&data))), "store_mib": mib(du(&Path::new(&data).join("store"))),
        "kubo_repo_mib": kubo_repo_size().map(mib),
    });
    std::fs::write(&report_path, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
}

/// The same repository is refused on the free plan: the CLI says so before
/// uploading, and the server refuses to stage more than a version may hold.
#[test]
#[ignore = "builds a 200 MiB repository; run scripts/scale-test.sh"]
fn free_plan_refuses_the_scale_repository() {
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("repo");
    generate(&src);
    let (files, _) = dir::read_dir(&src, dir::Keep::Source).unwrap();
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let e = repo::publish_tree_new(&inst, &seed, None, false, &|k| repo::build_files(&files, k), &no_progress).unwrap_err().to_string();
    assert!(e.contains("free plan's file_size limit") && e.contains("50 MiB") && e.contains("allows 25 MiB"), "{e}");
    let without_big: BTreeMap<String, FileNode> = files.iter().filter(|(k, _)| k.as_str() != BIG).map(|(k, v)| (k.clone(), v.clone())).collect();
    let e = repo::publish_tree_new(&inst, &seed, None, false, &|k| repo::build_files(&without_big, k), &no_progress).unwrap_err().to_string();
    assert!(e.contains("free plan's bytes_per_version limit") && e.contains("allows 100 MiB"), "{e}");
    // Past the client: staging more than bytes_per_version is refused.
    let draft = repo::build_files(&files, &seed.root_key(0, 0)).unwrap();
    let need: Vec<Cid> = draft.blocks.keys().chain(draft.pieces.keys()).copied().collect();
    let e = repo::stage_all(&inst, &seed, 0, &need, &draft.stock(), &inst.usage(&seed, Some(0)).unwrap(), &no_progress).unwrap_err();
    let e = format!("{e:#}");
    assert!(e.contains("the free plan allows 100 MiB per version"), "{e}");
}
