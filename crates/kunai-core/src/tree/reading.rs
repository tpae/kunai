//! Reading folders and files out of blocks that nobody has to be trusted for.

use super::*;

/// A fetcher of blocks by CID. Every block it returns is hash-checked here.
pub type Fetch<'a> = dyn FnMut(&Cid) -> Result<Vec<u8>> + 'a;

/// An opened tree block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub cid: Cid,
    /// The directory's key.
    pub key: NodeKey,
    pub children: Vec<Child>,
}

impl Node {
    /// Whether this block is an index of parts.
    pub fn is_index(&self) -> bool {
        self.children.first().is_some_and(|c| c.entry.kind == Kind::Part)
    }
}

pub(super) fn check_depth(key: &NodeKey) -> Result<()> {
    if key.depth() > MAX_DEPTH {
        return Err(Error::Invalid(format!("more than {MAX_DEPTH} directories inside each other")));
    }
    Ok(())
}

pub(super) fn check_part_depth(depth: usize) -> Result<()> {
    if depth > MAX_PART_DEPTH {
        return Err(Error::Record("too many parts inside each other".into()));
    }
    Ok(())
}

/// Check one tree block: hash, canonical encoding, sealing, tags and the
/// entry rules. `key` is the key of the directory it belongs to.
pub fn open_node(cid: &Cid, bytes: &[u8], key: &NodeKey) -> Result<Node> {
    check_depth(key)?;
    let block = tree_block(cid, bytes)?;
    let text = match open_det(&key.seal_key(), &ad_tree_squeezed(&key.pin), &block.sealed, "tree block") {
        Ok(z) => unsqueeze(&z)?,
        Err(_) => open_det(&key.seal_key(), &ad_tree(&key.pin), &block.sealed, "tree block")?,
    };
    let entries: Vec<Entry> = decode_sealed(&text)?;
    if entries.len() != block.links.len() {
        return Err(Error::Record("a tree block has one entry per link".into()));
    }
    let parts = entries.first().is_some_and(|e| e.kind == Kind::Part);
    let mut children = Vec::with_capacity(entries.len());
    for ((entry, cid), tag) in entries.into_iter().zip(block.links).zip(block.tags.chunks(8)) {
        check_entry(&entry, &cid, parts)?;
        let (k, want) = if parts {
            (key.clone(), [0; 8])
        } else {
            let k = key.child(&entry.name, entry.epoch);
            let t = k.tag();
            (k, t)
        };
        if tag != want {
            return Err(Error::Record(format!("entry {:?}: wrong tag", entry.name)));
        }
        children.push(Child { entry, cid, key: k });
    }
    check_order(children.iter().map(|c| c.entry.name.as_str()))?;
    Ok(Node { cid: *cid, key: key.clone(), children })
}

/// A tree block as anyone can check it, with no key: hash, canonical
/// encoding, one tag per link.
pub fn tree_block(cid: &Cid, bytes: &[u8]) -> Result<TreeBlock> {
    check(cid, bytes)?;
    if cid.codec() != DAG_CBOR {
        return Err(Error::Record("a tree block must be dag-cbor".into()));
    }
    let b: TreeBlock = decode_block(bytes)?;
    if b.tags.len() != 8 * b.links.len() {
        return Err(Error::Record("a tree block has one tag per link".into()));
    }
    Ok(b)
}

pub(super) fn check_entry(e: &Entry, link: &Cid, parts: bool) -> Result<()> {
    check_name(&e.name)?;
    let bad = |why: &str| Err(Error::Record(format!("entry {:?}: {why}", e.name)));
    if e.git.len() != 20 {
        return bad("git must be 20 bytes");
    }
    if (e.kind == Kind::Part) != parts {
        return bad("a block holds only parts or no parts");
    }
    if e.exec && !e.kind.is_file() {
        return bad("only files are executable");
    }
    if e.mode.as_ref().is_some_and(|m| git::plain_mode(m) == m || Some(git::plain_mode(m)) != e.kind.git_mode(e.exec)) {
        return bad("a mode is said only where it is an old one of the kind");
    }
    let codec_ok = match e.kind {
        Kind::File | Kind::Symlink => link.codec() == RAW,
        Kind::Chunked | Kind::Dir | Kind::Part => link.codec() == DAG_CBOR,
        Kind::Gitlink => link.codec() == RAW,
    };
    if !codec_ok {
        return bad("link codec does not match the kind");
    }
    match e.kind {
        k if (k == Kind::Part) != (e.git == [0; 20]) => bad("a part, and nothing else, has a zero git ID"),
        Kind::Part if e.epoch != 0 => bad("a part has epoch 0"),
        Kind::Gitlink if e.size != 0 => bad("a gitlink has size 0"),
        Kind::Symlink if e.size == 0 => bad("a symlink target is not empty"),
        _ => Ok(()),
    }
}

