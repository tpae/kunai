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
use crate::state::AppState;
use axum::Extension;
use axum::Json;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use futures::{StreamExt, TryStreamExt};
use kunai_core::cids::{self, Cid};
use kunai_core::git::{BlobHasher, blob_id};
use kunai_core::pinid::PinId;
use kunai_core::records::{Claim, Command, Signed, from_cbor_strict};
use kunai_core::tree::{self, Access, ChunkList, FANOUT, Kind, PUBLIC_CHUNK, TreeBlock, decode_block};
use kunai_core::wire::{COMMAND_HEADER, ClaimBody, CommandBody, HaveBody, MAX_CAR_BLOCKS, MAX_CAR_BYTES, StageBody, batch_target};
use kunai_core::MAX_BLOCK;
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

fn over(limit: &str, plan: &str, msg: String, allowed: u64, value: u64) -> ApiError {
    let mut e = ApiError::new(StatusCode::FORBIDDEN, "plan_limit", msg);
    e.extra = Some(json!({ "limit": limit, "plan": plan, "allowed": allowed, "value": value }));
    e
}

const READ_ONLY: &str = "The pin is read-only for new versions until it is under the limit; reading, unpinning and revoking still work. \
                         Unpin versions it no longer needs, or ask the operator for a larger plan.";

