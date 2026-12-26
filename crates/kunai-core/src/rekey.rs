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
/// its head remembers them.
pub fn floors(seed: &Seed, index: u64, prev: Option<&PinState>) -> Floors {
    // Names that do not open are found by whoever signs the next head.
    let names = crate::build::names_of(seed, index, prev).unwrap_or_default();
    Floors(names.rekeyed.into_iter().map(|r| (r.path, r.epoch)).collect())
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
    let on = !crate::build::plain(seed, index, Some(prev));
    let root = &Child { key: root.key.clone().squeezing(on), ..root.clone() };
    if segs.is_empty() {
        let key = seed.root_key(index, prev.epoch() + 1).squeezing(on);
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

/// The root to build a version of the pin on: `root`, of any version, with the
/// root and every re-keyed path at the epoch the pin has them at now. What was
/// sealed under an older key is sealed again, so that no key from before a
/// re-key opens a version made after it, on any branch. `names` are the owner's.
pub fn raise(seed: &Seed, index: u64, names: &crate::names::Names, root: &Child, io: &mut dyn Resealing) -> Result<Child> {
    let mut at = Child { key: root.key.clone().squeezing(!names.plain), ..root.clone() };
    if at.key.epoch < names.epoch {
        at = tree::reseal(io, &at, &seed.root_key(index, names.epoch).squeezing(!names.plain))?;
    }
    // A folder before what is in it: sealing it again starts those epochs anew.
    let mut paths: Vec<&Rekeyed> = names.rekeyed.iter().collect();
    paths.sort_by(|a, b| a.path.cmp(&b.path));
    for r in paths {
        if let Some(new) = raise_at(io, &at, &tree::segments(&r.path)?, r.epoch)? {
            at = new;
        }
    }
    Ok(at)
}

/// `dir` with the path at `epoch`; `None` when it is, or is not there.
fn raise_at(io: &mut dyn Resealing, dir: &Child, segs: &[&str], epoch: u64) -> Result<Option<Child>> {
    let (Some((name, rest)), Kind::Dir) = (segs.split_first(), dir.entry.kind) else { return Ok(None) };
    let mut kids = {
        let mut src = |c: &crate::cids::Cid| io.block(c);
        let node = tree::load_node(&mut src, &dir.cid, &dir.key)?;
        tree::list_dir(&mut src, &node)?
    };
    let Some(c) = kids.iter_mut().find(|c| c.entry.name == *name) else { return Ok(None) };
    let new = if !rest.is_empty() {
        raise_at(io, c, rest, epoch)?
    } else if c.entry.epoch < epoch {
        Some(tree::reseal(io, c, &dir.key.child(name, epoch))?)
    } else {
        None
    };
    let Some(new) = new else { return Ok(None) };
    *c = new;
    let (d, blocks) = tree::build_dir(&dir.entry.name, kids, &dir.key)?;
    blocks.into_iter().try_for_each(|b| io.put(b))?;
    Ok(Some(d))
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
    let key = seed.root_key(index, prev.epoch() + 1).squeezing(!crate::build::plain(seed, index, Some(prev)));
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
    let n = prev.last_n() + 1;
    let mut meta = verify::open_meta(&prev.record, &seed.root_key(index, prev.record.enc.epoch))?;
    let parent = meta.git.id20()?;
    let f = git::by_kunai(&pin.to_string(), now, "from here on nothing opens with a key that was kept from before");
    meta.git =
        crate::records::Git { author: Some(f.author), committer: Some(f.committer), headers: Some(f.headers), message: Some(f.message), ..git::unstamped() };
    git::stamp(&mut meta, &pin.to_string(), now, tree, &[parent], prev.record.enc.epoch != key.epoch);
    let is_tree = content.is_none();
    meta.check_shape(is_tree)?;
    let enc = enc(seed, index, Some(prev), n, key, &meta, &[]);
    finish(seed, index, Some(prev), n, content, cid, is_tree.then_some(cid), enc, &meta, Some(rekeyed), !key.squeezes(), now)
}

/// A branch brought up to the keys the pin has now, ready to be published once
/// the blocks of its new tree are staged.
#[derive(Clone, Debug)]
pub struct CaughtUp {
    /// For `POST /api/v1/publish/batch`.
    pub body: Vec<u8>,
    pub seq: u64,
    pub version: crate::cids::Cid,
    pub n: u64,
    /// Bytes of its files together.
    pub size: u64,
}

/// The version that puts [`raise`]'s tree on the branch or tag `name`: the
/// same files, on top of `rec`, the version it is at.
#[allow(clippy::too_many_arguments)]
pub fn catch_up(
    seed: &Seed,
    index: u64,
    prev: &PinState,
    names: crate::names::Names,
    name: &str,
    rec: &crate::records::VersionRecord,
    root: Child,
    now: u64,
) -> Result<CaughtUp> {
    let fields = git::by_kunai(
        &prev.pin.to_string(),
        now,
        "this branch had not moved since. Its files are sealed once more, so that it can be the\ndefault branch or be shared without the older keys",
    );
    advance(seed, index, prev, names, name, rec, root, fields, vec![], now)
}

/// One commit on the branch `name` with the tree `root`, on top of `rec`, the
/// version it is at.
#[allow(clippy::too_many_arguments)]
pub(crate) fn advance(
    seed: &Seed,
    index: u64,
    prev: &PinState,
    mut names: crate::names::Names,
    name: &str,
    rec: &crate::records::VersionRecord,
    root: Child,
    fields: git::Fields,
    findings: Vec<crate::records::Finding>,
    now: u64,
) -> Result<CaughtUp> {
    use crate::build;
    use crate::wire::{BatchBody, BatchVersion};
    let size = root.entry.size;
    let at = names.refs.get(name).cloned().ok_or_else(|| Error::Invalid("the pin has no such branch".into()))?;
    let title = verify::open_meta(rec, &seed.root_key(index, rec.enc.epoch))?.title;
    let before = build::found_before(seed, index, rec);
    let parent = build::Parent { cid: at.at, id: at.peeled()?, epoch: rec.enc.epoch, findings: &before };
    names.last += 1;
    let made = build::prepare_commit(seed, index, names.last, &[parent], &build::Commit { root, fields, title, findings }, now)?;
    names.refs.insert(name.into(), crate::names::Ref::commit(made.cid, made.id));
    let (_, head, ipns, seq) = build::prepare_head(seed, index, Some(prev), &names, prev.version, now)?;
    let versions = vec![BatchVersion { content: None, version: made.bytes }];
    Ok(CaughtUp { body: BatchBody { schema: crate::SCHEMA, versions, head, ipns }.encode(), seq, version: made.cid, n: names.last, size })
}
