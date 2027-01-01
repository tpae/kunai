//! Sealing a subtree again under other keys, and changing a tree at some paths.

use super::*;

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
/// path has one key on every branch (docs/protocol.md, "Re-keying with several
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
pub(super) struct Edit {
    pub(super) leaf: std::collections::BTreeMap<String, Option<Child>>,
    pub(super) sub: std::collections::BTreeMap<String, Edit>,
    /// The mode of the directory itself.
    pub(super) mode: Option<String>,
}

#[expect(clippy::too_many_arguments, reason = "what one step down the tree needs, each used once")]
pub(super) fn rebuild(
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
