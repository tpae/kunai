//! JSON and block API: publish, unpin, pin info, raw blocks,
//! CAR streams and IPNS records. Writes are authenticated by signed records.

use crate::db::{PinRow, Tips};
use crate::error::{ApiError, ApiResult};
use crate::removal::{self, By};
use crate::state::AppState;
use crate::{kubo_queue, policy, repo};
use axum::Extension;
use axum::Json;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use kunai_core::SEAL_OVERHEAD;
use kunai_core::cids::{self, Cid};
use kunai_core::pinid::PinId;
use kunai_core::records::{HeadRecord, Signed, VersionRecord, from_cbor_strict};
use kunai_core::verify;
use kunai_core::wire::{BatchBody, BatchVersion, CommandBody, PruneBody, PublishBody};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::net::SocketAddr;
use std::time::Duration;

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub use crate::store::IMMUTABLE;

/// A pin ID on a cacheable route: only its canonical spelling (`k51…`,
/// lower-case base36) is accepted, so a cached response has exactly one URL
/// and a purge of that URL reaches it (DECISIONS D62).
pub fn canonical_pin(s: &str) -> ApiResult<PinId> {
    let p = PinId::parse(s)?;
    if p.to_string() != s {
        return Err(ApiError::bad(format!("pin IDs are written in lower-case base36: {p}")));
    }
    Ok(p)
}

/// A CID on a cacheable route: only CIDv1 in lower-case base32 (`bafy…`,
/// `bafk…`).
pub fn canonical_cid(s: &str) -> ApiResult<Cid> {
    let c = cids::parse(s)?;
    if c.to_string() != s {
        return Err(ApiError::bad(format!("CIDs are written as CIDv1 in lower-case base32: {c}")));
    }
    Ok(c)
}

/// `name=value` from a query string.
pub fn query_param<'a>(q: Option<&'a str>, name: &str) -> Option<&'a str> {
    q?.split('&').find_map(|p| p.strip_prefix(name).and_then(|r| r.strip_prefix('=')))
}

/// Versions per page in `/api/v1/pins/<id>` unless `limit` says otherwise.
pub const PAGE: u64 = 100;
pub const MAX_PAGE: u64 = 1000;

/// Whether the index can hold this number: it has 63 bits for one.
pub fn fits(n: u64) -> bool {
    i64::try_from(n).is_ok()
}

/// A version number on a cacheable route: decimal, no sign, no leading zero.
pub fn canonical_number(s: &str) -> ApiResult<u64> {
    match s.parse::<u64>() {
        Ok(n) if n.to_string() == s && fits(n) => Ok(n),
        _ => Err(ApiError::bad("version numbers are written in decimal with no leading zero")),
    }
}

/// The client's rate-limit key: its address, or the /64 network for IPv6
/// (one host usually holds a whole /64, so per-address buckets would be
/// free to multiply). A header names it only if a trusted proxy sent it (see
/// `guard::Proxies`).
pub fn client_ip(s: &AppState, headers: &HeaderMap, addr: Option<SocketAddr>) -> String {
    match addr {
        Some(a) => bucket_key(s.proxies.client(headers, a.ip())),
        None => "unknown".into(),
    }
}

pub fn bucket_key(ip: std::net::IpAddr) -> String {
    match ip {
        std::net::IpAddr::V4(v4) => v4.to_string(),
        std::net::IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => {
                let s = v6.segments();
                format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
            }
        },
    }
}

fn limited(wait: std::time::Duration) -> ApiError {
    ApiError::too_many("rate_limited", "too many writes, slow down", wait)
}

/// Per address: taken before any parsing or signature checking, so
/// requests that fail verification still cost a token.
pub fn limit_ip(s: &AppState, ip: &str) -> ApiResult<()> {
    s.limits.ip.take(ip).map_err(limited)
}

fn over_budget(per: &str, wait: std::time::Duration) -> ApiError {
    ApiError::too_many("byte_budget", format!("too many bytes written from this {per} recently; slow down"), wait)
}

/// Bytes per address, taken with the write count, before parsing.
fn limit_ip_bytes(s: &AppState, ip: &str, n: usize) -> ApiResult<()> {
    s.limits.ip_bytes.take_n(ip, n as f64).map_err(|w| over_budget("address", w))
}

/// Bytes per pin key.
fn limit_pin_bytes(s: &AppState, pin: &PinId, n: usize) -> ApiResult<()> {
    s.limits.pin_bytes.take_n(&pin.to_string(), n as f64).map_err(|w| over_budget("pin", w))
}

/// New pins are refused while the data directory's disk is past the
/// high-water mark; `None` when it cannot be measured.
pub fn disk_status(s: &AppState) -> (Option<f64>, bool) {
    let used = crate::limits::disk_used_pct(&s.cfg.data);
    (used, used.is_none_or(|u| u <= s.cfg.disk_high_water_pct))
}

