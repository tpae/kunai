//! The index database. Pins, versions and IPNS records can be rebuilt from
//! the block store (see `admin::reindex`). Keychains, claims, grants and the
//! denylist are local to an instance and need backups.
//!
//! Nothing secret is ever written here: no seeds, no signing keys, no node
//! keys and no tokens. Titles, file names and git IDs are sealed inside the
//! records and blocks, and the index has no column for any of them.

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};
use std::sync::{Arc, Mutex, MutexGuard};

mod connections;
mod schema;

pub use connections::*;
pub use schema::*;

#[derive(Clone)]
pub struct Db(Arc<Conns>);

/// How long a connection waits for a lock of another process.
pub const BUSY: std::time::Duration = std::time::Duration::from_secs(5);

/// KiB of the database each connection keeps in memory. SQLite's own 2 MiB
/// is not enough to walk down an index of tens of millions of rows.
const CACHE_KIB: i64 = 16 << 10;
/// Statements each connection keeps ready.
const STATEMENTS: usize = 128;

/// What a checked block of a repository adds up to (see `repo::check_trees`):
/// `blob` (a file or symlink block), `chunks` (a chunk list) or `tree` (a
/// tree block), with the files and bytes below it and the largest file. All
/// of it follows from the shape and sizes of sealed blocks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stats {
    pub kind: String,
    pub files: u64,
    pub bytes: u64,
    pub largest: u64,
}

pub fn stats(c: &Connection, cid: &str) -> rusqlite::Result<Option<Stats>> {
    c.prepare_cached("SELECT kind, files, bytes, largest FROM tree_stats WHERE cid = ?1")?
        .query_row([cid], |r| Ok(Stats { kind: r.get(0)?, files: r.get(1)?, bytes: r.get(2)?, largest: r.get(3)? }))
        .optional()
}

pub fn put_stats(c: &Connection, cid: &str, st: &Stats) -> rusqlite::Result<()> {
    c.prepare_cached("INSERT OR REPLACE INTO tree_stats (cid, kind, files, bytes, largest) VALUES (?1, ?2, ?3, ?4, ?5)")?
        .execute(params![cid, st.kind, st.files, st.bytes, st.largest])?;
    Ok(())
}

/// The size a pin holds a block at, if it holds it.
pub fn held_size(c: &Connection, pin: &str, cid: &str) -> rusqlite::Result<Option<Option<u64>>> {
    c.prepare_cached("SELECT size FROM held WHERE pin = ?1 AND cid = ?2")?.query_row(params![pin, cid], |r| r.get(0)).optional()
}

pub fn staged_size(c: &Connection, pin: &str, cid: &str) -> rusqlite::Result<Option<u64>> {
    c.prepare_cached("SELECT size FROM staged WHERE pin = ?1 AND cid = ?2")?.query_row(params![pin, cid], |r| r.get(0)).optional()
}

/// The multihash of a CID, as stored in `held.mh` and `staged.mh`.
pub fn mh(cid: &str) -> String {
    match kunai_core::cids::parse(cid) {
        Ok(c) => mh_of(&c),
        Err(_) => cid.to_string(),
    }
}

pub fn mh_of(c: &kunai_core::cids::Cid) -> String {
    let hex = |n: u8| char::from(if n < 10 { b'0' + n } else { b'a' + n - 10 });
    c.hash().digest().iter().flat_map(|b| [hex(b >> 4), hex(b & 15)]).collect()
}

/// Add `n` to a pin's count on a block, creating the row (and counting
/// the block in the pin's usage) if the pin did not hold it. Returns
/// whether the row is new.
pub fn hold(c: &Connection, pin: &str, cid: &str, size: Option<u64>, data: bool, n: i64) -> rusqlite::Result<bool> {
    let up = c.prepare_cached("UPDATE held SET count = count + ?3 WHERE pin = ?1 AND cid = ?2")?.execute(params![pin, cid, n])?;
    if up == 1 {
        return Ok(false);
    }
    c.prepare_cached("INSERT INTO held (pin, cid, mh, size, count, data) VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?.execute(params![
        pin,
        cid,
        mh(cid),
        size,
        n,
        data
    ])?;
    add_usage(c, pin, 1, size.unwrap_or(0) as i64)?;
    Ok(true)
}

pub fn add_usage(c: &Connection, pin: &str, blocks: i64, bytes: i64) -> rusqlite::Result<()> {
    c.prepare_cached(
        "INSERT INTO usage (pin, blocks, bytes) VALUES (?1, ?2, ?3)
         ON CONFLICT(pin) DO UPDATE SET blocks = blocks + ?2, bytes = bytes + ?3",
    )?
    .execute(params![pin, blocks, bytes])?;
    Ok(())
}

/// The blocks a pin holds that no version leads to.
pub fn aside(c: &Connection, pin: &str) -> rusqlite::Result<Vec<String>> {
    c.prepare_cached("SELECT cid FROM aside WHERE pin = ?1")?.query_map([pin], |r| r.get(0))?.collect()
}

