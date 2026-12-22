//! Bulk transfer on a real kunai-server in-process: a version as one CAR
//! stream, staging from a CAR stream, and publishing several versions in
//! one request. With KUNAI_TEST_KUBO and KUNAI_TEST_GATEWAY set, streams
//! from Kubo's gateway are read too.

use kunai_cli::Instance;
use kunai_cli::car::{self as ccar, CarSource, Job, Spool};
use kunai_cli::pace::Body;
use kunai_cli::repo::{self, FileNode, Signed, TreeDraft};
use kunai_core::build;
use kunai_core::car::{self, Decoder};
use kunai_core::cids::{self, Cid};
use kunai_core::fetch::{self, Source};
use kunai_core::keys::Seed;
use kunai_core::pinid::PinId;
use kunai_core::tree::{self, Access};
use kunai_core::verify::PinState;
use kunai_core::wire;
use kunai_server::{AppState, Config};
use reqwest::blocking::{Client, Response};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};
use std::sync::OnceLock;

struct Srv {
    base: String,
    cfg: Config,
    state: AppState,
    _dir: tempfile::TempDir,
}

fn start(tweak: impl FnOnce(&mut Config)) -> Srv {
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    let d = DIR.get_or_init(|| tempfile::tempdir().unwrap());
    // SAFETY: the same value every time, set before any request.
    unsafe { std::env::set_var("KUNAI_CONFIG_DIR", d.path()) };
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

/// Wait until nothing is queued for Kubo (D122).
fn kubo_done(base: &str) {
    let c = reqwest::blocking::Client::new();
    for _ in 0..1200 {
        let h: serde_json::Value = c.get(format!("{base}/healthz")).send().unwrap().json().unwrap();
        if h["kubo_queue"]["depth"] == 0 {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("still queued for Kubo after a minute");
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Runtime::new().unwrap()
}

fn http() -> Client {
    Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).build().unwrap()
}

fn no_progress(_: usize, _: usize, _: u64, _: u64) {}

fn file(data: impl Into<Vec<u8>>) -> FileNode {
    FileNode::File { data: data.into(), exec: false }
}

fn noise(n: usize, tag: u32) -> Vec<u8> {
    (0..n as u32).map(|i| (i.wrapping_add(tag).wrapping_mul(2654435761) >> 13) as u8).collect()
}

/// `dirs` × `per` small files two levels down, and one chunked file.
fn sample(dirs: usize, per: usize, tag: &str) -> BTreeMap<String, FileNode> {
    let mut m = BTreeMap::new();
    for d in 0..dirs {
        for f in 0..per {
            m.insert(format!("d{d}/sub/f{f}.txt"), file(format!("{tag} file {d}/{f}\n")));
        }
    }
    m.insert("assets/big.bin".into(), file(noise(2 * (1 << 20) + 12345, 0)));
    m.insert("README.md".into(), file(format!("# {tag}\n")));
    m
}

fn draft(files: &BTreeMap<String, FileNode>) -> TreeDraft {
    repo::build_files(files, None).unwrap()
}

fn publish(inst: &Instance, seed: &Seed, files: &BTreeMap<String, FileNode>, private: bool) -> PinId {
    let p = repo::publish_tree_new(inst, seed, private, Some("repo".into()), false, &|seal| repo::build_files(files, seal), &no_progress).unwrap();
    PinId::parse(&p.published.pin).unwrap()
}

fn update(inst: &Instance, seed: &Seed, pin: &PinId, files: &BTreeMap<String, FileNode>) {
    repo::update_tree(inst, seed, pin, Some("repo".into()), &|seal, _| repo::build_files(files, seal), &no_progress).unwrap();
}

fn state(inst: &Instance, pin: &PinId) -> PinState {
    fetch::latest(inst, pin, kunai_cli::now()).unwrap().0
}

/// (record CID, root) of version `n`.
fn version(inst: &Instance, pin: &PinId, n: u64) -> (Cid, Cid) {
    let (st, _, latest) = fetch::latest(inst, pin, kunai_cli::now()).unwrap();
    let mut at = (st.version, latest);
    while at.1.n > n {
        let c = at.1.prev.unwrap();
        at = (c, kunai_core::verify::verify_version(pin, &c, &inst.block(&c).unwrap()).unwrap());
    }
    (at.0, at.1.body_cid())
}

fn get(url: &str, accept: &str) -> Response {
    let mut r = http().get(url);
    if !accept.is_empty() {
        r = r.header("Accept-Encoding", accept);
    }
    r.send().unwrap()
}

/// Decode a whole stream: its roots and its blocks in order.
fn decode(b: &[u8]) -> (Vec<Cid>, Vec<(Cid, Vec<u8>)>) {
    let mut d = Decoder::new(1 << 20);
    d.feed(b);
    let roots = d.roots().unwrap().unwrap().to_vec();
    let mut out = vec![];
    while let Some(x) = d.next_block().unwrap() {
        out.push(x);
    }
    d.finish().unwrap();
    (roots, out)
}

fn set(blocks: &[(Cid, Vec<u8>)]) -> HashSet<Cid> {
    blocks.iter().map(|b| b.0).collect()
}

fn code(r: Response) -> (u16, String) {
    let s = r.status().as_u16();
    let v: serde_json::Value = serde_json::from_str(&r.text().unwrap()).unwrap_or_default();
    (s, v["error"].as_str().unwrap_or_default().to_string())
}

// ------------------------------------------------------------ one-stream fetch

/// A version's stream holds its record and every block under its root,
/// once, parents first, and nothing of older versions; `have` leaves out
/// what the named version holds; compression changes only the wire.
#[test]
fn a_version_is_one_stream() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let mut files = sample(6, 12, "v1");
    let d1 = draft(&files);
    let pin = publish(&inst, &seed, &files, false);
    files.insert("d2/sub/f3.txt".into(), file("changed\n"));
    files.remove("d1/sub/f1.txt");
    let d2 = draft(&files);
    update(&inst, &seed, &pin, &files);
    let (v1, _) = version(&inst, &pin, 1);
    let (v2, root2) = version(&inst, &pin, 2);

    let r = get(&format!("{}/v/{v2}/car", srv.base), "");
    assert_eq!(r.status(), 200);
    assert!(r.headers()["content-type"].to_str().unwrap().starts_with(car::MEDIA_TYPE));
    assert!(r.headers().get("content-encoding").is_none());
    assert_eq!(r.headers()["vary"], "Accept-Encoding");
    assert_eq!(r.headers()["cache-control"], "private, no-cache");
    let plain = r.bytes().unwrap();
    let (roots, blocks) = decode(&plain);
    assert_eq!(roots, vec![v2]);
    assert_eq!(blocks[0].0, v2);
    assert_eq!(blocks[1].0, root2);
    let want: HashSet<Cid> = d2.blocks.keys().copied().chain([v2]).collect();
    assert_eq!(blocks.len(), want.len(), "each block once");
    assert_eq!(set(&blocks), want, "the record, the trees and the files, nothing of version 1");
    let mut linked = HashSet::from([v2, root2]);
    for (c, b) in &blocks[1..] {
        assert!(linked.contains(c), "{c} came before its parent");
        linked.extend(car::links(c, b).unwrap().into_vec());
    }

    // The same stream by pin, by number, and compressed.
    for path in [format!("p/{pin}/car"), format!("p/{pin}/v/2/car")] {
        assert_eq!(set(&decode(&get(&format!("{}/{path}", srv.base), "").bytes().unwrap()).1), want);
    }
    let r = get(&format!("{}/v/{v2}/car", srv.base), "gzip, zstd");
    assert_eq!(r.headers()["content-encoding"], "zstd");
    let z = r.bytes().unwrap();
    assert!(z.len() < plain.len());
    assert_eq!(set(&decode(&zstd::decode_all(&z[..]).unwrap()).1), want);
    let r = get(&format!("{}/v/{v2}/car", srv.base), "gzip, zstd;q=0");
    assert_eq!(r.headers()["content-encoding"], "gzip");
    let mut g = vec![];
    flate2::read::GzDecoder::new(&r.bytes().unwrap()[..]).read_to_end(&mut g).unwrap();
    assert_eq!(set(&decode(&g).1), want);

    // Only what version 1 lacks, and the reads follow the difference.
    let before = srv.state.store.1.get().0;
    let r = get(&format!("{}/v/{v2}/car?have={v1}", srv.base), "");
    assert_eq!(r.headers()["cache-control"], "no-store");
    let (_, diff) = decode(&r.bytes().unwrap());
    let new: HashSet<Cid> = d2.blocks.keys().filter(|c| !d1.blocks.contains_key(c)).copied().chain([v2]).collect();
    assert_eq!(set(&diff), new);
    let reads = srv.state.store.1.get().0 - before;
    assert!(reads <= 2 * new.len() as u64 + 4, "{reads} reads for {} blocks", new.len());
    // Backwards works as well, and a version against itself is its record.
    let back: HashSet<Cid> = d1.blocks.keys().filter(|c| !d2.blocks.contains_key(c)).copied().chain([v1]).collect();
    assert_eq!(set(&decode(&get(&format!("{}/v/{v1}/car?have={v2}", srv.base), "").bytes().unwrap()).1), back);
    assert_eq!(decode(&get(&format!("{}/v/{v2}/car?have={v2}", srv.base), "").bytes().unwrap()).1.len(), 1);

    // A chunked file that changed in one place comes with all its chunks:
    // a client that keeps files rather than blocks can rebuild it.
    let mut big = noise(2 * (1 << 20) + 12345, 0);
    big[0] ^= 1;
    files.insert("assets/big.bin".into(), file(big));
    update(&inst, &seed, &pin, &files);
    let (v3, _) = version(&inst, &pin, 3);
    let (_, diff) = decode(&get(&format!("{}/v/{v3}/car?have={v2}", srv.base), "").bytes().unwrap());
    let d3 = draft(&files);
    let lists: Vec<Vec<Cid>> = d3.blocks.iter().filter_map(|(c, b)| match car::links(c, b).unwrap() {
        car::Links::Chunks(l) => Some(l),
        _ => None,
    }).collect();
    assert_eq!((lists.len(), lists[0].len()), (1, 3));
    assert!(lists[0].iter().all(|c| set(&diff).contains(c)));
}

/// The rules of the other routes: names that are not canonical, unknown
/// and foreign `have` versions, removed and denied content.
#[test]
fn streams_follow_the_rules_of_other_routes() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let mut files = sample(2, 3, "rules");
    let pin = publish(&inst, &seed, &files, false);
    files.insert("bad.txt".into(), file("take this down\n"));
    update(&inst, &seed, &pin, &files);
    let other = publish(&inst, &seed, &sample(1, 1, "other"), false);
    let ((v1, _), (v2, _), (w1, _)) = (version(&inst, &pin, 1), version(&inst, &pin, 2), version(&inst, &other, 1));
    let status = |path: String| get(&format!("{}/{path}", srv.base), "").status().as_u16();

    // Other spellings are answered as on the version's raw route.
    for id in [v2.to_string().to_uppercase(), format!("{v2}%20"), "nonsense".into()] {
        assert_eq!(status(format!("v/{id}/car")), status(format!("v/{id}/raw")), "{id}");
        assert_ne!(status(format!("v/{id}/car")), 200);
        assert!((400..500).contains(&status(format!("v/{v2}/car?have={id}"))), "{id}");
    }
    assert_eq!(status(format!("v/{v2}/car?have={w1}")), 404, "a version of another pin");
    assert_eq!(status(format!("v/{v2}/car?have={}", draft(&files).root.cid)), 404, "a block that is no version");

    // One denied block is left out of the stream; the rest is sent.
    let (bad, _) = tree::build_file("bad.txt", b"take this down\n", false, None).unwrap();
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &bad.cid.to_string(), "test")).unwrap();
    let (_, blocks) = decode(&get(&format!("{}/v/{v2}/car", srv.base), "").bytes().unwrap());
    let mut want: HashSet<Cid> = draft(&files).blocks.keys().copied().chain([v2]).collect();
    assert!(want.remove(&bad.cid));
    assert_eq!(set(&blocks), want);
    // And the client is told why when it asks for it alone.
    assert_eq!(status(format!("api/v1/blocks/{}", bad.cid)), 451);

    // A removed version has no stream, and as `have` it leaves nothing out.
    kunai_cli::unpin(&inst, &seed, &pin, Some(1)).unwrap();
    assert_eq!(status(format!("v/{v1}/car")), 410);
    assert_eq!(set(&decode(&get(&format!("{}/v/{v2}/car?have={v1}", srv.base), "").bytes().unwrap()).1), want);
    // A denied version and a denied pin have none.
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &w1.to_string(), "test")).unwrap();
    assert_eq!(status(format!("v/{w1}/car")), 451);
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &pin.to_string(), "test")).unwrap();
    for p in [format!("v/{v2}/car"), format!("p/{pin}/car"), format!("p/{pin}/v/2/car")] {
        assert_eq!(status(p), 451);
    }
}

