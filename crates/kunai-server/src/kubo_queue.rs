//! What Kubo still has to be told (D122). kunai answers from its own store
//! and index; Kubo follows. Kubo holds no content (D207): only each pin's
//! head record and, of each version a branch or tag points at, the signed
//! record and the root block (D275), which it announces to the IPFS network together with the block address. What
//! they link to is read from there.
//!
//! A change that concerns Kubo puts a row in `kubo_queue` in the same
//! transaction that makes the change, so a server killed at any point
//! either did not make the change or still knows what to tell Kubo:
//!
//! | op     | does                                                            |
//! | ------ | --------------------------------------------------------------- |
//! | `put`  | puts and pins the head `cid`, and record and root of those of versions `first` to `last` that a name points at |
//! | `drop` | removes the block `cid`, or, with none, every record and root of the pin |
//! | `trim` | removes the records and roots of versions no name points at   |
//! | `ipns` | puts the pin's current IPNS record                              |
//!
//! Operations on one pin's blocks run one at a time, in order; different
//! pins run side by side. Each looks at the index when it runs and does
//! what is right by then: nothing no longer wanted is pinned, nothing
//! wanted again is removed. That makes every operation safe to repeat, so
//! one that failed or was cut short simply runs again from its start. An
//! IPNS put waits for the puts queued before it and holds up nothing
//! itself: on the public network it can take a minute.
//!
//! A removed block is deleted from Kubo by name, at once. There is no
//! garbage to collect.
//!
//! One process at a time works on the queue: it holds a lock on the file
//! `kubo.lock` in the data directory.

use crate::api::now;
use crate::kubo::Kubo;
use crate::state::AppState;
use anyhow::{Context, Result, bail};
use futures::{FutureExt, StreamExt, TryStreamExt};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

/// Pins whose blocks are worked on at once.
const PINS: usize = 4;
/// Records and roots in one `block/put`. A root is at most 1 MiB, and most
/// are far smaller.
const PUT_BLOCKS: usize = 16;
/// Removals at once for one pin.
const REMOVALS: usize = 4;
/// How often the queue is looked at without being woken: other processes
/// (`deny`, `resync-kubo`) write to it too.
const TICK: Duration = Duration::from_secs(1);

// ------------------------------------------------------------------ writing

/// A pin has a new head in the index, and names that point at versions between
/// `first` and `last` which none pointed at before.
pub fn put(s: &AppState, tx: &Connection, pin: &str, head: &str, first: i64, last: i64) -> rusqlite::Result<()> {
    if s.kubo.is_none() || s.canary.is(pin) {
        return Ok(());
    }
    tx.prepare_cached("INSERT INTO kubo_queue (pin, op, cid, first, last, created) VALUES (?1, 'put', ?2, ?3, ?4, ?5)")?.execute(params![
        pin,
        head,
        first,
        last,
        now()
    ])?;
    Ok(())
}

/// Every live version of a pin again.
pub fn sync(tx: &Connection, pin: &str) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO kubo_queue (pin, op, cid, first, last, created) SELECT id, 'put', head_cid, 1, last_n, ?2 FROM pins WHERE id = ?1",
        params![pin, now()],
    )?;
    Ok(())
}

fn add(s: &AppState, tx: &Connection, pin: &str, op: &str, cid: &str) -> rusqlite::Result<()> {
    // A canary's pin is nothing for the network: its record would be there
    // for two days after it is gone.
    if s.kubo.is_some() && !s.canary.is(pin) {
        tx.prepare_cached("INSERT INTO kubo_queue (pin, op, cid, created) VALUES (?1, ?2, ?3, ?4)")?.execute(params![pin, op, cid, now()])?;
    }
    Ok(())
}

/// A record or root is no longer wanted, at least by this pin.
pub fn drop_block(s: &AppState, tx: &Connection, pin: &str, cid: &str) -> rusqlite::Result<()> {
    add(s, tx, pin, "drop", cid)
}

