//! Each hour, a piece of the index against the store (D306): are the blocks
//! there, of the size the index says, and some of them whole; is each pin's
//! signed record the one the index has. The next hour takes the next piece,
//! so in time it has seen all. `fsck` is the full check, and the one that repairs.

use crate::api::now;
use crate::state::AppState;
use anyhow::Result;
use futures::StreamExt;
use kunai_core::cids;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;

/// Of the blocks looked at, one in this many is read and hashed.
const READ: usize = 20;
/// One pin's record for this many blocks.
const PINS: usize = 10;
/// Disagreements that are remembered.
const MOST: usize = 1000;
const AT_ONCE: usize = 8;

#[derive(Default)]
pub struct Sample {
    /// What disagreed when last looked at. It is looked at again each time,
    /// and goes when it is right.
    pub wrong: Mutex<BTreeMap<String, &'static str>>,
    pub looked_at: std::sync::atomic::AtomicU64,
    /// Unix seconds of the last time it came to its end; 0 for never.
    pub at: std::sync::atomic::AtomicU64,
}

pub fn status(s: &AppState) -> Value {
    use std::sync::atomic::Ordering::Relaxed;
    if s.cfg.sample_blocks == 0 {
        return json!("off");
    }
    let w = s.sample.wrong.lock().unwrap_or_else(|e| e.into_inner());
    json!({
        "disagreements": w.len(),
        "such_as": w.iter().take(5).map(|(what, why)| format!("{what}: {why}")).collect::<Vec<_>>(),
        "looked_at": s.sample.looked_at.load(Relaxed),
        "at": s.sample.at.load(Relaxed),
    })
}

pub fn spawn(s: &AppState) {
    if s.cfg.sample_blocks == 0 {
        return;
    }
    let s = s.clone();
    tokio::spawn(async move {
        let every = Duration::from_secs(s.cfg.sample_secs.max(1));
        tokio::time::sleep(every.min(Duration::from_secs(60))).await;
        loop {
            if let Err(e) = run(&s).await {
                tracing::warn!("comparing a sample of the index with the store: {e:#}");
            }
            tokio::time::sleep(every).await;
        }
    });
}

/// What is wrong with a block, if anything is. What is removed at this very
/// moment is not wrong.
async fn block(s: &AppState, cid: &str, whole: bool) -> Result<Option<&'static str>> {
    for last in [false, true] {
        let size: Option<Option<i64>> = {
            use rusqlite::OptionalExtension;
            s.db.read().prepare_cached("SELECT size FROM held WHERE cid = ?1 LIMIT 1")?.query_row([cid], |r| r.get(0)).optional()?
        };
        let Some(size) = size else { return Ok(None) };
        let wrong = match s.store.block_size(cid).await? {
            None if s.db.block_servable(cid)? != Some(true) => None,
            None => Some("not in the store"),
            Some(is) if size.is_some_and(|z| z as u64 != is) => Some("of another size in the store"),
            Some(_) if whole => match s.store.get_block(cid).await? {
                Some(b) if cids::parse(cid).is_ok_and(|c| cids::check(&c, &b).is_ok()) => None,
                _ => Some("damaged in the store"),
            },
            Some(_) => None,
        };
        if wrong.is_none() || last {
            return Ok(wrong);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Ok(None)
}

async fn record(s: &AppState, pin: &str) -> Result<Option<&'static str>> {
    // A publish changes the store and then the index, under this lock.
    let _g = s.locks.lock(format!("pin:{pin}")).await;
    let Some(r) = s.db.pin(pin)?.filter(|r| !r.removed) else { return Ok(None) };
    if s.db.denied(&[pin])? {
        return Ok(None);
    }
    Ok(match s.store.get_ipns(pin).await? {
        Some(b) if b == r.ipns => None,
        Some(_) => Some("another signed record in the store"),
        None => Some("no signed record in the store"),
    })
}

/// The next `n` of a list that is walked round and round.
fn next(s: &AppState, mark: &str, sql: &str, n: usize) -> Result<Vec<String>> {
    let after = s.db.meta(mark)?.unwrap_or_default();
    let v: Vec<String> = s.db.read().prepare_cached(sql)?.query_map(rusqlite::params![after, n as i64], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    s.db.set_meta(mark, if v.len() < n { "" } else { v.last().map_or("", |l| l) })?;
    Ok(v)
}

/// One piece, and what was wrong before.
pub async fn run(s: &AppState) -> Result<()> {
    use std::sync::atomic::Ordering::Relaxed;
    let n = s.cfg.sample_blocks;
    let mut look: Vec<(String, bool)> = {
        let w = s.sample.wrong.lock().unwrap_or_else(|e| e.into_inner());
        w.keys().map(|k| (k.clone(), true)).collect()
    };
    let blocks = next(s, "sample_block", "SELECT DISTINCT cid FROM held WHERE cid > ?1 ORDER BY cid LIMIT ?2", n)?;
    look.extend(blocks.into_iter().enumerate().map(|(i, c)| (c, i % READ == 0)));
    let pins = next(s, "sample_pin", "SELECT id FROM pins WHERE id > ?1 AND removed = 0 ORDER BY id LIMIT ?2", n.div_ceil(PINS))?;
    look.extend(pins.into_iter().map(|p| (p, false)));
    let all = futures::stream::iter(look)
        .map(|(what, whole)| async move {
            let r = if what.starts_with('k') { record(s, &what).await } else { block(s, &what, whole).await };
            (what, r)
        })
        .buffer_unordered(AT_ONCE);
    let mut all = std::pin::pin!(all);
    while let Some((what, r)) = all.next().await {
        // A store that does not answer disagrees with nothing.
        let r = r?;
        s.sample.looked_at.fetch_add(1, Relaxed);
        let mut w = s.sample.wrong.lock().unwrap_or_else(|e| e.into_inner());
        match r {
            Some(why) if w.len() < MOST => {
                if w.insert(what.clone(), why).is_none() {
                    tracing::error!("the index and the store disagree: {what} is {why}. kunai-server fsck looks at all of it");
                }
            }
            Some(_) => {}
            None => {
                w.remove(&what);
            }
        }
    }
    s.sample.at.store(now(), Relaxed);
    Ok(())
}
