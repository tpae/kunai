//! Repository trees: tree blocks, chunked files, names, a key per path, and
//! verification of one path at a time.
//!
//! A version of a repository names a root tree block. Each directory is a
//! DAG-CBOR tree block whose `links` are its children's CIDs, in the clear
//! and real IPLD links, so an instance can store, count and collect blocks
//! without reading them. Everything that describes the children is sealed
//! under the directory's own key, from which the children's keys derive (see
//! [`NodeKey`]).
//!
//! Kinds of entry and the block their link names:
//! * `file`: one raw block with the whole file (at most one chunk).
//! * `chunked`: a piece-list block linking the raw blocks of its pieces, or a
//!   chunk-list block of before layout 4, linking fixed-size raw chunks.
//! * `dir`: a tree block.
//! * `symlink`: one raw block holding the link target.
//! * `gitlink`: a submodule, one raw block holding the commit ID it points at.
//!   Nothing below it is stored or fetched.
//! * `part`: one piece of a directory too large for one block (builders
//!   split such directories; see [`build_dir`]).

use crate::cids::{Cid, DAG_CBOR, RAW, cbor_cid, check, raw_cid, sha256};
use crate::crypto::{ad_file, ad_file_squeezed, ad_gitlink, ad_pieces, ad_symlink, ad_tree, ad_tree_squeezed, open_det, seal_det};
use crate::git::{self, BlobHasher, GitEntry, Oid};
use crate::keys::{NodeKey, Tag};
use crate::records::to_cbor;
use crate::squeeze::{squeeze, unsqueeze};
use crate::{Error, MAX_BLOCK, Result, SEAL_OVERHEAD};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use unicode_normalization::{IsNormalized, is_nfc_quick};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    File,
    Chunked,
    Dir,
    Symlink,
    Gitlink,
    Part,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::File => "file",
            Kind::Chunked => "chunked",
            Kind::Dir => "dir",
            Kind::Symlink => "symlink",
            Kind::Gitlink => "gitlink",
            Kind::Part => "part",
        }
    }
    /// A regular file, stored in one block or chunked.
    pub fn is_file(self) -> bool {
        matches!(self, Kind::File | Kind::Chunked)
    }
    /// The git mode of an entry of this kind, or `None` for a part.
    pub fn git_mode(self, exec: bool) -> Option<&'static str> {
        Some(match self {
            Kind::File | Kind::Chunked if exec => git::MODE_EXEC,
            Kind::File | Kind::Chunked => git::MODE_FILE,
            Kind::Dir => git::MODE_DIR,
            Kind::Symlink => git::MODE_SYMLINK,
            Kind::Gitlink => git::MODE_GITLINK,
            Kind::Part => return None,
        })
    }
}

/// One entry of a tree block.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub kind: Kind,
    /// Bytes of a file or symlink target; for a directory or part, the sum
    /// of the sizes beneath it; 0 for a gitlink.
    pub size: u64,
    /// The executable bit. Only files may set it.
    pub exec: bool,
    /// The git object ID of the child: blob, tree or commit. 20 zero bytes
    /// for a part, and for nothing else.
    #[serde(with = "serde_bytes")]
    pub git: Vec<u8>,
    /// The epoch of the child's key: 0 unless its path was re-keyed.
    pub epoch: u64,
    /// The git mode, only where an old tool wrote another than the one that
    /// follows from `kind` and `exec`: one of [`git::OLD_MODES`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
}

impl Entry {
    pub fn oid(&self) -> Oid {
        self.git.as_slice().try_into().unwrap_or([0; 20])
    }
    /// The mode git has for it, or `None` for a part.
    pub fn git_mode(&self) -> Option<&str> {
        self.mode.as_deref().or_else(|| self.kind.git_mode(self.exec))
    }
    /// With the mode git has: kept when it is an old tool's.
    pub fn set_mode(&mut self, mode: &str) {
        self.mode = (git::plain_mode(mode) != mode).then(|| mode.to_string());
    }
}

/// A tree block as stored.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct TreeBlock {
    pub links: Vec<Cid>,
    /// 8 bytes per link: each child's [`Tag`], zeros for a part. In the
    /// clear, so that a holder of one child's key can find it.
    #[serde(with = "serde_bytes")]
    pub tags: Vec<u8>,
    /// The DAG-CBOR list of entries, sealed under the directory's key.
    #[serde(with = "serde_bytes")]
    pub sealed: Vec<u8>,
}

