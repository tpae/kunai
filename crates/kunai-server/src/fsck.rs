//! `kunai-server fsck`: does the index agree with the store and with itself?
//! (D254). It reports every disagreement and, with `--repair`, sets right what
//! can be without guessing: counts and sums that follow from the versions,
//! blocks that nothing names, a signed record that is not the index's.
//! What is lost stays reported: only a backup has it.

use crate::admin::Walk;
use crate::config::Config;
use crate::state::AppState;
use crate::store::Tombstone;
use anyhow::{Result, bail};
use futures::StreamExt;
use kunai_core::cids;
use kunai_core::pinid::PinId;
use rusqlite::{Connection, params};
use std::collections::BTreeMap;

/// A block in the store that nothing names may belong to an upload that is
/// under way beside this command. It counts once it is this old.
const YOUNG: i64 = 3600;
/// Examples printed of each kind.
const EXAMPLES: u64 = 10;

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub repair: bool,
    /// Read every block and check its hash.
    pub read: bool,
    /// Print everything, not only the first of each kind.
    pub all: bool,
}

/// What was found, by kind.
#[derive(Debug, Default)]
pub struct Found {
    /// Kind: how many, and how many of them were repaired.
    pub kinds: BTreeMap<&'static str, (u64, u64)>,
    pub lines: Vec<String>,
    pub notes: Vec<String>,
    all: bool,
}

impl Found {
    fn add(&mut self, kind: &'static str, repaired: bool, what: String) {
        let k = self.kinds.entry(kind).or_default();
        k.0 += 1;
        k.1 += u64::from(repaired);
        if self.all || k.0 <= EXAMPLES {
            self.lines.push(format!("{kind}: {what}{}", if repaired { " (repaired)" } else { "" }));
        }
    }
    /// Disagreements that remain.
    pub fn left(&self) -> u64 {
        self.kinds.values().map(|k| k.0 - k.1).sum()
    }
}

pub async fn command(cfg: Config, o: Options) -> Result<()> {
    let f = run(cfg, o).await?;
    for l in f.lines.iter().chain(&f.notes) {
        println!("{l}");
    }
    for (kind, (n, repaired)) in &f.kinds {
        println!("{n} {kind}{}", if *repaired > 0 { format!(", {repaired} repaired") } else { String::new() });
    }
    if f.left() > 0 {
        bail!(
            "{} disagreement(s) remain{}",
            f.left(),
            if o.repair { "" } else { ": kunai-server fsck --repair, with the server stopped, sets right what can be" }
        );
    }
    println!("the index and the store agree");
    Ok(())
}

pub async fn run(cfg: Config, o: Options) -> Result<Found> {
    let lock = crate::state::serving(&cfg.data)?;
    if o.repair && lock.is_none() {
        bail!("a kunai-server is running on {}: stop it before a repair", cfg.data);
    }
    let alone = lock.is_some();
    let s = AppState::open_as(cfg, alone).await?;
    let mut f = Found { all: o.all, ..Default::default() };
    if !alone {
        f.notes.push("note: the server is running. What it is doing at this moment may show up here and be gone the next time".into());
    }
    let sound: String = s.db.conn().query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))?;
    if sound != "ok" {
        bail!("the index database itself is damaged ({sound}): restore a backup, or move kunai.db away and run kunai-server reindex");
    }
    if o.repair {
        // Work that is only waiting is no disagreement.
        while crate::gc::run(&s, 5000).await? {}
    }
    packs(&s, &mut f, o, alone).await?;
    list(&s).await?;
    missing(&s, &mut f, o).await?;
    if o.read {
        read(&s, &mut f).await?;
        records(&s, &mut f).await?;
    }
    staged(&s, &mut f, o)?;
    pins(&s, &mut f, o).await?;
    counts(&s, &mut f, o).await?;
    sums(&s, &mut f, o)?;
    denied(&s, &mut f, o).await?;
    unnamed(&s, &mut f, o, alone).await?;
    leftovers(&s, &mut f, o, alone)?;
    s.db.conn().execute_batch("DROP TABLE temp.there")?;
    Ok(f)
}

