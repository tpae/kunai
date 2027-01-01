//! Walking a pin's history back from any number of versions, over all their
//! parents (docs/protocol.md, "History as a graph"). Every record is checked against
//! its CID and the pin's key, and every step against the record that names
//! it. The instance's own list of versions says only what to read ahead.

use crate::remote_helper::fetch::CONCURRENCY;
use crate::remote_helper::remote::Blocks;
use anyhow::{Result, anyhow};
use kunai_core::cids::Cid;
use kunai_core::git::Oid;
use kunai_core::pinid::PinId;
use kunai_core::records::VersionRecord;
use kunai_core::verify;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Versions in one list of the instance, those read ahead of a walk at once,
/// and how far it is read ahead, at most.
const LIST: usize = 256;
const WINDOW: usize = 1024;
const AHEAD: u64 = 2048;

/// Versions come out newest first, each once, each after every version met
/// that has it as a parent.
pub struct Walk<'a> {
    blocks: &'a dyn Blocks,
    pin: PinId,
    /// Whether it will be asked if the body of each version is there.
    bodies: bool,
    queue: BinaryHeap<(u64, Cid)>,
    seen: HashSet<Cid>,
    /// Records checked and not handed out yet.
    records: HashMap<Cid, VersionRecord>,
    /// Bodies that came with what was read ahead, and the lowest number of a
    /// version that has each: a merge often has the root of its parent.
    there: HashMap<Cid, u64>,
    /// Records read ahead since [`Walk::news`].
    news: Vec<(Cid, VersionRecord)>,
    steps: u64,
    /// Every version from this number on was read ahead.
    low: u64,
    window: usize,
}

impl<'a> Walk<'a> {
    pub fn new(blocks: &'a dyn Blocks, pin: PinId, bodies: bool) -> Self {
        Walk {
            blocks,
            pin,
            bodies,
            queue: Default::default(),
            seen: Default::default(),
            records: Default::default(),
            there: Default::default(),
            news: vec![],
            steps: 0,
            low: u64::MAX,
            window: 8,
        }
    }

    /// Read far ahead from the start: all of the history is wanted.
    pub fn far_ahead(&mut self) {
        self.steps = AHEAD;
        self.window = WINDOW;
    }

    /// Whether the source has the body of a version: its root tree, or its
    /// content.
    pub fn body(&mut self, v: &VersionRecord) -> Result<bool> {
        let cid = v.body_cid();
        Ok(self.there.contains_key(&cid) || self.blocks.block(&cid)?.is_some())
    }

    /// The record of a version, checked.
    pub fn record(&mut self, cid: &Cid) -> Result<VersionRecord> {
        if let Some(r) = self.records.get(cid) {
            return Ok(r.clone());
        }
        let bytes = self.blocks.block(cid)?.ok_or_else(|| anyhow!("version {cid} is missing on {}", self.blocks.describe()))?;
        let rec = verify::verify_version(&self.pin, cid, &bytes)?;
        self.records.insert(*cid, rec.clone());
        Ok(rec)
    }

    /// The records of all parents of `v`, in order, each checked to be one.
    pub fn parents(&mut self, v: &VersionRecord) -> Result<Vec<(Cid, VersionRecord)>> {
        v.all_parents()
            .copied()
            .collect::<Vec<_>>()
            .into_iter()
            .map(|c| {
                let p = self.record(&c)?;
                verify::verify_link(v, &c, &p)?;
                Ok((c, p))
            })
            .collect()
    }

    /// Read these versions together, as far as they are not here. One that
    /// cannot be read is asked for again when the walk needs it.
    pub fn bring(&mut self, cids: &[Cid]) {
        if cids.len() < 2 {
            return;
        }
        let new: HashSet<Cid> = cids.iter().filter(|c| !self.records.contains_key(c)).copied().collect();
        let bodies = std::mem::replace(&mut self.bodies, false);
        let read = self.take(&new.into_iter().map(|c| [c, c]).collect::<Vec<_>>());
        self.bodies = bodies;
        if bodies {
            self.take(&read.iter().map(|(c, r)| [*c, r.body_cid()]).collect::<Vec<_>>());
        }
    }

    /// Walk from this version too.
    pub fn from(&mut self, cid: Cid) -> Result<()> {
        if self.seen.insert(cid) {
            let n = self.record(&cid)?.n;
            self.queue.push((n, cid));
        }
        Ok(())
    }

    /// Records checked before the walk came to them, each handed out here
    /// once: for work that is quicker on many at a time. Not all of them are
    /// on the way.
    pub fn news(&mut self) -> Vec<(Cid, VersionRecord)> {
        std::mem::take(&mut self.news)
    }

    /// The newest version that is left.
    pub fn step(&mut self) -> Result<Option<(Cid, VersionRecord)>> {
        let Some((n, cid)) = self.queue.pop() else { return Ok(None) };
        let rec = self.record(&cid)?;
        self.records.remove(&cid);
        self.steps += 1;
        // A walk of a few versions reads none too many; then as far ahead as
        // it has come, so that a merge finds the older side there too.
        if self.steps > 2 {
            while self.window > 0 && self.low.min(n) > n.saturating_sub(self.steps.min(AHEAD)) {
                self.read_ahead(n);
            }
        }
        Ok(Some((cid, rec)))
    }

