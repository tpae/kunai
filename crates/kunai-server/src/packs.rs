//! Small blocks, many to an object (docs/architecture.md, "Packs"). In a bucket every
//! request costs a round trip, and a repository has thousands of blocks of a
//! few hundred bytes. Those that arrive together are written as one object
//! under `packs/`: a CARv1 stream, so that a pack says by itself what is in
//! it. The index has a row for each block in one (`packed`) and one for each
//! pack (`packs`). Nobody outside sees packs: a block is asked for by its
//! hash, and the server cuts it out.
//!
//! The row is what makes a block be there. Written after the pack is stored
//! and before anybody is told; deleted at once when the block goes, so it is
//! not served from then on. Its bytes go when the pack is written again
//! without them ([`Store::sweep`]), or with the pack when nothing else is in it.
//!
//! A pack is named in the index before it is written. Cut short anywhere, this
//! leaves an object that the index knows and nothing uses, which the next
//! sweep deletes; or one that the index does not know, if it was lost or is
//! older, which `fsck`, `restore` and `reindex` take in ([`Store::adopt`]).

use crate::db::Db;
use crate::store::Store;
use anyhow::{Context, Result, bail};
use bytes::Bytes;
use futures::{StreamExt, TryStreamExt};
use kunai_core::car;
use kunai_core::cids::{self, Cid};
use object_store::path::Path;
use object_store::{ObjectStoreExt, PutPayload};
use rusqlite::{OptionalExtension, params};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

/// A larger block is an object of its own, which the store can serve.
pub const SMALL: usize = 64 << 10;
/// Fewer small blocks than this are not worth a pack.
pub const FEW: usize = 4;
/// Bytes in a pack. Writing one again reads and writes no more than this.
pub const PACK: usize = 4 << 20;
/// A pack that blocks were removed from is written again after this long, so
/// that removals which come one after the other cost one rewrite...
pub const SETTLE: u64 = 60;
/// ...and a server that is up has done it within this. `kunai_packs_oldest_seconds`
/// is what an operator watches.
pub const BOUND: u64 = 3600;
/// A pack that was named and not finished by then never will be.
const UNFINISHED: u64 = 3600;
/// Whole packs kept in memory for reads that follow each other.
const KEPT: usize = 32 << 20;

/// Where a block is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct At {
    pub pack: String,
    pub from: u64,
    pub len: u64,
}

pub(crate) fn path(pack: &str) -> Path {
    Path::from(format!("packs/{pack}"))
}

/// Packs read a moment ago, the latest at the end.
#[derive(Default)]
pub struct Kept {
    packs: VecDeque<(String, Bytes)>,
    size: usize,
}

impl Kept {
    fn get(&mut self, name: &str) -> Option<Bytes> {
        let i = self.packs.iter().position(|p| p.0 == name)?;
        let p = self.packs.remove(i)?;
        let b = p.1.clone();
        self.packs.push_back(p);
        Some(b)
    }
    fn put(&mut self, name: &str, b: Bytes) {
        if self.packs.iter().any(|p| p.0 == name) {
            return;
        }
        self.size += b.len();
        self.packs.push_back((name.into(), b));
        while self.size > KEPT {
            let Some((_, b)) = self.packs.pop_front() else { break };
            self.size -= b.len();
        }
    }
}

/// What the store knows of packs.
#[derive(Clone, Default)]
pub struct Packs {
    /// The index, once it is open. A store without one finds no packed block.
    db: Arc<std::sync::OnceLock<Db>>,
    /// Whether to write new ones.
    pub(crate) on: bool,
    /// There is one, or was. Spares a look at the index for each block.
    any: Arc<std::sync::atomic::AtomicBool>,
    kept: Arc<Mutex<Kept>>,
    /// Packs being read whole now, so that many who need one read it once.
    reading: Arc<crate::locks::KeyedLocks>,
}

/// What a sweep did.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Swept {
    pub rewritten: usize,
    pub deleted: usize,
}

/// What [`Store::adopt`] found.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Adopted {
    /// Packs that the index did not know, by name.
    pub unknown: Vec<String>,
    /// Packs of the index that the store does not have, or not as they were.
    pub gone: Vec<String>,
    /// Blocks found in unknown packs that were nowhere else.
    pub blocks: usize,
}