/// A chunk-list block: the chunks of one large file, or (for files of more
/// than [`FANOUT`] chunks) lower chunk lists.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ChunkList {
    pub chunks: Vec<Cid>,
    /// Plaintext bytes beneath this list.
    pub size: u64,
}

/// A piece-list block: the pieces of one large file, or (for files of more
/// than [`FANOUT`] pieces) lower lists. Links are in the clear, so that an
/// instance can count and collect them; what they hold is sealed.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct PieceList {
    pub pieces: Vec<Cid>,
    /// [`Cuts`], sealed under the file's key.
    #[serde(with = "serde_bytes")]
    pub sealed: Vec<u8>,
}

/// How a file was cut.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Cut {
    /// Every [`CHUNK`] bytes.
    Fixed,
    /// Where the content and the file's key say (see [`crate::cut`]).
    Keyed,
}

#[derive(Serialize, Deserialize)]
struct Cuts {
    cut: Cut,
    /// The plaintext bytes under each link, 8 bytes each (big-endian), so
    /// that the length of the list says nothing of them.
    #[serde(with = "serde_bytes")]
    sizes: Vec<u8>,
}

/// One piece of a file: the block, and which of the file's bytes it holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub cid: Cid,
    pub at: u64,
    pub len: u64,
}

/// Most piece lists inside each other. Two hold more than a file can.
const MAX_LIST_DEPTH: usize = 4;

/// What a DAG-CBOR block of a pin's content links to, without a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Linking {
    Tree(TreeBlock),
    Chunks(ChunkList),
    Pieces(PieceList),
}

impl Linking {
    pub fn decode(bytes: &[u8]) -> Result<Linking> {
        decode_block(bytes)
            .map(Linking::Tree)
            .or_else(|_| decode_block(bytes).map(Linking::Chunks))
            .or_else(|_| decode_block(bytes).map(Linking::Pieces))
            .map_err(|_: Error| Error::Record("neither a tree block nor a list of a file's pieces".into()))
    }
    pub fn links(self) -> Vec<Cid> {
        match self {
            Linking::Tree(t) => t.links,
            Linking::Chunks(c) => c.chunks,
            Linking::Pieces(p) => p.pieces,
        }
    }
}

/// Plaintext bytes of one chunk: sealed, it is one whole block.
pub const CHUNK: usize = MAX_BLOCK - SEAL_OVERHEAD;
/// Most links in one chunk-list block.
pub const FANOUT: usize = 16384;
/// Longest name, in bytes.
pub const MAX_NAME: usize = 255;
/// Most directories inside each other, counted from the pin's root or from
/// what a link covers. Every reader walks them by recursion, on a stack that
/// a stranger's tree must not use up (D237).
pub const MAX_DEPTH: usize = 512;
/// Most indexes of parts inside each other. Every level a builder adds has at
/// most half the entries of the one below, so this is never reached.
const MAX_PART_DEPTH: usize = 16;

/// Decode a block's DAG-CBOR strictly: canonical, no unknown fields.
pub fn decode_block<T: Serialize + DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    if bytes.len() > MAX_BLOCK {
        return Err(Error::TooLarge("block".into()));
    }
    let v: T = serde_ipld_dagcbor::from_slice(bytes).map_err(|e| Error::Record(e.to_string()))?;
    if to_cbor(&v) != bytes {
        return Err(Error::Record("not canonical DAG-CBOR, or unknown fields".into()));
    }
    Ok(v)
}

/// Decode what was sealed in a block: like [`decode_block`], but that a key
/// which is not known is ignored unless a `crit` beside it names it.
fn decode_sealed<T: Serialize + DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    decode_block(bytes).or_else(|_| crate::records::from_sealed_any(bytes))
}

// ---------------------------------------------------------------- names

/// Name rules: one path segment of 1 to 255 bytes of UTF-8 in NFC, with no
/// `/` or NUL, and not `.`, `..` or `.git` (in any case).
pub fn check_name(name: &str) -> Result<()> {
    let bad = |why: &str| Err(Error::Invalid(format!("bad file name {name:?}: {why}")));
    if name.is_empty() {
        return bad("empty");
    }
    if name.len() > MAX_NAME {
        return bad("longer than 255 bytes");
    }
    if name.contains('/') || name.contains('\0') {
        return bad("contains / or NUL");
    }
    if name == "." || name == ".." || name.eq_ignore_ascii_case(".git") {
        return bad("reserved");
    }
    let nfc = match is_nfc_quick(name.chars()) {
        IsNormalized::Yes => true,
        _ => unicode_normalization::UnicodeNormalization::nfc(name).eq(name.chars()),
    };
    if !nfc {
        return bad("not in Unicode NFC");
    }
    Ok(())
}

