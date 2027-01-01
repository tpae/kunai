//! The account pin as this machine keeps it (docs/protocol.md, "The account pin").
//! A command changes a pin first. Then it notes here which pin that was,
//! and brings the account pin up to date; when that fails, the note stays
//! and the next command tries again.

use crate::{Instance, PublishError, config_dir, now, par, private, repo, write_secret};
use anyhow::{Context, Result, anyhow, bail};
use kunai_core::account::{self, Account, Op, Row, Shard};
use kunai_core::cids::{self, Cid};
use kunai_core::fetch::{self, Source};
use kunai_core::keys::Seed;
use kunai_core::pinid::PinId;
use kunai_core::{build, lang};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

/// Unused pin numbers in a row after which a scan stops.
const GAP: u64 = 20;
const AT_ONCE: u64 = 16;

// ------------------------------------------------------- what is kept here

/// One file for each key and instance.
#[derive(Serialize, Deserialize, Default)]
struct State {
    /// The generation of the account pin seen last.
    #[serde(default)]
    generation: u64,
    /// Whether there was an account pin: if it is gone, it is found again.
    #[serde(default)]
    known: bool,
    /// The first number the list knows nothing of.
    #[serde(default)]
    next: u64,
    /// Pins that changed since the account pin was written.
    #[serde(default)]
    dirty: BTreeSet<u64>,
    /// The agents that were in the account pin when it was last read.
    #[serde(default)]
    agents: BTreeSet<String>,
}

struct Kept {
    path: PathBuf,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn id_of(seed: &Seed) -> String {
    hex(&cids::sha256(seed.profile_key().pin_id().to_string().as_bytes())[..8])
}

impl Kept {
    fn of(inst: &Instance, seed: &Seed) -> Self {
        let name = hex(&cids::sha256(inst.base.as_bytes())[..4]);
        Kept { path: config_dir().join(format!("account-{}-{name}.json", id_of(seed))) }
    }

