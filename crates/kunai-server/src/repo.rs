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

// ------------------------------------------------------------------ plans

/// The plan that applies to a pin: its account's, if it is linked to one,
/// else the instance default.
pub struct PlanOf {
    pub name: String,
    pub plan: Plan,
    pub account: Option<String>,
}

pub fn plan_of(s: &AppState, pin: &str) -> ApiResult<PlanOf> {
    let account = s.db.claim_of(pin)?;
    let (name, plan) = plan_of_account(s, account.as_deref())?;
    Ok(PlanOf { name, plan, account })
}

pub fn plan_of_account(s: &AppState, account: Option<&str>) -> ApiResult<(String, Plan)> {
    let assigned = match account {
        Some(a) => s.db.account_plan(a)?,
        None => None,
    };
    Ok(s.plans.resolve(assigned.as_deref()))
}

/// What a publish would add, for the plan check.
#[derive(Default, Debug)]
pub struct Adds {
    /// The largest file of the version.
    pub largest: u64,
    pub files: u64,
    /// Bytes of the version as a snapshot.
    pub version_bytes: u64,
    /// Bytes of blocks new to the pin.
    pub live: u64,
}

pub fn over(limit: &str, plan: &str, msg: String, allowed: u64, value: u64) -> ApiError {
    let mut e = ApiError::new(StatusCode::FORBIDDEN, "plan_limit", msg);
    e.extra = Some(json!({ "limit": limit, "plan": plan, "allowed": allowed, "value": value }));
    e
}

/// Refuse more versions or names than the pin's plan allows. A pin over its
/// limit may still move and delete names.
pub fn enforce_counts(s: &AppState, pin: &str, versions: u64, had: u64, names: u64) -> ApiResult<()> {
    let p = plan_of(s, pin)?;
    let n = &p.name;
    if let Some(max) = p.plan.names_per_pin
        && names > max
        && names > had
    {
        return Err(over(
            "names_per_pin",
            n,
            format!("this pin would have {names} branches and tags; the {n} plan allows {max}. Delete some it no longer needs"),
            max,
            names,
        ));
    }
    let all = s.db.version_count(pin)? + versions;
    if let Some(max) = p.plan.versions_per_pin
        && all > max
        && versions > 0
    {
        let msg = format!("this pin would have {all} versions; the {n} plan allows {max}. `kunai prune` removes those that no branch or tag leads to");
        return Err(over("versions_per_pin", n, msg, max, all));
    }
    Ok(())
}

const READ_ONLY: &str = "The pin is read-only for new versions until it is under the limit; reading, unpinning and unsharing still work. \
                         Unpin versions it no longer needs, or ask the operator for a larger plan.";

/// Refuse a publish that would take the pin over a limit of its plan. A
/// pin already over a limit (after a downgrade, say) is read-only: every
/// publish is refused until unpins bring it under (D84).
pub fn enforce(s: &AppState, pin: &str, a: &Adds) -> ApiResult<()> {
    let p = plan_of(s, pin)?;
    let (n, l) = (&p.name, &p.plan);
    if let Some(max) = l.file_size
        && a.largest > max
    {
        return Err(over("file_size", n, format!("a file of {} is over the {n} plan's file size limit of {}", human(a.largest), human(max)), max, a.largest));
    }
    if let Some(max) = l.files_per_version
        && a.files > max
    {
        return Err(over("files_per_version", n, format!("this version has {} files; the {n} plan allows {max} files per version", a.files), max, a.files));
    }
    if let Some(max) = l.bytes_per_version
        && a.version_bytes > max
    {
        return Err(over(
            "bytes_per_version",
            n,
            format!("this version holds {}; the {n} plan allows {} per version", human(a.version_bytes), human(max)),
            max,
            a.version_bytes,
        ));
    }
    let (_, used) = s.db.usage(pin)?;
    if let Some(max) = l.live_bytes_per_pin
        && used + a.live > max
    {
        return Err(over(
            "live_bytes_per_pin",
            n,
            format!("this pin stores {} and this version adds {}; the {n} plan allows {} per pin. {READ_ONLY}", human(used), human(a.live), human(max)),
            max,
            used + a.live,
        ));
    }
    if let (Some(max), Some(acct)) = (l.live_bytes_per_account, &p.account) {
        let (_, used) = s.db.account_usage(acct)?;
        if used + a.live > max {
            return Err(over(
                "live_bytes_per_account",
                n,
                format!(
                    "the pins of this account store {} and this version adds {}; the {n} plan allows {} per account. {READ_ONLY}",
                    human(used),
                    human(a.live),
                    human(max)
                ),
                max,
                used + a.live,
            ));
        }
    }
    Ok(())
}

/// Refuse a change of a pin's plan without a publish (a claim or an
/// unclaim) that would leave the pin, or the account it would join, over
/// a limit of the plan it moves to. `intro` says what the change is and
/// `tail` what to do instead. The pin is measured as it stands: the
/// largest file, files and bytes of its biggest live version, and the
/// bytes it stores; an account's total leaves this pin out, so a claim
/// into the account it is already linked to never counts it twice.
fn check_move(s: &AppState, pin: &str, n: &str, l: &Plan, account: Option<&str>, intro: &str, tail: &str) -> ApiResult<()> {
    let (largest, files, version_bytes) = s.db.version_maxima(pin)?;
    let (_, used) = s.db.usage(pin)?;
    let refuse = |limit: &str, what: String, allowed: u64, value: u64| {
        over(limit, n, format!("{intro}, over that plan's {limit} limit: {what}. {tail}"), allowed, value)
    };
    if let Some(max) = l.file_size.filter(|m| largest > *m) {
        return Err(refuse("file_size", format!("it holds a file of {} and the plan allows {} per file", human(largest), human(max)), max, largest));
    }
    if let Some(max) = l.files_per_version.filter(|m| files > *m) {
        return Err(refuse("files_per_version", format!("a version of it has {files} files and the plan allows {max} per version"), max, files));
    }
    if let Some(max) = l.bytes_per_version.filter(|m| version_bytes > *m) {
        return Err(refuse(
            "bytes_per_version",
            format!("a version of it holds {} and the plan allows {} per version", human(version_bytes), human(max)),
            max,
            version_bytes,
        ));
    }
    if let Some(max) = l.live_bytes_per_pin.filter(|m| used > *m) {
        return Err(refuse("live_bytes_per_pin", format!("it stores {} and the plan allows {} per pin", human(used), human(max)), max, used));
    }
    if let (Some(max), Some(acct)) = (l.live_bytes_per_account, account) {
        let (_, others) = s.db.account_usage_except(acct, pin)?;
        if used > 0 && others + used > max {
            return Err(refuse(
                "live_bytes_per_account",
                format!("the account's other pins store {} and this pin adds {}; the plan allows {} per account", human(others), human(used), human(max)),
                max,
                others + used,
            ));
        }
    }
    Ok(())
}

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

