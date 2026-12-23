//! What the CDN still has to be told (D230). A change that makes a cached
//! copy wrong puts one row per URL and per receiver (Cloudflare's zone, the
//! operator's hook) in `purge_queue`, in the transaction that makes the
//! change. A row goes once its receiver has said yes, so a receiver that is
//! down, or a server that is killed, delays a purge and does not lose it.
//!
//! A URL of a removed block must not be purged before the block has left the
//! store: a CDN in front of the store would fetch it again. Such rows are
//! written when the block is deleted (`gc`), or held back (`HOLD`) until the
//! request that deletes it says that it has.

use crate::api::now;
use crate::state::AppState;
use anyhow::{Result, bail};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::time::Duration;

/// How long rows wait for the request that wrote them to delete the blocks.
/// Longer than a removal works before it answers (`gc::INLINE`).
pub const HOLD: Duration = Duration::from_secs(45);
/// How often the queue is looked at without being woken.
const TICK: Duration = Duration::from_secs(1);
/// The longest pause after failures.
const LONGEST: Duration = Duration::from_secs(300);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Target {
    Hook,
    Cloudflare,
}

impl Target {
    fn name(self) -> &'static str {
        match self {
            Target::Hook => "hook",
            Target::Cloudflare => "cloudflare",
        }
    }
    /// URLs one request may name.
    fn batch(self) -> usize {
        match self {
            Target::Hook => 1000,
            Target::Cloudflare => 30,
        }
    }
}

fn targets(s: &AppState) -> Vec<Target> {
    let mut t = vec![];
    if s.cfg.purge_hook.is_some() {
        t.push(Target::Hook);
    }
    if s.cfg.cf_zone.is_some() && s.cfg.cf_token.is_some() {
        t.push(Target::Cloudflare);
    }
    t
}

/// Queue URLs, not to be sent before `hold` has passed. One that is queued
/// already is sent again from the start and keeps its age: a request under
/// way may have been made before this change.
pub fn add(s: &AppState, c: &Connection, urls: &[String], hold: Duration) -> rusqlite::Result<()> {
    let next = if hold.is_zero() { 0 } else { now_ms() + hold.as_millis() as i64 };
    for t in targets(s) {
        let mut st = c.prepare_cached(
            "INSERT OR REPLACE INTO purge_queue (target, url, created, next)
             VALUES (?1, ?2, coalesce((SELECT created FROM purge_queue WHERE target = ?1 AND url = ?2), ?3), ?4)",
        )?;
        for u in urls {
            st.execute(params![t.name(), u, now(), next])?;
        }
    }
    Ok(())
}

/// `add` in a transaction of its own, to be sent now.
pub fn send(s: &AppState, urls: &[String]) -> Result<()> {
    if targets(s).is_empty() || urls.is_empty() {
        return Ok(());
    }
    let mut c = s.db.conn();
    let tx = c.transaction()?;
    add(s, &tx, urls, Duration::ZERO)?;
    tx.commit()?;
    drop(c);
    s.purge_wake.notify_one();
    Ok(())
}

