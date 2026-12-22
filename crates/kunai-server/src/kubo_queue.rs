//! What Kubo still has to be told (D122), and when it collects its garbage
//! (D124). kunai answers from its own store and index; Kubo follows.
//!
//! A change that concerns Kubo puts a row in `kubo_queue` in the same
//! transaction that makes the change, so a server killed at any point
//! either did not make the change or still knows what to tell Kubo:
//!
//! | op       | does                                                          |
//! | -------- | ------------------------------------------------------------- |
//! | `import` | puts the new blocks of versions `first` to `last`, pins their records and bodies and the head `cid` |
//! | `sync`   | the same for all of a pin's versions, from the store alone (`resync-kubo`) |
//! | `unpin`  | removes the pin on `cid`                                      |
//! | `drop`   | removes the pins on every record and body of the pin          |
//! | `ipns`   | puts the pin's current IPNS record                            |
//!
//! Operations on one pin's blocks run one at a time, in order; different
//! pins run side by side. Each looks at the index when it runs and does
//! what is right by then: nothing no longer wanted is pinned, nothing
//! wanted again is unpinned. That makes every operation safe to repeat, so
//! one that failed or was cut short simply runs again from its start. An
//! IPNS put waits for the imports queued before it and holds up nothing
//! itself: on the public network it can take a minute.
//!
//! Removing a pin deletes nothing. The blocks go when Kubo collects its
//! garbage, which kunai starts after a removal. Operations hold `kubo_ops`
//! for reading and a collection holds it for writing: between an import's
//! first block and its pin nothing protects the blocks from a collection.
//!
//! One process at a time works on the queue: it holds a lock on the file
//! `kubo.lock` in the data directory.

use crate::api::now;
use crate::kubo::Kubo;
use crate::state::AppState;
use anyhow::{Context, Result, bail};
use futures::{FutureExt, StreamExt, TryStreamExt};
use kunai_core::cids::{self, Cid};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Pins whose blocks are worked on at once.
const PINS: usize = 4;
/// `block/put` requests at once for one import, blocks in each, and bytes.
const PUTS: usize = 4;
const PUT_BLOCKS: usize = 256;
const PUT_BYTES: u64 = 16 << 20;
/// Block-store reads at once for one request.
const READS: usize = 8;
/// How often the queue is looked at without being woken: other processes
/// (`deny`, `collect`) write to it too.
const TICK: Duration = Duration::from_secs(1);
/// How long a forced collection waits for the removals queued before it.
const FORCE_WAIT_SECS: u64 = 30;

const GARBAGE: &str = "kubo_garbage_since";
const LAST_GC: &str = "kubo_gc";
const FORCE: &str = "kubo_gc_force";

// ------------------------------------------------------------------ writing

fn add(tx: &Connection, pin: &str, op: &str, cid: &str) -> rusqlite::Result<()> {
    tx.prepare_cached("INSERT INTO kubo_queue (pin, op, cid, created) VALUES (?1, ?2, ?3, ?4)")?.execute(params![pin, op, cid, now()])?;
    Ok(())
}

/// Versions `first` to `last` of a pin (none if `last` < `first`) and its
/// new head are in the index: import them. `blocks` are the repository
/// blocks the pin did not hold before.
pub fn import(
    s: &AppState,
    tx: &Connection,
    pin: &str,
    head: &str,
    first: i64,
    last: i64,
    blocks: impl Iterator<Item = Cid>,
) -> rusqlite::Result<()> {
    if s.kubo.is_none() {
        return Ok(());
    }
    let list: Vec<u8> = blocks.flat_map(|c| c.to_bytes()).collect();
    // `blocks` leaves out what the pin held already, which an earlier
    // version's pin keeps in Kubo; unless that version is not in Kubo.
    let whole = !list.is_empty() && incomplete(tx, pin)?;
    tx.prepare_cached(
        "INSERT INTO kubo_queue (pin, op, cid, first, last, blocks, whole, created) VALUES (?1, 'import', ?2, ?3, ?4, ?5, ?6, ?7)",
    )?
    .execute(params![pin, head, first, last, list, whole, now()])?;
    Ok(())
}

