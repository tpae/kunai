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

/// Schema version 3: references follow links (D78). `held` has one row per
/// block a pin keeps, with a count of what keeps it inside that pin: the
/// versions naming it as their content or root tree, the tree blocks and
/// chunk lists linking to it, and, for records, the version or head that
/// is it. `data` marks blocks of a version's content graph, whose links are
/// followed; records (version and head) are kept by their own rows only.
/// `size` is NULL until known (rows migrated from schema 2 are filled in
/// by `AppState::backfill`).
const V3: &str = r#"
CREATE TABLE IF NOT EXISTS held (
    pin   TEXT NOT NULL,
    cid   TEXT NOT NULL,
    mh    TEXT NOT NULL,
    size  INTEGER,
    count INTEGER NOT NULL,
    data  INTEGER NOT NULL,
    PRIMARY KEY (pin, cid)
);
CREATE INDEX IF NOT EXISTS held_cid ON held(cid);
CREATE INDEX IF NOT EXISTS held_mh ON held(mh);
CREATE TABLE IF NOT EXISTS staged (
    pin     TEXT NOT NULL,
    cid     TEXT NOT NULL,
    mh      TEXT NOT NULL,
    size    INTEGER NOT NULL,
    expires INTEGER NOT NULL,
    PRIMARY KEY (pin, cid)
);
CREATE INDEX IF NOT EXISTS staged_cid ON staged(cid);
CREATE INDEX IF NOT EXISTS staged_mh ON staged(mh);
CREATE INDEX IF NOT EXISTS staged_expires ON staged(expires);
CREATE TABLE IF NOT EXISTS gc_queue (
    id  INTEGER PRIMARY KEY AUTOINCREMENT,
    pin TEXT NOT NULL,
    cid TEXT NOT NULL,
    op  TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS gc_blocks (
    cid    TEXT PRIMARY KEY
);
CREATE TABLE IF NOT EXISTS tree_stats (
    cid     TEXT NOT NULL,
    private INTEGER NOT NULL,
    kind    TEXT NOT NULL,
    files   INTEGER NOT NULL,
    bytes   INTEGER NOT NULL,
    largest INTEGER NOT NULL,
    git     BLOB,
    PRIMARY KEY (cid, private)
);
CREATE TABLE IF NOT EXISTS usage (
    pin    TEXT PRIMARY KEY,
    blocks INTEGER NOT NULL,
    bytes  INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS accounts (
    id      TEXT PRIMARY KEY,
    plan    TEXT NOT NULL,
    updated INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS claims (
    pin     TEXT PRIMARY KEY,
    account TEXT NOT NULL,
    created INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS claims_account ON claims(account);
CREATE INDEX IF NOT EXISTS versions_content ON versions(content_cid);
"#;

/// Schema version 4: Kubo off the request path (D122).
///
/// `kubo_queue` holds what Kubo has still to be told, written in the same
/// transaction as the change it follows from; see `kubo_queue` (the module)
/// for the operations. `next` is when a failed one is tried again, in
/// milliseconds. `kubo_withheld` names repository roots kunai does not pin
/// in Kubo because a denied block is somewhere below them (D125).
///
/// `staged_usage` is the count and size of each pin's staged blocks, kept
/// by triggers so that no code path can forget it: adding them up anew for
/// every staging request made a large publish quadratic (D126).
const V4: &str = r#"
CREATE TABLE IF NOT EXISTS kubo_queue (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    pin      TEXT NOT NULL,
    op       TEXT NOT NULL,
    cid      TEXT NOT NULL DEFAULT '',
    first    INTEGER NOT NULL DEFAULT 0,
    last     INTEGER NOT NULL DEFAULT -1,
    blocks   BLOB,
    whole    INTEGER NOT NULL DEFAULT 0,
    created  INTEGER NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    next     INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS kubo_queue_pin ON kubo_queue(pin, id) WHERE op != 'ipns';
CREATE INDEX IF NOT EXISTS kubo_queue_ipns ON kubo_queue(pin, id) WHERE op = 'ipns';
CREATE INDEX IF NOT EXISTS kubo_queue_removals ON kubo_queue(created) WHERE op IN ('unpin', 'drop');
CREATE TABLE IF NOT EXISTS kubo_withheld (
    root   TEXT NOT NULL,
    target TEXT NOT NULL,
    PRIMARY KEY (root, target)
);
CREATE INDEX IF NOT EXISTS kubo_withheld_target ON kubo_withheld(target);
CREATE TABLE IF NOT EXISTS staged_usage (
    pin    TEXT PRIMARY KEY,
    blocks INTEGER NOT NULL,
    bytes  INTEGER NOT NULL
);
CREATE TRIGGER IF NOT EXISTS staged_added AFTER INSERT ON staged BEGIN
    INSERT INTO staged_usage (pin, blocks, bytes) VALUES (new.pin, 1, new.size)
      ON CONFLICT(pin) DO UPDATE SET blocks = blocks + 1, bytes = bytes + excluded.bytes;
END;
CREATE TRIGGER IF NOT EXISTS staged_removed AFTER DELETE ON staged BEGIN
    UPDATE staged_usage SET blocks = blocks - 1, bytes = bytes - old.size WHERE pin = old.pin;
    DELETE FROM staged_usage WHERE pin = old.pin AND blocks <= 0;
END;
"#;

/// What a checked block of a repository adds up to (see `repo::verify`):
/// `blob` (a file or symlink block), `chunks` (a chunk list) or `tree`
/// (a tree block, its parts flattened), with the files and bytes below it
/// counted as a snapshot counts them, the largest file, and, for public
/// pins, the git ID it was checked against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stats {
    pub kind: String,
    pub files: u64,
    pub bytes: u64,
    pub largest: u64,
    pub git: Option<Vec<u8>>,
}

pub fn stats(c: &Connection, cid: &str, private: bool) -> rusqlite::Result<Option<Stats>> {
    c.prepare_cached("SELECT kind, files, bytes, largest, git FROM tree_stats WHERE cid = ?1 AND private = ?2")?
        .query_row(params![cid, private], |r| Ok(Stats { kind: r.get(0)?, files: r.get(1)?, bytes: r.get(2)?, largest: r.get(3)?, git: r.get(4)? }))
        .optional()
}

pub fn put_stats(c: &Connection, cid: &str, private: bool, st: &Stats) -> rusqlite::Result<()> {
    c.prepare_cached("INSERT OR REPLACE INTO tree_stats (cid, private, kind, files, bytes, largest, git) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)")?
        .execute(params![cid, private, st.kind, st.files, st.bytes, st.largest, st.git])?;
    Ok(())
}

/// The size a pin holds a block at, if it holds it.
pub fn held_size(c: &Connection, pin: &str, cid: &str) -> rusqlite::Result<Option<Option<u64>>> {
    c.prepare_cached("SELECT size FROM held WHERE pin = ?1 AND cid = ?2")?.query_row(params![pin, cid], |r| r.get(0)).optional()
}

pub fn staged_size(c: &Connection, pin: &str, cid: &str) -> rusqlite::Result<Option<u64>> {
    c.prepare_cached("SELECT size FROM staged WHERE pin = ?1 AND cid = ?2")?.query_row(params![pin, cid], |r| r.get(0)).optional()
}

pub const SCHEMA_VERSION: i64 = 4;

/// The multihash of a CID, as stored in `held.mh` and `staged.mh`.
pub fn mh(cid: &str) -> String {
    match kunai_core::cids::parse(cid) {
        Ok(c) => mh_of(&c),
        Err(_) => cid.to_string(),
    }
}

pub fn mh_of(c: &kunai_core::cids::Cid) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    c.hash().digest().iter().flat_map(|b| [HEX[(b >> 4) as usize] as char, HEX[(b & 15) as usize] as char]).collect()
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
    if v < 3 {
        migrate_2_to_3(c)?;
    }
    if v < 4 {
        migrate_3_to_4(c)?;
    }
    Ok(())
}

/// Version 4: the Kubo queue and the staged totals. Unpins an older server
/// still owed Kubo (`kubo_unpins`) become queued ones; `gc_blocks` no
/// longer says how Kubo pinned a block.
fn migrate_3_to_4(c: &mut Connection) -> Result<()> {
    let tx = c.transaction()?;
    tx.execute_batch(V4)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS kubo_unpins (cid TEXT PRIMARY KEY, remove_block INTEGER NOT NULL);
         INSERT INTO kubo_queue (pin, op, cid, created) SELECT '', 'unpin', cid, unixepoch() FROM kubo_unpins;
         DROP TABLE kubo_unpins;
         INSERT INTO staged_usage (pin, blocks, bytes) SELECT pin, count(*), sum(size) FROM staged GROUP BY pin;",
    )?;
    let direct: bool =
        tx.query_row("SELECT count(*) FROM pragma_table_info('gc_blocks') WHERE name = 'direct'", [], |r| r.get::<_, i64>(0))? > 0;
    if direct {
        tx.execute_batch("ALTER TABLE gc_blocks DROP COLUMN direct;")?;
    }
    tx.execute_batch("PRAGMA user_version = 4;")?;
    tx.commit()?;
    Ok(())
}

/// Version 3: `refs` (one row per block per version) becomes `held` (one
/// row per block per pin, with a count). Every schema-2 reference is a
/// root: a version's record, its content block, or the head. Sizes are
/// unknown here and filled in from the block store on the next start.
/// Versions gain `tree` and the `files` and `bytes` of their snapshot.
fn migrate_2_to_3(c: &mut Connection) -> Result<()> {
    let tx = c.transaction()?;
    tx.execute_batch(V3)?;
    for (col, ty) in [("tree", "INTEGER NOT NULL DEFAULT 0"), ("files", "INTEGER"), ("bytes", "INTEGER")] {
        let has: bool = tx.query_row("SELECT count(*) FROM pragma_table_info('versions') WHERE name = ?1", [col], |r| r.get::<_, i64>(0))? > 0;
        if !has {
            tx.execute_batch(&format!("ALTER TABLE versions ADD COLUMN {col} {ty};"))?;
        }
    }
    tx.execute_batch(
        "INSERT INTO held (pin, cid, mh, size, count, data)
           SELECT pin, cid, mh, NULL, count(*), max(kind = 'content') FROM refs GROUP BY pin, cid;
         DROP TABLE refs;
         PRAGMA user_version = 3;",
    )?;
    tx.commit()?;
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

/// Add `n` to a pin's count on a block, creating the row (and counting
/// the block in the pin's usage) if the pin did not hold it. Returns
/// whether the row is new.
pub fn hold(c: &Connection, pin: &str, cid: &str, size: Option<u64>, data: bool, n: i64) -> rusqlite::Result<bool> {
    let up = c.prepare_cached("UPDATE held SET count = count + ?3 WHERE pin = ?1 AND cid = ?2")?.execute(params![pin, cid, n])?;
    if up == 1 {
        return Ok(false);
    }
    c.prepare_cached("INSERT INTO held (pin, cid, mh, size, count, data) VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?
        .execute(params![pin, cid, mh(cid), size, n, data])?;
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

/// Queue a release of one count (`dec`) or of the whole row (`drop`) for
/// the garbage collector (see `gc`).
pub fn enqueue(c: &Connection, pin: &str, cid: &str, op: &str) -> rusqlite::Result<()> {
    c.prepare_cached("INSERT INTO gc_queue (pin, cid, op) VALUES (?1, ?2, ?3)")?.execute(params![pin, cid, op])?;
    Ok(())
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
    /// Whether the version is a repository (`content_cid` is its root tree).
    pub tree: bool,
    /// Files and bytes of the snapshot, when known.
    pub files: Option<u64>,
    pub bytes: Option<u64>,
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
const VERSION_COLS: &str = "n, cid, content_cid, created, title, mime, lang, removed, pin, tree, files, bytes";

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
        tree: r.get(9)?,
        files: r.get(10)?,
        bytes: r.get(11)?,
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

    /// Whether the index takes writes now: a write that is rolled back.
    /// Waits at most a second for another process's lock.
    pub fn writable(&self) -> bool {
        let c = self.conn();
        let _ = c.busy_timeout(std::time::Duration::from_secs(1));
        let r = c.execute_batch("BEGIN IMMEDIATE; INSERT OR REPLACE INTO meta (key, value) VALUES ('health', '');");
        let _ = c.execute_batch("ROLLBACK");
        let _ = c.busy_timeout(std::time::Duration::from_secs(5));
        r.is_ok()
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

    /// The pins that hold a block.
    pub fn holders(&self, cid: &str) -> Result<Vec<String>> {
        let c = self.conn();
        let mut st = c.prepare("SELECT pin FROM held WHERE cid = ?1")?;
        let rows = st.query_map([cid], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn holds(&self, pin: &str, cid: &str) -> Result<bool> {
        Ok(self.conn().prepare_cached("SELECT 1 FROM held WHERE pin = ?1 AND cid = ?2")?.exists(params![pin, cid])?)
    }

    pub fn staged_by(&self, pin: &str, cid: &str) -> Result<bool> {
        Ok(self.conn().prepare_cached("SELECT 1 FROM staged WHERE pin = ?1 AND cid = ?2")?.exists(params![pin, cid])?)
    }

    /// The distinct CIDs a pin holds.
    pub fn cids_of(&self, pin: &str) -> Result<Vec<String>> {
        let c = self.conn();
        let mut st = c.prepare("SELECT cid FROM held WHERE pin = ?1")?;
        let rows = st.query_map([pin], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Every CID some pin holds.
    pub fn live_cids(&self) -> Result<Vec<String>> {
        let c = self.conn();
        let mut st = c.prepare("SELECT DISTINCT cid FROM held ORDER BY cid")?;
        let rows = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Whether nothing holds or stages a block: it may be deleted.
    pub fn unused(&self, cid: &str) -> Result<bool> {
        let c = self.conn();
        Ok(!c.prepare_cached("SELECT 1 FROM held WHERE cid = ?1")?.exists([cid])?
            && !c.prepare_cached("SELECT 1 FROM staged WHERE cid = ?1")?.exists([cid])?)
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
                let c = self.conn();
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
        let c = self.conn();
        let mut st = c.prepare("SELECT 1 FROM denylist WHERE target = ?1")?;
        for t in targets {
            if st.exists([t])? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Which of `cids` are on the denylist.
    pub fn denied_among(&self, cids: &[kunai_core::cids::Cid]) -> Result<std::collections::HashSet<kunai_core::cids::Cid>> {
        let c = self.conn();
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

    /// The account a pin is linked to.
    pub fn claim_of(&self, pin: &str) -> Result<Option<String>> {
        Ok(self.conn().query_row("SELECT account FROM claims WHERE pin = ?1", [pin], |r| r.get(0)).optional()?)
    }

    /// The plan an operator set for an account.
    pub fn account_plan(&self, account: &str) -> Result<Option<String>> {
        Ok(self.conn().query_row("SELECT plan FROM accounts WHERE id = ?1", [account], |r| r.get(0)).optional()?)
    }

    /// (blocks, bytes) a pin stores.
    pub fn usage(&self, pin: &str) -> Result<(u64, u64)> {
        Ok(self
            .conn()
            .query_row("SELECT blocks, bytes FROM usage WHERE pin = ?1", [pin], |r| Ok((r.get::<_, i64>(0)?.max(0) as u64, r.get::<_, i64>(1)?.max(0) as u64)))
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
        Ok(self.conn().query_row(
            "SELECT count(p.id), coalesce(sum(u.bytes), 0) FROM claims c
             LEFT JOIN pins p ON p.id = c.pin AND p.removed = 0
             LEFT JOIN usage u ON u.pin = c.pin
             WHERE c.account = ?1 AND c.pin != ?2",
            params![account, pin],
            |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)?.max(0) as u64)),
        )?)
    }

    /// The largest file, most files and most bytes of any live version of
    /// a pin, as they were counted when each version was published. A
    /// repository version whose counts were not kept (rebuilt by
    /// `reindex`, D87) adds nothing here.
    pub fn version_maxima(&self, pin: &str) -> Result<(u64, u64, u64)> {
        Ok(self.conn().query_row(
            "SELECT coalesce(max(CASE WHEN v.tree THEN ts.largest ELSE v.bytes END), 0),
                    coalesce(max(v.files), 0), coalesce(max(v.bytes), 0)
             FROM versions v JOIN pins p ON p.id = v.pin
             LEFT JOIN tree_stats ts ON ts.cid = v.content_cid AND ts.private = p.private
             WHERE v.pin = ?1 AND v.removed = 0",
            [pin],
            |r| Ok((r.get::<_, i64>(0)?.max(0) as u64, r.get::<_, i64>(1)?.max(0) as u64, r.get::<_, i64>(2)?.max(0) as u64)),
        )?)
    }

    /// (blocks, bytes) a pin has staged and not yet published.
    pub fn staged_usage(&self, pin: &str) -> Result<(u64, u64)> {
        Ok(self
            .conn()
            .prepare_cached("SELECT blocks, bytes FROM staged_usage WHERE pin = ?1")?
            .query_row([pin], |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)))
            .optional()?
            .unwrap_or((0, 0)))
    }

    /// Whether kunai wants `cid` pinned in Kubo on its own account: the
    /// record of a live pin, or the content or root tree of a live version;
    /// still served, and not withheld. Blocks inside a repository are kept
    /// by the recursive pin on their root and are not wanted themselves.
    pub fn wanted_in_kubo(&self, cid: &str) -> Result<bool> {
        let named = {
            let c = self.conn();
            c.prepare_cached("SELECT 1 FROM held h JOIN pins p ON p.id = h.pin WHERE h.cid = ?1 AND h.data = 0 AND p.removed = 0")?
                .exists([cid])?
                || (c
                    .prepare_cached(
                        "SELECT 1 FROM versions v JOIN pins p ON p.id = v.pin WHERE v.content_cid = ?1 AND v.removed = 0 AND p.removed = 0",
                    )?
                    .exists([cid])?
                    && !c.prepare_cached("SELECT 1 FROM kubo_withheld WHERE root = ?1")?.exists([cid])?)
        };
        Ok(named && self.block_servable(cid)? == Some(true))
    }

    pub fn alias(&self, alias: &str) -> Result<Option<String>> {
        Ok(self.conn().query_row("SELECT pin FROM aliases WHERE alias = ?1", [alias], |r| r.get(0)).optional()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An index of the version before the Kubo queue: what that server
    /// still owed Kubo is queued, and staged blocks are counted.
    #[test]
    fn schema_3_owes_kubo_its_unpins() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kunai.db");
        let path = path.to_str().unwrap();
        {
            let c = Connection::open(path).unwrap();
            c.execute_batch(SCHEMA).unwrap();
            c.execute_batch(&V3.replace("cid    TEXT PRIMARY KEY\n", "cid    TEXT PRIMARY KEY,\n    direct INTEGER NOT NULL DEFAULT 0\n"))
                .unwrap();
            c.execute_batch(
                "ALTER TABLE pins ADD COLUMN ipns_put INTEGER;
                 CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 CREATE TABLE kubo_unpins (cid TEXT PRIMARY KEY, remove_block INTEGER NOT NULL);
                 INSERT INTO kubo_unpins VALUES ('bafyone', 1), ('bafytwo', 0);
                 INSERT INTO gc_blocks (cid, direct) VALUES ('bafythree', 1);
                 INSERT INTO staged VALUES ('p', 'a', 'x', 10, 0), ('p', 'b', 'y', 5, 0), ('q', 'a', 'x', 10, 0);
                 PRAGMA user_version = 3;",
            )
            .unwrap();
        }
        let db = Db::open(path).unwrap();
        assert_eq!(db.staged_usage("p").unwrap(), (2, 15));
        let c = db.conn();
        let owed: Vec<String> = c
            .prepare("SELECT op || ' ' || cid FROM kubo_queue ORDER BY cid")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(owed, ["unpin bafyone", "unpin bafytwo"]);
        assert_eq!(c.query_row("SELECT cid FROM gc_blocks", [], |r| r.get::<_, String>(0)).unwrap(), "bafythree");
        // Totals follow what happens to the rows.
        c.execute("INSERT INTO staged VALUES ('p', 'a', 'x', 10, 7) ON CONFLICT(pin, cid) DO UPDATE SET expires = 7", []).unwrap();
        c.execute("DELETE FROM staged WHERE pin = 'p' AND cid = 'b'", []).unwrap();
        c.execute("DELETE FROM staged WHERE pin = 'q'", []).unwrap();
        drop(c);
        assert_eq!((db.staged_usage("p").unwrap(), db.staged_usage("q").unwrap()), ((1, 10), (0, 0)));
    }
}