/// A private pin's stream is ciphertext: no file name or text is in it,
/// the server takes no key, and the owner decrypts what arrives.
#[test]
fn private_streams_are_ciphertext() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let mut files = sample(2, 3, "hidden words");
    files.insert("private-directory/private-file.txt".into(), FileNode::File { data: b"hidden words\n".to_vec(), exec: false });
    let pin = publish(&inst, &seed, &files, true);
    let (v, root) = version(&inst, &pin, 1);
    let r = get(&format!("{}/v/{v}/car", srv.base), "zstd");
    assert!(r.headers().get("content-encoding").is_none(), "ciphertext is not compressed again");
    let b = r.bytes().unwrap();
    // Long words only: two megabytes of ciphertext hold any given three
    // bytes about once in eight runs.
    for word in ["hidden words", "README", "big.bin", "private-directory", "private-file"] {
        assert!(!b.windows(word.len()).any(|w| w == word.as_bytes()), "{word:?} in the clear");
    }

    let dir = tempfile::tempdir().unwrap();
    let spool = Spool::start(&inst.car(), vec![Job { version: v, body: root, have: None }], dir.path(), true).unwrap();
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "nothing named is left on disk");
    let (_, head, record) = fetch::latest(&inst, &pin, kunai_cli::now()).unwrap();
    let link = seed.link_key(kunai_cli::index_of(&seed, &pin).unwrap(), head.generation.unwrap());
    let keys = |e: u64| kunai_core::verify::unwrap_content_key(&head, &link, e);
    let access = Access::Private { pin: *pin.public(), keys: &keys };
    let mut src = |c: &Cid| Ok(spool.block(c).unwrap().expect("the stream brings every block"));
    let r = tree::resolve(&access, &mut src, &root, record.enc.as_ref().map(|e| e.epoch), "assets/big.bin").unwrap();
    assert_eq!(tree::read_file(&access, &mut src, &r.child.unwrap()).unwrap(), noise(2 * (1 << 20) + 12345, 0));
}

