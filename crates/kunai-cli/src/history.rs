//! Walking a pin's history back from any number of versions, over all their
//! parents (SPEC.md, "History as a graph"). Every record is checked against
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

/// Versions read ahead at most.
const AHEAD: usize = 256;

/// Versions come out newest first, each once, each after every version met
/// that has it as a parent.
pub struct Walk<'a> {
    blocks: &'a dyn Blocks,
    pin: PinId,
    /// Whether the body of each version will be asked for too.
    bodies: bool,
    queue: BinaryHeap<(u64, Cid)>,
    seen: HashSet<Cid>,
    /// Records checked and not handed out yet.
    records: HashMap<Cid, VersionRecord>,
    /// Blocks read ahead. `None`: the source does not have it.
    ahead: HashMap<Cid, Option<Vec<u8>>>,
    left: usize,
    window: usize,
}

impl<'a> Walk<'a> {
    pub fn new(blocks: &'a dyn Blocks, pin: PinId, bodies: bool) -> Self {
        // A walk of a few versions reads none too many; then more and more.
        Walk {
            blocks,
            pin,
            bodies,
            queue: Default::default(),
            seen: Default::default(),
            records: Default::default(),
            ahead: Default::default(),
            left: 2,
            window: 8,
        }
    }

    /// A block, from what was read ahead if it is there.
    pub fn block(&mut self, cid: &Cid) -> Result<Option<Vec<u8>>> {
        match self.ahead.remove(cid) {
            Some(b) => Ok(b),
            None => self.blocks.block(cid),
        }
    }

    /// The record of a version, checked.
    pub fn record(&mut self, cid: &Cid) -> Result<VersionRecord> {
        if let Some(r) = self.records.get(cid) {
            return Ok(r.clone());
        }
        let bytes = self.block(cid)?.ok_or_else(|| anyhow!("version {cid} is missing on {}", self.blocks.describe()))?;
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

    /// Walk from this version too.
    pub fn from(&mut self, cid: Cid) -> Result<()> {
        if self.seen.insert(cid) {
            let n = self.record(&cid)?.n;
            self.queue.push((n, cid));
        }
        Ok(())
    }

    /// The newest version that is left.
    pub fn step(&mut self) -> Result<Option<(Cid, VersionRecord)>> {
        let Some((n, cid)) = self.queue.pop() else { return Ok(None) };
        let rec = self.record(&cid)?;
        self.records.remove(&cid);
        if self.left == 0 && self.window > 0 {
            // What was read ahead and not used is not on the way.
            self.ahead.clear();
            (self.left, self.window) = if self.read_ahead(n, self.window) { (self.window, (self.window * 2).min(AHEAD)) } else { (0, 0) };
        }
        self.left = self.left.saturating_sub(1);
        Ok(Some((cid, rec)))
    }

    /// Read the versions before number `n` side by side: each names the ones
    /// before it, so alone a walk waits a round trip for every version
    /// (D259). What fails here is asked for again, and then says why.
    fn read_ahead(&mut self, n: u64, limit: usize) -> bool {
        let Some(list) = self.blocks.versions(&self.pin, n, limit) else { return false };
        let take = if self.bodies { 2 } else { 1 };
        let mut cids: HashSet<Cid> = list.iter().flat_map(|v| v.iter().take(take)).filter(|c| !self.records.contains_key(c)).copied().collect();
        let any = !cids.is_empty();
        // In one stream; what it leaves out, one by one.
        if cids.len() > 8 {
            self.ahead = self.blocks.records(&list, self.bodies).into_iter().map(|(c, b)| (c, Some(b))).collect();
            cids.retain(|c| !self.ahead.contains_key(c));
        }
        self.ahead.extend(read_all(self.blocks, &cids.into_iter().collect::<Vec<_>>()));
        any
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