/// Normalize a file name from a file system to NFC.
pub fn nfc(name: &str) -> String {
    unicode_normalization::UnicodeNormalization::nfc(name).collect()
}

/// The form two names are compared in for uniqueness: Unicode lowercase.
pub fn fold(name: &str) -> String {
    name.to_lowercase()
}

/// Entry order rule: strictly increasing by the bytes of the name, and no
/// two names equal ignoring case.
fn check_order<'a>(names: impl Iterator<Item = &'a str>) -> Result<()> {
    let mut prev: Option<&str> = None;
    let mut folded = std::collections::HashSet::new();
    for n in names {
        if prev.is_some_and(|p| p.as_bytes() >= n.as_bytes()) {
            return Err(Error::Invalid(format!("entries out of order or repeated at {n:?}")));
        }
        if !folded.insert(fold(n)) {
            return Err(Error::Invalid(format!("two names differ only in case: {n:?}")));
        }
        prev = Some(n);
    }
    Ok(())
}

// ---------------------------------------------------------------- sealing

/// The one form of a file's block under a key: compressed where the key says so
/// and it helps, else as it is.
fn leaf_block(key: &NodeKey, pt: &[u8]) -> Block {
    if key.squeezes()
        && let Some(z) = squeeze(pt)
    {
        let b = seal_det(&key.seal_key(), &ad_file_squeezed(&key.pin), &z);
        return (raw_cid(&b), b);
    }
    let b = seal_det(&key.seal_key(), &ad_file(&key.pin), pt);
    (raw_cid(&b), b)
}

fn link_block(key: &NodeKey, target: &[u8]) -> Block {
    let b = seal_det(&key.seal_key(), &ad_symlink(&key.pin), target);
    (raw_cid(&b), b)
}

/// The block of a submodule: the commit ID it points at, sealed.
fn gitlink_block(key: &NodeKey, commit: &[u8]) -> Block {
    let b = seal_det(&key.seal_key(), &ad_gitlink(&key.pin), commit);
    (raw_cid(&b), b)
}

/// The content block of a single-file pin: its text sealed as a file, under
/// the pin's root key.
pub fn seal_text(root: &NodeKey, text: &[u8]) -> Block {
    leaf_block(root, text)
}

/// Open a file or chunk block, or a symlink's (hash already checked).
fn open_leaf(kind: Kind, key: &NodeKey, bytes: &[u8]) -> Result<Vec<u8>> {
    let ad = match kind {
        Kind::Symlink => ad_symlink(&key.pin),
        Kind::Gitlink => ad_gitlink(&key.pin),
        _ => {
            if let Ok(z) = open_det(&key.seal_key(), &ad_file_squeezed(&key.pin), bytes, "file block") {
                return unsqueeze(&z);
            }
            ad_file(&key.pin)
        }
    };
    open_det(&key.seal_key(), &ad, bytes, "file block")
}

