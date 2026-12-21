//! The index database. Pins, versions and IPNS records can be rebuilt from
//! the block store (see `admin::reindex`). Aliases, keychains and the
//! denylist are local to an instance and need backups.
//!
//! Nothing secret is ever written here: no seeds, pin keys, content keys or
//! link keys. Private pins store no titles or languages.

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Clone)]
pub struct Db(Arc<Mutex<Connection>>);

const SCHEMA: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;
CREATE TABLE IF NOT EXISTS pins (
    id          TEXT PRIMARY KEY,
    private     INTEGER NOT NULL,
    seq         INTEGER NOT NULL,
    head_cid    TEXT NOT NULL,
    version_cid TEXT NOT NULL,
    latest_n    INTEGER NOT NULL,
    generation  INTEGER,
    ipns        BLOB NOT NULL,
    created     INTEGER NOT NULL,
    updated     INTEGER NOT NULL,
    removed     INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS versions (
    pin         TEXT NOT NULL REFERENCES pins(id),
    n           INTEGER NOT NULL,
    cid         TEXT NOT NULL UNIQUE,
    content_cid TEXT NOT NULL,
    created     INTEGER NOT NULL,
    title       TEXT,
    mime        TEXT,
    lang        TEXT,
    removed     INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (pin, n)
);
CREATE TABLE IF NOT EXISTS aliases (
    alias   TEXT PRIMARY KEY,
    pin     TEXT NOT NULL,
    created INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS keychains (
    credential TEXT PRIMARY KEY,
    auth_key   BLOB NOT NULL,
    data       BLOB NOT NULL,
    version    INTEGER NOT NULL,
    updated    INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS kubo_unpins (
    cid          TEXT PRIMARY KEY,
    remove_block INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS denylist (
    target  TEXT PRIMARY KEY,
    reason  TEXT NOT NULL,
    created INTEGER NOT NULL
);
"#;

/// Schema version 1: block references. One row per block per version that
/// uses it (kind `content` or `version`, with the version's number) and one
/// for each pin's current head record (kind `head`, n = 0). A block is kept
/// while any row names it. `mh` is the block's multihash in hex: Kubo stores
/// blocks by multihash, so a raw block and a dag-cbor block with the same
/// bytes are one block there.
const REFS: &str = r#"
CREATE TABLE IF NOT EXISTS refs (
    cid  TEXT NOT NULL,
    mh   TEXT NOT NULL,
    pin  TEXT NOT NULL,
    n    INTEGER NOT NULL,
    kind TEXT NOT NULL,
    PRIMARY KEY (cid, pin, n, kind)
);
CREATE INDEX IF NOT EXISTS refs_pin ON refs(pin, n);
CREATE INDEX IF NOT EXISTS refs_mh ON refs(mh);
"#;

pub const SCHEMA_VERSION: i64 = 2;

/// The multihash of a CID, as stored in `refs.mh`.
pub fn mh(cid: &str) -> String {
    match kunai_core::cids::parse(cid) {
        Ok(c) => c.hash().digest().iter().map(|b| format!("{b:02x}")).collect(),
        Err(_) => cid.to_string(),
    }
}

/// Upgrade an index in place. Version 0 (milestones 1 to 7) kept one row
/// per block in `blocks`, keyed by CID, so a block shared by two pins or two
/// versions had one owner. Version 1 replaces it with `refs`, rebuilt from
/// the pins and versions tables: the head of every live pin, the version
/// record of every version of a live pin, and the content of every version
/// not removed.
fn migrate(c: &mut Connection) -> Result<()> {
    let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if v > SCHEMA_VERSION {
        anyhow::bail!("the index database is schema version {v}; this kunai-server knows up to {SCHEMA_VERSION}");
    }
    if v < 1 {
        migrate_0_to_1(c)?;
    }
    if v < 2 {
        migrate_1_to_2(c)?;
    }
    Ok(())
}

/// Version 2: the time of each pin's last successful IPNS put
/// (`pins.ipns_put`, NULL when its current record was never put), so the
/// republisher goes stalest first, and a `meta` table for the last
/// republish cycle's numbers.
fn migrate_1_to_2(c: &mut Connection) -> Result<()> {
    let tx = c.transaction()?;
    let has: bool = tx.query_row("SELECT count(*) FROM pragma_table_info('pins') WHERE name = 'ipns_put'", [], |r| r.get::<_, i64>(0))? > 0;
    if !has {
        tx.execute_batch("ALTER TABLE pins ADD COLUMN ipns_put INTEGER;")?;
    }
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS pins_ipns_put ON pins(removed, ipns_put);
         CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         PRAGMA user_version = 2;",
    )?;
    tx.commit()?;
    Ok(())
}

fn migrate_0_to_1(c: &mut Connection) -> Result<()> {
    let tx = c.transaction()?;
    tx.execute_batch(REFS)?;
    let mut rows: Vec<(String, String, u64, &str)> = vec![];
    {
        let mut st = tx.prepare("SELECT id, head_cid FROM pins WHERE removed = 0")?;
        for r in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (pin, head) = r?;
            rows.push((head, pin, 0, "head"));
        }
        let mut st = tx.prepare(
            "SELECT v.pin, v.n, v.cid, v.content_cid, v.removed FROM versions v JOIN pins p ON p.id = v.pin WHERE p.removed = 0",
        )?;
        for r in st.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, u64>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, bool>(4)?))
        })? {
            let (pin, n, cid, content, removed) = r?;
            rows.push((cid, pin.clone(), n, "version"));
            if !removed {
                rows.push((content, pin, n, "content"));
            }
        }
    }
    for (cid, pin, n, kind) in &rows {
        tx.execute("INSERT OR IGNORE INTO refs (cid, mh, pin, n, kind) VALUES (?1, ?2, ?3, ?4, ?5)", params![cid, mh(cid), pin, n, kind])?;
    }
    tx.execute_batch("DROP INDEX IF EXISTS blocks_pin; DROP TABLE IF EXISTS blocks;")?;
    tx.execute_batch("PRAGMA user_version = 1;")?;
    tx.commit()?;
    Ok(())
}

