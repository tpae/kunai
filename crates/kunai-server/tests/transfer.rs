//! Bulk transfer on a real kunai-server in-process: a version as one CAR
//! stream, staging from a CAR stream, and publishing several versions in
//! one request. With KUNAI_TEST_KUBO and KUNAI_TEST_GATEWAY set, streams
//! from Kubo's gateway are read too.
//!
//! Longer than 1,000 lines on purpose: each file of tests is a program of its own
//! to link and has its helpers here, and the gates name tests by their file.

use kunai_cli::Instance;
use kunai_cli::car::{self as ccar, CarSource, Job, Spool};
use kunai_cli::pace::Body;
use kunai_cli::repo::{self, FileNode, Signed, TreeDraft};
use kunai_core::access::Access;
use kunai_core::build;
use kunai_core::car::{self, Decoder};
use kunai_core::cids::{self, Cid};
use kunai_core::fetch::{self, Source};
use kunai_core::keys::{NodeKey, Seed};
use kunai_core::pinid::PinId;
use kunai_core::tree;
use kunai_core::verify::PinState;
use kunai_core::wire;
use kunai_server::{AppState, Config};
use reqwest::blocking::{Client, Response};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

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
    let mut cfg = Config::for_tests(dir.path().to_str().unwrap(), std::env::var("KUNAI_TEST_KUBO").ok()).with_operator();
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

/// The operator's `/healthz`.
fn operator(cfg: &Config) -> String {
    format!("http://{}/healthz", cfg.operator_bind.as_ref().unwrap())
}

/// Wait until nothing is queued for Kubo (D122).
fn kubo_done(cfg: &Config) {
    let c = reqwest::blocking::Client::new();
    for _ in 0..1200 {
        let h: serde_json::Value = c.get(operator(cfg)).send().unwrap().json().unwrap();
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

fn draft(files: &BTreeMap<String, FileNode>, root: &NodeKey) -> TreeDraft {
    repo::build_files(files, root).unwrap()
}

/// The root key of a pin this seed made.
fn key(seed: &Seed, pin: &PinId) -> NodeKey {
    seed.root_key(kunai_cli::index_of(seed, pin).unwrap(), 0).squeezing(true)
}

fn publish(inst: &Instance, seed: &Seed, files: &BTreeMap<String, FileNode>) -> PinId {
    let p = repo::publish_tree_new(inst, seed, Some("repo".into()), false, &|k| repo::build_files(files, k), &no_progress).unwrap();
    PinId::parse(&p.published.pin).unwrap()
}

fn update(inst: &Instance, seed: &Seed, pin: &PinId, files: &BTreeMap<String, FileNode>) {
    repo::update_tree(inst, seed, pin, Some("repo".into()), &|k, _| repo::build_files(files, k), &no_progress).unwrap();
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
    let pin = publish(&inst, &seed, &files);
    let k = key(&seed, &pin);
    let d1 = draft(&files, &k);
    files.insert("d2/sub/f3.txt".into(), file("changed\n"));
    files.remove("d1/sub/f1.txt");
    let d2 = draft(&files, &k);
    update(&inst, &seed, &pin, &files);
    let (v1, _) = version(&inst, &pin, 1);
    let (v2, root2) = version(&inst, &pin, 2);

    let r = get(&format!("{}/api/v1/car/{v2}", srv.base), "");
    assert_eq!(r.status(), 200);
    assert!(r.headers()["content-type"].to_str().unwrap().starts_with(car::MEDIA_TYPE));
    assert!(r.headers().get("content-encoding").is_none());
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

    // It is ciphertext, so it is never compressed, whatever is accepted.
    let r = get(&format!("{}/api/v1/car/{v2}", srv.base), "gzip, zstd");
    assert!(r.headers().get("content-encoding").is_none());
    assert_eq!(set(&decode(&r.bytes().unwrap()).1), want);

    // Only what version 1 lacks, and the reads follow the difference.
    let before = srv.state.store.counters.get().0;
    let r = get(&format!("{}/api/v1/car/{v2}?have={v1}", srv.base), "");
    assert_eq!(r.headers()["cache-control"], "no-store");
    let (_, diff) = decode(&r.bytes().unwrap());
    let new: HashSet<Cid> = d2.blocks.keys().filter(|c| !d1.blocks.contains_key(c)).copied().chain([v2]).collect();
    assert_eq!(set(&diff), new);
    let reads = srv.state.store.counters.get().0 - before;
    assert!(reads <= 2 * new.len() as u64 + 4, "{reads} reads for {} blocks", new.len());
    // Backwards works as well, and a version against itself is its record.
    let back: HashSet<Cid> = d1.blocks.keys().filter(|c| !d2.blocks.contains_key(c)).copied().chain([v1]).collect();
    assert_eq!(set(&decode(&get(&format!("{}/api/v1/car/{v1}?have={v2}", srv.base), "").bytes().unwrap()).1), back);
    assert_eq!(decode(&get(&format!("{}/api/v1/car/{v2}?have={v2}", srv.base), "").bytes().unwrap()).1.len(), 1);

    // A chunked file that changed in one place comes with all its chunks:
    // a client that keeps files rather than blocks can rebuild it.
    let mut big = noise(2 * (1 << 20) + 12345, 0);
    big[0] ^= 1;
    files.insert("assets/big.bin".into(), file(big));
    update(&inst, &seed, &pin, &files);
    let (v3, _) = version(&inst, &pin, 3);
    let (_, diff) = decode(&get(&format!("{}/api/v1/car/{v3}?have={v2}", srv.base), "").bytes().unwrap());
    let d3 = draft(&files, &k);
    let lists: Vec<Vec<Cid>> = d3
        .blocks
        .iter()
        .filter_map(|(c, b)| match car::links(c, b).unwrap() {
            car::Links::Chunks(l) => Some(l),
            _ => None,
        })
        .collect();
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
    let pin = publish(&inst, &seed, &files);
    files.insert("bad.txt".into(), file("take this down\n"));
    update(&inst, &seed, &pin, &files);
    let k = key(&seed, &pin);
    let other = publish(&inst, &seed, &sample(1, 1, "other"));
    let ((v1, _), (v2, _), (w1, _)) = (version(&inst, &pin, 1), version(&inst, &pin, 2), version(&inst, &other, 1));
    let status = |path: String| get(&format!("{}/{path}", srv.base), "").status().as_u16();

    // Other spellings are answered as on the block route.
    for id in [v2.to_string().to_uppercase(), format!("{v2}%20"), "nonsense".into()] {
        assert_eq!(status(format!("api/v1/car/{id}")), status(format!("ipfs/{id}")), "{id}");
        assert_ne!(status(format!("api/v1/car/{id}")), 200);
        assert!((400..500).contains(&status(format!("api/v1/car/{v2}?have={id}"))), "{id}");
    }
    assert_eq!(status(format!("api/v1/car/{v2}?have={w1}")), 404, "a version of another pin");
    assert_eq!(status(format!("api/v1/car/{v2}?have={}", draft(&files, &k).root.cid)), 404, "a block that is no version");

    // One denied block is left out of the stream; the rest is sent.
    let (bad, _) = tree::build_file("bad.txt", b"take this down\n", false, &k.child("bad.txt", 0)).unwrap();
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &bad.cid.to_string(), "test")).unwrap();
    let (_, blocks) = decode(&get(&format!("{}/api/v1/car/{v2}", srv.base), "").bytes().unwrap());
    let mut want: HashSet<Cid> = draft(&files, &k).blocks.keys().copied().chain([v2]).collect();
    assert!(want.remove(&bad.cid));
    assert_eq!(set(&blocks), want);
    // And the client is told why when it asks for it alone.
    assert_eq!(status(format!("ipfs/{}", bad.cid)), 451);

    // A removed version has no stream, and as `have` it leaves nothing out.
    kunai_cli::unpin(&inst, &seed, &pin, Some(1)).unwrap();
    assert_eq!(status(format!("api/v1/car/{v1}")), 410);
    assert_eq!(set(&decode(&get(&format!("{}/api/v1/car/{v2}?have={v1}", srv.base), "").bytes().unwrap()).1), want);
    // A denied version and a denied pin have none.
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &w1.to_string(), "test")).unwrap();
    assert_eq!(status(format!("api/v1/car/{w1}")), 451);
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &pin.to_string(), "test")).unwrap();
    assert_eq!(status(format!("api/v1/car/{v2}")), 451);
}

