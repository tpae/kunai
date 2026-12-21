//! Git object IDs of kunai versions, as pure functions.
//!
//! Every version is also a git commit: its tree is the version's files and
//! its parent is the previous version's commit. The IDs are SHA-1 over git's
//! object encodings, so a clone made from kunai has the same commit IDs.
//! Builders recompute IDs only along changed paths: a tree entry records
//! the object ID of its child, so an unchanged subtree is never rehashed.

use crate::records::{Git, Meta, TREE_MIME};
use crate::{Error, Result};
use sha1::{Digest, Sha1};

pub type Oid = [u8; 20];

/// Git file modes as they appear in tree objects. A directory is `40000`
/// (git writes no leading zero; `ls-tree` displays it as `040000`).
pub const MODE_FILE: &str = "100644";
pub const MODE_EXEC: &str = "100755";
pub const MODE_DIR: &str = "40000";
pub const MODE_SYMLINK: &str = "120000";
pub const MODE_GITLINK: &str = "160000";

pub fn hex(id: &[u8]) -> String {
    id.iter().map(|b| format!("{b:02x}")).collect()
}

fn object_id(kind: &str, body: &[u8]) -> Oid {
    let mut h = Sha1::new();
    h.update(format!("{kind} {}\0", body.len()).as_bytes());
    h.update(body);
    h.finalize().into()
}

/// The blob ID of bytes held in memory.
pub fn blob_id(bytes: &[u8]) -> Oid {
    object_id("blob", bytes)
}

/// A blob ID computed over a file read in pieces (the chunks of a large
/// file). The size must be known up front, as git's header carries it.
pub struct BlobHasher {
    h: Sha1,
    want: u64,
    got: u64,
}

impl BlobHasher {
    pub fn new(size: u64) -> Self {
        let mut h = Sha1::new();
        h.update(format!("blob {size}\0").as_bytes());
        BlobHasher { h, want: size, got: 0 }
    }
    pub fn update(&mut self, bytes: &[u8]) {
        self.got += bytes.len() as u64;
        self.h.update(bytes);
    }
    pub fn finish(self) -> Result<Oid> {
        if self.got != self.want {
            return Err(Error::Invalid(format!("file is {} bytes, its entry says {}", self.got, self.want)));
        }
        Ok(self.h.finalize().into())
    }
}

/// One entry of a git tree object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitEntry<'a> {
    pub mode: &'static str,
    pub name: &'a [u8],
    pub id: Oid,
}

/// The ID of a tree object. Entries may come in any order; they are put in
/// git's order (bytewise by name, a directory compared as if its name
/// ended in `/`).
pub fn tree_id(entries: &[GitEntry]) -> Oid {
    let mut sorted: Vec<&GitEntry> = entries.iter().collect();
    let key = |e: &GitEntry| -> Vec<u8> {
        let mut k = e.name.to_vec();
        if e.mode == MODE_DIR {
            k.push(b'/');
        }
        k
    };
    sorted.sort_by_cached_key(|e| key(e));
    let mut body = Vec::new();
    for e in sorted {
        body.extend_from_slice(e.mode.as_bytes());
        body.push(b' ');
        body.extend_from_slice(e.name);
        body.push(0);
        body.extend_from_slice(&e.id);
    }
    object_id("tree", &body)
}

/// The bytes of a commit object, without git's `commit <len>\0` header.
pub fn commit_body(tree: &Oid, parents: &[Oid], author: &[u8], committer: &[u8], headers: &[u8], message: &[u8]) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(format!("tree {}\n", hex(tree)).as_bytes());
    for p in parents {
        b.extend_from_slice(format!("parent {}\n", hex(p)).as_bytes());
    }
    for (k, v) in [(&b"author "[..], author), (b"committer ", committer)] {
        b.extend_from_slice(k);
        b.extend_from_slice(v);
        b.push(b'\n');
    }
    b.extend_from_slice(headers);
    b.push(b'\n');
    b.extend_from_slice(message);
    b
}

pub fn commit_id(tree: &Oid, parents: &[Oid], author: &[u8], committer: &[u8], headers: &[u8], message: &[u8]) -> Oid {
    object_id("commit", &commit_body(tree, parents, author, committer, headers, message))
}

/// The commit fields of a version that did not come from git.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fields {
    pub author: Vec<u8>,
    pub committer: Vec<u8>,
    pub headers: Vec<u8>,
    pub message: Vec<u8>,
}

