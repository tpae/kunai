//! `kunai rekey`: lock out whoever kept a key of a pin, or of one path in
//! it (SPEC.md, "Re-keying a path").

use crate::blocks::{self, Ahead, Get};
use crate::pieces::{Piece, Pieces};
use crate::repo::{Progress, Sent, Summary, TreeDraft, root_child, upload};
use crate::share::{self, LinkRow};
use crate::{Instance, PublishError, Published, index_of, now, published};
use anyhow::{Result, bail};
use kunai_core::cids::Cid;
use kunai_core::fetch::{self, Source};
use kunai_core::keys::{NodeKey, Seed};
use kunai_core::pinid::PinId;
use kunai_core::rekey as core;
use kunai_core::tree::{self, Child, Floors};
use kunai_core::verify::PinState;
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
struct Again {
    get: Get,
    ahead: Ahead,
    blocks: HashMap<Cid, Vec<u8>>,
    pieces: Pieces,
    room: usize,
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

/// Everything under `path`, read in parallel and sealed again.
fn reseal(inst: &Instance, seed: &Seed, index: u64, state: &PinState, root: &Cid, path: &str) -> Result<(core::Resealed, TreeDraft)> {
    let key = seed.root_key(index, state.record.enc.epoch);
    let mut src = |c: &Cid| inst.block(c);
    let old = root_child(&mut src, root, &key)?;
    let top = tree::resolve(&mut src, root, &key, path)?.child.map_or(*root, |c| c.cid);
    let get = inst.getter();
    let mut io = Again { ahead: Ahead::below(&[top], get.clone()), get, blocks: HashMap::new(), pieces: Pieces::new(), room: KEEP };
    let r = core::reseal_with(seed, index, state, &old, path, &mut io)?;
    let summary = Summary { files: 0, bytes: r.root.entry.size, largest: 0 };
    let draft = TreeDraft { root: r.root.clone(), blocks: io.blocks, pieces: io.pieces, summary, findings: vec![] };
    Ok((r, draft))
}