/// Many versions in one stream: every block once, and of each version what
/// none of the versions named with it holds. By the rules of the other routes.
#[test]
fn many_versions_are_one_stream() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let mut files = sample(4, 6, "v1");
    let pin = publish(&inst, &seed, &files);
    let k = key(&seed, &pin);
    let mut all = vec![draft(&files, &k)];
    for i in 2..=5 {
        files.insert(format!("d1/sub/new{i}.txt"), file(format!("version {i}\n")));
        update(&inst, &seed, &pin, &files);
        all.push(draft(&files, &k));
    }
    let other = publish(&inst, &seed, &sample(1, 1, "other"));
    let v: Vec<(Cid, Cid)> = (1..=5).map(|n| version(&inst, &pin, n)).collect();
    let (w1, _) = version(&inst, &other, 1);
    let ask = |body: serde_json::Value| http().post(format!("{}/api/v1/car", srv.base)).header("Accept", "application/json").json(&body).send().unwrap();
    let got = |body: serde_json::Value| {
        let r = ask(body);
        assert_eq!((r.status().as_u16(), r.headers()["cache-control"].to_str().unwrap()), (200, "no-store"));
        decode(&r.bytes().unwrap())
    };
    let c = |i: usize| v[i].0.to_string();
    let blocks = |i: usize| all[i].blocks.keys().copied().collect::<HashSet<Cid>>();

    // Newest first, each but the last with its parent.
    let (roots, sent) = got(serde_json::json!({"versions": [[c(4), c(3)], [c(3), c(2)], [c(2), c(1)], [c(1), c(0)], [c(0)]]}));
    assert_eq!(roots, v.iter().rev().map(|x| x.0).collect::<Vec<_>>());
    let want: HashSet<Cid> = (0..5).flat_map(blocks).chain(v.iter().map(|x| x.0)).collect();
    assert_eq!((sent.len(), set(&sent)), (want.len(), want), "every block of every version, once");

    // Two versions named with one: nothing that either holds.
    let (_, sent) = got(serde_json::json!({"versions": [[c(4), c(0), c(3)]]}));
    let new: HashSet<Cid> = blocks(4).into_iter().filter(|b| !blocks(0).contains(b) && !blocks(3).contains(b)).chain([v[4].0]).collect();
    assert_eq!(set(&sent), new);

    // The records alone, and with the roots.
    let two = serde_json::json!([[c(1)], [c(2)]]);
    assert_eq!(set(&got(serde_json::json!({"versions": two, "send": "records"})).1), HashSet::from([v[1].0, v[2].0]));
    assert_eq!(set(&got(serde_json::json!({"versions": two, "send": "tops"})).1), HashSet::from([v[1].0, v[1].1, v[2].0, v[2].1]));

    // What is no version is left out; a version of another pin helps nobody.
    let (_, sent) = got(serde_json::json!({"versions": [[v[0].1.to_string()], [w1.to_string(), c(0)]], "send": "records"}));
    assert_eq!(set(&sent), HashSet::from([w1]));
    for bad in [
        serde_json::json!({"versions": []}),
        serde_json::json!({"versions": [[]]}),
        serde_json::json!({"versions": [["nonsense"]]}),
        serde_json::json!({"versions": vec![[c(0)]; 257]}),
        serde_json::json!({"versions": [vec![c(0); 5000]]}),
        serde_json::json!({"versions": [[c(0)]], "send": "keys"}),
        serde_json::json!({"versions": [[c(0)]], "more": 1}),
    ] {
        assert_eq!(ask(bad).status(), 400);
    }

    // A removed version is left out, and as one the client has it leaves
    // nothing out; so with a denied one.
    kunai_cli::unpin(&inst, &seed, &pin, Some(1)).unwrap();
    let (_, sent) = got(serde_json::json!({"versions": [[c(1), c(0)], [c(0)]]}));
    assert_eq!(set(&sent), blocks(1).into_iter().chain([v[1].0]).collect());
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &c(1), "test")).unwrap();
    let (_, sent) = got(serde_json::json!({"versions": [[c(2), c(1)], [c(1)]]}));
    assert_eq!(set(&sent), blocks(2).into_iter().chain([v[2].0]).collect());
    rt().block_on(kunai_server::admin::deny(srv.cfg.clone(), &pin.to_string(), "test")).unwrap();
    assert_eq!(got(serde_json::json!({"versions": [[c(2)]]})).1.len(), 0);
}