/// Fetch and open a tree block.
pub fn load_node(src: &mut Fetch, cid: &Cid, key: &NodeKey) -> Result<Node> {
    let bytes = src(cid)?;
    open_node(cid, &bytes, key)
}

/// All children of a directory, following its parts. Checks that parts are
/// named by their first entry, add up, and that names are in order and
/// unique (ignoring case) across the whole directory.
pub fn list_dir(src: &mut Fetch, node: &Node) -> Result<Vec<Child>> {
    let mut out = Vec::new();
    flatten(src, node, 0, &mut out)?;
    check_order(out.iter().map(|c| c.entry.name.as_str()))?;
    Ok(out)
}

pub(super) fn flatten(src: &mut Fetch, node: &Node, depth: usize, out: &mut Vec<Child>) -> Result<()> {
    check_part_depth(depth)?;
    if !node.is_index() {
        out.extend(node.children.iter().cloned());
        return Ok(());
    }
    for p in &node.children {
        let sub = load_node(src, &p.cid, &p.key)?;
        check_part(p, &sub)?;
        let start = out.len();
        flatten(src, &sub, depth + 1, out)?;
        let sum = out[start..].iter().map(|c| c.entry.size).fold(0u64, u64::saturating_add);
        if sum != p.entry.size {
            return Err(Error::Record(format!("part {:?} size does not add up", p.entry.name)));
        }
    }
    Ok(())
}

pub(super) fn check_part(p: &Child, sub: &Node) -> Result<()> {
    if sub.children.first().map(|c| c.entry.name.as_str()) != Some(p.entry.name.as_str()) {
        return Err(Error::Record(format!("part {:?} is not named by its first entry", p.entry.name)));
    }
    Ok(())
}

/// Find one name in a directory, opening only the parts on the way.
pub fn lookup(src: &mut Fetch, node: &Node, name: &str) -> Result<Option<Child>> {
    lookup_at(src, node, name, 0)
}

pub(super) fn lookup_at(src: &mut Fetch, node: &Node, name: &str, depth: usize) -> Result<Option<Child>> {
    check_part_depth(depth)?;
    if node.is_index() {
        let i = node.children.partition_point(|c| c.entry.name.as_bytes() <= name.as_bytes());
        if i == 0 {
            return Ok(None);
        }
        let p = &node.children[i - 1];
        let sub = load_node(src, &p.cid, &p.key)?;
        check_part(p, &sub)?;
        return lookup_at(src, &sub, name, depth + 1);
    }
    Ok(node.children.binary_search_by(|c| c.entry.name.as_bytes().cmp(name.as_bytes())).ok().map(|i| node.children[i].clone()))
}

/// The git tree ID and size of a directory, reading its parts if any.
pub fn node_summary(src: &mut Fetch, node: &Node) -> Result<(Oid, u64)> {
    if node.is_index() { dir_summary(&list_dir(src, node)?) } else { dir_summary(&node.children) }
}

/// Split a path into names. `""` and `"/"` are the root.
pub fn segments(path: &str) -> Result<Vec<&str>> {
    let p = path.trim_matches('/');
    if p.is_empty() {
        return Ok(vec![]);
    }
    let segs: Vec<&str> = p.split('/').collect();
    for s in &segs {
        check_name(s).map_err(|e| Error::Invalid(format!("bad path {path:?}: {e}")))?;
    }
    Ok(segs)
}

