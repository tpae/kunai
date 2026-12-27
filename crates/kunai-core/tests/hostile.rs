//! What a stranger can send or link to: input made to cost far more than it
//! took to make. Each of these must end in an error, soon, on a small stack.
#![cfg(not(target_arch = "wasm32"))]

use kunai_core::cids::{Cid, cbor_cid, raw_cid};
use kunai_core::crypto::{ad_tree, seal_det};
use kunai_core::keys::{NodeKey, PinKey, Seed};
use kunai_core::pinid::PinId;
use kunai_core::records::{Enc, Signed, VersionRecord, to_cbor};
use kunai_core::tree::{self, Child, Entry, Kind, TreeBlock};
use kunai_core::{Error, Result, cids, links, verify};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Run `f` as a server's worker thread would: 2 MiB of stack.
fn small_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new().stack_size(2 << 20).spawn(f).unwrap().join().unwrap()
}

#[test]
fn a_long_name_costs_nothing() {
    let long = "z".repeat(60_000);
    let t = Instant::now();
    for _ in 0..20 {
        assert!(PinId::parse(&format!("k{long}")).is_err());
        assert!(cids::parse(&format!("z{long}")).is_err());
        assert!(cids::parse(&format!("k{long}")).is_err());
        assert!(links::parse(&format!("https://x.example/p/k{long}")).is_err());
        assert!(links::parse(&format!("/v/z{long}")).is_err());
    }
    assert!(t.elapsed() < Duration::from_millis(200), "{:?}", t.elapsed());
}

#[test]
fn the_last_version_number_has_no_next() {
    let k = PinKey::from_secret([7; 32]);
    let rec = |n, prev| {
        let enc = Enc { alg: "xchacha20poly1305".into(), epoch: 0, meta: vec![], own: vec![] };
        let r = VersionRecord {
            schema: kunai_core::SCHEMA,
            pin: k.public().to_vec(),
            n,
            content: Some(raw_cid(b"x")),
            tree: None,
            origin: None,
            parents: None,
            prev,
            created: 0,
            enc,
            author: None,
            after: None,
            ext: None,
            crit: None,
            sig: vec![],
            sigs: vec![],
        };
        r.sign_with(&k)
    };
    let parent = rec(u64::MAX, Some(raw_cid(b"y")));
    let at = parent.to_block().0;
    assert!(verify::verify_link(&rec(5, Some(at)), &at, &parent).is_err());
    assert!(verify::verify_link(&rec(0, Some(at)), &at, &parent).is_err());
}

struct Blocks(HashMap<Cid, Vec<u8>>, usize);
impl Blocks {
    fn put(&mut self, b: Vec<u8>) -> Cid {
        let c = cbor_cid(&b);
        self.0.insert(c, b);
        c
    }
    /// A tree block of these entries, sealed as its owner would.
    fn node(&mut self, key: &NodeKey, kids: &[(Entry, Cid, [u8; 8])]) -> Cid {
        let entries: Vec<&Entry> = kids.iter().map(|k| &k.0).collect();
        let sealed = seal_det(&key.seal_key(), &ad_tree(&key.pin), &to_cbor(&entries));
        let b = TreeBlock { links: kids.iter().map(|k| k.1).collect(), tags: kids.iter().flat_map(|k| k.2).collect(), sealed };
        self.put(to_cbor(&b))
    }
    /// Reads of a block, of which nobody needs more than a few thousand here.
    fn get(&mut self, c: &Cid) -> Result<Vec<u8>> {
        self.1 += 1;
        assert!(self.1 < 200_000, "it reads without end");
        self.0.get(c).cloned().ok_or_else(|| Error::Invalid("no such block".into()))
    }
}

fn entry(name: &str, kind: Kind, size: u64) -> Entry {
    let git = if kind == Kind::Part { vec![0; 20] } else { vec![1; 20] };
    Entry { name: name.into(), kind, size, exec: false, git, epoch: 0, mode: None }
}

fn root() -> NodeKey {
    Seed::from_bytes([3; 32]).root_key(0, 0)
}

/// An index of one part, which is an index of one part, and so on.
#[test]
fn parts_in_parts_without_end() {
    let (mut b, key) = (Blocks(HashMap::new(), 0), root());
    let f = key.child("a", 0);
    let (leaf, sealed) = tree::seal_text(&f, b"x");
    b.0.insert(leaf, sealed);
    let mut at = b.node(&key, &[(entry("a", Kind::File, 1), leaf, f.tag())]);
    for _ in 0..50_000 {
        at = b.node(&key, &[(entry("a", Kind::Part, 1), at, [0; 8])]);
    }
    small_stack(move || {
        let mut src = |c: &Cid| b.get(c);
        let n = tree::load_node(&mut src, &at, &key).unwrap();
        assert!(tree::list_dir(&mut src, &n).is_err());
        assert!(tree::lookup(&mut src, &n, "a").is_err());
        assert!(tree::resolve(&mut src, &at, &key, "a").is_err());
        assert!(tree::follow(&mut src, &at, &[f.tag()], &f, "a").is_err());
    });
}

/// Blocks that each link to the next one many times: a walk that opens every
/// link opens 300^6 of them.
#[test]
fn one_part_named_many_times() {
    let (mut b, key) = (Blocks(HashMap::new(), 0), root());
    let mut at = b.node(&key, &[]);
    for _ in 0..6 {
        let kids: Vec<_> = (0..300).map(|i| (entry(&format!("{i:03}"), Kind::Part, 0), at, [0; 8])).collect();
        at = b.node(&key, &kids);
    }
    let f = key.child("a", 0);
    small_stack(move || {
        let mut src = |c: &Cid| b.get(c);
        assert!(!matches!(tree::follow(&mut src, &at, &[f.tag()], &f, "a"), Ok(Some(_))));
    });
}

