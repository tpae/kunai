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

mod building;
mod names;
mod reading;
mod resealing;

pub use building::*;
pub use names::*;
pub use reading::*;
pub use resealing::*;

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

/// What a list calls the kind of an entry: a program is `exec`, and how a
/// file is stored does not matter.
pub fn kind_name(c: &Child) -> &'static str {
    match c.entry.kind {
        Kind::File | Kind::Chunked if c.entry.exec => "exec",
        Kind::File | Kind::Chunked => "file",
        k => k.as_str(),
    }
}

/// The CIDs a repository block links to, with repeats (a directory can
/// hold two files with the same bytes). Raw blocks link to nothing.
pub fn links_of(cid: &Cid, bytes: &[u8]) -> Vec<Cid> {
    if cid.codec() != crate::cids::DAG_CBOR {
        return vec![];
    }
    Linking::decode(bytes).map(Linking::links).unwrap_or_default()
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
/// a stranger's tree must not use up.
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

/// The key of a path below `root` when nothing on it was re-keyed: that of
/// every path of a new pin. For a path in an existing version see
/// [`PathKeys`].
pub fn path_key(root: &NodeKey, path: &str) -> Result<NodeKey> {
    Ok(segments(path)?.iter().fold(root.clone(), |k, s| k.child(s, 0)))
}

/// The epochs that paths which do not exist start at, where that is not 0:
/// paths that were re-keyed and may be deleted and made again (docs/protocol.md,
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