// ------------------------------------------------------------------ stage

/// `POST /api/v1/stage`: store blocks for a pin's next publish. They are
/// kept for `KUNAI_STAGED_TTL_SECS`, and count against the pin's upload
/// budget (from its plan) and the client address's.
pub async fn stage(State(s): State<AppState>, headers: HeaderMap, addr: Option<Extension<ConnectInfo<SocketAddr>>>, body: Bytes) -> ApiResult<Response> {
    let ip = ip_of(&s, &headers, addr);
    limit_ip(&s, &ip)?;
    let b = StageBody::decode(&body)?;
    let (pin, cmd) = signed_command(&s, &b.command, "stage")?;
    if cmd.target != Some(batch_target(&b.cids)) {
        return Err(ApiError::bad("the staging command does not sign these CIDs"));
    }
    for (cid, block) in b.cids.iter().zip(&b.blocks) {
        if block.len() > MAX_BLOCK {
            return Err(ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large", format!("block {cid} is over {MAX_BLOCK} bytes")));
        }
        cids::check(cid, block)?;
    }
    let pin_s = pin.to_string();
    crate::work::check(&s, &headers, &pin_s)?;
    limit_pin(&s, &pin)?;
    check_writable(&s, &pin_s)?;
    let blocks: Vec<(Cid, Bytes)> = b.cids.into_iter().zip(b.blocks).map(|(c, b)| (c, Bytes::from(b.into_vec()))).collect();
    let fresh = fresh_for(&s, &pin_s, blocks.iter().map(|b| &b.0))?;
    let r = store_staged(&s, &ip, &pin_s, &blocks, &fresh).await?;
    Ok(staged_json(&pin_s, r))
}

/// Most blocks beside its versions that a pin may hold.
const MAX_ASIDE: u64 = 4 * kunai_core::names::MAX_PROOFS as u64;

/// `POST /api/v1/aside`: blocks that the pin holds from now on although no
/// version leads to them. Its owner's client keeps the proofs of timestamps
/// so, sealed; the instance is not told what they are, nor of which version.
/// They count like the pin's other blocks and go with the pin.
pub async fn aside(State(s): State<AppState>, headers: HeaderMap, addr: Option<Extension<ConnectInfo<SocketAddr>>>, body: Bytes) -> ApiResult<Response> {
    let ip = ip_of(&s, &headers, addr);
    limit_ip(&s, &ip)?;
    let b = StageBody::decode(&body)?;
    let (pin, cmd) = signed_command(&s, &b.command, "aside")?;
    if cmd.target != Some(batch_target(&b.cids)) {
        return Err(ApiError::bad("the command does not sign these CIDs"));
    }
    for (cid, block) in b.cids.iter().zip(&b.blocks) {
        // One with links would be followed; a proof is one sealed block.
        if cid.codec() != cids::RAW || block.len() > kunai_core::ots::MAX_PROOF * 2 {
            return Err(ApiError::bad("a block beside the versions is raw and small"));
        }
        cids::check(cid, block)?;
    }
    let pin_s = pin.to_string();
    limit_pin(&s, &pin)?;
    check_writable(&s, &pin_s)?;
    if s.db.pin(&pin_s)?.is_none() {
        return Err(ApiError::not_found("pin"));
    }
    let blocks: Vec<(Cid, Bytes)> = b.cids.into_iter().zip(b.blocks).map(|(c, b)| (c, Bytes::from(b.into_vec()))).collect();
    let fresh = fresh_for(&s, &pin_s, blocks.iter().map(|b| &b.0))?;
    store_staged(&s, &ip, &pin_s, &blocks, &fresh).await?;
    let _lock = s.locks.lock(format!("pin:{pin_s}")).await;
    let (id, n) = (pin_s.clone(), blocks.len());
    s.db.write(move |tx: &rusqlite::Transaction| -> ApiResult<()> {
        if !tx.prepare_cached("SELECT 1 FROM pins WHERE id = ?1 AND removed = 0")?.exists([&id])? {
            return Err(ApiError::removed("pin", false));
        }
        let had: u64 = tx.query_row("SELECT count(*) FROM aside WHERE pin = ?1", [&id], |r| r.get(0))?;
        if had + n as u64 > MAX_ASIDE {
            return Err(ApiError::bad(format!("a pin holds at most {MAX_ASIDE} blocks beside its versions")));
        }
        for (cid, b) in &blocks {
            let cid = cid.to_string();
            if tx.prepare_cached("INSERT OR IGNORE INTO aside (pin, cid) VALUES (?1, ?2)")?.execute(params![id, cid])? > 0 {
                db::hold(tx, &id, &cid, Some(b.len() as u64), true, 1)?;
            }
            tx.prepare_cached("DELETE FROM staged WHERE pin = ?1 AND cid = ?2")?.execute(params![id, cid])?;
        }
        Ok(())
    })
    .await?;
    Ok(Json(json!({ "pin": pin_s, "held": n })).into_response())
}

/// What a staging request stored.
#[derive(Clone, Copy, Default)]
struct Stored {
    blocks: usize,
    bytes: u64,
    expires: u64,
}

fn staged_json(pin: &str, r: Stored) -> Response {
    Json(json!({ "pin": pin, "staged": r.blocks, "bytes": r.bytes, "expires": r.expires })).into_response()
}

/// Which of `cids` the pin neither holds nor has staged.
fn fresh_for<'a>(s: &AppState, pin: &str, cids: impl Iterator<Item = &'a Cid>) -> ApiResult<HashSet<Cid>> {
    let c = s.db.read();
    let mut fresh = HashSet::new();
    for cid in cids {
        let k = cid.to_string();
        if !fresh.contains(cid) && db::held_size(&c, pin, &k)?.is_none() && db::staged_size(&c, pin, &k)?.is_none() {
            fresh.insert(*cid);
        }
    }
    Ok(fresh)
}