/// Queue a release of one count (`dec`) or of the whole row (`drop`) for
/// the garbage collector (see `gc`).
pub fn enqueue(c: &Connection, pin: &str, cid: &str, op: &str) -> rusqlite::Result<()> {
    c.prepare_cached("INSERT INTO gc_queue (pin, cid, op) VALUES (?1, ?2, ?3)")?.execute(params![pin, cid, op])?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct PinRow {
    pub id: String,
    pub seq: u64,
    pub head_cid: String,
    pub version_cid: String,
    pub latest_n: u64,
    /// The highest number given to a version of the pin.
    pub last_n: u64,
    /// Whether a branch is the default. While none is, `version_cid` is only
    /// some version of the pin.
    pub named: bool,
    pub ipns: Vec<u8>,
    pub created: u64,
    pub updated: u64,
    pub removed: bool,
    /// Removed by the instance, not by its owner.
    pub by_instance: bool,
}

/// `removed` in `pins` and `versions`: by the owner, or by the instance.
pub const BY_OWNER: i64 = 1;
pub const BY_INSTANCE: i64 = 2;

#[derive(Debug, Clone, serde::Serialize)]
pub struct VersionRow {
    pub n: u64,
    pub cid: String,
    pub content_cid: String,
    pub created: u64,
    pub removed: bool,
    /// Removed by the instance, not by its owner.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub by_instance: bool,
    #[serde(skip)]
    pub pin: String,
    /// Whether the version is a repository (`content_cid` is its root tree).
    pub tree: bool,
    /// Files and bytes of the snapshot, when known.
    pub files: Option<u64>,
    pub bytes: Option<u64>,
}

fn pin_row(r: &rusqlite::Row) -> rusqlite::Result<PinRow> {
    Ok(PinRow {
        id: r.get(0)?,
        seq: r.get(1)?,
        head_cid: r.get(2)?,
        version_cid: r.get(3)?,
        latest_n: r.get(4)?,
        ipns: r.get(5)?,
        created: r.get(6)?,
        updated: r.get(7)?,
        removed: r.get::<_, i64>(8)? != 0,
        by_instance: r.get::<_, i64>(8)? == BY_INSTANCE,
        last_n: r.get(9)?,
        named: r.get(10)?,
    })
}

const PIN_COLS: &str = "id, seq, head_cid, version_cid, latest_n, ipns, created, updated, removed, last_n, named";
const VERSION_COLS: &str = "n, cid, content_cid, created, removed, pin, tree, files, bytes";

fn version_row(r: &rusqlite::Row) -> rusqlite::Result<VersionRow> {
    Ok(VersionRow {
        n: r.get(0)?,
        cid: r.get(1)?,
        content_cid: r.get(2)?,
        created: r.get(3)?,
        removed: r.get::<_, i64>(4)? != 0,
        by_instance: r.get::<_, i64>(4)? == BY_INSTANCE,
        pin: r.get(5)?,
        tree: r.get(6)?,
        files: r.get(7)?,
        bytes: r.get(8)?,
    })
}

/// What version ?2 of pin ?1 follows from and has a number of ?3 or more,
/// itself among them. SQLite works it out newest first, as it is read.
const HISTORY: &str = "WITH RECURSIVE h(n) AS (SELECT ?2 UNION
    SELECT p.parent FROM h JOIN parents p ON p.pin = ?1 AND p.n = h.n WHERE p.parent >= ?3 ORDER BY 1 DESC)";

/// What a pin's names are, in the index: the handle and version number of
/// each, and the tips that no name reaches.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Tips {
    pub refs: std::collections::BTreeMap<Vec<u8>, u64>,
    pub kept: std::collections::BTreeSet<u64>,
}

