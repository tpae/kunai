//! The account pin, for the page: it fetches blocks and keeps the queue of
//! operations; what is in the pin and how operations change it is
//! kunai-core's (`kunai_core::account`), as in the CLI.

use crate::outbox::Outbox;
use crate::{NeedOut, R, Step, err, js, with_blocks};
use kunai_core::account::{self, Account as Core, Op, Row};
use kunai_core::cids::{self, Cid};
use kunai_core::keys::Seed;
use kunai_core::tree::Block;
use kunai_core::verify;
use serde::Serialize;
use std::collections::HashMap;
use wasm_bindgen::prelude::*;

/// The number of the account pin of a generation.
#[wasm_bindgen]
pub fn account_number(generation: u32) -> R<u32> {
    Ok(account::index(generation as u64).map_err(err)? as u32)
}

#[wasm_bindgen]
pub fn is_account_index(index: u32) -> bool {
    account::is_account(index as u64)
}

/// Why an operation can never be applied; nothing when it can.
#[wasm_bindgen]
pub fn check_op(op: JsValue) -> R<Option<String>> {
    let op: Op = serde_wasm_bindgen::from_value(op).map_err(err)?;
    Ok(account::check(&op).err().map(|e| e.to_string()))
}

#[derive(Serialize)]
struct RowOut {
    index: u64,
    pin: String,
    name: String,
    kind: String,
    size: u64,
    n: u64,
    branches: u64,
    tags: u64,
    created: u64,
    updated: u64,
}

fn row_out(r: Row) -> kunai_core::Result<RowOut> {
    Ok(RowOut {
        index: r.i,
        pin: r.pin_id()?.to_string(),
        name: r.name,
        kind: r.kind,
        size: r.size,
        n: r.n,
        branches: r.branches,
        tags: r.tags,
        created: r.created,
        updated: r.updated,
    })
}

#[derive(Serialize)]
struct SavedOut {
    link: String,
    name: String,
    at: u64,
    ended: Option<u64>,
}

#[derive(Serialize)]
struct ShardOut {
    shard: u64,
    updated: u64,
    live: u64,
    /// Its block: another one says that it changed.
    cid: String,
}

#[derive(Serialize)]
struct ProfileOut {
    name: String,
    bio: String,
    avatar: Option<String>,
    at: u64,
}

#[derive(Serialize)]
struct TopOut {
    favorites: Vec<RowOut>,
    saved: Vec<SavedOut>,
    shards: Vec<ShardOut>,
    profile: Option<ProfileOut>,
    /// How many pins there are, removed ones left out.
    live: u64,
}

#[derive(Serialize)]
struct RowsOut {
    shard: u64,
    rows: Vec<RowOut>,
}

#[derive(Serialize)]
struct PictureOut {
    #[serde(with = "serde_bytes")]
    bytes: Vec<u8>,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Serialize)]
struct RecordsOut {
    generation: u64,
    #[serde(with = "serde_bytes")]
    ipns: Vec<u8>,
    #[serde(with = "serde_bytes")]
    head: Vec<u8>,
    #[serde(with = "serde_bytes")]
    version: Vec<u8>,
}

/// One result out of several, or all the blocks that any of them still
/// needs, so that they are fetched at once.
fn both<A, B>(a: Step<A>, b: Step<B>) -> Step<(A, B)> {
    match (a, b) {
        (Step::Done(a), Step::Done(b)) => Step::Done((a, b)),
        (Step::Need(mut a), Step::Need(b)) => {
            a.extend(b);
            a.sort();
            a.dedup();
            Step::Need(a)
        }
        (Step::Need(n), _) | (_, Step::Need(n)) => Step::Need(n),
    }
}

fn answer<T: Serialize>(s: Step<T>) -> R<JsValue> {
    match s {
        Step::Need(n) => js(&NeedOut { need: n.iter().map(|c| c.to_string()).collect() }),
        Step::Done(o) => js(&o),
    }
}

/// The account pin as this device sees it: a published version with the
/// operations applied that are not published yet. Every method that reads
/// answers `{need: [cid, ...]}` until it has the blocks it needs.
#[wasm_bindgen]
pub struct Account {
    seed: Seed,
    core: Core,
    blocks: HashMap<Cid, Vec<u8>>,
    /// Blocks made here that the instance may not have.
    made: HashMap<Cid, Vec<u8>>,
    out: Outbox,
    /// The records of the version that `publish` prepared.
    sent: Option<(Vec<u8>, Vec<u8>, Vec<u8>)>,
}