/// Per pin key: taken once the pin is known.
pub fn limit_pin(s: &AppState, pin: &PinId) -> ApiResult<()> {
    s.limits.pin.take(&pin.to_string()).map_err(limited)
}

/// A verified head record and IPNS record that point at each other.
struct Head {
    pin: PinId,
    record: HeadRecord,
    cid: Cid,
    bytes: Vec<u8>,
    ipns: Vec<u8>,
}

/// Nobody here can check another signature than the pin's own.
pub fn signed_once(r: &impl Signed) -> ApiResult<()> {
    if r.signed_once() { Ok(()) } else { Err(ApiError::bad("a record has one signature, by the pin's key")) }
}

fn verify_head_and_ipns(head: &[u8], ipns: &[u8]) -> ApiResult<Head> {
    if head.len() > kunai_core::MAX_HEAD {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            format!("the head record is {} bytes, over the {}-byte cap for it: the pin has too many names", head.len(), kunai_core::MAX_HEAD),
        ));
    }
    let record = HeadRecord::read(head)?;
    let pin = record.pin_id()?;
    record.check_shape()?;
    signed_once(&record)?;
    if !fits(record.seq) {
        return Err(ApiError::bad("the head record's seq is out of range"));
    }
    let cid = cids::cbor_cid(head);
    let info = verify::verify_ipns(&pin, ipns, now())?;
    if info.head != cid {
        return Err(ApiError::bad("the IPNS record does not point at this head record"));
    }
    if info.sequence != record.seq {
        return Err(ApiError::bad("the IPNS sequence must equal the head record's seq"));
    }
    Ok(Head { pin, record, cid, bytes: head.to_vec(), ipns: ipns.to_vec() })
}

fn current(row: &crate::db::PinRow) -> Value {
    json!({ "version": row.version_cid, "n": row.latest_n, "last": row.last_n, "seq": row.seq, "head": row.head_cid })
}

pub fn links(s: &AppState, pin: &str, n: u64, version: &str) -> Value {
    json!({
        "latest": s.url(&format!("/p/{pin}")),
        "number": s.url(&format!("/p/{pin}/v/{n}")),
        "permanent": s.url(&format!("/v/{version}")),
    })
}

/// Take one count off a pin's row for a record (a version or head
/// record: records have no links), inside a transaction. A row that
/// reaches zero goes, and its block is queued for deletion, here and in
/// Kubo.
pub fn unhold_record(s: &AppState, tx: &rusqlite::Transaction, pin: &str, cid: &str) -> rusqlite::Result<()> {
    let row: Option<(i64, Option<u64>)> =
        rusqlite::OptionalExtension::optional(
            tx.query_row("SELECT count, size FROM held WHERE pin = ?1 AND cid = ?2", params![pin, cid], |r| Ok((r.get(0)?, r.get(1)?))),
        )?;
    match row {
        Some((n, size)) if n <= 1 => {
            tx.execute("DELETE FROM held WHERE pin = ?1 AND cid = ?2", params![pin, cid])?;
            tx.execute("INSERT OR IGNORE INTO gc_blocks (cid) VALUES (?1)", [cid])?;
            kubo_queue::drop_block(s, tx, pin, cid)?;
            crate::db::add_usage(tx, pin, -1, -(size.unwrap_or(0) as i64))?;
        }
        Some(_) => {
            tx.execute("UPDATE held SET count = count - 1 WHERE pin = ?1 AND cid = ?2", params![pin, cid])?;
        }
        None => {}
    }
    Ok(())
}

/// The cached URLs that change when a pin gets a new head.
pub fn latest_urls(s: &AppState, pin: &str) -> Vec<String> {
    let record = format!("/ipns/{pin}");
    let mut urls = vec![s.url(&format!("/api/v1/pins/{pin}")), s.url(&format!("/api/v1/ipns/{pin}"))];
    let mut bases = vec![s.block_base(), s.cfg.public_url.trim_end_matches('/')];
    bases.dedup();
    for b in bases {
        urls.extend([format!("{b}{record}"), format!("{b}{record}?format=ipns-record")]);
    }
    urls
}

/// Every cached URL that serves one version's blocks. Nothing decrypted is
/// ever cached.
pub fn version_urls(s: &AppState, v: &crate::db::VersionRow) -> Vec<String> {
    [s.block_urls(&v.cid), s.block_urls(&v.content_cid)].concat()
}

/// After a new head: the latest URLs and the superseded head block. (That
/// block's URLs are purged again when it is deleted.)
fn head_change_urls(s: &AppState, pin: &str, old_head: Option<&str>) -> Vec<String> {
    let mut urls = latest_urls(s, pin);
    if let Some(h) = old_head {
        urls.extend(s.block_urls(h));
    }
    urls
}