/// No more than `max_streams` at once, and a quarter per address; what is
/// refused can be fetched another way at once.
#[test]
fn streams_are_limited() {
    let srv = start(|c| c.max_streams = 4);
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let files = sample(2, 3, "busy");
    let pin = publish(&inst, &seed, &files, false);
    let (v, root) = version(&inst, &pin, 1);
    let url = format!("{}/v/{v}/car", srv.base);
    let held = srv.state.streams.open("127.0.0.1").map_err(|_| ()).unwrap();
    let r = get(&url, "");
    assert!(r.headers().contains_key("retry-after"));
    assert_eq!(code(r).0, 503);
    let dir = tempfile::tempdir().unwrap();
    let job = Job { version: v, body: root, have: None };
    let spool = Spool::start(&inst.car(), vec![job], dir.path(), false).unwrap();
    assert!(spool.block(&root).unwrap().is_none(), "the caller falls back to single blocks");
    let spool = Spool::start(&inst.car(), vec![job], dir.path(), true).unwrap();
    assert!(spool.block(&root).is_err(), "unless streams were demanded");
    drop(held);
    let others: Vec<_> = (0..4).map(|i| srv.state.streams.open(&format!("10.0.0.{i}")).map_err(|_| ()).unwrap()).collect();
    assert_eq!(get(&url, "").status(), 503, "full");
    drop(others);
    assert_eq!(get(&url, "").bytes().map(|b| decode(&b).1.len()).unwrap(), draft(&files).blocks.len() + 1);
    // A finished stream frees its place, and so does one the client left.
    let mut left = get(&url, "");
    left.read_exact(&mut [0u8; 100]).unwrap();
    drop(left);
    for _ in 0..100 {
        if srv.state.streams.running() == 0 {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("a stream is still counted");
}

/// Serves one prepared answer to every request.
fn fake(status: &'static str, ctype: &'static str, body: Vec<u8>, promised: usize) -> String {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for c in l.incoming() {
            let mut c = c.unwrap();
            let _ = c.read(&mut [0u8; 8192]);
            let _ = c.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {promised}\r\nConnection: close\r\n\r\n").as_bytes());
            let _ = c.write_all(&body);
        }
    });
    base
}

