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
CREATE TABLE IF NOT EXISTS blocks (
    cid  TEXT PRIMARY KEY,
    pin  TEXT NOT NULL,
    kind TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS blocks_pin ON blocks(pin);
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
CREATE TABLE IF NOT EXISTS denylist (
    target  TEXT PRIMARY KEY,
    reason  TEXT NOT NULL,
    created INTEGER NOT NULL
);
"#;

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
        let c = Connection::open(path)?;
        c.execute_batch(SCHEMA)?;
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

    /// The pin a block belongs to and its kind (`content`, `version`, `head`).
    pub fn block(&self, cid: &str) -> Result<Option<(String, String)>> {
        Ok(self
            .conn()
            .query_row("SELECT pin, kind FROM blocks WHERE cid = ?1", [cid], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?)
    }

    pub fn blocks_of(&self, pin: &str) -> Result<Vec<(String, String)>> {
        let c = self.conn();
        let mut st = c.prepare("SELECT cid, kind FROM blocks WHERE pin = ?1")?;
        let rows = st.query_map([pin], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn all_blocks(&self) -> Result<Vec<(String, String, String)>> {
        let c = self.conn();
        let mut st = c.prepare("SELECT cid, pin, kind FROM blocks")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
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

    pub fn alias(&self, alias: &str) -> Result<Option<String>> {
        Ok(self.conn().query_row("SELECT pin FROM aliases WHERE alias = ?1", [alias], |r| r.get(0)).optional()?)
    }
}
