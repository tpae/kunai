//! JSON and block API: publish, revoke, unpin, aliases, pin info, raw
//! blocks and IPNS records. Writes are authenticated by signed records.

use crate::error::{ApiError, ApiResult};
use crate::repo;
use crate::state::AppState;
use axum::Json;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, State};
use axum::Extension;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use kunai_core::cids::{self, Cid};
use kunai_core::pinid::PinId;
use kunai_core::records::{Command, HeadRecord, Signed, VersionRecord, from_cbor_strict};
use kunai_core::verify;
use kunai_core::wire::{CommandBody, PublishBody};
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

fn limited() -> ApiError {
    ApiError::new(StatusCode::TOO_MANY_REQUESTS, "rate_limited", "too many writes, slow down")
}

/// Per address: taken before any parsing or signature checking, so
/// requests that fail verification still cost a token.
pub fn limit_ip(s: &AppState, ip: &str) -> ApiResult<()> {
    if s.limits.ip.take(ip) { Ok(()) } else { Err(limited()) }
}

fn over_budget(per: &str) -> ApiError {
    ApiError::new(StatusCode::TOO_MANY_REQUESTS, "byte_budget", format!("too many bytes written from this {per} recently; slow down"))
}

/// Bytes per address, taken with the write count, before parsing.
fn limit_ip_bytes(s: &AppState, ip: &str, n: usize) -> ApiResult<()> {
    if s.limits.ip_bytes.take_n(ip, n as f64) { Ok(()) } else { Err(over_budget("address")) }
}

/// Bytes per pin key.
fn limit_pin_bytes(s: &AppState, pin: &PinId, n: usize) -> ApiResult<()> {
    if s.limits.pin_bytes.take_n(&pin.to_string(), n as f64) { Ok(()) } else { Err(over_budget("pin")) }
}

/// New pins are refused while the data directory's disk is past the
/// high-water mark; `None` when it cannot be measured.
pub fn disk_status(s: &AppState) -> (Option<f64>, bool) {
    let used = crate::limits::disk_used_pct(&s.cfg.data);
    (used, used.is_none_or(|u| u <= s.cfg.disk_high_water_pct))
}

/// Per pin key: taken once the pin is known.
pub fn limit_pin(s: &AppState, pin: &PinId) -> ApiResult<()> {
    if s.limits.pin.take(&pin.to_string()) { Ok(()) } else { Err(limited()) }
}

/// A verified head record and IPNS record that point at each other.
struct Head {
    pin: PinId,
    record: HeadRecord,
    cid: Cid,
    bytes: Vec<u8>,
    ipns: Vec<u8>,
}

fn verify_head_and_ipns(body: &PublishBody) -> ApiResult<Head> {
    if body.head.len() > kunai_core::MAX_RECORD {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            format!(
                "the head record is {} bytes, over the {}-byte record cap. A private pin's head record carries one \
                 wrapped key per share-link revocation, so a pin can be revoked at most {} times",
                body.head.len(),
                kunai_core::MAX_RECORD,
                kunai_core::build::MAX_GENERATION
            ),
        ));
    }
    let record: HeadRecord = from_cbor_strict(&body.head)?;
    let pin = record.verify_sig()?;
    record.check_shape()?;
    let cid = cids::cbor_cid(&body.head);
    let info = verify::verify_ipns(&pin, &body.ipns, now())?;
    if info.head != cid {
        return Err(ApiError::bad("the IPNS record does not point at this head record"));
    }
    if info.sequence != record.seq {
        return Err(ApiError::bad("the IPNS sequence must equal the head record's seq"));
    }
    Ok(Head { pin, record, cid, bytes: body.head.clone(), ipns: body.ipns.clone() })
}

fn current(row: &crate::db::PinRow) -> Value {
    json!({ "version": row.version_cid, "n": row.latest_n, "seq": row.seq, "head": row.head_cid, "generation": row.generation })
}

pub fn links(s: &AppState, pin: &str, n: u64, version: &str) -> Value {
    json!({
        "latest": s.url(&format!("/p/{pin}")),
        "number": s.url(&format!("/p/{pin}/v/{n}")),
        "permanent": s.url(&format!("/v/{version}")),
        "raw": s.url(&format!("/v/{version}/raw")),
    })
}