/// Refuse a publish that would take the pin over a limit of its plan. A
/// pin already over a limit (after a downgrade, say) is read-only: every
/// publish is refused until unpins bring it under (D84).
pub fn enforce(s: &AppState, pin: &str, a: &Adds) -> ApiResult<()> {
    let p = plan_of(s, pin)?;
    let (n, l) = (&p.name, &p.plan);
    if let Some(max) = l.file_size {
        if a.largest > max {
            return Err(over(
                "file_size",
                n,
                format!("a file of {} is over the {n} plan's file size limit of {}", human(a.largest), human(max)),
                max,
                a.largest,
            ));
        }
    }
    if let Some(max) = l.files_per_version {
        if a.files > max {
            return Err(over(
                "files_per_version",
                n,
                format!("this version has {} files; the {n} plan allows {max} files per version", a.files),
                max,
                a.files,
            ));
        }
    }
    if let Some(max) = l.bytes_per_version {
        if a.version_bytes > max {
            return Err(over(
                "bytes_per_version",
                n,
                format!("this version holds {}; the {n} plan allows {} per version", human(a.version_bytes), human(max)),
                max,
                a.version_bytes,
            ));
        }
    }
    let (_, used) = s.db.usage(pin)?;
    if let Some(max) = l.live_bytes_per_pin {
        if used + a.live > max {
            return Err(over(
                "live_bytes_per_pin",
                n,
                format!(
                    "this pin stores {} and this version adds {}; the {n} plan allows {} per pin. {READ_ONLY}",
                    human(used),
                    human(a.live),
                    human(max)
                ),
                max,
                used + a.live,
            ));
        }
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
                format!(
                    "the account's other pins store {} and this pin adds {}; the plan allows {} per account",
                    human(others),
                    human(used),
                    human(max)
                ),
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

fn check_origin(s: &AppState, origin: &str, what: &str) -> ApiResult<()> {
    let here = kunai_core::util::origin(&s.cfg.public_url).map_err(ApiError::internal)?;
    if kunai_core::util::origin(origin).ok().as_deref() != Some(origin) || origin != here {
        return Err(ApiError::bad(format!(
            "this {what} was signed for {origin:?}, not for this instance ({here}). Sign it for this instance's URL"
        )));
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
    match s.db.pin(pin)? {
        Some(r) if r.removed => Err(ApiError::gone("this pin was removed by its author")),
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
pub async fn stage(
    State(s): State<AppState>,
    headers: HeaderMap,
    addr: Option<Extension<ConnectInfo<SocketAddr>>>,
    body: Bytes,
) -> ApiResult<Response> {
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
    limit_pin(&s, &pin)?;
    check_writable(&s, &pin_s)?;
    let blocks: Vec<(Cid, Bytes)> = b.cids.into_iter().zip(b.blocks).map(|(c, b)| (c, Bytes::from(b.into_vec()))).collect();
    let fresh = fresh_for(&s, &pin_s, blocks.iter().map(|b| &b.0))?;
    let r = store_staged(&s, &ip, &pin_s, &blocks, &fresh).await?;
    Ok(staged_json(&pin_s, r))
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
    let c = s.db.conn();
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
    Some(p.files_per_version?.saturating_mul(4) + p.bytes_per_version.unwrap_or(1 << 40) / MAX_BLOCK as u64 + 1024)
}

/// Store blocks (checked against their CIDs by the caller) for the pin's
/// next publish, after its plan and the upload budgets. Only those in
/// `fresh` are written; the rest just have their expiry pushed back.
async fn store_staged(s: &AppState, ip: &str, pin: &str, blocks: &[(Cid, Bytes)], fresh: &HashSet<Cid>) -> ApiResult<Stored> {
    let mut once = HashSet::new();
    let new: Vec<&(Cid, Bytes)> = blocks.iter().filter(|(c, _)| fresh.contains(c) && once.insert(*c)).collect();
    let bytes: u64 = new.iter().map(|b| b.1.len() as u64).sum();
    let p = plan_of(s, pin)?;
    let (had, staged) = s.db.staged_usage(pin)?;
    if let Some(max) = p.plan.bytes_per_version {
        if staged + bytes > max {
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
    }
    if let Some(max) = max_staged_blocks(&p.plan) {
        let n = had + new.len() as u64;
        if n > max {
            return Err(over(
                "staged_blocks",
                &p.name,
                format!("this pin has {had} blocks staged and not yet published; the {} plan allows {max}. Publish, or wait for staged blocks to expire", p.name),
                max,
                n,
            ));
        }
    }
    if bytes > 0 {
        take_upload(s, ip, pin, &p, bytes)?;
    }
    let keys: Vec<String> = blocks.iter().map(|b| format!("cid:{}", b.0)).collect();
    let _locks = s.locks.lock_all(keys).await;
    s.store.put_blocks(new.iter().map(|b| (b.0, b.1.clone())).collect()).await?;
    let expires = now() + s.cfg.staged_ttl_secs;
    let mut c = s.db.conn();
    let tx = c.transaction()?;
    {
        let mut ins = tx.prepare_cached("INSERT OR REPLACE INTO staged (pin, cid, mh, size, expires) VALUES (?1, ?2, ?3, ?4, ?5)")?;
        for (cid, b) in &new {
            ins.execute(params![pin, cid.to_string(), db::mh_of(cid), b.len() as u64, expires])?;
        }
        let mut up = tx.prepare_cached("UPDATE staged SET expires = ?3 WHERE pin = ?1 AND cid = ?2")?;
        for (cid, _) in blocks.iter().filter(|b| !fresh.contains(&b.0)) {
            up.execute(params![pin, cid.to_string(), expires])?;
        }
    }
    tx.commit()?;
    Ok(Stored { blocks: new.len(), bytes, expires })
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
        // A client only reads the answer once it has sent the body, so
        // take the rest of it, up to the size a stream may have.
        while body.wire <= MAX_CAR_BYTES as u64 && matches!(body.next().await, Ok(Some(_))) {}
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

/// Undoes the stream's compression in bounded steps, so a small piece that
/// expands to a large one is never in memory at once.
enum Unpack {
    Identity,
    Zstd(zstd::stream::raw::Decoder<'static>, Vec<u8>),
}

async fn receive_car(s: &AppState, headers: &HeaderMap, addr: Option<Extension<ConnectInfo<SocketAddr>>>, body: &mut Upload) -> ApiResult<Response> {
    use zstd::stream::raw::{InBuffer, Operation, OutBuffer};
    let ip = ip_of(s, headers, addr);
    limit_ip(s, &ip)?;
    let mut unpack = match headers.get("content-encoding").map(|v| v.to_str().unwrap_or("?")) {
        None | Some("identity") => Unpack::Identity,
        Some("zstd") => Unpack::Zstd(zstd::stream::raw::Decoder::new().map_err(ApiError::internal)?, vec![0; 128 << 10]),
        Some(e) => return Err(ApiError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, "encoding", format!("content encoding {e:?} is not supported; use zstd or none"))),
    };
    let cmd = headers.get(COMMAND_HEADER).and_then(|v| v.to_str().ok()).ok_or_else(|| ApiError::bad(format!("a staged stream carries its signed command in the {COMMAND_HEADER} header")))?;
    let (pin, cmd) = signed_command(s, &kunai_core::util::from_b64url(cmd)?, "stage")?;
    limit_pin(s, &pin)?;
    let pin_s = pin.to_string();
    check_writable(s, &pin_s)?;
    let _slot = s.streams.open(&ip)?;

    let mut d = kunai_core::car::Decoder::new(MAX_CAR_BLOCKS * 48 + 1024);
    let mut list: Option<Vec<Cid>> = None;
    let mut fresh = HashSet::new();
    let mut at = 0usize;
    let mut total = 0usize;
    let (mut group, mut group_bytes) = (Vec::with_capacity(GROUP_BLOCKS), 0usize);
    let mut sum = Stored::default();
    // zstd holds back output that did not fit, so it is asked again with
    // no input until it has none left.
    let mut frame_open = false;
    loop {
        let piece = body.next().await?;
        let last = piece.is_none();
        let piece = piece.unwrap_or_default();
        let mut used = 0;
        loop {
            let more = match &mut unpack {
                Unpack::Identity => {
                    d.feed(&piece);
                    total += piece.len();
                    false
                }
                Unpack::Zstd(z, out) => {
                    let mut o = OutBuffer::around(&mut out[..]);
                    let mut i = InBuffer::around(&piece[used..]);
                    let had = i.src.len();
                    if had > 0 {
                        let hint = z.run(&mut i, &mut o).map_err(|e| ApiError::bad(format!("zstd: {e}")))?;
                        used += i.pos();
                        frame_open = hint != 0;
                    } else if frame_open {
                        let hint = z.run(&mut i, &mut o).map_err(|e| ApiError::bad(format!("zstd: {e}")))?;
                        frame_open = hint != 0;
                    }
                    let n = o.pos();
                    d.feed(&out[..n]);
                    total += n;
                    used < piece.len() || n == out.len()
                }
            };
            if total > MAX_CAR_BYTES + MAX_CAR_BLOCKS * 96 {
                return Err(ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large", format!("a staged stream holds at most {}", human(MAX_CAR_BYTES as u64))));
            }
            if list.is_none() {
                if let Some(roots) = d.roots()? {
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
            }
            if let Some(list) = &list {
                while let Some((cid, b)) = d.next_block()? {
                    if list.get(at) != Some(&cid) {
                        return Err(ApiError::bad(format!("block {cid} is not the next one in the stream's header")));
                    }
                    at += 1;
                    group_bytes += b.len();
                    group.push((cid, Bytes::from(b)));
                    if group.len() == GROUP_BLOCKS || group_bytes >= GROUP_BYTES {
                        add(&mut sum, store_staged(s, &ip, &pin_s, &group, &fresh).await?);
                        // A CID listed twice is stored once.
                        for (c, _) in group.drain(..) {
                            fresh.remove(&c);
                        }
                        group_bytes = 0;
                    }
                }
            }
            if !more {
                break;
            }
        }
        if last {
            break;
        }
    }
    let whole = d.finish().is_ok() && !frame_open && list.as_ref().is_some_and(|l| l.len() == at);
    if !group.is_empty() {
        add(&mut sum, store_staged(s, &ip, &pin_s, &group, &fresh).await?);
    }
    if !whole {
        return Err(ApiError::bad("the stream ended before its last block; run the upload again to resume"));
    }
    Ok(staged_json(&pin_s, sum))
}

fn add(sum: &mut Stored, r: Stored) {
    sum.blocks += r.blocks;
    sum.bytes += r.bytes;
    sum.expires = r.expires;
}

/// Take staged bytes from the client address's budget and the pin's.
fn take_upload(s: &AppState, ip: &str, pin: &str, p: &PlanOf, bytes: u64) -> ApiResult<()> {
    s.limits
        .ip_upload
        .take_n(ip, bytes as f64)
        .map_err(|w| ApiError::too_many("upload_budget", "too many bytes uploaded from this address recently; slow down", w))?;
    if let (Some(burst), Some(rate)) = (p.plan.upload_burst, p.plan.upload_per_hour) {
        if let Err((left, wait)) = s.limits.pin_upload.take(pin, bytes as f64, burst as f64, rate as f64) {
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
    }
    Ok(())
}

/// `POST /api/v1/have`: which of these CIDs does the pin hold (as part of
/// a version) or have staged? Says nothing about other pins.
pub async fn have(
    State(s): State<AppState>,
    headers: HeaderMap,
    addr: Option<Extension<ConnectInfo<SocketAddr>>>,
    body: Bytes,
) -> ApiResult<Response> {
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
        let c = s.db.conn();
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
    Ok(Json(json!({ "pin": pin_s, "held": held, "staged": staged })).into_response())
}

// ------------------------------------------------------------ the tree walk

/// A block new to the pin, to hold at publish.
pub struct NewBlock {
    pub cid: Cid,
    pub size: u64,
    pub links: Vec<Cid>,
}

/// The result of checking a tree version.
pub struct Walk {
    pub root: Stats,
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
    private: bool,
    seen: HashMap<Cid, Seen>,
    /// Tree blocks read, by CID.
    trees: HashMap<Cid, Vec<u8>>,
    /// Stats worked out here.
    memo: HashMap<Cid, Stats>,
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
/// `block/put` requests in flight for one publish.
const PUTS: usize = 4;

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
        if !self.seen.contains_key(cid) {
            let k = cid.to_string();
            let c = self.s.db.conn();
            let seen = match db::held_size(&c, &self.pin, &k)? {
                Some(size) => Seen { new: false, size },
                None => match db::staged_size(&c, &self.pin, &k)? {
                    Some(size) => Seen { new: true, size: Some(size) },
                    None => return Err(not_uploaded(cid)),
                },
            };
            self.seen.insert(*cid, seen);
        }
        Ok(&self.seen[cid])
    }

    fn known(&self, cid: &Cid) -> ApiResult<bool> {
        Ok(self.memo.contains_key(cid) || db::stats(&self.s.db.conn(), &cid.to_string(), self.private)?.is_some())
    }

    /// Look up the next queued blocks in one go and read, concurrently, the
    /// ones the walk will open. Only a head start: what is missing or
    /// refused is left for the walk to find in its turn. Returns how many
    /// queued blocks it covered.
    async fn read_ahead(&mut self, queue: &VecDeque<(Cid, bool)>, done: &HashSet<Cid>) -> ApiResult<usize> {
        self.ahead.clear();
        let mut want = vec![];
        let mut covered = 0;
        {
            let c = self.s.db.conn();
            let mut bytes = 0u64;
            for (cid, force) in queue.iter().take(AHEAD_BLOCKS) {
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
                let seen = &self.seen[cid];
                if done.contains(cid) {
                    continue;
                }
                let tree = cid.codec() == cids::DAG_CBOR;
                if *force || (seen.new && tree) || !(self.memo.contains_key(cid) || db::stats(&c, &k, self.private)?.is_some()) {
                    bytes += seen.size.unwrap_or(MAX_BLOCK as u64);
                    want.push(*cid);
                }
            }
        }
        want.sort();
        want.dedup();
        let store = &self.s.store;
        let got: Vec<(Cid, Option<Bytes>)> = futures::stream::iter(want)
            .map(|cid| async move { anyhow::Ok((cid, store.get_block(&cid.to_string()).await?)) })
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
        match self.s.store.get_block(&cid.to_string()).await? {
            Some(b) => Ok(b.to_vec()),
            None => Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "missing_block",
                format!("block {cid} is no longer stored; stage it and publish again"),
            )),
        }
    }

    fn blob(&self, bytes: &[u8]) -> Stats {
        let n = bytes.len() as u64;
        Stats { kind: "blob".into(), files: 1, bytes: n, largest: n, git: (!self.private).then(|| blob_id(bytes).to_vec()) }
    }

    /// Visit every block the pin does not already hold with known stats,
    /// reading what must be read. Blocks held and checked are not opened.
    async fn collect(&mut self, root: &Cid) -> ApiResult<()> {
        let mut queue: VecDeque<(Cid, bool)> = VecDeque::from([(*root, false)]);
        let mut done = std::mem::take(&mut self.done);
        let mut until_ahead = 0usize;
        while !queue.is_empty() {
            if until_ahead == 0 {
                until_ahead = self.read_ahead(&queue, &done).await?.max(1);
            }
            until_ahead -= 1;
            let Some((cid, force)) = queue.pop_front() else { break };
            let is_new = self.admit(&cid)?.new;
            if done.contains(&cid) && !(force && cid.codec() == cids::DAG_CBOR && !self.trees.contains_key(&cid)) {
                continue;
            }
            let known = self.known(&cid)?;
            let need = force || !known || (is_new && cid.codec() == cids::DAG_CBOR);
            done.insert(cid);
            if !need {
                // A raw block new to this pin whose stats another walk
                // already worked out: held without being read.
                if is_new {
                    let size = self.seen[&cid].size.unwrap_or_default();
                    self.new.push(NewBlock { cid, size, links: vec![] });
                }
                continue;
            }
            let bytes = self.read(&cid).await?;
            if cid.codec() == cids::RAW {
                if !known {
                    let st = self.blob(&bytes);
                    self.memo.insert(cid, st);
                }
                if is_new {
                    self.new.push(NewBlock { cid, size: bytes.len() as u64, links: vec![] });
                }
                continue;
            }
            if let Ok(list) = decode_block::<ChunkList>(&bytes) {
                self.chunk_list(&cid, &list, known, is_new, &mut done).await?;
                if is_new {
                    self.new.push(NewBlock { cid, size: bytes.len() as u64, links: list.chunks });
                }
                continue;
            }
            let block: TreeBlock = decode_block(&bytes)
                .map_err(|e| ApiError::bad(format!("block {cid} is neither a tree block nor a chunk list: {e}")))?;
            // A directory split into parts: its parts are read even when
            // held, since the directory's git ID covers all its entries.
            let index = !self.private
                && block.entries.as_ref().and_then(|e| e.first()).is_some_and(|e| e.kind == Kind::Part);
            for l in &block.links {
                queue.push_back((*l, index));
            }
            if is_new {
                self.new.push(NewBlock { cid, size: bytes.len() as u64, links: block.links.clone() });
            }
            self.trees.insert(cid, bytes);
        }
        self.done = done;
        Ok(())
    }

    /// Check a chunk list's shape and work out its stats (reading its
    /// leaves in order) unless they are known.
    async fn chunk_list(&mut self, cid: &Cid, list: &ChunkList, known: bool, _is_new: bool, done: &mut HashSet<Cid>) -> ApiResult<()> {
        let n = list.chunks.len();
        if n == 0 || list.chunks.iter().any(|c| c.codec() != cids::RAW) {
            return Err(ApiError::bad(format!(
                "chunk list {cid}: this instance takes chunk lists of 1 to {FANOUT} file chunks (files up to 16 GiB)"
            )));
        }
        let chunk = if self.private { MAX_BLOCK as u64 } else { PUBLIC_CHUNK as u64 };
        let mut sizes = Vec::with_capacity(n);
        for leaf in &list.chunks {
            let seen = self.admit(leaf)?;
            sizes.push(seen.size);
        }
        // Sizes unknown here (blocks migrated from schema 2) are read.
        let mut total = 0u64;
        for (i, leaf) in list.chunks.iter().enumerate() {
            let size = match sizes[i] {
                Some(z) => z,
                None => self.read(leaf).await?.len() as u64,
            };
            if (i + 1 < n && size != chunk) || size == 0 || size > chunk {
                return Err(ApiError::bad(format!("chunk list {cid}: every chunk but the last holds {chunk} bytes")));
            }
            total += size;
        }
        if !known {
            let mut h = (!self.private).then(|| BlobHasher::new(total));
            for leaf in &list.chunks {
                let leaf_known = self.known(leaf)?;
                if h.is_none() && leaf_known {
                    continue;
                }
                let b = self.read(leaf).await?;
                if let Some(h) = h.as_mut() {
                    h.update(&b);
                }
                if !leaf_known {
                    let st = self.blob(&b);
                    self.memo.insert(*leaf, st);
                }
            }
            let git = match h {
                Some(h) => Some(h.finish()?.to_vec()),
                None => None,
            };
            self.memo.insert(*cid, Stats { kind: "chunks".into(), files: 1, bytes: total, largest: total, git });
        }
        for leaf in &list.chunks {
            if self.seen[leaf].new && done.insert(*leaf) {
                let size = match self.seen[leaf].size {
                    Some(z) => z,
                    None => self.read(leaf).await?.len() as u64,
                };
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
        if let Some(st) = db::stats(&self.s.db.conn(), &cid.to_string(), self.private)? {
            return Ok(st);
        }
        let st = match self.trees.get(cid).cloned() {
            Some(bytes) if self.private => self.private_tree(cid, &bytes)?,
            Some(bytes) => self.public_tree(cid, &bytes)?,
            None => return Err(ApiError::internal(format!("tree walk: no stats for {cid}"))),
        };
        self.memo.insert(*cid, st.clone());
        Ok(st)
    }

    /// A public tree block: every entry checked against what its link
    /// holds, parts flattened, the directory's git ID computed.
    fn public_tree(&mut self, cid: &Cid, bytes: &[u8]) -> ApiResult<Stats> {
        let node = tree::open_node(&Access::Public, cid, bytes, None)?;
        let trees = &self.trees;
        let mut fetch = |c: &Cid| -> kunai_core::Result<Vec<u8>> {
            trees.get(c).cloned().ok_or_else(|| kunai_core::Error::Record(format!("part {c} was not read")))
        };
        let children = tree::list_dir(&Access::Public, &mut fetch, &node)?;
        let (oid, size) = tree::dir_summary(&children)?;
        let mut st = Stats { kind: "tree".into(), files: 0, bytes: size, largest: 0, git: Some(oid.to_vec()) };
        for c in &children {
            let e = &c.entry;
            let want = match e.kind {
                Kind::File | Kind::Symlink => "blob",
                Kind::Chunked => "chunks",
                Kind::Dir => "tree",
                Kind::Gitlink => return Err(ApiError::bad("gitlink entries are reserved and not accepted yet")),
                Kind::Part => return Err(ApiError::bad("a part inside a directory listing")),
            };
            let cs = self.stat(&c.cid)?;
            if cs.kind != want || cs.bytes != e.size || cs.git.as_deref() != Some(e.git.as_slice()) {
                return Err(ApiError::bad(format!(
                    "entry {:?} in {cid} does not match the block it links to (kind, size or git ID)",
                    e.name
                )));
            }
            if e.kind == Kind::Dir {
                st.files += cs.files;
                st.largest = st.largest.max(cs.largest);
            } else {
                st.files += 1;
                st.largest = st.largest.max(e.size);
            }
        }
        Ok(st)
    }

    /// A private tree block: its shape and the sizes below it (its entries
    /// are sealed).
    fn private_tree(&mut self, cid: &Cid, bytes: &[u8]) -> ApiResult<Stats> {
        let block: TreeBlock = decode_block(bytes)?;
        if block.entries.is_some() || block.sealed.is_none() {
            return Err(ApiError::bad(format!("tree block {cid}: a private pin's tree blocks have sealed entries only")));
        }
        let mut st = Stats { kind: "tree".into(), files: 0, bytes: 0, largest: 0, git: None };
        for l in &block.links {
            let cs = self.stat(l)?;
            st.files += cs.files;
            st.bytes += cs.bytes;
            st.largest = st.largest.max(cs.largest);
        }
        Ok(st)
    }
}

/// Check a tree version's blocks from its root: every block is held by
/// the pin or staged by it, every new block is well formed, and, for a
/// public pin, every entry matches what it links to. Returns the root's
/// stats (whose git ID the caller checks against the version's commit).
pub async fn check_tree(s: &AppState, pin: &str, private: bool, root: &Cid) -> ApiResult<Walk> {
    let (mut roots, walk) = check_trees(s, pin, private, &[*root]).await?;
    Ok(Walk { root: roots.remove(0), ..walk })
}

/// [`check_tree`] for the versions of a batch, whose blocks are all staged
/// or held already. A block several of them share is checked once. Returns
/// each root's stats; the walk's `root` is the last one's.
pub async fn check_trees(s: &AppState, pin: &str, private: bool, roots: &[Cid]) -> ApiResult<(Vec<Stats>, Walk)> {
    let mut w = Walker {
        s,
        pin: pin.to_string(),
        private,
        seen: HashMap::new(),
        trees: HashMap::new(),
        memo: HashMap::new(),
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
    let last = out.last().cloned().ok_or_else(|| ApiError::bad("no versions"))?;
    let stats = w.memo.into_iter().collect();
    Ok((out, Walk { root: last, new: w.new, stats }))
}

/// Hold a checked tree in the index (inside the publish transaction):
/// rows for its new blocks, a count on every link of a new block, one
/// count on the root for each version that has it, the staged rows used, and the stats
/// worked out. Touches only new blocks and their links.
pub fn hold_tree(tx: &rusqlite::Transaction, pin: &str, private: bool, roots: &[Cid], walk: &Walk) -> rusqlite::Result<()> {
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
        db::put_stats(tx, &cid.to_string(), private, st)?;
    }
    Ok(())
}

fn kubo_failed(e: String) -> ApiError {
    tracing::error!("kubo: {e}");
    ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "ipfs", "pinning on IPFS failed; try again")
}

/// Read some blocks from the store and put them into Kubo in one request.
async fn put_batch(s: &AppState, k: &crate::kubo::Kubo, t: std::time::Duration, codec: &str, keys: Vec<String>) -> ApiResult<()> {
    let reads: Vec<_> = keys.iter().map(|key| s.store.get_block(key)).collect();
    let got: Vec<Option<Bytes>> = futures::stream::iter(reads).buffered(READS / PUTS).try_collect().await?;
    let mut blocks = Vec::with_capacity(keys.len());
    for (key, b) in keys.iter().zip(&got) {
        let b = b.as_ref().ok_or_else(|| ApiError::internal(format!("staged block {key} vanished")))?;
        blocks.push((key.clone(), &b[..]));
    }
    match tokio::time::timeout(t, k.put_blocks(codec, &blocks)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(kubo_failed(format!("block/put: {e}"))),
        Err(_) => Err(kubo_failed("block/put timed out".into())),
    }
}

/// Put the new blocks of tree versions into Kubo in batches, then pin each
/// root recursively, oldest first (from the previous version's pin when
/// there is one, so only what differs is walked).
pub async fn kubo_tree(s: &AppState, walk: &Walk, roots: &[Cid], prev_root: Option<&str>) -> ApiResult<()> {
    let Some(k) = &s.kubo else { return Ok(()) };
    let t = std::time::Duration::from_secs(s.cfg.kubo_write_timeout_secs);
    // Batches are made up from the sizes the walk found, then read and sent
    // a few at a time, so memory stays bounded.
    let mut batches: Vec<(&str, Vec<String>)> = vec![];
    for codec in [cids::RAW, cids::DAG_CBOR] {
        let name = if codec == cids::RAW { "raw" } else { "dag-cbor" };
        let mut batch = vec![];
        let mut bytes = 0u64;
        for b in walk.new.iter().filter(|b| b.cid.codec() == codec) {
            batch.push(b.cid.to_string());
            bytes += b.size;
            if batch.len() >= 256 || bytes >= 16 << 20 {
                batches.push((name, std::mem::take(&mut batch)));
                bytes = 0;
            }
        }
        if !batch.is_empty() {
            batches.push((name, batch));
        }
    }
    let puts: Vec<_> = batches.into_iter().map(|(name, keys)| put_batch(s, k, t, name, keys)).collect();
    futures::stream::iter(puts).buffer_unordered(PUTS).try_collect::<Vec<()>>().await?;
    let mut prev = prev_root.map(str::to_string);
    for root in roots {
        let root = root.to_string();
        match tokio::time::timeout(t * 4, k.pin_root(&root, prev.as_deref())).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(kubo_failed(format!("pin {root}: {e}"))),
            Err(_) => return Err(kubo_failed(format!("pin {root}: timed out"))),
        }
        prev = Some(root);
    }
    Ok(())
}

// ----------------------------------------------------------------- claims

/// `POST /api/v1/claim`: link a pin to an account, or unlink it. Signed by
/// both keys for this instance. Linking is opt-in: no pin is linked
/// unless its author sends a claim (D85).
pub async fn claim(
    State(s): State<AppState>,
    headers: HeaderMap,
    addr: Option<Extension<ConnectInfo<SocketAddr>>>,
    body: Bytes,
) -> ApiResult<Response> {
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
    if pin_s == acct {
        return Err(ApiError::bad("a pin cannot be its own account"));
    }
    // The pin's lock keeps its usage still; the account's keeps two claims
    // into one account from both fitting against the same total.
    let _g = s.locks.lock_all([format!("pin:{pin_s}"), format!("account:{acct}")]).await;
    let current = s.db.claim_of(&pin_s)?;
    let linked = if c.op == "claim" {
        if s.db.pin(&pin_s)?.is_some_and(|r| r.removed) {
            return Err(ApiError::gone("this pin was removed by its author"));
        }
        if current.as_deref() != Some(acct.as_str()) {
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
    let (plan, _) = plan_of_account(&s, linked.then_some(acct.as_str()))?;
    Ok(Json(json!({ "pin": pin_s, "account": acct, "linked": linked, "plan": plan })).into_response())
}

// ------------------------------------------------------------------ usage

/// What a pin or account stores, against its plan.
pub fn usage_json(s: &AppState, id: &str) -> ApiResult<Value> {
    let pin = s.db.pin(id)?;
    let (staged_blocks, staged_bytes) = s.db.staged_usage(id)?;
    let as_account = {
        let c = s.db.conn();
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
    let versions = s.db.conn().query_row("SELECT count(*) FROM versions WHERE pin = ?1 AND removed = 0", [id], |r| r.get::<_, u64>(0))?;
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
        "usage": { "blocks": blocks, "bytes": bytes, "versions": versions, "staged_blocks": staged_blocks, "staged_bytes": staged_bytes },
        "account": account,
        // What bulk requests this instance takes, for clients to choose by.
        "transfer": { "stage_car_blocks": MAX_CAR_BLOCKS, "stage_car_bytes": MAX_CAR_BYTES, "batch_versions": s.cfg.max_batch_versions },
        "removed": pin.is_some_and(|r| r.removed),
        "over": over, "read_only": !over.is_empty(),
    }))
}

/// `POST /api/v1/usage`: plan, limits and usage, for a pin (signed by its
/// key) or an account (signed by the account key).
pub async fn usage(
    State(s): State<AppState>,
    headers: HeaderMap,
    addr: Option<Extension<ConnectInfo<SocketAddr>>>,
    body: Bytes,
) -> ApiResult<Response> {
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
