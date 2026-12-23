//! Re-keying a path, or a whole pin: from the version made here on, keys
//! taken before open nothing (SPEC.md, "Re-keying a path").

use crate::build::{Prepared, check_prev, enc, finish};
use crate::git;
use crate::keys::Seed;
use crate::records::{MAX_REKEYED, Rekeyed};
use crate::tree::{self, Block, Child, Fetch, Floors, Kind, Resealing, Through};
use crate::verify::{self, PinState};
use crate::{Error, Result};

/// The epochs that paths of this pin start at when they do not exist, as
/// its latest version remembers them.
pub fn floors(seed: &Seed, index: u64, prev: Option<&PinState>) -> Floors {
    let note = prev.and_then(|p| verify::open_note(&p.record, &seed.owner_key(index)).ok()).unwrap_or_default();
    Floors(note.rekeyed.into_iter().map(|r| (r.path, r.epoch)).collect())
}

/// A folder pin whose blocks were sealed again, ready to be published once
/// they are staged.
#[derive(Clone, Debug)]
pub struct Resealed {
    pub root: Child,
    /// The path in its plain form; empty for the whole pin.
    pub path: String,
    rekeyed: Vec<Rekeyed>,
}

fn below(path: &str, of: &str) -> bool {
    of.is_empty() || path.strip_prefix(of).is_some_and(|r| r.is_empty() || r.starts_with('/'))
}

/// Whether a share link to `path` ends when `rekeyed` is re-keyed.
pub fn ends(path: &str, rekeyed: &str) -> bool {
    below(path, rekeyed)
}

/// Seal everything under `path` of the latest version again, one epoch on.
/// Every other block is kept. New blocks go to `sink`.
pub fn reseal(
    seed: &Seed,
    index: u64,
    prev: &PinState,
    root: &Child,
    path: &str,
    src: &mut Fetch,
    sink: &mut dyn FnMut(Block) -> Result<()>,
) -> Result<Resealed> {
    reseal_with(seed, index, prev, root, path, &mut Through { src, sink })
}

/// [`reseal`] with something that seals the pieces of files its own way.
pub fn reseal_with(seed: &Seed, index: u64, prev: &PinState, root: &Child, path: &str, io: &mut dyn Resealing) -> Result<Resealed> {
    let segs = tree::segments(path)?;
    let path = segs.join("/");
    if segs.is_empty() {
        let key = seed.root_key(index, prev.record.enc.epoch + 1);
        return Ok(Resealed { root: tree::reseal(io, root, &key)?, path, rekeyed: vec![] });
    }
    let floors = floors(seed, index, Some(prev));
    let (new, epoch) = at(io, root, &segs, floors.at(&path))?;
    // What was below has keys that no old one leads to.
    let mut rekeyed: Vec<Rekeyed> = floors.0.into_iter().filter(|(p, _)| !below(p, &path)).map(|(path, epoch)| Rekeyed { path, epoch }).collect();
    if rekeyed.len() >= MAX_REKEYED {
        return Err(Error::Invalid(format!("this pin has {MAX_REKEYED} re-keyed paths already; re-key a folder above them, or the whole pin")));
    }
    rekeyed.push(Rekeyed { path: path.clone(), epoch });
    Ok(Resealed { root: new, path, rekeyed })
}

fn at(io: &mut dyn Resealing, dir: &Child, segs: &[&str], floor: u64) -> Result<(Child, u64)> {
    let mut kids = {
        let mut src = |c: &crate::cids::Cid| io.block(c);
        let node = tree::load_node(&mut src, &dir.cid, &dir.key)?;
        tree::list_dir(&mut src, &node)?
    };
    let c = kids.iter_mut().find(|c| c.entry.name == segs[0]).ok_or_else(|| Error::Invalid(format!("no such path: {}", segs[0])))?;
    let epoch;
    if segs.len() == 1 {
        epoch = c.entry.epoch.max(floor) + 1;
        *c = tree::reseal(io, c, &dir.key.child(segs[0], epoch))?;
    } else if c.entry.kind == Kind::Dir {
        (*c, epoch) = at(io, c, &segs[1..], floor)?;
    } else {
        return Err(Error::Invalid(format!("no such path: {} is not a directory", segs[0])));
    }
    let (d, blocks) = tree::build_dir(&dir.entry.name, kids, &dir.key)?;
    blocks.into_iter().try_for_each(|b| io.put(b))?;
    Ok((d, epoch))
}

/// The version that publishes [`reseal`]'s blocks: the same files and title.
pub fn prepare(seed: &Seed, index: u64, prev: &PinState, r: &Resealed, now: u64) -> Result<Prepared> {
    if prev.record.tree.is_none() {
        return Err(Error::Invalid("this pin is a single file".into()));
    }
    next(seed, index, prev, &r.root.key, &r.root.entry.oid(), None, r.root.cid, r.rekeyed.clone(), now)
}

/// Re-key a pin that is a single file: `content` is its latest content block.
pub fn prepare_text(seed: &Seed, index: u64, prev: &PinState, content: &[u8], now: u64) -> Result<Prepared> {
    let epoch = prev.record.enc.epoch;
    let o = verify::open_version(&prev.record, &seed.root_key(index, epoch), content)?;
    let key = seed.root_key(index, epoch + 1);
    let (cid, block) = tree::seal_text(&key, &o.text);
    next(seed, index, prev, &key, &git::single_file_tree(&o.meta, &o.text), Some(block), cid, vec![], now)
}

#[allow(clippy::too_many_arguments)]
fn next(
    seed: &Seed,
    index: u64,
    prev: &PinState,
    key: &crate::keys::NodeKey,
    tree: &git::Oid,
    content: Option<Vec<u8>>,
    cid: crate::cids::Cid,
    rekeyed: Vec<Rekeyed>,
    now: u64,
) -> Result<Prepared> {
    let pin = seed.pin_key(index).pin_id();
    check_prev(&pin, Some(prev))?;
    let n = prev.latest_n + 1;
    let mut meta = verify::open_meta(&prev.record, &seed.root_key(index, prev.record.enc.epoch))?;
    let parent = meta.git.id20()?;
    meta.git = git::unstamped();
    git::stamp(&mut meta, &pin.to_string(), now, tree, Some(&parent));
    let is_tree = content.is_none();
    meta.check_shape(is_tree)?;
    let enc = enc(seed, index, Some(prev), n, key, &meta, &[], Some(rekeyed));
    finish(seed, index, Some(prev), n, content, cid, is_tree.then_some(cid), enc, now)
}