#[wasm_bindgen]
impl Account {
    /// The generation's latest records, or empty arrays when it was never
    /// published.
    #[wasm_bindgen(constructor)]
    pub fn new(seed: &[u8], generation: u32, ipns: &[u8], head: &[u8], version: &[u8], now: f64) -> R<Account> {
        let seed = crate::seed(seed)?;
        let index = account::index(generation as u64).map_err(err)?;
        let prev =
            if ipns.is_empty() { None } else { Some(verify::verify_state(&seed.pin_key(index).pin_id(), ipns, head, version, now as u64).map_err(err)?.0) };
        let core = Core::new(&seed, generation as u64, prev).map_err(err)?;
        Ok(Account { out: Outbox::new(&seed, index), seed, core, blocks: Default::default(), made: Default::default(), sent: None })
    }

    pub fn pin(&self) -> String {
        self.core.pin().to_string()
    }

    pub fn index(&self) -> u32 {
        self.core.index() as u32
    }

    /// How many versions this generation has.
    pub fn versions(&self) -> f64 {
        self.core.prev.as_ref().map_or(0, |p| p.latest_n) as f64
    }

    pub fn is_full(&self) -> bool {
        self.core.is_full()
    }

    /// Whether there is anything to publish.
    pub fn changed(&self) -> bool {
        self.core.changed()
    }

    /// Add a fetched block; its hash is checked.
    pub fn put(&mut self, cid_s: &str, bytes: Vec<u8>) -> R<()> {
        let c = crate::cid(cid_s)?;
        cids::check(&c, &bytes).map_err(err)?;
        self.blocks.insert(c, bytes);
        Ok(())
    }

    /// All that shows at once: favorites, saved links, the profile, and the
    /// files of the index, the one with the newest change first.
    pub fn top(&self) -> R<JsValue> {
        let c = &self.core;
        let favorites = with_blocks(&self.blocks, |s| c.favorites(s)?.into_iter().map(|f| row_out(f.row)).collect::<kunai_core::Result<Vec<_>>>())?;
        let saved = with_blocks(&self.blocks, |s| c.saved(s))?;
        let shards = with_blocks(&self.blocks, |s| c.shards(s))?;
        let profile = with_blocks(&self.blocks, |s| c.profile(s))?;
        let all = both(both(favorites, saved), both(shards, profile));
        answer(match all {
            Step::Need(n) => Step::Need(n),
            Step::Done(((favorites, saved), (shards, profile))) => Step::Done(TopOut {
                favorites,
                saved: saved.into_iter().map(|s| SavedOut { link: s.link, name: s.name, at: s.at, ended: s.ended }).collect(),
                live: shards.iter().map(|s| s.live).sum(),
                shards: shards.into_iter().map(|s| ShardOut { cid: s.cid().to_string(), shard: s.shard, updated: s.updated, live: s.live }).collect(),
                profile: profile.map(|p| ProfileOut { name: p.name, bio: p.bio, avatar: p.avatar, at: p.at }),
            }),
        })
    }

    /// The pins in some files of the index, removed ones left out.
    pub fn rows(&self, which: Vec<u32>) -> R<JsValue> {
        let shards = match with_blocks(&self.blocks, |s| self.core.shards(s))? {
            Step::Need(n) => return answer::<()>(Step::Need(n)),
            Step::Done(s) => s,
        };
        let (mut out, mut need) = (vec![], vec![]);
        for s in shards.iter().filter(|s| which.contains(&(s.shard as u32))) {
            let rows =
                with_blocks(&self.blocks, |src| self.core.rows(src, s)?.into_iter().filter(|r| !r.gone).map(row_out).collect::<kunai_core::Result<Vec<_>>>())?;
            match rows {
                Step::Need(n) => need.extend(n),
                Step::Done(rows) => out.push(RowsOut { shard: s.shard, rows }),
            }
        }
        answer(if need.is_empty() { Step::Done(out) } else { Step::Need(need) })
    }

    /// The first pin number that the index does not know of.
    pub fn next(&self) -> R<JsValue> {
        answer(with_blocks(&self.blocks, |s| self.core.next(s))?)
    }

    /// The profile's picture, or nothing.
    pub fn avatar(&self) -> R<JsValue> {
        answer(match with_blocks(&self.blocks, |s| self.core.avatar(s))? {
            Step::Need(n) => Step::Need(n),
            Step::Done(a) => Step::Done(a.and_then(|bytes| {
                let kind = kunai_core::lang::image_type("", &bytes)?.to_string();
                Some(PictureOut { bytes, kind })
            })),
        })
    }

    fn keep(&mut self, core: Core, made: Vec<Block>) {
        self.core = core;
        for (c, b) in made {
            self.blocks.insert(c, b.clone());
            self.made.insert(c, b);
        }
    }

    fn change(&mut self, ops: JsValue, f: impl FnOnce(&mut Core, &mut kunai_core::tree::Fetch, &[Op]) -> kunai_core::Result<Vec<Block>>) -> R<JsValue> {
        let ops: Vec<Op> = serde_wasm_bindgen::from_value(ops).map_err(err)?;
        let mut core = self.core.clone();
        match with_blocks(&self.blocks, |src| f(&mut core, src, &ops))? {
            Step::Need(n) => answer::<()>(Step::Need(n)),
            Step::Done(made) => {
                self.keep(core, made);
                js(&true)
            }
        }
    }

