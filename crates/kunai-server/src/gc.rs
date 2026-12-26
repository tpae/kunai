//! Releasing blocks (D80). An unpin only queues work: `dec` takes one
//! count off a pin's row for a block, `drop` removes all of a pin's rows.
//! When a data block's count reaches zero its links are released in turn,
//! so a version's blocks go one changed path at a time and nothing walks a
//! whole repository. Rows that reach zero name their block in
//! `gc_blocks`; a block is deleted from the store once no pin holds or
//! stages it. Kubo lets go of it on its own (see `kubo_queue`). The queue is in the index, so the work survives
//! a restart; it runs in bounded steps, inline after an unpin and in the
//! background.

use crate::state::AppState;
use anyhow::Result;
use futures::{StreamExt, TryStreamExt};
use kunai_core::cids::{self, Cid};
use kunai_core::tree::Linking;
use rusqlite::{OptionalExtension, params};

/// The CIDs a repository block links to, with repeats (a directory can
/// hold two files with the same bytes). Raw blocks link to nothing.
pub fn links(cid: &Cid, bytes: &[u8]) -> Vec<Cid> {
    if cid.codec() != cids::DAG_CBOR {
        return vec![];
    }
    Linking::decode(bytes).map(Linking::links).unwrap_or_default()
}

/// How long an unpin works on the queue before it answers and leaves the rest
/// to the background loop. The store's public address serves a block until
/// it is deleted, so an answer that comes first would promise too much (D225).
pub const INLINE: std::time::Duration = std::time::Duration::from_secs(20);

/// Work on what the queue holds for one pin (for all: `None`) until that is
/// done or `INLINE` has passed. Returns whether work remains. What others
/// removed is left to them: whoever waits here waits for their own removal.
///
/// The releases need no lock but the pin's. The deletion is one pass over
/// all freed blocks, whoever freed them: of many who wait for one, the next
/// to get the lock deletes for all, and the others find it done.
pub async fn run_inline(s: &AppState, pin: Option<&str>) -> Result<bool> {
    use std::sync::atomic::Ordering::SeqCst;
    let until = std::time::Instant::now() + INLINE;
    let late = || std::time::Instant::now() >= until;
    while releases(s, 2000, pin).await?.1 {
        if late() {
            return Ok(true);
        }
    }
    // A pass that begins after this sees what was freed above.
    let ticket = s.gc_tickets.fetch_add(1, SeqCst) + 1;
    loop {
        let _g = s.locks.lock("gc").await;
        if s.gc_swept.load(SeqCst) >= ticket {
            return Ok(false);
        }
        let covers = s.gc_tickets.load(SeqCst);
        if !delete_freed(s, 2000).await? {
            s.gc_swept.fetch_max(covers, SeqCst);
            return Ok(false);
        }
        if late() {
            return Ok(true);
        }
    }
}

/// Run up to `budget` steps of queued work: releases first, then deletion
/// of the blocks they freed. Returns whether work remains.
pub async fn run(s: &AppState, budget: usize) -> Result<bool> {
    let _g = s.locks.lock("gc").await;
    let (steps, more_queue) = releases(s, budget, None).await?;
    let more_blocks = delete_freed(s, budget.saturating_sub(steps).max(64)).await?;
    Ok(more_queue || more_blocks)
}

/// Up to `budget` steps of releases, of one pin or of all. Returns the steps
/// and whether more are queued. Several may run at once: each item is worked
/// on under its pin's lock, and one that is gone by then costs nothing.
async fn releases(s: &AppState, budget: usize, only: Option<&str>) -> Result<(usize, bool)> {
    let mut steps = 0;
    while steps < budget {
        let batch: Vec<(i64, String, String, String)> = {
            let c = s.db.read();
            let row = |r: &rusqlite::Row| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?));
            let found: rusqlite::Result<_> = match only {
                Some(p) => c.prepare_cached("SELECT id, pin, cid, op FROM gc_queue WHERE pin = ?1 ORDER BY id LIMIT 256")?.query_map([p], row)?.collect(),
                None => c.prepare_cached("SELECT id, pin, cid, op FROM gc_queue ORDER BY id LIMIT 256")?.query_map([], row)?.collect(),
            };
            found?
        };
        // One pin at a time, under its write lock, in queue order.
        let Some(pin) = batch.first().map(|b| b.1.clone()) else { return Ok((steps, false)) };
        let _p = s.locks.lock(format!("pin:{pin}")).await;
        let mut decs: Vec<(i64, String)> = vec![];
        for (id, _, cid, op) in batch.into_iter().filter(|b| b.1 == pin) {
            if op != "drop" && !decs.iter().any(|d| d.1 == cid) {
                decs.push((id, cid));
                continue;
            }
            // In queue order: those before it first. A block that is here
            // twice is counted down once a turn.
            steps += lower(s, &pin, std::mem::take(&mut decs)).await?;
            if op == "drop" {
                steps += drop_held(s, id, pin.clone()).await?;
            } else {
                decs.push((id, cid));
            }
        }
        steps += lower(s, &pin, decs).await?;
    }
    let c = s.db.read();
    let more = match only {
        Some(p) => c.prepare_cached("SELECT 1 FROM gc_queue WHERE pin = ?1 LIMIT 1")?.exists([p])?,
        None => c.prepare_cached("SELECT 1 FROM gc_queue LIMIT 1")?.exists([])?,
    };
    Ok((steps, more))
}