/// A verified path.
#[derive(Clone, Debug)]
pub struct Resolved {
    /// The root tree's git ID, for checking the version's commit.
    pub root_oid: Oid,
    /// Bytes of every file below the root.
    pub root_size: u64,
    /// The entry the path names, or `None` for the root.
    pub child: Option<Child>,
    /// The directory node, when the path names a directory (or the root).
    pub dir: Option<Node>,
    /// The tags on the way from the root to the path: what a holder of the
    /// path's key needs to find it again. See [`follow`].
    pub route: Vec<Tag>,
}

/// Verify one path from a root tree, fetching only the blocks on the path
/// (and the parts of directories on it). Each directory's git ID and size
/// are checked against the entry that names it. A file's own bytes are
/// checked when read, by [`read_file`].
pub fn resolve(src: &mut Fetch, root: &Cid, key: &NodeKey, path: &str) -> Result<Resolved> {
    let segs = segments(path)?;
    let mut node = load_node(src, root, key)?;
    let (root_oid, root_size) = node_summary(src, &node)?;
    let mut current: Option<Child> = None;
    let mut route = Vec::with_capacity(segs.len());
    for (i, seg) in segs.iter().enumerate() {
        let c = lookup(src, &node, seg)?.ok_or_else(|| Error::Invalid(format!("no such path: {path}")))?;
        let last = i + 1 == segs.len();
        route.push(c.key.tag());
        if c.entry.kind == Kind::Dir {
            node = load_node(src, &c.cid, &c.key)?;
            let (oid, size) = node_summary(src, &node)?;
            if oid != c.entry.oid() || size != c.entry.size {
                return Err(Error::Hash(format!("directory {seg:?} does not match its entry's git ID or size")));
            }
        } else if !last {
            return Err(Error::Invalid(format!("no such path: {path} ({seg} is not a directory)")));
        }
        current = Some(c);
    }
    let is_dir = current.as_ref().is_none_or(|c| c.entry.kind == Kind::Dir);
    Ok(Resolved { root_oid, root_size, child: current, dir: is_dir.then_some(node), route })
}

/// Find the node a route leads to, from a version's root tree and with no
/// key but the node's own (docs/protocol.md, "Verifying with one path's key").
/// `name` is what the holder was told the path is called. `None` when the
/// version has no such path, or the key no longer opens it.
///
/// The child is verified from the root by hash, and as the owner's by the
/// key. What only the directory above knows is missing from its entry: the
/// executable bit, and the git ID of a chunked file, which is 20 zero bytes.
pub fn follow(src: &mut Fetch, root: &Cid, route: &[Tag], key: &NodeKey, name: &str) -> Result<Option<Child>> {
    check_name(name)?;
    if route.last() != Some(&key.tag()) {
        return Err(Error::Record("the route does not end at this key".into()));
    }
    let mut at = *root;
    for tag in route {
        match find_tag(src, &at, tag, 0, &mut Default::default())? {
            Some(c) => at = c,
            None => return Ok(None),
        }
    }
    let bytes = src(&at)?;
    check(&at, &bytes)?;
    let opened = if at.codec() == RAW {
        let (kind, data) = match open_leaf(Kind::File, key, &bytes) {
            Ok(d) => (Kind::File, d),
            Err(_) => match open_leaf(Kind::Symlink, key, &bytes) {
                Ok(d) => (Kind::Symlink, d),
                Err(_) => return Ok(None),
            },
        };
        child(name, kind, data.len() as u64, false, git::blob_id(&data), key, at)
    } else if let Ok(list) = decode_block::<ChunkList>(&bytes) {
        // Chunk lists are in the clear: open the first chunk to know the
        // file was sealed under this key.
        let n = usize::try_from(list.size).map_err(|_| Error::TooLarge("file".into()))?.div_ceil(CHUNK);
        if n < 2 {
            return Err(Error::Record("a chunked file has at least two chunks".into()));
        }
        let first = *chunk_leaves(src, &at, list.size, 0, 1, CHUNK, FANOUT)?.first().ok_or_else(|| Error::Record("an empty chunk list".into()))?;
        let b = src(&first)?;
        check(&first, &b)?;
        if open_leaf(Kind::File, key, &b).is_err() {
            return Ok(None);
        }
        child(name, Kind::Chunked, list.size, false, [0; 20], key, at)
    } else if let Ok(list) = decode_block::<PieceList>(&bytes) {
        let size = match open_pieces(&list, key) {
            Ok((_, sizes)) => sizes.iter().try_fold(0u64, |a, n| a.checked_add(*n)).ok_or_else(|| Error::TooLarge("file".into()))?,
            Err(Error::Decrypt(_)) => return Ok(None),
            Err(e) => return Err(e),
        };
        child(name, Kind::Chunked, size, false, [0; 20], key, at)
    } else {
        let node = match open_node(&at, &bytes, key) {
            Ok(n) => n,
            Err(Error::Decrypt(_)) => return Ok(None),
            Err(e) => return Err(e),
        };
        let (oid, size) = node_summary(src, &node)?;
        child(name, Kind::Dir, size, false, oid, key, at)
    };
    Ok(Some(opened))
}