/// One pack: its bytes, and where each block begins.
fn build(blocks: &[(Cid, Bytes)]) -> (Vec<u8>, Vec<(String, u64, u64)>) {
    let mut out = car::header(&[]);
    let mut at = Vec::with_capacity(blocks.len());
    for (c, b) in blocks {
        car::put_block(&mut out, c, b);
        at.push((c.to_string(), (out.len() - b.len()) as u64, b.len() as u64));
    }
    (out, at)
}

/// What a pack says it holds, with where each block begins.
fn contents(name: &str, bytes: &[u8]) -> Result<Vec<(String, u64, u64)>> {
    let mut d = car::Decoder::new(1024);
    d.feed(bytes);
    let (mut out, mut at) = (vec![], car::header(&[]).len());
    while let Some((c, b)) = d.next_block().with_context(|| format!("the pack {name} is damaged"))? {
        at += car::framing(&c, b.len()) + b.len();
        out.push((c.to_string(), (at - b.len()) as u64, b.len() as u64));
    }
    d.finish().with_context(|| format!("the pack {name} is damaged"))?;
    Ok(out)
}

impl Packs {
    pub(crate) fn new(on: bool) -> Self {
        Packs { on, ..Default::default() }
    }
    /// The index, if there can be a packed block.
    fn used(&self) -> Option<&Db> {
        self.db.get().filter(|_| self.any.load(std::sync::atomic::Ordering::Relaxed))
    }
    fn kept(&self) -> std::sync::MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn row(r: &rusqlite::Row) -> rusqlite::Result<At> {
    Ok(At { pack: r.get(0)?, from: r.get(1)?, len: r.get(2)? })
}

impl Store {
    /// From now on small blocks can be in packs, by this index.
    pub fn use_index(&self, db: &Db) -> Result<()> {
        let any: bool = db.read().query_row("SELECT EXISTS (SELECT 1 FROM packs)", [], |r| r.get(0))?;
        self.packs.any.store(any, std::sync::atomic::Ordering::Relaxed);
        let _ = self.packs.db.set(db.clone());
        Ok(())
    }

    /// Where a block is, if it is in a pack.
    pub fn packed(&self, cid: &str) -> Result<Option<At>> {
        let Some(db) = self.packs.used() else { return Ok(None) };
        Ok(db.read().prepare_cached("SELECT pack, start, size FROM packed WHERE cid = ?1")?.query_row([cid], row).optional()?)
    }

    /// Whether these blocks go into packs; the others have objects of their own.
    pub(crate) fn split(&self, blocks: Vec<(Cid, Bytes)>) -> (Vec<(Cid, Bytes)>, Vec<(Cid, Bytes)>) {
        if !self.packs.on || self.packs.db.get().is_none() {
            return (vec![], blocks);
        }
        let (small, large): (Vec<_>, Vec<_>) = blocks.into_iter().partition(|b| b.1.len() <= SMALL);
        if small.len() < FEW { (vec![], large.into_iter().chain(small).collect()) } else { (small, large) }
    }

    /// Write blocks as packs, in the order they came in: that of the tree, in
    /// which they will be read.
    pub(crate) async fn put_packed(&self, blocks: Vec<(Cid, Bytes)>) -> Result<()> {
        let mut groups: Vec<Vec<(Cid, Bytes)>> = vec![];
        let (mut size, mut seen) = (PACK, std::collections::HashSet::new());
        for (c, b) in blocks {
            if !seen.insert(c) {
                continue;
            }
            size += b.len();
            if size > PACK {
                groups.push(vec![]);
                size = b.len();
            }
            if let Some(g) = groups.last_mut() {
                g.push((c, b));
            }
        }
        futures::stream::iter(groups).map(|g| async move { self.put_pack(&g).await }).buffer_unordered(4).try_collect::<()>().await
    }

    async fn put_pack(&self, blocks: &[(Cid, Bytes)]) -> Result<()> {
        let db = self.packs.db.get().context("packs need the index")?;
        let (bytes, at) = build(blocks);
        let name = self.name_pack(db, bytes.len())?;
        crate::grants::step("pack.named");
        self.write_pack(&name, bytes).await?;
        crate::grants::step("pack.stored");
        let mut c = db.conn();
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        finished(&tx, &name)?;
        for (cid, start, size) in &at {
            // One that is in another pack too moves here; there it is waste.
            let old: Option<String> = tx.prepare_cached("SELECT pack FROM packed WHERE cid = ?1")?.query_row([cid], |r| r.get(0)).optional()?;
            tx.prepare_cached("INSERT OR REPLACE INTO packed (cid, pack, start, size) VALUES (?1, ?2, ?3, ?4)")?.execute(params![cid, name, start, size])?;
            if let Some(old) = old {
                waste(&tx, &old)?;
            }
        }
        tx.commit()?;
        crate::grants::step("pack.indexed");
        Ok(())
    }

