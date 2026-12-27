//! The grants behind share links: made, listed and revoked by requests the
//! pin key signs, found by the lookup ID that a link's token gives.
//!
//! A row holds the signed record as it came. The key inside is wrapped for
//! whoever has the token, and neither the token nor an unwrapped key is ever
//! written here. An ended or revoked grant is deleted, not marked, and its
//! bytes are erased from the index before the request that did it answers.

use crate::api::{client_ip, limit_ip, limit_pin, now};
use crate::error::{ApiError, ApiResult};
use crate::repo::{check_origin, plan_of, signed_command};
use crate::state::AppState;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use kunai_core::cids;
use kunai_core::grant::Grant;
use kunai_core::records::Signed;
use kunai_core::util::b64url;
use kunai_core::wire::{CommandBody, GrantBody};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::json;
use std::net::SocketAddr;

/// The one answer of every link that does not work, whatever the reason.
pub const DEAD: &str = "this link does not work: it may have expired or been turned off";

/// How far a signed time may be from the server's clock, in seconds.
const SKEW: u64 = 300;

pub fn dead() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "link", DEAD)
}

/// A place where tests kill the server: `KUNAI_TEST_KILL_AT` names it. Not
/// in release builds.
pub(crate) fn step(_name: &str) {
    #[cfg(debug_assertions)]
    if std::env::var("KUNAI_TEST_KILL_AT").is_ok_and(|v| v == _name) {
        // SAFETY: ends this process at once, as a power cut would.
        unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
        std::thread::sleep(std::time::Duration::from_secs(60));
    }
}

type Addr = Option<Extension<ConnectInfo<SocketAddr>>>;

fn no_store(v: impl IntoResponse) -> Response {
    let mut r = v.into_response();
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

// ---------------------------------------------------------------- deleting

/// Delete the grants `which` selects. A deleted grant whose creating request
/// could still be accepted is remembered by its lookup ID for as long, so
/// that a copy of that request does not bring it back.
fn delete(c: &Connection, which: &str, p: &[&dyn rusqlite::ToSql]) -> rusqlite::Result<usize> {
    let t = now();
    c.execute("DELETE FROM grants_gone WHERE until < ?1", [t])?;
    c.execute(
        &format!("INSERT OR REPLACE INTO grants_gone (lookup, until) SELECT lookup, created + {SKEW} FROM grants WHERE created + {SKEW} >= {t} AND {which}"),
        p,
    )?;
    c.execute(&format!("DELETE FROM grants WHERE {which}"), p)
}

/// Delete all grants of a pin, in the transaction that removes the pin.
pub fn delete_of_pin(c: &Connection, pin: &str) -> rusqlite::Result<usize> {
    delete(c, "pin = ?1", &[&pin])
}

/// Delete the grants that name a version, in the transaction that removes it.
pub fn delete_of_version(c: &Connection, cid: &str) -> rusqlite::Result<usize> {
    delete(c, "version = ?1", &[&cid])
}

/// The log could not be emptied when it was last tried.
static LEFT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Take deleted rows out of the write-ahead log too. `secure_delete` has
/// overwritten them in the pages; this writes those pages to the database
/// and empties the log, which still held the old ones.
///
/// That needs a moment in which nobody reads. A reader of ours is done in a
/// moment; a replica of the index (Litestream) never is, and the one
/// connection that writes must not stand still for it at every unpin. So it
/// waits a little, and not at all if the last time was in vain. `sweep` tries
/// again.
///
/// Whoever calls it has let go of the connection; many who come at once
/// share one (D321).
pub fn erase(db: &crate::db::Db) {
    db.emptied(erase_now);
}

fn erase_now(c: &Connection) {
    use std::sync::atomic::Ordering::Relaxed;
    let before = LEFT.load(Relaxed);
    let _ = c.busy_timeout(std::time::Duration::from_millis(if before { 0 } else { 250 }));
    let r = c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get::<_, i64>(0));
    let _ = c.busy_timeout(crate::db::BUSY);
    match r {
        Ok(0) => LEFT.store(false, Relaxed),
        Ok(_) => {
            LEFT.store(true, Relaxed);
            if !before {
                tracing::warn!("something reads the index all the time (a replica does): what is deleted stays in its log until that starts over");
            }
        }
        Err(e) => tracing::warn!("emptying the index's log: {e}"),
    }
}