/// Every block of a stream is checked against its CID and must belong to
/// the version; a stream that is wrong, cut short or not one at all brings
/// what was right in it, and the rest is left to single requests.
#[test]
fn a_bad_stream_brings_nothing_bad() {
    let files = sample(2, 3, "bad");
    let d = draft(&files);
    let seed = Seed::generate();
    let p = build::prepare_publish_tree(&seed, 0, None, &d.root, None, false, kunai_cli::now()).unwrap();
    let (v, root) = (p.version_cid, d.root.cid);
    let record = p.body.version.clone().unwrap();
    let (readme, rb) = tree::build_file("README.md", b"# bad\n", false, None).unwrap();
    let good = |cut: Option<usize>, last: &[u8]| {
        let mut b = car::header(&[v]);
        car::put_block(&mut b, &v, &record);
        car::put_block(&mut b, &root, &d.blocks[&root]);
        car::put_block(&mut b, &readme.cid, last);
        b.truncate(b.len() - cut.unwrap_or(0));
        b
    };
    let run = |base: &str, want: &Cid| {
        let dir = tempfile::tempdir().unwrap();
        let s = Spool::start(&CarSource::instance(base, http()), vec![Job { version: v, body: root, have: None }], dir.path(), false).unwrap();
        (s.block(want).unwrap(), s.block(&root).unwrap(), s.failed())
    };
    let ct = "application/vnd.ipld.car; version=1";
    // As it should be.
    let b = good(None, &rb[0].1);
    let n = b.len();
    let (got, r, failed) = run(&fake("200 OK", ct, b, n), &readme.cid);
    assert_eq!((got.as_deref(), r.is_some(), failed), (Some(&b"# bad\n"[..]), true, None));
    // One byte wrong: the block is not kept, whatever came before it is.
    let b = good(None, b"# baD\n");
    let (got, r, failed) = run(&fake("200 OK", ct, b, n), &readme.cid);
    assert!(got.is_none() && r.is_some() && failed.is_some(), "{failed:?}");
    // Cut inside a block, by a server that promised more.
    let (got, r, failed) = run(&fake("200 OK", ct, good(Some(3), &rb[0].1), n), &readme.cid);
    assert!(got.is_none() && r.is_some() && failed.is_some(), "{failed:?}");
    // Cut inside a block, with a clean end.
    let (got, _, failed) = run(&fake("200 OK", ct, good(Some(3), &rb[0].1), n - 3), &readme.cid);
    assert!(got.is_none() && failed.is_some(), "{failed:?}");
    // A sound block nothing links to.
    let (stray, sb) = tree::build_file("stray", b"stray\n", false, None).unwrap();
    let mut b = good(None, &rb[0].1);
    car::put_block(&mut b, &stray.cid, &sb[0].1);
    let n2 = b.len();
    let (got, _, failed) = run(&fake("200 OK", ct, b, n2), &stray.cid);
    assert!(got.is_none() && failed.unwrap().contains("not part of the version"));
    // Not a stream.
    let (got, r, _) = run(&fake("200 OK", "text/html", good(None, &rb[0].1), n), &readme.cid);
    assert!(got.is_none() && r.is_none());
    let (got, r, _) = run(&fake("404 Not Found", ct, vec![], 0), &readme.cid);
    assert!(got.is_none() && r.is_none());
}

