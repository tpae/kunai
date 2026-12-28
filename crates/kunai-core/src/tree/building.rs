//! Making the blocks of files, links and folders.

use super::*;

// ---------------------------------------------------------------- sealing

/// The one form of a file's block under a key: compressed where the key says so
/// and it helps, else as it is.
pub(super) fn leaf_block(key: &NodeKey, pt: &[u8]) -> Block {
    if key.squeezes()
        && let Some(z) = squeeze(pt)
    {
        let b = seal_det(&key.seal_key(), &ad_file_squeezed(&key.pin), &z);
        return (raw_cid(&b), b);
    }
    let b = seal_det(&key.seal_key(), &ad_file(&key.pin), pt);
    (raw_cid(&b), b)
}

pub(super) fn link_block(key: &NodeKey, target: &[u8]) -> Block {
    let b = seal_det(&key.seal_key(), &ad_symlink(&key.pin), target);
    (raw_cid(&b), b)
}

/// The block of a submodule: the commit ID it points at, sealed.
pub(super) fn gitlink_block(key: &NodeKey, commit: &[u8]) -> Block {
    let b = seal_det(&key.seal_key(), &ad_gitlink(&key.pin), commit);
    (raw_cid(&b), b)
}

// ---------------------------------------------------------------- building

/// A block to store: its CID and bytes.
pub type Block = (Cid, Vec<u8>);

/// A finished child: its entry (with name), the CID its link names, and its
/// key. A part has its directory's key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Child {
    pub entry: Entry,
    pub cid: Cid,
    pub key: NodeKey,
}

pub(super) fn child(name: &str, kind: Kind, size: u64, exec: bool, git: Oid, key: &NodeKey, cid: Cid) -> Child {
    let epoch = if kind == Kind::Part { 0 } else { key.epoch };
    Child { entry: Entry { name: name.into(), kind, size, exec, git: git.to_vec(), epoch, mode: None }, cid, key: key.clone() }
}

/// Number of leaves under each child of a chunk list with `n` leaves, or
/// `None` when its links are the leaves themselves. Frozen rule: a list
/// with at most `fanout` leaves links them directly; otherwise its
/// children are full subtrees of `fanout^(h-1)` leaves, the last one
/// partial, where `h` is the least height with `fanout^h >= n`.
pub fn chunk_span(n: usize, fanout: usize) -> Option<usize> {
    if n <= fanout {
        return None;
    }
    let mut span = fanout;
    while span.saturating_mul(fanout) < n {
        span *= fanout;
    }
    Some(span)
}

/// The chunk lists over `leaves`, chunks of `chunk` bytes that hold `size`
/// bytes in all. Returns the top list's CID.
pub fn chunk_lists(leaves: &[Cid], size: u64, chunk: usize, fanout: usize, out: &mut Vec<Block>) -> Cid {
    let chunks = match chunk_span(leaves.len(), fanout) {
        None => leaves.to_vec(),
        Some(span) => {
            let under = span as u64 * chunk as u64;
            leaves.chunks(span).enumerate().map(|(i, c)| chunk_lists(c, under.min(size - i as u64 * under), chunk, fanout, out)).collect()
        }
    };
    let b = to_cbor(&ChunkList { chunks, size });
    let cid = cbor_cid(&b);
    out.push((cid, b));
    cid
}

/// A file as it was stored before layout 4: chunks of one size, under lists
/// that say in the clear how large it is. Nothing makes these any more but
/// tests and test vectors, which show that they stay readable.
pub fn build_file_with(name: &str, data: &[u8], exec: bool, key: &NodeKey, chunk: usize, fanout: usize) -> (Child, Vec<Block>) {
    let mut blocks: Vec<Block> = if data.is_empty() { vec![leaf_block(key, data)] } else { data.chunks(chunk).map(|c| leaf_block(key, c)).collect() };
    let leaves: Vec<Cid> = blocks.iter().map(|b| b.0).collect();
    let c = over_pieces(name, &leaves, data.len() as u64, exec, git::blob_id(data), key, chunk, fanout, &mut blocks);
    (c, blocks)
}