/// Delete every ended grant.
pub fn sweep(s: &AppState) -> anyhow::Result<usize> {
    let c = s.db.conn();
    if LEFT.load(std::sync::atomic::Ordering::Relaxed) {
        erase_now(&c);
    }
    if !c.prepare_cached("SELECT 1 FROM grants WHERE ends <= ?1 LIMIT 1")?.exists([now()])? {
        return Ok(0);
    }
    let n = delete(&c, "ends <= ?1", &[&now()])?;
    erase_now(&c);
    Ok(n)
}

/// Sweep in the background.
pub fn spawn(s: &AppState) {
    let s = s.clone();
    tokio::spawn(async move {
        loop {
            if let Err(e) = sweep(&s) {
                tracing::warn!("sweeping ended grants: {e}");
            }
            tokio::time::sleep(std::time::Duration::from_secs(s.cfg.grant_sweep_secs.max(1))).await;
        }
    });
}

// ------------------------------------------------------------------ finding

/// Before any link request: its address may still read, and has not used up
/// its failed lookups. While it has, nothing is looked up, so a guess that
/// hits is answered like the others.
pub fn gate(s: &AppState, ip: &str) -> ApiResult<()> {
    let slow = |w| ApiError::too_many("rate_limited", "too many requests to share links, slow down", w);
    s.limits.link.take(ip).map_err(slow)?;
    s.limits.link_miss.peek(ip).map_err(slow)
}

pub fn missed(s: &AppState, ip: &str) {
    let _ = s.limits.link_miss.take(ip);
}