/// Whether the pin holds blocks that no pin in Kubo may keep: those of a
/// version removed but not yet released, or of one denied or withheld.
fn incomplete(tx: &Connection, pin: &str) -> rusqlite::Result<bool> {
    if tx.prepare_cached("SELECT 1 FROM gc_queue WHERE pin = ?1")?.exists([pin])? {
        return Ok(true);
    }
    if !tx.prepare_cached("SELECT 1 FROM denylist")?.exists([])? {
        return Ok(false);
    }
    tx.prepare_cached(
        "SELECT 1 FROM versions WHERE pin = ?1 AND tree = 1 AND removed = 0 AND (cid IN (SELECT target FROM denylist)
           OR content_cid IN (SELECT target FROM denylist) OR content_cid IN (SELECT root FROM kubo_withheld))",
    )?
    .exists([pin])
}

/// Put every live version of a pin again, reading everything it needs
/// from the store.
pub fn sync(tx: &Connection, pin: &str) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO kubo_queue (pin, op, cid, first, last, whole, created) SELECT id, 'sync', head_cid, 1, latest_n, 1, ?2 FROM pins WHERE id = ?1",
        params![pin, now()],
    )?;
    Ok(())
}

/// A record or body is no longer wanted, at least by this pin.
pub fn unpin(s: &AppState, tx: &Connection, pin: &str, cid: &str) -> rusqlite::Result<()> {
    if s.kubo.is_none() { Ok(()) } else { add(tx, pin, "unpin", cid) }
}

/// A whole pin was removed or denied.
pub fn drop_pin(s: &AppState, tx: &Connection, pin: &str) -> rusqlite::Result<()> {
    if s.kubo.is_none() { Ok(()) } else { add(tx, pin, "drop", "") }
}

/// The pin has a new IPNS record.
pub fn ipns(s: &AppState, tx: &Connection, pin: &str) -> rusqlite::Result<()> {
    if s.kubo.is_none() { Ok(()) } else { add(tx, pin, "ipns", "") }
}

// ------------------------------------------------------------------ reading

/// For `/healthz`: the queue, and the collections.
pub fn status(s: &AppState) -> Result<(Value, Value)> {
    let c = s.db.conn();
    let t = now();
    let age = |at: Option<u64>| at.map(|a| t.saturating_sub(a));
    let one = |sql: &str| c.prepare_cached(sql)?.query_row([], |r| Ok((r.get::<_, u64>(0)?, r.get::<_, Option<u64>>(1)?)));
    let (blocks, oldest) = one("SELECT count(*), min(created) FROM kubo_queue WHERE op != 'ipns'")?;
    let (puts, oldest_put) = one("SELECT count(*), min(created) FROM kubo_queue WHERE op = 'ipns'")?;
    let (_, removal) = one("SELECT count(*), min(created) FROM kubo_queue WHERE op IN ('unpin', 'drop')")?;
    let last: Value = meta(&c, LAST_GC)?.and_then(|m| serde_json::from_str(&m).ok()).unwrap_or(Value::Null);
    let removal = [removal, garbage(&c)?].into_iter().flatten().min();
    let oldest = [oldest, oldest_put].into_iter().flatten().min();
    Ok((
        json!({ "depth": blocks + puts, "ipns": puts, "oldest_secs": age(oldest) }),
        json!({
            "last_finished": last["finished"], "last_secs": last["secs"], "last_removed_blocks": last["removed"],
            "oldest_removal_secs": age(removal), "ceiling_secs": s.cfg.kubo_gc_ceiling_secs,
        }),
    ))
}

fn meta(c: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    c.prepare_cached("SELECT value FROM meta WHERE key = ?1")?.query_row([key], |r| r.get(0)).optional()
}

/// When the oldest removal happened that Kubo has been told of but has not
/// collected.
fn garbage(c: &Connection) -> rusqlite::Result<Option<u64>> {
    Ok(meta(c, GARBAGE)?.and_then(|v| v.parse().ok()))
}

// ------------------------------------------------------------- the operations

struct Op {
    id: i64,
    pin: String,
    op: String,
    cid: String,
    first: i64,
    last: i64,
    blocks: Vec<u8>,
    whole: bool,
    created: u64,
    attempts: u32,
}