/// The one link with `tag` in a directory, searching its parts. A directory
/// names each of its parts once; a block that is met again was put together to
/// be searched without end.
pub(super) fn find_tag(src: &mut Fetch, dir: &Cid, tag: &Tag, depth: usize, seen: &mut std::collections::HashSet<Cid>) -> Result<Option<Cid>> {
    check_part_depth(depth)?;
    if !seen.insert(*dir) {
        return Err(Error::Record("a part named twice".into()));
    }
    if dir.codec() != DAG_CBOR {
        return Ok(None);
    }
    let bytes = src(dir)?;
    check(dir, &bytes)?;
    // A file may sit where a directory was.
    let Ok(b) = tree_block(dir, &bytes) else { return Ok(None) };
    let mut found = None;
    for (l, t) in b.links.iter().zip(b.tags.chunks(8)) {
        let hit = if t == tag {
            Some(*l)
        } else if t == [0; 8] {
            find_tag(src, l, tag, depth + 1, seen)?
        } else {
            None
        };
        if hit.is_some() && found.replace(hit).is_some() {
            return Err(Error::Record("two entries with one tag".into()));
        }
    }
    Ok(found.flatten())
}

pub(super) fn open_pieces(list: &PieceList, key: &NodeKey) -> Result<(Cut, Vec<u64>)> {
    let c: Cuts = decode_sealed(&open_det(&key.seal_key(), &ad_pieces(&key.pin), &list.sealed, "piece list")?)?;
    if c.sizes.len() != 8 * list.pieces.len() || list.pieces.is_empty() {
        return Err(Error::Record("a piece list has one size per link".into()));
    }
    Ok((c.cut, c.sizes.chunks(8).map(|b| u64::from_be_bytes(b.try_into().unwrap())).collect()))
}

/// The pieces of a file, or of the target of a symlink, that hold its bytes
/// `start..end`, opening only the lists that name them.
pub fn spans(src: &mut Fetch, c: &Child, start: u64, end: u64) -> Result<Vec<Span>> {
    Ok(spans_cut(src, c, start, end)?.1)
}

pub(super) fn spans_cut(src: &mut Fetch, c: &Child, start: u64, end: u64) -> Result<(Cut, Vec<Span>)> {
    let e = &c.entry;
    let end = end.min(e.size);
    match e.kind {
        Kind::File | Kind::Symlink if e.size > CHUNK as u64 => Err(Error::Record(format!("entry {:?}: kind does not match its size", e.name))),
        Kind::File | Kind::Symlink => Ok((Cut::Fixed, vec![Span { cid: c.cid, at: 0, len: e.size }])),
        Kind::Chunked if e.size <= CHUNK as u64 => Err(Error::Record(format!("entry {:?}: kind does not match its size", e.name))),
        Kind::Chunked if start >= end => Ok((Cut::Fixed, vec![])),
        Kind::Chunked => {
            let bytes = src(&c.cid)?;
            check(&c.cid, &bytes)?;
            if decode_block::<ChunkList>(&bytes).is_ok() {
                let chunk = CHUNK as u64;
                let first = start / chunk;
                let leaves = chunk_leaves(src, &c.cid, e.size, first as usize, end.div_ceil(chunk) as usize, CHUNK, FANOUT)?;
                let at = |i: usize| (first + i as u64) * chunk;
                return Ok((Cut::Fixed, leaves.into_iter().enumerate().map(|(i, cid)| Span { cid, at: at(i), len: chunk.min(e.size - at(i)) }).collect()));
            }
            let mut out = vec![];
            let cut = piece_spans(src, &c.key, &c.cid, &bytes, (0, e.size), (start, end), 0, &mut out)?;
            Ok((cut, out))
        }
        _ => Err(Error::Invalid(format!("{:?} is not a file", e.name))),
    }
}

