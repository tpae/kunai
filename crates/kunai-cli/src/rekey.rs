//! `kunai rekey`: lock out whoever kept a key of a pin, or of one path in
//! it (SPEC.md, "Re-keying a path").

use crate::blocks::{self, Ahead, Get};
use crate::pieces::{Piece, Pieces};
use crate::repo::{Progress, Sent, Summary, TreeDraft, root_child, upload};
use crate::share::{self, LinkRow};
use crate::{Instance, PublishError, Published, index_of, now, published};
use anyhow::{Result, anyhow, bail};
use kunai_core::build;
use kunai_core::cids::Cid;
use kunai_core::fetch::{self, Source};
use kunai_core::git;
use kunai_core::keys::{NodeKey, Seed};
use kunai_core::names::Ref;
use kunai_core::pinid::PinId;
use kunai_core::rekey as core;
use kunai_core::tree::{self, Child, Floors};
use kunai_core::verify::{self, PinState};
use kunai_core::wire::{BatchBody, BatchVersion};
use serde::Serialize;
use std::collections::HashMap;

/// The epochs that paths of a pin start at when they do not exist.
pub fn floors(seed: &Seed, pin: &PinId, state: &PinState) -> Result<Floors> {
    Ok(core::floors(seed, index_of(seed, pin)?, Some(state)))
}

#[derive(Clone, Debug, Serialize)]
pub struct Rekeyed {
    #[serde(flatten)]
    pub published: Published,
    /// Empty for the whole pin.
    pub path: String,
    /// The links that were ended.
    pub ended: Vec<LinkRow>,
    /// Links to a folder above, which still reach the path.
    pub above: Vec<LinkRow>,
    pub sent: Sent,
}

/// Seal `path` again and publish the result. The order is stage, end the
/// links, publish: a run that stops can be repeated, and at no point does a
/// link that still works open less than it says.
pub fn rekey(inst: &Instance, seed: &Seed, pin: &PinId, path: &str, progress: Progress) -> Result<Rekeyed> {
    let index = index_of(seed, pin)?;
    let mut ended = vec![];
    for _ in 0..3 {
        let (state, _, _) = fetch::latest(inst, pin, now())?;
        let (p, sent, path) = match state.record.tree {
            None => {
                if !tree::segments(path)?.is_empty() {
                    bail!("this pin is a single file: re-key it whole");
                }
                let content = inst.block(&state.record.content_cid()?)?;
                (core::prepare_text(seed, index, &state, &content, now())?, Sent::default(), String::new())
            }
            Some(root) => {
                let (r, draft) = reseal(inst, seed, index, &state, &root, path)?;
                let sent = upload(inst, seed, index, &draft, progress)?;
                (core::prepare(seed, index, &state, &r, now())?, sent, r.path)
            }
        };
        let (live, _) = share::list(inst, seed, pin)?;
        for l in live.iter().filter(|l| core::ends(&l.path, &path)) {
            share::revoke(inst, seed, pin, &kunai_core::cids::parse(&l.id)?)?;
            ended.push(l.clone());
        }
        match inst.publish(&p) {
            Ok(answer) => {
                inst.record_seq(pin, p.seq);
                let above = live.into_iter().filter(|l| !core::ends(&l.path, &path) && core::ends(&path, &l.path) && l.version.is_none()).collect();
                return Ok(Rekeyed { published: published(inst, &p, &answer), path, ended, above, sent });
            }
            Err(PublishError::Conflict(_)) => continue,
            Err(PublishError::Other(e)) => {
                let what = if ended.is_empty() { "nothing was re-keyed" } else { "the share links to it have ended, but nothing was re-keyed yet" };
                return Err(e.context(format!("{what}; run the same command again to finish")));
            }
        }
    }
    bail!("the pin kept changing; try again")
}

/// Re-sealed pieces of files that are kept in memory until they are sent.
/// What goes beyond is fetched and sealed a second time.
const KEEP: usize = 16 << 20;

/// Reads the blocks of a path in parallel and keeps what it seals.
pub(crate) struct Again {
    get: Get,
    ahead: Ahead,
    blocks: HashMap<Cid, Vec<u8>>,
    pieces: Pieces,
    room: usize,
}

impl Again {
    pub(crate) fn new(ahead: Ahead, get: Get) -> Self {
        Again { ahead, get, blocks: HashMap::new(), pieces: Pieces::new(), room: KEEP }
    }
    /// What was sealed.
    pub(crate) fn done(self) -> (HashMap<Cid, Vec<u8>>, Pieces) {
        (self.blocks, self.pieces)
    }
}

