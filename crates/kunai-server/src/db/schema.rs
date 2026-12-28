//! The tables, the migrations from older indexes, and the checks before one is opened.

use super::*;

/// The schema of protocol 2, as version 6 had it. It does not change any
/// more: what came later is in `MIGRATIONS`, which a new index goes through
/// as an old one does.
///
/// `held` has one row per block a pin keeps, with a count of what keeps it
/// inside that pin: the versions naming it as their content or root tree,
/// the tree blocks and chunk lists linking to it, and, for records, the
/// version or head that is it (D78). `data` marks blocks of a version's
/// content graph, whose links are followed; records (version and head) are
/// kept by their own rows only. `mh` is the block's multihash in hex: Kubo
/// stores blocks by multihash, so a raw block and a dag-cbor block with the
/// same bytes are one block there. `size` is NULL only inside a publish.
///
/// `pins.ipns_put` is the time of the last successful IPNS put, NULL when
/// the current record was never put: the republisher goes stalest first.
///
/// `kubo_queue` holds what Kubo has still to be told, written in the same
/// transaction as the change it follows from (D122); see `kubo_queue` (the
/// module) for the operations. `next` is when a failed one is tried again,
/// in milliseconds.
///
/// `staged_usage` is the count and size of each pin's staged blocks, kept
/// by triggers so that no code path can forget it: adding them up anew for
/// every staging request made a large publish quadratic (D126).
///
/// `grants` has one row per live share link (see `grants`, the module):
/// `record` as its owner signed it, `ends` as things stand, `last_used` to
/// the minute. `grants_gone` keeps the lookup IDs of deleted grants for the
/// few minutes in which the request that made them would still be accepted.
pub(super) const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS pins (
    id          TEXT PRIMARY KEY,
    seq         INTEGER NOT NULL,
    head_cid    TEXT NOT NULL,
    version_cid TEXT NOT NULL,
    latest_n    INTEGER NOT NULL,
    ipns        BLOB NOT NULL,
    created     INTEGER NOT NULL,
    updated     INTEGER NOT NULL,
    removed     INTEGER NOT NULL DEFAULT 0,
    ipns_put    INTEGER
);
CREATE INDEX IF NOT EXISTS pins_ipns_put ON pins(removed, ipns_put);
CREATE TABLE IF NOT EXISTS versions (
    pin         TEXT NOT NULL REFERENCES pins(id),
    n           INTEGER NOT NULL,
    cid         TEXT NOT NULL UNIQUE,
    content_cid TEXT NOT NULL,
    created     INTEGER NOT NULL,
    removed     INTEGER NOT NULL DEFAULT 0,
    tree        INTEGER NOT NULL DEFAULT 0,
    files       INTEGER,
    bytes       INTEGER,
    PRIMARY KEY (pin, n)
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
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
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
    cid     TEXT PRIMARY KEY,
    kind    TEXT NOT NULL,
    files   INTEGER NOT NULL,
    bytes   INTEGER NOT NULL,
    largest INTEGER NOT NULL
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
CREATE TABLE IF NOT EXISTS grants (
    lookup     BLOB PRIMARY KEY,
    id         TEXT NOT NULL UNIQUE,
    pin        TEXT NOT NULL,
    version    TEXT,
    record     BLOB NOT NULL,
    created    INTEGER NOT NULL,
    first_used INTEGER,
    last_used  INTEGER,
    ends       INTEGER
);
CREATE INDEX IF NOT EXISTS grants_pin ON grants(pin);
CREATE INDEX IF NOT EXISTS grants_version ON grants(version) WHERE version IS NOT NULL;
CREATE INDEX IF NOT EXISTS grants_ends ON grants(ends) WHERE ends IS NOT NULL;
CREATE TABLE IF NOT EXISTS grants_gone (lookup BLOB PRIMARY KEY, until INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS versions_content ON versions(content_cid);
CREATE TABLE IF NOT EXISTS kubo_queue (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    pin      TEXT NOT NULL,
    op       TEXT NOT NULL,
    cid      TEXT NOT NULL DEFAULT '',
    first    INTEGER NOT NULL DEFAULT 0,
    last     INTEGER NOT NULL DEFAULT -1,
    created  INTEGER NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    next     INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS kubo_queue_pin ON kubo_queue(pin, id) WHERE op != 'ipns';
CREATE INDEX IF NOT EXISTS kubo_queue_ipns ON kubo_queue(pin, id) WHERE op = 'ipns';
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

/// The oldest index that is brought up to date. Every one after it is.
pub(super) const OLDEST: i64 = 6;

/// What each version after `OLDEST` changed, in order. Each runs in one
/// transaction with the new version number: an interrupted one never was.
/// Never edit one that has been released; add another.
pub(super) const MIGRATIONS: &[&str] = &[
    // 7: purges that wait for the CDN (D230). `next` in milliseconds.
    "CREATE TABLE purge_queue (
        id       INTEGER PRIMARY KEY AUTOINCREMENT,
        target   TEXT NOT NULL,
        url      TEXT NOT NULL,
        created  INTEGER NOT NULL,
        attempts INTEGER NOT NULL DEFAULT 0,
        next     INTEGER NOT NULL DEFAULT 0,
        UNIQUE (target, url)
    );",
    // 8: claims accepted in the last hour, by the hash of what was signed (D242).
    "CREATE TABLE claims_seen (id TEXT PRIMARY KEY, at INTEGER NOT NULL);
     CREATE INDEX claims_seen_at ON claims_seen(at);",
    // 9: what an operator needs against abuse (D247 to D250). `removed` in
    // `pins` and `versions` is 2 where the instance removed it, not its owner.
    // `opened` is the first use of any share link of the pin. `unclaimed` has
    // one row, what pins without an account store, kept by triggers.
    "ALTER TABLE pins ADD COLUMN opened INTEGER;
     UPDATE pins SET opened = (SELECT min(first_used) FROM grants WHERE grants.pin = pins.id);
     CREATE INDEX pins_unopened ON pins(updated) WHERE removed = 0 AND opened IS NULL;
     INSERT OR REPLACE INTO meta (key, value) VALUES ('unclaimed_since', CAST(strftime('%s', 'now') AS TEXT));
     CREATE TABLE removals (
        id      INTEGER PRIMARY KEY AUTOINCREMENT,
        at      INTEGER NOT NULL,
        pin     TEXT NOT NULL,
        version TEXT,
        by      TEXT NOT NULL,
        reason  TEXT NOT NULL,
        account TEXT
     );
     CREATE TRIGGER removals_stay AFTER DELETE ON removals BEGIN SELECT RAISE(ABORT, 'the log of removals only grows'); END;
     CREATE TRIGGER removals_say_the_same AFTER UPDATE ON removals BEGIN SELECT RAISE(ABORT, 'the log of removals only grows'); END;
     CREATE TABLE blocked (id TEXT PRIMARY KEY, reason TEXT NOT NULL, created INTEGER NOT NULL);
     CREATE TABLE reports (
        id      INTEGER PRIMARY KEY AUTOINCREMENT,
        link    TEXT NOT NULL,
        lookup  BLOB NOT NULL,
        pin     TEXT NOT NULL,
        reason  TEXT NOT NULL,
        created INTEGER NOT NULL
     );
     CREATE INDEX reports_lookup ON reports(lookup);
     CREATE TABLE links_removed (lookup BLOB PRIMARY KEY, at INTEGER NOT NULL);
     CREATE TABLE unclaimed (one INTEGER PRIMARY KEY CHECK (one = 1), pins INTEGER NOT NULL, bytes INTEGER NOT NULL);
     INSERT INTO unclaimed SELECT 1, count(*), coalesce(sum(bytes), 0) FROM usage WHERE pin NOT IN (SELECT pin FROM claims);
     CREATE TRIGGER unclaimed_new AFTER INSERT ON usage WHEN NOT EXISTS (SELECT 1 FROM claims WHERE pin = new.pin) BEGIN
        UPDATE unclaimed SET pins = pins + 1, bytes = bytes + new.bytes;
     END;
     CREATE TRIGGER unclaimed_change AFTER UPDATE OF bytes ON usage WHEN NOT EXISTS (SELECT 1 FROM claims WHERE pin = new.pin) BEGIN
        UPDATE unclaimed SET bytes = bytes + new.bytes - old.bytes;
     END;
     CREATE TRIGGER unclaimed_gone AFTER DELETE ON usage WHEN NOT EXISTS (SELECT 1 FROM claims WHERE pin = old.pin) BEGIN
        UPDATE unclaimed SET pins = pins - 1, bytes = bytes - old.bytes;
     END;
     CREATE TRIGGER unclaimed_claimed AFTER INSERT ON claims BEGIN
        UPDATE unclaimed SET pins = pins - (SELECT count(*) FROM usage WHERE pin = new.pin),
            bytes = bytes - coalesce((SELECT bytes FROM usage WHERE pin = new.pin), 0);
     END;
     CREATE TRIGGER unclaimed_let_go AFTER DELETE ON claims BEGIN
        UPDATE unclaimed SET pins = pins + (SELECT count(*) FROM usage WHERE pin = old.pin),
            bytes = bytes + coalesce((SELECT bytes FROM usage WHERE pin = old.pin), 0);
     END;",
    // 10: a removal looks for its own pin's releases in a long queue (D258).
    "CREATE INDEX gc_queue_pin ON gc_queue(pin, id);",
    // 11: history is a graph and a pin has names (D267 to D270). `latest_n`
    // and `version_cid` are what the pin's head names, `last_n` is the highest
    // number given. `named` is 0 while no branch is the default. `refs` has a
    // row per name, by its handle; a pin whose head is of schema 2 has one, with
    // an empty handle. `kept` are tips that no name reaches.
    "ALTER TABLE pins ADD COLUMN last_n INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE pins ADD COLUMN named INTEGER NOT NULL DEFAULT 1;
     UPDATE pins SET last_n = latest_n;
     CREATE TABLE parents (
        pin    TEXT NOT NULL,
        n      INTEGER NOT NULL,
        i      INTEGER NOT NULL,
        parent INTEGER NOT NULL,
        PRIMARY KEY (pin, n, i)
     ) WITHOUT ROWID;
     CREATE INDEX parents_parent ON parents(pin, parent);
     INSERT INTO parents SELECT pin, n, 0, n - 1 FROM versions WHERE n > 1;
     CREATE TABLE refs (pin TEXT NOT NULL, handle BLOB NOT NULL, n INTEGER NOT NULL, PRIMARY KEY (pin, handle)) WITHOUT ROWID;
     CREATE INDEX refs_n ON refs(pin, n);
     INSERT INTO refs SELECT id, x'', latest_n FROM pins WHERE latest_n > 0;
     CREATE TABLE kept (pin TEXT NOT NULL, n INTEGER NOT NULL, PRIMARY KEY (pin, n)) WITHOUT ROWID;",
    // 12: which passkeys hold one account's seed (D300). Null for one that has
    // not been used since; `created` is then when it last changed.
    "ALTER TABLE keychains ADD COLUMN account TEXT;
     ALTER TABLE keychains ADD COLUMN created INTEGER NOT NULL DEFAULT 0;
     UPDATE keychains SET created = updated;
     CREATE INDEX keychains_account ON keychains(account) WHERE account IS NOT NULL;",
    // 13: small blocks in packs (see `packs`, the module). `finished` is 0
    // until the pack is in the store, `wasted` when something in it was first
    // removed, null while all of it is in use.
    "CREATE TABLE packs (
        name     TEXT PRIMARY KEY,
        size     INTEGER NOT NULL,
        created  INTEGER NOT NULL,
        finished INTEGER NOT NULL,
        wasted   INTEGER
     ) WITHOUT ROWID;
     CREATE INDEX packs_wasted ON packs(wasted) WHERE wasted IS NOT NULL;
     CREATE INDEX packs_unfinished ON packs(created) WHERE finished = 0;
     CREATE TABLE packed (cid TEXT PRIMARY KEY, pack TEXT NOT NULL, start INTEGER NOT NULL, size INTEGER NOT NULL) WITHOUT ROWID;
     CREATE INDEX packed_pack ON packed(pack);",
    // 14: timestamps of versions (see `stamps`). `height` and `time` are of the
    // block once it has been checked; `next` is when to look again, null when
    // there is nothing to wait for.
    "CREATE TABLE proofs (
        version  TEXT PRIMARY KEY,
        pin      TEXT NOT NULL,
        proof    BLOB NOT NULL,
        height   INTEGER,
        time     INTEGER,
        attempts INTEGER NOT NULL,
        next     INTEGER,
        created  INTEGER NOT NULL
     ) WITHOUT ROWID;
     CREATE INDEX proofs_pin ON proofs(pin);
     CREATE INDEX proofs_next ON proofs(next) WHERE next IS NOT NULL;",
    // 15: blocks that a pin's owner gave and that no version leads to (see
    // `aside`). Each counts once in `held` and goes with the pin.
    "CREATE TABLE aside (pin TEXT NOT NULL, cid TEXT NOT NULL, PRIMARY KEY (pin, cid)) WITHOUT ROWID;",
];

