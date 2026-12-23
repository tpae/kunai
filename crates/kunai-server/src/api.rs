//! JSON and block API: publish, unpin, pin info, raw blocks,
//! CAR streams and IPNS records. Writes are authenticated by signed records.

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::{kubo_queue, repo};
use axum::Extension;
use axum::Json;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use kunai_core::cids::{self, Cid};
use kunai_core::pinid::PinId;
use kunai_core::SEAL_OVERHEAD;
use kunai_core::records::{HeadRecord, Signed, VersionRecord, from_cbor_strict};
use kunai_core::verify;
use kunai_core::wire::{BatchBody, BatchVersion, CommandBody, PublishBody};
use rusqlite::params;
use serde_json::{Value, json};
use std::net::SocketAddr;

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

pub const IMMUTABLE: &str = "public, max-age=31536000, immutable";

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

/// A version number on a cacheable route: decimal, no sign, no leading zero.
pub fn canonical_number(s: &str) -> ApiResult<u64> {
    match s.parse::<u64>() {
        Ok(n) if n.to_string() == s => Ok(n),
        _ => Err(ApiError::bad("version numbers are written in decimal with no leading zero")),
    }
}

/// The client's rate-limit key: its address, or the /64 network for IPv6
/// (one host usually holds a whole /64, so per-address buckets would be
/// free to multiply). The address comes from a trusted proxy header when
/// one is configured, else from the connection.
pub fn client_ip(s: &AppState, headers: &HeaderMap, addr: Option<SocketAddr>) -> String {
    let header = s.cfg.client_ip_header.as_deref().or(s.cfg.trust_cloudflare.then_some("cf-connecting-ip"));
    let from_header = header
        .and_then(|h| headers.get(h))
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<std::net::IpAddr>().ok());
    match from_header.or(addr.map(|a| a.ip())) {
        Some(ip) => bucket_key(ip),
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

fn verify_head_and_ipns(head: &[u8], ipns: &[u8]) -> ApiResult<Head> {
    if head.len() > kunai_core::MAX_RECORD {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            format!("the head record is {} bytes, over the {}-byte record cap", head.len(), kunai_core::MAX_RECORD),
        ));
    }
    let record: HeadRecord = from_cbor_strict(head)?;
    let pin = record.verify_sig()?;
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
    json!({ "version": row.version_cid, "n": row.latest_n, "seq": row.seq, "head": row.head_cid })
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
    let row: Option<(i64, Option<u64>)> = rusqlite::OptionalExtension::optional(tx.query_row(
        "SELECT count, size FROM held WHERE pin = ?1 AND cid = ?2",
        params![pin, cid],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ))?;
    match row {
        Some((n, size)) if n <= 1 => {
            tx.execute("DELETE FROM held WHERE pin = ?1 AND cid = ?2", params![pin, cid])?;
            tx.execute("INSERT OR IGNORE INTO gc_blocks (cid) VALUES (?1)", [cid])?;
            kubo_queue::unpin(s, tx, pin, cid)?;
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
    vec![s.url(&format!("/api/v1/pins/{pin}")), s.url(&format!("/api/v1/ipns/{pin}"))]
}

/// Every cached URL that serves one version's blocks. Nothing decrypted is
/// ever cached.
pub fn version_urls(s: &AppState, v: &crate::db::VersionRow) -> Vec<String> {
    vec![s.url(&format!("/api/v1/blocks/{}", v.cid)), s.url(&format!("/api/v1/blocks/{}", v.content_cid))]
}

/// After a new head: purge the latest URLs and the superseded head block.
fn purge_head_change(s: &AppState, pin: &str, old_head: Option<&str>) {
    let mut urls = latest_urls(s, pin);
    if let Some(h) = old_head {
        urls.push(s.url(&format!("/api/v1/blocks/{h}")));
    }
    s.purge(urls);
}

pub async fn publish(
    State(s): State<AppState>,
    headers: HeaderMap,
    addr: Option<Extension<ConnectInfo<SocketAddr>>>,
    body: Bytes,
) -> ApiResult<Response> {
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    limit_ip(&s, &ip)?;
    limit_ip_bytes(&s, &ip, body.len())?;
    let size = body.len();
    let body = PublishBody::decode(&body)?;
    let head = verify_head_and_ipns(&body.head, &body.ipns)?;
    crate::grants::step("publish.received");
    commit(&s, head, vec![BatchVersion { content: body.content, version: body.version }], size).await
}

/// `POST /api/v1/publish/batch`: several versions of an existing pin in one
/// commit with one head and one IPNS record, all or nothing (D116). Each
/// version must have been made on the one before it, and the first on the
/// pin's current head: it is a push of several commits, not an import.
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
    if body.versions.is_empty() || body.versions.len() > max {
        return Err(ApiError::bad(format!("a batch publishes 1 to {max} versions; this one has {}", body.versions.len())));
    }
    let head = verify_head_and_ipns(&body.head, &body.ipns)?;
    if from_cbor_strict::<VersionRecord>(&body.versions[0].version)?.n < 2 {
        return Err(ApiError::bad("a batch adds versions to an existing pin: publish its first version on its own (history is not imported)"));
    }
    commit(&s, head, body.versions, size).await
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
    if record.uses_reserved() {
        return Err(ApiError::bad("origin and parents are reserved and must be null"));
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

/// Check and commit one or more versions under one head, all or nothing.
/// `size` is the request's size, for the pin's byte budget.
async fn commit(s: &AppState, head: Head, versions: Vec<BatchVersion>, size: usize) -> ApiResult<Response> {
    let started = std::time::Instant::now();
    // 1-2. Recompute every CID and verify every signature against the pin key.
    let pin = head.pin;
    let vs: Vec<Incoming> = versions.into_iter().map(|v| incoming(s, &head, v)).collect::<ApiResult<_>>()?;
    let (first, last) = (&vs[0], &vs[vs.len() - 1]);
    if head.record.head != last.cid {
        return Err(ApiError::bad("the head record does not point at this version"));
    }
    for w in vs.windows(2) {
        if w[1].record.n != w[0].record.n + 1 || w[1].record.prev != Some(w[0].cid) {
            return Err(ApiError::bad("the versions of a batch must each name the one before as prev"));
        }
        if w[1].record.is_tree() != w[0].record.is_tree() {
            return Err(ApiError::bad("the versions of a batch must be of one kind: all repositories or all single files"));
        }
    }
    let is_tree = first.record.is_tree();
    // 4. Size cap (checked by verify_content), rate limits, denylist.
    limit_pin(s, &pin)?;
    limit_pin_bytes(s, &pin, size)?;
    let pin_s = pin.to_string();
    let hs = head.cid.to_string();
    let ids: Vec<(String, String)> = vs.iter().map(|v| (v.cid.to_string(), v.body.to_string())).collect();
    let (last_vs, last_cs) = ids[ids.len() - 1].clone();
    let mut targets = vec![pin_s.as_str(), hs.as_str()];
    targets.extend(ids.iter().flat_map(|(v, c)| [v.as_str(), c.as_str()]));
    if s.db.denied(&targets)? {
        return Err(ApiError::denied());
    }

    // One writer per pin: head checks and index updates cannot interleave.
    let _pin_lock = s.locks.lock(format!("pin:{pin_s}")).await;
    // 3. n must be the current head plus one and prev the current head.
    let row = s.db.pin(&pin_s)?;
    if let Some(r) = &row {
        if r.removed {
            return Err(ApiError::gone("this pin was removed by its author"));
        }
        if r.version_cid == last_vs && r.head_cid == hs {
            // Posting the same records twice is a no-op.
            return Ok(published(s, &pin_s, last.record.n, &last_vs, &last_cs, &hs, StatusCode::OK));
        }
        if first.record.n == 1 {
            return Err(ApiError::conflict("a pin with this key already exists", current(r)));
        }
        if first.record.n != r.latest_n + 1 || first.record.prev.map(|c| c.to_string()) != Some(r.version_cid.clone()) {
            return Err(ApiError::conflict("prev is not the current head; fetch it and rebase", current(r)));
        }
        if head.record.seq <= r.seq {
            return Err(ApiError::conflict("head seq must increase", current(r)));
        }
    } else if first.record.n != 1 {
        return Err(ApiError::not_found("pin"));
    } else if let (Some(used), false) = disk_status(s) {
        tracing::warn!("disk {used:.1}% full: refusing new pins");
        return Err(ApiError::new(
            StatusCode::INSUFFICIENT_STORAGE,
            "instance_full",
            format!("this instance is not accepting new pins: its disk is over {}% full. Existing pins can still be updated.", s.cfg.disk_high_water_pct),
        ));
    }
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
            let c = v.content.as_ref().expect("checked: a single file carries its content");
            let n = c.len() as u64;
            if seen.insert(cs) && !s.db.holds(&pin_s, cs)? {
                live += n;
            }
            let text = n.saturating_sub(SEAL_OVERHEAD as u64);
            adds.push(repo::Adds { largest: text, files: 1, version_bytes: text, live: 0 });
        }
        adds.iter_mut().for_each(|a| a.live = live);
        None
    };
    for a in &adds {
        repo::enforce(s, &pin_s, a)?;
    }

    // 5. Blocks to the store. What Kubo has to do is queued with the index
    //    update below; this answer does not wait for it (D122). The blocks'
    //    locks are held until the references are committed, so another
    //    pin's unpin cannot delete a shared block in between. A
    //    repository's new blocks are staged rows until the commit, which
    //    keeps them just as well.
    let keys = ids.iter().flat_map(|(v, c)| [format!("cid:{v}"), format!("cid:{c}")]).chain([format!("cid:{hs}")]);
    let block_locks = s.locks.lock_all(keys).await;
    let checked = started.elapsed();
    for v in &vs {
        if let Some(c) = &v.content {
            s.store.put_block(&v.body.to_string(), c).await?;
        }
        s.store.put_block(&v.cid.to_string(), &v.bytes).await?;
    }
    s.store.put_block(&hs, &head.bytes).await?;
    s.store.put_ipns(&pin_s, &head.ipns).await?;

    crate::grants::step("publish.stored");
    // 6. Index.
    let stored = started.elapsed();
    let t = now();
    {
        let mut c = s.db.conn();
        let tx = c.transaction()?;
        tx.execute(
            "INSERT INTO pins (id, seq, head_cid, version_cid, latest_n, ipns, created, updated)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
             ON CONFLICT(id) DO UPDATE SET seq = ?2, head_cid = ?3, version_cid = ?4, latest_n = ?5, ipns = ?6, updated = ?7, ipns_put = NULL",
            params![pin_s, head.record.seq, hs, last_vs, last.record.n, head.ipns, t],
        )?;
        for ((v, (vcid, body)), a) in vs.iter().zip(&ids).zip(&adds) {
            tx.execute(
                "INSERT INTO versions (pin, n, cid, content_cid, created, tree, files, bytes) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![pin_s, v.record.n, vcid, body, v.record.created, is_tree, a.files, a.version_bytes],
            )?;
            if let Some(c) = &v.content {
                crate::db::hold(&tx, &pin_s, body, Some(c.len() as u64), true, 1)?;
            }
            crate::db::hold(&tx, &pin_s, vcid, Some(v.bytes.len() as u64), false, 1)?;
        }
        if let Some(w) = &walk {
            repo::hold_tree(&tx, &pin_s, &roots, w)?;
        }
        crate::db::hold(&tx, &pin_s, &hs, Some(head.bytes.len() as u64), false, 1)?;
        let new = walk.iter().flat_map(|w| w.new.iter().map(|b| b.cid));
        kubo_queue::import(s, &tx, &pin_s, &hs, first.record.n as i64, last.record.n as i64, new)?;
        if let Some(r) = &row {
            unhold_record(s, &tx, &pin_s, &r.head_cid)?;
        }
        kubo_queue::ipns(s, &tx, &pin_s)?;
        crate::grants::step("publish.written");
        tx.commit()?;
    }
    crate::grants::step("publish.committed");
    drop(block_locks);
    drop(_pin_lock);
    s.kubo_wake.notify_one();
    tracing::debug!(
        "publish: checked in {checked:?}, records stored in {:?}, indexed in {:?}",
        stored - checked,
        started.elapsed() - stored
    );
    // The previous head record is no longer served (its row is gone). Its
    // bytes are deleted by the background loop, within a minute.
    purge_head_change(s, &pin_s, row.as_ref().map(|r| r.head_cid.as_str()));
    Ok(published(s, &pin_s, last.record.n, &last_vs, &last_cs, &hs, if row.is_some() { StatusCode::OK } else { StatusCode::CREATED }))
}

