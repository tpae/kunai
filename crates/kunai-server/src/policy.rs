//! Who may publish, and what the instance allows pins that are linked to no
//! account (D247). The numbers are in the plans file. The counts per address
//! are in memory: an address is never written down, and a restart forgets
//! them.

use crate::api::now;
use crate::error::{ApiError, ApiResult};
use crate::plans::{Accounts, human};
use crate::removal::{self, By};
use crate::state::AppState;
use axum::http::StatusCode;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::time::Duration;

const DAY: u64 = 86_400;

/// Why a key is blocked, if it or the account of its pin is.
pub fn blocked(s: &AppState, pin: &str, account: Option<&str>) -> ApiResult<()> {
    let c = s.db.read();
    let mut q = c.prepare_cached("SELECT 1 FROM blocked WHERE id = ?1")?;
    if q.exists([pin])? || account.map(|a| q.exists([a])).transpose()?.unwrap_or(false) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "blocked",
            "this key may not publish on this instance. What it has published can still be read and unpinned",
        ));
    }
    Ok(())
}

/// Whether this pin may take an upload or a version now: its key and account
/// are not blocked, and it has an account where the instance asks for one.
pub fn may_publish(s: &AppState, pin: &str) -> ApiResult<()> {
    if s.canary.is(pin) {
        return Ok(());
    }
    let account = s.db.claim_of(pin)?;
    blocked(s, pin, account.as_deref())?;
    let need = |m: &str| Err(ApiError::new(StatusCode::FORBIDDEN, "account_required", m));
    match (s.plans.accounts, account) {
        (Accounts::Optional, _) | (Accounts::Required, Some(_)) => Ok(()),
        (_, None) => need(
            "this instance takes only pins that are linked to an account. Link it first: kunai publish --account for a new pin, kunai claim <link> for one that exists",
        ),
        (Accounts::Listed, Some(a)) => match s.db.account_plan(&a)? {
            Some(_) => Ok(()),
            None => need("this instance takes only pins of accounts that its operator has added. `kunai account` shows the ID to give them"),
        },
    }
}

fn too_many(what: String, wait: Duration) -> ApiError {
    let mut e = ApiError::too_many("unclaimed_limit", format!("{what}. Pins linked to an account do not count: kunai publish --account"), wait);
    e.extra = Some(json!({ "limit": "unclaimed" }));
    e
}

/// Room for `bytes` more of pins without an account, the address's and the
/// instance's. Nothing is taken. `coming` are bytes that count against the total already
/// or will not be charged to the address.
fn room(s: &AppState, ip: &str, bytes: u64, coming: u64) -> ApiResult<()> {
    let u = &s.plans.unclaimed;
    if let Some(max) = u.total_bytes {
        let used: i64 = s.db.read().prepare_cached("SELECT bytes FROM unclaimed")?.query_row([], |r| r.get(0))?;
        if (used.max(0) as u64).saturating_add(bytes).saturating_add(coming) > max {
            return Err(ApiError::new(
                StatusCode::INSUFFICIENT_STORAGE,
                "unclaimed_full",
                "this instance has no room left for pins without an account. Link this one to yours: kunai publish --account for a new pin, kunai claim <link> for one that exists",
            ));
        }
    }
    if let (Some(b), Some(max)) = (&s.limits.unclaimed_bytes, u.bytes_per_address_per_day) {
        if bytes > max {
            return Err(crate::repo::over(
                "bytes_per_address_per_day",
                "unclaimed",
                format!("{} is more than one address may upload in a day for pins without an account ({})", human(bytes), human(max)),
                max,
                bytes,
            ));
        }
        b.peek_n(ip, bytes as f64).map_err(|w| too_many(format!("this address may upload {} a day for pins without an account", human(max)), w))?;
    }
    Ok(())
}

/// Whether an upload of `bytes` fits, before it is read.
pub fn check_upload(s: &AppState, ip: &str, pin: &str, bytes: u64) -> ApiResult<()> {
    if s.db.claim_of(pin)?.is_some() { Ok(()) } else { room(s, ip, bytes, 0) }
}

/// Charge an upload for a pin without an account.
pub fn take_upload(s: &AppState, ip: &str, pin: &str, bytes: u64) -> ApiResult<()> {
    if s.db.claim_of(pin)?.is_some() {
        return Ok(());
    }
    room(s, ip, bytes, 0)?;
    if let Some(b) = &s.limits.unclaimed_bytes {
        b.take_n(ip, bytes as f64).map_err(|w| too_many("this address uploaded too much today for pins without an account".into(), w))?;
    }
    Ok(())
}