/// Any IPFS gateway that serves CAR is a source of streams: Kubo's.
#[test]
fn kubo_gateway_streams() {
    let Ok(gw) = std::env::var("KUNAI_TEST_GATEWAY") else {
        eprintln!("skipped: set KUNAI_TEST_KUBO and KUNAI_TEST_GATEWAY");
        return;
    };
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    for private in [false, true] {
        let mut files = sample(3, 4, "gateway");
        let pin = publish(&inst, &seed, &files, private);
        files.insert("new.txt".into(), file("new\n"));
        update(&inst, &seed, &pin, &files);
        kubo_done(&srv.base);
        let (v, root) = version(&inst, &pin, 2);
        let want = set(&decode(&get(&format!("{}/v/{v}/car", srv.base), "").bytes().unwrap()).1);
        let dir = tempfile::tempdir().unwrap();
        let s = Spool::start(&CarSource::gateway(&gw, http()), vec![Job { version: v, body: root, have: None }], dir.path(), true).unwrap();
        for c in want.iter().filter(|c| **c != v) {
            assert!(s.block(c).unwrap().is_some(), "{c} is not in the gateway's stream");
        }
        assert_eq!(s.received().blocks, want.len() - 1, "and nothing else");
    }
}

/// The CLI gets the same directory whichever way the blocks come.
#[test]
fn get_is_the_same_by_stream_and_by_block() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    for private in [false, true] {
        let files = sample(2, 5, "same");
        let pin = publish(&inst, &seed, &files, private);
        let index = kunai_cli::index_of(&seed, &pin).unwrap();
        let mut link = format!("{}/p/{pin}", srv.base);
        if private {
            let head = fetch::latest(&inst, &pin, kunai_cli::now()).unwrap().1;
            link = format!("{link}?k={}", kunai_core::util::b64url(&seed.link_key(index, head.generation.unwrap())));
        }
        let mut out: Vec<BTreeMap<String, Vec<u8>>> = vec![];
        for mode in ["stream", "per-block"] {
            let t = tempfile::tempdir().unwrap();
            let dest = t.path().join("out");
            let o = std::process::Command::new(kunai_bin())
                .args(["get", &link, "-o", dest.to_str().unwrap()])
                .env("KUNAI_TRANSFER", mode)
                .env("KUNAI_CONFIG_DIR", t.path().join("cfg"))
                .env("NO_PROXY", "127.0.0.1")
                .output()
                .unwrap();
            assert!(o.status.success(), "{mode}: {}", String::from_utf8_lossy(&o.stderr));
            let mut m = BTreeMap::new();
            for (path, _) in &files {
                m.insert(path.clone(), std::fs::read(dest.join(path)).unwrap());
            }
            out.push(m);
        }
        assert_eq!(out[0], out[1]);
        for (path, f) in &files {
            let FileNode::File { data, .. } = f else {
                continue;
            };
            assert_eq!(&out[0][path], data, "{path}");
        }
    }
}

/// The kunai binary, built by cargo beside this test.
fn kunai_bin() -> std::path::PathBuf {
    static BIN: OnceLock<std::path::PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let dir = std::env::current_exe().unwrap().parent().unwrap().parent().unwrap().to_path_buf();
        let release = dir.file_name().is_some_and(|n| n == "release");
        let mut c = std::process::Command::new(env!("CARGO"));
        c.args(["build", "-q", "-p", "kunai-cli", "--bin", "kunai"]);
        if release {
            c.arg("--release");
        }
        assert!(c.status().unwrap().success());
        dir.join("kunai")
    })
    .clone()
}