/// Store a block, pin it in Kubo with the same codec, and index it.
async fn put_block(s: &AppState, cid: &Cid, bytes: &[u8]) -> ApiResult<()> {
    let c = cid.to_string();
    s.store.put_block(&c, bytes).await?;
    if let Some(k) = &s.kubo {
        let codec = if cid.codec() == cids::RAW { "raw" } else { "dag-cbor" };
        let fail = || ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "ipfs", "pinning on IPFS failed; try again");
        match tokio::time::timeout(kubo_timeout(s), k.put_block(&c, codec, bytes)).await {
            Ok(Ok(())) => {}
            // The error names Kubo's internal URL; it is logged, not returned.
            Ok(Err(e)) => {
                tracing::error!("kubo block/put {c}: {e}");
                return Err(fail());
            }
            Err(_) => {
                tracing::error!("kubo block/put {c}: timed out after {}s", s.cfg.kubo_write_timeout_secs);
                return Err(fail());
            }
        }
    }
    Ok(())
}

fn kubo_timeout(s: &AppState) -> std::time::Duration {
    std::time::Duration::from_secs(s.cfg.kubo_write_timeout_secs)
}

/// Unpin a block from Kubo within the write timeout. One that fails or
/// times out is queued in `kubo_unpins` and retried by every republish
/// cycle and by `resync-kubo`, so an unpinned block does not stay on IPFS.
pub async fn kubo_unpin(s: &AppState, cid: &str, remove_block: bool) {
    let Some(k) = &s.kubo else { return };
    let err = match tokio::time::timeout(kubo_timeout(s), k.unpin(cid, remove_block)).await {
        Ok(Ok(())) => {
            let _ = s.db.conn().execute("DELETE FROM kubo_unpins WHERE cid = ?1", [cid]);
            return;
        }
        Ok(Err(e)) => e.to_string(),
        Err(_) => format!("timed out after {}s", s.cfg.kubo_write_timeout_secs),
    };
    tracing::warn!("unpin {cid} from kubo: {err}; queued for retry");
    let _ = s.db.conn().execute("INSERT OR REPLACE INTO kubo_unpins (cid, remove_block) VALUES (?1, ?2)", params![cid, remove_block]);
}

/// Retry queued Kubo unpins, skipping any block that is referenced again.
pub async fn retry_kubo_unpins(s: &AppState) {
    let queued: Vec<(String, bool)> = {
        let c = s.db.conn();
        let Ok(mut st) = c.prepare("SELECT cid, remove_block FROM kubo_unpins") else { return };
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|rows| rows.filter_map(Result::ok).collect()).unwrap_or_default()
    };
    for (cid, remove_block) in queued {
        let _g = s.locks.lock(format!("cid:{cid}")).await;
        if s.db.block_servable(&cid).ok().flatten() == Some(true) {
            let _ = s.db.conn().execute("DELETE FROM kubo_unpins WHERE cid = ?1", [&cid]);
            continue;
        }
        kubo_unpin(s, &cid, remove_block).await;
    }
}

/// Take one count off a pin's row for a record (a version or head
/// record: records have no links), inside a transaction. A row that
/// reaches zero goes, and its block is queued for deletion.
pub fn unhold_record(tx: &rusqlite::Transaction, pin: &str, cid: &str) -> rusqlite::Result<()> {
    let row: Option<(i64, Option<u64>)> = rusqlite::OptionalExtension::optional(
        tx.query_row("SELECT count, size FROM held WHERE pin = ?1 AND cid = ?2", params![pin, cid], |r| Ok((r.get(0)?, r.get(1)?))),
    )?;
    match row {
        Some((n, size)) if n <= 1 => {
            tx.execute("DELETE FROM held WHERE pin = ?1 AND cid = ?2", params![pin, cid])?;
            tx.execute("INSERT OR IGNORE INTO gc_blocks (cid, direct) VALUES (?1, 1)", [cid])?;
            crate::db::add_usage(tx, pin, -1, -(size.unwrap_or(0) as i64))?;
        }
        Some(_) => {
            tx.execute("UPDATE held SET count = count - 1 WHERE pin = ?1 AND cid = ?2", params![pin, cid])?;
        }
        None => {}
    }
    Ok(())
}