fn published(s: &AppState, pin: &str, n: u64, version: &str, content: &str, head: &str, status: StatusCode) -> Response {
    let body = json!({
        "pin": pin, "n": n, "version": version, "content": content, "head": head,
        "links": links(s, pin, n, version),
    });
    (status, Json(body)).into_response()
}

pub async fn unpin(
    State(s): State<AppState>,
    headers: HeaderMap,
    addr: Option<Extension<ConnectInfo<SocketAddr>>>,
    body: Bytes,
) -> ApiResult<Response> {
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    limit_ip(&s, &ip)?;
    let body = CommandBody::decode(&body)?;
    // Bound to this instance: a command seen here cannot be replayed at
    // another instance that holds the same pin (D70).
    let (pin, cmd) = repo::signed_command(&s, &body.command, "unpin")?;
    limit_pin(&s, &pin)?;
    let pin_s = pin.to_string();
    let pin_lock = s.locks.lock(format!("pin:{pin_s}")).await;
    let r = s.db.pin(&pin_s)?.ok_or_else(|| ApiError::not_found("pin"))?;
    let mut purge = latest_urls(&s, &pin_s);
    match cmd.target {
        None => {
            // The whole pin: its blocks, the IPNS record and its
            // account link. A block goes only if no other pin holds it.
            // The release runs in bounded steps (see `gc`).
            for v in s.db.versions(&pin_s)? {
                purge.extend(version_urls(&s, &v));
            }
            purge.push(s.url(&format!("/api/v1/blocks/{}", r.head_cid)));
            s.store.delete_ipns(&pin_s).await?;
            {
                let mut c = s.db.conn();
                let tx = c.transaction().map_err(ApiError::internal)?;
                crate::db::enqueue(&tx, &pin_s, "*", "drop").map_err(ApiError::internal)?;
                kubo_queue::drop_pin(&s, &tx, &pin_s).map_err(ApiError::internal)?;
                tx.execute("INSERT OR IGNORE INTO gc_blocks (cid) SELECT cid FROM staged WHERE pin = ?1", [&pin_s])
                    .map_err(ApiError::internal)?;
                tx.execute("DELETE FROM staged WHERE pin = ?1", [&pin_s]).map_err(ApiError::internal)?;
                tx.execute("UPDATE versions SET removed = 1 WHERE pin = ?1", [&pin_s]).map_err(ApiError::internal)?;
                tx.execute("UPDATE pins SET removed = 1, updated = ?2 WHERE id = ?1", params![pin_s, now()]).map_err(ApiError::internal)?;
                tx.execute("DELETE FROM claims WHERE pin = ?1", [&pin_s]).map_err(ApiError::internal)?;
                crate::grants::delete_of_pin(&tx, &pin_s).map_err(ApiError::internal)?;
                tx.commit().map_err(ApiError::internal)?;
                crate::grants::erase(&c);
            }
        }
        Some(target) => {
            let v = s.db.version_by_cid(&target.to_string())?.filter(|v| v.pin == pin_s).ok_or_else(|| ApiError::not_found("version"))?;
            // Only this version's count on its content or root tree goes;
            // blocks go with it if nothing else uses them. The signed
            // version record stays so the history remains walkable, with
            // this version shown as removed. A tombstone in the store
            // records the removal for `reindex`, which cannot infer it
            // from a missing block when the block is shared.
            s.store.put_tombstone(&pin_s, v.n).await?;
            if !v.removed {
                let mut c = s.db.conn();
                let tx = c.transaction().map_err(ApiError::internal)?;
                tx.execute("UPDATE versions SET removed = 1 WHERE cid = ?1", [&v.cid]).map_err(ApiError::internal)?;
                crate::db::enqueue(&tx, &pin_s, &v.content_cid, "dec").map_err(ApiError::internal)?;
                kubo_queue::unpin(&s, &tx, &pin_s, &v.content_cid).map_err(ApiError::internal)?;
                crate::grants::delete_of_version(&tx, &v.cid).map_err(ApiError::internal)?;
                tx.commit().map_err(ApiError::internal)?;
                crate::grants::erase(&c);
            }
            purge.extend(version_urls(&s, &v));
        }
    }
    drop(pin_lock);
    s.kubo_wake.notify_one();
    s.purge(purge);
    // Release what can be released now; the rest continues in the background.
    match crate::gc::run(&s, crate::gc::INLINE_STEPS).await {
        Ok(true) => s.gc_wake.notify_one(),
        Ok(false) => {}
        Err(e) => {
            tracing::warn!("gc after unpin: {e}");
            s.gc_wake.notify_one();
        }
    }
    Ok(Json(json!({ "pin": pin_s, "removed": cmd.target.map(|c| c.to_string()).unwrap_or_else(|| "pin".into()) })).into_response())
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
    let mut versions = serde_json::to_value(page).map_err(ApiError::internal)?;
    // A denied version stays in the list (the chain is public).
    for v in versions.as_array_mut().into_iter().flatten() {
        let cids = [v["cid"].as_str().unwrap_or_default().to_string(), v["content_cid"].as_str().unwrap_or_default().to_string()];
        if s.db.denied(&[&cids[0], &cids[1]])? {
            v["denied"] = Value::Bool(true);
        }
    }
    let body = json!({
        "pin": r.id,
        "removed": r.removed,
        "seq": r.seq,
        "head": r.head_cid,
        "version": r.version_cid,
        "latest": r.latest_n,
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

pub async fn block(State(s): State<AppState>, Path(cid): Path<String>) -> ApiResult<Response> {
    let c = canonical_cid(&cid)?.to_string();
    // Only what kunai pinned is served. Unknown CIDs are never fetched.
    // A block is denied if its CID is, or if every reference to it is.
    match s.db.block_servable(&c)? {
        None => return Err(ApiError::not_found("block")),
        Some(false) => return Err(ApiError::denied()),
        Some(true) => {}
    }
    let bytes = s.store.get_block(&c).await?.ok_or_else(|| ApiError::not_found("block"))?;
    let mut res = bytes.into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/vnd.ipld.raw"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(IMMUTABLE));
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
        return Err(ApiError::gone("this version was removed by its author"));
    }
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    crate::car::serve(&s, &pin, &v, q.as_deref(), &ip).await
}

pub async fn ipns(State(s): State<AppState>, Path(pin): Path<String>) -> ApiResult<Response> {
    let pin = canonical_pin(&pin)?.to_string();
    let r = s.db.pin(&pin)?.filter(|r| !r.removed).ok_or_else(|| ApiError::not_found("pin"))?;
    if s.db.denied(&[&pin, &r.head_cid, &r.version_cid])? {
        return Err(ApiError::denied());
    }
    let mut res = r.ipns.into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/vnd.ipfs.ipns-record"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=5"));
    Ok(res)
}

