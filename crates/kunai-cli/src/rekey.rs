//! `kunai rekey`: lock out whoever kept a key of a pin, or of one path in
//! it (SPEC.md, "Re-keying a path").

use crate::repo::{Progress, Sent, Summary, TreeDraft, links_of, root_child, upload};
use crate::share::{self, LinkRow};
use crate::{Instance, PublishError, Published, index_of, now, published};
use anyhow::{Result, anyhow, bail};
use kunai_core::cids::Cid;
use kunai_core::fetch::{self, Source};
use kunai_core::keys::Seed;
use kunai_core::pinid::PinId;
use kunai_core::rekey as core;
use kunai_core::tree::{self, Floors};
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
            Ok(_) => {
                inst.record_seq(pin, p.seq);
                let above = live.into_iter().filter(|l| !core::ends(&l.path, &path) && core::ends(&path, &l.path) && l.version.is_none()).collect();
                return Ok(Rekeyed { published: published(inst, &p), path, ended, above, sent });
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

/// Everything under `path`, read in parallel and sealed again.
fn reseal(inst: &Instance, seed: &Seed, index: u64, state: &PinState, root: &Cid, path: &str) -> Result<(core::Resealed, TreeDraft)> {
    let key = seed.root_key(index, state.record.enc.epoch);
    let mut had: HashMap<Cid, Vec<u8>> = HashMap::new();
    let mut src = |c: &Cid| inst.block(c);
    let old = root_child(&mut src, root, &key)?;
    // The links between blocks are in the clear: read them level by level.
    let mut level = vec![tree::resolve(&mut src, root, &key, path)?.child.map_or(*root, |c| c.cid)];
    while !level.is_empty() {
        let got = crate::par::map(&level, |c| inst.block(c));
        let mut next = vec![];
        for (c, b) in level.into_iter().zip(got) {
            let b = b.map_err(|e| anyhow!("reading {c}: {e}"))?;
            next.extend(links_of(&c, &b));
            had.insert(c, b);
        }
        next.sort();
        next.dedup();
        next.retain(|c| !had.contains_key(c));
        level = next;
    }
    let mut blocks = HashMap::new();
    let r = core::reseal(
        seed,
        index,
        state,
        &old,
        path,
        &mut |c| had.get(c).map_or_else(|| inst.block(c), |b| Ok(b.clone())),
        &mut |(c, b)| {
            blocks.insert(c, b);
            Ok(())
        },
    )?;
    let summary = Summary { files: 0, bytes: r.root.entry.size, largest: 0 };
    let draft = TreeDraft { root: r.root.clone(), blocks, summary, findings: vec![] };
    Ok((r, draft))
}