/// Stop hosting a denied block: unpin it from Kubo and, with `purge`,
/// delete it from the store. Its rows stay, so `allow` can bring it
/// back. Kubo's copy is kept if another CID with the same multihash is
/// still served.
pub async fn evict(s: &AppState, cid: &str, purge: bool) -> ApiResult<()> {
    let mut shared_hash = false;
    for other in s.db.same_hash_cids(cid)? {
        shared_hash |= s.db.block_servable(&other)? == Some(true);
    }
    if purge {
        if let Err(e) = s.store.delete_block(cid).await {
            tracing::warn!("delete {cid}: {e}");
        }
    }
    kubo_unpin(s, cid, !shared_hash).await;
    Ok(())
}

async fn put_ipns(s: &AppState, pin: &PinId, record: &[u8]) -> ApiResult<()> {
    s.store.put_ipns(&pin.to_string(), record).await?;
    Ok(())
}

/// Put a pin's new IPNS record to the DHT, after the index holds it. A DHT
/// put can take tens of seconds; it runs after the response, not under the
/// write lock, bounded by the republish put timeout. A failure is not
/// fatal: the record's `ipns_put` stays NULL, so the republisher puts it
/// first next cycle, and Kubo keeps the record with the highest sequence if
/// two puts race.
fn announce(s: &AppState, pin: &PinId, record: &[u8]) {
    let Some(k) = s.kubo.clone() else { return };
    let (s, pin, record) = (s.clone(), pin.to_string(), record.to_vec());
    tokio::spawn(async move {
        let t = std::time::Duration::from_secs(s.cfg.republish_put_timeout_secs);
        match tokio::time::timeout(t, k.put_ipns(&pin, &record)).await {
            Ok(Ok(())) => {
                if let Err(e) = s.db.ipns_put_ok(&pin, &record, now()) {
                    tracing::warn!("recording the ipns put for {pin}: {e}");
                }
            }
            Ok(Err(e)) => tracing::warn!("ipns put for {pin} failed, will retry: {e}"),
            Err(_) => tracing::warn!("ipns put for {pin} timed out, will retry"),
        }
    });
}

/// The cached URLs that change when a pin gets a new head.
pub fn latest_urls(s: &AppState, pin: &str) -> Vec<String> {
    vec![s.url(&format!("/p/{pin}/raw")), s.url(&format!("/api/v1/pins/{pin}")), s.url(&format!("/api/v1/ipns/{pin}"))]
}

/// Every cached URL that serves one version's bytes: its permanent raw
/// link, its numbered raw link, and its version and content blocks.
pub fn version_urls(s: &AppState, pin: &str, v: &crate::db::VersionRow) -> Vec<String> {
    vec![
        s.url(&format!("/v/{}/raw", v.cid)),
        s.url(&format!("/p/{pin}/v/{}/raw", v.n)),
        s.url(&format!("/api/v1/blocks/{}", v.cid)),
        s.url(&format!("/api/v1/blocks/{}", v.content_cid)),
    ]
}