/// An instance from before one stream held many versions is asked for each
/// alone, and says so once.
#[test]
fn an_older_instance_streams_one_version_at_a_time() {
    use std::io::{BufRead, BufReader};
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let mut files = sample(3, 3, "v1");
    let pin = publish(&inst, &seed, &files);
    for i in 2..=6 {
        files.insert("a.txt".into(), file(format!("version {i}\n")));
        update(&inst, &seed, &pin, &files);
    }
    let v: Vec<(Cid, Cid)> = (1..=6).map(|n| version(&inst, &pin, n)).collect();
    // The same instance, without the route.
    let old = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("http://{}", old.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(vec![]));
    let (log, base) = (asked.clone(), srv.base.clone());
    std::thread::spawn(move || {
        for c in old.incoming().flatten() {
            let (log, base) = (log.clone(), base.clone());
            std::thread::spawn(move || {
                let mut r = BufReader::new(c.try_clone().unwrap());
                let (mut first, mut size) = (String::new(), 0);
                r.read_line(&mut first).unwrap();
                loop {
                    let mut l = String::new();
                    if r.read_line(&mut l).unwrap() <= 2 {
                        break;
                    }
                    if let Some(n) = l.to_lowercase().strip_prefix("content-length:") {
                        size = n.trim().parse().unwrap();
                    }
                }
                r.read_exact(&mut vec![0; size]).unwrap();
                let (method, path) = first.split_once(' ').unwrap();
                log.lock().unwrap().push(method.to_string());
                let mut c = c;
                if method == "POST" {
                    c.write_all(b"HTTP/1.1 405 Method Not Allowed\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").unwrap();
                    return;
                }
                let b = get(&format!("{base}{}", path.split(' ').next().unwrap()), "").bytes().unwrap();
                write!(c, "HTTP/1.1 200 OK\r\ncontent-type: {}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", car::MEDIA_TYPE, b.len()).unwrap();
                c.write_all(&b).unwrap();
            });
        }
    });
    let jobs: Vec<Job> = (0..6).rev().map(|i| Job { version: v[i].0, body: v[i].1, have: (i > 0).then(|| v[i - 1].0).into_iter().collect() }).collect();
    let bring = |from: &str| {
        let dir = tempfile::tempdir().unwrap();
        let s = Spool::start(&CarSource::instance(from, http()), jobs.clone(), dir.path(), true).unwrap();
        v.iter().for_each(|(_, root)| assert!(s.block(root).unwrap().is_some()));
        // The end of the last stream.
        while !s.ended() {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(s.failed(), None);
        s.received()
    };
    let (new, alone) = (bring(&srv.base), bring(&at));
    assert_eq!((new.streams, alone.streams), (1, 6));
    assert_eq!((new.blocks, new.bytes), (alone.blocks, alone.bytes), "the same blocks");
    let asked = asked.lock().unwrap();
    assert_eq!((asked.iter().filter(|m| *m == "POST").count(), asked.iter().filter(|m| *m == "GET").count()), (1, 6));
}

/// A stream is ciphertext: no file name or text is in it,
/// the server takes no key, and the owner decrypts what arrives.
#[test]
fn streams_are_ciphertext() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let mut files = sample(2, 3, "hidden words");
    files.insert("private-directory/private-file.txt".into(), FileNode::File { data: b"hidden words\n".to_vec(), exec: false });
    let pin = publish(&inst, &seed, &files);
    let (v, root) = version(&inst, &pin, 1);
    let r = get(&format!("{}/api/v1/car/{v}", srv.base), "zstd");
    assert!(r.headers().get("content-encoding").is_none(), "ciphertext is not compressed again");
    let b = r.bytes().unwrap();
    // Long words only: two megabytes of ciphertext hold any given three
    // bytes about once in eight runs.
    for word in ["hidden words", "README", "big.bin", "private-directory", "private-file"] {
        assert!(!b.windows(word.len()).any(|w| w == word.as_bytes()), "{word:?} in the clear");
    }

    let dir = tempfile::tempdir().unwrap();
    let spool = Spool::start(&inst.car(), vec![Job { version: v, body: root, have: vec![] }], dir.path(), true).unwrap();
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "nothing named is left on disk");
    let record = fetch::latest(&inst, &pin, kunai_cli::now()).unwrap().2;
    let access = Access::Owner { seed: seed.clone(), index: kunai_cli::index_of(&seed, &pin).unwrap() };
    let mut src = |c: &Cid| Ok(spool.block(c).unwrap().expect("the stream brings every block"));
    let f = access.find(&mut src, &record, "assets/big.bin").unwrap().unwrap();
    assert_eq!(tree::read_file(&mut src, &f.child).unwrap(), noise(2 * (1 << 20) + 12345, 0));
}