fn read_op(s: &AppState, id: i64) -> Result<Option<Op>> {
    Ok(s.db
        .conn()
        .prepare_cached(
            "SELECT id, pin, op, cid, first, last, coalesce(blocks, x''), whole, created, attempts FROM kubo_queue WHERE id = ?1",
        )?
        .query_row([id], |r| {
            Ok(Op {
                id: r.get(0)?,
                pin: r.get(1)?,
                op: r.get(2)?,
                cid: r.get(3)?,
                first: r.get(4)?,
                last: r.get(5)?,
                blocks: r.get(6)?,
                whole: r.get(7)?,
                created: r.get(8)?,
                attempts: r.get(9)?,
            })
        })
        .optional()?)
}

/// Run one operation on a pin's blocks and take it off the queue, or note
/// that it failed. Returns whether it succeeded.
async fn blocks_op(s: &AppState, k: &Kubo, id: i64) -> Result<bool> {
    let _shared = s.kubo_ops.read().await;
    let Some(op) = read_op(s, id)? else {
        return Ok(true);
    };
    // Longer each time: a call may be slow, not stuck.
    let k = k.within(Duration::from_secs(s.cfg.kubo_write_timeout_secs) * (1 << op.attempts.min(6)));
    let mut whole = op.whole;
    let r = match op.op.as_str() {
        "import" | "sync" => import_op(s, &k, &op, &mut whole).await,
        "unpin" => unpin_op(s, &k, &op.cid).await,
        "drop" => drop_op(s, &k, &op.pin).await,
        other => Err(anyhow::anyhow!("unknown operation {other:?}")),
    };
    match r {
        Ok(()) => {
            let mut c = s.db.conn();
            let tx = c.transaction()?;
            tx.execute("DELETE FROM kubo_queue WHERE id = ?1", [op.id])?;
            if op.op == "unpin" || op.op == "drop" {
                // In one step with the end of the removal, so that a
                // removal is never forgotten: it is in one place or the other.
                let since = garbage(&tx)?.map_or(op.created, |g| g.min(op.created));
                tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)", params![GARBAGE, since.to_string()])?;
            }
            tx.commit()?;
            Ok(true)
        }
        Err(e) => {
            tracing::warn!("kubo: {} for {} failed (attempt {}), will retry: {e:#}", op.op, op.pin, op.attempts + 1);
            s.db.conn().execute(
                "UPDATE kubo_queue SET attempts = attempts + 1, next = ?2, whole = ?3 WHERE id = ?1",
                params![op.id, retry_at(op.attempts, 60), whole],
            )?;
            Ok(false)
        }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as i64
}

/// Half a second after the first failure, twice as long after each more.
fn retry_at(attempts: u32, most_secs: i64) -> i64 {
    now_ms() + (500i64 << attempts.min(20)).min(most_secs * 1000)
}