/// Open the content block of a single-file pin.
pub fn open_text(root: &NodeKey, bytes: &[u8]) -> Result<Vec<u8>> {
    open_leaf(Kind::File, root, bytes)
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

fn child(name: &str, kind: Kind, size: u64, exec: bool, git: Oid, key: &NodeKey, cid: Cid) -> Child {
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

#[allow(clippy::too_many_arguments)]
fn over_pieces(name: &str, leaves: &[Cid], size: u64, exec: bool, git: Oid, key: &NodeKey, chunk: usize, fanout: usize, out: &mut Vec<Block>) -> Child {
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

fn check_target(t: &[u8], max: usize) -> Result<()> {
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
fn encode_node(children: &[Child], key: &NodeKey) -> (Vec<u8>, usize) {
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
fn cbor_head(n: usize) -> usize {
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

fn is_boundary(name: &str) -> bool {
    let h = sha256(name.as_bytes());
    h[0] == 0 && h[1] < 64
}

fn split(children: Vec<Child>, key: &NodeKey, out: &mut Vec<Block>) -> Vec<Child> {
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
struct DirDraft {
    files: Vec<Child>,
    dirs: std::collections::BTreeMap<String, DirDraft>,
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

/// The key of a path below `root` when nothing on it was re-keyed: that of
/// every path of a new pin. For a path in an existing version see
/// [`PathKeys`].
pub fn path_key(root: &NodeKey, path: &str) -> Result<NodeKey> {
    Ok(segments(path)?.iter().fold(root.clone(), |k, s| k.child(s, 0)))
}

/// The epochs that paths which do not exist start at, where that is not 0:
/// paths that were re-keyed and may be deleted and made again (SPEC.md,
/// "Re-keying a path").
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Floors(pub std::collections::BTreeMap<String, u64>);

impl Floors {
    pub fn at(&self, path: &str) -> u64 {
        self.0.get(path).copied().unwrap_or(0)
    }
}

/// `dir/name`, or `name` in the root.
pub fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.into() } else { format!("{dir}/{name}") }
}

/// Keys of paths in an existing version, for building what goes there next:
/// each part of a path keeps the epoch its entry has; what does not exist
/// yet starts at 0, or where [`Floors`] say. Directories are read once.
pub struct PathKeys {
    root: (Cid, NodeKey),
    floors: Floors,
    dirs: std::collections::HashMap<String, Option<Node>>,
}

impl PathKeys {
    pub fn new(root: &Child) -> Self {
        PathKeys { root: (root.cid, root.key.clone()), floors: Floors::default(), dirs: Default::default() }
    }

    /// With the epochs that paths which do not exist start at.
    pub fn starting_at(mut self, floors: Floors) -> Self {
        self.floors = floors;
        self
    }

    pub fn key(&mut self, src: &mut Fetch, path: &str) -> Result<NodeKey> {
        let segs = segments(path)?;
        let (mut at, mut key) = (String::new(), self.root.1.clone());
        if !self.dirs.contains_key("") {
            let n = load_node(src, &self.root.0, &key)?;
            self.dirs.insert(String::new(), Some(n));
        }
        for (i, s) in segs.iter().enumerate() {
            let c = match &self.dirs[&at] {
                Some(n) => lookup(src, n, s)?,
                None => None,
            };
            let next = join(&at, s);
            key = key.child(s, c.as_ref().map_or(self.floors.at(&next), |c| c.entry.epoch));
            if i + 1 < segs.len() {
                at = next;
                if !self.dirs.contains_key(&at) {
                    let n = match c {
                        Some(c) if c.entry.kind == Kind::Dir => Some(load_node(src, &c.cid, &c.key)?),
                        _ => None,
                    };
                    self.dirs.insert(at.clone(), n);
                }
            }
        }
        Ok(key)
    }
}

// ---------------------------------------------------------------- reading

/// Whether a file is shown and served as text: a single-block file (at
/// most one chunk) or a symlink target, whose bytes are UTF-8 without NUL. Everything else is
/// binary: served as `application/octet-stream`, as an attachment. The
/// rule needs only the file's one block, so a byte range of a large file
/// never has to read the whole file to pick its content type.
pub fn is_text(kind: Kind, bytes: &[u8]) -> bool {
    matches!(kind, Kind::File | Kind::Symlink) && !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok()
}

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

fn check_depth(key: &NodeKey) -> Result<()> {
    if key.depth() > MAX_DEPTH {
        return Err(Error::Invalid(format!("more than {MAX_DEPTH} directories inside each other")));
    }
    Ok(())
}

fn check_part_depth(depth: usize) -> Result<()> {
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

fn check_entry(e: &Entry, link: &Cid, parts: bool) -> Result<()> {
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

fn flatten(src: &mut Fetch, node: &Node, depth: usize, out: &mut Vec<Child>) -> Result<()> {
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

fn check_part(p: &Child, sub: &Node) -> Result<()> {
    if sub.children.first().map(|c| c.entry.name.as_str()) != Some(p.entry.name.as_str()) {
        return Err(Error::Record(format!("part {:?} is not named by its first entry", p.entry.name)));
    }
    Ok(())
}

/// Find one name in a directory, opening only the parts on the way.
pub fn lookup(src: &mut Fetch, node: &Node, name: &str) -> Result<Option<Child>> {
    lookup_at(src, node, name, 0)
}

fn lookup_at(src: &mut Fetch, node: &Node, name: &str, depth: usize) -> Result<Option<Child>> {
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
/// key but the node's own (SPEC.md, "Verifying with one path's key").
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
fn find_tag(src: &mut Fetch, dir: &Cid, tag: &Tag, depth: usize, seen: &mut std::collections::HashSet<Cid>) -> Result<Option<Cid>> {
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

fn open_pieces(list: &PieceList, key: &NodeKey) -> Result<(Cut, Vec<u64>)> {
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

fn spans_cut(src: &mut Fetch, c: &Child, start: u64, end: u64) -> Result<(Cut, Vec<Span>)> {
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
#[allow(clippy::too_many_arguments)]
fn piece_spans(src: &mut Fetch, key: &NodeKey, cid: &Cid, bytes: &[u8], held: (u64, u64), want: (u64, u64), depth: usize, out: &mut Vec<Span>) -> Result<Cut> {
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
fn open_span(src: &mut Fetch, c: &Child, s: &Span) -> Result<Vec<u8>> {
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

fn read_spans(src: &mut Fetch, c: &Child, spans: &[Span], sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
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

// ---------------------------------------------------------------- sealing again

/// What [`reseal`] reads from and writes to.
pub trait Resealing {
    fn block(&mut self, cid: &Cid) -> Result<Vec<u8>>;
    fn put(&mut self, b: Block) -> Result<()>;
    /// Seal one piece of a file, or a symlink's target, again: `cid` of
    /// `old`, under `key`. Returns the new piece's CID.
    fn leaf(&mut self, old: &Child, key: &NodeKey, cid: &Cid) -> Result<Cid> {
        let bytes = self.block(cid)?;
        let b = reseal_leaf(old.entry.kind, &old.key, key, cid, &bytes)?;
        let cid = b.0;
        self.put(b)?;
        Ok(cid)
    }
}

/// [`Resealing`] with a source and a sink.
pub struct Through<'a, 'b> {
    pub src: &'a mut Fetch<'b>,
    pub sink: &'a mut dyn FnMut(Block) -> Result<()>,
}

impl Resealing for Through<'_, '_> {
    fn block(&mut self, cid: &Cid) -> Result<Vec<u8>> {
        (self.src)(cid)
    }
    fn put(&mut self, b: Block) -> Result<()> {
        (self.sink)(b)
    }
}

/// Open a piece sealed under `old` and seal it under `new`.
pub fn reseal_leaf(kind: Kind, old: &NodeKey, new: &NodeKey, cid: &Cid, bytes: &[u8]) -> Result<Block> {
    check(cid, bytes)?;
    let pt = open_leaf(kind, old, bytes)?;
    Ok(match kind {
        Kind::Symlink => link_block(new, &pt),
        Kind::Gitlink => gitlink_block(new, &pt),
        _ => leaf_block(new, &pt),
    })
}

/// Everything that `old` holds, sealed again under `key`: one chunk is in
/// memory at a time. Entries below keep their names and git IDs. Their keys
/// change with the key above, so their epochs start again from 0: then a
/// path has one key on every branch (SPEC.md, "Re-keying with several
/// branches").
pub fn reseal(io: &mut dyn Resealing, old: &Child, key: &NodeKey) -> Result<Child> {
    let e = &old.entry;
    let cid = match e.kind {
        Kind::File | Kind::Symlink => io.leaf(old, key, &old.cid)?,
        // The identity CID that was reserved for it before holds no block.
        Kind::Gitlink if crate::cids::is_identity(&old.cid) => old.cid,
        Kind::Gitlink => io.leaf(old, key, &old.cid)?,
        Kind::Chunked => {
            let (cut, spans) = spans_cut(&mut |c| io.block(c), old, 0, e.size)?;
            let pieces = spans.iter().map(|s| Ok((io.leaf(old, key, &s.cid)?, s.len))).collect::<Result<Vec<_>>>()?;
            let mut lists = vec![];
            let top = piece_lists(&pieces, cut, key, FANOUT, &mut lists);
            lists.into_iter().try_for_each(|b| io.put(b))?;
            top
        }
        Kind::Dir => {
            let kids = {
                let mut src = |c: &Cid| io.block(c);
                let node = load_node(&mut src, &old.cid, &old.key)?;
                list_dir(&mut src, &node)?
            };
            let kids = kids.iter().map(|c| reseal(io, c, &key.child(&c.entry.name, 0))).collect::<Result<Vec<_>>>()?;
            let (d, blocks) = build_dir(&e.name, kids, key)?;
            blocks.into_iter().try_for_each(|b| io.put(b))?;
            d.cid
        }
        Kind::Part => return Err(Error::Record("a part inside a directory listing".into())),
    };
    Ok(Child { entry: Entry { epoch: key.epoch, ..e.clone() }, cid, key: key.clone() })
}

// ---------------------------------------------------------------- updating

/// A change to a repository: put a finished child at a path (replacing
/// whatever was there), or delete the path.
#[derive(Clone, Debug)]
pub enum Change {
    Put(String, Child),
    Delete(String),
    /// Give the directory at a path this git mode.
    Mode(String, String),
}

/// A new root from an old one and a list of changes. Only the directories
/// on changed paths are fetched, rebuilt and returned as new blocks; every
/// other subtree is reused by CID, entry and git ID, unread. A directory
/// left empty is removed, as git does. Every path keeps its epoch, and a new
/// child must have been built with the key [`PathKeys`] gives for its path.
pub fn apply(src: &mut Fetch, root: &Child, changes: Vec<Change>) -> Result<(Child, Vec<Block>)> {
    apply_with(src, root, &Floors::default(), changes)
}

/// [`apply`], with the epochs that paths which do not exist start at.
pub fn apply_with(src: &mut Fetch, root: &Child, floors: &Floors, changes: Vec<Change>) -> Result<(Child, Vec<Block>)> {
    let mut tree = Edit::default();
    for ch in changes {
        let (path, put) = match ch {
            Change::Put(p, c) => (p, Some(c)),
            Change::Delete(p) => (p, None),
            Change::Mode(p, m) => {
                segments(&p)?.iter().fold(&mut tree, |at, d| at.sub.entry((*d).to_string()).or_default()).mode = Some(m);
                continue;
            }
        };
        let segs = segments(&path)?;
        let (last, dirs) = segs.split_last().ok_or_else(|| Error::Invalid("cannot replace the root".into()))?;
        let mut at = &mut tree;
        for d in dirs {
            at = at.sub.entry((*d).to_string()).or_default();
        }
        at.leaf.insert((*last).to_string(), put);
    }
    let mut blocks = Vec::new();
    let root = match rebuild(src, Some(root), "", "", &root.key, floors, &tree, &mut blocks)? {
        Some(r) => r,
        None => {
            let (r, b) = build_dir("", vec![], &root.key)?;
            blocks.extend(b);
            r
        }
    };
    Ok((root, blocks))
}

#[derive(Default)]
struct Edit {
    leaf: std::collections::BTreeMap<String, Option<Child>>,
    sub: std::collections::BTreeMap<String, Edit>,
    /// The mode of the directory itself.
    mode: Option<String>,
}

#[allow(clippy::too_many_arguments)]
fn rebuild(
    src: &mut Fetch,
    old: Option<&Child>,
    path: &str,
    name: &str,
    key: &NodeKey,
    floors: &Floors,
    edit: &Edit,
    out: &mut Vec<Block>,
) -> Result<Option<Child>> {
    if edit.leaf.is_empty() && edit.sub.is_empty() {
        return Ok(old.cloned());
    }
    let mut kids: std::collections::BTreeMap<String, Child> = match old {
        Some(o) if o.entry.kind == Kind::Dir => {
            let node = load_node(src, &o.cid, &o.key)?;
            let all = if node.is_index() { list_dir(src, &node)? } else { node.children };
            all.into_iter().map(|c| (c.entry.name.clone(), c)).collect()
        }
        _ => Default::default(),
    };
    let epoch = |kids: &std::collections::BTreeMap<String, Child>, n: &str| kids.get(n).map_or_else(|| floors.at(&join(path, n)), |c| c.entry.epoch);
    for (n, put) in &edit.leaf {
        match put {
            Some(c) => {
                if c.entry.name != *n || c.key != key.child(n, epoch(&kids, n)) {
                    return Err(Error::Invalid(format!("{n:?} was sealed for another path")));
                }
                kids.insert(n.clone(), c.clone());
            }
            None => {
                kids.remove(n);
            }
        }
    }
    for (n, sub) in &edit.sub {
        let prev = kids.get(n).cloned();
        let k = key.child(n, epoch(&kids, n));
        match rebuild(src, prev.as_ref(), &join(path, n), n, &k, floors, sub, out)? {
            Some(mut c) => {
                c.entry.mode = prev.filter(|p| p.entry.kind == Kind::Dir).and_then(|p| p.entry.mode);
                if let Some(m) = &sub.mode {
                    c.entry.set_mode(m);
                }
                kids.insert(n.clone(), c)
            }
            None => kids.remove(n),
        };
    }
    if kids.is_empty() && !name.is_empty() {
        return Ok(None);
    }
    let (c, b) = build_dir(name, kids.into_values().collect(), key)?;
    out.extend(b);
    Ok(Some(c))
}