#[expect(clippy::too_many_arguments, reason = "what one step down the tree needs, each used once")]
pub(super) fn over_pieces(
    name: &str,
    leaves: &[Cid],
    size: u64,
    exec: bool,
    git: Oid,
    key: &NodeKey,
    chunk: usize,
    fanout: usize,
    out: &mut Vec<Block>,
) -> Child {
    if size <= chunk as u64 {
        return child(name, Kind::File, size, exec, git, key, leaves[0]);
    }
    let top = chunk_lists(leaves, size, chunk, fanout, out);
    child(name, Kind::Chunked, size, exec, git, key, top)
}

/// One piece of a file, at most [`CHUNK`] bytes, sealed under the file's key.
pub fn seal_piece(key: &NodeKey, bytes: &[u8]) -> Block {
    leaf_block(key, bytes)
}

/// The entry of a file whose pieces were sealed with [`seal_piece`], one
/// after the other: what [`build_file`] makes of a file held in memory.
/// `pieces` has the plaintext bytes of each. The lists go to `out`.
pub fn file_of_pieces(name: &str, pieces: &[(Cid, u64)], cut: Cut, exec: bool, git: Oid, key: &NodeKey, out: &mut Vec<Block>) -> Result<Child> {
    check_name(name)?;
    let size = pieces.iter().map(|p| p.1).sum();
    match pieces {
        [] => Err(Error::Invalid("a file has at least one piece".into())),
        [(cid, _)] => Ok(child(name, Kind::File, size, exec, git, key, *cid)),
        _ => Ok(child(name, Kind::Chunked, size, exec, git, key, piece_lists(pieces, cut, key, FANOUT, out))),
    }
}

/// The lists over `pieces`, by the rule of [`chunk_span`]. Returns the top
/// one's CID.
pub fn piece_lists(pieces: &[(Cid, u64)], cut: Cut, key: &NodeKey, fanout: usize, out: &mut Vec<Block>) -> Cid {
    let under: Vec<(Cid, u64)> = match chunk_span(pieces.len(), fanout) {
        None => pieces.to_vec(),
        Some(span) => pieces.chunks(span).map(|p| (piece_lists(p, cut, key, fanout, out), p.iter().map(|p| p.1).sum())).collect(),
    };
    let cuts = Cuts { cut, sizes: under.iter().flat_map(|p| p.1.to_be_bytes()).collect() };
    let sealed = seal_det(&key.seal_key(), &ad_pieces(&key.pin), &to_cbor(&cuts));
    let b = to_cbor(&PieceList { pieces: under.iter().map(|p| p.0).collect(), sealed });
    let cid = cbor_cid(&b);
    out.push((cid, b));
    cid
}

/// A regular file, sealed under its own `key`: one block, or pieces of at
/// most [`CHUNK`] bytes, cut as [`crate::cut`] says, under lists of at most
/// [`FANOUT`] links.
pub fn build_file(name: &str, data: &[u8], exec: bool, key: &NodeKey) -> Result<(Child, Vec<Block>)> {
    let ends = if data.len() <= CHUNK { vec![data.len() as u64] } else { crate::cut::cuts(key, data) };
    let starts = std::iter::once(0).chain(ends.iter().copied());
    let cuts: Vec<&[u8]> = starts.zip(&ends).map(|(a, b)| &data[a as usize..*b as usize]).collect();
    let mut blocks: Vec<Block> = cuts.iter().map(|p| leaf_block(key, p)).collect();
    let pieces: Vec<(Cid, u64)> = blocks.iter().zip(&cuts).map(|(b, p)| (b.0, p.len() as u64)).collect();
    let c = file_of_pieces(name, &pieces, Cut::Keyed, exec, git::blob_id(data), key, &mut blocks)?;
    Ok((c, blocks))
}