    fn read(&self) -> State {
        std::fs::read_to_string(&self.path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    /// Change the file, one process at a time.
    fn change(&self, f: impl FnOnce(&mut State)) -> Result<State> {
        private::dir(&config_dir())?;
        let lock = private::options().create(true).truncate(true).open(self.path.with_extension("lock"))?;
        lock.lock()?;
        let mut s = self.read();
        f(&mut s);
        private::write(&self.path, &serde_json::to_string(&s)?)?;
        Ok(s)
    }
}

fn made_here(seed: &Seed) -> PathBuf {
    config_dir().join(format!("made-{}", id_of(seed)))
}

/// A key was just made on this machine: there is nothing to look for.
pub(crate) fn remember_made(seed: &Seed) {
    let _ = write_secret(&made_here(seed), "this key was made here");
}

/// The highest pin number any list on this machine told of.
pub(crate) fn known_next(seed: &Seed) -> u64 {
    let ours = format!("account-{}-", id_of(seed));
    let all = std::fs::read_dir(config_dir()).into_iter().flatten().flatten();
    all.filter(|e| e.file_name().to_string_lossy().starts_with(&ours) && e.path().extension().is_some_and(|x| x == "json"))
        .map(|e| Kept { path: e.path() }.read().next)
        .max()
        .unwrap_or(0)
}

// -------------------------------------------------------------- the pin

/// The account pin with this machine's changes applied, and the blocks it
/// was read from.
pub struct Book<'a> {
    inst: &'a Instance,
    seed: &'a Seed,
    core: Account,
    blocks: HashMap<Cid, Vec<u8>>,
    made: HashMap<Cid, Vec<u8>>,
    /// The pins whose rows were brought up to date.
    done: BTreeSet<u64>,
}

/// When to ask the instance for every pin a key can have.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Never,
    /// When the list is missing or broken.
    Lost,
    Always,
}

/// What the instance has of the account pin.
enum Newest {
    Never,
    Removed,
    At(Box<kunai_core::verify::PinState>),
}

fn newest(inst: &Instance, seed: &Seed, generation: u64) -> Result<Newest> {
    let pin = seed.pin_key(account::index(generation)?).pin_id();
    let r = inst.get_paced(&format!("/api/v1/pins/{pin}"))?;
    match r.status().as_u16() {
        404 => return Ok(Newest::Never),
        410 => return Ok(Newest::Removed),
        200 => {}
        s => bail!("reading the list of your pins: the instance answered {s}"),
    }
    if crate::pace::json(r)?["removed"] == true {
        return Ok(Newest::Removed);
    }
    Ok(Newest::At(Box::new(fetch::latest(inst, &pin, now())?.0)))
}

/// The row of pin `i` as the instance has it; `None` for a number never
/// used.
fn describe(inst: &Instance, seed: &Seed, i: u64) -> Result<Option<Op>> {
    let pin = seed.pin_key(i).pin_id();
    let r = inst.get_paced(&format!("/api/v1/pins/{pin}"))?;
    let status = r.status().as_u16();
    let info: serde_json::Value = match status {
        404 => return Ok(None),
        410 => return Ok(Some(Op::Gone { i })),
        451 => return Ok(Some(Op::Put { row: Row::new(seed, i, "", "text", 0, 1, 0, 0) })),
        200 => crate::pace::json(r)?,
        s => bail!("looking for your pins: the instance answered {s}"),
    };
    if info["removed"] == true {
        return Ok(Some(Op::Gone { i }));
    }
    let n = |k: &str| info[k].as_u64().unwrap_or(0);
    let mut row = Row::new(seed, i, "", "text", 0, n("latest"), n("created"), n("updated"));
    // That of the default branch, or the newest that remains.
    let there: Vec<_> = info["versions"].as_array().into_iter().flatten().filter(|v| v["removed"] != true && v["denied"] != true).collect();
    let newest = there.iter().find(|v| v["n"] == info["latest"]).or(there.first());
    // The head has the names, and brings the record of the default version.
    let names = if info["names"].as_u64().is_some_and(|n| n > 0) { crate::names::read_own(inst, seed, &pin, i).ok() } else { None };
    let read = |cid: &str| -> Result<(String, &'static str, u64)> {
        let cid = cids::parse(cid)?;
        let record = match &names {
            Some((s, _)) if s.version == cid => s.record.clone(),
            _ => kunai_core::verify::verify_version(&pin, &cid, &inst.block(&cid)?)?,
        };
        let access = kunai_core::access::Access::Owner { seed: seed.clone(), index: i };
        let meta = access.meta(&record)?.ok_or_else(|| anyhow!("the name does not open"))?;
        let top = access.top(&mut |c| inst.block(c), &record)?.ok_or_else(|| anyhow!("the content does not open"))?;
        let name = meta.title.unwrap_or_default();
        let kind = if record.is_tree() { "folder" } else { lang::kind_of(&name, meta.lang.as_deref().unwrap_or("")) };
        Ok((name, kind, top.entry.size))
    };
    // One that does not open is listed without a name.
    if let Some(Ok((name, kind, size))) = newest.and_then(|v| v["cid"].as_str()).map(read) {
        row = Row::new(seed, i, &name, kind, size, row.n, row.created, row.updated);
    }
    if row.kind == "folder"
        && let Some((_, names)) = &names
    {
        (row.branches, row.tags) = (names.branches().count() as u64, names.tags().count() as u64);
    }
    Ok(Some(Op::Put { row }))
}

/// Ask for pins 0, 1, 2, ... until `GAP` in a row were never used.
fn scan(inst: &Instance, seed: &Seed) -> Result<Vec<Op>> {
    let (mut out, mut unused, mut i) = (vec![], 0, 0);
    while unused < GAP {
        let some: Vec<u64> = (i..i + AT_ONCE).collect();
        for op in par::map(&some, |i| describe(inst, seed, *i)) {
            match op? {
                Some(op) => {
                    unused = 0;
                    out.push(op);
                }
                None => unused += 1,
            }
        }
        i += AT_ONCE;
    }
    Ok(out)
}

impl<'a> Book<'a> {
    /// The account pin as the instance has it, with this machine's changes
    /// applied. A missing or broken one is found again from the seed, as
    /// `look` allows.
    pub fn open(inst: &'a Instance, seed: &'a Seed, look: Look) -> Result<Self> {
        Self::open_with(inst, seed, look, &[])
    }