/// Most blocks a pin may have staged under a plan: room for a version of
/// the plan's size with a directory block for every file, and its chunks.
fn max_staged_blocks(p: &Plan) -> Option<u64> {
    Some(p.files_per_version?.saturating_mul(4).saturating_add(p.bytes_per_version.unwrap_or(1 << 40) / MAX_BLOCK as u64 + 1024))
}

/// Store blocks (checked against their CIDs by the caller) for the pin's
/// next publish, after its plan and the upload budgets. Only those in
/// `fresh` are written; the rest just have their expiry pushed back.
async fn store_staged(s: &AppState, ip: &str, pin: &str, blocks: &[(Cid, Bytes)], fresh: &HashSet<Cid>) -> ApiResult<Stored> {
    let mut once = HashSet::new();
    let new: Vec<(Cid, Bytes)> = blocks.iter().filter(|(c, _)| fresh.contains(c) && once.insert(*c)).cloned().collect();
    let again: Vec<Cid> = blocks.iter().filter(|b| !fresh.contains(&b.0)).map(|b| b.0).collect();
    let bytes: u64 = new.iter().map(|b| b.1.len() as u64).sum();
    let p = plan_of(s, pin)?;
    has_room(s, pin, &p, new.len() as u64, bytes)?;
    if bytes > 0 {
        take_upload(s, ip, pin, &p, bytes)?;
    }
    let (st, pin) = (s.clone(), pin.to_string());
    s.whole(async move { write_staged(&st, &pin, new, again, bytes).await }).await
}

/// Blocks to the store, then their rows: a block without a row would never go.
async fn write_staged(s: &AppState, pin: &str, new: Vec<(Cid, Bytes)>, again: Vec<Cid>, bytes: u64) -> ApiResult<Stored> {
    let keys: Vec<String> = new.iter().map(|b| b.0).chain(again.iter().copied()).map(|c| format!("cid:{c}")).collect();
    let _locks = s.locks.lock_all(keys).await;
    crate::grants::step("stage.received");
    s.store.put_blocks(new.clone()).await?;
    crate::grants::step("stage.stored");
    let expires = now() + s.cfg.staged_ttl_secs;
    let mut c = s.db.conn();
    let tx = c.transaction()?;
    {
        let mut ins =
            tx.prepare_cached("INSERT INTO staged (pin, cid, mh, size, expires) VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(pin, cid) DO UPDATE SET expires = ?5")?;
        for (cid, b) in &new {
            ins.execute(params![pin, cid.to_string(), db::mh_of(cid), b.len() as u64, expires])?;
        }
        let mut up = tx.prepare_cached("UPDATE staged SET expires = ?3 WHERE pin = ?1 AND cid = ?2")?;
        for cid in &again {
            up.execute(params![pin, cid.to_string(), expires])?;
        }
    }
    tx.commit()?;
    crate::grants::step("stage.committed");
    Ok(Stored { blocks: new.len(), bytes, expires })
}

/// Whether the pin's plan has room for this much more waiting for a
/// publish: within one version, and next to all that the pin and its account
/// store. What no publish could keep is not taken in.
fn has_room(s: &AppState, pin: &str, p: &PlanOf, blocks: u64, bytes: u64) -> ApiResult<()> {
    let (had, staged) = s.db.staged_usage(pin)?;
    if let Some(max) = p.plan.bytes_per_version
        && staged + bytes > max
    {
        return Err(over(
            "bytes_per_version",
            &p.name,
            format!(
                "this pin has {} staged and not yet published; the {} plan allows {} per version. Publish, or wait for staged blocks to expire",
                human(staged),
                p.name,
                human(max)
            ),
            max,
            staged + bytes,
        ));
    }
    if let Some(max) = max_staged_blocks(&p.plan) {
        let n = had + blocks;
        if n > max {
            return Err(over(
                "staged_blocks",
                &p.name,
                format!(
                    "this pin has {had} blocks staged and not yet published; the {} plan allows {max}. Publish, or wait for staged blocks to expire",
                    p.name
                ),
                max,
                n,
            ));
        }
    }
    let after = |used: u64, what: &str, limit: &str, max: u64| {
        let n = used + staged + bytes;
        if n <= max {
            return Ok(());
        }
        let msg = format!(
            "{what} {} and {} more would be waiting for a publish; the {} plan allows {} ({limit}). Unpin versions that are no longer needed, or ask the operator for a larger plan",
            human(used),
            human(staged + bytes),
            p.name,
            human(max)
        );
        Err(over(limit, &p.name, msg, max, n))
    };
    if let Some(max) = p.plan.live_bytes_per_pin {
        after(s.db.usage(pin)?.1, "this pin stores", "live_bytes_per_pin", max)?;
    }
    if let (Some(max), Some(acct)) = (p.plan.live_bytes_per_account, &p.account) {
        after(s.db.account_usage(acct)?.1, "the pins of this account store", "live_bytes_per_account", max)?;
    }
    Ok(())
}