    /// Read and check these versions, given with their bodies. Returns those
    /// that could be read.
    fn take(&mut self, list: &[[Cid; 2]]) -> Vec<(Cid, VersionRecord)> {
        let mut got = if list.len() > 4 { self.blocks.records(list, self.bodies) } else { HashMap::new() };
        let missing: Vec<Cid> = list
            .iter()
            .flat_map(|v| &v[..if self.bodies { 2 } else { 1 }])
            .filter(|c| !got.contains_key(c) && !self.records.contains_key(c))
            .copied()
            .collect();
        got.extend(read_all(self.blocks, &missing).into_iter().filter_map(|(c, b)| Some((c, b?))));
        let read = crate::par::map(list, |[cid, _]| match self.records.get(cid) {
            Some(r) => Some(r.clone()),
            None => verify::verify_version(&self.pin, cid, got.get(cid)?).ok(),
        });
        let mut out = vec![];
        for ([cid, _], rec) in list.iter().zip(read) {
            let Some(rec) = rec else { continue };
            if got.contains_key(&rec.body_cid()) {
                self.there.entry(rec.body_cid()).and_modify(|n| *n = rec.n.min(*n)).or_insert(rec.n);
            }
            if self.records.insert(*cid, rec.clone()).is_none() {
                self.news.push((*cid, rec.clone()));
            }
            out.push((*cid, rec));
        }
        out
    }

    /// Read the next versions side by side: each names the ones before it,
    /// so alone a walk waits a round trip for every version. What
    /// fails here is asked for again, and then says why.
    fn read_ahead(&mut self, n: u64) {
        // No version left has a number above the one the walk is at.
        self.records.retain(|_, r| r.n <= n);
        self.there.retain(|_, m| *m <= n);
        self.news.clear();
        let before = self.low.min(n);
        let window = std::mem::replace(&mut self.window, 0);
        // Lists after the first are asked for beside it: numbers have no gaps,
        // or few. Where they have, two lists overlap.
        let starts: Vec<u64> = (0..window.div_ceil(LIST) as u64).map(|i| before.saturating_sub(i * LIST as u64)).filter(|b| *b > 1).collect();
        let mut lists = crate::par::map(&starts, |b| self.blocks.versions(&self.pin, *b, window.min(LIST)));
        if lists.first().is_none_or(Option::is_none) {
            return;
        }
        let mut once = HashSet::new();
        let list: Vec<[Cid; 2]> = lists.iter_mut().filter_map(Option::take).flatten().filter(|v| once.insert(v[0])).collect();
        for (_, rec) in self.take(&list).iter().filter(|(_, r)| r.n < before) {
            self.low = self.low.min(rec.n);
        }
        // What a merge brings in may have begun long before: those are read
        // together too, not each when the walk comes to its merge.
        let far: Vec<Cid> = self.news.iter().flat_map(|(_, r)| r.all_parents()).copied().collect();
        self.bring(&far);
        // A list that leads nowhere is not asked for again.
        if self.low < before && self.low > 1 {
            self.window = if window < LIST { window * 2 } else { WINDOW };
        }
    }
}

/// Blocks read side by side. One that cannot be read is left out.
pub fn read_all(blocks: &dyn Blocks, cids: &[Cid]) -> HashMap<Cid, Option<Vec<u8>>> {
    let (next, out) = (AtomicUsize::new(0), Mutex::new(HashMap::new()));
    std::thread::scope(|sc| {
        for _ in 0..CONCURRENCY.min(cids.len()) {
            sc.spawn(|| {
                while let Some(c) = cids.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if let Ok(b) = blocks.block(c) {
                        out.lock().unwrap().insert(*c, b);
                    }
                }
            });
        }
    });
    out.into_inner().unwrap()
}

/// Which version a commit is, as this clone remembers it:
/// `$GIT_DIR/kunai/<pin>`. A hint: whoever uses a line reads the signed
/// version and checks that it is that commit.
#[derive(Default)]
pub struct Remembered {
    path: PathBuf,
    map: HashMap<Oid, Cid>,
    new: Vec<(Oid, Cid)>,
}

impl Remembered {
    pub fn open(pin: &PinId) -> Self {
        let path = crate::remote_helper::pack::git_dir().join("kunai").join(pin.to_string());
        let mut map = HashMap::new();
        for l in std::fs::read_to_string(&path).unwrap_or_default().lines() {
            if let Some((o, c)) = l.split_once(' ')
                && let (Some(o), Ok(c)) = (kunai_core::git::parse_oid(o), kunai_core::cids::parse(c))
            {
                map.insert(o, c);
            }
        }
        Remembered { path, map, new: vec![] }
    }
    pub fn get(&self, commit: &Oid) -> Option<Cid> {
        self.map.get(commit).copied()
    }
    pub fn add(&mut self, commit: Oid, cid: Cid) {
        if self.map.insert(commit, cid) != Some(cid) {
            self.new.push((commit, cid));
        }
    }
    pub fn forget(&mut self, commit: &Oid) {
        self.map.remove(commit);
    }
    /// Append what is new. Not being able to costs time later, nothing else.
    pub fn save(&mut self) {
        use std::io::Write;
        if self.new.is_empty() {
            return;
        }
        let text: String = std::mem::take(&mut self.new).iter().map(|(o, c)| format!("{} {c}\n", kunai_core::git::hex(o))).collect();
        let r = std::fs::create_dir_all(self.path.parent().expect("a file in a folder"))
            .and_then(|()| std::fs::OpenOptions::new().create(true).append(true).open(&self.path))
            .and_then(|mut f| f.write_all(text.as_bytes()));
        if let Err(e) = r {
            eprintln!("kunai: cannot remember the versions in {}: {e}", self.path.display());
        }
    }
}
