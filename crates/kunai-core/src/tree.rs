//! Repository trees: tree blocks, chunked files, names, sealing for private
//! pins, and verification of one path at a time.
//!
//! A version of a repository names a root tree block. Each directory is a
//! DAG-CBOR tree block whose `links` are its children's CIDs, always in the
//! clear and real IPLD links, and whose `entries` describe those children in
//! the same order. A private pin seals the entries (and every file, chunk
//! and symlink block) under the content key of an epoch; the links stay in
//! the clear so an instance can store, count and garbage-collect blocks
//! without reading them.
//!
//! Kinds of entry and the block their link names:
//! * `file`: one raw block with the whole file (at most one chunk).
//! * `chunked`: a chunk-list block linking fixed-size raw chunks.
//! * `dir`: a tree block.
//! * `symlink`: one raw block holding the link target.
//! * `gitlink`: reserved for submodules. Verifiers accept and ignore it,
//!   instances refuse it. Its link is not followed.
//! * `part`: one piece of a directory too large for one block (builders
//!   split such directories; see [`build_dir`]).

use crate::cids::{Cid, DAG_CBOR, RAW, cbor_cid, check, raw_cid, sha256};
use crate::crypto::{ad_file, ad_tree, open, seal_det};
use crate::git::{self, BlobHasher, GitEntry, Oid};
use crate::records::to_cbor;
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
    /// for a part.
    #[serde(with = "serde_bytes")]
    pub git: Vec<u8>,
    /// Private pins: the key epoch the child's blocks are sealed under.
    /// Null for public pins.
    pub epoch: Option<u64>,
}

impl Entry {
    pub fn oid(&self) -> Oid {
        self.git.as_slice().try_into().unwrap_or([0; 20])
    }
}

/// A tree block as stored.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct TreeBlock {
    pub links: Vec<Cid>,
    /// The entries, for a public pin. Null for a private pin.
    pub entries: Option<Vec<Entry>>,
    /// The DAG-CBOR list of entries sealed under the content key, for a
    /// private pin. Null for a public pin.
    #[serde(with = "serde_bytes")]
    pub sealed: Option<Vec<u8>>,
}

/// A chunk-list block: the chunks of one large file, or (for files of more
/// than [`FANOUT`] chunks) lower chunk lists. Its size and git ID are in the
/// entry that links to it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ChunkList {
    pub chunks: Vec<Cid>,
}

/// Chunk size of a public pin: one whole block.
pub const PUBLIC_CHUNK: usize = MAX_BLOCK;
/// Chunk size of a private pin: a sealed chunk is one whole block.
pub const PRIVATE_CHUNK: usize = MAX_BLOCK - SEAL_OVERHEAD;
/// Most links in one chunk-list block.
pub const FANOUT: usize = 16384;
/// Longest name, in bytes.
pub const MAX_NAME: usize = 255;

pub fn chunk_size(private: bool) -> usize {
    if private { PRIVATE_CHUNK } else { PUBLIC_CHUNK }
}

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

// ---------------------------------------------------------------- access

/// How blocks are opened: in the clear, or with the content keys of a
/// private pin (by epoch).
#[derive(Clone, Copy)]
pub enum Access<'a> {
    Public,
    Private { pin: [u8; 32], keys: &'a (dyn Fn(u64) -> Result<[u8; 32]> + Sync) },
}

impl Access<'_> {
    pub fn is_private(&self) -> bool {
        matches!(self, Access::Private { .. })
    }
    fn epoch_rule(&self, epoch: Option<u64>) -> Result<()> {
        if self.is_private() != epoch.is_some() {
            return Err(Error::Record("an entry has an epoch exactly when the pin is private".into()));
        }
        Ok(())
    }
    /// Open a file, chunk or symlink block (hash already checked).
    fn open_leaf(&self, epoch: Option<u64>, bytes: Vec<u8>) -> Result<Vec<u8>> {
        match (self, epoch) {
            (Access::Public, _) => Ok(bytes),
            (Access::Private { pin, keys }, Some(e)) => open(&keys(e)?, &ad_file(pin, e), &bytes, "file block"),
            _ => Err(Error::Record("missing epoch".into())),
        }
    }
}

