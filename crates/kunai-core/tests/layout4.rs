//! Layout 4 (docs/protocol.md, "Layout 4"): blocks compressed before they are sealed,
//! and large files as pieces under a sealed list. What was stored before
//! stays readable and keeps its blocks.

use kunai_core::cids::{Cid, DAG_CBOR};
use kunai_core::keys::{NodeKey, Seed};
use kunai_core::tree::{self, CHUNK, Child, Kind};
use kunai_core::{MAX_BLOCK, SEAL_OVERHEAD};
use std::collections::BTreeMap;

type Blocks = BTreeMap<Cid, Vec<u8>>;

fn root() -> NodeKey {
    Seed::from_bytes([7; 32]).root_key(0, 0).squeezing(true)
}

fn text(n: usize) -> Vec<u8> {
    (0..).flat_map(|i: u32| format!("line {i}: the {} of {}\n", i.wrapping_mul(7919) % 1009, i % 13).into_bytes()).take(n).collect()
}

/// Bytes that do not compress.
fn noise(n: usize, seed: u8) -> Vec<u8> {
    (0..).flat_map(|i: u64| kunai_core::cids::sha256(&[&i.to_be_bytes()[..], &[seed]].concat())).take(n).collect()
}

fn file(b: &mut Blocks, name: &str, data: &[u8], key: &NodeKey) -> Child {
    let (c, new) = tree::build_file(name, data, false, &key.child(name, 0)).unwrap();
    b.extend(new);
    c
}

fn read(b: &Blocks, c: &Child) -> Vec<u8> {
    tree::read_file(&mut |x| Ok(b[x].clone()), c).unwrap()
}

#[test]
fn text_gets_smaller_and_noise_stays_as_it_was() {
    let (on, off) = (root(), root().squeezing(false));
    let mut b = Blocks::new();
    let t = text(50_000);
    let c = file(&mut b, "a.txt", &t, &on);
    assert!(b[&c.cid].len() < t.len() / 3, "{} of {}", b[&c.cid].len(), t.len());
    assert_eq!(read(&b, &c), t);
    // The entry says the same as before: nothing in the clear tells.
    let p = file(&mut b, "a.txt", &t, &off);
    assert_eq!(b[&p.cid].len(), t.len() + SEAL_OVERHEAD);
    assert_eq!(c.entry, p.entry);
    // What does not get smaller is the block it always was.
    for d in [noise(9_000, 1), vec![], b"x".to_vec()] {
        assert_eq!(file(&mut b, "n", &d, &on), file(&mut b, "n", &d, &off));
    }
    // A single-file pin.
    let (cid, block) = tree::seal_text(&on, &t);
    assert!(block.len() < t.len() / 3 && cid != tree::seal_text(&off, &t).0);
    assert_eq!(tree::open_text(&off, &block).unwrap(), t);
}

#[test]
fn folders_get_smaller_and_split_where_they_did() {
    let (on, off) = (root(), root().squeezing(false));
    let build = |key: &NodeKey, n: usize| {
        let mut b = Blocks::new();
        let kids = (0..n).map(|i| file(&mut b, &format!("source_{i:05}.txt"), b"same", key)).collect();
        let files = b.len();
        let (d, new) = tree::build_dir("", kids, key).unwrap();
        b.extend(new.iter().cloned());
        (d, new, b, files)
    };
    let ((d, new, b, _), (_, old, ..)) = (build(&on, 100), build(&off, 100));
    assert!(new[0].1.len() + 2_000 < old[0].1.len(), "{} and {}", new[0].1.len(), old[0].1.len());
    let node = tree::load_node(&mut |x| Ok(b[x].clone()), &d.cid, &off).unwrap();
    assert_eq!(node.children.len(), 100);
    // How a large folder is split does not depend on how small it gets.
    let ((_, new, ..), (_, old, ..)) = (build(&on, 9_000), build(&off, 9_000));
    assert!(new.len() > 1);
    assert_eq!(new.len(), old.len());
}

#[test]
fn a_large_file_says_nothing_of_itself_in_the_clear() {
    let mut b = Blocks::new();
    let size = 3 * CHUNK + 12_345;
    for data in [text(size), noise(size, 2)] {
        let c = file(&mut b, "big", &data, &root());
        assert_eq!((c.entry.kind, c.entry.size, c.cid.codec()), (Kind::Chunked, size as u64, DAG_CBOR));
        let list: tree::PieceList = tree::decode_block(&b[&c.cid]).unwrap();
        assert!(list.pieces.len() >= 4);
        assert!(b.values().all(|x| x.len() <= MAX_BLOCK));
        assert_eq!(read(&b, &c), data);
        // A range opens the list and the pieces that hold it.
        for (from, to) in [(0, 1), (CHUNK - 5, CHUNK + 5), (2 * CHUNK + 7, 2 * CHUNK + 8), (size - 1, size), (0, size)] {
            let mut seen = vec![];
            let mut src = |x: &Cid| {
                seen.push(*x);
                Ok(b[x].clone())
            };
            assert_eq!(tree::read_range(&mut src, &c, from as u64, to as u64).unwrap(), &data[from..to]);
            assert!(to - from > 10 || seen.len() <= 3, "{}", seen.len());
        }
    }
}

#[test]
fn large_files_of_before_are_read_and_resealed() {
    let old = root().squeezing(false).child("big", 0);
    let data = text(2 * CHUNK + 9);
    let (c, blocks) = tree::build_file_with("big", &data, false, &old, CHUNK, tree::FANOUT);
    let mut b: Blocks = blocks.into_iter().collect();
    assert!(tree::decode_block::<tree::ChunkList>(&b[&c.cid]).is_ok());
    assert_eq!(read(&b, &c), data);
    assert_eq!(tree::read_range(&mut |x| Ok(b[x].clone()), &c, CHUNK as u64 - 2, CHUNK as u64 + 2).unwrap(), &data[CHUNK - 2..CHUNK + 2]);
    let new = {
        let was = b.clone();
        let mut sink = |(c, x): tree::Block| {
            b.insert(c, x);
            Ok(())
        };
        let mut src = |x: &Cid| Ok(was[x].clone());
        tree::reseal(&mut tree::Through { src: &mut src, sink: &mut sink }, &c, &root().child("big", 1)).unwrap()
    };
    assert!(tree::decode_block::<tree::PieceList>(&b[&new.cid]).is_ok());
    assert_eq!(read(&b, &new), data);
}

/// 1 KiB more near the start of a large file: the pieces after it are the
/// blocks they were, though every byte of theirs has moved.
#[test]
fn an_insertion_keeps_the_blocks_after_it() {
    let mut b = Blocks::new();
    let data = noise(24 << 20, 3);
    let old = file(&mut b, "big", &data, &root());
    let before: std::collections::BTreeSet<Cid> = b.keys().copied().collect();
    let mut more = data.clone();
    more.splice(5000..5000, noise(1024, 4));
    let new = file(&mut b, "big", &more, &root());
    let up: usize = b.iter().filter(|(c, _)| !before.contains(c)).map(|(_, x)| x.len()).sum();
    assert!(up < 4 << 20, "{up} bytes are new");
    assert_eq!((read(&b, &old), read(&b, &new)), (data, more));
}