/// A whole pin was removed or denied.
pub fn drop_pin(s: &AppState, tx: &Connection, pin: &str) -> rusqlite::Result<()> {
    add(s, tx, pin, "drop", "")
}

/// The pin has a new IPNS record.
pub fn ipns(s: &AppState, tx: &Connection, pin: &str) -> rusqlite::Result<()> {
    add(s, tx, pin, "ipns", "")
}

// ------------------------------------------------------------------ reading

/// For `/healthz`.
pub fn status(s: &AppState) -> Result<Value> {
    let c = s.db.read();
    let (depth, puts, oldest): (u64, u64, Option<u64>) = c
        .prepare_cached("SELECT count(*), coalesce(sum(op = 'ipns'), 0), min(created) FROM kubo_queue")?
        .query_row([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    Ok(json!({ "depth": depth, "ipns": puts, "oldest_secs": oldest.map(|a| now().saturating_sub(a)) }))
}

// ------------------------------------------------------------- the operations

struct Op {
    id: i64,
    pin: String,
    op: String,
    cid: String,
    first: i64,
    last: i64,
    attempts: u32,
}

fn read_op(s: &AppState, id: i64) -> Result<Option<Op>> {
    Ok(s.db
        .conn()
        .prepare_cached("SELECT id, pin, op, cid, first, last, attempts FROM kubo_queue WHERE id = ?1")?
        .query_row([id], |r| Ok(Op { id: r.get(0)?, pin: r.get(1)?, op: r.get(2)?, cid: r.get(3)?, first: r.get(4)?, last: r.get(5)?, attempts: r.get(6)? }))
        .optional()?)
}

/// Run one operation on a pin's blocks and take it off the queue, or note
/// that it failed. Returns whether it succeeded.
async fn blocks_op(s: &AppState, k: &Kubo, id: i64) -> Result<bool> {
    let Some(op) = read_op(s, id)? else {
        return Ok(true);
    };
    // Longer each time: a call may be slow, not stuck.
    let k = k.within(Duration::from_secs(s.cfg.kubo_write_timeout_secs) * (1 << op.attempts.min(6)));
    let r = match op.op.as_str() {
        "put" => put_op(s, &k, &op).await,
        "drop" if op.cid.is_empty() => drop_op(s, &k, &op.pin).await,
        "drop" => remove(s, &k, &op.cid).await,
        "trim" => trim_op(s, &k, &op.pin).await,
        other => Err(anyhow::anyhow!("unknown operation {other:?}")),
    };
    let c = s.db.conn();
    match r {
        Ok(()) => {
            c.execute("DELETE FROM kubo_queue WHERE id = ?1", [op.id])?;
            Ok(true)
        }
        Err(e) => {
            tracing::warn!("kubo: {} for {} failed (attempt {}), will retry: {e:#}", op.op, op.pin, op.attempts + 1);
            c.execute("UPDATE kubo_queue SET attempts = attempts + 1, next = ?2 WHERE id = ?1", params![op.id, retry_at(op.attempts, 60)])?;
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

async fn put_op(s: &AppState, k: &Kubo, op: &Op) -> Result<()> {
    let mut all: Vec<String> = {
        let c = s.db.conn();
        let mut st = c.prepare_cached(
            "WITH t AS (SELECT DISTINCT n FROM refs WHERE pin = ?1 AND n BETWEEN ?2 AND ?3)
             SELECT v.cid FROM t JOIN versions v ON v.pin = ?1 AND v.n = t.n
             UNION SELECT v.content_cid FROM t JOIN versions v ON v.pin = ?1 AND v.n = t.n WHERE v.tree = 1 AND v.removed = 0",
        )?;
        st.query_map(params![op.pin, op.first, op.last], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
    };
    if !all.contains(&op.cid) {
        all.push(op.cid.clone());
    }
    for part in all.chunks(PUT_BLOCKS) {
        // A removal of the same block cannot come between the look at the
        // index and the pin.
        let _locks = s.locks.lock_all(part.iter().map(|c| format!("kubo:{c}"))).await;
        let mut blocks = vec![];
        for cid in part {
            if !s.db.wanted_in_kubo(cid)? {
                continue;
            }
            match s.store.get_block(cid).await? {
                Some(b) => blocks.push((cid.clone(), b)),
                None => tracing::warn!("kubo: {cid} of {} is not in the store", op.pin),
            }
        }
        let refs: Vec<(String, &[u8])> = blocks.iter().map(|(c, b)| (c.clone(), &b[..])).collect();
        // All of them are dag-cbor: Kubo keeps blocks by hash alone, so a
        // raw block with the bytes of somebody's record would be the same
        // block there, and removing one would remove the other.
        k.put_blocks("dag-cbor", &refs).await?;
        let cids: Vec<String> = blocks.into_iter().map(|b| b.0).collect();
        k.pin_direct(&cids).await.context("pinning")?;
    }
    Ok(())
}

/// Delete a block from Kubo unless a pin still wants it there.
async fn remove(s: &AppState, k: &Kubo, cid: &str) -> Result<()> {
    let _lock = s.locks.lock(format!("kubo:{cid}")).await;
    if s.db.wanted_in_kubo(cid)? {
        return Ok(());
    }
    k.remove(cid).await
}

async fn drop_op(s: &AppState, k: &Kubo, pin: &str) -> Result<()> {
    let cids: Vec<String> = {
        let c = s.db.conn();
        let mut st = c.prepare_cached(
            // A pin from before names may still have every version there.
            "WITH t AS (SELECT cid, content_cid, tree FROM versions v WHERE pin = ?1
                AND EXISTS (SELECT 1 FROM refs r WHERE r.pin = ?1 AND (r.n = v.n OR r.handle = x'')))
             SELECT cid FROM t UNION SELECT content_cid FROM t WHERE tree = 1
             UNION SELECT head_cid FROM pins WHERE id = ?1",
        )?;
        st.query_map([pin], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
    };
    let all: Vec<_> = cids.iter().map(|c| remove(s, k, c)).collect();
    futures::stream::iter(all).buffer_unordered(REMOVALS).try_collect::<Vec<()>>().await?;
    Ok(())
}

/// Take what no name points at out of Kubo: before names, every version of a
/// pin was there.
async fn trim_op(s: &AppState, k: &Kubo, pin: &str) -> Result<()> {
    let cids: Vec<String> = {
        let c = s.db.conn();
        let mut st = c.prepare_cached(
            "WITH o AS (SELECT cid, content_cid, tree FROM versions v WHERE pin = ?1 AND NOT EXISTS (SELECT 1 FROM refs r WHERE r.pin = ?1 AND r.n = v.n))
             SELECT cid FROM o UNION SELECT content_cid FROM o WHERE tree = 1",
        )?;
        st.query_map([pin], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
    };
    let all: Vec<_> = cids.iter().map(|c| remove(s, k, c)).collect();
    futures::stream::iter(all).buffer_unordered(REMOVALS).try_collect::<Vec<()>>().await?;
    Ok(())
}

/// Once per index: queue a `trim` for every pin from before names.
pub fn trim_all(s: &AppState) -> Result<()> {
    if s.kubo.is_none() || s.db.meta("kubo_tips")?.is_some() {
        return Ok(());
    }
    let mut c = s.db.conn();
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let n = tx.execute("INSERT INTO kubo_queue (pin, op, created) SELECT id, 'trim', ?1 FROM pins WHERE removed = 0 AND last_n > 1", [now()])?;
    tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('kubo_tips', '1')", [])?;
    tx.commit()?;
    if n > 0 {
        tracing::info!("kubo: only what branches and tags point at stays there from now on; {n} pin(s) are trimmed in the background");
    }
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
            let n: u32 =
                c.query_row("SELECT coalesce(max(attempts), 0) FROM kubo_queue WHERE pin = ?1 AND op = 'ipns' AND id <= ?2", params![pin, id], |r| r.get(0))?;
            c.execute("UPDATE kubo_queue SET attempts = ?3, next = ?4 WHERE pin = ?1 AND op = 'ipns' AND id <= ?2", params![pin, id, n + 1, retry_at(n, 600)])?;
            return Ok(false);
        }
        s.db.ipns_put_ok(pin, &r.ipns, now())?;
    }
    s.db.conn().execute("DELETE FROM kubo_queue WHERE pin = ?1 AND op = 'ipns' AND id <= ?2", params![pin, id])?;
    Ok(true)
}

// ----------------------------------------------------------------- the worker

enum Ended {
    Blocks(String, bool),
    Ipns(String, bool),
}

/// How long to go on working. A command leaves IPNS puts to the server and
/// gives up if Kubo stays away.
#[derive(Clone, Copy, PartialEq)]
enum Until {
    Forever,
    /// Every operation on blocks is done.
    Settled,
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
    let mut due: VecDeque<(String, i64)> = VecDeque::new();
    // When `due` was last filled, and how long that took.
    let mut looked = None;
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
            let c = s.db.read();
            // The first operation of each pin, oldest first: it stops at the
            // 64th and does not read the rest of the queue.
            let mut st = c.prepare_cached(
                "SELECT pin, id FROM kubo_queue q WHERE op != 'ipns' AND next <= ?1
                   AND NOT EXISTS (SELECT 1 FROM kubo_queue b WHERE b.pin = q.pin AND b.op != 'ipns' AND b.id < q.id)
                 ORDER BY id LIMIT 64",
            )?;
            let rows = st.query_map([now_ms()], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
            for r in rows {
                let r = r?;
                if !busy.contains(&r.0) {
                    ready.push_back(r);
                }
            }
        }
        while busy.len() < PINS
            && let Some((pin, id)) = ready.pop_front()
        {
            busy.insert(pin.clone());
            let (s, k) = (s.clone(), k.clone());
            tasks.spawn(async move { Ended::Blocks(pin, finished("an operation", blocks_op(&s, &k, id)).await) });
        }
        if !cli && putting.len() < s.cfg.republish_concurrency.max(1) {
            // Most of a long queue waits for blocks that come first, and to
            // find that out it is read to its end: not for every put.
            if due.is_empty() && looked.is_none_or(|(at, took): (Instant, Duration)| at.elapsed() >= took * 10) {
                let t = Instant::now();
                let c = s.db.read();
                let mut st = c.prepare_cached(
                    "SELECT q.pin, (SELECT max(m.id) FROM kubo_queue m WHERE m.pin = q.pin AND m.op = 'ipns'
                        AND NOT EXISTS (SELECT 1 FROM kubo_queue b WHERE b.pin = q.pin AND b.op != 'ipns' AND b.id < m.id))
                     FROM kubo_queue q WHERE q.op = 'ipns' AND q.next <= ?1
                       AND NOT EXISTS (SELECT 1 FROM kubo_queue b WHERE b.pin = q.pin AND b.op != 'ipns' AND b.id < q.id)
                     ORDER BY q.id LIMIT 256",
                )?;
                due = st.query_map([now_ms()], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
                looked = Some((Instant::now(), t.elapsed()));
            }
            while putting.len() < s.cfg.republish_concurrency.max(1)
                && let Some((pin, id)) = due.pop_front()
            {
                if putting.insert(pin.clone()) {
                    let (s, k) = (s.clone(), k.clone());
                    tasks.spawn(async move {
                        let ok = finished("an ipns put", ipns_op(&s, &k, &pin, id)).await;
                        Ended::Ipns(pin, ok)
                    });
                }
            }
        }
        if cli && busy.is_empty() && settled(s)? {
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
    let (left, tries): (u64, u64) =
        c.prepare_cached("SELECT count(*), coalesce(min(attempts), 0) FROM kubo_queue WHERE op != 'ipns'")?.query_row([], |r| Ok((r.get(0)?, r.get(1)?)))?;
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