pub async fn healthz(State(s): State<AppState>) -> Response {
    let kubo = match &s.kubo {
        None => "disabled",
        Some(k) if k.healthy().await => "ok",
        Some(_) => "down",
    };
    let store = if s.store.healthy().await { "ok" } else { "down" };
    let index = if s.db.writable() { "ok" } else { "down" };
    // Kubo works behind kunai: without it everything is still served and
    // every write is accepted, so the answer stays 200 (D129).
    let ok = store == "ok" && index == "ok";
    let mut degraded = vec![];
    if kubo == "down" {
        degraded.push("kubo");
    }
    let status = if ok { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE };
    // Republishing: the last full cycle, and the stalest record (seconds
    // since its last successful put, or since it was received if never).
    let last: Value = s.db.meta("republish_last_cycle").ok().flatten().and_then(|m| serde_json::from_str(&m).ok()).unwrap_or(Value::Null);
    let (oldest, never) = s.db.ipns_staleness(now()).unwrap_or((None, 0));
    let ipns = json!({
        "last_cycle_secs": last["secs"],
        "last_cycle_finished": last["finished"],
        "last_cycle_ok": last["ok"],
        "last_cycle_failed": last["failed"],
        "last_cycle_over_budget": last["over_budget"],
        "oldest_unpublished_secs": oldest,
        "never_published": never,
    });
    let (used, accepting) = disk_status(&s);
    let disk = json!({ "used_pct": used, "high_water_pct": s.cfg.disk_high_water_pct, "accepting_new_pins": accepting });
    if !accepting {
        degraded.push("disk");
    }
    let word = if !ok { "down" } else if degraded.is_empty() { "ok" } else { "degraded" };
    let (queue, gc) = crate::kubo_queue::status(&s).unwrap_or_default();
    (status, Json(json!({ "ok": ok, "status": word, "degraded": degraded, "index": index, "kubo": kubo, "kubo_queue": queue, "kubo_gc": gc, "blockstore": store, "ipns": ipns, "disk": disk })))
        .into_response()
}