pub async fn publish(State(s): State<AppState>, headers: HeaderMap, addr: Option<Extension<ConnectInfo<SocketAddr>>>, body: Bytes) -> ApiResult<Response> {
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    limit_ip(&s, &ip)?;
    limit_ip_bytes(&s, &ip, body.len())?;
    let size = body.len();
    let body = PublishBody::decode(&body)?;
    let head = verify_head_and_ipns(&body.head, &body.ipns)?;
    crate::work::check(&s, &headers, &head.pin.to_string())?;
    crate::grants::step("publish.received");
    let st = s.clone();
    s.whole(async move { commit(&st, &ip, head, vec![BatchVersion { content: body.content, version: body.version }], size).await }).await
}

/// `POST /api/v1/publish/batch`: any number of versions in one commit with one
/// head and one IPNS record, all or nothing (D116). Under a head of schema 3
/// they are commits anywhere in the pin's history, parents first, and the pin
/// need not exist yet; none at all moves names only. Under one of schema 2
/// they are a line on top of the pin's head.
pub async fn publish_batch(
    State(s): State<AppState>,
    headers: HeaderMap,
    addr: Option<Extension<ConnectInfo<SocketAddr>>>,
    body: Bytes,
) -> ApiResult<Response> {
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    limit_ip(&s, &ip)?;
    limit_ip_bytes(&s, &ip, body.len())?;
    let size = body.len();
    let body = BatchBody::decode(&body)?;
    let max = s.cfg.max_batch_versions;
    if body.versions.len() > max {
        return Err(ApiError::bad(format!("a batch publishes at most {max} versions; this one has {}", body.versions.len())));
    }
    let head = verify_head_and_ipns(&body.head, &body.ipns)?;
    if head.record.names.is_none()
        && let Some(v) = body.versions.first()
        && from_cbor_strict::<VersionRecord>(&v.version)?.n < 2
    {
        return Err(ApiError::bad("a batch adds versions to an existing pin: publish its first version on its own"));
    }
    crate::work::check(&s, &headers, &head.pin.to_string())?;
    crate::grants::step("publish.received");
    let st = s.clone();
    s.whole(async move { commit(&st, &ip, head, body.versions, size).await }).await
}

/// A version of a publish, checked on its own.
struct Incoming {
    record: VersionRecord,
    bytes: Vec<u8>,
    cid: Cid,
    /// The content block of a single file.
    content: Option<Vec<u8>>,
    /// The content block or root tree.
    body: Cid,
}

/// Recompute a version's CID, verify its signature and shape, and check it
/// against the head it is published under.
fn incoming(s: &AppState, head: &Head, v: BatchVersion) -> ApiResult<Incoming> {
    let cid = cids::cbor_cid(&v.version);
    let record: VersionRecord = verify::verify_version(&head.pin, &cid, &v.version)?;
    signed_once(&record)?;
    if record.schema != head.record.schema {
        return Err(ApiError::bad("a new version has the schema of the head record it comes with"));
    }
    if !fits(record.created) {
        return Err(ApiError::bad("the version's time is out of range"));
    }
    if record.uses_reserved() {
        return Err(ApiError::bad("origin is reserved and must be null, and so is parents in schema 2"));
    }
    // A single-file version carries its content; a repository version
    // names its root tree, whose blocks were staged (D79).
    match (record.is_tree(), &v.content) {
        (true, Some(_)) => {
            return Err(ApiError::bad("a repository version carries no content: stage its blocks, then publish"));
        }
        (true, None) => {}
        (false, Some(c)) => {
            verify::verify_content(&record, c)?;
        }
        (false, None) => return Err(ApiError::bad("a single-file version carries its content")),
    }
    if record.n > s.cfg.max_versions {
        return Err(ApiError::bad(format!("a pin can have at most {} versions", s.cfg.max_versions)));
    }
    Ok(Incoming { body: record.body_cid(), record, bytes: v.version, cid, content: v.content })
}

/// What a publish makes of a pin's names and numbers, worked out under the
/// pin's lock.
struct Plan {
    /// The number of the version `head` names.
    latest_n: u64,
    last_n: u64,
    named: bool,
    old: Tips,
    new: Tips,
    /// The parents of each new version, by number.
    parents: Vec<Vec<u64>>,
}

/// The number of a version of this pin.
fn number(s: &AppState, pin: &str, cid: &Cid) -> ApiResult<Option<u64>> {
    Ok(s.db.version_by_cid(&cid.to_string())?.filter(|v| v.pin == pin).map(|v| v.n))
}