fn col(c: &Connection, sql: &str) -> Result<Vec<String>> {
    Ok(c.prepare(sql)?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
}

/// Packs the index does not know, and packs it names that are not there.
async fn packs(s: &AppState, f: &mut Found, o: Options, alone: bool) -> Result<()> {
    if o.repair {
        s.store.sweep_now().await?;
    }
    let found = s.store.adopt(o.repair, alone).await?;
    let left = if o.repair { s.store.adopt(false, alone).await? } else { Default::default() };
    for p in &found.unknown {
        let ok = o.repair && !left.unknown.contains(p);
        f.add("packs the index does not know", ok, format!("packs/{p}{}", if o.repair && !ok { ": it is damaged" } else { "" }));
    }
    for p in &found.gone {
        // Its blocks are reported below, unless they have objects of their own.
        f.add("packs that are gone or damaged", o.repair, format!("packs/{p}"));
    }
    if !alone && !(found.unknown.is_empty() && found.gone.is_empty()) {
        f.notes.push("note: a running server writes and deletes packs: look again before you believe one is lost".into());
    }
    Ok(())
}

/// What the store has, as a temporary table: on the disk, not in memory.
async fn list(s: &AppState) -> Result<()> {
    s.db.conn().execute_batch("CREATE TEMP TABLE there (cid TEXT PRIMARY KEY, size INTEGER NOT NULL, at INTEGER NOT NULL) WITHOUT ROWID")?;
    let mut l = std::pin::pin!(s.store.list_blocks());
    while let Some(part) = l.next().await {
        let part = part?;
        let mut c = s.db.conn();
        let tx = c.transaction()?;
        for (cid, size, at) in part {
            tx.prepare_cached("INSERT OR REPLACE INTO temp.there VALUES (?1, ?2, ?3)")?.execute(params![cid, size, at])?;
        }
        tx.commit()?;
    }
    Ok(())
}

/// Blocks a pin holds that the store has not, or with another size.
async fn missing(s: &AppState, f: &mut Found, o: Options) -> Result<()> {
    let rows: Vec<(String, String, i64)> = {
        let c = s.db.conn();
        let mut st = c.prepare("SELECT h.cid, min(h.pin), count(*) FROM held h LEFT JOIN temp.there t ON t.cid = h.cid WHERE t.cid IS NULL GROUP BY h.cid")?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?
    };
    for (cid, pin, n) in rows {
        // A denied block is meant to be gone.
        if s.db.block_servable(&cid)? == Some(true) && s.store.block_size(&cid).await?.is_none() {
            f.add("missing blocks", false, format!("{cid}, held by {pin}{}", if n > 1 { format!(" and {} more", n - 1) } else { String::new() }));
        }
    }
    let rows: Vec<(String, String, Option<i64>, i64)> = {
        let c = s.db.conn();
        let mut st = c.prepare("SELECT h.pin, h.cid, h.size, t.size FROM held h JOIN temp.there t ON t.cid = h.cid WHERE h.size IS NOT t.size")?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<_>>()?
    };
    for (pin, cid, was, is) in rows {
        let whole = match s.store.get_block(&cid).await? {
            Some(b) => cids::check(&cids::parse(&cid)?, &b).is_ok(),
            None => continue,
        };
        if !whole {
            f.add("damaged blocks", false, format!("{cid}, held by {pin}: {is} bytes that do not match its hash"));
            continue;
        }
        if o.repair {
            s.db.conn().execute("UPDATE held SET size = ?3 WHERE pin = ?1 AND cid = ?2", params![pin, cid, is])?;
        }
        f.add("wrong sizes", o.repair, format!("{cid} of {pin}: {was:?} in the index, {is} in the store"));
    }
    Ok(())
}

/// Read everything. Damage of the same length shows only here.
async fn read(s: &AppState, f: &mut Found) -> Result<()> {
    let mut after = String::new();
    loop {
        let part: Vec<String> = {
            let c = s.db.conn();
            let mut st = c.prepare_cached("SELECT cid FROM temp.there WHERE cid > ?1 ORDER BY cid LIMIT 1024")?;
            st.query_map([&after], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        let Some(last) = part.last() else { return Ok(()) };
        after = last.clone();
        let bad: Vec<Result<Option<String>>> = futures::stream::iter(part)
            .map(|cid| async move {
                let Some(b) = s.store.get_block(&cid).await? else { return Ok(None) };
                let whole = cids::parse(&cid).is_ok_and(|c| cids::check(&c, &b).is_ok());
                Ok((!whole).then_some(cid))
            })
            .buffer_unordered(16)
            .collect()
            .await;
        for cid in bad.into_iter().collect::<Result<Vec<_>>>()?.into_iter().flatten() {
            f.add("damaged blocks", false, format!("{cid} does not match its hash; held by {}", s.db.holders(&cid)?.join(", ")));
        }
    }
}

/// The signature of each record that the index names: heads, versions, links.
/// An instance checked them when it took them. What does not check out is
/// reported and stays.
async fn records(s: &AppState, f: &mut Found) -> Result<()> {
    use kunai_core::records::{HeadRecord, Signed, VersionRecord};
    const KIND: &str = "records that do not check out";
    for (sql, head) in [
        ("SELECT id, head_cid FROM pins WHERE removed = 0 AND head_cid > ?1 ORDER BY head_cid LIMIT 1024", true),
        ("SELECT pin, cid FROM versions WHERE cid > ?1 ORDER BY cid LIMIT 1024", false),
    ] {
        let mut after = String::new();
        loop {
            let part: Vec<(String, String)> = {
                let c = s.db.conn();
                let mut st = c.prepare_cached(sql)?;
                st.query_map([&after], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
            };
            let Some(last) = part.last() else { break };
            after = last.1.clone();
            for (pin, cid) in part {
                // What is missing or damaged was reported.
                let Some(b) = s.store.get_block(&cid).await? else { continue };
                let c = cids::parse(&cid)?;
                if cids::check(&c, &b).is_err() {
                    continue;
                }
                let by = if head {
                    HeadRecord::decode_verified(&c, &b).and_then(|r| r.pin_id())
                } else {
                    VersionRecord::decode_verified(&c, &b).and_then(|r| r.pin_id())
                };
                match by {
                    Ok(p) if p.to_string() == pin => {}
                    Ok(_) => f.add(KIND, false, format!("{cid} is not of {pin}")),
                    Err(e) => f.add(KIND, false, format!("{cid} of {pin}: {e}")),
                }
            }
        }
    }
    let grants: Vec<(String, Vec<u8>)> = {
        let c = s.db.conn();
        // One without a pin is reported as such.
        let mut st = c.prepare("SELECT g.id, g.record FROM grants g JOIN pins p ON p.id = g.pin AND p.removed = 0")?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
    };
    for (id, b) in grants {
        if let Err(e) = kunai_core::grant::Grant::decode(&b) {
            f.add(KIND, false, format!("the share link {id}: {e}"));
        }
    }
    Ok(())
}

/// Blocks said to wait for a publish that are not there.
fn staged(s: &AppState, f: &mut Found, o: Options) -> Result<()> {
    let c = s.db.conn();
    let rows: Vec<(String, String)> = c
        .prepare("SELECT s.pin, s.cid FROM staged s LEFT JOIN temp.there t ON t.cid = s.cid WHERE t.cid IS NULL")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (pin, cid) in rows {
        if o.repair {
            c.execute("DELETE FROM staged WHERE pin = ?1 AND cid = ?2", params![pin, cid])?;
        }
        f.add("uploads without their block", o.repair, format!("{cid} of {pin}"));
    }
    Ok(())
}

/// Each pin against its versions, its signed record and its tombstones.
async fn pins(s: &AppState, f: &mut Found, o: Options) -> Result<()> {
    {
        let c = s.db.conn();
        for p in col(
            &c,
            "SELECT p.id FROM pins p LEFT JOIN versions v ON v.pin = p.id AND v.n = p.latest_n WHERE p.removed = 0
             AND (v.cid IS NOT p.version_cid OR p.last_n < (SELECT max(n) FROM versions WHERE pin = p.id))",
        )? {
            f.add("pins whose newest version is another", false, format!("{p}: kunai-server reindex takes it from the signed records"));
        }
        for t in ["refs", "kept", "parents"] {
            for p in col(&c, &format!("SELECT DISTINCT r.pin FROM {t} r LEFT JOIN versions v ON v.pin = r.pin AND v.n = r.n WHERE v.cid IS NULL"))? {
                f.add("names of versions that are not there", false, format!("{p}: kunai-server reindex takes them from the signed records"));
            }
        }
        for g in col(&c, "SELECT g.id FROM grants g LEFT JOIN pins p ON p.id = g.pin AND p.removed = 0 WHERE p.id IS NULL")? {
            if o.repair {
                c.execute("DELETE FROM grants WHERE id = ?1", [&g])?;
            }
            f.add("share links without a pin", o.repair, g);
        }
    }
    let mut stored: std::collections::HashSet<String> = s.store.list_ipns_names().await?.into_iter().collect();
    let mut after = String::new();
    loop {
        type Row = (String, Vec<u8>, bool);
        let part: Vec<Row> = {
            let c = s.db.conn();
            let mut st = c.prepare_cached("SELECT id, ipns, removed != 0 FROM pins WHERE id > ?1 ORDER BY id LIMIT 1024")?;
            st.query_map([&after], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?
        };
        let Some(last) = part.last() else { break };
        after = last.0.clone();
        let have: Vec<Result<(Row, Option<bytes::Bytes>)>> = futures::stream::iter(part)
            .map(|r| async move {
                let b = s.store.get_ipns(&r.0).await?;
                Ok((r, b))
            })
            .buffered(16)
            .collect()
            .await;
        for r in have {
            let ((id, rec, removed), there) = r?;
            stored.remove(&id);
            if removed || s.db.denied(&[&id])? {
                if there.is_some() {
                    if o.repair {
                        s.store.delete_ipns(&id).await?;
                    }
                    f.add("signed records of removed pins", o.repair, id);
                }
            } else if there.as_deref() != Some(&rec[..]) {
                // A publish that was cut short put its record there; its
                // author was not told that it worked and sends it again.
                if o.repair {
                    s.store.put_ipns(&id, &rec).await?;
                }
                f.add("signed records that are not the index's", o.repair, format!("{id}{}", if there.is_none() { ": none in the store" } else { "" }));
            }
        }
    }
    for id in stored {
        f.add("pins only in the store", false, format!("{id}: kunai-server reindex takes it into the index"));
    }
    // Removals.
    let tombs: std::collections::HashSet<Tombstone> = s.store.list_tombstones().await?.into_iter().collect();
    let is = |pin: &str, n: Option<u64>| [false, true].iter().any(|b| tombs.contains(&Tombstone { pin: pin.into(), n, by_instance: *b }));
    let (gone, versions): (Vec<(String, i64)>, Vec<(String, u64, i64)>) = {
        let c = s.db.conn();
        let a =
            c.prepare("SELECT id, removed FROM pins WHERE removed != 0")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        let b = c
            .prepare("SELECT v.pin, v.n, v.removed FROM versions v JOIN pins p ON p.id = v.pin AND p.removed = 0 WHERE v.removed != 0")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        (a, b)
    };
    let want = gone.into_iter().map(|(p, m)| (p, None, m)).chain(versions.into_iter().map(|(p, n, m)| (p, Some(n), m)));
    for (pin, n, mark) in want {
        if !is(&pin, n) {
            let t = Tombstone { pin, n, by_instance: mark == crate::db::BY_INSTANCE };
            if o.repair {
                s.store.put_tombstone(&t).await?;
            }
            f.add("removals the store does not know", o.repair, t.path());
        }
    }
    for t in &tombs {
        let live = match t.n {
            None => s.db.pin(&t.pin)?.is_some_and(|r| !r.removed),
            Some(n) => s.db.version_by_n(&t.pin, n)?.is_some_and(|v| !v.removed),
        };
        if live {
            f.add("removals that were cut short", false, format!("{}: its owner, or kunai-server remove, has to do it again", t.path()));
        }
    }
    Ok(())
}

type Held = BTreeMap<String, (i64, bool, String)>;

/// What each pin holds and how often, counted again from its live versions.
async fn counts(s: &AppState, f: &mut Found, o: Options) -> Result<()> {
    let ids = col(&s.db.conn(), "SELECT id FROM pins UNION SELECT pin FROM held ORDER BY 1")?;
    let mut waiting = 0;
    for id in ids {
        if s.db.conn().prepare_cached("SELECT 1 FROM gc_queue WHERE pin = ?1")?.exists([&id])? {
            waiting += 1;
            continue;
        }
        let mut want: BTreeMap<String, (i64, bool, u64)> = BTreeMap::new();
        if let Some(r) = s.db.pin(&id)?.filter(|r| !r.removed) {
            let mut w = Walk::default();
            let mut records = vec![r.head_cid];
            for v in s.db.versions(&id)? {
                records.push(v.cid);
                if !v.removed {
                    w.version(s, &v.content_cid).await?;
                }
            }
            // Without a tree block nobody can say what it named. It is
            // reported as missing, or was denied.
            if !w.missing.is_empty() {
                continue;
            }
            for (cid, (n, size)) in w.held {
                want.insert(cid, (n, true, size));
            }
            let aside = crate::db::aside(&s.db.conn(), &id)?;
            for cid in aside {
                let size = s.store.block_size(&cid).await?.unwrap_or(0);
                want.entry(cid).or_insert((0, true, size)).0 += 1;
            }
            for cid in records {
                let size = s.store.block_size(&cid).await?.unwrap_or(0);
                want.entry(cid).or_insert((0, false, size)).0 += 1;
            }
        }
        let have: Held = {
            let c = s.db.conn();
            let mut st = c.prepare_cached("SELECT cid, count, data, mh FROM held WHERE pin = ?1")?;
            st.query_map([&id], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?))))?.collect::<rusqlite::Result<_>>()?
        };
        let mut wrong: Vec<String> = vec![];
        for (cid, (n, data, _)) in &want {
            match have.get(cid) {
                None => wrong.push(format!("{cid} is not counted, and is named {n} time(s)")),
                Some((m, ..)) if m != n => wrong.push(format!("{cid} is counted {m} time(s), and is named {n}")),
                Some((_, d, mh)) if d != data || *mh != crate::db::mh(cid) => wrong.push(format!("{cid} is described wrongly")),
                _ => {}
            }
        }
        wrong.extend(have.keys().filter(|c| !want.contains_key(*c)).map(|c| format!("{c} is counted, and nothing names it")));
        if wrong.is_empty() {
            continue;
        }
        if o.repair {
            let mut c = s.db.conn();
            let tx = c.transaction()?;
            tx.execute("INSERT OR IGNORE INTO gc_blocks (cid) SELECT cid FROM held WHERE pin = ?1", [&id])?;
            tx.execute("DELETE FROM held WHERE pin = ?1", [&id])?;
            tx.execute("DELETE FROM usage WHERE pin = ?1", [&id])?;
            for (cid, (n, data, size)) in &want {
                crate::db::hold(&tx, &id, cid, Some(*size), *data, *n)?;
            }
            tx.commit()?;
        }
        for w in wrong {
            f.add("wrong counts", o.repair, format!("{id}: {w}"));
        }
    }
    if waiting > 0 {
        f.notes.push(format!("note: {waiting} pin(s) have blocks to release and were not counted: the server does it, or fsck --repair"));
    }
    Ok(())
}

/// The sums that limits are checked against.
fn sums(s: &AppState, f: &mut Found, o: Options) -> Result<()> {
    let mut c = s.db.conn();
    let tx = c.transaction()?;
    for (table, of) in [("usage", "held"), ("staged_usage", "staged")] {
        let real = format!("SELECT pin, count(*) AS blocks, coalesce(sum(size), 0) AS bytes FROM {of} GROUP BY pin");
        let wrong = col(
            &tx,
            &format!(
                "SELECT r.pin FROM ({real}) r LEFT JOIN {table} u USING (pin) WHERE u.blocks IS NOT r.blocks OR u.bytes IS NOT r.bytes
                 UNION SELECT u.pin FROM {table} u WHERE (u.blocks != 0 OR u.bytes != 0) AND u.pin NOT IN (SELECT pin FROM {of})"
            ),
        )?;
        for pin in wrong {
            if o.repair {
                tx.execute(&format!("DELETE FROM {table} WHERE pin = ?1"), [&pin])?;
                tx.execute(
                    &format!("INSERT INTO {table} (pin, blocks, bytes) SELECT pin, count(*), coalesce(sum(size), 0) FROM {of} WHERE pin = ?1 GROUP BY pin"),
                    [&pin],
                )?;
            }
            f.add("wrong sums", o.repair, format!("{table} of {pin}"));
        }
    }
    let off: bool = tx.query_row(
        "SELECT (SELECT pins FROM unclaimed) != count(*) OR (SELECT bytes FROM unclaimed) != coalesce(sum(bytes), 0) FROM usage WHERE pin NOT IN (SELECT pin FROM claims)",
        [],
        |r| r.get(0),
    )?;
    if off {
        if o.repair {
            tx.execute(
                "UPDATE unclaimed SET (pins, bytes) = (SELECT count(*), coalesce(sum(bytes), 0) FROM usage WHERE pin NOT IN (SELECT pin FROM claims))",
                [],
            )?;
        }
        f.add("wrong sums", o.repair, "the total of pins without an account".into());
    }
    tx.commit()?;
    Ok(())
}

/// Denied blocks that are still where the block address serves them.
async fn denied(s: &AppState, f: &mut Found, o: Options) -> Result<()> {
    let mut left = std::collections::BTreeSet::new();
    let targets = col(&s.db.conn(), "SELECT target FROM denylist")?;
    for t in targets {
        let mut of = if PinId::parse(&t).is_ok() { s.db.cids_of(&t)? } else { vec![t.clone()] };
        if let Some(v) = s.db.version_by_cid(&t)? {
            of.push(v.content_cid);
        }
        for cid in of {
            if s.db.block_servable(&cid)? == Some(false) && s.store.block_size(&cid).await?.is_some() {
                left.insert(cid);
            }
        }
    }
    for cid in left {
        if o.repair {
            s.store.delete_block(&cid).await?;
        }
        f.add("denied blocks in the store", o.repair, cid);
    }
    Ok(())
}

/// Blocks in the store that nothing names: from an upload or a publish that
/// a crash cut short.
async fn unnamed(s: &AppState, f: &mut Found, o: Options, alone: bool) -> Result<()> {
    let rows: Vec<(String, i64)> = {
        let c = s.db.conn();
        let mut st = c.prepare(
            "SELECT t.cid, t.at FROM temp.there t WHERE NOT EXISTS (SELECT 1 FROM held WHERE cid = t.cid)
             AND NOT EXISTS (SELECT 1 FROM staged WHERE cid = t.cid) AND NOT EXISTS (SELECT 1 FROM gc_blocks WHERE cid = t.cid)",
        )?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
    };
    let old = crate::api::now() as i64 - YOUNG;
    let mut young = 0;
    for part in rows.chunks(1000) {
        if o.repair {
            let mut c = s.db.conn();
            let tx = c.transaction()?;
            for (cid, _) in part {
                tx.prepare_cached("INSERT OR IGNORE INTO gc_blocks (cid) VALUES (?1)")?.execute([cid])?;
            }
            tx.commit()?;
        }
        for (cid, at) in part {
            if !alone && *at > old {
                young += 1;
            } else {
                f.add("blocks that nothing names", o.repair, cid.clone());
            }
        }
    }
    if o.repair {
        while crate::gc::delete_freed(s, 5000).await? {}
    }
    if young > 0 {
        f.notes.push(format!("note: {young} block(s) that nothing names are less than an hour old: they may be part of an upload"));
    }
    Ok(())
}

/// Files a local store was writing when the power went.
fn leftovers(s: &AppState, f: &mut Found, o: Options, alone: bool) -> Result<()> {
    if s.cfg.blockstore != "local" || !alone {
        return Ok(());
    }
    for dir in ["ipfs", "ipns"] {
        let Ok(d) = std::fs::read_dir(std::path::Path::new(&s.cfg.data).join("store").join(dir)) else { continue };
        for e in d {
            let e = e?;
            if e.file_name().to_string_lossy().contains('#') {
                if o.repair {
                    std::fs::remove_file(e.path())?;
                }
                f.add("unfinished files", o.repair, e.path().display().to_string());
            }
        }
    }
    Ok(())
}