/// What the head of an upload says about it, checked before any of its body
/// is read: the length of the body, and in [`UPLOAD_HEADER`] what the version
/// it is for adds up to. A client may leave the second out or lie in it; then
/// the publish refuses the version, and what was staged for it, which is no
/// more than the plan has room for, expires.
fn declared(s: &AppState, ip: &str, pin: &str, headers: &HeaderMap) -> ApiResult<()> {
    let p = plan_of(s, pin)?;
    if let Some(v) = headers.get(UPLOAD_HEADER) {
        let bad = || ApiError::bad(format!("the {UPLOAD_HEADER} header is written `files=<n>; bytes=<n>; largest=<n>`"));
        let mut a = Adds::default();
        for part in v.to_str().map_err(|_| bad())?.split(';') {
            let (k, n) = part.trim().split_once('=').ok_or_else(bad)?;
            let n: u64 = n.parse().map_err(|_| bad())?;
            match k {
                "files" => a.files = n,
                "bytes" => a.version_bytes = n,
                "largest" => a.largest = n,
                _ => return Err(bad()),
            }
        }
        enforce(s, pin, &a)?;
    }
    let length = headers.get("content-length").and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
    let length = length.ok_or_else(|| ApiError::new(StatusCode::LENGTH_REQUIRED, "length_required", "an upload says how long it is (Content-Length)"))?;
    if length > (MAX_CAR_BYTES + MAX_CAR_BLOCKS * 96) as u64 {
        return Err(too_long());
    }
    // Not all of it is blocks: the list in front, and a CID before each.
    let bytes = length.saturating_sub((MAX_CAR_BLOCKS * 96) as u64);
    has_room(s, pin, &p, 0, bytes)?;
    policy::check_upload(s, ip, pin, bytes)?;
    let busy = |w| ApiError::too_many("upload_budget", "too many bytes uploaded from this address recently; slow down", w);
    s.limits.ip_upload.peek_n(ip, bytes as f64).map_err(busy)
}

fn too_long() -> ApiError {
    ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large", format!("a staged stream holds at most {}", human(MAX_CAR_BYTES as u64)))
}

/// Blocks of a stream are stored in groups of at most this many, or this
/// many bytes: each group is one database transaction.
const GROUP_BLOCKS: usize = 512;
const GROUP_BYTES: usize = 16 << 20;

pub const STAGE_CAR: &str = "/api/v1/stage/car";

/// `POST /api/v1/stage/car`: `stage` for many blocks on one stream.
///
/// The signed command comes in a header and covers the list of CIDs in the
/// stream's own header, so it is checked before any block is read. Blocks
/// must come in the listed order; each is checked against its CID as it
/// arrives, and stored under the same plan and budgets as in `stage`,
/// group by group: a stream cut short keeps the groups it finished.
pub async fn stage_car(
    State(s): State<AppState>,
    headers: HeaderMap,
    addr: Option<Extension<ConnectInfo<SocketAddr>>>,
    body: axum::body::Body,
) -> ApiResult<Response> {
    let mut body = Upload {
        body: body.into_data_stream(),
        idle: std::time::Duration::from_secs(s.cfg.stream_idle_secs),
        until: tokio::time::Instant::now() + std::time::Duration::from_secs(s.cfg.stream_timeout_secs),
        wire: 0,
    };
    let r = receive_car(&s, &headers, addr, &mut body).await;
    if r.is_err() {
        // Many clients only read the answer once they have sent the body, so
        // the rest of it is taken, up to the size a stream may have, and
        // dropped. The answer does not wait for that.
        tokio::spawn(async move { while body.wire <= MAX_CAR_BYTES as u64 && matches!(body.next().await, Ok(Some(_))) {} });
    }
    r
}

/// The body of an upload, with its timeouts.
struct Upload {
    body: axum::body::BodyDataStream,
    idle: std::time::Duration,
    until: tokio::time::Instant,
    wire: u64,
}

impl Upload {
    async fn next(&mut self) -> ApiResult<Option<Bytes>> {
        let late = || ApiError::new(StatusCode::REQUEST_TIMEOUT, "timeout", "the upload stood still or took too long; run it again to resume");
        let by = self.until.min(tokio::time::Instant::now() + self.idle);
        match tokio::time::timeout_at(by, self.body.next()).await {
            Err(_) => Err(late()),
            Ok(None) => Ok(None),
            Ok(Some(Err(e))) => Err(ApiError::bad(format!("the upload broke off: {e}"))),
            Ok(Some(Ok(b))) => {
                self.wire += b.len() as u64;
                Ok(Some(b))
            }
        }
    }
}

async fn receive_car(s: &AppState, headers: &HeaderMap, addr: Option<Extension<ConnectInfo<SocketAddr>>>, body: &mut Upload) -> ApiResult<Response> {
    let ip = ip_of(s, headers, addr);
    limit_ip(s, &ip)?;
    // Every block is ciphertext, which does not shrink (D112).
    if let Some(e) = headers.get("content-encoding").filter(|v| *v != "identity") {
        let e = e.to_str().unwrap_or("?");
        return Err(ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "encoding",
            format!("content encoding {e:?} is not supported; send the stream as it is"),
        ));
    }
    let cmd = headers
        .get(COMMAND_HEADER)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| ApiError::bad(format!("a staged stream carries its signed command in the {COMMAND_HEADER} header")))?;
    let (pin, cmd) = signed_command(s, &kunai_core::util::from_b64url(cmd)?, "stage")?;
    let pin_s = pin.to_string();
    crate::work::check(s, headers, &pin_s)?;
    limit_pin(s, &pin)?;
    check_writable(s, &pin_s)?;
    declared(s, &ip, &pin_s, headers)?;
    let _slot = s.streams.open(&ip)?;

    let mut d = kunai_core::car::Decoder::new(MAX_CAR_BLOCKS * 48 + 1024);
    let mut list: Option<Vec<Cid>> = None;
    let mut fresh = HashSet::new();
    let mut at = 0usize;
    let mut total = 0usize;
    let (mut group, mut group_bytes) = (Vec::with_capacity(GROUP_BLOCKS), 0usize);
    // The group's share of the memory all uploads have together.
    let mut held = vec![];
    let mut sum = Stored::default();
    while let Some(piece) = body.next().await? {
        d.feed(&piece);
        total += piece.len();
        if total > MAX_CAR_BYTES + MAX_CAR_BLOCKS * 96 {
            return Err(too_long());
        }
        if list.is_none()
            && let Some(roots) = d.roots()?
        {
            if roots.len() > MAX_CAR_BLOCKS {
                return Err(ApiError::bad(format!("a staged stream holds at most {MAX_CAR_BLOCKS} blocks")));
            }
            if cmd.target != Some(batch_target(roots)) {
                return Err(ApiError::bad("the staging command does not sign the CIDs in the stream's header"));
            }
            let roots = roots.to_vec();
            fresh = fresh_for(s, &pin_s, roots.iter())?;
            list = Some(roots);
        }
        if let Some(list) = &list {
            while let Some((cid, b)) = d.next_block()? {
                if list.get(at) != Some(&cid) {
                    return Err(ApiError::bad(format!("block {cid} is not the next one in the stream's header")));
                }
                at += 1;
                let kib = b.len().div_ceil(1024).max(1) as u32;
                let mut share = s.upload_room.clone().try_acquire_many_owned(kib).ok();
                let full = group.len() + 1 == GROUP_BLOCKS || group_bytes + b.len() >= GROUP_BYTES;
                if let (true, Some(_)) = (full, &share) {
                    group.push((cid, Bytes::from(b)));
                    held.extend(share);
                    store_group(s, &ip, &pin_s, &mut group, &mut fresh, &mut sum).await?;
                    held.clear();
                    group_bytes = 0;
                    continue;
                }
                if share.is_none() {
                    // No memory left: store what there is and give its share
                    // back, so that nobody waits who holds some.
                    store_group(s, &ip, &pin_s, &mut group, &mut fresh, &mut sum).await?;
                    held.clear();
                    group_bytes = 0;
                    share = s.upload_room.clone().acquire_many_owned(kib).await.ok();
                }
                held.extend(share);
                group_bytes += b.len();
                group.push((cid, Bytes::from(b)));
            }
        }
    }
    let whole = d.finish().is_ok() && list.as_ref().is_some_and(|l| l.len() == at);
    store_group(s, &ip, &pin_s, &mut group, &mut fresh, &mut sum).await?;
    if !whole {
        return Err(ApiError::bad("the stream ended before its last block; run the upload again to resume"));
    }
    Ok(staged_json(&pin_s, sum))
}