/// After a new head: purge the latest URLs and the superseded head block
/// (it holds the old wrapped keys, which must stop being served).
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
    let Some(vbytes) = &body.version else {
        return Err(ApiError::bad("a publish carries a version record; use /api/v1/revoke to revoke"));
    };
    // 1-2. Recompute every CID and verify every signature against the pin key.
    let head = verify_head_and_ipns(&body)?;
    let pin = head.pin;
    let version_cid = cids::cbor_cid(vbytes);
    let version: VersionRecord = verify::verify_version(&pin, &version_cid, vbytes)?;
    if head.record.head != version_cid {
        return Err(ApiError::bad("the head record does not point at this version"));
    }
    if version.uses_reserved() {
        return Err(ApiError::bad("origin and parents are reserved and must be null"));
    }
    // A single-file version carries its content; a repository version
    // names its root tree, whose blocks were staged (D79).
    let content: Option<&Vec<u8>> = match (version.is_tree(), &body.content) {
        (true, Some(_)) => return Err(ApiError::bad("a repository version carries no content: stage its blocks, then publish")),
        (true, None) => None,
        (false, Some(c)) => {
            verify::verify_content(&version, c)?;
            Some(c)
        }
        (false, None) => return Err(ApiError::bad("a single-file version carries its content")),
    };
    let content_cid = version.body_cid();
    if version.is_private() != head.record.is_private() {
        return Err(ApiError::bad("head and version disagree on privacy"));
    }
    if let (Some(e), Some(g)) = (&version.enc, head.record.generation) {
        if e.epoch != g {
            return Err(ApiError::bad("a new version must use the current epoch's content key"));
        }
    }
    if let (Some(c), false) = (content, version.is_private()) {
        verify::check_text(c)?;
    }
    if version.n > s.cfg.max_versions {
        return Err(ApiError::bad(format!("a pin can have at most {} versions", s.cfg.max_versions)));
    }
    // 4. Size cap (checked by verify_content), rate limits, denylist.
    limit_pin(&s, &pin)?;
    limit_pin_bytes(&s, &pin, size)?;
    let pin_s = pin.to_string();
    let (vs, cs, hs) = (version_cid.to_string(), content_cid.to_string(), head.cid.to_string());
    if s.db.denied(&[&pin_s, &vs, &cs, &hs])? {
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
        if r.version_cid == vs && r.head_cid == hs {
            // Posting the same records twice is a no-op.
            return Ok(published(&s, &pin_s, version.n, &vs, &cs, &hs, StatusCode::OK));
        }
        if version.n == 1 {
            return Err(ApiError::conflict("a pin with this key already exists", current(r)));
        }
        if version.n != r.latest_n + 1 || version.prev.map(|c| c.to_string()) != Some(r.version_cid.clone()) {
            return Err(ApiError::conflict("prev is not the current head; fetch it and rebase", current(r)));
        }
        if head.record.seq <= r.seq {
            return Err(ApiError::conflict("head seq must increase", current(r)));
        }
        if r.private != version.is_private() {
            return Err(ApiError::bad("a pin cannot change between public and private"));
        }
        if r.generation != head.record.generation {
            return Err(ApiError::bad("publishing cannot change the link generation; use revoke"));
        }
    } else if version.n != 1 {
        return Err(ApiError::not_found("pin"));
    } else if let (Some(used), false) = disk_status(&s) {
        tracing::warn!("disk {used:.1}% full: refusing new pins");
        return Err(ApiError::new(
            StatusCode::INSUFFICIENT_STORAGE,
            "instance_full",
            format!("this instance is not accepting new pins: its disk is over {}% full. Existing pins can still be updated.", s.cfg.disk_high_water_pct),
        ));
    }
    // The previous version: its commit is the parent of this one, and a
    // repository's Kubo pin moves from its root.
    let prev_row = match &row {
        Some(r) => s.db.version_by_cid(&r.version_cid)?,
        None => None,
    };
    let private = version.is_private();
    let parent_git = match (&row, private) {
        (Some(r), false) => {
            let b = s.store.get_block(&r.version_cid).await?.ok_or_else(|| ApiError::internal("previous version record missing"))?;
            let prev: VersionRecord = from_cbor_strict(&b)?;
            Some(prev.meta.as_ref().ok_or_else(|| ApiError::internal("public version without meta"))?.git.id20()?)
        }
        _ => None,
    };

    // The content check: a single-file version's git commit, or the
    // repository walk (only blocks the pin does not hold already).
    let records = (vbytes.len() + head.bytes.len()) as u64;
    let (walk, adds) = match content {
        Some(c) => {
            if let Some(m) = &version.meta {
                verify::check_single_file_git(&version, m, c, parent_git.as_ref())?;
            }
            let held = s.db.holds(&pin_s, &cs)?;
            let adds = repo::Adds {
                largest: c.len() as u64,
                files: 1,
                version_bytes: c.len() as u64,
                live: records + if held { 0 } else { c.len() as u64 },
            };
            (None, adds)
        }
        None => {
            let walk = repo::check_tree(&s, &pin_s, private, &content_cid).await?;
            if let Some(m) = &version.meta {
                let oid: [u8; 20] = walk.root.git.as_deref().and_then(|g| g.try_into().ok()).ok_or_else(|| ApiError::internal("public tree without git id"))?;
                verify::check_tree_git(&version, m, &oid, parent_git.as_ref())?;
            }
            let adds = repo::Adds {
                largest: walk.root.largest,
                files: walk.root.files,
                version_bytes: walk.root.bytes,
                live: records + walk.new.iter().map(|b| b.size).sum::<u64>(),
            };
            (Some(walk), adds)
        }
    };
    repo::enforce(&s, &pin_s, &adds)?;

    // 5. Blocks to the store, pinned in Kubo, IPNS published. The blocks'
    //    locks are held until the references are committed, so another
    //    pin's unpin cannot delete a shared block in between. A
    //    repository's new blocks are staged rows until the commit, which
    //    keeps them just as well.
    let block_locks = s.locks.lock_all([format!("cid:{cs}"), format!("cid:{vs}"), format!("cid:{hs}")]).await;
    match (content, &walk) {
        (Some(c), _) => put_block(&s, &content_cid, c).await?,
        (None, Some(w)) => {
            let prev_root = prev_row.as_ref().filter(|v| v.tree && !v.removed).map(|v| v.content_cid.clone());
            repo::kubo_tree(&s, w, &content_cid, prev_root.as_deref()).await?;
        }
        (None, None) => unreachable!(),
    }
    put_block(&s, &version_cid, vbytes).await?;
    put_block(&s, &head.cid, &head.bytes).await?;
    put_ipns(&s, &pin, &head.ipns).await?;

    // 6. Index.
    let t = now();
    let meta = version.meta.as_ref();
    {
        let mut c = s.db.conn();
        let tx = c.transaction().map_err(ApiError::internal)?;
        tx.execute(
            "INSERT INTO pins (id, private, seq, head_cid, version_cid, latest_n, generation, ipns, created, updated)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)
             ON CONFLICT(id) DO UPDATE SET seq = ?3, head_cid = ?4, version_cid = ?5, latest_n = ?6, ipns = ?8, updated = ?9, ipns_put = NULL",
            params![pin_s, private, head.record.seq, hs, vs, version.n, head.record.generation, head.ipns, t],
        )
        .map_err(ApiError::internal)?;
        tx.execute(
            "INSERT INTO versions (pin, n, cid, content_cid, created, title, mime, lang, tree, files, bytes)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                pin_s,
                version.n,
                vs,
                cs,
                version.created,
                meta.and_then(|m| m.title.clone()),
                meta.map(|m| m.mime.clone()),
                meta.and_then(|m| m.lang.clone()),
                walk.is_some(),
                adds.files,
                adds.version_bytes
            ],
        )
        .map_err(ApiError::internal)?;
        match (&walk, content) {
            (Some(w), _) => repo::hold_tree(&tx, &pin_s, private, &content_cid, w).map_err(ApiError::internal)?,
            (None, Some(c)) => {
                crate::db::hold(&tx, &pin_s, &cs, Some(c.len() as u64), true, 1).map_err(ApiError::internal)?;
            }
            (None, None) => unreachable!(),
        }
        crate::db::hold(&tx, &pin_s, &vs, Some(vbytes.len() as u64), false, 1).map_err(ApiError::internal)?;
        crate::db::hold(&tx, &pin_s, &hs, Some(head.bytes.len() as u64), false, 1).map_err(ApiError::internal)?;
        if let Some(r) = &row {
            unhold_record(&tx, &pin_s, &r.head_cid).map_err(ApiError::internal)?;
        }
        tx.commit().map_err(ApiError::internal)?;
    }
    drop(block_locks);
    drop(_pin_lock);
    announce(&s, &pin, &head.ipns);
    // The previous head record is superseded; stop hosting it.
    if row.is_some() {
        crate::gc::delete_freed(&s, 64).await?;
    }
    purge_head_change(&s, &pin_s, row.as_ref().map(|r| r.head_cid.as_str()));
    Ok(published(&s, &pin_s, version.n, &vs, &cs, &hs, if row.is_some() { StatusCode::OK } else { StatusCode::CREATED }))
}