// ------------------------------------------------------------ staging by stream

struct Upload {
    cids: Vec<Cid>,
    blocks: HashMap<Cid, Vec<u8>>,
}

fn upload(n: usize, size: usize, tag: u32) -> Upload {
    let mut u = Upload { cids: vec![], blocks: HashMap::new() };
    for i in 0..n {
        let mut b = noise(size, tag + i as u32 * 7919);
        b.extend_from_slice(&(i as u32).to_le_bytes());
        let c = cids::raw_cid(&b);
        u.cids.push(c);
        u.blocks.insert(c, b);
    }
    u
}

fn command(seed: &Seed, index: u64, base: &str, op: &str, cids: &[Cid]) -> String {
    let c = build::sign_command(&seed.pin_key(index), base, op, Some(wire::batch_target(cids)), kunai_cli::now()).unwrap();
    kunai_core::util::b64url(&kunai_core::records::to_cbor(&c))
}

fn post_car(srv: &Srv, cmd: &str, body: Vec<u8>, enc: Option<&str>) -> Response {
    let mut r = http().post(format!("{}/api/v1/stage/car", srv.base)).header("Content-Type", car::MEDIA_TYPE).header(wire::COMMAND_HEADER, cmd).body(body);
    if let Some(e) = enc {
        r = r.header("Content-Encoding", e);
    }
    r.send().unwrap()
}

fn staged(inst: &Instance, seed: &Seed, cids: &[Cid]) -> usize {
    inst.have(seed, 0, cids).unwrap().1.len()
}

/// Many blocks in one request, plain or compressed, then a publish of them.
#[test]
fn blocks_are_staged_from_one_stream() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let u = upload(1500, 300, 1);
    let cmd = command(&seed, 0, &srv.base, "stage", &u.cids);
    let r = post_car(&srv, &cmd, ccar::encode(&u.cids, &u.blocks, false).unwrap(), None);
    assert_eq!(r.status(), 200);
    let v: serde_json::Value = r.json().unwrap();
    assert_eq!((v["staged"].as_u64(), v["bytes"].as_u64()), (Some(1500), Some(1500 * 304)));
    assert_eq!(staged(&inst, &seed, &u.cids), 1500);
    // Again, compressed: nothing is stored twice.
    let v: serde_json::Value = post_car(&srv, &cmd, ccar::encode(&u.cids, &u.blocks, true).unwrap(), Some("zstd")).json().unwrap();
    assert_eq!(v["staged"], 0);

    // The client's way: one request for a repository that takes many batches.
    let files = sample(20, 20, "bulk");
    let d = draft(&files);
    let (need, _) = repo::missing(&inst, &seed, 0, &d.root.cid, &d.blocks).unwrap();
    assert!(need.len() > 4 * wire::MAX_STAGE_BLOCKS);
    let usage = inst.usage(&seed, Some(0)).unwrap();
    let count = Count { inst: &inst, paths: Default::default() };
    repo::stage_all(&count, &seed, 0, &need, &d.blocks, &usage, true, &no_progress).unwrap();
    assert_eq!(*count.paths.lock().unwrap(), ["/api/v1/stage/car"]);
    let p = build::prepare_publish_tree(&seed, 0, None, &d.root, None, false, kunai_cli::now()).unwrap();
    inst.publish(&p).unwrap();
    // An instance that offers no streams gets batches.
    let u = upload(200, 100, 5);
    let count = Count { inst: &inst, paths: Default::default() };
    repo::stage_all(&count, &seed, 0, &u.cids, &u.blocks, &serde_json::json!({}), true, &no_progress).unwrap();
    assert_eq!(*count.paths.lock().unwrap(), ["/api/v1/stage"; 4]);
    assert_eq!(staged(&inst, &seed, &u.cids), 200);
}

/// Records the path of every signed request.
struct Count<'a> {
    inst: &'a Instance,
    paths: std::sync::Mutex<Vec<String>>,
}

impl Signed for Count<'_> {
    fn base(&self) -> &str {
        &self.inst.base
    }
    fn post(&self, path: &str, build: &mut dyn FnMut() -> anyhow::Result<Body>) -> anyhow::Result<serde_json::Value> {
        self.paths.lock().unwrap().push(path.into());
        self.inst.post(path, build)
    }
}