/// No more than `max_streams` at once, and a quarter per address; what is
/// refused can be fetched another way at once.
#[test]
fn streams_are_limited() {
    let srv = start(|c| c.max_streams = 4);
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let files = sample(2, 3, "busy");
    let pin = publish(&inst, &seed, &files);
    let (v, root) = version(&inst, &pin, 1);
    let url = format!("{}/api/v1/car/{v}", srv.base);
    let held = srv.state.streams.open("127.0.0.1").map_err(|_| ()).unwrap();
    let r = get(&url, "");
    assert!(r.headers().contains_key("retry-after"));
    assert_eq!(code(r).0, 503);
    let dir = tempfile::tempdir().unwrap();
    let job = Job { version: v, body: root, have: vec![] };
    let spool = Spool::start(&inst.car(), vec![job.clone()], dir.path(), false).unwrap();
    assert!(spool.block(&root).unwrap().is_none(), "the caller falls back to single blocks");
    let spool = Spool::start(&inst.car(), vec![job], dir.path(), true).unwrap();
    assert!(spool.block(&root).is_err(), "unless streams were demanded");
    drop(held);
    let others: Vec<_> = (0..4).map(|i| srv.state.streams.open(&format!("10.0.0.{i}")).map_err(|_| ()).unwrap()).collect();
    assert_eq!(get(&url, "").status(), 503, "full");
    drop(others);
    assert_eq!(get(&url, "").bytes().map(|b| decode(&b).1.len()).unwrap(), draft(&files, &key(&seed, &pin)).blocks.len() + 1);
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
    let seed = Seed::generate();
    let k = seed.root_key(0, 0).squeezing(true);
    let d = draft(&files, &k);
    let p = build::prepare_publish_tree(&seed, 0, None, &d.root, None, &[], kunai_cli::now()).unwrap();
    let (v, root) = (p.version_cid, d.root.cid);
    let record = p.body.version.clone();
    let (readme, rb) = tree::build_file("README.md", b"# bad\n", false, &k.child("README.md", 0)).unwrap();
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
        let s = Spool::start(&CarSource::instance(base, http()), vec![Job { version: v, body: root, have: vec![] }], dir.path(), false).unwrap();
        (s.block(want).unwrap(), s.block(&root).unwrap(), s.failed())
    };
    let ct = "application/vnd.ipld.car; version=1";
    // As it should be.
    let b = good(None, &rb[0].1);
    let n = b.len();
    let (got, r, failed) = run(&fake("200 OK", ct, b, n), &readme.cid);
    assert_eq!((got.as_deref(), r.is_some(), failed), (Some(&rb[0].1[..]), true, None));
    // One byte wrong: the block is not kept, whatever came before it is.
    let mut spoiled = rb[0].1.clone();
    *spoiled.last_mut().unwrap() ^= 1;
    let b = good(None, &spoiled);
    let (got, r, failed) = run(&fake("200 OK", ct, b, n), &readme.cid);
    assert!(got.is_none() && r.is_some() && failed.is_some(), "{failed:?}");
    // Cut inside a block, by a server that promised more.
    let (got, r, failed) = run(&fake("200 OK", ct, good(Some(3), &rb[0].1), n), &readme.cid);
    assert!(got.is_none() && r.is_some() && failed.is_some(), "{failed:?}");
    // Cut inside a block, with a clean end.
    let (got, _, failed) = run(&fake("200 OK", ct, good(Some(3), &rb[0].1), n - 3), &readme.cid);
    assert!(got.is_none() && failed.is_some(), "{failed:?}");
    // A sound block nothing links to.
    let (stray, sb) = tree::build_file("stray", b"stray\n", false, &k.child("stray", 0)).unwrap();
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