/// A publish under a head of schema 2: a line of versions on top of the
/// pin's own line.
fn plan_line(row: Option<&PinRow>, head: &Head, vs: &[Incoming], old: Tips) -> ApiResult<Plan> {
    let (Some(first), Some(last)) = (vs.first(), vs.last()) else { return Err(ApiError::bad("no version to publish")) };
    if head.record.head != last.cid {
        return Err(ApiError::bad("the head record does not point at this version"));
    }
    for (a, b) in vs.iter().zip(vs.iter().skip(1)) {
        if b.record.n != a.record.n + 1 || b.record.prev != Some(a.cid) {
            return Err(ApiError::bad("the versions of a batch must each name the one before as prev"));
        }
    }
    if let Some(r) = row {
        if first.record.n == 1 {
            return Err(ApiError::conflict("a pin with this key already exists", current(r)));
        }
        if !old.refs.contains_key(&[][..]) {
            return Err(ApiError::conflict("this pin has branches, which this version of kunai does not know: update it, then publish again", current(r)));
        }
        if first.record.n != r.latest_n + 1 || first.record.prev.map(|c| c.to_string()) != Some(r.version_cid.clone()) {
            return Err(ApiError::conflict("prev is not the current head; fetch it and rebase", current(r)));
        }
    } else if first.record.n != 1 {
        return Err(ApiError::not_found("pin"));
    }
    let n = last.record.n;
    let new = Tips { refs: [(vec![], n)].into(), kept: Default::default() };
    let parents = vs.iter().map(|v| if v.record.n > 1 { vec![v.record.n - 1] } else { vec![] }).collect();
    Ok(Plan { latest_n: n, last_n: n, named: true, old, new, parents })
}

/// A publish under a head with names (SPEC.md, "What an instance checks").
fn plan_graph(s: &AppState, pin: &str, row: Option<&PinRow>, head: &Head, vs: &[Incoming], old: Tips) -> ApiResult<Plan> {
    let Some(names) = &head.record.names else { return Err(ApiError::bad("the head record has no names")) };
    // Made on the head there is now, or somebody else came first.
    match row {
        Some(r) if names.replaces.map(|c| c.to_string()).as_deref() != Some(&r.head_cid) => {
            return Err(ApiError::conflict("the pin has a newer head; fetch it and make the change on that one", current(r)));
        }
        None if names.replaces.is_some() || names.last != vs.len() as u64 => return Err(ApiError::not_found("pin")),
        _ => {}
    }
    let before = row.map_or(0, |r| r.last_n);
    if names.last != before + vs.len() as u64 {
        return Err(ApiError::bad("last must be the number of the newest version"));
    }
    let mut here: HashMap<Cid, u64> = HashMap::new();
    let find = |here: &HashMap<Cid, u64>, c: &Cid| match here.get(c) {
        Some(n) => Ok(Some(*n)),
        None if row.is_some() => number(s, pin, c),
        None => Ok(None),
    };
    let mut parents = vec![];
    for (v, n) in vs.iter().zip(before + 1..) {
        if v.record.n != n {
            return Err(ApiError::bad(format!("versions are numbered in order: this one is {}, not {n}", v.record.n)));
        }
        let mut ps = vec![];
        for p in v.record.all_parents() {
            ps.push(find(&here, p)?.ok_or_else(|| ApiError::bad(format!("version {n} has a parent that is no version of this pin")))?);
        }
        parents.push(ps);
        here.insert(v.cid, n);
    }
    let at = |c: &Cid| -> ApiResult<u64> { find(&here, c)?.ok_or_else(|| ApiError::bad("the head record points at something that is no version of this pin")) };
    let refs = names.refs.iter().map(|(h, c)| Ok((h.to_vec(), at(c)?))).collect::<ApiResult<_>>()?;
    let kept = names.kept.iter().map(at).collect::<ApiResult<_>>()?;
    let named = head.record.default_version().is_some();
    Ok(Plan { latest_n: at(&head.record.head)?, last_n: names.last, named, old, new: Tips { refs, kept }, parents })
}

/// What Kubo has to be told when names move (D275).
fn tell_kubo(s: &AppState, tx: &rusqlite::Transaction, pin: &str, head: &str, p: &Plan) -> rusqlite::Result<()> {
    if s.kubo.is_none() {
        return Ok(());
    }
    let set = |t: &Tips| t.refs.values().copied().collect::<BTreeSet<u64>>();
    let (old, new) = (set(&p.old), set(&p.new));
    let come: Vec<i64> = new.difference(&old).map(|n| *n as i64).collect();
    match &come[..] {
        [] => kubo_queue::put(s, tx, pin, head, 0, -1)?,
        // Those in between which are there already are put again.
        [first, .., last] if come.len() > 16 => kubo_queue::put(s, tx, pin, head, *first, *last)?,
        some => some.iter().try_for_each(|n| kubo_queue::put(s, tx, pin, head, *n, *n))?,
    }
    for n in old.difference(&new) {
        let row = tx
            .prepare_cached("SELECT cid, content_cid, tree FROM versions WHERE pin = ?1 AND n = ?2")?
            .query_row(params![pin, n], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, bool>(2)?)))
            .optional()?;
        if let Some((cid, content, tree)) = row {
            kubo_queue::drop_block(s, tx, pin, &cid)?;
            if tree {
                kubo_queue::drop_block(s, tx, pin, &content)?;
            }
        }
    }
    Ok(())
}

