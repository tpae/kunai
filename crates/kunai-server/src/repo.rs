//! Repositories on the server: staged uploads, the `have` question, the
//! check of a tree version at publish, plans and accounts (D78 to D86).
//!
//! A repository version is uploaded in two steps. Its blocks are staged
//! in batches (`POST /api/v1/stage`), each batch signed by the pin key,
//! and the publish that follows names only the root tree. The publish
//! walks from the root and stops at every block the pin already holds and
//! has checked, so its cost follows the change, not the repository.

use crate::api::{client_ip, disk_status, limit_ip, limit_pin, now};
use crate::db::{self, Stats};
use crate::error::{ApiError, ApiResult};
use crate::plans::{Plan, human, limits_json};
use crate::policy;
use crate::state::AppState;
use axum::Extension;
use axum::Json;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use futures::{StreamExt, TryStreamExt};
use kunai_core::MAX_BLOCK;
use kunai_core::SEAL_OVERHEAD;
use kunai_core::cids::{self, Cid};
use kunai_core::pinid::PinId;
use kunai_core::records::{Claim, Command, Signed, from_cbor_strict};
use kunai_core::tree::{self, ChunkList, FANOUT, PieceList, decode_block};
use kunai_core::wire::{COMMAND_HEADER, ClaimBody, CommandBody, HaveBody, MAX_CAR_BLOCKS, MAX_CAR_BYTES, StageBody, UPLOAD_HEADER, batch_target};
use rusqlite::params;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;

mod plan;
mod stage;
mod walk;

pub use plan::*;
pub use stage::*;
pub use walk::*;

// ------------------------------------------------------------ signed asks

/// A signed command for this instance, within five minutes of now, with
/// the given op. Returns the signer.
pub fn signed_command(s: &AppState, bytes: &[u8], op: &str) -> ApiResult<(PinId, Command)> {
    let cmd: Command = from_cbor_strict(bytes)?;
    let signer = cmd.verify_sig()?;
    if cmd.op != op {
        return Err(ApiError::bad(format!("expected a {op} command")));
    }
    check_origin(s, &cmd.origin, op)?;
    if now().abs_diff(cmd.ts) > 300 {
        return Err(ApiError::bad("the command's timestamp must be within five minutes of the server's clock"));
    }
    Ok((signer, cmd))
}

pub fn check_origin(s: &AppState, origin: &str, what: &str) -> ApiResult<()> {
    let here = kunai_core::util::origin(&s.cfg.public_url).map_err(ApiError::internal)?;
    if kunai_core::util::origin(origin).ok().as_deref() != Some(origin) || origin != here {
        return Err(ApiError::bad(format!("this {what} was signed for {origin:?}, not for this instance ({here}). Sign it for this instance's URL")));
    }
    Ok(())
}

fn ip_of(s: &AppState, headers: &HeaderMap, addr: Option<Extension<ConnectInfo<SocketAddr>>>) -> String {
    client_ip(s, headers, addr.map(|a| (a.0).0))
}

/// A pin that may take uploads: not removed, not denied, and, if new,
/// arriving while the disk has room.
fn check_writable(s: &AppState, pin: &str) -> ApiResult<()> {
    if s.db.denied(&[pin])? {
        return Err(ApiError::denied());
    }
    policy::may_publish(s, pin)?;
    match s.db.pin(pin)? {
        Some(r) if r.removed => Err(ApiError::removed("pin", r.by_instance)),
        Some(_) => Ok(()),
        None => match disk_status(s) {
            (Some(_), false) => Err(ApiError::new(
                StatusCode::INSUFFICIENT_STORAGE,
                "instance_full",
                format!("this instance is not accepting new pins: its disk is over {}% full", s.cfg.disk_high_water_pct),
            )),
            _ => Ok(()),
        },
    }
}

// ----------------------------------------------------------------- claims