/// Give a node every block an instance has: some other IPFS node that has
/// fetched the pins, and whose gateway a reader may use. (The instance's own
/// node holds no content.)
fn fetched_by(kubo: &str, cfg: &Config) {
    let db = kunai_server::db::Db::open(&format!("{}/kunai.db", cfg.data)).unwrap();
    let store = kunai_server::store::Store::open_for_tests(cfg).unwrap();
    let k = kunai_server::kubo::Kubo::new(kubo, true);
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        for cid in db.live_cids().unwrap() {
            let b = store.get_block(&cid).await.unwrap().unwrap();
            let codec = if cid.starts_with("bafk") { "raw" } else { "dag-cbor" };
            k.put_blocks(codec, &[(cid, &b[..])]).await.unwrap();
        }
    });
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
    let mut files = sample(3, 4, "gateway");
    let pin = publish(&inst, &seed, &files);
    files.insert("new.txt".into(), file("new\n"));
    update(&inst, &seed, &pin, &files);
    kubo_done(&srv.cfg);
    fetched_by(&std::env::var("KUNAI_TEST_KUBO").unwrap(), &srv.cfg);
    let (v, root) = version(&inst, &pin, 2);
    let want = set(&decode(&get(&format!("{}/api/v1/car/{v}", srv.base), "").bytes().unwrap()).1);
    let dir = tempfile::tempdir().unwrap();
    let s = Spool::start(&CarSource::gateway(&gw, http()), vec![Job { version: v, body: root, have: vec![] }], dir.path(), true).unwrap();
    for c in want.iter().filter(|c| **c != v) {
        assert!(s.block(c).unwrap().is_some(), "{c} is not in the gateway's stream");
    }
    assert_eq!(s.received().blocks, want.len() - 1, "and nothing else");
}