/// The signature covers the blocks and their order, every block is
/// checked, budgets hold, and a stream cut short can be resumed.
#[test]
fn staged_streams_are_checked() {
    let pdir = tempfile::tempdir().unwrap();
    let p = pdir.path().join("plans.toml");
    std::fs::write(&p, "default = \"tight\"\n[plans.tight]\nfiles_per_version = 1000\nbytes_per_version = \"64 MiB\"\nupload_burst = \"3 MiB\"\nupload_per_hour = \"1 KiB\"\n").unwrap();
    let plans = p.to_str().unwrap().to_string();
    let srv = start(|c| c.plans = Some(plans));
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let u = upload(20, 100, 1);
    let good = ccar::encode(&u.cids, &u.blocks, false).unwrap();
    let cmd = command(&seed, 0, &srv.base, "stage", &u.cids);
    let refused = |cmd: &str, body: Vec<u8>, enc: Option<&str>, want: u16| {
        let r = post_car(&srv, cmd, body, enc);
        assert_eq!(r.status().as_u16(), want, "{}", r.text().unwrap_or_default());
    };
    // No command, one for other blocks, operation or instance.
    refused("", good.clone(), None, 400);
    refused(&command(&seed, 0, &srv.base, "stage", &u.cids[1..]), good.clone(), None, 400);
    refused(&command(&seed, 0, &srv.base, "have", &u.cids), good.clone(), None, 400);
    refused(&command(&seed, 0, "http://other.example", "stage", &u.cids), good.clone(), None, 400);
    // Blocks in another order than the signed one, or one too many.
    let framed = |order: &[Cid]| {
        let mut b = car::header(&u.cids);
        order.iter().for_each(|c| car::put_block(&mut b, c, &u.blocks[c]));
        b
    };
    let mut swapped = u.cids.clone();
    swapped.swap(0, 1);
    refused(&cmd, framed(&swapped), None, 400);
    assert_eq!(staged(&inst, &seed, &u.cids), 0);
    let mut more = u.cids.clone();
    more.push(u.cids[0]);
    refused(&cmd, framed(&more), None, 400);
    // A block whose bytes are not its CID's.
    let mut bad = good.clone();
    let n = bad.len();
    bad[n - 1] ^= 1;
    refused(&cmd, bad, None, 400);
    assert!(staged(&inst, &seed, &u.cids[19..]) == 0, "the wrong block was not stored");
    refused(&cmd, good.clone(), Some("br"), 415);
    refused(&cmd, good.clone(), Some("zstd"), 400);
    // Cut short: the client is told, and what arrived whole is kept.
    let mut z = ccar::encode(&u.cids, &u.blocks, true).unwrap();
    z.truncate(z.len() - 1);
    refused(&cmd, z, Some("zstd"), 400);
    refused(&cmd, good[..n - 50].to_vec(), None, 400);
    assert_eq!(staged(&inst, &seed, &u.cids), 19);
    assert_eq!(post_car(&srv, &cmd, good, None).json::<serde_json::Value>().unwrap()["staged"], 1);

    // Zeroes that expand past the cap are stopped on the way.
    let mut e = zstd::stream::write::Encoder::new(vec![], 1).unwrap();
    e.write_all(&car::header(&u.cids)).unwrap();
    for _ in 0..200 {
        e.write_all(&vec![0u8; 1 << 20]).unwrap();
    }
    let bomb = e.finish().unwrap();
    assert!(bomb.len() < 1 << 20);
    refused(&cmd, bomb, Some("zstd"), 400);

    // The pin's upload budget counts a stream's blocks as it does a batch's.
    let big = upload(4, 1 << 20 >> 1, 77);
    let r = |u: &Upload| post_car(&srv, &command(&seed, 0, &srv.base, "stage", &u.cids), ccar::encode(&u.cids, &u.blocks, false).unwrap(), None);
    assert_eq!(r(&big).status(), 200);
    let more = r(&upload(4, 1 << 20 >> 1, 1234));
    assert!(more.headers().contains_key("retry-after"));
    assert_eq!(code(more), (429, "upload_budget".into()));
    // And the plan's room for blocks that no version uses yet.
    let many = upload(6000, 8, 9);
    let (s, c) = code(r(&many));
    assert_eq!(s, 403, "{c}");
}

// ------------------------------------------------------------ batch publish

/// Stage `drafts` and prepare them as one batch on the pin's head.
fn batch(inst: &Instance, seed: &Seed, index: u64, st: &PinState, drafts: &[TreeDraft]) -> build::PreparedBatch {
    let usage = inst.usage(seed, Some(index)).unwrap();
    for d in drafts {
        let (need, _) = repo::missing(inst, seed, index, &d.root.cid, &d.blocks).unwrap();
        repo::stage_all(inst, seed, index, &need, &d.blocks, &usage, true, &no_progress).unwrap();
    }
    build::prepare_batch(st, drafts.len(), &mut |i, prev| build::prepare_publish_tree(seed, index, Some(prev), &drafts[i].root, None, false, kunai_cli::now())).unwrap()
}

fn post_batch(srv: &Srv, b: &wire::BatchBody) -> (u16, String) {
    code(http().post(format!("{}/api/v1/publish/batch", srv.base)).header("Content-Type", "application/cbor").body(b.encode()).send().unwrap())
}