/// Store what a stream has gathered and empty `group`.
async fn store_group(s: &AppState, ip: &str, pin: &str, group: &mut Vec<(Cid, Bytes)>, fresh: &mut HashSet<Cid>, sum: &mut Stored) -> ApiResult<()> {
    if group.is_empty() {
        return Ok(());
    }
    let r = store_staged(s, ip, pin, group, fresh).await?;
    sum.blocks += r.blocks;
    sum.bytes += r.bytes;
    sum.expires = r.expires;
    // A CID listed twice is stored once.
    for (c, _) in group.drain(..) {
        fresh.remove(&c);
    }
    Ok(())
}

/// Take staged bytes from the client address's budget and the pin's.
fn take_upload(s: &AppState, ip: &str, pin: &str, p: &PlanOf, bytes: u64) -> ApiResult<()> {
    policy::take_upload(s, ip, pin, bytes)?;
    s.limits
        .ip_upload
        .take_n(ip, bytes as f64)
        .map_err(|w| ApiError::too_many("upload_budget", "too many bytes uploaded from this address recently; slow down", w))?;
    if let (Some(burst), Some(rate)) = (p.plan.upload_burst, p.plan.upload_per_hour)
        && let Err((left, wait)) = s.limits.pin_upload.take(pin, bytes as f64, burst as f64, rate as f64)
    {
        let mut e = ApiError::too_many(
            "upload_budget",
            format!(
                "this upload of {} is over the pin's upload budget on the {} plan ({} at once, {} more per hour; {} left now). Try again later",
                human(bytes),
                p.name,
                human(burst),
                human(rate),
                human(left as u64)
            ),
            wait,
        );
        e.extra = Some(json!({ "limit": "upload_burst", "plan": p.name, "allowed": burst, "value": bytes }));
        return Err(e);
    }
    Ok(())
}

/// `POST /api/v1/have`: which of these CIDs does the pin hold (as part of
/// a version) or have staged? Says nothing about other pins.
pub async fn have(State(s): State<AppState>, headers: HeaderMap, addr: Option<Extension<ConnectInfo<SocketAddr>>>, body: Bytes) -> ApiResult<Response> {
    let ip = ip_of(&s, &headers, addr);
    limit_ip(&s, &ip)?;
    let b = HaveBody::decode(&body)?;
    let (pin, cmd) = signed_command(&s, &b.command, "have")?;
    if cmd.target != Some(batch_target(&b.cids)) {
        return Err(ApiError::bad("the have command does not sign these CIDs"));
    }
    limit_pin(&s, &pin)?;
    let pin_s = pin.to_string();
    // Held blocks come with everything below them; staged ones may not
    // (an upload cut short), so the two are told apart.
    let (held, staged) = {
        let c = s.db.read();
        let (mut held, mut staged) = (vec![], vec![]);
        for cid in &b.cids {
            let k = cid.to_string();
            if db::held_size(&c, &pin_s, &k)?.is_some() {
                held.push(k);
            } else if db::staged_size(&c, &pin_s, &k)?.is_some() {
                staged.push(k);
            }
        }
        (held, staged)
    };
    if !(held.is_empty() && staged.is_empty()) {
        s.db.settle(); // what another request stored is on the disk before anybody is told
    }
    Ok(Json(json!({ "pin": pin_s, "held": held, "staged": staged })).into_response())
}

// ------------------------------------------------------------ the tree walk

/// A block new to the pin, to hold at publish.
pub struct NewBlock {
    pub cid: Cid,
    pub size: u64,
    pub links: Vec<Cid>,
}

/// What checking tree versions found, for [`hold_tree`].
pub struct Walk {
    pub new: Vec<NewBlock>,
    /// Stats worked out by this walk, saved at commit.
    pub stats: Vec<(Cid, Stats)>,
}

struct Seen {
    new: bool,
    size: Option<u64>,
}

struct Walker<'a> {
    s: &'a AppState,
    pin: String,
    seen: HashMap<Cid, Seen>,
    /// The links of the tree blocks read, by CID.
    trees: HashMap<Cid, Vec<Cid>>,
    /// Stats worked out here.
    memo: HashMap<Cid, Stats>,
    /// The most links one version may have, and those read of this one.
    most: Option<u64>,
    plan: String,
    links: u64,
    /// Blocks visited.
    done: HashSet<Cid>,
    new: Vec<NewBlock>,
    /// Blocks read ahead of their turn, taken by [`Walker::read`].
    ahead: HashMap<Cid, Vec<u8>>,
}

