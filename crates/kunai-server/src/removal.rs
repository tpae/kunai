//! Removing a pin or a version: by its owner (an unpin), by the operator, or
//! because its time was up (`policy`). All three do the same to the store and
//! the index, and each is one row in `removals`, which only grows (D248).
//!
//! What the instance removed says so at its addresses: `removed` is 2 in the
//! index, and the lookup IDs of the links that went with it are kept.

use crate::api::{latest_urls, now, version_urls};
use crate::db::{BY_INSTANCE, BY_OWNER, PinRow, VersionRow};
use crate::kubo_queue;
use crate::state::AppState;
use crate::store::Tombstone;
use anyhow::Result;
use rusqlite::{Transaction, params};
use std::time::Duration;

/// Who removes, as the log has it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum By {
    Owner,
    Operator,
    /// Nobody opened it and it belonged to no account.
    Lifetime,
}

impl By {
    fn mark(self) -> i64 {
        if self == By::Owner { BY_OWNER } else { BY_INSTANCE }
    }
    fn text(self) -> &'static str {
        match self {
            By::Owner => "owner",
            By::Operator => "operator",
            By::Lifetime => "lifetime",
        }
    }
}

pub fn log(tx: &Transaction, by: By, pin: &str, version: Option<&str>, reason: &str) -> rusqlite::Result<()> {
    // An owner who unpins takes the link to the account away with it.
    tx.execute(
        "INSERT INTO removals (at, pin, version, by, reason, account)
         VALUES (?1, ?2, ?3, ?4, ?5, CASE WHEN ?4 = 'owner' THEN NULL ELSE (SELECT account FROM claims WHERE pin = ?2) END)",
        params![now(), pin, version, by.text(), reason],
    )?;
    Ok(())
}

/// Remember which links end here, so that they can say why.
pub fn keep_links(tx: &Transaction, by: By, which: &str, id: &str) -> rusqlite::Result<()> {
    if by != By::Owner {
        tx.execute(&format!("INSERT OR IGNORE INTO links_removed (lookup, at) SELECT lookup, ?2 FROM grants WHERE {which} = ?1"), params![id, now()])?;
    }
    Ok(())
}

/// Whether the instance removed what this link was for.
pub fn took_link(s: &AppState, lookup: &[u8; 32]) -> rusqlite::Result<bool> {
    s.db.read().prepare_cached("SELECT 1 FROM links_removed WHERE lookup = ?1")?.exists([&lookup[..]])
}

/// Remove a whole pin: its blocks, the IPNS record, its links and its account
/// link. A block goes only if no other pin holds it. The release runs in
/// bounded steps (see `gc`). The caller holds the pin's lock. Returns the
/// addresses to purge once the blocks have gone; `None` when it was removed before.
pub async fn pin(s: &AppState, r: &PinRow, by: By, reason: &str) -> Result<Option<Vec<String>>> {
    let id = &r.id;
    let mut purge = latest_urls(s, id);
    for v in s.db.versions(id)? {
        purge.extend(version_urls(s, &v));
    }
    purge.extend(s.block_urls(&r.head_cid));
    s.store.put_tombstone(&Tombstone { pin: id.clone(), n: None, by_instance: by != By::Owner }).await?;
    crate::grants::step("remove.tombstone");
    s.store.delete_ipns(id).await?;
    crate::grants::step("remove.ipns");
    let (st, id, reason) = (s.clone(), r.id.clone(), reason.to_string());
    let write = move |tx: &Transaction| -> Result<Option<Vec<String>>> {
        let (s, id) = (&st, &id);
        if tx.execute("UPDATE pins SET removed = ?3, updated = ?2 WHERE id = ?1 AND removed = 0", params![id, now(), by.mark()])? == 0 {
            return Ok(None);
        }
        if !s.canary.is(id) {
            log(tx, by, id, None, &reason)?;
        }
        keep_links(tx, by, "pin", id)?;
        crate::db::enqueue(tx, id, "*", "drop")?;
        kubo_queue::drop_pin(s, tx, id)?;
        tx.execute("INSERT OR IGNORE INTO gc_blocks (cid) SELECT cid FROM staged WHERE pin = ?1", [id])?;
        tx.execute("DELETE FROM staged WHERE pin = ?1", [id])?;
        tx.execute("UPDATE versions SET removed = ?2 WHERE pin = ?1 AND removed = 0", params![id, by.mark()])?;
        tx.execute("DELETE FROM claims WHERE pin = ?1", [id])?;
        crate::grants::delete_of_pin(tx, id)?;
        crate::stamps::delete_of_pin(tx, id)?;
        tx.execute("DELETE FROM aside WHERE pin = ?1", [id])?;
        crate::purge::add(s, tx, &purge, crate::purge::HOLD)?;
        Ok(Some(purge))
    };
    let purge = s.db.write(write).await?;
    if purge.is_some() {
        s.waits.wake(&r.id);
        crate::grants::erase(&s.db);
    }
    Ok(purge)
}