/// The key and epoch new blocks of a private pin are sealed under.
#[derive(Clone)]
pub struct Sealing {
    pub pin: [u8; 32],
    pub epoch: u64,
    pub key: [u8; 32],
}

fn leaf_block(seal: Option<&Sealing>, pt: &[u8]) -> (Cid, Vec<u8>) {
    let b = match seal {
        None => pt.to_vec(),
        Some(s) => seal_det(&s.key, &ad_file(&s.pin, s.epoch), pt),
    };
    (raw_cid(&b), b)
}

// ---------------------------------------------------------------- building

/// A block to store: its CID and bytes.
pub type Block = (Cid, Vec<u8>);

/// A finished child: its entry (with name) and the CID its link names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Child {
    pub entry: Entry,
    pub cid: Cid,
}

fn child(name: &str, kind: Kind, size: u64, exec: bool, git: Oid, seal: Option<&Sealing>, cid: Cid) -> Child {
    Child { entry: Entry { name: name.into(), kind, size, exec, git: git.to_vec(), epoch: seal.map(|s| s.epoch) }, cid }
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

fn chunk_lists(leaves: &[Cid], fanout: usize, out: &mut Vec<Block>) -> Cid {
    let chunks = match chunk_span(leaves.len(), fanout) {
        None => leaves.to_vec(),
        Some(span) => leaves.chunks(span).map(|c| chunk_lists(c, fanout, out)).collect(),
    };
    let b = to_cbor(&ChunkList { chunks });
    let cid = cbor_cid(&b);
    out.push((cid, b));
    cid
}

/// A file, with chunk size and fanout as parameters (for tests and test
/// vectors; [`build_file`] uses the fixed values).
pub fn build_file_with(name: &str, data: &[u8], exec: bool, seal: Option<&Sealing>, chunk: usize, fanout: usize) -> (Child, Vec<Block>) {
    let git = git::blob_id(data);
    if data.len() <= chunk {
        let (cid, b) = leaf_block(seal, data);
        return (child(name, Kind::File, data.len() as u64, exec, git, seal, cid), vec![(cid, b)]);
    }
    let mut blocks: Vec<Block> = data.chunks(chunk).map(|c| leaf_block(seal, c)).collect();
    let leaves: Vec<Cid> = blocks.iter().map(|b| b.0).collect();
    let top = chunk_lists(&leaves, fanout, &mut blocks);
    (child(name, Kind::Chunked, data.len() as u64, exec, git, seal, top), blocks)
}

/// A regular file: one block, or chunks of [`chunk_size`] bytes under
/// chunk lists of at most [`FANOUT`] links.
pub fn build_file(name: &str, data: &[u8], exec: bool, seal: Option<&Sealing>) -> Result<(Child, Vec<Block>)> {
    check_name(name)?;
    Ok(build_file_with(name, data, exec, seal, chunk_size(seal.is_some()), FANOUT))
}

/// A symbolic link. The target is 1 byte to one chunk, with no NUL.
pub fn build_symlink(name: &str, target: &[u8], seal: Option<&Sealing>) -> Result<(Child, Vec<Block>)> {
    check_name(name)?;
    check_target(target, chunk_size(seal.is_some()))?;
    let (cid, b) = leaf_block(seal, target);
    Ok((child(name, Kind::Symlink, target.len() as u64, false, git::blob_id(target), seal, cid), vec![(cid, b)]))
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
        let mode = c.entry.kind.git_mode(c.entry.exec).ok_or_else(|| Error::Record("a part inside a directory listing".into()))?;
        ge.push(GitEntry { mode, name: c.entry.name.as_bytes(), id: c.entry.oid() });
        size = size.saturating_add(c.entry.size);
    }
    Ok((git::tree_id(&ge), size))
}