/// What one list says of the bytes `held` (from, to) of a file, as far as
/// `want` needs it.
#[expect(clippy::too_many_arguments, reason = "what one step down the tree needs, each used once")]
pub(super) fn piece_spans(
    src: &mut Fetch,
    key: &NodeKey,
    cid: &Cid,
    bytes: &[u8],
    held: (u64, u64),
    want: (u64, u64),
    depth: usize,
    out: &mut Vec<Span>,
) -> Result<Cut> {
    let bad = |m: &str| Error::Record(format!("piece list {cid}: {m}"));
    if depth >= MAX_LIST_DEPTH || cid.codec() != DAG_CBOR {
        return Err(bad("too many lists inside each other, or not a list"));
    }
    let list: PieceList = decode_block(bytes)?;
    let (cut, sizes) = open_pieces(&list, key)?;
    let leaves = list.pieces[0].codec() == RAW;
    if list.pieces.iter().any(|p| (p.codec() == RAW) != leaves) || sizes.iter().any(|n| *n == 0 || (leaves && *n > CHUNK as u64)) {
        return Err(bad("a piece has 1 byte to one chunk, and a list holds pieces or lists"));
    }
    if sizes.iter().try_fold(held.0, |a, n| a.checked_add(*n)) != Some(held.1) {
        return Err(bad("its pieces do not add up to the file's size"));
    }
    let mut at = held.0;
    for (p, len) in list.pieces.iter().zip(sizes) {
        let to = at + len;
        if to > want.0 && at < want.1 {
            if leaves {
                out.push(Span { cid: *p, at, len });
            } else {
                let b = src(p)?;
                check(p, &b)?;
                piece_spans(src, key, p, &b, (at, to), want, depth + 1, out)?;
            }
        }
        at = to;
    }
    Ok(cut)
}

/// The leaf CIDs `from..to` of a file of `size` bytes stored before layout 4,
/// opening only the chunk lists that hold them.
pub fn chunk_leaves(src: &mut Fetch, list: &Cid, size: u64, from: usize, to: usize, chunk: usize, fanout: usize) -> Result<Vec<Cid>> {
    let bytes = src(list)?;
    check(list, &bytes)?;
    if list.codec() != DAG_CBOR {
        return Err(Error::Record("a chunk list must be dag-cbor".into()));
    }
    let cl: ChunkList = decode_block(&bytes)?;
    let n = usize::try_from(size.div_ceil(chunk as u64)).map_err(|_| Error::TooLarge("file".into()))?;
    let bad = || Error::Record("chunk list does not match the file size".into());
    if cl.size != size {
        return Err(bad());
    }
    match chunk_span(n, fanout) {
        None => {
            if cl.chunks.len() != n || cl.chunks.iter().any(|c| c.codec() != RAW) {
                return Err(bad());
            }
            cl.chunks.get(from..to).map(<[Cid]>::to_vec).ok_or_else(bad)
        }
        Some(span) => {
            if cl.chunks.len() != n.div_ceil(span) || cl.chunks.iter().any(|c| c.codec() != DAG_CBOR) {
                return Err(bad());
            }
            let mut out = Vec::new();
            for (i, c) in cl.chunks.iter().enumerate() {
                let (lo, hi) = (i * span, ((i + 1) * span).min(n));
                if hi <= from || lo >= to {
                    continue;
                }
                let under = span as u64 * chunk as u64;
                let sub = under.min(size - i as u64 * under);
                out.extend(chunk_leaves(src, c, sub, from.max(lo) - lo, to.min(hi) - lo, chunk, fanout)?);
            }
            Ok(out)
        }
    }
}

/// Read a file or symlink target, checking every block, the size and the
/// git blob ID. The bytes go to `sink` one piece at a time.
pub fn read_file_with(src: &mut Fetch, c: &Child, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let spans = spans(src, c, 0, c.entry.size)?;
    read_spans(src, c, &spans, sink)
}