/// The fixed rule for commit fields of a version not from git:
///
/// * author and committer: `kunai <PIN@kunai> CREATED +0000`, where PIN is
///   the pin ID (`k51…`) and CREATED the version's `created` in decimal;
/// * headers: empty;
/// * message: the title followed by a newline, or `kunai\n` when the title
///   is null or empty.
pub fn synthesize(pin_id: &str, created: u64, title: Option<&str>) -> Fields {
    let ident = format!("kunai <{pin_id}@kunai> {created} +0000").into_bytes();
    let message = match title {
        Some(t) if !t.is_empty() => format!("{t}\n"),
        _ => "kunai\n".to_string(),
    };
    Fields { author: ident.clone(), committer: ident, headers: vec![], message: message.into_bytes() }
}

/// The commit fields of a version: from `meta.git`, or synthesized.
pub fn fields(meta: &Meta, pin_id: &str, created: u64) -> Fields {
    match (&meta.git.author, &meta.git.committer, &meta.git.headers, &meta.git.message) {
        (Some(a), Some(c), Some(h), Some(m)) => {
            Fields { author: a.clone(), committer: c.clone(), headers: h.clone(), message: m.clone() }
        }
        _ => synthesize(pin_id, created, meta.title.as_deref()),
    }
}

/// The commit ID of a version, given its root tree ID and the previous
/// version's commit ID (`None` for version 1).
pub fn version_commit(meta: &Meta, pin_id: &str, created: u64, tree: &Oid, parent: Option<&Oid>) -> Oid {
    let f = fields(meta, pin_id, created);
    let parents: Vec<Oid> = parent.into_iter().copied().collect();
    commit_id(tree, &parents, &f.author, &f.committer, &f.headers, &f.message)
}

/// Frozen: the file extension a single-file pin's file has in its git tree,
/// by language. Unknown languages and plain text use `txt`.
pub const EXTENSIONS: &[(&str, &str)] = &[
    ("markdown", "md"),
    ("text", "txt"),
    ("rust", "rs"),
    ("python", "py"),
    ("javascript", "js"),
    ("typescript", "ts"),
    ("go", "go"),
    ("json", "json"),
    ("yaml", "yaml"),
    ("toml", "toml"),
    ("shell", "sh"),
    ("html", "html"),
    ("css", "css"),
    ("sql", "sql"),
    ("diff", "diff"),
    ("c", "c"),
    ("cpp", "cpp"),
    ("java", "java"),
    ("ruby", "rb"),
];

/// The name of a single-file pin's one file: `pin.<ext>`.
pub fn single_file_name(meta: &Meta) -> String {
    let lang = crate::lang::lang_of(meta);
    let ext = EXTENSIONS.iter().find(|(l, _)| *l == lang).map_or("txt", |(_, e)| e);
    format!("pin.{ext}")
}

/// The git tree of a single-file pin: one file, `pin.<ext>`, mode 100644.
pub fn single_file_tree(meta: &Meta, text: &[u8]) -> Oid {
    let name = single_file_name(meta);
    tree_id(&[GitEntry { mode: MODE_FILE, name: name.as_bytes(), id: blob_id(text) }])
}

/// Check `meta.git.id` against the commit computed from the version's tree.
pub fn check_commit(meta: &Meta, pin_id: &str, created: u64, tree: &Oid, parent: Option<&Oid>) -> Result<()> {
    let want = version_commit(meta, pin_id, created, tree, parent);
    if meta.git.id20()? != want {
        return Err(Error::Hash(format!(
            "git.id {} does not match the commit computed from the version ({})",
            hex(&meta.git.id),
            hex(&want)
        )));
    }
    Ok(())
}

/// Fill `meta.git.id` for a version about to be signed.
pub fn stamp(meta: &mut Meta, pin_id: &str, created: u64, tree: &Oid, parent: Option<&Oid>) {
    meta.git.id = version_commit(meta, pin_id, created, tree, parent).to_vec();
}

/// Whether the metadata describes a repository.
pub fn is_tree_meta(meta: &Meta) -> bool {
    meta.mime == TREE_MIME
}

/// An empty `Git` value, for callers that fill `id` later.
pub fn unstamped() -> Git {
    Git { id: vec![0; 20], ..Git::default() }
}