pub const SCHEMA_VERSION: i64 = OLDEST + MIGRATIONS.len() as i64;

/// Whether the index at `path` is one this server reads, without opening it
/// for writing.
pub fn check_file(path: &std::path::Path) -> Result<()> {
    check_version(&Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?)
}

/// The schema version of the index at `path`, which this server can read.
pub fn version_of(path: &std::path::Path) -> Result<i64> {
    let c = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    check_version(&c)?;
    Ok(c.query_row("PRAGMA user_version", [], |r| r.get(0))?)
}

/// Refuse an index this server cannot read, before touching it. Versions 1
/// to 4 (and 0, which only the first milestones wrote) index protocol 1
/// pins, some of them public plaintext: they are never migrated or guessed at.
/// Version 5 belongs to a store with blocks under `blocks/` and a Kubo that
/// holds content (before session 8).
pub(super) fn check_version(c: &Connection) -> Result<()> {
    let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let pins: bool = c.prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'pins'")?.exists([])?;
    if v > SCHEMA_VERSION {
        anyhow::bail!("the index database is schema version {v}; this kunai-server knows up to {SCHEMA_VERSION}");
    }
    if pins && v == 5 {
        anyhow::bail!(
            "the index database is schema version 5, made by an older kunai whose block store is laid out differently (blocks/ and not \
             ipfs/). This kunai-server does not convert it: start with an empty KUNAI_DATA directory and an empty block store, and publish again"
        );
    }
    if pins && v < OLDEST {
        anyhow::bail!(
            "the index database holds protocol 1 pins (schema version {v}), made by an older kunai. This kunai-server reads protocol 2 only \
             and does not convert them: start with an empty KUNAI_DATA directory and an empty block store, and publish again"
        );
    }
    Ok(())
}

/// Bring an index up to `SCHEMA_VERSION`, one version at a time.
pub(super) fn migrate(c: &mut Connection) -> Result<()> {
    loop {
        // Looked at inside the write lock: another process may be at it too.
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let v: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if v >= SCHEMA_VERSION {
            return Ok(());
        }
        let to = if v < OLDEST {
            tx.execute_batch(SCHEMA)?;
            OLDEST
        } else {
            let step = usize::try_from(v - OLDEST).ok().and_then(|i| MIGRATIONS.get(i));
            tx.execute_batch(step.with_context(|| format!("no migration from schema version {v}"))?)?;
            v + 1
        };
        crate::grants::step(&format!("migrate.index.{to}"));
        tx.pragma_update(None, "user_version", to)?;
        tx.commit()?;
        crate::grants::step(&format!("migrated.index.{to}"));
        if v >= OLDEST {
            tracing::info!("the index database is now schema version {to}");
        }
    }
}