async fn import_op(s: &AppState, k: &Kubo, op: &Op, whole: &mut bool) -> Result<()> {
    withhold(s, &op.pin, op.first, op.last).await?;
    let versions: Vec<(String, String, bool)> = {
        let c = s.db.conn();
        let mut st = c.prepare_cached("SELECT cid, content_cid, tree FROM versions WHERE pin = ?1 AND n BETWEEN ?2 AND ?3 ORDER BY n")?;
        st.query_map(params![op.pin, op.first, op.last], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?
    };
    let mut direct = vec![];
    let mut roots = vec![];
    let mut skipped = false;
    for (cid, body, tree) in versions {
        if tree {
            if s.db.wanted_in_kubo(&body)? { roots.push(body) } else { skipped = true }
        } else {
            direct.push(body);
        }
        direct.push(cid);
    }
    direct.push(op.cid.clone());
    let mut wanted = vec![];
    for c in direct {
        if !wanted.contains(&c) && s.db.wanted_in_kubo(&c)? {
            wanted.push(c);
        }
    }
    if skipped {
        // Imports queued behind this one may count on its blocks.
        s.db.conn().execute("UPDATE kubo_queue SET whole = 1 WHERE pin = ?1 AND op = 'import' AND id > ?2", params![op.pin, op.id])?;
    }
    let mut blocks: Vec<Cid> = wanted.iter().map(|c| cids::parse(c)).collect::<kunai_core::Result<_>>()?;
    if !roots.is_empty() {
        if op.whole {
            let mut all = HashSet::new();
            for r in &roots {
                crate::gc::tree_blocks(s, r, &mut all).await?;
            }
            for c in all {
                blocks.push(cids::parse(&c)?);
            }
        } else {
            blocks.extend(list(&op.blocks)?);
        }
    }
    put_all(s, k, &op.pin, blocks).await?;

    let _locks = s.locks.lock_all(wanted.iter().map(|c| format!("kubo:{c}"))).await;
    // Looked at again now that an unpin of the same block cannot come between.
    wanted.retain(|c| s.db.wanted_in_kubo(c).unwrap_or(true));
    if let Err(e) = k.pin_direct(&wanted).await {
        return Err(e.context("pinning records"));
    }
    let mut prev: Option<String> = s
        .db
        .conn()
        .prepare_cached("SELECT content_cid FROM versions WHERE pin = ?1 AND n < ?2 AND tree = 1 AND removed = 0 ORDER BY n DESC LIMIT 1")?
        .query_row(params![op.pin, op.first], |r| r.get(0))
        .optional()?;
    // Pinning walks the tree; a large one takes longer than a call should.
    let slow = k.within(k.timeout() * 4);
    for root in roots {
        let _lock = s.locks.lock(format!("kubo:{root}")).await;
        if !s.db.wanted_in_kubo(&root)? {
            continue;
        }
        if let Err(e) = slow.pin_root(&root, prev.as_deref()).await {
            // A block below the root may be missing: an online Kubo looks
            // for it on the network until the time is up. Next time put all
            // of them. Not so if Kubo itself is gone.
            *whole |= k.healthy().await;
            return Err(e.context(format!("pinning {root}")));
        }
        prev = Some(root);
    }
    if op.op == "sync" {
        // Only once everything has its own pin can a recursive pin go that
        // a kunai before schema 1 put on a record.
        for c in &wanted {
            k.make_direct(c).await?;
        }
    }
    Ok(())
}

/// The CIDs in an operation's block list.
fn list(bytes: &[u8]) -> Result<Vec<Cid>> {
    let mut rest = bytes;
    let mut out = vec![];
    while !rest.is_empty() {
        out.push(Cid::read_bytes(&mut rest).context("kubo_queue: bad block list")?);
    }
    Ok(out)
}

/// Put blocks into Kubo from the store, unpinned, a few requests at a time,
/// so memory stays bounded. A block gone from the store because nothing
/// holds it any more is left out, and so is a denied one.
async fn put_all(s: &AppState, k: &Kubo, pin: &str, blocks: Vec<Cid>) -> Result<()> {
    let mut batches: Vec<(&str, Vec<Cid>)> = vec![];
    for (codec, name) in [(cids::RAW, "raw"), (cids::DAG_CBOR, "dag-cbor")] {
        let of: Vec<Cid> = blocks.iter().filter(|c| c.codec() == codec).copied().collect();
        let (mut batch, mut bytes) = (vec![], 0);
        for part in of.chunks(1000) {
            let denied = s.db.denied_among(part)?;
            let sizes: Vec<u64> = {
                let c = s.db.conn();
                part.iter()
                    .map(|cid| Ok(crate::db::held_size(&c, pin, &cid.to_string())?.flatten().unwrap_or(1 << 20)))
                    .collect::<Result<_>>()?
            };
            for (cid, size) in part.iter().zip(sizes).filter(|(c, _)| !denied.contains(c)) {
                batch.push(*cid);
                bytes += size;
                if batch.len() >= PUT_BLOCKS || bytes >= PUT_BYTES {
                    batches.push((name, std::mem::take(&mut batch)));
                    bytes = 0;
                }
            }
        }
        if !batch.is_empty() {
            batches.push((name, batch));
        }
    }
    let puts: Vec<_> = batches
        .into_iter()
        .map(|(codec, cids)| async move {
            let reads: Vec<_> = cids
                .into_iter()
                .map(|cid| async move {
                    let key = cid.to_string();
                    let b = s.store.get_block(&key).await?;
                    if b.is_none() && s.db.holds(pin, &key)? {
                        bail!("block {key} is missing from the store");
                    }
                    Ok(b.map(|b| (key, b)))
                })
                .collect();
            let got: Vec<Option<(String, bytes::Bytes)>> = futures::stream::iter(reads).buffered(READS).try_collect().await?;
            let got: Vec<(String, &[u8])> = got.iter().flatten().map(|(c, b)| (c.clone(), &b[..])).collect();
            k.put_blocks(codec, &got).await
        })
        .collect();
    futures::stream::iter(puts).buffer_unordered(PUTS).try_collect::<Vec<()>>().await?;
    Ok(())
}

/// Before versions of a pin that holds a denied block are pinned: find
/// those whose tree still has it, and withhold them (D125).
async fn withhold(s: &AppState, pin: &str, first: i64, last: i64) -> Result<()> {
    let (targets, roots) = {
        let c = s.db.conn();
        if !c.prepare_cached("SELECT 1 FROM kubo_withheld")?.exists([])? {
            return Ok(());
        }
        let targets: HashSet<String> = c
            .prepare_cached("SELECT DISTINCT w.target FROM kubo_withheld w JOIN held h ON h.cid = w.target AND h.pin = ?1")?
            .query_map([pin], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let roots: Vec<String> = c
            .prepare_cached("SELECT content_cid FROM versions WHERE pin = ?1 AND n BETWEEN ?2 AND ?3 AND tree = 1 AND removed = 0")?
            .query_map(params![pin, first, last], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        (targets, roots)
    };
    for t in targets {
        for r in roots_with(s, &roots, &t).await? {
            s.db.conn().execute("INSERT OR IGNORE INTO kubo_withheld (root, target) VALUES (?1, ?2)", params![r, t])?;
        }
    }
    Ok(())
}

/// Which of these repository roots have `target` somewhere below them.
/// Reads each tree block once.
pub async fn roots_with(s: &AppState, roots: &[String], target: &str) -> Result<Vec<String>> {
    let mut has: HashMap<String, bool> = HashMap::from([(target.to_string(), true)]);
    for root in roots {
        // A block is looked at twice: to queue its links, then, once they
        // are all known, to combine them.
        let mut stack: Vec<(String, Option<Vec<String>>)> = vec![(root.clone(), None)];
        while let Some((cid, links)) = stack.pop() {
            if let Some(l) = links {
                let any = l.iter().any(|c| has.get(c) == Some(&true));
                has.insert(cid, any);
                continue;
            }
            if has.contains_key(&cid) {
                continue;
            }
            let parsed = cids::parse(&cid)?;
            let links: Vec<String> = match parsed.codec() {
                cids::DAG_CBOR => s
                    .store
                    .get_block(&cid)
                    .await?
                    .map(|b| crate::gc::links(&parsed, &b).iter().map(|l| l.to_string()).collect())
                    .unwrap_or_default(),
                _ => vec![],
            };
            stack.push((cid, Some(links.clone())));
            stack.extend(links.into_iter().map(|l| (l, None)));
        }
    }
    Ok(roots.iter().filter(|r| has.get(*r) == Some(&true)).cloned().collect())
}

async fn unpin_op(s: &AppState, k: &Kubo, cid: &str) -> Result<()> {
    // Another pin's import of the same block cannot come between.
    let _lock = s.locks.lock(format!("kubo:{cid}")).await;
    if s.db.wanted_in_kubo(cid)? {
        return Ok(());
    }
    k.unpin(cid).await
}

async fn drop_op(s: &AppState, k: &Kubo, pin: &str) -> Result<()> {
    let cids: HashSet<String> = {
        let c = s.db.conn();
        let mut st = c.prepare_cached("SELECT cid FROM versions WHERE pin = ?1 UNION SELECT content_cid FROM versions WHERE pin = ?1 UNION SELECT head_cid FROM pins WHERE id = ?1")?;
        st.query_map([pin], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
    };
    let all: Vec<_> = cids.iter().map(|c| unpin_op(s, k, c)).collect();
    futures::stream::iter(all).buffer_unordered(PUTS).try_collect::<Vec<()>>().await?;
    Ok(())
}

/// Put a pin's current IPNS record, and take every put queued for it up to
/// `id` off the queue: they all meant this record or an older one.
async fn ipns_op(s: &AppState, k: &Kubo, pin: &str, id: i64) -> Result<bool> {
    let row = s.db.pin(pin)?.filter(|r| !r.removed);
    if let Some(r) = row
        && !s.db.denied(&[&r.id, &r.head_cid, &r.version_cid])?
    {
        if let Err(e) = k.within(Duration::from_secs(s.cfg.republish_put_timeout_secs)).put_ipns(pin, &r.ipns).await {
            tracing::warn!("ipns put for {pin} failed, will retry: {e:#}");
            let c = s.db.conn();
            let n: u32 = c.query_row(
                "SELECT coalesce(max(attempts), 0) FROM kubo_queue WHERE pin = ?1 AND op = 'ipns' AND id <= ?2",
                params![pin, id],
                |r| r.get(0),
            )?;
            c.execute(
                "UPDATE kubo_queue SET attempts = ?3, next = ?4 WHERE pin = ?1 AND op = 'ipns' AND id <= ?2",
                params![pin, id, n + 1, retry_at(n, 600)],
            )?;
            return Ok(false);
        }
        s.db.ipns_put_ok(pin, &r.ipns, now())?;
    }
    s.db.conn().execute("DELETE FROM kubo_queue WHERE pin = ?1 AND op = 'ipns' AND id <= ?2", params![pin, id])?;
    Ok(true)
}

// ---------------------------------------------------------------- collections

/// Whether to collect now. `idle`: no operation on blocks is running or
/// ready to run.
fn collection_due(s: &AppState, idle: bool) -> Result<bool> {
    let c = s.db.conn();
    let t = now();
    if let Some(f) = meta(&c, FORCE)?.and_then(|f| serde_json::from_str::<Value>(&f).ok()) {
        // After the removals that were queued before it.
        let upto = f["id"].as_i64().unwrap_or(0);
        let waiting = c.prepare_cached("SELECT 1 FROM kubo_queue WHERE op IN ('unpin', 'drop') AND id <= ?1")?.exists([upto])?;
        return Ok(!waiting || f["at"].as_u64().unwrap_or(0) + FORCE_WAIT_SECS <= t);
    }
    let Some(since) = garbage(&c)? else {
        return Ok(false);
    };
    let last: Value = meta(&c, LAST_GC)?.and_then(|m| serde_json::from_str(&m).ok()).unwrap_or(Value::Null);
    if last["finished"].as_u64().is_some_and(|f| t < f + s.cfg.kubo_gc_min_gap_secs) {
        return Ok(false);
    }
    // Imports go first while there is time. Start early enough to be done
    // by the ceiling, judging by the last one.
    let ceiling = s.cfg.kubo_gc_ceiling_secs;
    let early = (last["secs"].as_f64().unwrap_or(0.0).ceil() as u64 * 2 + 60).min(ceiling / 2);
    Ok(idle || t >= since + ceiling - early)
}

/// One collection, with no operation half done. What it finds unpinned is
/// garbage.
async fn collect(s: &AppState, k: &Kubo, limit: Duration) -> Result<()> {
    let _alone = s.kubo_ops.write().await;
    let force = s.db.meta(FORCE)?;
    let t = Instant::now();
    let removed = k.within(limit).collect().await?;
    let secs = t.elapsed().as_secs_f64();
    let mut c = s.db.conn();
    let tx = c.transaction()?;
    let last = json!({ "finished": now(), "secs": secs, "removed": removed });
    tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)", params![LAST_GC, last.to_string()])?;
    tx.execute("DELETE FROM meta WHERE key = ?1", [GARBAGE])?;
    if let Some(f) = force {
        tx.execute("DELETE FROM meta WHERE key = ?1 AND value = ?2", params![FORCE, f])?;
    }
    tx.commit()?;
    tracing::info!("kubo collected its garbage: {removed} blocks in {secs:.1} s");
    Ok(())
}

// ----------------------------------------------------------------- the worker

enum Ended {
    Blocks(String, bool),
    Ipns(String, bool),
    Collection(bool),
}

/// How long to go on working. A command leaves IPNS puts to the server and
/// gives up if Kubo stays away.
#[derive(Clone, Copy, PartialEq)]
enum Until {
    Forever,
    /// Every operation on blocks is done.
    Settled,
    /// The forced collection is done.
    Collected,
}

/// Work on the queue.
async fn work(s: &AppState, until: Until) -> Result<()> {
    let cli = until != Until::Forever;
    let Some(k) = s.kubo.clone() else {
        return Ok(());
    };
    let mut tasks = tokio::task::JoinSet::new();
    let (mut busy, mut putting) = (HashSet::new(), HashSet::new());
    let mut ready: VecDeque<(String, i64)> = VecDeque::new();
    let mut collecting = false;
    // Doubled when a collection fails: it may have been cut short.
    let (mut limit, mut collect_after) = (Duration::from_secs(1800), Instant::now());
    // Set when something failed: is it Kubo?
    let mut suspect = false;
    let mut down: Option<Instant> = None;
    let mut wait = Duration::from_millis(250);
    let mut ended = None;
    loop {
        while let Some(r) = ended.take().or_else(|| tasks.try_join_next()) {
            match r.context("kubo queue task")? {
                Ended::Blocks(pin, ok) => {
                    busy.remove(&pin);
                    suspect |= !ok;
                }
                Ended::Ipns(pin, ok) => {
                    putting.remove(&pin);
                    suspect |= !ok;
                }
                Ended::Collection(ok) => {
                    collecting = false;
                    suspect |= !ok;
                    if ok {
                        limit = Duration::from_secs(1800);
                    } else {
                        limit *= 2;
                        collect_after = Instant::now() + Duration::from_secs(10);
                    }
                }
            }
        }
        if suspect {
            if !k.healthy().await {
                let since = *down.get_or_insert_with(|| {
                    tracing::warn!("kubo does not answer; what it is owed waits in the queue");
                    Instant::now()
                });
                if cli && since.elapsed() > Duration::from_secs(30) {
                    bail!("Kubo does not answer; the work stays queued for the server");
                }
                tokio::time::sleep(wait).await;
                wait = (wait * 2).min(Duration::from_secs(5));
                continue;
            }
            suspect = false;
            wait = Duration::from_millis(250);
            if let Some(t) = down.take() {
                tracing::info!("kubo answers again after {:.0?}", t.elapsed());
                s.db.conn().execute("UPDATE kubo_queue SET next = 0", [])?;
            }
        }
        if ready.is_empty() && busy.len() < PINS {
            let c = s.db.conn();
            // The first operation of each pin.
            let mut st = c.prepare_cached(
                "SELECT pin, id FROM (SELECT pin, min(id) AS id, next FROM kubo_queue WHERE op != 'ipns' GROUP BY pin) WHERE next <= ?1 ORDER BY id LIMIT 64",
            )?;
            let rows = st.query_map([now_ms()], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
            for r in rows {
                let r = r?;
                if !busy.contains(&r.0) {
                    ready.push_back(r);
                }
            }
        }
        if !collecting && Instant::now() >= collect_after && collection_due(s, busy.is_empty() && ready.is_empty())? {
            collecting = true;
            let (s, k) = (s.clone(), k.clone());
            tasks.spawn(async move { Ended::Collection(finished("a collection", collect(&s, &k, limit).map(|r| r.map(|()| true))).await) });
        }
        while busy.len() < PINS
            && let Some((pin, id)) = ready.pop_front()
        {
            busy.insert(pin.clone());
            let (s, k) = (s.clone(), k.clone());
            tasks.spawn(async move { Ended::Blocks(pin, finished("an operation", blocks_op(&s, &k, id)).await) });
        }
        if !cli && putting.len() < s.cfg.republish_concurrency.max(1) {
            let due: Vec<(String, i64)> = {
                let c = s.db.conn();
                let mut st = c.prepare_cached(
                    "SELECT q.pin, max(q.id) FROM kubo_queue q WHERE q.op = 'ipns' AND q.next <= ?1
                       AND NOT EXISTS (SELECT 1 FROM kubo_queue b WHERE b.pin = q.pin AND b.op != 'ipns' AND b.id < q.id)
                     GROUP BY q.pin LIMIT 256",
                )?;
                st.query_map([now_ms()], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
            };
            for (pin, id) in due {
                if putting.len() >= s.cfg.republish_concurrency.max(1) {
                    break;
                }
                if putting.insert(pin.clone()) {
                    let (s, k) = (s.clone(), k.clone());
                    tasks.spawn(async move {
                        let ok = finished("an ipns put", ipns_op(&s, &k, &pin, id)).await;
                        Ended::Ipns(pin, ok)
                    });
                }
            }
        }
        if cli && busy.is_empty() && !collecting && s.db.meta(FORCE)?.is_none() && (until == Until::Collected || settled(s)?) {
            return Ok(());
        }
        tokio::select! {
            r = tasks.join_next(), if !tasks.is_empty() => ended = r,
            _ = s.kubo_wake.notified() => {}
            _ = tokio::time::sleep(TICK) => {}
        }
    }
}

/// The outcome of a task: an error of kunai's own, or a panic, is logged
/// and counts as a failure.
async fn finished(what: &str, f: impl Future<Output = Result<bool>>) -> bool {
    match std::panic::AssertUnwindSafe(f).catch_unwind().await {
        Ok(Ok(ok)) => ok,
        Ok(Err(e)) => {
            tracing::warn!("kubo: {what} failed: {e:#}");
            false
        }
        Err(_) => {
            tracing::error!("kubo: {what} panicked");
            false
        }
    }
}

/// Whether every operation on blocks is done. An error once those left
/// have all failed several times.
fn settled(s: &AppState) -> Result<bool> {
    let c = s.db.conn();
    let (left, tries): (u64, u64) = c
        .prepare_cached("SELECT count(*), coalesce(min(attempts), 0) FROM kubo_queue WHERE op != 'ipns'")?
        .query_row([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    if left > 0 && tries >= 5 {
        bail!("{left} operation(s) on Kubo keep failing (see the log); they stay queued");
    }
    Ok(left == 0)
}

/// The right to work on the queue, held as long as the file is open.
fn lock(s: &AppState) -> Result<Option<std::fs::File>> {
    let f = std::fs::File::create(format!("{}/kubo.lock", s.cfg.data))?;
    match f.try_lock() {
        Ok(()) => Ok(Some(f)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
    }
}

/// Work on the queue for as long as the server runs.
pub fn spawn(s: &AppState) {
    if s.kubo.is_none() {
        return;
    }
    let s = s.clone();
    tokio::spawn(async move {
        loop {
            match lock(&s) {
                Ok(Some(_held)) => {
                    if let Err(e) = work(&s, Until::Forever).await {
                        tracing::error!("kubo queue: {e:#}");
                    }
                }
                Ok(None) => {} // a command is working on it
                Err(e) => tracing::error!("kubo queue: {e:#}"),
            }
            tokio::time::sleep(TICK).await;
        }
    });
}

/// For commands: have every operation on blocks queued so far done, by a
/// running server or, if there is none, here.
pub async fn settle(s: &AppState) -> Result<()> {
    let mut away: Option<Instant> = None;
    loop {
        if let Some(_held) = lock(s)? {
            return work(s, Until::Settled).await;
        }
        if settled(s)? {
            return Ok(());
        }
        match &s.kubo {
            Some(k) if !k.healthy().await => {
                if away.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(30) {
                    bail!("Kubo does not answer; the work stays queued for the server");
                }
            }
            _ => away = None,
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Collect now, whatever the minimum gap: first the removals queued so far,
/// then Kubo's garbage. Returns what the collection reported.
pub async fn force(s: &AppState) -> Result<Value> {
    s.kubo.as_ref().context("KUNAI_KUBO_API is not set")?;
    static N: AtomicU64 = AtomicU64::new(0);
    {
        let c = s.db.conn();
        let id: i64 = c.query_row("SELECT coalesce(max(id), 0) FROM kubo_queue", [], |r| r.get(0))?;
        let f =
            json!({ "id": id, "at": now(), "by": format!("{} {} {}", std::process::id(), now_ms(), N.fetch_add(1, Ordering::Relaxed)) });
        c.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)", params![FORCE, f.to_string()])?;
    }
    let started = Instant::now();
    loop {
        if let Some(_held) = lock(s)? {
            work(s, Until::Collected).await?;
        }
        if s.db.meta(FORCE)?.is_none() {
            break;
        }
        if started.elapsed() > Duration::from_secs(60)
            && let Some(k) = &s.kubo
            && !k.healthy().await
        {
            bail!("Kubo does not answer; the collection runs as soon as it does");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Ok(s.db.meta(LAST_GC)?.and_then(|m| serde_json::from_str(&m).ok()).unwrap_or(Value::Null))
}