impl tree::Resealing for Again {
    fn block(&mut self, cid: &Cid) -> kunai_core::Result<Vec<u8>> {
        self.ahead.block(cid).map_err(blocks::core)
    }
    fn put(&mut self, (cid, b): (Cid, Vec<u8>)) -> kunai_core::Result<()> {
        self.blocks.insert(cid, b);
        Ok(())
    }
    fn leaf(&mut self, old: &Child, key: &NodeKey, cid: &Cid) -> kunai_core::Result<Cid> {
        let bytes = self.block(cid)?;
        let kind = old.entry.kind;
        let (new, b) = tree::reseal_leaf(kind, &old.key, key, cid, &bytes)?;
        if b.len() <= self.room {
            self.room -= b.len();
            self.blocks.insert(new, b);
        } else {
            self.pieces.insert(new, Piece::again(self.get.clone(), kind, old.key.clone(), key.clone(), *cid, b.len()));
        }
        Ok(new)
    }
}

/// The re-keyed paths of a pin, which the tree of a new version follows.
pub(crate) type Epochs = (u64, Vec<kunai_core::records::Rekeyed>);

/// See that the version `name` points at is under the keys the pin has now.
/// After a re-key a branch that has not moved since is not; its files are
/// then published once more, as the re-key did for the default branch. Git
/// pushes need no such version: each builds on a raised tree. Returns the
/// epochs it is at.
pub fn catch_up(inst: &Instance, seed: &Seed, pin: &PinId, name: &str) -> Result<Epochs> {
    let index = index_of(seed, pin)?;
    for _ in 0..5 {
        let (state, mut names) = crate::names::read(inst, seed, pin)?;
        let at = names.refs.get(name).cloned().ok_or_else(|| anyhow!("the pin has no branch {}", kunai_core::util::shown(name)))?;
        let epochs = (names.epoch, names.rekeyed.clone());
        let rec = verify::verify_version(pin, &at.at, &inst.block(&at.at)?)?;
        let Some(tree) = rec.tree else { return Ok(epochs) };
        if rec.enc.epoch == names.epoch && names.rekeyed.is_empty() {
            return Ok(epochs);
        }
        let key = seed.root_key(index, rec.enc.epoch);
        let old = root_child(&mut |c: &Cid| inst.block(c), &tree, &key)?;
        let get = inst.getter();
        let ahead = if rec.enc.epoch < names.epoch { Ahead::below(&[tree], get.clone()) } else { Ahead::these(&[], get.clone()) };
        let mut io = Again::new(ahead, get);
        let root = core::raise(seed, index, &names, &old, &mut io)?;
        if root.cid == tree {
            return Ok(epochs);
        }
        let summary = Summary { files: 0, bytes: root.entry.size, largest: 0 };
        let (blocks, pieces) = io.done();
        let draft = TreeDraft { root: root.clone(), blocks, pieces, summary, findings: vec![] };
        upload(inst, seed, index, &draft, &|_, _, _, _| {})?;
        let title = verify::open_meta(&rec, &key)?.title;
        let now = now();
        let commit = build::Commit { root, fields: git::synthesize(&pin.to_string(), now, title.as_deref()), title, findings: vec![] };
        let before = build::found_before(seed, index, &rec);
        let parent = build::Parent { cid: at.at, id: at.peeled()?, epoch: rec.enc.epoch, findings: &before };
        names.last += 1;
        let made = build::prepare_commit(seed, index, names.last, &[parent], &commit, now)?;
        names.refs.insert(name.into(), Ref::commit(made.cid, made.id));
        let (_, head, ipns, seq) = build::prepare_head(seed, index, Some(&state), &names, state.version, now)?;
        let versions = vec![BatchVersion { content: None, version: made.bytes }];
        let body = BatchBody { schema: kunai_core::SCHEMA, versions, head, ipns }.encode();
        match inst.post_signed("/api/v1/publish/batch", &mut || Ok(body.clone())) {
            Ok(_) => {
                inst.record_seq(pin, seq);
                return Ok(epochs);
            }
            Err(PublishError::Conflict(_)) => continue,
            Err(PublishError::Other(e)) => return Err(e),
        }
    }
    bail!("the pin kept changing; try again")
}

/// Everything under `path`, read in parallel and sealed again.
fn reseal(inst: &Instance, seed: &Seed, index: u64, state: &PinState, root: &Cid, path: &str) -> Result<(core::Resealed, TreeDraft)> {
    let key = seed.root_key(index, state.record.enc.epoch);
    let mut src = |c: &Cid| inst.block(c);
    let old = root_child(&mut src, root, &key)?;
    let top = tree::resolve(&mut src, root, &key, path)?.child.map_or(*root, |c| c.cid);
    let get = inst.getter();
    let mut io = Again::new(Ahead::below(&[top], get.clone()), get);
    let r = core::reseal_with(seed, index, state, &old, path, &mut io)?;
    let summary = Summary { files: 0, bytes: r.root.entry.size, largest: 0 };
    let draft = TreeDraft { root: r.root.clone(), blocks: io.blocks, pieces: io.pieces, summary, findings: vec![] };
    Ok((r, draft))
}