/// Add a reference (idempotent).
pub fn add_ref(c: &Connection, cid: &str, pin: &str, n: u64, kind: &str) -> rusqlite::Result<()> {
    c.execute("INSERT OR IGNORE INTO refs (cid, mh, pin, n, kind) VALUES (?1, ?2, ?3, ?4, ?5)", params![cid, mh(cid), pin, n, kind])?;
    Ok(())
}

/// One reference to a block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ref {
    pub pin: String,
    pub n: u64,
    pub kind: String,
}

#[derive(Debug, Clone)]
pub struct PinRow {
    pub id: String,
    pub private: bool,
    pub seq: u64,
    pub head_cid: String,
    pub version_cid: String,
    pub latest_n: u64,
    pub generation: Option<u64>,
    pub ipns: Vec<u8>,
    pub created: u64,
    pub updated: u64,
    pub removed: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct VersionRow {
    pub n: u64,
    pub cid: String,
    pub content_cid: String,
    pub created: u64,
    pub title: Option<String>,
    pub mime: Option<String>,
    pub lang: Option<String>,
    pub removed: bool,
    #[serde(skip)]
    pub pin: String,
}

fn pin_row(r: &rusqlite::Row) -> rusqlite::Result<PinRow> {
    Ok(PinRow {
        id: r.get(0)?,
        private: r.get(1)?,
        seq: r.get(2)?,
        head_cid: r.get(3)?,
        version_cid: r.get(4)?,
        latest_n: r.get(5)?,
        generation: r.get(6)?,
        ipns: r.get(7)?,
        created: r.get(8)?,
        updated: r.get(9)?,
        removed: r.get(10)?,
    })
}

const PIN_COLS: &str = "id, private, seq, head_cid, version_cid, latest_n, generation, ipns, created, updated, removed";
const VERSION_COLS: &str = "n, cid, content_cid, created, title, mime, lang, removed, pin";

fn version_row(r: &rusqlite::Row) -> rusqlite::Result<VersionRow> {
    Ok(VersionRow {
        n: r.get(0)?,
        cid: r.get(1)?,
        content_cid: r.get(2)?,
        created: r.get(3)?,
        title: r.get(4)?,
        mime: r.get(5)?,
        lang: r.get(6)?,
        removed: r.get(7)?,
        pin: r.get(8)?,
    })
}

impl Db {
    pub fn open(path: &str) -> Result<Self> {
        let mut c = Connection::open(path)?;
        c.execute_batch(SCHEMA)?;
        migrate(&mut c)?;
        Ok(Db(Arc::new(Mutex::new(c))))
    }

    pub fn conn(&self) -> MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn pin(&self, id: &str) -> Result<Option<PinRow>> {
        Ok(self.conn().query_row(&format!("SELECT {PIN_COLS} FROM pins WHERE id = ?1"), [id], pin_row).optional()?)
    }