fn encode_node(children: &[Child], seal: Option<&Sealing>) -> Vec<u8> {
    let links = children.iter().map(|c| c.cid).collect();
    let entries: Vec<Entry> = children.iter().map(|c| c.entry.clone()).collect();
    let block = match seal {
        None => TreeBlock { links, entries: Some(entries), sealed: None },
        Some(s) => TreeBlock { links, entries: None, sealed: Some(seal_det(&s.key, &ad_tree(&s.pin, s.epoch), &to_cbor(&entries))) },
    };
    to_cbor(&block)
}

/// Builder convention for splitting a large directory: close a part after
/// an entry whose name's SHA-256 starts with a zero byte and a byte below
/// 64 (one name in 1024 on average), or before an entry that would take
/// the part's entries and links over [`PART_TARGET`] bytes. Content-defined
/// boundaries keep most parts unchanged when a few names change.
pub const PART_TARGET: usize = 768 * 1024;

fn is_boundary(name: &str) -> bool {
    let h = sha256(name.as_bytes());
    h[0] == 0 && h[1] < 64
}

fn split(children: Vec<Child>, seal: Option<&Sealing>, out: &mut Vec<Block>) -> Vec<Child> {
    let mut parts = Vec::new();
    let mut cur: Vec<Child> = Vec::new();
    let mut cur_size = 0usize;
    let mut close = |cur: &mut Vec<Child>, parts: &mut Vec<Child>| {
        let b = encode_node(cur, seal);
        let cid = cbor_cid(&b);
        out.push((cid, b));
        let size = cur.iter().map(|c| c.entry.size).fold(0u64, u64::saturating_add);
        parts.push(child(&cur[0].entry.name, Kind::Part, size, false, [0; 20], seal, cid));
        cur.clear();
    };
    for c in children {
        let cost = to_cbor(&c.entry).len() + to_cbor(&c.cid).len();
        if !cur.is_empty() && cur_size + cost > PART_TARGET {
            close(&mut cur, &mut parts);
            cur_size = 0;
        }
        let boundary = is_boundary(&c.entry.name);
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
pub fn build_dir(name: &str, mut children: Vec<Child>, seal: Option<&Sealing>) -> Result<(Child, Vec<Block>)> {
    if !name.is_empty() {
        check_name(name)?;
    }
    for c in &children {
        check_name(&c.entry.name)?;
        if c.entry.kind == Kind::Part {
            return Err(Error::Invalid("parts are made by build_dir".into()));
        }
        if c.entry.epoch.is_some() != seal.is_some() {
            return Err(Error::Invalid("child epochs must match the pin's privacy".into()));
        }
    }
    children.sort_by(|a, b| a.entry.name.as_bytes().cmp(b.entry.name.as_bytes()));
    check_order(children.iter().map(|c| c.entry.name.as_str()))?;
    let (oid, size) = dir_summary(&children)?;
    let mut blocks = Vec::new();
    let mut level = children;
    loop {
        let b = encode_node(&level, seal);
        if b.len() <= MAX_BLOCK {
            let cid = cbor_cid(&b);
            blocks.push((cid, b));
            return Ok((child(name, Kind::Dir, size, false, oid, seal, cid), blocks));
        }
        level = split(level, seal, &mut blocks);
    }
}

#[derive(Default)]
struct DirDraft {
    files: Vec<Child>,
    dirs: std::collections::BTreeMap<String, DirDraft>,
}

/// The directories of a whole version, from its built files by path
/// (`a/b/c.txt`). New blocks go to `sink`; the root's entry is returned.
/// The CLI and the browser both build a version with this, so the same
/// files give the same root.
pub fn build_root(files: Vec<(String, Child)>, seal: Option<&Sealing>, sink: &mut dyn FnMut(Block)) -> Result<Child> {
    fn dir(name: &str, d: DirDraft, seal: Option<&Sealing>, sink: &mut dyn FnMut(Block)) -> Result<Child> {
        let mut children = d.files;
        for (n, sub) in d.dirs {
            children.push(dir(&n, sub, seal, sink)?);
        }
        let (c, blocks) = build_dir(name, children, seal)?;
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
    dir("", root, seal, sink)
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

/// An opened tree block: its links and (decrypted) entries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub cid: Cid,
    pub children: Vec<Child>,
}

impl Node {
    /// Whether this block is an index of parts.
    pub fn is_index(&self) -> bool {
        self.children.first().is_some_and(|c| c.entry.kind == Kind::Part)
    }
}

/// Check one tree block: hash, canonical encoding, sealing, and the
/// entry rules. `epoch` is the epoch the block is sealed under (null for
/// public pins).
pub fn open_node(access: &Access, cid: &Cid, bytes: &[u8], epoch: Option<u64>) -> Result<Node> {
    check(cid, bytes)?;
    if cid.codec() != DAG_CBOR {
        return Err(Error::Record("a tree block must be dag-cbor".into()));
    }
    access.epoch_rule(epoch)?;
    let block: TreeBlock = decode_block(bytes)?;
    let entries: Vec<Entry> = match (access, &block.entries, &block.sealed, epoch) {
        (Access::Public, Some(e), None, _) => e.clone(),
        (Access::Private { pin, keys }, None, Some(s), Some(ep)) => {
            decode_block(&open(&keys(ep)?, &ad_tree(pin, ep), s, "tree block")?)?
        }
        _ => return Err(Error::Record("a tree block has entries if public and sealed entries if private".into())),
    };
    if entries.len() != block.links.len() {
        return Err(Error::Record("a tree block has one entry per link".into()));
    }
    let parts = entries.first().is_some_and(|e| e.kind == Kind::Part);
    for (e, l) in entries.iter().zip(&block.links) {
        check_entry(access, e, l, parts)?;
    }
    check_order(entries.iter().map(|e| e.name.as_str()))?;
    Ok(Node { cid: *cid, children: entries.into_iter().zip(block.links).map(|(entry, cid)| Child { entry, cid }).collect() })
}

fn check_entry(access: &Access, e: &Entry, link: &Cid, parts: bool) -> Result<()> {
    check_name(&e.name)?;
    access.epoch_rule(e.epoch)?;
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
    let codec_ok = match e.kind {
        Kind::File | Kind::Symlink => link.codec() == RAW,
        Kind::Chunked | Kind::Dir | Kind::Part => link.codec() == DAG_CBOR,
        Kind::Gitlink => true,
    };
    if !codec_ok {
        return bad("link codec does not match the kind");
    }
    match e.kind {
        Kind::Part if e.git != [0; 20] => bad("a part has a zero git ID"),
        Kind::Gitlink if e.size != 0 => bad("a gitlink has size 0"),
        Kind::Symlink if e.size == 0 => bad("a symlink target is not empty"),
        _ => Ok(()),
    }
}

/// Fetch and open a tree block.
pub fn load_node(access: &Access, src: &mut Fetch, cid: &Cid, epoch: Option<u64>) -> Result<Node> {
    let bytes = src(cid)?;
    open_node(access, cid, &bytes, epoch)
}

/// All children of a directory, following its parts. Checks that parts are
/// named by their first entry, add up, and that names are in order and
/// unique (ignoring case) across the whole directory.
pub fn list_dir(access: &Access, src: &mut Fetch, node: &Node) -> Result<Vec<Child>> {
    let mut out = Vec::new();
    flatten(access, src, node, &mut out)?;
    check_order(out.iter().map(|c| c.entry.name.as_str()))?;
    Ok(out)
}

fn flatten(access: &Access, src: &mut Fetch, node: &Node, out: &mut Vec<Child>) -> Result<()> {
    if !node.is_index() {
        out.extend(node.children.iter().cloned());
        return Ok(());
    }
    for p in &node.children {
        let sub = load_node(access, src, &p.cid, p.entry.epoch)?;
        check_part(p, &sub)?;
        let start = out.len();
        flatten(access, src, &sub, out)?;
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
pub fn lookup(access: &Access, src: &mut Fetch, node: &Node, name: &str) -> Result<Option<Child>> {
    if node.is_index() {
        let i = node.children.partition_point(|c| c.entry.name.as_bytes() <= name.as_bytes());
        if i == 0 {
            return Ok(None);
        }
        let p = &node.children[i - 1];
        let sub = load_node(access, src, &p.cid, p.entry.epoch)?;
        check_part(p, &sub)?;
        return lookup(access, src, &sub, name);
    }
    Ok(node.children.binary_search_by(|c| c.entry.name.as_bytes().cmp(name.as_bytes())).ok().map(|i| node.children[i].clone()))
}

/// The git tree ID and size of a directory, reading its parts if any.
pub fn node_summary(access: &Access, src: &mut Fetch, node: &Node) -> Result<(Oid, u64)> {
    if node.is_index() {
        dir_summary(&list_dir(access, src, node)?)
    } else {
        dir_summary(&node.children)
    }
}

/// Split a path into names. `""` and `"/"` are the root.
pub fn segments(path: &str) -> Result<Vec<&str>> {
    let p = path.trim_matches('/');
    if p.is_empty() {
        return Ok(vec![]);
    }
    let segs: Vec<&str> = p.split('/').collect();
    for s in &segs {
        check_name(s).map_err(|_| Error::Invalid(format!("bad path {path:?}")))?;
    }
    Ok(segs)
}

/// A verified path.
#[derive(Clone, Debug)]
pub struct Resolved {
    /// The root tree's git ID, for checking the version's commit.
    pub root_oid: Oid,
    /// The entry the path names, or `None` for the root.
    pub child: Option<Child>,
    /// The directory node, when the path names a directory (or the root).
    pub dir: Option<Node>,
}

/// Verify one path from a root tree, fetching only the blocks on the path
/// (and the parts of directories on it). Each directory's git ID and size
/// are checked against the entry that names it. A file's own bytes are
/// checked when read, by [`read_file`].
pub fn resolve(access: &Access, src: &mut Fetch, root: &Cid, root_epoch: Option<u64>, path: &str) -> Result<Resolved> {
    let segs = segments(path)?;
    let mut node = load_node(access, src, root, root_epoch)?;
    let (root_oid, _) = node_summary(access, src, &node)?;
    let mut current: Option<Child> = None;
    for (i, seg) in segs.iter().enumerate() {
        let c = lookup(access, src, &node, seg)?.ok_or_else(|| Error::Invalid(format!("no such path: {path}")))?;
        let last = i + 1 == segs.len();
        if c.entry.kind == Kind::Dir {
            node = load_node(access, src, &c.cid, c.entry.epoch)?;
            let (oid, size) = node_summary(access, src, &node)?;
            if oid != c.entry.oid() || size != c.entry.size {
                return Err(Error::Hash(format!("directory {seg:?} does not match its entry's git ID or size")));
            }
        } else if !last {
            return Err(Error::Invalid(format!("no such path: {path} ({seg} is not a directory)")));
        }
        current = Some(c);
    }
    let is_dir = current.as_ref().is_none_or(|c| c.entry.kind == Kind::Dir);
    Ok(Resolved { root_oid, child: current, dir: is_dir.then_some(node) })
}

/// The leaf CIDs `from..to` of a chunked file with `n` leaves, opening
/// only the chunk lists that hold them.
pub fn chunk_leaves(src: &mut Fetch, list: &Cid, n: usize, from: usize, to: usize, fanout: usize) -> Result<Vec<Cid>> {
    let bytes = src(list)?;
    check(list, &bytes)?;
    if list.codec() != DAG_CBOR {
        return Err(Error::Record("a chunk list must be dag-cbor".into()));
    }
    let cl: ChunkList = decode_block(&bytes)?;
    match chunk_span(n, fanout) {
        None => {
            if cl.chunks.len() != n || cl.chunks.iter().any(|c| c.codec() != RAW) {
                return Err(Error::Record("chunk list does not match the file size".into()));
            }
            Ok(cl.chunks[from..to].to_vec())
        }
        Some(span) => {
            if cl.chunks.len() != n.div_ceil(span) || cl.chunks.iter().any(|c| c.codec() != DAG_CBOR) {
                return Err(Error::Record("chunk list does not match the file size".into()));
            }
            let mut out = Vec::new();
            for (i, c) in cl.chunks.iter().enumerate() {
                let (lo, hi) = (i * span, ((i + 1) * span).min(n));
                if hi <= from || lo >= to {
                    continue;
                }
                out.extend(chunk_leaves(src, c, hi - lo, from.max(lo) - lo, to.min(hi) - lo, fanout)?);
            }
            Ok(out)
        }
    }
}

/// Read a file or symlink target, checking every block, the size and the
/// git blob ID. The bytes go to `sink` one chunk at a time.
pub fn read_file_with(access: &Access, src: &mut Fetch, c: &Child, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
    read_file_param(access, src, c, chunk_size(access.is_private()), FANOUT, sink)
}

pub fn read_file_param(access: &Access, src: &mut Fetch, c: &Child, chunk: usize, fanout: usize, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let e = &c.entry;
    access.epoch_rule(e.epoch)?;
    let size = usize::try_from(e.size).map_err(|_| Error::TooLarge("file".into()))?;
    let mut hasher = BlobHasher::new(e.size);
    let leaves = match e.kind {
        Kind::File | Kind::Symlink if size <= chunk => vec![c.cid],
        Kind::Chunked if size > chunk => {
            let n = size.div_ceil(chunk);
            chunk_leaves(src, &c.cid, n, 0, n, fanout)?
        }
        Kind::File | Kind::Symlink | Kind::Chunked => {
            return Err(Error::Record(format!("entry {:?}: kind does not match its size", e.name)));
        }
        _ => return Err(Error::Invalid(format!("{:?} is not a file", e.name))),
    };
    let n = leaves.len();
    for (i, leaf) in leaves.iter().enumerate() {
        let bytes = src(leaf)?;
        check(leaf, &bytes)?;
        let pt = access.open_leaf(e.epoch, bytes)?;
        let want = if i + 1 < n { chunk } else { size - (n - 1) * chunk };
        if pt.len() != want {
            return Err(Error::Record(format!("entry {:?}: a block has the wrong size", e.name)));
        }
        hasher.update(&pt);
        sink(&pt)?;
    }
    if hasher.finish()? != e.oid() {
        return Err(Error::Hash(format!("{:?} does not match its git blob ID", e.name)));
    }
    Ok(())
}

/// Read a whole file or symlink target. See [`read_file_with`].
pub fn read_file(access: &Access, src: &mut Fetch, c: &Child) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(c.entry.size.min(64 << 20) as usize);
    read_file_with(access, src, c, &mut |b| {
        out.extend_from_slice(b);
        Ok(())
    })?;
    Ok(out)
}

/// Read bytes `start..end` of a file, checking the hash of each block read.
/// The git blob ID covers the whole file, so it is not checked here.
pub fn read_range(access: &Access, src: &mut Fetch, c: &Child, start: u64, end: u64) -> Result<Vec<u8>> {
    let e = &c.entry;
    access.epoch_rule(e.epoch)?;
    let end = end.min(e.size);
    if start >= end {
        return Ok(vec![]);
    }
    let chunk = chunk_size(access.is_private()) as u64;
    let leaves = match e.kind {
        Kind::File | Kind::Symlink => vec![c.cid],
        Kind::Chunked => {
            let n = e.size.div_ceil(chunk) as usize;
            chunk_leaves(src, &c.cid, n, (start / chunk) as usize, end.div_ceil(chunk) as usize, FANOUT)?
        }
        _ => return Err(Error::Invalid(format!("{:?} is not a file", e.name))),
    };
    let first = if e.kind == Kind::Chunked { start / chunk * chunk } else { 0 };
    let mut out = Vec::with_capacity((end - start) as usize);
    for (i, leaf) in leaves.iter().enumerate() {
        let bytes = src(leaf)?;
        check(leaf, &bytes)?;
        let pt = access.open_leaf(e.epoch, bytes)?;
        let base = first + i as u64 * chunk;
        let lo = start.saturating_sub(base) as usize;
        let hi = ((end - base) as usize).min(pt.len());
        if lo < hi {
            out.extend_from_slice(&pt[lo..hi]);
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- updating

/// A change to a repository: put a finished child at a path (replacing
/// whatever was there), or delete the path.
#[derive(Clone, Debug)]
pub enum Change {
    Put(String, Child),
    Delete(String),
}

/// A new root from an old one and a list of changes. Only the directories
/// on changed paths are fetched, rebuilt and returned as new blocks;
/// every other subtree is reused by CID, entry and git ID, unread. A
/// directory left empty is removed, as git does. For a private pin the
/// root is always sealed under `seal`'s epoch (the version's epoch); an
/// unchanged child keeps the epoch it was sealed under.
pub fn apply(access: &Access, seal: Option<&Sealing>, src: &mut Fetch, root: &Child, changes: Vec<Change>) -> Result<(Child, Vec<Block>)> {
    let mut tree = Edit::default();
    for ch in changes {
        let (path, put) = match ch {
            Change::Put(p, c) => (p, Some(c)),
            Change::Delete(p) => (p, None),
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
    let force = seal.map(|s| s.epoch) != root.entry.epoch;
    let new = rebuild(access, seal, src, Some(root), "", &tree, force, &mut blocks)?;
    let root = match new {
        Some(r) => r,
        None => {
            let (r, b) = build_dir("", vec![], seal)?;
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
}

#[allow(clippy::too_many_arguments)]
fn rebuild(
    access: &Access,
    seal: Option<&Sealing>,
    src: &mut Fetch,
    old: Option<&Child>,
    name: &str,
    edit: &Edit,
    force: bool,
    out: &mut Vec<Block>,
) -> Result<Option<Child>> {
    if edit.leaf.is_empty() && edit.sub.is_empty() && !force {
        return Ok(old.cloned());
    }
    let mut kids: std::collections::BTreeMap<String, Child> = match old {
        Some(o) if o.entry.kind == Kind::Dir => {
            let node = load_node(access, src, &o.cid, o.entry.epoch)?;
            let all = if node.is_index() { list_dir(access, src, &node)? } else { node.children };
            all.into_iter().map(|c| (c.entry.name.clone(), c)).collect()
        }
        _ => Default::default(),
    };
    for (n, put) in &edit.leaf {
        match put {
            Some(c) => {
                let mut c = c.clone();
                c.entry.name = n.clone();
                kids.insert(n.clone(), c);
            }
            None => {
                kids.remove(n);
            }
        }
    }
    for (n, sub) in &edit.sub {
        let prev = kids.get(n).cloned();
        match rebuild(access, seal, src, prev.as_ref(), n, sub, false, out)? {
            Some(c) => kids.insert(n.clone(), c),
            None => kids.remove(n),
        };
    }
    if kids.is_empty() && !name.is_empty() {
        return Ok(None);
    }
    let (c, b) = build_dir(name, kids.into_values().collect(), seal)?;
    out.extend(b);
    Ok(Some(c))
}