/// `POST /api/v1/claim`: link a pin to an account, or unlink it. Signed by
/// both keys for this instance. Linking is opt-in: no pin is linked
/// unless its author sends a claim (D85).
pub async fn claim(State(s): State<AppState>, headers: HeaderMap, addr: Option<Extension<ConnectInfo<SocketAddr>>>, body: Bytes) -> ApiResult<Response> {
    let ip = ip_of(&s, &headers, addr);
    limit_ip(&s, &ip)?;
    let b = ClaimBody::decode(&body)?;
    let c: Claim = from_cbor_strict(&b.claim)?;
    let (pin, account) = c.verify()?;
    check_origin(&s, &c.origin, "claim")?;
    if now().abs_diff(c.ts) > 300 {
        return Err(ApiError::bad("the claim's timestamp must be within five minutes of the server's clock"));
    }
    limit_pin(&s, &pin)?;
    let (pin_s, acct) = (pin.to_string(), account.to_string());
    // A pin may be its own account: that is how clients keep the account pin
    // without telling anyone whose it is (D247).
    // The pin's lock keeps its usage still; the account's keeps two claims
    // into one account from both fitting against the same total.
    let _g = s.locks.lock_all([format!("pin:{pin_s}"), format!("account:{acct}")]).await;
    let current = s.db.claim_of(&pin_s)?;
    // One that was accepted before is only answered again as long as nothing
    // came after it: sent again later, it would undo that (D242).
    let changes = (c.op == "claim") != (current.as_deref() == Some(acct.as_str()));
    let id = cids::cbor_cid(&b.claim).to_string();
    if changes && s.db.read().prepare_cached("SELECT 1 FROM claims_seen WHERE id = ?1")?.exists([&id])? {
        return Err(ApiError::conflict("this claim was used before, and the pin was changed since; sign a new one", json!(null)));
    }
    let linked = if c.op == "claim" {
        if let Some(r) = s.db.pin(&pin_s)?.filter(|r| r.removed) {
            return Err(ApiError::removed("pin", r.by_instance));
        }
        policy::blocked(&s, &pin_s, Some(&acct))?;
        if current.as_deref() != Some(acct.as_str()) {
            if policy::take_account(&s, &ip, &acct)? {
                // An account costs nothing to make: without this it would be the way around.
                crate::work::ask(&s, &headers, &pin_s)?;
            }
            let (name, plan) = plan_of_account(&s, Some(&acct))?;
            check_move(
                &s,
                &pin_s,
                &name,
                &plan,
                Some(&acct),
                &format!("Linking this pin to account {acct} would put it on the {name} plan"),
                "Unpin versions until it fits, or ask the operator for a larger plan for that account.",
            )?;
        }
        s.db.conn()
            .execute(
                "INSERT INTO claims (pin, account, created) VALUES (?1, ?2, ?3) ON CONFLICT(pin) DO UPDATE SET account = ?2, created = ?3",
                params![pin_s, acct, now()],
            )
            .map_err(ApiError::internal)?;
        true
    } else {
        if current.as_deref() == Some(acct.as_str()) {
            let (name, plan) = plan_of_account(&s, None)?;
            check_move(
                &s,
                &pin_s,
                &name,
                &plan,
                None,
                &format!("Unlinking would put this pin on the {name} plan, the default for unlinked pins"),
                "Unpin versions until it fits, or keep it linked.",
            )?;
        }
        s.db.conn().execute("DELETE FROM claims WHERE pin = ?1 AND account = ?2", params![pin_s, acct]).map_err(ApiError::internal)?;
        false
    };
    {
        let c = s.db.conn();
        c.execute("INSERT OR IGNORE INTO claims_seen (id, at) VALUES (?1, ?2)", params![id, now()])?;
        // After that, its own time refuses it.
        c.execute("DELETE FROM claims_seen WHERE at < ?1", [now().saturating_sub(3600)])?;
    }
    let (plan, _) = plan_of_account(&s, linked.then_some(acct.as_str()))?;
    Ok(Json(json!({ "pin": pin_s, "account": acct, "linked": linked, "plan": plan })).into_response())
}