fn published(s: &AppState, pin: &str, n: u64, version: &str, content: &str, head: &str, status: StatusCode) -> Response {
    let body = json!({
        "pin": pin, "n": n, "version": version, "content": content, "head": head,
        "links": links(s, pin, n, version),
    });
    (status, Json(body)).into_response()
}

pub async fn revoke(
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
    if body.content.is_some() || body.version.is_some() {
        return Err(ApiError::bad("a revoke carries only a head record and an IPNS record"));
    }
    let head = verify_head_and_ipns(&body)?;
    let pin_s = head.pin.to_string();
    limit_pin(&s, &head.pin)?;
    limit_pin_bytes(&s, &head.pin, size)?;
    let hs = head.cid.to_string();
    if s.db.denied(&[&pin_s, &hs, &head.record.head.to_string()])? {
        return Err(ApiError::denied());
    }
    let _pin_lock = s.locks.lock(format!("pin:{pin_s}")).await;
    let r = s.db.pin(&pin_s)?.ok_or_else(|| ApiError::not_found("pin"))?;
    if r.removed {
        return Err(ApiError::gone("this pin was removed by its author"));
    }
    if r.head_cid == hs {
        return Ok(Json(json!({ "pin": pin_s, "head": hs, "generation": r.generation })).into_response());
    }
    if !r.private {
        return Err(ApiError::bad("only private pins have share links to revoke"));
    }
    if head.record.head.to_string() != r.version_cid {
        return Err(ApiError::conflict("a revoke must keep the current version", current(&r)));
    }
    if head.record.seq <= r.seq {
        return Err(ApiError::conflict("head seq must increase", current(&r)));
    }
    let (Some(g), Some(old)) = (head.record.generation, r.generation) else {
        return Err(ApiError::bad("missing generation"));
    };
    if g <= old {
        return Err(ApiError::bad("a revoke must increase the generation"));
    }
    let block_lock = s.locks.lock(format!("cid:{hs}")).await;
    put_block(&s, &head.cid, &head.bytes).await?;
    put_ipns(&s, &head.pin, &head.ipns).await?;
    {
        let mut c = s.db.conn();
        let tx = c.transaction().map_err(ApiError::internal)?;
        tx.execute(
            "UPDATE pins SET seq = ?2, head_cid = ?3, generation = ?4, ipns = ?5, updated = ?6, ipns_put = NULL WHERE id = ?1",
            params![pin_s, head.record.seq, hs, g, head.ipns, now()],
        )
        .map_err(ApiError::internal)?;
        crate::db::hold(&tx, &pin_s, &hs, Some(head.bytes.len() as u64), false, 1).map_err(ApiError::internal)?;
        unhold_record(&tx, &pin_s, &r.head_cid).map_err(ApiError::internal)?;
        tx.commit().map_err(ApiError::internal)?;
    }
    drop(block_lock);
    drop(_pin_lock);
    announce(&s, &head.pin, &head.ipns);
    // Unpin the old head record: old share links stop working here.
    crate::gc::delete_freed(&s, 64).await?;
    purge_head_change(&s, &pin_s, Some(&r.head_cid));
    Ok(Json(json!({ "pin": pin_s, "head": hs, "generation": g })).into_response())
}