pub fn tips(c: &Connection, pin: &str) -> rusqlite::Result<Tips> {
    Ok(Tips {
        refs: c
            .prepare_cached("SELECT handle, n FROM refs WHERE pin = ?1")?
            .query_map([pin], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?,
        kept: c.prepare_cached("SELECT n FROM kept WHERE pin = ?1")?.query_map([pin], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?,
    })
}

/// Change a pin's names from `old` to `new`.
pub fn set_tips(c: &Connection, pin: &str, old: &Tips, new: &Tips) -> rusqlite::Result<()> {
    for h in old.refs.keys().filter(|h| !new.refs.contains_key(*h)) {
        c.prepare_cached("DELETE FROM refs WHERE pin = ?1 AND handle = ?2")?.execute(params![pin, h])?;
    }
    for (h, n) in new.refs.iter().filter(|(h, n)| old.refs.get(*h) != Some(n)) {
        c.prepare_cached("INSERT OR REPLACE INTO refs (pin, handle, n) VALUES (?1, ?2, ?3)")?.execute(params![pin, h, n])?;
    }
    for n in old.kept.difference(&new.kept) {
        c.prepare_cached("DELETE FROM kept WHERE pin = ?1 AND n = ?2")?.execute(params![pin, n])?;
    }
    for n in new.kept.difference(&old.kept) {
        c.prepare_cached("INSERT INTO kept (pin, n) VALUES (?1, ?2)")?.execute(params![pin, n])?;
    }
    Ok(())
}

pub fn set_parents(c: &Connection, pin: &str, n: u64, parents: &[u64]) -> rusqlite::Result<()> {
    for (i, p) in parents.iter().enumerate() {
        c.prepare_cached("INSERT OR REPLACE INTO parents (pin, n, i, parent) VALUES (?1, ?2, ?3, ?4)")?.execute(params![pin, n, i as i64, p])?;
    }
    Ok(())
}

/// Every version of a pin that a name or a kept tip reaches.
pub fn reached(c: &Connection, pin: &str) -> rusqlite::Result<std::collections::HashSet<u64>> {
    c.prepare_cached(
        "WITH RECURSIVE h(n) AS (SELECT n FROM refs WHERE pin = ?1 UNION SELECT n FROM kept WHERE pin = ?1 UNION
            SELECT p.parent FROM h JOIN parents p ON p.pin = ?1 AND p.n = h.n)
         SELECT n FROM h",
    )?
    .query_map([pin], |r| r.get(0))?
    .collect()
}

impl Db {
    pub fn open(path: &str) -> Result<Self> {
        let mut c = Connection::open(path)?;
        check_version(&c)?;
        // Deleted rows are overwritten: a revoked grant leaves no bytes.
        // FULL: the log is on the disk before a commit returns.
        let mode: String = c.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
        c.execute_batch("PRAGMA synchronous = FULL; PRAGMA foreign_keys = ON; PRAGMA secure_delete = ON;")?;
        migrate(&mut c)?;
        // From here on `Disk` flushes the log, before anybody is told
        // (docs/durability.md).
        let log = (mode == "wal").then(|| format!("{path}-wal"));
        if log.is_some() {
            c.execute_batch("PRAGMA synchronous = NORMAL;")?;
        }
        let disk = Disk {
            log,
            file: Default::default(),
            written: Default::default(),
            down: Default::default(),
            changed: Default::default(),
            copier: Default::default(),
            copied_at: Default::default(),
            flushes: Default::default(),
        };
        c.execute_batch(&format!("PRAGMA cache_size = -{CACHE_KIB};"))?;
        c.set_prepared_statement_cache_capacity(STATEMENTS);
        let readers = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(4, 16);
        let read = (0..readers)
            .map(|_| {
                let r = Connection::open(path)?;
                r.execute_batch(&format!("PRAGMA query_only = ON; PRAGMA cache_size = -{CACHE_KIB};"))?;
                r.set_prepared_statement_cache_capacity(STATEMENTS);
                Ok(Mutex::new(r))
            })
            .collect::<Result<_>>()?;
        Ok(Db(Arc::new(Conns { write: Mutex::new(c), read, turn: Default::default(), disk, erased: Default::default(), batches: Default::default() })))
    }

    /// The connection that writes. Dropping it waits for the disk: do not
    /// tell anybody of a commit, or act on it elsewhere, while holding it.
    pub fn conn(&self) -> Writing<'_> {
        let c = self.0.write.lock().unwrap_or_else(|e| e.into_inner());
        Writing { changes: c.total_changes(), c: Some(c), disk: &self.0.disk }
    }

    /// Wait until everything that was committed so far is on the disk. For
    /// whoever acts on what a reader saw: a reader can see a commit that is
    /// still on its way there.
    pub fn settle(&self) {
        drop(self.conn());
    }

    /// Run `f` in a transaction, with whatever else is to be written now
    /// (D329). What it wrote is on the disk when this returns `Ok`, and an
    /// error takes it back. For what many clients do at once; `conn` is there
    /// for the rest.
    pub async fn write<T, E>(&self, f: impl FnOnce(&rusqlite::Transaction) -> std::result::Result<T, E> + Send + 'static) -> std::result::Result<T, E>
    where
        T: Send + 'static,
        E: From<anyhow::Error> + Send + 'static,
    {
        let b = match self.0.batches.get() {
            Some(b) => b,
            None => {
                let b = crate::batch::Batches::start(WeakDb(Arc::downgrade(&self.0))).map_err(anyhow::Error::from)?;
                self.0.batches.get_or_init(|| b)
            }
        };
        b.run(f).await
    }

    /// Whom to wake each time the log has grown by [`crate::batch::COPY`]
    /// pages, whoever wrote them.
    pub fn wake_when_long(&self, copier: std::sync::mpsc::SyncSender<()>) {
        let _ = self.0.disk.copier.set(copier); // the first one stays
    }

    /// Another connection to the same index, opened the first time.
    pub fn beside<'a>(&self, own: &'a mut Option<Connection>) -> rusqlite::Result<&'a Connection> {
        if own.is_none() {
            let path = self.conn().path().unwrap_or_default().to_string();
            *own = Some(Connection::open(path)?);
        }
        own.as_ref().ok_or(rusqlite::Error::InvalidQuery)
    }

    /// Wait until commit `n` is on the disk.
    pub fn on_the_disk(&self, n: u64) {
        self.0.disk.until_down(n);
    }

    /// Commits so far, and the flushes that brought them to the disk.
    pub fn commits(&self) -> (u64, u64) {
        use std::sync::atomic::Ordering::Relaxed;
        (self.0.disk.written.load(Relaxed), self.0.disk.flushes.load(Relaxed))
    }

    /// Have `empty` empty the log, unless that was done since the last
    /// commit: of many who deleted something, one does it for all. The
    /// caller has let go of the connection.
    pub fn emptied(&self, empty: impl FnOnce(&Connection)) {
        use std::sync::atomic::Ordering::SeqCst;
        let mine = self.0.disk.written.load(SeqCst);
        waiting(|| {
            let mut e = self.0.erased.lock().unwrap_or_else(|e| e.into_inner());
            if e.0.is_some_and(|e| e >= mine) {
                return;
            }
            // Most of it while others read and write.
            let _ = self.beside(&mut e.1).and_then(|c| c.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(())));
            let c = self.conn();
            let covers = self.0.disk.written.load(SeqCst);
            let quiet = self.quiet();
            empty(&c);
            drop(quiet);
            e.0 = Some(covers);
        });
    }

    /// Hold every reader of ours, so that nobody is in the log. One that does
    /// not come free soon is left: it may wait for the writer, whom the caller
    /// holds.
    fn quiet(&self) -> Vec<MutexGuard<'_, Connection>> {
        let until = std::time::Instant::now() + std::time::Duration::from_millis(100);
        let mut held = vec![];
        for r in &self.0.read {
            loop {
                match r.try_lock() {
                    Ok(c) => held.push(c),
                    Err(_) if std::time::Instant::now() < until => {
                        std::thread::sleep(std::time::Duration::from_micros(50));
                        continue;
                    }
                    Err(_) => {}
                }
                break;
            }
        }
        held
    }

    /// A connection for reading alone.
    pub fn read(&self) -> MutexGuard<'_, Connection> {
        let at = self.0.turn.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let n = self.0.read.len().max(1);
        let one = |i: usize| self.0.read.get((at.wrapping_add(i)) % n);
        // A free one, or the next in turn.
        match (0..n).filter_map(one).find_map(|c| c.try_lock().ok()) {
            Some(c) => c,
            None => one(0).unwrap_or(&self.0.write).lock().unwrap_or_else(|e| e.into_inner()),
        }
    }

    /// Whether the index takes writes now: a write that is rolled back.
    /// Waits at most a second for another process's lock.
    pub fn writable(&self) -> bool {
        let c = self.conn();
        let _ = c.busy_timeout(std::time::Duration::from_secs(1));
        let r = c.execute_batch("BEGIN IMMEDIATE; INSERT OR REPLACE INTO meta (key, value) VALUES ('health', '');");
        let _ = c.execute_batch("ROLLBACK");
        let _ = c.busy_timeout(BUSY);
        r.is_ok()
    }

    pub fn pin(&self, id: &str) -> Result<Option<PinRow>> {
        Ok(self.read().prepare_cached(&format!("SELECT {PIN_COLS} FROM pins WHERE id = ?1"))?.query_row([id], pin_row).optional()?)
    }

    pub fn live_pins(&self) -> Result<Vec<PinRow>> {
        let c = self.read();
        let mut st = c.prepare_cached(&format!("SELECT {PIN_COLS} FROM pins WHERE removed = 0"))?;
        let rows = st.query_map([], pin_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn versions(&self, pin: &str) -> Result<Vec<VersionRow>> {
        let c = self.read();
        let mut st = c.prepare_cached(&format!("SELECT {VERSION_COLS} FROM versions WHERE pin = ?1 ORDER BY n DESC"))?;
        let rows = st.query_map([pin], version_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Up to `limit` versions with n below `before` (all if None), newest first.
    pub fn versions_page(&self, pin: &str, before: Option<u64>, limit: u64) -> Result<Vec<VersionRow>> {
        let c = self.read();
        let mut st = c.prepare_cached(&format!("SELECT {VERSION_COLS} FROM versions WHERE pin = ?1 AND n < ?2 ORDER BY n DESC LIMIT ?3"))?;
        let rows = st.query_map(params![pin, before.unwrap_or(u64::MAX >> 1), limit], version_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Version `tip`, or if it was removed the nearest one before it that was
    /// not, by first parents: what a name that points at `tip` shows.
    pub fn remaining(&self, pin: &str, tip: u64) -> Result<Option<VersionRow>> {
        let c = self.read();
        let mut look = c.prepare_cached(&format!("SELECT {VERSION_COLS} FROM versions WHERE pin = ?1 AND n = ?2"))?;
        let mut before = c.prepare_cached("SELECT parent FROM parents WHERE pin = ?1 AND n = ?2 AND i = 0")?;
        let mut at = Some(tip);
        while let Some(n) = at {
            match look.query_row(params![pin, n], version_row).optional()? {
                Some(v) if !v.removed => return Ok(Some(v)),
                Some(_) => at = before.query_row(params![pin, n], |r| r.get(0)).optional()?,
                None => return Ok(None),
            }
        }
        Ok(None)
    }

    /// Whether version `n` is `tip` or one it follows from.
    pub fn reaches(&self, pin: &str, tip: u64, n: u64) -> Result<bool> {
        let sql = format!("{HISTORY} SELECT 1 FROM h WHERE n = ?3");
        Ok(tip == n || (n < tip && self.read().prepare_cached(&sql)?.exists(params![pin, tip, n])?))
    }

    /// Up to `limit` of the versions `tip` follows from, itself among them,
    /// with numbers below `before`, newest first.
    pub fn history_page(&self, pin: &str, tip: u64, before: Option<u64>, limit: u64) -> Result<Vec<VersionRow>> {
        let c = self.read();
        let cols = VERSION_COLS.split(", ").map(|c| format!("v.{c}")).collect::<Vec<_>>().join(", ");
        let mut st = c.prepare_cached(&format!("{HISTORY} SELECT {cols} FROM h JOIN versions v ON v.pin = ?1 AND v.n = h.n WHERE h.n < ?4 LIMIT ?5"))?;
        let rows = st.query_map(params![pin, tip, 0, before.unwrap_or(u64::MAX >> 1), limit], version_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// The first version after `n` among those `tip` follows from that was not
    /// removed.
    pub fn next_version(&self, pin: &str, tip: u64, n: u64) -> Result<Option<VersionRow>> {
        if tip <= n {
            return Ok(None);
        }
        let c = self.read();
        let cols = VERSION_COLS.split(", ").map(|c| format!("v.{c}")).collect::<Vec<_>>().join(", ");
        let sql = format!("{HISTORY} SELECT {cols} FROM h JOIN versions v ON v.pin = ?1 AND v.n = h.n WHERE v.removed = 0 ORDER BY v.n LIMIT 1");
        Ok(c.prepare_cached(&sql)?.query_row(params![pin, tip, n + 1], version_row).optional()?)
    }

    /// The version a name points at, by its handle.
    pub fn name(&self, pin: &str, handle: &[u8]) -> Result<Option<u64>> {
        Ok(self.read().prepare_cached("SELECT n FROM refs WHERE pin = ?1 AND handle = ?2")?.query_row(params![pin, handle], |r| r.get(0)).optional()?)
    }

    /// The parents of the versions `from` to `to`, by number, in order.
    pub fn parents(&self, pin: &str, from: u64, to: u64) -> Result<std::collections::HashMap<u64, Vec<u64>>> {
        let c = self.read();
        let mut st = c.prepare_cached("SELECT n, parent FROM parents WHERE pin = ?1 AND n BETWEEN ?2 AND ?3 ORDER BY n, i")?;
        let mut out: std::collections::HashMap<u64, Vec<u64>> = Default::default();
        for r in st.query_map(params![pin, from, to], |r| Ok((r.get(0)?, r.get(1)?)))? {
            let (n, p) = r?;
            out.entry(n).or_default().push(p);
        }
        Ok(out)
    }

    /// Versions a pin has, and names.
    pub fn counts(&self, pin: &str) -> Result<(u64, u64)> {
        let names = self.read().prepare_cached("SELECT count(*) FROM refs WHERE pin = ?1")?.query_row([pin], |r| r.get(0))?;
        Ok((self.version_count(pin)?, names))
    }

    /// The versions names point at whose content was removed.
    pub fn gone_tips(&self, pin: &str) -> Result<Vec<String>> {
        let c = self.read();
        let mut st =
            c.prepare_cached("SELECT DISTINCT v.cid FROM refs r JOIN versions v ON v.pin = r.pin AND v.n = r.n WHERE r.pin = ?1 AND v.removed != 0")?;
        let rows = st.query_map([pin], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn version_count(&self, pin: &str) -> Result<u64> {
        Ok(self.read().prepare_cached("SELECT count(*) FROM versions WHERE pin = ?1")?.query_row([pin], |r| r.get(0))?)
    }

    pub fn version_by_n(&self, pin: &str, n: u64) -> Result<Option<VersionRow>> {
        Ok(self
            .read()
            .prepare_cached(&format!("SELECT {VERSION_COLS} FROM versions WHERE pin = ?1 AND n = ?2"))?
            .query_row(params![pin, n], version_row)
            .optional()?)
    }

    pub fn version_by_cid(&self, cid: &str) -> Result<Option<VersionRow>> {
        Ok(self.read().prepare_cached(&format!("SELECT {VERSION_COLS} FROM versions WHERE cid = ?1"))?.query_row([cid], version_row).optional()?)
    }

    /// The pins that hold a block.
    pub fn holders(&self, cid: &str) -> Result<Vec<String>> {
        self.holders_in(&self.read(), cid)
    }

    pub fn holders_in(&self, c: &Connection, cid: &str) -> Result<Vec<String>> {
        let mut st = c.prepare_cached("SELECT pin FROM held WHERE cid = ?1")?;
        let rows = st.query_map([cid], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn holds(&self, pin: &str, cid: &str) -> Result<bool> {
        Ok(self.read().prepare_cached("SELECT 1 FROM held WHERE pin = ?1 AND cid = ?2")?.exists(params![pin, cid])?)
    }

    pub fn staged_by(&self, pin: &str, cid: &str) -> Result<bool> {
        Ok(self.read().prepare_cached("SELECT 1 FROM staged WHERE pin = ?1 AND cid = ?2")?.exists(params![pin, cid])?)
    }

    /// The distinct CIDs a pin holds.
    pub fn cids_of(&self, pin: &str) -> Result<Vec<String>> {
        let c = self.read();
        let mut st = c.prepare_cached("SELECT cid FROM held WHERE pin = ?1")?;
        let rows = st.query_map([pin], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Every CID some pin holds.
    pub fn live_cids(&self) -> Result<Vec<String>> {
        let c = self.read();
        let mut st = c.prepare_cached("SELECT DISTINCT cid FROM held ORDER BY cid")?;
        let rows = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Whether nothing holds or stages a block: it may be deleted.
    pub fn unused(&self, cid: &str) -> Result<bool> {
        let c = self.read();
        Ok(!c.prepare_cached("SELECT 1 FROM held WHERE cid = ?1")?.exists([cid])? && !c.prepare_cached("SELECT 1 FROM staged WHERE cid = ?1")?.exists([cid])?)
    }

    /// Whether a block may be served: some pin holds it, its CID is not
    /// denied, and some holding pin is not denied. A version's content or
    /// root tree is not served for a pin if every version of that pin that
    /// names it is denied. `None` when no pin holds it.
    pub fn block_servable(&self, cid: &str) -> Result<Option<bool>> {
        let holders = self.holders(cid)?;
        if holders.is_empty() {
            return Ok(None);
        }
        if self.denied(&[cid])? {
            return Ok(Some(false));
        }
        for p in &holders {
            if self.denied(&[p])? {
                continue;
            }
            let roots: Vec<String> = {
                let c = self.read();
                let mut st = c.prepare_cached("SELECT cid FROM versions WHERE pin = ?1 AND content_cid = ?2 AND removed = 0")?;
                st.query_map(params![p, cid], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?
            };
            if roots.is_empty() || roots.iter().any(|v| !self.denied(&[v]).unwrap_or(true)) {
                return Ok(Some(true));
            }
        }
        Ok(Some(false))
    }

    pub fn denied(&self, targets: &[&str]) -> Result<bool> {
        let c = self.read();
        let mut st = c.prepare_cached("SELECT 1 FROM denylist WHERE target = ?1")?;
        for t in targets {
            if st.exists([t])? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `denied` for each of several things that have two names.
    pub fn denied_pairs(&self, pairs: &[[&str; 2]]) -> Result<Vec<bool>> {
        let c = self.read();
        if !c.prepare_cached("SELECT 1 FROM denylist LIMIT 1")?.exists([])? {
            return Ok(vec![false; pairs.len()]);
        }
        let mut st = c.prepare_cached("SELECT 1 FROM denylist WHERE target IN (?1, ?2)")?;
        pairs.iter().map(|[a, b]| Ok(st.exists([a, b])?)).collect()
    }

    /// Which of `cids` are on the denylist.
    pub fn denied_among(&self, cids: &[kunai_core::cids::Cid]) -> Result<std::collections::HashSet<kunai_core::cids::Cid>> {
        let c = self.read();
        let mut out = std::collections::HashSet::new();
        // Usually there is nothing to look for.
        if !c.prepare_cached("SELECT 1 FROM denylist LIMIT 1")?.exists([])? {
            return Ok(out);
        }
        let mut st = c.prepare_cached("SELECT 1 FROM denylist WHERE target = ?1")?;
        for cid in cids {
            if st.exists([cid.to_string()])? {
                out.insert(*cid);
            }
        }
        Ok(out)
    }

    /// Live pins to republish, stalest first: never put, then by the time
    /// of the last successful put. The names alone: a cycle takes hours, and
    /// each record is read when its turn comes.
    pub fn pins_to_republish(&self) -> Result<Vec<String>> {
        let c = self.read();
        let mut st = c.prepare_cached("SELECT id FROM pins WHERE removed = 0 ORDER BY ipns_put IS NOT NULL, ipns_put, updated, id")?;
        let rows = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Record a successful IPNS put of `record`; ignored if the pin has a
    /// newer record by now.
    pub fn ipns_put_ok(&self, pin: &str, record: &[u8], at: u64) -> Result<()> {
        self.conn().execute("UPDATE pins SET ipns_put = ?3 WHERE id = ?1 AND ipns = ?2", params![pin, record, at])?;
        Ok(())
    }

    /// Seconds since the stalest live record was last put (or, never put,
    /// since it was received), and how many were never put.
    pub fn ipns_staleness(&self, now: u64) -> Result<(Option<u64>, u64)> {
        let c = self.read();
        // Through the index on (removed, ipns_put): of the pins that were put,
        // only the first is read.
        let oldest: Option<i64> = c
            .prepare_cached(
                "SELECT min(t) FROM (SELECT min(ipns_put) AS t FROM pins WHERE removed = 0 AND ipns_put IS NOT NULL
                 UNION ALL SELECT min(updated) FROM pins WHERE removed = 0 AND ipns_put IS NULL)",
            )?
            .query_row([], |r| r.get(0))?;
        let never: u64 = c.prepare_cached("SELECT count(*) FROM pins WHERE removed = 0 AND ipns_put IS NULL")?.query_row([], |r| r.get(0))?;
        Ok((oldest.map(|t| now.saturating_sub(t.max(0) as u64)), never))
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn().execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)", params![key, value])?;
        Ok(())
    }

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self.read().prepare_cached("SELECT value FROM meta WHERE key = ?1")?.query_row([key], |r| r.get(0)).optional()?)
    }

    /// The account a pin is linked to.
    pub fn claim_of(&self, pin: &str) -> Result<Option<String>> {
        Ok(self.read().prepare_cached("SELECT account FROM claims WHERE pin = ?1")?.query_row([pin], |r| r.get(0)).optional()?)
    }

    /// The plan an operator set for an account.
    pub fn account_plan(&self, account: &str) -> Result<Option<String>> {
        Ok(self.read().prepare_cached("SELECT plan FROM accounts WHERE id = ?1")?.query_row([account], |r| r.get(0)).optional()?)
    }

    /// (blocks, bytes) a pin stores.
    pub fn usage(&self, pin: &str) -> Result<(u64, u64)> {
        Ok(self
            .read()
            .prepare_cached("SELECT blocks, bytes FROM usage WHERE pin = ?1")?
            .query_row([pin], |r| Ok((r.get::<_, i64>(0)?.max(0) as u64, r.get::<_, i64>(1)?.max(0) as u64)))
            .optional()?
            .unwrap_or((0, 0)))
    }

    /// (pins, bytes) stored by the pins linked to an account. A claim made
    /// before its pin's first version links the pin but is not one of the
    /// account's pins until the pin is published.
    pub fn account_usage(&self, account: &str) -> Result<(u64, u64)> {
        self.account_usage_except(account, "")
    }

    /// `account_usage` leaving out one pin (the one a claim would move).
    pub fn account_usage_except(&self, account: &str, pin: &str) -> Result<(u64, u64)> {
        Ok(self
            .read()
            .prepare_cached(
                "SELECT count(p.id), coalesce(sum(u.bytes), 0) FROM claims c
             LEFT JOIN pins p ON p.id = c.pin AND p.removed = 0
             LEFT JOIN usage u ON u.pin = c.pin
             WHERE c.account = ?1 AND c.pin != ?2",
            )?
            .query_row(params![account, pin], |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)?.max(0) as u64)))?)
    }

    /// The largest file, most files and most bytes of any live version of
    /// a pin, as they were counted when each version was published. A
    /// repository version whose counts were not kept (rebuilt by
    /// `reindex`, D87) adds nothing here.
    pub fn version_maxima(&self, pin: &str) -> Result<(u64, u64, u64)> {
        Ok(self
            .read()
            .prepare_cached(
                "SELECT coalesce(max(CASE WHEN v.tree THEN ts.largest ELSE v.bytes END), 0),
                    coalesce(max(v.files), 0), coalesce(max(v.bytes), 0)
             FROM versions v
             LEFT JOIN tree_stats ts ON ts.cid = v.content_cid
             WHERE v.pin = ?1 AND v.removed = 0",
            )?
            .query_row([pin], |r| Ok((r.get::<_, i64>(0)?.max(0) as u64, r.get::<_, i64>(1)?.max(0) as u64, r.get::<_, i64>(2)?.max(0) as u64)))?)
    }

    /// (blocks, bytes) a pin has staged and not yet published.
    pub fn staged_usage(&self, pin: &str) -> Result<(u64, u64)> {
        Ok(self
            .read()
            .prepare_cached("SELECT blocks, bytes FROM staged_usage WHERE pin = ?1")?
            .query_row([pin], |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)))
            .optional()?
            .unwrap_or((0, 0)))
    }

    /// Whether kunai wants `cid` in Kubo: the head record of a live pin, or
    /// the record or root tree of a version one of its names points at, and
    /// still served. Older versions are found from there (D275). Content never is.
    pub fn wanted_in_kubo(&self, cid: &str) -> Result<bool> {
        let named = {
            let c = self.read();
            c.prepare_cached("SELECT 1 FROM held h JOIN pins p ON p.id = h.pin AND p.head_cid = h.cid WHERE h.cid = ?1 AND p.removed = 0")?.exists([cid])?
                || c.prepare_cached(
                    "SELECT 1 FROM versions v JOIN pins p ON p.id = v.pin
                     WHERE v.cid = ?1 AND p.removed = 0 AND EXISTS (SELECT 1 FROM refs r WHERE r.pin = v.pin AND r.n = v.n)",
                )?
                .exists([cid])?
                || c.prepare_cached(
                    "SELECT 1 FROM versions v JOIN pins p ON p.id = v.pin
                     WHERE v.content_cid = ?1 AND v.tree = 1 AND v.removed = 0 AND p.removed = 0
                       AND EXISTS (SELECT 1 FROM refs r WHERE r.pin = v.pin AND r.n = v.n)",
                )?
                .exists([cid])?
        };
        Ok(named && self.block_servable(cid)? == Some(true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An index of protocol 1 is refused with a message that says what to
    /// do, and is left as it was.
    #[test]
    fn an_old_index_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        for v in [0, 1, 4, 5] {
            let path = dir.path().join(format!("{v}.db"));
            let path = path.to_str().unwrap();
            {
                let c = Connection::open(path).unwrap();
                c.execute_batch(&format!(
                    "CREATE TABLE pins (id TEXT PRIMARY KEY, private INTEGER NOT NULL); INSERT INTO pins VALUES ('p', 0); PRAGMA user_version = {v};"
                ))
                .unwrap();
            }
            let before = std::fs::read(path).unwrap();
            let e = Db::open(path).err().expect("refused").to_string();
            assert!((e.contains("protocol 1") || v == 5) && e.contains("older kunai") && e.contains("empty KUNAI_DATA"), "{e}");
            assert_eq!(std::fs::read(path).unwrap(), before);
        }
        let path = dir.path().join("new.db");
        let path = path.to_str().unwrap();
        Db::open(path).unwrap();
        Db::open(path).unwrap();
        Connection::open(path).unwrap().execute_batch("PRAGMA user_version = 99").unwrap();
        assert!(Db::open(path).err().unwrap().to_string().contains("knows up to"));
    }

    /// Totals follow what happens to the staged rows.
    #[test]
    fn staged_blocks_are_counted() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path().join("k.db").to_str().unwrap()).unwrap();
        let c = db.conn();
        c.execute_batch("INSERT INTO staged VALUES ('p', 'a', 'x', 10, 0), ('p', 'b', 'y', 5, 0), ('q', 'a', 'x', 10, 0);").unwrap();
        c.execute("INSERT INTO staged VALUES ('p', 'a', 'x', 10, 7) ON CONFLICT(pin, cid) DO UPDATE SET expires = 7", []).unwrap();
        c.execute("DELETE FROM staged WHERE pin = 'p' AND cid = 'b'", []).unwrap();
        c.execute("DELETE FROM staged WHERE pin = 'q'", []).unwrap();
        drop(c);
        assert_eq!((db.staged_usage("p").unwrap(), db.staged_usage("q").unwrap()), ((1, 10), (0, 0)));
    }

    /// While the disk is busy, commits go on being written; none of them is
    /// reported, and one flush serves them all.
    #[test]
    fn nobody_is_told_before_the_disk_has_it() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path().join("k.db").to_str().unwrap()).unwrap();
        db.set_meta("first", "1").unwrap();
        let before = db.commits();
        assert_eq!(before.0, before.1, "one at a time, each has a flush of its own");
        let told = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let busy = db.0.disk.file.lock().unwrap(); // a flush waits here
        let all: Vec<_> = (0..20)
            .map(|i| {
                let (db, told) = (db.clone(), told.clone());
                std::thread::spawn(move || {
                    db.set_meta(&format!("k{i}"), "x").unwrap();
                    told.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                })
            })
            .collect();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while db.commits().0 < before.0 + 20 {
            assert!(std::time::Instant::now() < until, "writers wait for the disk while they hold the connection");
            std::thread::yield_now();
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(told.load(std::sync::atomic::Ordering::SeqCst), 0, "told before it was on the disk");
        drop(busy);
        all.into_iter().for_each(|t| t.join().unwrap());
        let (commits, flushes) = db.commits();
        assert_eq!(commits, before.0 + 20);
        assert!(flushes <= before.1 + 2, "{} flushes for 20 commits", flushes - before.1);
    }

    /// Whoever only read what another had just committed waits for it too,
    /// and many who erase share one emptying of the log.
    #[test]
    fn a_reader_can_wait_and_the_log_is_emptied_once_for_many() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path().join("k.db").to_str().unwrap()).unwrap();
        db.set_meta("a", "1").unwrap();
        db.settle();
        assert!(db.0.disk.down.lock().unwrap().0 >= db.commits().0);
        let n = std::cell::Cell::new(0);
        let count = |_: &Connection| n.set(n.get() + 1);
        db.emptied(count);
        db.emptied(count);
        assert_eq!(n.get(), 1, "nothing was written since");
        db.set_meta("a", "2").unwrap();
        db.emptied(count);
        assert_eq!(n.get(), 2);
    }
}