    /// [`Book::open`], with these changes too.
    fn open_with(inst: &'a Instance, seed: &'a Seed, look: Look, more: &[Op]) -> Result<Self> {
        let kept = Kept::of(inst, seed);
        let state = kept.read();
        let mut generation = state.generation;
        let prev = loop {
            match newest(inst, seed, generation)? {
                Newest::Removed => generation += 1,
                Newest::Never => break None,
                Newest::At(p) => break Some(*p),
            }
        };
        let missing = prev.is_none() && (state.known || !made_here(seed).exists());
        let core = Account::new(seed, generation, prev)?;
        let mut b = Book { inst, seed, core, blocks: HashMap::new(), made: HashMap::new(), done: BTreeSet::new() };
        let broken = match b.load() {
            Ok(()) => false,
            Err(e) if e.downcast_ref::<kunai_core::Error>().is_some_and(account::is_newer) => return Err(e),
            // A block that cannot be fetched now may be there later.
            Err(e) if e.downcast_ref::<Unreachable>().is_some() => return Err(e),
            Err(_) => true,
        };
        if (missing || broken) && look == Look::Never {
            bail!("there is no list of your pins on {}", inst.base);
        }
        if look == Look::Always || missing || broken {
            if broken {
                eprintln!("the list of your pins on {} is broken", inst.base);
            }
            eprintln!("looking for your pins on {} ...", inst.base);
            let found = scan(inst, seed)?;
            let made = b.with(|core, src| core.rebuild(src, &found))?;
            b.keep(made);
        }
        let dirty: Vec<u64> = state.dirty.iter().copied().collect();
        let ops = par::map(&dirty, |i| describe(inst, seed, *i)).into_iter().collect::<Result<Vec<_>>>()?;
        let ops: Vec<Op> = ops.into_iter().flatten().chain(more.iter().cloned()).collect();
        let made = b.with(|core, src| core.apply(src, &ops))?;
        b.keep(made);
        b.done = state.dirty;
        Ok(b)
    }

    /// Run something over the blocks that are here, fetching the others.
    fn with<T>(&mut self, f: impl FnOnce(&mut Account, &mut kunai_core::tree::Fetch) -> kunai_core::Result<T>) -> Result<T> {
        let (inst, made, blocks) = (self.inst, &self.made, &mut self.blocks);
        let mut out_of_reach = None;
        let mut src = |c: &Cid| {
            if let Some(b) = made.get(c).or_else(|| blocks.get(c)) {
                return Ok(b.clone());
            }
            let b = inst.block(c).inspect_err(|e| {
                if !e.to_string().contains("404") {
                    out_of_reach = Some(e.to_string());
                }
            })?;
            blocks.insert(*c, b.clone());
            Ok(b)
        };
        let r = f(&mut self.core, &mut src);
        r.map_err(|e| match out_of_reach {
            Some(why) => Unreachable(why).into(),
            None => e.into(),
        })
    }

    fn keep(&mut self, made: Vec<(Cid, Vec<u8>)>) {
        self.made.extend(made);
    }

    /// Read every small file, to know that it opens.
    fn load(&mut self) -> Result<()> {
        self.with(|c, src| {
            c.favorites(src)?;
            c.saved(src)?;
            c.agents(src)?;
            c.profile(src)?;
            c.next(src).map(|_| ())
        })
    }

    /// Every pin, the one that changed last first.
    pub fn rows(&mut self) -> Result<Vec<Row>> {
        let shards: Vec<Shard> = self.with(|c, src| c.shards(src))?;
        let need: Vec<Cid> = shards.iter().map(Shard::cid).filter(|c| !self.made.contains_key(c) && !self.blocks.contains_key(c)).collect();
        self.blocks.extend(self.inst.getter().all(&need)?);
        let mut out = vec![];
        for s in &shards {
            out.extend(self.with(|c, src| c.rows(src, s))?.into_iter().filter(|r| !r.gone));
        }
        out.sort_by_key(|r| std::cmp::Reverse((r.updated, r.i)));
        Ok(out)
    }

    /// The numbers of the starred pins, the last one starred first.
    pub fn favorites(&mut self) -> Result<Vec<u64>> {
        Ok(self.with(|c, src| c.favorites(src))?.into_iter().map(|f| f.row.i).collect())
    }

    /// The agents that got a seed of this key's.
    pub fn agents(&mut self) -> Result<Vec<account::Agent>> {
        self.with(|c, src| c.agents(src))
    }