/// The CLI gets the same directory whichever way the blocks come.
#[test]
fn get_is_the_same_by_stream_and_by_block() {
    let srv = start(|_| {});
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    for shared in [false, true] {
        let files = sample(2, 5, "same");
        let pin = publish(&inst, &seed, &files);
        // The owner's own address, and a share link.
        let link = if shared { kunai_cli::share::create(&inst, &seed, &pin, &Default::default()).unwrap().link } else { format!("{}/p/{pin}", srv.base) };
        let mut out: Vec<BTreeMap<String, Vec<u8>>> = vec![];
        for mode in ["stream", "per-block"] {
            let t = tempfile::tempdir().unwrap();
            let dest = t.path().join("out");
            std::fs::create_dir_all(t.path().join("cfg")).unwrap();
            if !shared {
                std::fs::write(t.path().join("cfg/seed"), seed.to_text()).unwrap();
            }
            let o = std::process::Command::new(kunai_bin())
                .args(["get", &link, "-o", dest.to_str().unwrap()])
                .env("KUNAI_TRANSFER", mode)
                .env("KUNAI_CONFIG_DIR", t.path().join("cfg"))
                .env("NO_PROXY", "127.0.0.1")
                .output()
                .unwrap();
            assert!(o.status.success(), "{mode}: {}", String::from_utf8_lossy(&o.stderr));
            let mut m = BTreeMap::new();
            for path in files.keys() {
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
        // How deep a test lies below target/debug depends on the version of cargo.
        let exe = std::env::current_exe().unwrap();
        let dir = exe.ancestors().find(|d| d.join(".cargo-lock").exists()).unwrap().to_path_buf();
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
    let mut r = http()
        .post(format!("{}/api/v1/stage/car", srv.base))
        .header("Accept", "application/json")
        .header("Content-Type", car::MEDIA_TYPE)
        .header(wire::COMMAND_HEADER, cmd)
        .body(body);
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
    let r = post_car(&srv, &cmd, ccar::encode(&u.cids, &u.blocks).unwrap(), None);
    assert_eq!(r.status(), 200);
    let v: serde_json::Value = r.json().unwrap();
    assert_eq!((v["staged"].as_u64(), v["bytes"].as_u64()), (Some(1500), Some(1500 * 304)));
    assert_eq!(staged(&inst, &seed, &u.cids), 1500);
    // Again: nothing is stored twice.
    let v: serde_json::Value = post_car(&srv, &cmd, ccar::encode(&u.cids, &u.blocks).unwrap(), None).json().unwrap();
    assert_eq!(v["staged"], 0);

    // The client's way: one request for a repository that takes many batches.
    let files = sample(20, 20, "bulk");
    let d = draft(&files, &seed.root_key(0, 0).squeezing(true));
    let (need, _) = repo::missing(&inst, &seed, 0, &d.root.cid, &d.blocks).unwrap();
    assert!(need.len() > 4 * wire::MAX_STAGE_BLOCKS);
    let usage = inst.usage(&seed, Some(0)).unwrap();
    let count = Count { inst: &inst, paths: Default::default() };
    repo::stage_all(&count, &seed, 0, &need, &d.blocks, &usage, &no_progress).unwrap();
    assert_eq!(*count.paths.lock().unwrap(), ["/api/v1/stage/car"]);
    let p = build::prepare_publish_tree(&seed, 0, None, &d.root, None, &[], kunai_cli::now()).unwrap();
    inst.publish(&p).unwrap();
    // An instance that offers no streams gets batches.
    let u = upload(200, 100, 5);
    let count = Count { inst: &inst, paths: Default::default() };
    repo::stage_all(&count, &seed, 0, &u.cids, &u.blocks, &serde_json::json!({}), &no_progress).unwrap();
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
    std::fs::write(
        &p,
        "default = \"tight\"\n[plans.tight]\nfiles_per_version = 1000\nbytes_per_version = \"64 MiB\"\nupload_burst = \"3 MiB\"\nupload_per_hour = \"1 KiB\"\n",
    )
    .unwrap();
    let plans = p.to_str().unwrap().to_string();
    let srv = start(|c| c.plans = Some(plans));
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let u = upload(20, 100, 1);
    let good = ccar::encode(&u.cids, &u.blocks).unwrap();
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
    // Ciphertext does not shrink, so no coding is taken.
    refused(&cmd, good.clone(), Some("br"), 415);
    refused(&cmd, good.clone(), Some("zstd"), 415);
    // Cut short: the client is told, and what arrived whole is kept.
    refused(&cmd, good[..n - 50].to_vec(), None, 400);
    assert_eq!(staged(&inst, &seed, &u.cids), 19);
    assert_eq!(post_car(&srv, &cmd, good, None).json::<serde_json::Value>().unwrap()["staged"], 1);

    // The pin's upload budget counts a stream's blocks as it does a batch's.
    let big = upload(4, 1 << 20 >> 1, 77);
    let r = |u: &Upload| post_car(&srv, &command(&seed, 0, &srv.base, "stage", &u.cids), ccar::encode(&u.cids, &u.blocks).unwrap(), None);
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
        repo::stage_all(inst, seed, index, &need, &d.blocks, &usage, &no_progress).unwrap();
    }
    build::prepare_batch(st, drafts.len(), &mut |i, prev| build::prepare_publish_tree(seed, index, Some(prev), &drafts[i].root, None, &[], kunai_cli::now()))
        .unwrap()
}

fn post_batch(srv: &Srv, b: &wire::BatchBody) -> (u16, String) {
    code(
        http()
            .post(format!("{}/api/v1/publish/batch", srv.base))
            .header("Accept", "application/json")
            .header("Content-Type", "application/cbor")
            .body(b.encode())
            .send()
            .unwrap(),
    )
}

/// Several versions in one request, with one head and one IPNS record.
#[test]
fn versions_are_published_as_a_batch() {
    let srv = start(|c| c.max_batch_versions = 5);
    let inst = Instance::new(&srv.base);
    let seed = Seed::generate();
    let mut files = sample(3, 4, "batch");
    let pin = publish(&inst, &seed, &files);
    let index = kunai_cli::index_of(&seed, &pin).unwrap();
    let st = state(&inst, &pin);
    let k = key(&seed, &pin);
    let mut drafts = vec![];
    for i in 0..4 {
        files.insert(format!("d1/sub/f{i}.txt"), file(format!("edit {i}\n")));
        drafts.push(draft(&files, &k));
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
    assert_eq!(post_batch(&srv, &bad).0, 400, "the first does not have the pin's next number");
    let mut bad = b.body.clone();
    bad.versions.pop();
    assert_eq!(post_batch(&srv, &bad).0, 400, "the head points elsewhere");
    let mut bad = b.body.clone();
    bad.versions.clear();
    assert_eq!(post_batch(&srv, &bad).0, 400);
    // A version whose blocks were not uploaded spoils the batch too.
    let mut f2 = files.clone();
    f2.insert("never/sent.txt".into(), file("never sent\n"));
    let unsent = draft(&f2, &k);
    let half = build::prepare_batch(&st, 2, &mut |i, prev| {
        build::prepare_publish_tree(&seed, index, Some(prev), if i == 0 { &drafts[0].root } else { &unsent.root }, None, &[], kunai_cli::now())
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
        let (_, blocks) = decode(&get(&format!("{}/api/v1/car/{v}", srv.base), "").bytes().unwrap());
        assert_eq!(set(&blocks), d.blocks.keys().copied().chain([v]).collect());
    }
    // The same request again is answered as done, like a single publish.
    assert_eq!(post_batch(&srv, &b.body).0, 200);
    assert_eq!(state(&inst, &pin).latest_n, 5);
    // Removing one of them frees what only it used.
    kunai_cli::unpin(&inst, &seed, &pin, Some(3)).unwrap();
    let (v5, _) = version(&inst, &pin, 5);
    assert_eq!(decode(&get(&format!("{}/api/v1/car/{v5}", srv.base), "").bytes().unwrap()).1.len(), drafts[3].blocks.len() + 1);
    // Made on a head that has moved: a conflict.
    let old =
        build::prepare_batch(&st, 2, &mut |i, prev| build::prepare_publish_tree(&seed, index, Some(prev), &drafts[1 + i].root, None, &[], kunai_cli::now()))
            .unwrap();
    assert_eq!(post_batch(&srv, &old.body).0, 409);

    // The cap. A batch may start a pin: an import does (session 10).
    let st = state(&inst, &pin);
    let six: Vec<TreeDraft> = (0..6).map(|i| draft(&sample(1, 1, &format!("six {i}")), &k)).collect();
    let b = batch(&inst, &seed, index, &st, &six);
    assert_eq!(post_batch(&srv, &b.body).0, 400);
    let fresh = index + 1000;
    let d = draft(&sample(1, 1, "first"), &seed.root_key(fresh, 0).squeezing(true));
    let first = build::prepare_publish_tree(&seed, fresh, None, &d.root, None, &[], kunai_cli::now()).unwrap();
    let body = wire::BatchBody {
        schema: kunai_core::SCHEMA,
        versions: vec![wire::BatchVersion { content: None, version: first.body.version.clone() }],
        head: first.body.head.clone(),
        ipns: first.body.ipns.clone(),
    };
    assert_eq!(post_batch(&srv, &body).0, 400, "its blocks are not there");
    assert!(!inst.pin_exists(&first.pin).unwrap());
    let (need, _) = repo::missing(&inst, &seed, fresh, &d.root.cid, &d.blocks).unwrap();
    repo::stage_all(&inst, &seed, fresh, &need, &d.blocks, &inst.usage(&seed, Some(fresh)).unwrap(), &no_progress).unwrap();
    assert_eq!(post_batch(&srv, &body).0, 201);
    assert_eq!(state(&inst, &first.pin).latest_n, 1);
}

// ------------------------------------------------------------ limits on declared sizes

/// A plan of 1 MiB a file, 8 MiB a version and 12 MiB a pin.
fn tight(c: &mut Config) {
    let p = std::path::Path::new(&c.data).join("plans.toml");
    std::fs::write(&p, "default = \"tight\"\n[plans.tight]\nfile_size = \"1 MiB\"\nbytes_per_version = \"8 MiB\"\nlive_bytes_per_pin = \"12 MiB\"\n").unwrap();
    c.plans = Some(p.to_str().unwrap().into());
}

fn mib(n: usize, tag: u32) -> BTreeMap<String, FileNode> {
    (0..n * 2).map(|f| (format!("{tag}-{f}.bin"), file(noise(500_000, f as u32 * 7919 + tag * 104_729)))).collect()
}

/// Send the head of a stream upload and no body; what the server says.
fn head_only(srv: &Srv, seed: &Seed, extra: &str) -> (u16, String) {
    let cmd = build::sign_command(&seed.pin_key(0), &srv.base, "stage", Some(wire::batch_target(&[])), kunai_cli::now()).unwrap();
    let mut s = std::net::TcpStream::connect(srv.base.trim_start_matches("http://")).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
    let cmd = kunai_core::util::b64url(&kunai_core::records::to_cbor(&cmd));
    write!(
        s,
        "POST /api/v1/stage/car HTTP/1.1\r\nHost: x\r\nAccept: application/json\r\nContent-Type: {}\r\n{}: {cmd}\r\n{extra}\r\n",
        car::MEDIA_TYPE,
        wire::COMMAND_HEADER
    )
    .unwrap();
    let mut got = vec![0; 4096];
    let n = s.read(&mut got).expect("an answer before any of the body");
    let t = String::from_utf8_lossy(&got[..n]).to_string();
    (t.split(' ').nth(1).unwrap().parse().unwrap(), t)
}

fn staged_bytes(srv: &Srv, seed: &Seed, index: u64) -> u64 {
    Instance::new(&srv.base).usage(seed, Some(index)).unwrap()["usage"]["staged_bytes"].as_u64().unwrap()
}

/// What an upload says about itself is held against the plan before any of
/// its bytes are taken.
#[test]
fn a_declared_size_over_the_plan_is_refused_before_the_bytes() {
    let srv = start(tight);
    let seed = Seed::generate();
    let long = |n: usize| format!("Content-Length: {n}\r\n");
    let (st, t) = head_only(&srv, &seed, &long(40 << 20));
    assert!(st == 403 && t.contains("bytes_per_version") && t.contains("8 MiB"), "{t}");
    let (st, t) = head_only(&srv, &seed, &format!("{}Kunai-Upload: files=1; bytes=2000000; largest=2000000\r\n", long(1 << 20)));
    assert!(st == 403 && t.contains("file_size") && t.contains("1 MiB"), "{t}");
    let (st, t) = head_only(&srv, &seed, &format!("{}Kunai-Upload: files=99; bytes=90000000; largest=9\r\n", long(1 << 20)));
    assert!(st == 403 && t.contains("bytes_per_version"), "{t}");
    let (st, t) = head_only(&srv, &seed, &format!("{}Kunai-Upload: files=many\r\n", long(1 << 20)));
    assert_eq!(st, 400, "{t}");
    let (st, t) = head_only(&srv, &seed, "Transfer-Encoding: chunked\r\n");
    assert_eq!(st, 411, "{t}");
    let (st, t) = head_only(&srv, &seed, &long(1 << 30));
    assert_eq!(st, 413, "{t}");
    assert_eq!(staged_bytes(&srv, &seed, 0), 0);
}

/// Bytes that no publish could keep are not taken in the first place.
#[test]
fn what_a_pin_has_no_room_for_is_not_staged() {
    let srv = start(tight);
    let (inst, seed) = (Instance::new(&srv.base), Seed::generate());
    let first = mib(7, 1);
    let pin = publish(&inst, &seed, &first);
    let index = kunai_cli::index_of(&seed, &pin).unwrap();
    // 7 MB are stored and 7 more are to come: over 12 MiB. The client is
    // told nothing of its plan and sends them.
    let d = draft(&mib(7, 2), &key(&seed, &pin));
    let (need, _) = repo::missing(&inst, &seed, index, &d.root.cid, &d.blocks).unwrap();
    for how in [serde_json::json!({}), serde_json::json!({ "transfer": { "stage_car_blocks": 10_000 } })] {
        let e = repo::stage_all(&inst, &seed, index, &need, &d.blocks, &how, &no_progress).unwrap_err();
        assert!(format!("{e:#}").contains("live_bytes_per_pin"), "{e:#}");
    }
    let left = staged_bytes(&srv, &seed, index);
    assert!(left <= 12 * (1 << 20) - 7_000_000, "{left} bytes staged");
    // A claim to be small gets a large file no further than the publish.
    let one: BTreeMap<_, _> = [("large.bin".to_string(), file(noise(1_200_000, 3)))].into();
    let e = repo::update_tree(
        &inst,
        &seed,
        &pin,
        None,
        &|k, _| {
            let mut d = draft(&one, k);
            (d.summary, d.least) = Default::default();
            Ok(d)
        },
        &no_progress,
    )
    .unwrap_err();
    assert!(format!("{e:#}").contains("a file of 1.1 MiB is over the tight plan's file size limit"), "{e:#}");
}

/// Uploads share one amount of memory. With next to none they take turns.
#[test]
fn uploads_finish_with_little_memory() {
    let srv = start(|c| c.upload_buffer_mib = 1);
    let base = srv.base.clone();
    let least = std::sync::atomic::AtomicUsize::new(1024);
    let running = std::sync::atomic::AtomicUsize::new(4);
    use std::sync::atomic::Ordering::SeqCst;
    std::thread::scope(|s| {
        s.spawn(|| {
            while running.load(SeqCst) > 0 {
                least.fetch_min(srv.state.upload_room.available_permits(), SeqCst);
                std::thread::sleep(std::time::Duration::from_micros(200));
            }
        });
        for i in 0..4 {
            let (base, running) = (&base, &running);
            s.spawn(move || {
                let (inst, seed) = (Instance::new(base), Seed::generate());
                let d = draft(&mib(20, 10 + i), &seed.root_key(0, 0).squeezing(true));
                let (need, _) = repo::missing(&inst, &seed, 0, &d.root.cid, &d.blocks).unwrap();
                repo::stage_all(&inst, &seed, 0, &need, &d.blocks, &inst.usage(&seed, Some(0)).unwrap(), &no_progress).unwrap();
                assert!(repo::missing(&inst, &seed, 0, &d.root.cid, &d.blocks).unwrap().0.is_empty());
                running.fetch_sub(1, SeqCst);
            });
        }
    });
    assert!(least.load(SeqCst) < 100, "they shared it: {} KiB were free at least", least.load(SeqCst));
    assert_eq!(srv.state.upload_room.available_permits(), 1024, "all of it was given back");
}

/// The plans file that is shipped as an example: `free` and `pro` as they
/// are built in, and a tier for large files.
#[test]
fn the_example_plans_file() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../deploy/plans.example.toml");
    let (file, built_in) = (kunai_server::plans::Plans::load(Some(path)).unwrap(), kunai_server::plans::Plans::default());
    assert_eq!(file.default, built_in.default);
    for name in ["free", "pro"] {
        assert_eq!(file.get(name), built_in.get(name), "{name}");
    }
    let l = file.get("large").unwrap();
    let gib = 1u64 << 30;
    assert_eq!((l.file_size, l.live_bytes_per_pin, l.live_bytes_per_account), (Some(64 * gib), Some(256 * gib), Some(1024 * gib)));
    assert!(l.bytes_per_version >= l.file_size && l.upload_burst >= l.file_size);
}