/// A symbolic link. The target is 1 byte to one chunk, with no NUL.
pub fn build_symlink(name: &str, target: &[u8], key: &NodeKey) -> Result<(Child, Vec<Block>)> {
    check_name(name)?;
    check_target(target, CHUNK)?;
    let (cid, b) = link_block(key, target);
    Ok((child(name, Kind::Symlink, target.len() as u64, false, git::blob_id(target), key, cid), vec![(cid, b)]))
}

/// A submodule: a pointer to a commit of another repository, which kunai
/// never asks for.
pub fn build_gitlink(name: &str, commit: Oid, key: &NodeKey) -> Result<(Child, Vec<Block>)> {
    check_name(name)?;
    let (cid, b) = gitlink_block(key, &commit);
    Ok((child(name, Kind::Gitlink, 0, false, commit, key, cid), vec![(cid, b)]))
}

pub(super) fn check_target(t: &[u8], max: usize) -> Result<()> {
    if t.is_empty() || t.len() > max || t.contains(&0) {
        return Err(Error::Invalid("a symlink target is 1 byte to one chunk long, with no NUL".into()));
    }
    Ok(())
}

/// The git tree ID and total size of a directory's children (parts
/// already flattened away).
pub fn dir_summary(children: &[Child]) -> Result<(Oid, u64)> {
    let mut ge = Vec::with_capacity(children.len());
    let mut size = 0u64;
    for c in children {
        let mode = c.entry.git_mode().ok_or_else(|| Error::Record("a part inside a directory listing".into()))?;
        ge.push(GitEntry { mode, name: c.entry.name.as_bytes(), id: c.entry.oid() });
        size = size.saturating_add(c.entry.size);
    }
    Ok((git::tree_id(&ge), size))
}

/// A tree block, and the size it has or would have uncompressed: directories
/// are split by that, so that where depends on nothing but their entries.
pub(super) fn encode_node(children: &[Child], key: &NodeKey) -> (Vec<u8>, usize) {
    let links = children.iter().map(|c| c.cid).collect();
    let tags = children.iter().flat_map(|c| if c.entry.kind == Kind::Part { [0; 8] } else { c.key.tag() }).collect();
    let entries: Vec<&Entry> = children.iter().map(|c| &c.entry).collect();
    let text = to_cbor(&entries);
    let (sealed, saved) = match key.squeezes().then(|| squeeze(&text)).flatten() {
        Some(z) => (seal_det(&key.seal_key(), &ad_tree_squeezed(&key.pin), &z), text.len() - z.len()),
        None => (seal_det(&key.seal_key(), &ad_tree(&key.pin), &text), 0),
    };
    // The length before a byte string is part of it: at most 4 bytes more.
    let b = to_cbor(&TreeBlock { links, tags, sealed });
    let whole = b.len() + saved + cbor_head(text.len() + SEAL_OVERHEAD) - cbor_head(text.len() + SEAL_OVERHEAD - saved);
    (b, whole)
}

/// Bytes that DAG-CBOR writes before a string of `n` bytes.
pub(super) fn cbor_head(n: usize) -> usize {
    match n {
        0..24 => 1,
        24..256 => 2,
        256..65536 => 3,
        _ => 5,
    }
}

/// Builder convention for splitting a large directory: close a part after
/// an entry whose name's SHA-256 starts with a zero byte and a byte below
/// 64 (one name in 1024 on average), or before an entry that would take
/// the part's entries, links and tags over [`PART_TARGET`] bytes. Content-defined
/// boundaries keep most parts unchanged when a few names change.
pub const PART_TARGET: usize = 768 * 1024;

pub(super) fn is_boundary(name: &str) -> bool {
    let h = sha256(name.as_bytes());
    h[0] == 0 && h[1] < 64
}