/// Several versions in one request, with one head and one IPNS record.
#[test]
fn versions_are_published_as_a_batch() {
    let srv = start(|c| c.max_batch_versions = 5);
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let mut files = sample(3, 4, "batch");
    let pin = publish(&inst, &seed, &files, false);
    let index = kunai_cli::index_of(&seed, &pin).unwrap();
    let st = state(&inst, &pin);
    let mut drafts = vec![];
    for i in 0..4 {
        files.insert(format!("d1/sub/f{i}.txt"), file(format!("edit {i}\n")));
        drafts.push(draft(&files));
    }
    let b = batch(&inst, &seed, index, &st, &drafts);
    assert_eq!(b.body.versions.len(), 4);

    // All or nothing: with one version spoiled, no version is there.
    for spoil in 0..4 {
        let mut bad = b.body.clone();
        let n = bad.versions[spoil].version.len();
        bad.versions[spoil].version[n - 1] ^= 1;
        assert_eq!(post_batch(&srv, &bad).0, 400, "{spoil}");
    }
    // Versions left out or in another order do not chain.
    let mut bad = b.body.clone();
    bad.versions.remove(1);
    assert_eq!(post_batch(&srv, &bad).0, 400);
    let mut bad = b.body.clone();
    bad.versions.remove(0);
    assert_eq!(post_batch(&srv, &bad).0, 409, "the first does not follow the pin's head");
    let mut bad = b.body.clone();
    bad.versions.pop();
    assert_eq!(post_batch(&srv, &bad).0, 400, "the head points elsewhere");
    let mut bad = b.body.clone();
    bad.versions.clear();
    assert_eq!(post_batch(&srv, &bad).0, 400);
    // A version whose blocks were not uploaded spoils the batch too.
    let mut f2 = files.clone();
    f2.insert("never/sent.txt".into(), file("never sent\n"));
    let unsent = draft(&f2);
    let half = build::prepare_batch(&st, 2, &mut |i, prev| {
        build::prepare_publish_tree(&seed, index, Some(prev), if i == 0 { &drafts[0].root } else { &unsent.root }, None, false, kunai_cli::now())
    })
    .unwrap();
    let (s, _) = post_batch(&srv, &half.body);
    assert!((400..500).contains(&s), "{s}");
    let now = state(&inst, &pin);
    assert_eq!((now.latest_n, now.seq, now.version), (st.latest_n, st.seq, st.version), "nothing was published");

    assert_eq!(post_batch(&srv, &b.body).0, 200);
    let now = state(&inst, &pin);
    assert_eq!((now.latest_n, now.version), (5, b.state.version));
    assert_eq!(now.seq, st.seq + 1, "one head record for all of them");
    assert_eq!(b.state.seq, now.seq);
    // Every version is there, whole, on its own.
    for (i, d) in drafts.iter().enumerate() {
        let (v, root) = version(&inst, &pin, i as u64 + 2);
        assert_eq!((v, root), (b.versions[i].1, d.root.cid));
        let (_, blocks) = decode(&get(&format!("{}/v/{v}/car", srv.base), "").bytes().unwrap());
        assert_eq!(set(&blocks), d.blocks.keys().copied().chain([v]).collect());
    }
    // The same request again is answered as done, like a single publish.
    assert_eq!(post_batch(&srv, &b.body).0, 200);
    assert_eq!(state(&inst, &pin).latest_n, 5);
    // Removing one of them frees what only it used.
    kunai_cli::unpin(&inst, &seed, &pin, Some(3)).unwrap();
    let (v5, _) = version(&inst, &pin, 5);
    assert_eq!(decode(&get(&format!("{}/v/{v5}/car", srv.base), "").bytes().unwrap()).1.len(), drafts[3].blocks.len() + 1);
    // Made on a head that has moved: a conflict.
    let old = build::prepare_batch(&st, 2, &mut |i, prev| build::prepare_publish_tree(&seed, index, Some(prev), &drafts[1 + i].root, None, false, kunai_cli::now())).unwrap();
    assert_eq!(post_batch(&srv, &old.body).0, 409);

    // The cap, and no import: a batch cannot start a pin.
    let st = state(&inst, &pin);
    let six: Vec<TreeDraft> = (0..6).map(|i| draft(&sample(1, 1, &format!("six {i}")))).collect();
    let b = batch(&inst, &seed, index, &st, &six);
    assert_eq!(post_batch(&srv, &b.body).0, 400);
    let fresh = index + 1000;
    let first = build::prepare_publish_tree(&seed, fresh, None, &six[0].root, None, false, kunai_cli::now()).unwrap();
    let body = wire::BatchBody {
        schema: kunai_core::SCHEMA,
        versions: vec![wire::BatchVersion { content: None, version: first.body.version.clone().unwrap() }],
        head: first.body.head.clone(),
        ipns: first.body.ipns.clone(),
    };
    assert_eq!(post_batch(&srv, &body).0, 400);
    assert!(!inst.pin_exists(&first.pin).unwrap());
}
