//! Releasing blocks (D80). An unpin only queues work: `dec` takes one
//! count off a pin's row for a block, `drop` removes all of a pin's rows.
//! When a data block's count reaches zero its links are released in turn,
//! so a version's blocks go one changed path at a time and nothing walks a
//! whole repository. Rows that reach zero name their block in
//! `gc_blocks`; a block is deleted from the store and from Kubo once no
//! pin holds or stages it. The queue is in the index, so the work survives
//! a restart; it runs in bounded steps, inline after an unpin and in the
//! background.

use crate::state::AppState;
use anyhow::Result;
use kunai_core::cids::{self, Cid};
use kunai_core::tree::{ChunkList, TreeBlock, decode_block};
use rusqlite::{OptionalExtension, params};

/// The CIDs a repository block links to, with repeats (a directory can
/// hold two files with the same bytes). Raw blocks link to nothing.
pub fn links(cid: &Cid, bytes: &[u8]) -> Vec<Cid> {
    if cid.codec() != cids::DAG_CBOR {
        return vec![];
    }
    if let Ok(t) = decode_block::<TreeBlock>(bytes) {
        return t.links;
    }
    if let Ok(c) = decode_block::<ChunkList>(bytes) {
        return c.chunks;
    }
    vec![]
}

/// Steps of queue work done inline after an unpin before the rest is left
/// to the background loop.
pub const INLINE_STEPS: usize = 2000;

/// Run up to `budget` steps of queued work: releases first, then deletion
/// of the blocks they freed. Returns whether work remains.
pub async fn run(s: &AppState, budget: usize) -> Result<bool> {
    let _g = s.locks.lock("gc").await;
    let mut steps = 0;
    while steps < budget {
        let batch: Vec<(i64, String, String, String)> = {
            let c = s.db.conn();
            let mut st = c.prepare_cached("SELECT id, pin, cid, op FROM gc_queue ORDER BY id LIMIT 256")?;
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<_>>()?
        };
        if batch.is_empty() {
            break;
        }
        // One pin at a time, under its write lock, in queue order.
        let pin = batch[0].1.clone();
        let _p = s.locks.lock(format!("pin:{pin}")).await;
        for (id, p, cid, op) in batch.into_iter().filter(|b| b.1 == pin) {
            steps += release(s, id, &p, &cid, &op).await?;
            if steps >= budget {
                break;
            }
        }
    }
    let more_queue = s.db.conn().prepare_cached("SELECT 1 FROM gc_queue LIMIT 1")?.exists([])?;
    let more_blocks = delete_freed(s, budget.saturating_sub(steps).max(64)).await?;
    Ok(more_queue || more_blocks)
}