/// The unpin command before it named its instance (D70). Recognised only to
/// give older clients a clear error.
#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct LegacyCommand {
    schema: u64,
    op: String,
    #[serde(with = "serde_bytes")]
    pin: Vec<u8>,
    target: Option<kunai_core::cids::Cid>,
    ts: u64,
    #[serde(with = "serde_bytes", default, skip_serializing_if = "Vec::is_empty")]
    sig: Vec<u8>,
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
    let cmd: Command = match from_cbor_strict(&body.command) {
        Ok(c) => c,
        Err(_) if from_cbor_strict::<LegacyCommand>(&body.command).is_ok() => {
            return Err(ApiError::bad(
                "this unpin command does not name the instance it is for (an older kunai client). Update the client and try again",
            ));
        }
        Err(e) => return Err(e.into()),
    };
    let pin = cmd.verify_sig()?;
    if cmd.op != "unpin" {
        return Err(ApiError::bad("unknown operation"));
    }
    // Bound to this instance: a command seen here cannot be replayed at
    // another instance that holds the same pin (D70).
    let here = kunai_core::util::origin(&s.cfg.public_url).map_err(ApiError::internal)?;
    if kunai_core::util::origin(&cmd.origin).ok().as_deref() != Some(cmd.origin.as_str()) || cmd.origin != here {
        return Err(ApiError::bad(format!(
            "this unpin command was signed for {:?}, not for this instance ({here}). Sign it for this instance's URL",
            cmd.origin
        )));
    }
    if now().abs_diff(cmd.ts) > 300 {
        return Err(ApiError::bad("the command's timestamp must be within five minutes of the server's clock"));
    }
    limit_pin(&s, &pin)?;
    let pin_s = pin.to_string();
    let pin_lock = s.locks.lock(format!("pin:{pin_s}")).await;
    let r = s.db.pin(&pin_s)?.ok_or_else(|| ApiError::not_found("pin"))?;
    let mut purge = latest_urls(&s, &pin_s);
    // Repository roots whose Kubo pin goes, if no other live version uses them.
    let mut roots = vec![];
    match cmd.target {
        None => {
            // The whole pin: its blocks, the IPNS record, aliases and its
            // account link. A block goes only if no other pin holds it.
            // The release runs in bounded steps (see `gc`).
            for v in s.db.versions(&pin_s)? {
                purge.extend(version_urls(&s, &pin_s, &v));
                if v.tree && !v.removed {
                    roots.push(v.clone());
                }
            }
            purge.push(s.url(&format!("/api/v1/blocks/{}", r.head_cid)));
            s.store.delete_ipns(&pin_s).await?;
            {
                let mut c = s.db.conn();
                let tx = c.transaction().map_err(ApiError::internal)?;
                crate::db::enqueue(&tx, &pin_s, "*", "drop").map_err(ApiError::internal)?;
                tx.execute("INSERT OR IGNORE INTO gc_blocks (cid, direct) SELECT cid, 0 FROM staged WHERE pin = ?1", [&pin_s]).map_err(ApiError::internal)?;
                tx.execute("DELETE FROM staged WHERE pin = ?1", [&pin_s]).map_err(ApiError::internal)?;
                tx.execute("UPDATE versions SET removed = 1 WHERE pin = ?1", [&pin_s]).map_err(ApiError::internal)?;
                tx.execute("UPDATE pins SET removed = 1, updated = ?2 WHERE id = ?1", params![pin_s, now()]).map_err(ApiError::internal)?;
                tx.execute("DELETE FROM aliases WHERE pin = ?1", [&pin_s]).map_err(ApiError::internal)?;
                tx.execute("DELETE FROM claims WHERE pin = ?1", [&pin_s]).map_err(ApiError::internal)?;
                tx.commit().map_err(ApiError::internal)?;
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
                tx.commit().map_err(ApiError::internal)?;
                if v.tree {
                    roots.push(v.clone());
                }
            }
            purge.extend(version_urls(&s, &pin_s, &v));
        }
    }
    drop(pin_lock);
    if let Some(k) = &s.kubo {
        for v in roots {
            if !s.db.body_in_use(&v.content_cid, &v.cid)? {
                if let Err(e) = k.unpin_root(&v.content_cid).await {
                    tracing::warn!("kubo unpin {}: {e}", v.content_cid);
                }
            }
        }
    }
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