// ------------------------------------------------------------------ usage

/// What a pin or account stores, against its plan.
pub fn usage_json(s: &AppState, id: &str) -> ApiResult<Value> {
    let pin = s.db.pin(id)?;
    let (staged_blocks, staged_bytes) = s.db.staged_usage(id)?;
    let as_account = {
        let c = s.db.read();
        c.prepare_cached("SELECT 1 FROM claims WHERE account = ?1").and_then(|mut st| st.exists([id])).map_err(ApiError::internal)?
            || c.prepare_cached("SELECT 1 FROM accounts WHERE id = ?1").and_then(|mut st| st.exists([id])).map_err(ApiError::internal)?
    };
    if pin.is_none() && staged_blocks == 0 && as_account {
        let (name, plan) = plan_of_account(s, Some(id))?;
        let (pins, bytes) = s.db.account_usage(id)?;
        let mut over = vec![];
        if plan.live_bytes_per_account.is_some_and(|m| bytes > m) {
            over.push("live_bytes_per_account");
        }
        return Ok(json!({
            "id": id, "kind": "account", "plan": name, "limits": limits_json(&plan),
            "usage": { "pins": pins, "bytes": bytes },
            "over": over, "read_only": !over.is_empty(),
        }));
    }
    let p = plan_of(s, id)?;
    let (blocks, bytes) = s.db.usage(id)?;
    // What an unpin removed is not counted here, but takes a place until it is pruned.
    let versions = s.db.read().query_row("SELECT count(*) FROM versions WHERE pin = ?1 AND removed = 0", [id], |r| r.get::<_, u64>(0))?;
    let mut over = vec![];
    if p.plan.live_bytes_per_pin.is_some_and(|m| bytes > m) {
        over.push("live_bytes_per_pin");
    }
    let account = match &p.account {
        Some(a) => {
            let (pins, abytes) = s.db.account_usage(a)?;
            if p.plan.live_bytes_per_account.is_some_and(|m| abytes > m) {
                over.push("live_bytes_per_account");
            }
            json!({ "id": a, "pins": pins, "bytes": abytes })
        }
        None => Value::Null,
    };
    Ok(json!({
        "id": id, "kind": "pin", "plan": p.name, "limits": limits_json(&p.plan),
        "usage": { "blocks": blocks, "bytes": bytes, "versions": versions, "names": s.db.counts(id)?.1, "staged_blocks": staged_blocks, "staged_bytes": staged_bytes },
        "account": account,
        "unclaimed": policy::notice(s, id)?,
        // What bulk requests this instance takes, for clients to choose by.
        "transfer": { "stage_car_blocks": MAX_CAR_BLOCKS, "stage_car_bytes": MAX_CAR_BYTES, "batch_versions": s.cfg.max_batch_versions },
        "removed": pin.is_some_and(|r| r.removed),
        "over": over, "read_only": !over.is_empty(),
    }))
}

/// `POST /api/v1/usage`: plan, limits and usage, for a pin (signed by its
/// key) or an account (signed by the account key).
pub async fn usage(State(s): State<AppState>, headers: HeaderMap, addr: Option<Extension<ConnectInfo<SocketAddr>>>, body: Bytes) -> ApiResult<Response> {
    let ip = ip_of(&s, &headers, addr);
    limit_ip(&s, &ip)?;
    let b = CommandBody::decode(&body)?;
    let (who, cmd) = signed_command(&s, &b.command, "usage")?;
    if cmd.target.is_some() {
        return Err(ApiError::bad("a usage command has no target"));
    }
    limit_pin(&s, &who)?;
    let mut res = Json(usage_json(&s, &who.to_string())?).into_response();
    res.headers_mut().insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
    Ok(res)
}