/// A pin's `drop`: up to 1000 of its rows per step; the item stays queued
/// until none is left. Returns the steps it cost.
async fn drop_held(s: &AppState, id: i64, pin: String) -> Result<usize> {
    let write = move |tx: &rusqlite::Transaction| -> Result<usize> {
        let pin = pin.as_str();
        // Somebody else was here first.
        if !tx.prepare_cached("SELECT 1 FROM gc_queue WHERE id = ?1")?.exists([id])? {
            return Ok(1);
        }
        let rows: Vec<(String, Option<u64>)> = {
            let mut st = tx.prepare_cached("SELECT cid, size FROM held WHERE pin = ?1 LIMIT 1000")?;
            st.query_map([pin], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
        };
        for (cid, size) in &rows {
            tx.prepare_cached("DELETE FROM held WHERE pin = ?1 AND cid = ?2")?.execute(params![pin, cid])?;
            tx.prepare_cached("INSERT OR IGNORE INTO gc_blocks (cid) VALUES (?1)")?.execute([cid])?;
            crate::db::add_usage(tx, pin, -1, -(size.unwrap_or(0) as i64))?;
        }
        if rows.len() < 1000 {
            tx.execute("DELETE FROM gc_queue WHERE id = ?1", [id])?;
            tx.execute("DELETE FROM usage WHERE pin = ?1", [pin])?;
        }
        Ok(rows.len().max(1))
    };
    s.db.write(write).await
}

/// `dec` items of one pin, each of another block, in one commit. Returns the
/// steps they cost.
async fn lower(s: &AppState, pin: &str, items: Vec<(i64, String)>) -> Result<usize> {
    if items.is_empty() {
        return Ok(0);
    }
    // Read the links of a block before its count goes to zero.
    let seen = items.into_iter().map(|(id, cid)| async move {
        let row: Option<(i64, bool, Option<u64>)> =
            s.db.read()
                .prepare_cached("SELECT count, data, size FROM held WHERE pin = ?1 AND cid = ?2")?
                .query_row(params![pin, cid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .optional()?;
        let last = row.is_some_and(|r| r.0 <= 1);
        let mut children = vec![];
        if last && row.is_some_and(|r| r.1) && cids::parse(&cid).is_ok_and(|c| c.codec() == cids::DAG_CBOR) {
            match s.store.get_block(&cid).await? {
                Some(b) => children = links(&cids::parse(&cid)?, &b),
                None => tracing::warn!("gc: block {cid} is missing from the store; its links cannot be released"),
            }
        }
        anyhow::Ok((id, cid, row, last, children))
    });
    let seen: Vec<_> = futures::stream::iter(seen.collect::<Vec<_>>()).buffered(16).try_collect().await?;
    let pin = pin.to_string();
    let write = move |tx: &rusqlite::Transaction| -> Result<usize> {
        for (id, cid, row, last, children) in &seen {
            // An operator's command works on the queue too, in another process:
            // what it changed since stays queued.
            let count: Option<i64> =
                tx.prepare_cached("SELECT count FROM held WHERE pin = ?1 AND cid = ?2")?.query_row(params![pin, cid], |r| r.get(0)).optional()?;
            if count != row.map(|r| r.0) || tx.prepare_cached("DELETE FROM gc_queue WHERE id = ?1")?.execute([id])? == 0 {
                continue;
            }
            match row {
                None => {}
                Some((_, _, size)) if *last => {
                    tx.prepare_cached("DELETE FROM held WHERE pin = ?1 AND cid = ?2")?.execute(params![pin, cid])?;
                    tx.prepare_cached("INSERT OR IGNORE INTO gc_blocks (cid) VALUES (?1)")?.execute([cid])?;
                    crate::db::add_usage(tx, &pin, -1, -(size.unwrap_or(0) as i64))?;
                    for l in children {
                        crate::db::enqueue(tx, &pin, &l.to_string(), "dec")?;
                    }
                }
                Some(_) => {
                    tx.prepare_cached("UPDATE held SET count = count - 1 WHERE pin = ?1 AND cid = ?2")?.execute(params![pin, cid])?;
                }
            }
        }
        Ok(seen.len())
    };
    s.db.write(write).await
}

/// Blocks deleted from the store in one request.
const DELETES: usize = 1000;

/// Delete up to `budget` freed blocks from the store that nothing holds or
/// stages any more. Returns whether more are waiting. One the store failed to
/// delete stays queued: the store's public address would go on serving it.
pub async fn delete_freed(s: &AppState, budget: usize) -> Result<bool> {
    let batch: Vec<String> = {
        let c = s.db.read();
        let mut st = c.prepare_cached("SELECT cid FROM gc_blocks LIMIT ?1")?;
        st.query_map([budget as i64], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
    };
    // That these are free must outlast a power cut before they are gone.
    s.db.settle();
    let mut failures = 0;
    for part in batch.chunks(DELETES) {
        // Under the blocks' locks: a stage or publish adding one back takes
        // the same lock (D65).
        let _g = s.locks.lock_all(part.iter().map(|c| format!("cid:{c}"))).await;
        let mut unused = vec![];
        for cid in part {
            if s.db.unused(cid)? {
                unused.push(cid.clone());
            }
        }
        let failed: std::collections::HashSet<String> = s
            .store
            .delete_blocks(&unused)
            .await
            .into_iter()
            .map(|(cid, e)| {
                tracing::warn!("delete {cid}: {e}");
                cid
            })
            .collect();
        failures += failed.len();
        // Cached copies of deleted blocks go too.
        let urls: Vec<String> = unused.iter().filter(|c| !failed.contains(*c)).flat_map(|c| s.block_urls(c)).collect();
        {
            let mut c = s.db.conn();
            let tx = c.transaction()?;
            for cid in part.iter().filter(|c| !failed.contains(*c)) {
                tx.prepare_cached("DELETE FROM gc_blocks WHERE cid = ?1")?.execute([cid])?;
            }
            crate::purge::add(s, &tx, &urls, std::time::Duration::ZERO)?;
            tx.commit()?;
        }
        s.purge_wake.notify_one();
    }
    if failures > 0 {
        anyhow::bail!("{failures} block(s) could not be deleted from the store; they stay queued");
    }
    Ok(batch.len() >= budget)
}

/// Every block reachable from a repository root, read from the store.
pub async fn tree_blocks(s: &AppState, root: &str, out: &mut std::collections::HashSet<String>) -> Result<()> {
    let mut stack = vec![root.to_string()];
    while let Some(c) = stack.pop() {
        if !out.insert(c.clone()) {
            continue;
        }
        let cid = cids::parse(&c)?;
        if cid.codec() != cids::DAG_CBOR {
            continue;
        }
        if let Some(b) = s.store.get_block(&c).await? {
            stack.extend(links(&cid, &b).into_iter().map(|l| l.to_string()));
        }
    }
    Ok(())
}

/// Delete staged blocks whose publish never came. Each pin's rows go under
/// its write lock, so a publish using them is never cut short.
pub async fn expire_staged(s: &AppState) -> Result<usize> {
    let pins: Vec<String> = {
        let c = s.db.conn();
        let mut st = c.prepare_cached("SELECT DISTINCT pin FROM staged WHERE expires < ?1 LIMIT 100")?;
        st.query_map([crate::api::now() as i64], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
    };
    let mut n = 0;
    for pin in pins {
        let _p = s.locks.lock(format!("pin:{pin}")).await;
        let mut c = s.db.conn();
        let tx = c.transaction()?;
        let t = crate::api::now() as i64;
        tx.execute("INSERT OR IGNORE INTO gc_blocks (cid) SELECT cid FROM staged WHERE pin = ?1 AND expires < ?2", params![pin, t])?;
        n += tx.execute("DELETE FROM staged WHERE pin = ?1 AND expires < ?2", params![pin, t])?;
        tx.commit()?;
    }
    Ok(n)
}

/// Run queued releases, deletions and staged-block expiry in the
/// background: woken after every unpin, and every minute.
pub fn spawn(s: &AppState) {
    let s = s.clone();
    tokio::spawn(async move {
        loop {
            if let Err(e) = expire_staged(&s).await {
                tracing::warn!("expiring staged blocks: {e}");
            }
            loop {
                match run(&s, 5000).await {
                    Ok(true) => tokio::task::yield_now().await,
                    Ok(false) => break,
                    Err(e) => {
                        tracing::warn!("gc: {e}");
                        break;
                    }
                }
            }
            // What was removed from packs a minute ago or longer.
            loop {
                match s.store.sweep(crate::packs::SETTLE, 16).await {
                    Ok(done) if done == Default::default() => break,
                    Ok(_) => tokio::task::yield_now().await,
                    Err(e) => {
                        tracing::warn!("packs: {e:#}");
                        break;
                    }
                }
            }
            let _ = tokio::time::timeout(std::time::Duration::from_secs(60), s.gc_wake.notified()).await;
        }
    });
}