#[derive(serde::Deserialize)]
pub struct AliasReq {
    pin: String,
}

pub async fn create_alias(
    State(s): State<AppState>,
    headers: HeaderMap,
    addr: Option<Extension<ConnectInfo<SocketAddr>>>,
    Json(req): Json<AliasReq>,
) -> ApiResult<Response> {
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    limit_ip(&s, &ip)?;
    let pid = PinId::parse(&req.pin)?;
    limit_pin(&s, &pid)?;
    let pin = pid.to_string();
    let r = s.db.pin(&pin)?.filter(|r| !r.removed).ok_or_else(|| ApiError::not_found("pin"))?;
    if s.db.denied(&[&pin, &r.head_cid, &r.version_cid])? {
        return Err(ApiError::denied());
    }
    for _ in 0..10 {
        let b: [u8; 6] = kunai_core::keys::random_bytes();
        let alias = kunai_core::util::base36_encode(&b);
        let n = s
            .db
            .conn()
            .execute("INSERT OR IGNORE INTO aliases (alias, pin, created) VALUES (?1, ?2, ?3)", params![alias, pin, now()])
            .map_err(ApiError::internal)?;
        if n == 1 {
            return Ok((StatusCode::CREATED, Json(json!({ "alias": alias, "url": s.url(&format!("/s/{alias}")), "pin": pin }))).into_response());
        }
    }
    Err(ApiError::internal("could not allocate an alias"))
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
    // A denied version stays in the list (the chain is public) without its title.
    for v in versions.as_array_mut().into_iter().flatten() {
        let cids = [v["cid"].as_str().unwrap_or_default().to_string(), v["content_cid"].as_str().unwrap_or_default().to_string()];
        if s.db.denied(&[&cids[0], &cids[1]])? {
            v["title"] = Value::Null;
            v["denied"] = Value::Bool(true);
        }
    }
    let body = json!({
        "pin": r.id,
        "private": r.private,
        "removed": r.removed,
        "seq": r.seq,
        "head": r.head_cid,
        "version": r.version_cid,
        "latest": r.latest_n,
        "generation": r.generation,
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
    let ok = kubo != "down" && store == "ok";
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
    (status, Json(json!({ "ok": ok, "kubo": kubo, "blockstore": store, "ipns": ipns, "disk": disk }))).into_response()
}