/// One queue item. Returns the steps it cost.
async fn release(s: &AppState, id: i64, pin: &str, cid: &str, op: &str) -> Result<usize> {
    if op == "drop" {
        // Up to 1000 of the pin's rows per step; the item stays queued
        // until none is left.
        let mut c = s.db.conn();
        let tx = c.transaction()?;
        let rows: Vec<(String, bool, Option<u64>)> = {
            let mut st = tx.prepare_cached("SELECT cid, data, size FROM held WHERE pin = ?1 LIMIT 1000")?;
            st.query_map([pin], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?
        };
        for (cid, data, size) in &rows {
            tx.prepare_cached("DELETE FROM held WHERE pin = ?1 AND cid = ?2")?.execute(params![pin, cid])?;
            let direct = crate::db::pinned_directly(&tx, cid, *data)?;
            tx.prepare_cached("INSERT OR IGNORE INTO gc_blocks (cid, direct) VALUES (?1, ?2)")?.execute(params![cid, direct])?;
            crate::db::add_usage(&tx, pin, -1, -(size.unwrap_or(0) as i64))?;
        }
        if rows.len() < 1000 {
            tx.execute("DELETE FROM gc_queue WHERE id = ?1", [id])?;
            tx.execute("DELETE FROM usage WHERE pin = ?1", [pin])?;
        }
        tx.commit()?;
        return Ok(rows.len().max(1));
    }
    // dec: read the block's links before taking the count to zero.
    let row: Option<(i64, bool, Option<u64>)> = s
        .db
        .conn()
        .prepare_cached("SELECT count, data, size FROM held WHERE pin = ?1 AND cid = ?2")?
        .query_row(params![pin, cid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?;
    let last = matches!(row, Some((1, _, _)) | Some((i64::MIN..=0, _, _)));
    let children = match (&row, last) {
        (Some((_, true, _)), true) => match cids::parse(cid) {
            Ok(c) if c.codec() == cids::DAG_CBOR => match s.store.get_block(cid).await? {
                Some(b) => links(&c, &b),
                None => {
                    tracing::warn!("gc: block {cid} is missing from the store; its links cannot be released");
                    vec![]
                }
            },
            _ => vec![],
        },
        _ => vec![],
    };
    let mut c = s.db.conn();
    let tx = c.transaction()?;
    if tx.execute("DELETE FROM gc_queue WHERE id = ?1", [id])? == 0 {
        return Ok(1);
    }
    match row {
        None => {}
        Some((_, data, size)) if last => {
            tx.prepare_cached("DELETE FROM held WHERE pin = ?1 AND cid = ?2")?.execute(params![pin, cid])?;
            let direct = crate::db::pinned_directly(&tx, cid, data)?;
            tx.prepare_cached("INSERT OR IGNORE INTO gc_blocks (cid, direct) VALUES (?1, ?2)")?.execute(params![cid, direct])?;
            crate::db::add_usage(&tx, pin, -1, -(size.unwrap_or(0) as i64))?;
            for l in &children {
                crate::db::enqueue(&tx, pin, &l.to_string(), "dec")?;
            }
        }
        Some(_) => {
            tx.prepare_cached("UPDATE held SET count = count - 1 WHERE pin = ?1 AND cid = ?2")?.execute(params![pin, cid])?;
        }
    }
    tx.commit()?;
    Ok(1)
}

/// Delete up to `budget` freed blocks that nothing holds or stages any
/// more. Returns whether more are waiting.
pub async fn delete_freed(s: &AppState, budget: usize) -> Result<bool> {
    let batch: Vec<(String, bool)> = {
        let c = s.db.conn();
        let mut st = c.prepare_cached("SELECT cid, direct FROM gc_blocks LIMIT ?1")?;
        st.query_map([budget as i64], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
    };
    let mut from_kubo = vec![];
    for (cid, direct) in &batch {
        // Under the block's lock: a stage or publish adding the block back
        // takes the same lock (D65).
        let _g = s.locks.lock(format!("cid:{cid}")).await;
        let mut gone = None;
        if s.db.unused(cid)? {
            if let Err(e) = s.store.delete_block(cid).await {
                tracing::warn!("delete {cid}: {e}");
            }
            gone = Some(!s.db.same_hash_used(cid)?);
        }
        // Off this queue and, in the same step, onto Kubo's: a server
        // killed before Kubo has answered finds the block there.
        let mut c = s.db.conn();
        let tx = c.transaction()?;
        if let (Some(remove), Some(_)) = (gone, &s.kubo) {
            tx.prepare_cached("INSERT OR REPLACE INTO kubo_unpins (cid, remove_block) VALUES (?1, ?2)")?.execute(params![cid, remove])?;
        }
        tx.prepare_cached("DELETE FROM gc_blocks WHERE cid = ?1")?.execute([cid])?;
        tx.commit()?;
        drop(c);
        if let Some(remove) = gone {
            from_kubo.push((cid.clone(), *direct, remove));
        }
    }
    // Cached copies of deleted blocks go too.
    if !from_kubo.is_empty() {
        s.purge(from_kubo.iter().map(|(c, _, _)| s.url(&format!("/api/v1/blocks/{c}"))).collect());
    }
    kubo_delete(s, from_kubo).await;
    Ok(batch.len() >= budget)
}

/// Blocks per delete request to Kubo, and how long one step may spend on
/// them. Kubo walks every pinned tree for each block it deletes, and makes
/// pins wait meanwhile, so requests are short and an unpin answers in time.
const KUBO_RM: usize = 16;
const KUBO_STEP: std::time::Duration = std::time::Duration::from_secs(5);

/// Remove deleted blocks from Kubo. Blocks pinned directly (records and
/// single-file content) are unpinned first. A block Kubo refuses to delete
/// (still pinned) is unpinned and deleted on its own. The blocks are in
/// `kubo_unpins` already and leave it as Kubo lets go of them; what fails or
/// does not fit the step is left there for the background loop.
async fn kubo_delete(s: &AppState, blocks: Vec<(String, bool, bool)>) {
    let Some(k) = &s.kubo else { return };
    let limit = std::time::Duration::from_secs(s.cfg.kubo_write_timeout_secs);
    let until = std::time::Instant::now() + KUBO_STEP;
    let mut left = false;
    let mut batch = vec![];
    for (cid, direct, remove) in blocks {
        if !remove {
            crate::api::kubo_unpin(s, &cid, false).await;
            continue;
        }
        if direct && !matches!(tokio::time::timeout(limit, k.unpin(&cid, false)).await, Ok(Ok(()))) {
            tracing::warn!("unpin {cid} from kubo failed; queued for retry");
            left = true;
            continue;
        }
        batch.push(cid);
    }
    for chunk in batch.chunks(KUBO_RM) {
        if left || std::time::Instant::now() >= until {
            left = true;
            break;
        }
        let refused: std::collections::HashSet<String> = match tokio::time::timeout(limit, k.block_rm_many(chunk)).await {
            Ok(Ok(refused)) => refused.into_iter().map(|(cid, _)| cid).collect(),
            Ok(Err(e)) => {
                tracing::warn!("kubo block/rm: {e}; {} blocks queued for retry", chunk.len());
                left = true;
                continue;
            }
            Err(_) => {
                tracing::warn!("kubo block/rm timed out; {} blocks queued for retry", chunk.len());
                left = true;
                continue;
            }
        };
        for cid in chunk {
            if refused.contains(cid) {
                crate::api::kubo_unpin(s, cid, true).await;
            } else if let Err(e) = s.db.conn().execute("DELETE FROM kubo_unpins WHERE cid = ?1", [cid]) {
                tracing::warn!("kubo_unpins: {e}");
            }
        }
    }
    if left {
        s.kubo_left.store(true, std::sync::atomic::Ordering::Relaxed);
        s.gc_wake.notify_one();
    }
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
        tx.execute(
            "INSERT OR IGNORE INTO gc_blocks (cid, direct) SELECT cid, 0 FROM staged WHERE pin = ?1 AND expires < ?2",
            params![pin, t],
        )?;
        n += tx.execute("DELETE FROM staged WHERE pin = ?1 AND expires < ?2", params![pin, t])?;
        tx.commit()?;
    }
    Ok(n)
}

/// Fill in sizes unknown since the schema-3 migration, from the block
/// store, and recompute those pins' usage. Runs once at startup; rows are
/// few (one per version and head of each single-file pin).
pub async fn backfill_sizes(s: &AppState) -> Result<usize> {
    let rows: Vec<(String, String)> = {
        let c = s.db.conn();
        let mut st = c.prepare("SELECT pin, cid FROM held WHERE size IS NULL")?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
    };
    if rows.is_empty() {
        return Ok(0);
    }
    for (pin, cid) in &rows {
        let size = s.store.get_block(cid).await?.map(|b| b.len() as i64).unwrap_or(0);
        s.db.conn().execute("UPDATE held SET size = ?3 WHERE pin = ?1 AND cid = ?2", params![pin, cid, size])?;
    }
    s.db.conn().execute_batch(
        "DELETE FROM usage;
         INSERT INTO usage (pin, blocks, bytes) SELECT pin, count(*), coalesce(sum(size), 0) FROM held GROUP BY pin;",
    )?;
    tracing::info!("filled in the sizes of {} migrated blocks", rows.len());
    Ok(rows.len())
}

/// Run queued releases, deletions and staged-block expiry in the
/// background: woken after every unpin, and every minute.
pub fn spawn(s: &AppState) {
    let s = s.clone();
    tokio::spawn(async move {
        // What a stopped server left for Kubo to delete.
        crate::api::retry_kubo_unpins(&s).await;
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
            // One block at a time, and once: what fails again waits for the
            // next republish cycle or start.
            if s.kubo_left.swap(false, std::sync::atomic::Ordering::Relaxed) {
                crate::api::retry_kubo_unpins(&s).await;
            }
            let _ = tokio::time::timeout(std::time::Duration::from_secs(60), s.gc_wake.notified()).await;
        }
    });
}