/// Check and commit the versions under one head, all or nothing.
/// `size` is the request's size, for the pin's byte budget.
async fn commit(s: &AppState, ip: &str, head: Head, versions: Vec<BatchVersion>, size: usize) -> ApiResult<Response> {
    let started = std::time::Instant::now();
    // 1-2. Recompute every CID and verify every signature against the pin key.
    let pin = head.pin;
    let vs: Vec<Incoming> = versions.into_iter().map(|v| incoming(s, &head, v)).collect::<ApiResult<_>>()?;
    let is_tree = vs.first().is_some_and(|v| v.record.is_tree());
    if vs.iter().any(|v| v.record.is_tree() != is_tree) {
        return Err(ApiError::bad("the versions of a batch must be of one kind: all repositories or all single files"));
    }
    // 4. Size cap (checked by verify_content), rate limits, denylist.
    limit_pin(s, &pin)?;
    limit_pin_bytes(s, &pin, size)?;
    let pin_s = pin.to_string();
    let hs = head.cid.to_string();
    let ids: Vec<(String, String)> = vs.iter().map(|v| (v.cid.to_string(), v.body.to_string())).collect();
    let mut targets = vec![pin_s.as_str(), hs.as_str()];
    targets.extend(ids.iter().flat_map(|(v, c)| [v.as_str(), c.as_str()]));
    if s.db.denied(&targets)? {
        return Err(ApiError::denied());
    }

    // One writer per pin: head checks and index updates cannot interleave.
    let _pin_lock = s.locks.lock(format!("pin:{pin_s}")).await;
    // 3. The versions and the head follow from what the pin has now.
    let row = s.db.pin(&pin_s)?;
    if let Some(r) = &row {
        if r.removed {
            return Err(ApiError::removed("pin", r.by_instance));
        }
        if r.head_cid == hs {
            // Posting the same records twice is a no-op.
            s.db.settle();
            return published(s, &pin_s, ids.last(), &hs, StatusCode::OK);
        }
    }
    let old = crate::db::tips(&s.db.read(), &pin_s)?;
    let plan = match head.record.names {
        None => plan_line(row.as_ref(), &head, &vs, old)?,
        Some(_) => plan_graph(s, &pin_s, row.as_ref(), &head, &vs, old)?,
    };
    if let Some(r) = &row {
        if head.record.seq <= r.seq {
            return Err(ApiError::conflict("head seq must increase", current(r)));
        }
    } else if let (Some(used), false) = disk_status(s) {
        tracing::warn!("disk {used:.1}% full: refusing new pins");
        return Err(ApiError::new(
            StatusCode::INSUFFICIENT_STORAGE,
            "instance_full",
            format!("this instance is not accepting new pins: its disk is over {}% full. Existing pins can still be updated.", s.cfg.disk_high_water_pct),
        ));
    }
    repo::enforce_counts(s, &pin_s, vs.len() as u64, plan.old.refs.len() as u64, plan.new.refs.len() as u64)?;
    // What can be checked without a key: the shape and sizes of a
    // repository's blocks (only those the pin does not hold already).
    let records = (vs.iter().map(|v| v.bytes.len()).sum::<usize>() + head.bytes.len()) as u64;
    let roots: Vec<Cid> = vs.iter().map(|v| v.body).collect();
    // What each version holds as a snapshot; `live` is the whole request's.
    let mut adds: Vec<repo::Adds> = vec![];
    let walk = if is_tree {
        let (stats, walk) = repo::check_trees(s, &pin_s, &roots).await?;
        let live = records + walk.new.iter().map(|b| b.size).sum::<u64>();
        adds.extend(stats.iter().map(|st| repo::Adds { largest: st.largest, files: st.files, version_bytes: st.bytes, live }));
        Some(walk)
    } else {
        let mut live = records;
        let mut seen = std::collections::HashSet::new();
        for (v, (_, cs)) in vs.iter().zip(&ids) {
            let n = v.content.as_ref().map_or(0, Vec::len) as u64;
            if seen.insert(cs) && !s.db.holds(&pin_s, cs)? {
                live += n;
            }
            let text = n.saturating_sub(SEAL_OVERHEAD as u64);
            adds.push(repo::Adds { largest: text, files: 1, version_bytes: text, live: 0 });
        }
        adds.iter_mut().for_each(|a| a.live = live);
        None
    };
    policy::may_publish(s, &pin_s)?;
    // The largest of each: a limit is per version, and one over it is enough.
    let most = |f: fn(&repo::Adds) -> u64| adds.iter().map(f).max();
    if let (Some(largest), Some(files), Some(version_bytes), Some(live)) = (most(|a| a.largest), most(|a| a.files), most(|a| a.version_bytes), most(|a| a.live))
    {
        repo::enforce(s, &pin_s, &repo::Adds { largest, files, version_bytes, live })?;
    }
    // A repository's blocks were charged as they were staged.
    let live = adds.first().map_or(records, |a| a.live);
    let (sent, staged) = if is_tree { (records, live - records) } else { (live, 0) };
    policy::take_publish(s, ip, &pin_s, row.is_none(), sent, staged)?;

    // 5. Blocks to the store. What Kubo has to do is queued with the index
    //    update below; this answer does not wait for it (D122). The blocks'
    //    locks are held until the references are committed, so another
    //    pin's unpin cannot delete a shared block in between. A
    //    repository's new blocks are staged rows until the commit, which
    //    keeps them just as well.
    let keys = ids.iter().flat_map(|(v, c)| [format!("cid:{v}"), format!("cid:{c}")]).chain([format!("cid:{hs}")]);
    let block_locks = s.locks.lock_all(keys).await;
    let checked = started.elapsed();
    //    Until the pin's record says so, nobody can know of any of them, so
    //    their order does not matter; the record comes after all.
    let puts = vs.iter().zip(&ids).flat_map(|(v, (vcid, body))| [v.content.as_ref().map(|c| (body, &c[..])), Some((vcid, &v.bytes[..]))]);
    let puts = puts.flatten().chain([(&hs, &head.bytes[..])]).map(|(c, b)| (c.clone(), Bytes::copy_from_slice(b))).collect();
    s.store.put_published(puts, &pin_s, &head.ipns).await?;

    crate::grants::step("publish.stored");
    // 6. Index.
    let stored = started.elapsed();
    let t = now();
    let (new, last) = (row.is_none(), ids.last().cloned());
    let (st, at, head_cid) = (s.clone(), pin_s.clone(), hs.clone());
    let write = move |tx: &rusqlite::Transaction| -> ApiResult<()> {
        let (s, pin_s, hs) = (&st, at, head_cid);
        // This server's writers hold the pin's lock. An operator's command is
        // another process: it may have removed the pin since it was looked at.
        if tx.prepare_cached("SELECT 1 FROM pins WHERE id = ?1 AND removed != 0")?.exists([&pin_s])? {
            return Err(ApiError::removed("pin", true));
        }
        tx.execute(
            "INSERT INTO pins (id, seq, head_cid, version_cid, latest_n, ipns, created, updated, last_n, named)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?9)
             ON CONFLICT(id) DO UPDATE SET seq = ?2, head_cid = ?3, version_cid = ?4, latest_n = ?5, ipns = ?6, updated = ?7, last_n = ?8, named = ?9,
                 ipns_put = NULL",
            params![pin_s, head.record.seq, hs, head.record.head.to_string(), plan.latest_n, head.ipns, t, plan.last_n, plan.named],
        )?;
        for (((v, (vcid, body)), a), parents) in vs.iter().zip(&ids).zip(&adds).zip(&plan.parents) {
            tx.prepare_cached("INSERT INTO versions (pin, n, cid, content_cid, created, tree, files, bytes) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)")?
                .execute(params![pin_s, v.record.n, vcid, body, v.record.created, is_tree, a.files, a.version_bytes])?;
            crate::db::set_parents(tx, &pin_s, v.record.n, parents)?;
            if let Some(c) = &v.content {
                crate::db::hold(tx, &pin_s, body, Some(c.len() as u64), true, 1)?;
            }
            crate::db::hold(tx, &pin_s, vcid, Some(v.bytes.len() as u64), false, 1)?;
        }
        if let Some(w) = &walk {
            repo::hold_tree(tx, &pin_s, &roots, w)?;
        }
        crate::db::set_tips(tx, &pin_s, &plan.old, &plan.new)?;
        crate::db::hold(tx, &pin_s, &hs, Some(head.bytes.len() as u64), false, 1)?;
        tell_kubo(s, tx, &pin_s, &hs, &plan)?;
        if let Some(r) = &row {
            unhold_record(s, tx, &pin_s, &r.head_cid)?;
        }
        kubo_queue::ipns(s, tx, &pin_s)?;
        crate::purge::add(s, tx, &head_change_urls(s, &pin_s, row.as_ref().map(|r| r.head_cid.as_str())), Duration::ZERO)?;
        crate::grants::step("publish.written");
        Ok(())
    };
    s.db.write(write).await?;
    crate::grants::step("publish.committed");
    s.waits.wake(&pin_s);
    drop(block_locks);
    drop(_pin_lock);
    s.kubo_wake.notify_one();
    tracing::debug!("publish: checked in {checked:?}, records stored in {:?}, indexed in {:?}", stored - checked, started.elapsed() - stored);
    // The previous head record is no longer served (its row is gone). Its
    // bytes are deleted by the background loop, within a minute.
    s.purge_wake.notify_one();
    published(s, &pin_s, last.as_ref(), &hs, if new { StatusCode::CREATED } else { StatusCode::OK })
}