/// Directories in directories: every walk over them ends in an error, or in
/// the whole, but does not run out of stack.
#[test]
fn a_directory_nested_without_end() {
    assert!(reseal_nested(tree::MAX_DEPTH).is_ok());
    assert!(reseal_nested(tree::MAX_DEPTH + 1).is_err());
    assert!(reseal_nested(20_000).is_err());
}

fn reseal_nested(deep: usize) -> Result<Child> {
    let (mut b, top) = (Blocks(HashMap::new(), 0), root());
    let mut keys = vec![top.clone()];
    for i in 0..deep {
        keys.push(keys[i].child("d", 0));
    }
    let mut at = b.node(&keys[deep], &[]);
    let mut git = kunai_core::git::tree_id(&[]);
    for k in keys.windows(2).rev() {
        let e = Entry { git: git.to_vec(), ..entry("d", Kind::Dir, 0) };
        git = kunai_core::git::tree_id(&[kunai_core::git::GitEntry { mode: "40000", name: b"d", id: git }]);
        at = b.node(&k[0], &[(e, at, k[1].tag())]);
    }
    small_stack(move || {
        let old = kunai_core::access::root_child(at, top.clone(), 0, git);
        let new = Seed::from_bytes([3; 32]).root_key(0, 1);
        let mut src = |c: &Cid| b.get(c);
        let mut sink = |_| Ok(());
        tree::reseal(&mut tree::Through { src: &mut src, sink: &mut sink }, &old, &new)
    })
}

/// A size that no file has, in an entry its owner signed.
#[test]
fn a_size_that_is_not_there() {
    let key = root();
    for (kind, size) in [(Kind::File, u64::MAX), (Kind::Chunked, u64::MAX), (Kind::Chunked, 1 << 62), (Kind::Chunked, 0)] {
        let list = to_cbor(&tree::ChunkList { chunks: vec![raw_cid(b"x"); 3], size });
        let c = Child { entry: entry("a", kind, size), cid: cbor_cid(&list), key: key.clone() };
        let mut src = |_: &Cid| Ok(list.clone());
        assert!(tree::read_file(&mut src, &c).is_err());
        for (a, z) in [(0, u64::MAX), (u64::MAX - 1, u64::MAX), (1 << 40, 1 << 61)] {
            let r = tree::read_range(&mut src, &c, a, z);
            assert!(r.is_err() || r.unwrap().is_empty());
        }
    }
}

/// Names chosen so that every one of them ends a part: a split that follows
/// them gives as many parts as there were entries, and so on for ever.
#[test]
fn names_that_all_end_a_part() {
    let mut names = vec![];
    let mut i = 0u64;
    while names.len() < 3000 {
        let n = format!("{i:0>250}");
        let h = cids::sha256(n.as_bytes());
        if h[0] == 0 && h[1] < 64 {
            names.push(n);
        }
        i += 1;
    }
    let (done, wait) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let key = root();
        let cid = raw_cid(b"x");
        let kids: Vec<Child> = names.iter().map(|n| Child { entry: entry(n, Kind::File, 1), cid, key: key.child(n, 0) }).collect();
        let (dir, blocks) = tree::build_dir("", kids, &key).unwrap();
        let blocks: HashMap<Cid, Vec<u8>> = blocks.into_iter().collect();
        let mut src = |c: &Cid| Ok(blocks[c].clone());
        let node = tree::load_node(&mut src, &dir.cid, &key).unwrap();
        done.send(tree::list_dir(&mut src, &node).unwrap().len()).unwrap();
    });
    assert_eq!(wait.recv_timeout(Duration::from_secs(20)).expect("the split does not end"), 3000);
}

/// Found by the fuzzer: more leaves asked for than there are. No caller did.
#[test]
fn an_empty_chunk_list_is_an_error() {
    let mut b = Blocks(HashMap::new(), 0);
    let list = b.put(to_cbor(&tree::ChunkList { chunks: vec![], size: 0 }));
    let r = tree::chunk_leaves(&mut |c| b.get(c), &list, 0, 0, 1, tree::CHUNK, tree::FANOUT);
    assert!(r.is_err(), "{r:?}");
}

/// XChaCha20-Poly1305 does not commit to its key: whoever knows two keys can
/// make one block that opens under both, to different texts. The nonce that
/// the format asks for rules it out, if readers check it.
#[test]
fn a_block_with_another_nonce_is_refused() {
    use kunai_core::crypto::{ad_file, seal_with_nonce};
    let key = root();
    let text = b"hello\n";
    let (good, _) = tree::seal_text(&key, text);
    let block = seal_with_nonce(&key.seal_key(), &[5; 24], &ad_file(&key.pin), text);
    assert_ne!(raw_cid(&block), good);
    assert!(tree::open_text(&key, &block).is_err(), "a text");
    let mut b = Blocks(HashMap::new(), 0);
    b.0.insert(raw_cid(&block), block.clone());
    let file = Child { entry: Entry { git: kunai_core::git::blob_id(text).to_vec(), ..entry("a", Kind::File, 6) }, cid: raw_cid(&block), key: key.clone() };
    assert!(tree::read_file(&mut |c| b.get(c), &file).is_err(), "a file");
    let sealed = seal_with_nonce(&key.seal_key(), &[5; 24], &ad_tree(&key.pin), &to_cbor(&Vec::<Entry>::new()));
    let node = b.put(to_cbor(&TreeBlock { links: vec![], tags: vec![], sealed }));
    assert!(tree::load_node(&mut |c| b.get(c), &node, &key).is_err(), "a directory");
}