    /// Apply operations to what this shows. Nothing is sent.
    pub fn apply(&mut self, ops: JsValue) -> R<JsValue> {
        self.change(ops, |c, src, ops| c.apply(src, ops))
    }

    /// Apply a queue: like `apply`, but what no longer fits is left out.
    /// Returns the places in the queue of what was.
    pub fn apply_queue(&mut self, ops: JsValue) -> R<JsValue> {
        let ops: Vec<Op> = serde_wasm_bindgen::from_value(ops).map_err(err)?;
        let mut core = self.core.clone();
        match with_blocks(&self.blocks, |src| core.apply_queue(src, &ops))? {
            Step::Need(n) => answer::<()>(Step::Need(n)),
            Step::Done((made, refused)) => {
                self.keep(core, made);
                js(&refused)
            }
        }
    }

    /// Start the index over from what a scan found.
    pub fn rebuild(&mut self, found: JsValue) -> R<JsValue> {
        self.change(found, |c, src, ops| c.rebuild(src, ops))
    }

    /// Go on in the next generation, on top of its latest records (empty
    /// arrays when it has none).
    pub fn move_on(&mut self, ipns: &[u8], head: &[u8], version: &[u8], now: f64) -> R<JsValue> {
        let index = account::index(self.core.generation + 1).map_err(err)?;
        let prev = if ipns.is_empty() {
            None
        } else {
            Some(verify::verify_state(&self.seed.pin_key(index).pin_id(), ipns, head, version, now as u64).map_err(err)?.0)
        };
        match with_blocks(&self.blocks, |src| self.core.moved(src, prev))? {
            Step::Need(n) => answer::<()>(Step::Need(n)),
            Step::Done((core, made)) => {
                self.keep(core, made);
                self.out = Outbox::new(&self.seed, index);
                js(&true)
            }
        }
    }

    /// Queue the blocks that were made here and that the new version has.
    pub fn collect(&mut self) -> R<()> {
        let Some(root) = self.core.root() else { return Ok(()) };
        let mut todo = vec![root];
        while let Some(c) = todo.pop() {
            let Some(b) = self.made.remove(&c) else { continue };
            if let kunai_core::car::Links::Tree(l) | kunai_core::car::Links::Chunks(l) = kunai_core::car::links(&c, &b).map_err(err)? {
                todo.extend(l);
            }
            self.out.push((c, b));
        }
        Ok(())
    }

    pub fn pack(&mut self, max: usize) -> Vec<u32> {
        self.out.pack(max).map(|(id, n)| vec![id, n as u32]).unwrap_or_default()
    }

    pub fn command(&self, id: u32, instance: &str, now: f64) -> R<String> {
        self.out.command(id, instance, now as u64).map_err(err)
    }

    pub fn body(&self, id: u32) -> R<Vec<u8>> {
        self.out.body(id).map_err(err)
    }

    pub fn arrived(&mut self, id: u32) {
        self.out.arrived(id)
    }

    /// The signed publish of what this shows.
    pub fn publish(&mut self, now: f64) -> R<JsValue> {
        match with_blocks(&self.blocks, |src| self.core.prepare(src, now as u64))? {
            Step::Need(n) => answer::<()>(Step::Need(n)),
            Step::Done(p) => {
                self.sent = Some((p.body.ipns.clone(), p.body.head.clone(), p.body.version.clone()));
                crate::prepared(p)
            }
        }
    }

    /// The instance took what `publish` prepared: go on from it. Returns
    /// the records, to keep.
    pub fn published(&mut self, now: f64) -> R<JsValue> {
        let (ipns, head, version) = self.sent.take().ok_or_else(|| err("nothing was published"))?;
        let state = verify::verify_state(&self.core.pin(), &ipns, &head, &version, now as u64).map_err(err)?.0;
        self.core = Core::new(&self.seed, self.core.generation, Some(state)).map_err(err)?;
        self.made.clear();
        js(&RecordsOut { generation: self.core.generation, ipns, head, version })
    }
}

#[cfg(test)]
mod tests {
    /// The CLI names kinds with kunai-core's rule, the page with the
    /// renderer's: they are one rule.
    #[test]
    fn one_rule_for_kinds() {
        for name in ["", "a", "a.csv", "a.TSV", "a.html", "a.rs", "a.md"] {
            for lang in ["", "text", "markdown", "html", "rust", "json", "csv"] {
                assert_eq!(kunai_core::lang::kind_of(name, lang), kunai_render::kind_of(name, lang).as_str(), "{name:?} {lang:?}");
            }
        }
    }
}