/// The answer to a publish: its last version, or with none the one the pin
/// shows.
fn published(s: &AppState, pin: &str, last: Option<&(String, String)>, head: &str, status: StatusCode) -> ApiResult<Response> {
    let row = s.db.pin(pin)?.ok_or_else(|| ApiError::not_found("pin"))?;
    let v = s.db.version_by_cid(last.map_or(&row.version_cid, |v| &v.0))?.ok_or_else(|| ApiError::not_found("version"))?;
    let body = json!({
        "pin": pin, "n": v.n, "version": v.cid, "content": v.content_cid, "head": head,
        "links": links(s, pin, v.n, &v.cid),
        // When it will go if nobody opens it through a link, or null.
        "unclaimed": policy::notice(s, pin)?,
    });
    Ok((status, Json(body)).into_response())
}

/// `POST /api/v1/prune`: remove versions that no name of the pin reaches.
/// Nothing else does (D271).
pub async fn prune(State(s): State<AppState>, headers: HeaderMap, addr: Option<Extension<ConnectInfo<SocketAddr>>>, body: Bytes) -> ApiResult<Response> {
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    limit_ip(&s, &ip)?;
    let body = PruneBody::decode(&body)?;
    let (pin, cmd) = repo::signed_command(&s, &body.command, "prune")?;
    if cmd.target != Some(kunai_core::wire::batch_target(&body.versions)) {
        return Err(ApiError::bad("the command was signed for other versions"));
    }
    limit_pin(&s, &pin)?;
    let st = s.clone();
    s.whole(async move { prune_signed(&st, pin.to_string(), body.versions).await }).await
}