/// The live grant with this lookup ID. Finding it is using it: the first
/// use is on disk when this returns, and with it when the window ends.
pub fn find(s: &AppState, lookup: &[u8; 32]) -> ApiResult<Option<Grant>> {
    let t = now();
    let minute = t - t % 60;
    type Row = (Vec<u8>, Option<u64>, Option<u64>, Option<u64>);
    let look = |c: &Connection| -> rusqlite::Result<Option<Row>> {
        c.prepare_cached("SELECT record, first_used, last_used, ends FROM grants WHERE lookup = ?1")?
            .query_row([&lookup[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .optional()
    };
    let open = |record: &[u8]| Grant::decode(record).map_err(|_| ApiError::internal("a stored grant does not verify"));
    let ended = |ends: Option<u64>| ends.is_some_and(|e| e <= t);
    let Some((record, first, last, ends)) = look(&s.db.read())? else { return Ok(None) };
    step("grant.use.found");
    if !ended(ends) && first.is_some() && last == Some(minute) {
        return Ok(Some(open(&record)?));
    }
    // Something to write. It is looked at again, as only one can write: of
    // two first uses at once, the first starts the window.
    let mut c = s.db.conn();
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let Some((record, first, last, ends)) = look(&tx)? else { return Ok(None) };
    if ended(ends) {
        delete(&tx, "lookup = ?1", &[&&lookup[..]])?;
        tx.commit()?;
        drop(c);
        erase(&s.db);
        return Ok(None);
    }
    let g = open(&record)?;
    if first.is_none() || last != Some(minute) {
        let first = first.unwrap_or(t);
        tx.prepare_cached("UPDATE grants SET first_used = ?2, last_used = ?3, ends = ?4 WHERE lookup = ?1")?.execute(params![
            &lookup[..],
            first,
            minute,
            g.ends(Some(first))
        ])?;
        // Once opened, a pin has no end of its own (`policy`).
        tx.prepare_cached("UPDATE pins SET opened = ?2 WHERE id = ?1 AND opened IS NULL")?.execute(params![g.pin_id()?.to_string(), t])?;
        step("grant.use.written");
    }
    tx.commit()?;
    step("grant.use.committed");
    Ok(Some(g))
}

/// When this link ends (`None` within: never), or `None` if it works no more.
/// Does not count as a use.
pub fn live(s: &AppState, lookup: &[u8; 32]) -> ApiResult<Option<Option<u64>>> {
    let ends = s.db.read().prepare_cached("SELECT ends FROM grants WHERE lookup = ?1")?.query_row([&lookup[..]], |r| r.get::<_, Option<u64>>(0)).optional()?;
    Ok(ends.filter(|e| e.is_none_or(|e| e > now())))
}

/// What a link that is not there is answered with: the instance says so if it
/// removed what the link was for, and nothing otherwise.
pub fn gone(s: &AppState, lookup: &[u8; 32]) -> ApiError {
    match crate::removal::took_link(s, lookup) {
        Ok(true) => ApiError::removed("pin", true),
        _ => dead(),
    }
}

/// Whether a link of this pin would work now. Does not count as a use.
pub fn is_live(s: &AppState, lookup: &[u8; 32], pin: &str) -> bool {
    let c = s.db.read();
    let r = c.prepare_cached("SELECT 1 FROM grants WHERE lookup = ?1 AND pin = ?2 AND (ends IS NULL OR ends > ?3)");
    r.and_then(|mut q| q.exists(params![&lookup[..], pin, now()])).unwrap_or(false)
}

// ---------------------------------------------------------------------- API

/// `POST /api/v1/grants`.
pub async fn create(State(s): State<AppState>, headers: HeaderMap, addr: Addr, body: Bytes) -> ApiResult<Response> {
    limit_ip(&s, &client_ip(&s, &headers, addr.map(|a| (a.0).0)))?;
    let body = GrantBody::decode(&body)?;
    if body.grant.len() > kunai_core::MAX_RECORD {
        return Err(ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large", "the grant is too large"));
    }
    let g = Grant::decode(&body.grant)?;
    check_origin(&s, &g.origin, "share link")?;
    let pin = g.pin_id()?;
    limit_pin(&s, &pin)?;
    let (t, pin) = (now(), pin.to_string());
    if t.abs_diff(g.created) > SKEW {
        return Err(ApiError::bad("the grant's time must be within five minutes of the server's clock"));
    }
    let ends = g.ends(None);
    if ends.is_some_and(|e| !crate::api::fits(e)) {
        return Err(ApiError::bad("the link's end is out of range"));
    }
    if ends.is_some_and(|e| e <= t) {
        return Err(ApiError::bad("this link would have ended already"));
    }
    step("grant.create.received");
    let id = cids::cbor_cid(&body.grant).to_string();
    let answer = |code: StatusCode| no_store((code, Json(json!({ "id": id, "pin": pin, "ends": ends }))));
    let plan = plan_of(&s, &pin)?;
    crate::policy::blocked(&s, &pin, plan.account.as_deref())?;
    let mut c = s.db.conn();
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let there: Option<Vec<u8>> = tx.query_row("SELECT record FROM grants WHERE lookup = ?1", [&g.lookup], |r| r.get(0)).optional()?;
    if let Some(r) = there {
        return if r == body.grant { Ok(answer(StatusCode::OK)) } else { Err(ApiError::conflict("this link exists with other terms", json!(null))) };
    }
    if tx.prepare("SELECT 1 FROM grants_gone WHERE lookup = ?1 AND until >= ?2")?.exists(params![g.lookup, t])? {
        return Err(ApiError::conflict("this link was turned off or has ended; make a new one", json!(null)));
    }
    let denied = |x: &str| tx.prepare_cached("SELECT 1 FROM denylist WHERE target = ?1")?.exists([x]);
    if denied(&pin)? {
        return Err(ApiError::denied());
    }
    match tx.query_row("SELECT removed FROM pins WHERE id = ?1", [&pin], |r| r.get::<_, i64>(0)).optional()? {
        Some(0) => {}
        Some(crate::db::BY_INSTANCE) => return Err(ApiError::removed("pin", true)),
        _ => return Err(ApiError::not_found("pin")),
    }
    let version = g.version.map(|v| v.to_string());
    if let Some(v) = &version {
        if denied(v)? {
            return Err(ApiError::denied());
        }
        if !tx.prepare("SELECT 1 FROM versions WHERE cid = ?1 AND pin = ?2 AND removed = 0")?.exists([v, &pin])? {
            return Err(ApiError::not_found("version"));
        }
    }
    step("grant.create.checked");
    if let Some(max) = plan.plan.grants_per_pin {
        let live: u64 = tx.query_row("SELECT count(*) FROM grants WHERE pin = ?1 AND (ends IS NULL OR ends > ?2)", params![pin, t], |r| r.get(0))?;
        if live >= max {
            return Err(crate::repo::over(
                "grants_per_pin",
                &plan.name,
                format!("this pin has {live} share links; the {} plan allows {max} per pin. Revoke one it no longer needs", plan.name),
                max,
                live + 1,
            ));
        }
    }
    tx.execute(
        "INSERT INTO grants (lookup, id, pin, version, record, created, ends) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![g.lookup, id, pin, version, body.grant, g.created, ends],
    )?;
    step("grant.create.written");
    tx.commit()?;
    step("grant.create.committed");
    Ok(answer(StatusCode::CREATED))
}

/// `POST /api/v1/grants/list`.
pub async fn list(State(s): State<AppState>, headers: HeaderMap, addr: Addr, body: Bytes) -> ApiResult<Response> {
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    s.limits.link.take(&ip).map_err(|w| ApiError::too_many("rate_limited", "too many requests, slow down", w))?;
    let (pin, _) = signed_command(&s, &CommandBody::decode(&body)?.command, "grants")?;
    let pin = pin.to_string();
    let limit = plan_of(&s, &pin)?.plan.grants_per_pin;
    let c = s.db.conn();
    if delete(&c, "pin = ?1 AND ends <= ?2", &[&pin, &now()])? > 0 {
        erase_now(&c);
    }
    let mut st = c.prepare_cached("SELECT id, record, first_used, last_used, ends FROM grants WHERE pin = ?1 ORDER BY created DESC, rowid DESC")?;
    let rows: Vec<_> = st
        .query_map([&pin], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "grant": b64url(&r.get::<_, Vec<u8>>(1)?),
                "first_used": r.get::<_, Option<u64>>(2)?,
                "last_used": r.get::<_, Option<u64>>(3)?,
                "ends": r.get::<_, Option<u64>>(4)?,
            }))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(no_store(Json(json!({ "grants": rows, "limit": limit }))))
}

/// `POST /api/v1/grants/revoke`. The target is the grant's ID.
pub async fn revoke(State(s): State<AppState>, headers: HeaderMap, addr: Addr, body: Bytes) -> ApiResult<Response> {
    limit_ip(&s, &client_ip(&s, &headers, addr.map(|a| (a.0).0)))?;
    let (pin, cmd) = signed_command(&s, &CommandBody::decode(&body)?.command, "unshare")?;
    limit_pin(&s, &pin)?;
    let id = cmd.target.ok_or_else(|| ApiError::bad("an unshare command names a grant"))?.to_string();
    step("grant.revoke.received");
    let mut c = s.db.conn();
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let lookup: Option<Vec<u8>> =
        tx.query_row("SELECT lookup FROM grants WHERE id = ?1 AND pin = ?2", params![id, pin.to_string()], |r| r.get(0)).optional()?;
    delete(&tx, "id = ?1 AND pin = ?2", &[&id, &pin.to_string()])?;
    step("grant.revoke.written");
    tx.commit()?;
    step("grant.revoke.committed");
    drop(c);
    if let Some(l) = lookup.and_then(|l| l.try_into().ok()) {
        s.waits.forget(&l);
    }
    s.waits.wake(&pin.to_string());
    // Also when nothing was deleted: a crash may have come before this.
    erase(&s.db);
    step("grant.revoke.erased");
    Ok(no_store(Json(json!({ "revoked": id }))))
}

/// The live grant that `id` in an address names, for a client at `ip`.
fn asked(s: &AppState, ip: &str, id: &str) -> ApiResult<([u8; 32], Grant)> {
    gate(s, ip)?;
    let asked = kunai_core::util::key_from_b64url(id).ok().filter(|l| b64url(l) == id);
    let g = asked.map(|l| Ok::<_, ApiError>(find(s, &l)?.map(|g| (l, g)))).transpose()?.flatten();
    g.ok_or_else(|| {
        missed(s, ip);
        asked.map_or_else(dead, |l| gone(s, &l))
    })
}

/// `GET /api/v1/grants/<lookup ID>/after/<seq>`: for those clients, waits
/// until the pin's record has a higher number than `seq` and says which. What
/// is new they read and check themselves.
pub async fn after(
    State(s): State<AppState>,
    headers: HeaderMap,
    addr: Addr,
    held: Option<Extension<crate::stats::Held>>,
    Path((id, seq)): Path<(String, String)>,
) -> ApiResult<Response> {
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    let wait = crate::waits::preferred(&s, &headers);
    drop(headers);
    let seq = seq.parse::<u64>().map_err(|_| ApiError::bad("the number of a record is written in decimal"))?;
    let (lookup, g) = asked(&s, &ip, &id)?;
    let pin = g.pin_id()?.to_string();
    drop(g);
    let look = || Ok(s.db.pin(&pin)?.map(|p| p.seq).filter(|n| *n > seq));
    let mut found = look()?;
    if found.is_none() {
        let who = crate::waits::Who { pin: &pin, lookup: &lookup, ip: &ip, held: held.map(|h| h.0).unwrap_or_default() };
        found = crate::waits::hold(&s, who, wait.unwrap_or(std::time::Duration::from_secs(s.cfg.wait_max)), look).await?;
    }
    let mut r = no_store(match found {
        Some(n) => Json(json!({ "seq": n })).into_response(),
        None => StatusCode::NO_CONTENT.into_response(),
    });
    if wait.is_some() {
        r.headers_mut().insert("preference-applied", HeaderValue::from_static("wait"));
    }
    Ok(r)
}

/// `GET /api/v1/grants/<lookup ID>`: for clients that open the link on
/// their own machine and keep its token there.
pub async fn lookup(State(s): State<AppState>, headers: HeaderMap, addr: Addr, Path(id): Path<String>) -> ApiResult<Response> {
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    let (_, g) = asked(&s, &ip, &id)?;
    let mut r = no_store(g.encode());
    r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/cbor"));
    Ok(r)
}

/// `GET /api/v1/grants/<lookup ID>/proof/<version CID>`: the timestamp of a
/// version that the link shows, whatever part of it the link covers. Of any
/// other it says what it says of one that has none.
pub async fn proof(State(s): State<AppState>, headers: HeaderMap, addr: Addr, Path((id, version)): Path<(String, String)>) -> ApiResult<Response> {
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    let (lookup, g) = asked(&s, &ip, &id)?;
    let pin = g.pin_id()?.to_string();
    let v = s.db.version_by_cid(&version)?.filter(|v| v.pin == pin && !v.removed).ok_or_else(crate::stamps::none)?;
    let shows = match (g.version, s.waits.follows(&lookup).flatten()) {
        (Some(only), _) => only.to_string() == version,
        (None, Some(name)) => match s.db.name(&pin, &name)? {
            Some(tip) => s.db.reaches(&pin, tip, v.n)?,
            None => false,
        },
        // Which name it follows is not said in the clear: one of them.
        (None, None) => {
            let tips = crate::db::tips(&s.db.read(), &pin)?;
            let mut found = false;
            for tip in tips.refs.values() {
                found = found || s.db.reaches(&pin, *tip, v.n)?;
            }
            found
        }
    };
    if !shows {
        return Err(crate::stamps::none());
    }
    if s.db.denied(&[&pin, &v.cid, &v.content_cid])? {
        return Err(ApiError::denied());
    }
    crate::stamps::file(&s, &version)
}