/// Blocks looked up and read together by the walk, and the bytes of them
/// held at once. Reads are concurrent; checks stay in order.
const AHEAD_BLOCKS: usize = 512;
const AHEAD_BYTES: u64 = 32 << 20;
/// Block-store reads in flight for one publish.
const READS: usize = 32;

fn not_uploaded(cid: &Cid) -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "missing_block",
        format!("block {cid} is not staged for this pin and not part of an earlier version; stage it and publish again"),
    )
}

impl Walker<'_> {
    /// The pin may use the block: it holds it or staged it.
    fn admit(&mut self, cid: &Cid) -> ApiResult<&Seen> {
        if let std::collections::hash_map::Entry::Vacant(at) = self.seen.entry(*cid) {
            let k = cid.to_string();
            let c = self.s.db.read();
            let seen = match db::held_size(&c, &self.pin, &k)? {
                Some(size) => Seen { new: false, size },
                None => match db::staged_size(&c, &self.pin, &k)? {
                    Some(size) => Seen { new: true, size: Some(size) },
                    None => return Err(not_uploaded(cid)),
                },
            };
            at.insert(seen);
        }
        self.seen.get(cid).ok_or_else(|| not_uploaded(cid))
    }

    fn known(&self, cid: &Cid) -> ApiResult<bool> {
        Ok(self.memo.contains_key(cid) || db::stats(&self.s.db.read(), &cid.to_string())?.is_some())
    }

    /// Look up the next queued blocks in one go and read, concurrently, the
    /// ones the walk will open. Only a head start: what is missing or
    /// refused is left for the walk to find in its turn. Returns how many
    /// queued blocks it covered.
    async fn read_ahead(&mut self, queue: &VecDeque<Cid>, done: &HashSet<Cid>) -> ApiResult<usize> {
        self.ahead.clear();
        let mut want = vec![];
        let mut covered = 0;
        {
            let c = self.s.db.read();
            let mut bytes = 0u64;
            for cid in queue.iter().take(AHEAD_BLOCKS) {
                if bytes >= AHEAD_BYTES {
                    break;
                }
                let k = cid.to_string();
                if !self.seen.contains_key(cid) {
                    let seen = match db::held_size(&c, &self.pin, &k)? {
                        Some(size) => Seen { new: false, size },
                        None => match db::staged_size(&c, &self.pin, &k)? {
                            Some(size) => Seen { new: true, size: Some(size) },
                            None => break,
                        },
                    };
                    self.seen.insert(*cid, seen);
                }
                covered += 1;
                let Some(seen) = self.seen.get(cid) else { break };
                if done.contains(cid) {
                    continue;
                }
                if cid.codec() == cids::RAW {
                    continue; // counted by its size, not read
                }
                if seen.new || !(self.memo.contains_key(cid) || db::stats(&c, &k)?.is_some()) {
                    bytes += seen.size.unwrap_or(MAX_BLOCK as u64);
                    want.push(*cid);
                }
            }
        }
        want.sort();
        want.dedup();
        // What a push brought lies together, in the order the walk needs it.
        let store = &self.s.store;
        let got: Vec<(Cid, Option<Bytes>)> = futures::stream::iter(want)
            .map(|cid| async move { anyhow::Ok((cid, store.get_block_near(&cid.to_string()).await?)) })
            .buffer_unordered(READS)
            .try_collect()
            .await?;
        self.ahead.extend(got.into_iter().filter_map(|(c, b)| Some((c, b?.to_vec()))));
        Ok(covered)
    }

    async fn read(&mut self, cid: &Cid) -> ApiResult<Vec<u8>> {
        if let Some(b) = self.ahead.remove(cid) {
            return Ok(b);
        }
        match self.s.store.get_block_near(&cid.to_string()).await? {
            Some(b) => Ok(b.to_vec()),
            None => Err(ApiError::new(StatusCode::BAD_REQUEST, "missing_block", format!("block {cid} is no longer stored; stage it and publish again"))),
        }
    }

    /// A file or symlink block, by its sealed size.
    fn blob(sealed: u64) -> Stats {
        let n = sealed.saturating_sub(SEAL_OVERHEAD as u64);
        Stats { kind: "blob".into(), files: 1, bytes: n, largest: n }
    }

    /// Visit every block the pin does not already hold with known stats,
    /// reading what must be read. Blocks held and checked are not opened.
    async fn collect(&mut self, root: &Cid) -> ApiResult<()> {
        let mut queue: VecDeque<Cid> = VecDeque::from([*root]);
        let mut done = std::mem::take(&mut self.done);
        let mut until_ahead = 0usize;
        self.links = 0;
        while !queue.is_empty() {
            if until_ahead == 0 {
                until_ahead = self.read_ahead(&queue, &done).await?.max(1);
            }
            until_ahead -= 1;
            let Some(cid) = queue.pop_front() else {
                break;
            };
            let is_new = self.admit(&cid)?.new;
            if done.contains(&cid) {
                continue;
            }
            let known = self.known(&cid)?;
            done.insert(cid);
            // A file block is counted by its size alone. A tree block held
            // and checked is not opened again.
            if cid.codec() == cids::RAW {
                let size = match self.seen.get(&cid).and_then(|s| s.size) {
                    Some(z) => z,
                    None => self.read(&cid).await?.len() as u64,
                };
                if size < SEAL_OVERHEAD as u64 {
                    return Err(ApiError::bad(format!("block {cid} is too short to be sealed")));
                }
                if !known {
                    self.memo.insert(cid, Self::blob(size));
                }
                if is_new {
                    self.new.push(NewBlock { cid, size, links: vec![] });
                }
                continue;
            }
            if known && !is_new {
                continue;
            }
            let bytes = self.read(&cid).await?;
            if let Ok(list) = decode_block::<PieceList>(&bytes) {
                self.piece_list(&cid, &list, &mut done).await?;
                if is_new {
                    self.new.push(NewBlock { cid, size: bytes.len() as u64, links: list.pieces });
                }
                continue;
            }
            if let Ok(list) = decode_block::<ChunkList>(&bytes) {
                self.chunk_list(&cid, &list, &mut done).await?;
                if is_new {
                    self.new.push(NewBlock { cid, size: bytes.len() as u64, links: list.chunks });
                }
                continue;
            }
            let block = tree::tree_block(&cid, &bytes).map_err(|e| ApiError::bad(format!("block {cid} is neither a tree block nor a list of pieces: {e}")))?;
            self.count(block.links.len())?;
            queue.extend(block.links.iter().copied());
            if is_new {
                self.new.push(NewBlock { cid, size: bytes.len() as u64, links: block.links.clone() });
            }
            self.trees.insert(cid, block.links);
        }
        self.done = done;
        Ok(())
    }

    /// Links read, against the most a version of the plan can need: a few
    /// blocks can name others millions of times, and each is a step here and
    /// in the index.
    fn count(&mut self, links: usize) -> ApiResult<()> {
        self.links += links as u64;
        match self.most {
            Some(max) if self.links > max => Err(over(
                "links_per_version",
                &self.plan,
                format!("this version has over {max} links between its blocks, more than the {} plan has room for", self.plan),
                max,
                self.links,
            )),
            _ => Ok(()),
        }
    }

    /// Check the lists of a large file as far as can be done without its key:
    /// pieces that could be sealed ones, under lists of the one shape their
    /// number allows (`tree::chunk_span`). How long the file is, and how it was
    /// cut, is sealed; it is counted by what it takes. No piece is read.
    async fn piece_list(&mut self, top: &Cid, list: &PieceList, done: &mut HashSet<Cid>) -> ApiResult<()> {
        let bad = |cid: &Cid, what: &str| ApiError::bad(format!("piece list {cid}: {what}"));
        // One piece is a plain file and has no list.
        if list.pieces.len() < 2 {
            return Err(bad(top, "a file of one piece has no list"));
        }
        self.count(list.pieces.len())?;
        if list.pieces.iter().all(|c| c.codec() == cids::RAW) {
            let st = self.pieces_under(top, list, done).await?;
            self.memo.insert(*top, st);
            return Ok(());
        }
        let mut all = Stats { kind: "chunks".into(), files: 1, bytes: 0, largest: 0 };
        for (i, c) in list.pieces.iter().enumerate() {
            if c.codec() != cids::DAG_CBOR {
                return Err(bad(top, "it links pieces and lists"));
            }
            let new = self.admit(c)?.new;
            let bytes = self.read(c).await?;
            let sub = decode_block::<PieceList>(&bytes).map_err(|_| bad(top, &format!("{c} is not a piece list")))?;
            if sub.pieces.iter().any(|p| p.codec() != cids::RAW) {
                return Err(bad(c, "more than two lists inside each other"));
            }
            if i + 1 < list.pieces.len() && sub.pieces.len() != FANOUT {
                return Err(bad(c, "only the last list of a file may have room"));
            }
            self.count(sub.pieces.len())?;
            let st = self.pieces_under(c, &sub, done).await?;
            all.bytes = all.bytes.saturating_add(st.bytes);
            self.memo.insert(*c, st);
            if new && done.insert(*c) {
                self.new.push(NewBlock { cid: *c, size: bytes.len() as u64, links: sub.pieces });
            }
        }
        all.largest = all.bytes;
        self.memo.insert(*top, all);
        Ok(())
    }

    /// The pieces one list links, and what they add up to.
    async fn pieces_under(&mut self, cid: &Cid, list: &PieceList, done: &mut HashSet<Cid>) -> ApiResult<Stats> {
        if list.pieces.is_empty() || list.pieces.len() > FANOUT {
            return Err(ApiError::bad(format!("piece list {cid}: it has 1 to {FANOUT} pieces")));
        }
        let mut bytes = 0u64;
        for p in &list.pieces {
            let (new, size) = {
                let seen = self.admit(p)?;
                (seen.new, seen.size)
            };
            let size = match size {
                Some(z) => z,
                None => self.read(p).await?.len() as u64,
            };
            if size <= SEAL_OVERHEAD as u64 {
                return Err(ApiError::bad(format!("piece list {cid}: {p} is too short to be a sealed piece")));
            }
            bytes = bytes.saturating_add(size - SEAL_OVERHEAD as u64);
            if new && done.insert(*p) {
                self.new.push(NewBlock { cid: *p, size, links: vec![] });
            }
        }
        Ok(Stats { kind: "chunks".into(), files: 1, bytes, largest: bytes })
    }

    /// Check the lists of a large file of before layout 4: the one shape its size allows
    /// (`tree::chunk_span`), and full sealed chunks but the last, which add
    /// up to the size it names. No chunk is read for this.
    async fn chunk_list(&mut self, cid: &Cid, list: &ChunkList, done: &mut HashSet<Cid>) -> ApiResult<()> {
        // One chunk is a plain file and has no list.
        if list.size <= tree::CHUNK as u64 {
            return Err(ApiError::bad(format!("chunk list {cid}: a file of {} bytes has no chunk list", list.size)));
        }
        self.count(list.chunks.len())?;
        self.chunks_under(cid, list, done).await?;
        self.memo.insert(*cid, Stats { kind: "chunks".into(), files: 1, bytes: list.size, largest: list.size });
        Ok(())
    }

    /// One list and the lists under it, down to the chunks.
    async fn chunks_under(&mut self, cid: &Cid, list: &ChunkList, done: &mut HashSet<Cid>) -> ApiResult<()> {
        let bad = |what: &str| ApiError::bad(format!("chunk list {cid}: {what}"));
        let leaves = usize::try_from(list.size.div_ceil(tree::CHUNK as u64)).map_err(|_| bad("its size is too large"))?;
        let span = tree::chunk_span(leaves, FANOUT);
        let (count, codec) = match span {
            None => (leaves, cids::RAW),
            Some(s) => (leaves.div_ceil(s), cids::DAG_CBOR),
        };
        if leaves == 0 || list.chunks.len() != count || list.chunks.iter().any(|c| c.codec() != codec) {
            return Err(bad(&format!(
                "a file of {} bytes has {count} links in this list, all to {}",
                list.size,
                if span.is_none() { "file chunks" } else { "chunk lists" }
            )));
        }
        if let Some(span) = span {
            let under = span as u64 * tree::CHUNK as u64;
            for (i, c) in list.chunks.iter().enumerate() {
                let want = under.min(list.size - i as u64 * under);
                let new = self.admit(c)?.new;
                // Held and checked before: only its size matters.
                if !new && let Some(st) = db::stats(&self.s.db.read(), &c.to_string())?.filter(|st| st.kind == "chunks") {
                    if st.bytes != want {
                        return Err(bad(&format!("{c} holds {} bytes where {want} belong", st.bytes)));
                    }
                    continue;
                }
                // Read even if the pin has it: what it says is part of this
                // file's size.
                let bytes = self.read(c).await?;
                let sub = decode_block::<ChunkList>(&bytes).map_err(|_| bad(&format!("{c} is not a chunk list")))?;
                if sub.size != want {
                    return Err(bad(&format!("{c} holds {} bytes where {want} belong", sub.size)));
                }
                if done.contains(c) {
                    continue;
                }
                Box::pin(self.chunks_under(c, &sub, done)).await?;
                self.memo.insert(*c, Stats { kind: "chunks".into(), files: 1, bytes: sub.size, largest: sub.size });
                done.insert(*c);
                if new {
                    self.new.push(NewBlock { cid: *c, size: bytes.len() as u64, links: sub.chunks });
                }
            }
            return Ok(());
        }
        let seal = SEAL_OVERHEAD as u64;
        for (i, leaf) in list.chunks.iter().enumerate() {
            let want = (list.size - i as u64 * tree::CHUNK as u64).min(tree::CHUNK as u64) + seal;
            let (new, size) = {
                let seen = self.admit(leaf)?;
                (seen.new, seen.size)
            };
            let size = match size {
                Some(z) => z,
                None => self.read(leaf).await?.len() as u64,
            };
            if size != want {
                return Err(bad(&format!("chunk {i} is a block of {size} bytes where one of {want} belongs")));
            }
            if new && done.insert(*leaf) {
                self.new.push(NewBlock { cid: *leaf, size, links: vec![] });
            }
        }
        Ok(())
    }

    /// The stats of a block, from this walk or from the index.
    fn stat(&mut self, cid: &Cid) -> ApiResult<Stats> {
        if let Some(st) = self.memo.get(cid) {
            return Ok(st.clone());
        }
        if let Some(st) = db::stats(&self.s.db.read(), &cid.to_string())? {
            return Ok(st);
        }
        // From the blocks at the bottom up, without recursion: how deep it
        // goes is up to who made it. Each entry is a block and how many of its
        // links are added up.
        let mut stack = vec![(*cid, 0usize, Stats { kind: "tree".into(), files: 0, bytes: 0, largest: 0 })];
        while let Some((at, i, st)) = stack.last_mut() {
            let links = self.trees.get(at).ok_or_else(|| ApiError::internal(format!("tree walk: no stats for {at}")))?;
            let Some(l) = links.get(*i) else {
                self.memo.insert(*at, st.clone());
                stack.pop();
                continue;
            };
            let below = match self.memo.get(l) {
                Some(b) => Some(b.clone()),
                None if self.trees.contains_key(l) => None,
                None => Some(db::stats(&self.s.db.read(), &l.to_string())?.ok_or_else(|| ApiError::internal(format!("tree walk: no stats for {l}")))?),
            };
            match below {
                None => stack.push((*l, 0, Stats { kind: "tree".into(), files: 0, bytes: 0, largest: 0 })),
                Some(b) => {
                    // A block named twice counts twice, so this can pass any
                    // number; the most the index holds is over every limit.
                    let add = |a: u64, b: u64| a.saturating_add(b).min(i64::MAX as u64);
                    st.files = add(st.files, b.files);
                    st.bytes = add(st.bytes, b.bytes);
                    st.largest = st.largest.max(b.largest);
                    *i += 1;
                }
            }
        }
        self.memo.get(cid).cloned().ok_or_else(|| not_uploaded(cid))
    }
}