    /// Publish what changed. `Ok(false)`: another device was first.
    fn publish(&mut self) -> Result<bool> {
        let (inst, seed) = (self.inst, self.seed);
        let old = self.core.is_full().then_some(self.core.index());
        if self.core.changed() {
            if old.is_some() {
                let prev = match newest(inst, seed, self.core.generation + 1)? {
                    Newest::At(p) => Some(*p),
                    _ => None,
                };
                let (next, made) = self.with(|c, src| c.moved(src, prev))?;
                self.core = next;
                self.keep(made);
            }
            let index = self.core.index();
            // Only blocks made here, and only those of this version.
            let mut need: Vec<Cid> = vec![];
            let mut todo: Vec<Cid> = self.core.root().into_iter().collect();
            while let Some(c) = todo.pop() {
                if let Some(b) = self.made.get(&c).filter(|_| !need.contains(&c)) {
                    todo.extend(kunai_core::tree::links_of(&c, b));
                    need.push(c);
                }
            }
            if self.core.prev.is_none()
                && let Err(e) = inst.claim(seed, index, "claim")
            {
                // An instance from before does not know this. It removes nothing either.
                eprintln!("the list of your pins could not be marked as kept: {e:#}");
            }
            let limits = serde_json::json!({ "transfer": { "stage_car_blocks": 4096 } });
            repo::stage_all(inst, seed, index, &need, &self.made, &limits, &|_, _, _, _| {})?;
            let p = self.with(|c, src| c.prepare(src, now()))?;
            match inst.publish(&p) {
                Ok(a) => {
                    inst.record_seq(&p.pin, p.seq);
                    if !a["unclaimed"].is_null() {
                        inst.claim(seed, index, "claim")?;
                    }
                }
                Err(PublishError::Conflict(_)) => return Ok(false),
                Err(PublishError::Other(e)) => return Err(e),
            }
            if let Some(old) = old {
                inst.unpin(build::prepare_unpin(seed, old, &inst.base, None, now())?.encode())?;
            }
            self.trim(p.n)?;
        }
        let next = self.with(|c, src| c.next(src))?;
        let agents = self.agents()?;
        let known = self.core.prev.is_some() || self.core.changed();
        Kept::of(inst, seed).change(|s| {
            s.generation = self.core.generation;
            s.known = known;
            s.next = s.next.max(next);
            s.dirty.retain(|i| !self.done.contains(i));
            s.agents = agents.into_iter().map(|a| a.name).collect();
        })?;
        Ok(true)
    }

    /// Unpin versions older than the newest few.
    fn trim(&self, n: u64) -> Result<()> {
        if n <= account::KEEP {
            return Ok(());
        }
        let info = self.inst.pin_info(&self.core.pin())?;
        let old = info["versions"].as_array().into_iter().flatten().filter(|v| v["removed"] != true && v["n"].as_u64().is_some_and(|x| x + account::KEEP <= n));
        for v in old.take(8) {
            let cid = cids::parse(v["cid"].as_str().unwrap_or_default())?;
            self.inst.unpin(build::prepare_unpin(self.seed, self.core.index(), &self.inst.base, Some(cid), now())?.encode())?;
        }
        Ok(())
    }
}

/// The instance did not give a block that it may have.
#[derive(Debug)]
struct Unreachable(String);
impl std::fmt::Display for Unreachable {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Unreachable {}

// ------------------------------------------------------------ for commands

/// Open the account pin and publish what this machine changed. Returns it
/// as it is with the changes, and why they are only here if they are.
pub fn sync<'a>(inst: &'a Instance, seed: &'a Seed, look: Look) -> Result<(Book<'a>, Option<anyhow::Error>)> {
    sync_with(inst, seed, look, &[])
}

fn sync_with<'a>(inst: &'a Instance, seed: &'a Seed, look: Look, more: &[Op]) -> Result<(Book<'a>, Option<anyhow::Error>)> {
    for _ in 0..8 {
        let mut b = Book::open_with(inst, seed, look, more)?;
        match b.publish() {
            Ok(true) => return Ok((b, None)),
            Ok(false) => continue,
            Err(e) => return Ok((b, Some(e))),
        }
    }
    bail!("other devices keep changing it")
}

/// The agents that have a seed of this one.
pub(crate) fn agents(inst: &Instance, seed: &Seed) -> Result<Vec<account::Agent>> {
    sync(inst, seed, Look::Lost)?.0.agents()
}