async fn prune_signed(s: &AppState, pin: String, cids: Vec<Cid>) -> ApiResult<Response> {
    let pin_lock = s.locks.lock(format!("pin:{pin}")).await;
    let r = s.db.pin(&pin)?.ok_or_else(|| ApiError::not_found("pin"))?;
    if r.removed {
        return Err(ApiError::removed("pin", r.by_instance));
    }
    // One that is not there went before: a request sent twice does no harm.
    let mut gone = vec![];
    for c in &cids {
        gone.extend(s.db.version_by_cid(&c.to_string())?.filter(|v| v.pin == pin));
    }
    let purge = removal::prune(s, &r, &gone)?.ok_or_else(|| {
        ApiError::conflict("a branch, a tag or a version that stays still leads to one of these; nothing was removed. List them again", current(&r))
    })?;
    drop(pin_lock);
    removal::finish(s, Some(&pin), &purge).await?;
    Ok(Json(json!({ "pin": pin, "pruned": gone.len() })).into_response())
}

pub async fn unpin(State(s): State<AppState>, headers: HeaderMap, addr: Option<Extension<ConnectInfo<SocketAddr>>>, body: Bytes) -> ApiResult<Response> {
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    limit_ip(&s, &ip)?;
    let body = CommandBody::decode(&body)?;
    // Bound to this instance: a command seen here cannot be replayed at
    // another instance that holds the same pin (D70).
    let (pin, cmd) = repo::signed_command(&s, &body.command, "unpin")?;
    limit_pin(&s, &pin)?;
    let st = s.clone();
    s.whole(async move { unpin_signed(&st, pin.to_string(), cmd.target).await }).await
}

async fn unpin_signed(s: &AppState, pin_s: String, target: Option<Cid>) -> ApiResult<Response> {
    let pin_lock = s.locks.lock(format!("pin:{pin_s}")).await;
    let r = s.db.pin(&pin_s)?.ok_or_else(|| ApiError::not_found("pin"))?;
    // `None`: it was removed before. The blocks may still be on their way out.
    let purge = match target {
        None => removal::pin(s, &r, By::Owner, "").await?,
        Some(target) => {
            let v = s.db.version_by_cid(&target.to_string())?.filter(|v| v.pin == pin_s).ok_or_else(|| ApiError::not_found("version"))?;
            removal::version(s, &v, By::Owner, "").await?
        }
    };
    drop(pin_lock);
    removal::finish(s, Some(&pin_s), &purge.unwrap_or_default()).await?;
    Ok(Json(json!({ "pin": pin_s, "removed": target.map(|c| c.to_string()).unwrap_or_else(|| "pin".into()) })).into_response())
}