    pub fn live_pins(&self) -> Result<Vec<PinRow>> {
        let c = self.conn();
        let mut st = c.prepare(&format!("SELECT {PIN_COLS} FROM pins WHERE removed = 0"))?;
        let rows = st.query_map([], pin_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn versions(&self, pin: &str) -> Result<Vec<VersionRow>> {
        let c = self.conn();
        let mut st = c.prepare(&format!("SELECT {VERSION_COLS} FROM versions WHERE pin = ?1 ORDER BY n DESC"))?;
        let rows = st.query_map([pin], version_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Up to `limit` versions with n below `before` (all if None), newest first.
    pub fn versions_page(&self, pin: &str, before: Option<u64>, limit: u64) -> Result<Vec<VersionRow>> {
        let c = self.conn();
        let mut st = c.prepare(&format!("SELECT {VERSION_COLS} FROM versions WHERE pin = ?1 AND n < ?2 ORDER BY n DESC LIMIT ?3"))?;
        let rows = st.query_map(params![pin, before.unwrap_or(u64::MAX >> 1), limit], version_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// The newest version below `n` that its author has not removed.
    pub fn newest_remaining(&self, pin: &str, below: u64) -> Result<Option<VersionRow>> {
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT {VERSION_COLS} FROM versions WHERE pin = ?1 AND n < ?2 AND removed = 0 ORDER BY n DESC LIMIT 1"),
                params![pin, below],
                version_row,
            )
            .optional()?)
    }

    pub fn version_count(&self, pin: &str) -> Result<u64> {
        Ok(self.conn().query_row("SELECT count(*) FROM versions WHERE pin = ?1", [pin], |r| r.get(0))?)
    }

    pub fn version_by_n(&self, pin: &str, n: u64) -> Result<Option<VersionRow>> {
        Ok(self
            .conn()
            .query_row(&format!("SELECT {VERSION_COLS} FROM versions WHERE pin = ?1 AND n = ?2"), params![pin, n], version_row)
            .optional()?)
    }

    pub fn version_by_cid(&self, cid: &str) -> Result<Option<VersionRow>> {
        Ok(self
            .conn()
            .query_row(&format!("SELECT {VERSION_COLS} FROM versions WHERE cid = ?1"), [cid], version_row)
            .optional()?)
    }

    /// Every live reference to a block.
    pub fn refs(&self, cid: &str) -> Result<Vec<Ref>> {
        let c = self.conn();
        let mut st = c.prepare("SELECT pin, n, kind FROM refs WHERE cid = ?1")?;
        let rows = st.query_map([cid], |r| Ok(Ref { pin: r.get(0)?, n: r.get(1)?, kind: r.get(2)? }))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// The distinct CIDs a pin references.
    pub fn cids_of(&self, pin: &str) -> Result<Vec<String>> {
        let c = self.conn();
        let mut st = c.prepare("SELECT DISTINCT cid FROM refs WHERE pin = ?1")?;
        let rows = st.query_map([pin], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Every CID with at least one live reference.
    pub fn live_cids(&self) -> Result<Vec<String>> {
        let c = self.conn();
        let mut st = c.prepare("SELECT DISTINCT cid FROM refs ORDER BY cid")?;
        let rows = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Other CIDs with live references and the same multihash as `cid`.
    pub fn same_hash(&self, cid: &str) -> Result<Vec<String>> {
        let c = self.conn();
        let mut st = c.prepare("SELECT DISTINCT cid FROM refs WHERE mh = ?1 AND cid != ?2")?;
        let rows = st.query_map(params![mh(cid), cid], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Whether one reference is denied: its pin is, or, for a version's
    /// blocks, that version's record is.
    pub fn ref_denied(&self, r: &Ref) -> Result<bool> {
        if self.denied(&[&r.pin])? {
            return Ok(true);
        }
        if r.kind != "head" {
            if let Some(v) = self.version_by_n(&r.pin, r.n)? {
                return self.denied(&[&v.cid]);
            }
        }
        Ok(false)
    }

    /// Whether a block may be served: something references it, its CID is
    /// not denied, and at least one reference is not denied. `None` when
    /// nothing references it.
    pub fn block_servable(&self, cid: &str) -> Result<Option<bool>> {
        let refs = self.refs(cid)?;
        if refs.is_empty() {
            return Ok(None);
        }
        if self.denied(&[cid])? {
            return Ok(Some(false));
        }
        for r in &refs {
            if !self.ref_denied(r)? {
                return Ok(Some(true));
            }
        }
        Ok(Some(false))
    }

    pub fn denied(&self, targets: &[&str]) -> Result<bool> {
        let c = self.conn();
        let mut st = c.prepare("SELECT 1 FROM denylist WHERE target = ?1")?;
        for t in targets {
            if st.exists([t])? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Live pins to republish, stalest first: never put, then by the time
    /// of the last successful put.
    pub fn pins_to_republish(&self) -> Result<Vec<PinRow>> {
        let c = self.conn();
        let mut st = c.prepare(&format!(
            "SELECT {PIN_COLS} FROM pins WHERE removed = 0 ORDER BY ipns_put IS NOT NULL, ipns_put, updated, id"
        ))?;
        let rows = st.query_map([], pin_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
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
        let c = self.conn();
        let oldest: Option<i64> = c.query_row("SELECT min(coalesce(ipns_put, updated)) FROM pins WHERE removed = 0", [], |r| r.get(0))?;
        let never: u64 = c.query_row("SELECT count(*) FROM pins WHERE removed = 0 AND ipns_put IS NULL", [], |r| r.get(0))?;
        Ok((oldest.map(|t| now.saturating_sub(t.max(0) as u64)), never))
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn().execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)", params![key, value])?;
        Ok(())
    }

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self.conn().query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    pub fn alias(&self, alias: &str) -> Result<Option<String>> {
        Ok(self.conn().query_row("SELECT pin FROM aliases WHERE alias = ?1", [alias], |r| r.get(0)).optional()?)
    }
}