/// Before a version is stored: charge the address for a new pin, and for
/// the bytes that came with the request. `staged` bytes were charged as they came.
pub fn take_publish(s: &AppState, ip: &str, pin: &str, new: bool, sent: u64, staged: u64) -> ApiResult<()> {
    if s.canary.is(pin) || s.db.claim_of(pin)?.is_some() {
        return Ok(());
    }
    room(s, ip, sent, staged)?;
    if new && let (Some(b), Some(max)) = (&s.limits.unclaimed_pins, s.plans.unclaimed.pins_per_address_per_day) {
        b.take(ip).map_err(|w| too_many(format!("this address may publish {max} new pins a day without an account"), w))?;
    }
    if let Some(b) = &s.limits.unclaimed_bytes {
        b.take_n(ip, sent as f64).map_err(|w| too_many("this address uploaded too much today for pins without an account".into(), w))?;
    }
    Ok(())
}

/// An account nobody has linked a pin to: one address may start only so many.
/// Whether it is one.
pub fn take_account(s: &AppState, ip: &str, account: &str) -> ApiResult<bool> {
    let known = {
        let c = s.db.read();
        c.prepare_cached("SELECT 1 FROM claims WHERE account = ?1")?.exists([account])?
            || c.prepare_cached("SELECT 1 FROM accounts WHERE id = ?1")?.exists([account])?
    };
    if let (false, Some(b)) = (known, &s.limits.new_accounts) {
        b.take(ip).map_err(|w| ApiError::too_many("new_accounts", "too many new accounts from this address today", w))?;
    }
    Ok(!known)
}

// --------------------------------------------------------------- lifetime

/// From when lifetimes count: an instance that gets this limit gives the
/// pins it has the whole of it.
fn since(s: &AppState) -> ApiResult<u64> {
    Ok(s.db.meta("unclaimed_since")?.and_then(|v| v.parse().ok()).unwrap_or(0))
}

/// When this pin will be removed if nobody opens it through a share link and
/// it is not linked to an account; `None` if it will not be.
pub fn ends(s: &AppState, pin: &str) -> ApiResult<Option<u64>> {
    let Some(days) = s.plans.unclaimed.unopened_days else { return Ok(None) };
    let updated: Option<u64> = s
        .db
        .read()
        .prepare_cached("SELECT updated FROM pins WHERE id = ?1 AND removed = 0 AND opened IS NULL AND NOT EXISTS (SELECT 1 FROM claims WHERE pin = pins.id)")?
        .query_row([pin], |r| r.get(0))
        .optional()?;
    if s.official.of(pin).is_some() {
        return Ok(None);
    }
    updated.map(|u| Ok::<_, ApiError>(u.max(since(s)?).saturating_add(days.saturating_mul(DAY)))).transpose()
}

/// What the owner is told, with a publish and with the pin's usage.
pub fn notice(s: &AppState, pin: &str) -> ApiResult<Value> {
    Ok(match ends(s, pin)? {
        Some(t) => json!({ "removed_after": t, "days": s.plans.unclaimed.unopened_days }),
        None => Value::Null,
    })
}

/// Remove the pins whose time is up. Returns how many.
pub async fn sweep(s: &AppState) -> anyhow::Result<usize> {
    let Some(days) = s.plans.unclaimed.unopened_days else { return Ok(0) };
    let before = now().saturating_sub(days.saturating_mul(DAY));
    if since(s).map_err(|e| anyhow::anyhow!(e.message))? > before {
        return Ok(0);
    }
    let mut n = 0;
    let mut after = (0u64, String::new());
    loop {
        let some: Vec<(String, u64)> = {
            let c = s.db.read();
            let mut st = c.prepare_cached(
                "SELECT id, updated FROM pins WHERE removed = 0 AND opened IS NULL AND updated <= ?1 AND (updated, id) > (?2, ?3)
                 AND NOT EXISTS (SELECT 1 FROM claims WHERE pin = pins.id) ORDER BY updated, id LIMIT 200",
            )?;
            st.query_map(params![before, after.0, after.1], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
        };
        let Some(last) = some.last() else { return Ok(n) };
        after = (last.1, last.0.clone());
        let mut purge = vec![];
        for (id, _) in some {
            let _g = s.locks.lock(format!("pin:{id}")).await;
            // Looked at again under its lock: a version, a claim or a visitor
            // may have come.
            if ends(s, &id).map_err(|e| anyhow::anyhow!(e.message))?.is_none_or(|t| t > now()) {
                continue;
            }
            if let Some(row) = s.db.pin(&id)?
                && let Some(urls) = removal::pin(s, &row, By::Lifetime, &format!("not opened through a link in {days} days, and in no account")).await?
            {
                purge.extend(urls);
                n += 1;
            }
        }
        removal::finish(s, None, &purge).await?;
    }
}

/// Sweep in the background, every ten minutes.
pub fn spawn(s: &AppState) {
    let s = s.clone();
    tokio::spawn(async move {
        loop {
            match sweep(&s).await {
                Ok(0) => {}
                Ok(n) => tracing::info!("removed {n} pin(s) that nobody opened and that were in no account"),
                Err(e) => tracing::warn!("removing pins whose time is up: {e}"),
            }
            tokio::time::sleep(Duration::from_secs(600)).await;
        }
    });
}