pub async fn pin_info(State(s): State<AppState>, Path(pin): Path<String>, axum::extract::RawQuery(q): axum::extract::RawQuery) -> ApiResult<Response> {
    let pin = canonical_pin(&pin)?.to_string();
    // Paged, newest first: `?before=<n>` continues below version n.
    let before = query_param(q.as_deref(), "before").map(canonical_number).transpose()?;
    let limit = match query_param(q.as_deref(), "limit").map(canonical_number).transpose()? {
        None => PAGE,
        Some(l) if (1..=MAX_PAGE).contains(&l) => l,
        Some(_) => return Err(ApiError::bad(format!("limit must be 1 to {MAX_PAGE}"))),
    };
    let r = s.db.pin(&pin)?.ok_or_else(|| ApiError::not_found("pin"))?;
    if s.db.denied(&[&pin, &r.head_cid])? {
        return Err(ApiError::denied());
    }
    let page = s.db.versions_page(&pin, before, limit)?;
    let total = s.db.version_count(&pin)?;
    let next = match page.last() {
        Some(last) if last.n > 1 && page.len() as u64 == limit => {
            Some(format!("/api/v1/pins/{pin}?before={}{}", last.n, if limit == PAGE { String::new() } else { format!("&limit={limit}") }))
        }
        _ => None,
    };
    let denied = s.db.denied_pairs(&page.iter().map(|v| [v.cid.as_str(), v.content_cid.as_str()]).collect::<Vec<_>>())?;
    let parents = match (page.last(), page.first()) {
        (Some(a), Some(b)) => s.db.parents(&pin, a.n, b.n)?,
        _ => Default::default(),
    };
    let numbers: Vec<u64> = page.iter().map(|v| v.n).collect();
    let mut versions = serde_json::to_value(page).map_err(ApiError::internal)?;
    // A denied version stays in the list (the chain is public).
    for ((v, denied), n) in versions.as_array_mut().into_iter().flatten().zip(denied).zip(numbers) {
        v["parents"] = json!(parents.get(&n).map(Vec::as_slice).unwrap_or_default());
        if denied {
            v["denied"] = Value::Bool(true);
        }
    }
    let body = json!({
        "pin": r.id,
        "removed": r.removed,
        "by_instance": r.by_instance,
        "seq": r.seq,
        "head": r.head_cid,
        "version": r.version_cid,
        "latest": r.latest_n,
        "last": r.last_n,
        "names": s.db.counts(&pin)?.1,
        // Tips whose content was removed: a client looks further back.
        "gone": s.db.gone_tips(&pin)?,
        "signer": r.id,
        "created": r.created,
        "updated": r.updated,
        "versions": versions,
        "page": { "total": total, "limit": limit, "before": before, "next": next },
        "links": links(&s, &r.id, r.latest_n, &r.version_cid),
    });
    let mut res = Json(body).into_response();
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=5"));
    Ok(res)
}

/// `GET /api/v1/car/<version CID>`: one version as a stream of ciphertext.
pub async fn car(
    State(s): State<AppState>,
    Path(cid): Path<String>,
    axum::extract::RawQuery(q): axum::extract::RawQuery,
    headers: HeaderMap,
    addr: Option<Extension<ConnectInfo<SocketAddr>>>,
) -> ApiResult<Response> {
    let c = canonical_cid(&cid)?.to_string();
    let v = s.db.version_by_cid(&c)?.ok_or_else(|| ApiError::not_found("version"))?;
    let pin = s.db.pin(&v.pin)?.ok_or_else(|| ApiError::not_found("version"))?;
    if s.db.denied(&[&pin.id, &v.cid, &v.content_cid])? {
        return Err(ApiError::denied());
    }
    if pin.removed || v.removed {
        return Err(ApiError::removed("version", pin.by_instance || v.by_instance));
    }
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    crate::car::serve(&s, &pin, &v, q.as_deref(), &ip).await
}

/// `POST /api/v1/car`: many versions of a history as one stream.
pub async fn cars(State(s): State<AppState>, headers: HeaderMap, addr: Option<Extension<ConnectInfo<SocketAddr>>>, body: Bytes) -> ApiResult<Response> {
    let ask = serde_json::from_slice(&body).map_err(|e| ApiError::bad(format!("the versions to send: {e}")))?;
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    crate::car::serve_many(&s, ask, &ip)
}

/// `GET /api/v1/ipns/<pin id>`: the signed record, as fresh as a client can get it.
pub async fn ipns(State(s): State<AppState>, Path(pin): Path<String>) -> ApiResult<Response> {
    ipns_record(&s, &pin, Some("public, max-age=5"))
}

/// With no `cache`, a copy may be kept as long as the record says (its TTL).
pub fn ipns_record(s: &AppState, pin: &str, cache: Option<&'static str>) -> ApiResult<Response> {
    let pin = canonical_pin(pin)?.to_string();
    let r = s.db.pin(&pin)?.filter(|r| !r.removed || r.by_instance).ok_or_else(|| ApiError::not_found("pin"))?;
    if r.by_instance {
        return Err(ApiError::removed("pin", true));
    }
    if s.db.denied(&[&pin, &r.head_cid, &r.version_cid])? {
        return Err(ApiError::denied());
    }
    let cache = cache.map(String::from).unwrap_or_else(|| crate::store::record_cache(&r.ipns));
    let mut res = r.ipns.into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(crate::store::IPNS_RECORD));
    h.insert(header::CACHE_CONTROL, crate::headers::plain(&cache));
    Ok(res)
}