/// Remove one version. Only its count on its content or root tree goes;
/// blocks go with it if nothing else uses them. The signed version record
/// stays so the history remains walkable, with this version shown as
/// removed. A tombstone in the store records the removal for `reindex`, which
/// cannot infer it from a missing block when the block is shared.
pub async fn version(s: &AppState, v: &VersionRow, by: By, reason: &str) -> Result<Option<Vec<String>>> {
    let mut purge = latest_urls(s, &v.pin);
    purge.extend(version_urls(s, v));
    s.store.put_tombstone(&Tombstone { pin: v.pin.clone(), n: Some(v.n), by_instance: by != By::Owner }).await?;
    let (st, of, v, reason) = (s.clone(), v.pin.clone(), v.clone(), reason.to_string());
    let write = move |tx: &Transaction| -> Result<Option<Vec<String>>> {
        let s = &st;
        if tx.execute("UPDATE versions SET removed = ?2 WHERE cid = ?1 AND removed = 0", params![v.cid, by.mark()])? == 0 {
            return Ok(None);
        }
        log(tx, by, &v.pin, Some(&v.cid), &reason)?;
        keep_links(tx, by, "version", &v.cid)?;
        crate::db::enqueue(tx, &v.pin, &v.content_cid, "dec")?;
        if v.tree {
            kubo_queue::drop_block(s, tx, &v.pin, &v.content_cid)?;
        }
        crate::grants::delete_of_version(tx, &v.cid)?;
        crate::stamps::delete_of_version(tx, &v.cid)?;
        crate::purge::add(s, tx, &purge, crate::purge::HOLD)?;
        Ok(Some(purge))
    };
    let purge = s.db.write(write).await?;
    if purge.is_some() {
        s.waits.wake(&of);
        crate::grants::erase(&s.db);
    }
    Ok(purge)
}

/// Remove versions that no name and no kept tip reaches, with their records:
/// their owner pruned them. `None`, and nothing changed, if one is reached or
/// a version that stays follows from one. The caller holds the pin's lock.
pub fn prune(s: &AppState, r: &PinRow, gone: &[VersionRow]) -> Result<Option<Vec<String>>> {
    let id = &r.id;
    let mut purge = latest_urls(s, id);
    let numbers: std::collections::HashSet<u64> = gone.iter().map(|v| v.n).collect();
    let mut c = s.db.conn();
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if !numbers.is_disjoint(&crate::db::reached(&tx, id)?) || numbers.contains(&r.latest_n) {
        return Ok(None);
    }
    for v in gone {
        let mut st = tx.prepare_cached("SELECT n FROM parents WHERE pin = ?1 AND parent = ?2")?;
        for child in st.query_map(params![id, v.n], |r| r.get::<_, u64>(0))? {
            if !numbers.contains(&child?) {
                return Ok(None);
            }
        }
    }
    for v in gone {
        purge.extend(version_urls(s, v));
        log(&tx, By::Owner, id, Some(&v.cid), "pruned")?;
        if !v.removed {
            crate::db::enqueue(&tx, id, &v.content_cid, "dec")?;
        }
        if v.tree {
            kubo_queue::drop_block(s, &tx, id, &v.content_cid)?;
        }
        crate::api::unhold_record(s, &tx, id, &v.cid)?;
        crate::grants::delete_of_version(&tx, &v.cid)?;
        crate::stamps::delete_of_version(&tx, &v.cid)?;
        tx.prepare_cached("DELETE FROM parents WHERE pin = ?1 AND n = ?2")?.execute(params![id, v.n])?;
        tx.prepare_cached("DELETE FROM versions WHERE pin = ?1 AND n = ?2")?.execute(params![id, v.n])?;
    }
    crate::purge::add(s, &tx, &purge, crate::purge::HOLD)?;
    crate::grants::step("prune.written");
    tx.commit()?;
    crate::grants::step("prune.committed");
    drop(c);
    s.waits.wake(id);
    crate::grants::erase(&s.db);
    Ok(Some(purge))
}

/// Delete the blocks a removal of `pin` freed (of any: `None`), then purge the addresses: a CDN in
/// front of the store would fetch them again. What is not done in 20 seconds
/// continues in the background.
pub async fn finish(s: &AppState, pin: Option<&str>, purge: &[String]) -> Result<()> {
    s.kubo_wake.notify_one();
    match crate::gc::run_inline(s, pin).await {
        Ok(true) => s.gc_wake.notify_one(),
        Ok(false) => {}
        Err(e) => {
            tracing::warn!("gc after a removal: {e}");
            s.gc_wake.notify_one();
        }
    }
    crate::purge::send(s, purge)
}

/// Watch for what another process wrote to the index (an operator's command
/// beside the running server), do the work it queued, and tell whoever waits.
pub fn spawn_watch(s: &AppState) {
    let s = s.clone();
    tokio::spawn(async move {
        let version = |s: &AppState| s.db.conn().query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0)).unwrap_or_default();
        let mut seen = version(&s);
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let v = version(&s);
            if v != seen {
                seen = v;
                s.gc_wake.notify_one();
                s.kubo_wake.notify_one();
                s.purge_wake.notify_one();
                s.waits.wake_all();
            }
        }
    });
}