/// [`read_file_with`] for a file stored before layout 4 with another chunk
/// size and fanout (tests and test vectors).
pub fn read_file_param(src: &mut Fetch, c: &Child, chunk: usize, fanout: usize, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let e = &c.entry;
    let size = usize::try_from(e.size).map_err(|_| Error::TooLarge("file".into()))?;
    let leaves = match e.kind {
        Kind::File | Kind::Symlink if size <= chunk => vec![c.cid],
        Kind::Chunked if size > chunk => chunk_leaves(src, &c.cid, e.size, 0, size.div_ceil(chunk), chunk, fanout)?,
        _ => return Err(Error::Record(format!("entry {:?}: kind does not match its size", e.name))),
    };
    let at = |i: usize| (i * chunk) as u64;
    let spans: Vec<Span> = leaves.into_iter().enumerate().map(|(i, cid)| Span { cid, at: at(i), len: (chunk as u64).min(e.size - at(i)) }).collect();
    read_spans(src, c, &spans, sink)
}

/// One piece, checked and opened.
pub(super) fn open_span(src: &mut Fetch, c: &Child, s: &Span) -> Result<Vec<u8>> {
    let bytes = src(&s.cid)?;
    check(&s.cid, &bytes)?;
    // The label it has follows from its size: a compressed text is shorter. So a
    // large block is not gone through twice.
    let plain = matches!(c.entry.kind, Kind::File | Kind::Chunked) && bytes.len() as u64 == s.len + SEAL_OVERHEAD as u64;
    let pt = if plain { open_det(&c.key.seal_key(), &ad_file(&c.key.pin), &bytes, "file block")? } else { open_leaf(c.entry.kind, &c.key, &bytes)? };
    if pt.len() as u64 != s.len {
        return Err(Error::Record(format!("entry {:?}: a block has the wrong size", c.entry.name)));
    }
    Ok(pt)
}

/// The bytes of `start..end` that one piece of the file holds.
pub fn read_span(src: &mut Fetch, c: &Child, s: &Span, start: u64, end: u64) -> Result<Vec<u8>> {
    let mut pt = open_span(src, c, s)?;
    pt.truncate(end.saturating_sub(s.at).min(s.len) as usize);
    pt.drain(..(start.saturating_sub(s.at) as usize).min(pt.len()));
    Ok(pt)
}

pub(super) fn read_spans(src: &mut Fetch, c: &Child, spans: &[Span], sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let e = &c.entry;
    let mut hasher = BlobHasher::new(e.size);
    for s in spans {
        let pt = open_span(src, c, s)?;
        hasher.update(&pt);
        sink(&pt)?;
    }
    // A file reached by a route has no git ID to compare (see [`follow`]).
    if hasher.finish()? != e.oid() && e.oid() != [0; 20] {
        return Err(Error::Hash(format!("{:?} does not match its git blob ID", e.name)));
    }
    Ok(())
}

/// Read a whole file or symlink target. See [`read_file_with`].
pub fn read_file(src: &mut Fetch, c: &Child) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(c.entry.size.min(64 << 20) as usize);
    read_file_with(src, c, &mut |b| {
        out.extend_from_slice(b);
        Ok(())
    })?;
    Ok(out)
}

/// Read bytes `start..end` of a file, checking the hash of each block read.
/// The git blob ID covers the whole file, so it is not checked here.
pub fn read_range(src: &mut Fetch, c: &Child, start: u64, end: u64) -> Result<Vec<u8>> {
    // The size is what the entry says, which may be no file's.
    let mut out = Vec::with_capacity(end.min(c.entry.size).saturating_sub(start).min(64 << 20) as usize);
    read_range_with(src, c, start, end, &mut |b| {
        out.extend_from_slice(b);
        Ok(())
    })?;
    Ok(out)
}

/// [`read_range`], a piece at a time.
pub fn read_range_with(src: &mut Fetch, c: &Child, start: u64, end: u64, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let end = end.min(c.entry.size);
    if start >= end {
        return Ok(());
    }
    for s in spans(src, c, start, end)? {
        sink(&read_span(src, c, &s, start, end)?)?;
    }
    Ok(())
}