/// Check the tree versions of a publish from their roots: every block is
/// held by the pin or staged by it, and every new block is well formed. The
/// entries are sealed, so names, git IDs and the commit are the readers' to
/// check. A block several versions share is checked once. Returns each
/// root's stats.
pub async fn check_trees(s: &AppState, pin: &str, roots: &[Cid]) -> ApiResult<(Vec<Stats>, Walk)> {
    let plan = plan_of(s, pin)?;
    let mut w = Walker {
        s,
        pin: pin.to_string(),
        seen: HashMap::new(),
        trees: HashMap::new(),
        memo: HashMap::new(),
        most: max_staged_blocks(&plan.plan),
        plan: plan.name,
        links: 0,
        done: HashSet::new(),
        new: vec![],
        ahead: HashMap::new(),
    };
    let mut out = vec![];
    for root in roots {
        if root.codec() != cids::DAG_CBOR {
            return Err(ApiError::bad("a version's tree must be a dag-cbor tree block"));
        }
        w.collect(root).await?;
        let st = w.stat(root)?;
        if st.kind != "tree" {
            return Err(ApiError::bad("a version's tree must be a tree block"));
        }
        out.push(st);
    }
    let stats = w.memo.into_iter().collect();
    Ok((out, Walk { new: w.new, stats }))
}

/// Hold a checked tree in the index (inside the publish transaction):
/// rows for its new blocks, a count on every link of a new block, one
/// count on the root for each version that has it, the staged rows used, and the stats
/// worked out. Touches only new blocks and their links.
pub fn hold_tree(tx: &rusqlite::Transaction, pin: &str, roots: &[Cid], walk: &Walk) -> rusqlite::Result<()> {
    for b in &walk.new {
        db::hold(tx, pin, &b.cid.to_string(), Some(b.size), true, 0)?;
    }
    for b in &walk.new {
        for l in &b.links {
            db::hold(tx, pin, &l.to_string(), None, true, 1)?;
        }
        tx.prepare_cached("DELETE FROM staged WHERE pin = ?1 AND cid = ?2")?.execute(params![pin, b.cid.to_string()])?;
    }
    for root in roots {
        db::hold(tx, pin, &root.to_string(), None, true, 1)?;
    }
    for (cid, st) in &walk.stats {
        db::put_stats(tx, &cid.to_string(), st)?;
    }
    Ok(())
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