/// For the operator's `/healthz`.
pub fn status(s: &AppState) -> Result<Value> {
    let (depth, tried, oldest): (u64, u64, Option<u64>) = s
        .db
        .conn()
        .prepare_cached("SELECT count(*), coalesce(sum(attempts > 0), 0), min(created) FROM purge_queue")?
        .query_row([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    Ok(json!({ "depth": depth, "failed_before": tried, "oldest_secs": oldest.map(|a| now().saturating_sub(a)) }))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as i64
}

/// Why a request failed.
enum Failed {
    /// The receiver is away, busy or refuses the credentials: every other
    /// request would fail too.
    Receiver(String),
    /// It answered and does not like this request.
    Request(String),
}

async fn post(s: &AppState, t: Target, urls: &[&str]) -> Result<(), Failed> {
    let rq = match t {
        Target::Hook => s.http.post(s.cfg.purge_hook.as_deref().unwrap_or_default()).json(&json!({ "urls": urls })),
        Target::Cloudflare => s
            .http
            .post(format!(
                "{}/client/v4/zones/{}/purge_cache",
                s.cfg.cf_api.trim_end_matches('/'),
                s.cfg.cf_zone.as_deref().unwrap_or_default()
            ))
            .bearer_auth(s.cfg.cf_token.as_deref().unwrap_or_default())
            .json(&json!({ "files": urls })),
    };
    // Without the address: a hook's may hold a secret.
    let r = rq.send().await.map_err(|e| Failed::Receiver(e.without_url().to_string()))?;
    let st = r.status();
    match st.as_u16() {
        200..=299 => Ok(()),
        400 | 404..=407 | 409..=428 => Err(Failed::Request(st.to_string())),
        _ => Err(Failed::Receiver(st.to_string())),
    }
}

/// Send up to one batch of what is due for `t` with an ID over `after`.
/// `Ok(false)` when nothing is due, an error when the receiver is away.
async fn step(s: &AppState, t: Target, after: i64) -> Result<bool> {
    let due: Vec<(i64, String)> = {
        let c = s.db.conn();
        let mut st = c.prepare_cached("SELECT id, url FROM purge_queue WHERE target = ?1 AND next <= ?2 AND id > ?3 ORDER BY id LIMIT ?4")?;
        st.query_map(params![t.name(), now_ms(), after, t.batch() as i64], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
    };
    if due.is_empty() {
        return Ok(false);
    }
    // One URL it does not like must not hold up the others: a refused
    // request is sent again in halves.
    let mut parts = vec![&due[..]];
    while let Some(part) = parts.pop() {
        let urls: Vec<&str> = part.iter().map(|r| r.1.as_str()).collect();
        let r = post(s, t, &urls).await;
        let mut c = s.db.conn();
        let tx = c.transaction()?;
        let each = |sql: &str| -> rusqlite::Result<()> {
            let mut st = tx.prepare_cached(sql)?;
            part.iter().try_for_each(|(id, _)| st.execute([id]).map(|_| ()))
        };
        match &r {
            Ok(()) => each("DELETE FROM purge_queue WHERE id = ?1")?,
            Err(Failed::Receiver(_)) => each("UPDATE purge_queue SET attempts = attempts + 1 WHERE id = ?1")?,
            Err(Failed::Request(why)) if part.len() == 1 => {
                tracing::warn!("purge: {} refused one URL ({why}), will retry within the hour", t.name());
                tx.execute(
                    "UPDATE purge_queue SET attempts = attempts + 1, next = ?2 + min(3600000, 1000 << min(attempts, 20)) WHERE id = ?1",
                    params![part[0].0, now_ms()],
                )?;
            }
            Err(Failed::Request(_)) => {
                let (a, b) = part.split_at(part.len() / 2);
                parts.extend([b, a]);
            }
        }
        tx.commit()?;
        if let Err(Failed::Receiver(why)) = r {
            bail!("{} failed for {} URL(s): {why}", t.name(), part.len());
        }
    }
    Ok(true)
}

/// Work on the queue for as long as the server runs.
pub fn spawn(s: &AppState) {
    let on = targets(s);
    // What was queued for a receiver that is no longer configured.
    for t in [Target::Hook, Target::Cloudflare].iter().filter(|t| !on.contains(t)) {
        match s.db.conn().execute("DELETE FROM purge_queue WHERE target = ?1", [t.name()]) {
            Ok(n) if n > 0 => tracing::warn!("purge: dropped {n} queued URL(s): {} is no longer configured", t.name()),
            Ok(_) => {}
            Err(e) => tracing::error!("purge: {e}"),
        }
    }
    for t in on {
        let s = s.clone();
        tokio::spawn(async move {
            let mut pause = Duration::from_secs(1);
            loop {
                match step(&s, t, 0).await {
                    Ok(true) => pause = Duration::from_secs(1),
                    Ok(false) => {
                        let _ = tokio::time::timeout(TICK, s.purge_wake.notified()).await;
                    }
                    Err(e) => {
                        tracing::warn!("purge: {e:#}; the URLs stay queued, next try in {} s", pause.as_secs());
                        tokio::time::sleep(pause).await;
                        pause = (pause * 2).min(LONGEST);
                    }
                }
            }
        });
    }
}

/// For commands, which end before a background task would run: queue `urls`
/// and send them here. Returns how many are left for the server to retry.
pub async fn send_here(s: &AppState, urls: &[String]) -> Result<u64> {
    let last = |s: &AppState| s.db.conn().query_row("SELECT coalesce(max(seq), 0) FROM sqlite_sequence WHERE name = 'purge_queue'", [], |r| r.get::<_, i64>(0));
    let before = last(s)?;
    send(s, urls)?;
    for t in targets(s) {
        loop {
            match step(s, t, before).await {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => {
                    tracing::warn!("purge: {e:#}; the URLs stay queued for the server");
                    break;
                }
            }
        }
    }
    Ok(s.db.conn().query_row("SELECT count(*) FROM purge_queue WHERE id > ?1", [before], |r| r.get(0))?)
}