    /// Say in the index that a pack is about to be written.
    fn name_pack(&self, db: &Db, size: usize) -> Result<String> {
        let name: String = kunai_core::keys::random_bytes::<16>().iter().map(|b| format!("{b:02x}")).collect();
        db.conn().prepare_cached("INSERT INTO packs (name, size, created, finished) VALUES (?1, ?2, ?3, 0)")?.execute(params![
            name,
            size as u64,
            crate::api::now()
        ])?;
        self.packs.any.store(true, std::sync::atomic::Ordering::Relaxed);
        Ok(name)
    }

    async fn write_pack(&self, name: &str, bytes: Vec<u8>) -> Result<()> {
        self.for_writing().await?;
        self.counters.writes.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.seen("write", self.objects.put(&path(name), PutPayload::from(bytes)).await)?;
        Ok(())
    }

    /// A block's bytes, if it is in a pack. `near`: others of the pack are
    /// likely to be asked for next, so it is read whole and kept a while.
    pub(crate) async fn get_packed(&self, cid: &str, near: bool) -> Result<Option<Bytes>> {
        // A pack can be written again between the look and the read.
        for _ in 0..3 {
            let Some(at) = self.packed(cid)? else { return Ok(None) };
            let cut = |b: &Bytes| b.get(at.from as usize..(at.from + at.len) as usize).map(|_| b.slice(at.from as usize..(at.from + at.len) as usize));
            if let Some(b) = self.packs.kept().get(&at.pack) {
                return Ok(cut(&b));
            }
            if near {
                // In a task of its own: who asked may stop to look, as a stream
                // does whose client takes nothing, and would keep the pack's
                // lock from all who wait for it.
                let (s, name) = (self.clone(), at.pack.clone());
                match self.seen("read", tokio::spawn(async move { s.whole(&name).await }).await?) {
                    // Its own memory, not a hold on the whole pack.
                    Ok(b) => return Ok(cut(&b).map(|b| Bytes::copy_from_slice(&b))),
                    Err(object_store::Error::NotFound { .. }) => self.or_gone("read").await?,
                    Err(e) => return Err(e.into()),
                }
                continue;
            }
            self.counters.pack_reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let r = self.objects.get_range(&path(&at.pack), at.from..at.from + at.len).await;
            match self.seen("read", r) {
                Ok(b) => return Ok(Some(b)),
                Err(object_store::Error::NotFound { .. }) => self.or_gone("read").await?,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(None)
    }

    /// A whole pack, kept for those who ask next. Many at once read it once.
    async fn whole(&self, name: &str) -> object_store::Result<Bytes> {
        let _one = self.packs.reading.lock(name.to_string()).await;
        if let Some(b) = self.packs.kept().get(name) {
            return Ok(b);
        }
        self.counters.pack_reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let b = self.objects.get(&path(name)).await?.bytes().await?;
        self.packs.kept().put(name, b.clone());
        Ok(b)
    }

    /// The size of a block in a pack that is in the store as the index has it.
    pub(crate) async fn packed_size(&self, cid: &str) -> Result<Option<u64>> {
        for _ in 0..3 {
            let Some(at) = self.packed(cid)? else { return Ok(None) };
            match self.seen("read", self.objects.head(&path(&at.pack)).await) {
                Ok(m) if m.size >= at.from + at.len => return Ok(Some(at.len)),
                Ok(_) => return Ok(None),
                Err(object_store::Error::NotFound { .. }) => self.or_gone("read").await?,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(None)
    }

    /// Change a byte of a block where it lies, in a pack or not.
    #[doc(hidden)]
    pub async fn damage_for_tests(&self, cid: &str) -> Result<()> {
        let (at, i) = match self.packed(cid)? {
            Some(at) => (path(&at.pack), (at.from + at.len - 1) as usize),
            None => (Self::block_path(cid), self.get_block(cid).await?.context("not in the store")?.len() - 1),
        };
        let mut b = self.objects.get(&at).await?.bytes().await?.to_vec();
        *b.get_mut(i).context("shorter than it should be")? ^= 1;
        self.put_raw_for_tests(at.as_ref(), b).await?;
        *self.packs.kept() = Kept::default();
        Ok(())
    }

    /// Blocks go: their rows now, a pack with nothing left in it now too, and
    /// the bytes in other packs with the next sweep.
    pub(crate) async fn delete_packed(&self, cids: &[String]) -> Result<()> {
        let Some(db) = self.packs.used() else { return Ok(()) };
        let mut touched = std::collections::BTreeSet::new();
        {
            let mut c = db.conn();
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            for cid in cids {
                let pack: Option<String> = tx.prepare_cached("DELETE FROM packed WHERE cid = ?1 RETURNING pack")?.query_row([cid], |r| r.get(0)).optional()?;
                touched.extend(pack);
            }
            for p in &touched {
                waste(&tx, p)?;
            }
            tx.commit()?;
        }
        crate::grants::step("unpack.indexed");
        for p in &touched {
            self.drop_if_empty(db, p).await?;
        }
        Ok(())
    }

    /// Delete a finished pack that no block is in. Returns whether it did.
    async fn drop_if_empty(&self, db: &Db, pack: &str) -> Result<bool> {
        let empty = "SELECT 1 FROM packs p WHERE name = ?1 AND finished = 1 AND NOT EXISTS (SELECT 1 FROM packed WHERE pack = p.name)";
        if !db.read().prepare_cached(empty)?.exists([pack])? {
            return Ok(false);
        }
        self.delete_pack(pack).await?;
        crate::grants::step("pack.deleted");
        db.conn().prepare_cached("DELETE FROM packs WHERE name = ?1")?.execute([pack])?;
        Ok(true)
    }

    pub(crate) async fn delete_pack(&self, pack: &str) -> Result<()> {
        self.counters.deletes.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        match self.seen("delete", self.objects.delete(&path(pack)).await) {
            Ok(()) | Err(object_store::Error::NotFound { .. }) => self.deleted_from("packs").await,
            Err(e) => Err(e.into()),
        }
    }

    /// Write packs again without what was removed from them at least `settle`
    /// seconds ago, the longest wait first, and delete those that nothing is
    /// in. At most `budget` packs.
    pub async fn sweep(&self, settle: u64, budget: usize) -> Result<Swept> {
        let Some(db) = self.packs.used() else { return Ok(Swept::default()) };
        let now = crate::api::now();
        let list = |sql: &str, before: u64| -> Result<Vec<String>> {
            Ok(db.read().prepare_cached(sql)?.query_map(params![before, budget as i64], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
        };
        let (mut done, mut failed) = (Swept::default(), None);
        for p in list("SELECT name FROM packs WHERE finished = 0 AND created <= ?1 LIMIT ?2", now.saturating_sub(UNFINISHED))? {
            self.delete_pack(&p).await?;
            db.conn().execute("DELETE FROM packs WHERE name = ?1 AND finished = 0", [&p])?;
            done.deleted += 1;
        }
        for p in list("SELECT name FROM packs WHERE wasted <= ?1 ORDER BY wasted LIMIT ?2", now.saturating_sub(settle))? {
            // One that cannot be written again does not hold up the others.
            match self.drop_if_empty(db, &p).await {
                Ok(true) => done.deleted += 1,
                Ok(false) => match self.rewrite(db, &p).await {
                    Ok(()) => done.rewritten += 1,
                    Err(e) => failed = Some(e),
                },
                Err(e) => failed = Some(e),
            }
        }
        failed.map_or(Ok(done), Err)
    }

    /// The same for all that wait, now: for a takedown.
    pub async fn sweep_now(&self) -> Result<()> {
        while self.sweep(0, 64).await? != Swept::default() {}
        Ok(())
    }

    async fn rewrite(&self, db: &Db, old: &str) -> Result<()> {
        let (rows, wasted): (Vec<(String, u64, u64)>, Option<u64>) = {
            let c = db.read();
            let wasted = c.prepare_cached("SELECT wasted FROM packs WHERE name = ?1")?.query_row([old], |r| r.get(0)).optional()?.flatten();
            let mut st = c.prepare_cached("SELECT cid, start, size FROM packed WHERE pack = ?1 ORDER BY start")?;
            (st.query_map([old], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?, wasted)
        };
        let Some(wasted) = wasted else { return Ok(()) };
        let whole = match self.seen("read", self.objects.get(&path(old)).await) {
            Ok(r) => self.seen("read", r.bytes().await)?,
            Err(object_store::Error::NotFound { .. }) => {
                self.or_gone("read").await?;
                // Another process may have been here first.
                if !db.read().prepare_cached("SELECT 1 FROM packs WHERE name = ?1")?.exists([old])? {
                    return Ok(());
                }
                bail!("the pack {old} is not in the store: kunai-server fsck")
            }
            Err(e) => return Err(e.into()),
        };
        let mut blocks = vec![];
        for (cid, start, size) in &rows {
            let c = cids::parse(cid)?;
            let Some(_) = whole.get(*start as usize..(start + size) as usize) else { bail!("the pack {old} is shorter than its blocks: kunai-server fsck") };
            let b = whole.slice(*start as usize..(start + size) as usize);
            cids::check(&c, &b).with_context(|| format!("the block {cid} in the pack {old} is damaged: kunai-server fsck --read"))?;
            blocks.push((c, b));
        }
        let (bytes, at) = build(&blocks);
        let name = self.name_pack(db, bytes.len())?;
        self.write_pack(&name, bytes).await?;
        crate::grants::step("repack.stored");
        {
            let mut c = db.conn();
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            finished(&tx, &name)?;
            let mut moved = 0;
            for (cid, start, size) in &at {
                moved += tx
                    .prepare_cached("UPDATE packed SET pack = ?2, start = ?3, size = ?4 WHERE cid = ?1 AND pack = ?5")?
                    .execute(params![cid, name, start, size, old])?;
            }
            // One was removed while this was written: it has waited as long.
            if moved < at.len() {
                tx.prepare_cached("UPDATE packs SET wasted = ?2 WHERE name = ?1")?.execute(params![name, wasted])?;
            }
            tx.commit()?;
        }
        crate::grants::step("repack.indexed");
        self.drop_if_empty(db, old).await?;
        self.drop_if_empty(db, &name).await?;
        Ok(())
    }

    /// How long the oldest removed block has been waiting in a pack, and how
    /// many packs there are.
    pub fn packs_waiting(&self) -> Result<(u64, u64)> {
        let Some(db) = self.packs.used() else { return Ok((0, 0)) };
        let now = crate::api::now();
        Ok(db
            .read()
            .prepare_cached("SELECT count(*), min(wasted) FROM packs")?
            .query_row([], |r| Ok((r.get(0)?, r.get::<_, Option<u64>>(1)?.map_or(0, |w| now.saturating_sub(w)))))?)
    }

    /// Every pack in the store with its size and the time of its writing.
    async fn list_packs(&self) -> Result<Vec<(String, u64, i64)>> {
        let l = self.objects.list(Some(&Path::from("packs")));
        l.map(|m| {
            let m = m?;
            Ok((m.location.filename().unwrap_or_default().to_string(), m.size, m.last_modified.timestamp()))
        })
        .try_collect()
        .await
    }

    /// Compare the index's packs with the store's. With `repair`, take in those
    /// the index does not know: a block that is nowhere else is there again.
    /// Rows of packs that are gone go. `alone`: no server is writing, so a
    /// pack that is not finished in the index and is in the store was finished
    /// after this copy of the index was made.
    pub async fn adopt(&self, repair: bool, alone: bool) -> Result<Adopted> {
        let Some(db) = self.packs.db.get() else { return Ok(Adopted::default()) };
        // The index first: what it calls finished then was in the store.
        let known: HashMap<String, (u64, bool)> = {
            let c = db.read();
            let mut st = c.prepare("SELECT name, size, finished FROM packs")?;
            st.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?.collect::<rusqlite::Result<_>>()?
        };
        let there: HashMap<String, u64> = self.list_packs().await?.into_iter().map(|p| (p.0, p.1)).collect();
        let mut found = Adopted::default();
        for (name, (size, finished)) in &known {
            if *finished && there.get(name) != Some(size) {
                found.gone.push(name.clone());
            }
        }
        found.unknown = there.keys().filter(|n| known.get(*n).is_none_or(|k| alone && !k.1)).cloned().collect();
        found.gone.sort();
        found.unknown.sort();
        if !repair {
            return Ok(found);
        }
        for name in &found.gone {
            let mut c = db.conn();
            let tx = c.transaction()?;
            tx.execute("DELETE FROM packed WHERE pack = ?1", [name])?;
            tx.execute("DELETE FROM packs WHERE name = ?1", [name])?;
            tx.commit()?;
        }
        for name in &found.unknown {
            let bytes = self.objects.get(&path(name)).await?.bytes().await?;
            // What cannot be read is no pack of ours; `fsck` says so each time.
            let Ok(all) = contents(name, &bytes) else {
                tracing::error!("packs/{name} is damaged and was left as it is");
                continue;
            };
            let mut c = db.conn();
            let tx = c.transaction()?;
            if alone {
                tx.execute("DELETE FROM packs WHERE name = ?1 AND finished = 0", [name])?;
            }
            // A running server named it since.
            let row = "INSERT OR IGNORE INTO packs (name, size, created, finished) VALUES (?1, ?2, ?3, 1)";
            if tx.execute(row, params![name, bytes.len() as u64, crate::api::now()])? == 0 {
                continue;
            }
            let mut new = 0;
            for (cid, start, size) in &all {
                new += tx
                    .prepare_cached("INSERT OR IGNORE INTO packed (cid, pack, start, size) VALUES (?1, ?2, ?3, ?4)")?
                    .execute(params![cid, name, start, size])?;
            }
            found.blocks += new;
            if new < all.len() {
                waste(&tx, name)?;
            }
            tx.commit()?;
        }
        self.packs.any.store(true, std::sync::atomic::Ordering::Relaxed);
        Ok(found)
    }

    /// Queue blocks in packs for deletion that no pin names: after packs were
    /// taken in and all pins are in the index.
    pub fn forget_unused(&self, db: &Db) -> Result<()> {
        db.conn().execute(
            "INSERT OR IGNORE INTO gc_blocks (cid) SELECT cid FROM packed p WHERE NOT EXISTS (SELECT 1 FROM held WHERE cid = p.cid)
             AND NOT EXISTS (SELECT 1 FROM staged WHERE cid = p.cid)",
            [],
        )?;
        Ok(())
    }

    /// The blocks in packs that are in the store, as [`Store::list_blocks`]
    /// gives the others.
    pub(crate) async fn list_packed(&self) -> Result<Vec<(String, u64, i64)>> {
        let Some(db) = self.packs.used() else { return Ok(vec![]) };
        let mut out = vec![];
        for (name, size, at) in self.list_packs().await? {
            let c = db.read();
            let mut st = c.prepare_cached("SELECT cid, size FROM packed WHERE pack = ?1 AND start + size <= ?2")?;
            for r in st.query_map(params![name, size], |r| Ok((r.get(0)?, r.get(1)?, at)))? {
                out.push(r?);
            }
        }
        Ok(out)
    }
}

/// A pack is in the store.
fn finished(c: &rusqlite::Connection, name: &str) -> Result<()> {
    // A sweep that found it unfinished for an hour has deleted it.
    if c.prepare_cached("UPDATE packs SET finished = 1 WHERE name = ?1")?.execute([name])? == 0 {
        bail!("the pack {name} took more than an hour to write");
    }
    Ok(())
}

/// Something in this pack is not used any more, from now on if not before.
fn waste(c: &rusqlite::Connection, name: &str) -> rusqlite::Result<usize> {
    c.prepare_cached("UPDATE packs SET wasted = ?2 WHERE name = ?1 AND wasted IS NULL")?.execute(params![name, crate::api::now()])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pack_says_what_is_in_it() {
        let blocks: Vec<(Cid, Bytes)> = [&b"one"[..], b"", b"three"].map(|b| (cids::raw_cid(b), Bytes::copy_from_slice(b))).to_vec();
        let (bytes, at) = build(&blocks);
        assert_eq!(contents("x", &bytes).unwrap(), at);
        for ((_, b), (_, start, size)) in blocks.iter().zip(&at) {
            assert_eq!(&bytes[*start as usize..(start + size) as usize], &b[..]);
        }
        assert!(contents("x", &bytes[..bytes.len() - 1]).is_err());
    }

    #[test]
    fn packs_are_kept_up_to_a_size() {
        let mut k = Kept::default();
        for i in 0..10 {
            k.put(&i.to_string(), Bytes::from(vec![0; PACK]));
            k.get("0");
        }
        assert!(k.size <= KEPT && k.get("0").is_some() && k.get("1").is_none() && k.get("9").is_some());
    }
}