pub(super) fn split(children: Vec<Child>, key: &NodeKey, out: &mut Vec<Block>) -> Vec<Child> {
    // Names can be chosen so that each ends a part, and then a split leaves as
    // many entries as there were. Such a level is cut by size alone.
    let by_name = children.iter().filter(|c| is_boundary(&c.entry.name)).count() <= children.len() / 4;
    let mut parts = Vec::new();
    let mut cur: Vec<Child> = Vec::new();
    let mut cur_size = 0usize;
    let mut close = |cur: &mut Vec<Child>, parts: &mut Vec<Child>| {
        let b = encode_node(cur, key).0;
        let cid = cbor_cid(&b);
        out.push((cid, b));
        let size = cur.iter().map(|c| c.entry.size).fold(0u64, u64::saturating_add);
        parts.push(child(&cur[0].entry.name, Kind::Part, size, false, [0; 20], key, cid));
        cur.clear();
    };
    for c in children {
        let cost = to_cbor(&c.entry).len() + to_cbor(&c.cid).len() + 8;
        if !cur.is_empty() && cur_size + cost > PART_TARGET {
            close(&mut cur, &mut parts);
            cur_size = 0;
        }
        let boundary = by_name && is_boundary(&c.entry.name);
        cur.push(c);
        cur_size += cost;
        if boundary {
            close(&mut cur, &mut parts);
            cur_size = 0;
        }
    }
    if !cur.is_empty() {
        close(&mut cur, &mut parts);
    }
    parts
}

/// A directory from its children, in any order. Writes one tree block, or,
/// when the entries do not fit in one block, parts under an index block.
/// Returns the directory's entry (kind `dir`) and the new blocks.
pub fn build_dir(name: &str, mut children: Vec<Child>, key: &NodeKey) -> Result<(Child, Vec<Block>)> {
    if !name.is_empty() {
        check_name(name)?;
    }
    check_depth(key)?;
    for c in &children {
        check_name(&c.entry.name)?;
        if c.entry.kind == Kind::Part {
            return Err(Error::Invalid("parts are made by build_dir".into()));
        }
        if c.key != key.child(&c.entry.name, c.entry.epoch) {
            return Err(Error::Invalid(format!("{:?} was sealed for another path", c.entry.name)));
        }
    }
    children.sort_by(|a, b| a.entry.name.as_bytes().cmp(b.entry.name.as_bytes()));
    check_order(children.iter().map(|c| c.entry.name.as_str()))?;
    let (oid, size) = dir_summary(&children)?;
    let mut blocks = Vec::new();
    let mut level = children;
    loop {
        let (b, whole) = encode_node(&level, key);
        if whole <= MAX_BLOCK {
            let cid = cbor_cid(&b);
            blocks.push((cid, b));
            return Ok((child(name, Kind::Dir, size, false, oid, key, cid), blocks));
        }
        level = split(level, key, &mut blocks);
    }
}

#[derive(Default)]
pub(super) struct DirDraft {
    pub(super) files: Vec<Child>,
    pub(super) dirs: std::collections::BTreeMap<String, DirDraft>,
}

/// The directories of a whole version, from its built files by path
/// (`a/b/c.txt`). New blocks go to `sink`; the root's entry is returned.
/// The CLI and the browser both build a new pin with this, so the same
/// files give the same root. Each file was built with the key
/// [`path_key`] gives for its path.
pub fn build_root(files: Vec<(String, Child)>, key: &NodeKey, sink: &mut dyn FnMut(Block)) -> Result<Child> {
    fn dir(name: &str, d: DirDraft, key: &NodeKey, sink: &mut dyn FnMut(Block)) -> Result<Child> {
        let mut children = d.files;
        for (n, sub) in d.dirs {
            children.push(dir(&n, sub, &key.child(&n, 0), sink)?);
        }
        let (c, blocks) = build_dir(name, children, key)?;
        blocks.into_iter().for_each(sink);
        Ok(c)
    }
    let mut root = DirDraft::default();
    for (path, child) in files {
        let segs = segments(&path)?;
        let (last, dirs) = segs.split_last().ok_or_else(|| Error::Invalid("empty path".into()))?;
        if *last != child.entry.name {
            return Err(Error::Invalid(format!("the entry for {path:?} is named {:?}", child.entry.name)));
        }
        let mut d = &mut root;
        for s in dirs {
            d = d.dirs.entry(s.to_string()).or_default();
        }
        d.files.push(child);
    }
    dir("", root, key, sink)
}