/// Whether this machine has seen that agent in the account pin. It asks nothing.
pub(crate) fn knows_agent(inst: &Instance, seed: &Seed, name: &str) -> bool {
    Kept::of(inst, seed).read().agents.contains(name)
}

/// Put an agent in the account pin. Unlike a pin's row, it is not left for
/// later: nothing else tells of it.
pub(crate) fn add_agent(inst: &Instance, seed: &Seed, name: &str) -> Result<()> {
    match sync_with(inst, seed, Look::Lost, &[Op::Agent { name: name.into(), at: now() }])? {
        (_, Some(e)) => Err(e),
        _ => Ok(()),
    }
}

/// Remember that pin `index` changed, for the next `sync`.
pub fn note(base: &str, seed: &Seed, index: u64) -> Result<()> {
    Kept::of(&Instance::new(base), seed).change(|s| _ = s.dirty.insert(index)).map(drop)
}

/// Pin `index` of this seed changed. It is out already: this never fails,
/// and says what it could not do.
pub fn changed(base: &str, seed: &Seed, index: u64) {
    let inst = Instance::new(base).with_fresh(crate::Fresh::new(crate::SeenSeqs::default_store(), false)).impatient();
    let late = |e: &anyhow::Error| eprintln!("the list of pins in your account is not up to date yet ({e:#}); the next command tries again");
    if let Err(e) = note(base, seed, index) {
        return late(&e);
    }
    match sync(&inst, seed, Look::Lost) {
        Ok((_, None)) => {}
        Ok((_, Some(e))) | Err(e) => late(&e),
    }
}

/// [`changed`], for a pin by its ID.
pub fn pin_changed(base: &str, seed: &Seed, pin: &PinId) {
    if let Ok(i) = crate::index_of(seed, pin) {
        changed(base, seed, i);
    }
}

/// The number for a new pin when the one this machine would take is used:
/// what the list says, which other devices keep too.
pub(crate) fn next(inst: &Instance, seed: &Seed) -> Option<u64> {
    let mut b = Book::open(inst, seed, Look::Never).ok()?;
    b.with(|c, src| c.next(src)).ok()
}

/// Make sure this machine knows the number of a pin of this seed, asking
/// the account pin when it is a high one.
pub(crate) fn learn(inst: &Instance, seed: &Seed, pin: &PinId) {
    if crate::index_of(seed, pin).is_err()
        && let Some(next) = next(inst, seed)
    {
        let _ = Kept::of(inst, seed).change(|s| s.next = s.next.max(next));
    }
}

/// The account pin this machine uses.
pub fn pin(inst: &Instance, seed: &Seed) -> PinId {
    seed.pin_key(account::FIRST - Kept::of(inst, seed).read().generation).pin_id()
}

/// Refuse what would break the account pin.
pub fn not_account(seed: &Seed, pin: &PinId) -> Result<()> {
    if account::generation_of(seed, pin).is_some() {
        bail!("{pin} is your account pin: it holds the list of your pins, and only kunai itself changes it");
    }
    Ok(())
}

/// What `kunai pins` prints of one pin.
#[derive(Serialize)]
pub struct Listed {
    pub pin: String,
    pub address: String,
    pub index: u64,
    pub name: String,
    pub kind: String,
    pub size: u64,
    pub n: u64,
    pub created: u64,
    pub updated: u64,
    pub favorite: bool,
}

pub fn list(b: &mut Book, base: &str, words: &str, favorites: bool) -> Result<Vec<Listed>> {
    let stars = b.favorites().context("reading favorites")?;
    let words: Vec<String> = words.to_lowercase().split_whitespace().map(Into::into).collect();
    let mut out = vec![];
    for r in b.rows()? {
        let favorite = stars.contains(&r.i);
        let name = r.name.to_lowercase();
        if (favorites && !favorite) || !words.iter().all(|w| name.contains(w)) {
            continue;
        }
        let pin = r.pin_id()?;
        let address = kunai_core::links::format(base, &kunai_core::links::Target::Latest(pin));
        out.push(Listed {
            pin: pin.to_string(),
            address,
            index: r.i,
            name: r.name,
            kind: r.kind,
            size: r.size,
            n: r.n,
            created: r.created,
            updated: r.updated,
            favorite,
        });
    }
    Ok(out)
}
