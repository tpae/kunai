//! Blocks that arrive before the version that names them.

use super::*;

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
pub(super) const MAX_ASIDE: u64 = 4 * kunai_core::names::MAX_PROOFS as u64;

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
pub(super) struct Stored {
    pub(super) blocks: usize,
    pub(super) bytes: u64,
    pub(super) expires: u64,
}

pub(super) fn staged_json(pin: &str, r: Stored) -> Response {
    Json(json!({ "pin": pin, "staged": r.blocks, "bytes": r.bytes, "expires": r.expires })).into_response()
}

/// Which of `cids` the pin neither holds nor has staged.
pub(super) fn fresh_for<'a>(s: &AppState, pin: &str, cids: impl Iterator<Item = &'a Cid>) -> ApiResult<HashSet<Cid>> {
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
pub(super) fn max_staged_blocks(p: &Plan) -> Option<u64> {
    Some(p.files_per_version?.saturating_mul(4).saturating_add(p.bytes_per_version.unwrap_or(1 << 40) / MAX_BLOCK as u64 + 1024))
}

/// Store blocks (checked against their CIDs by the caller) for the pin's
/// next publish, after its plan and the upload budgets. Only those in
/// `fresh` are written; the rest just have their expiry pushed back.
pub(super) async fn store_staged(s: &AppState, ip: &str, pin: &str, blocks: &[(Cid, Bytes)], fresh: &HashSet<Cid>) -> ApiResult<Stored> {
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
pub(super) async fn write_staged(s: &AppState, pin: &str, new: Vec<(Cid, Bytes)>, again: Vec<Cid>, bytes: u64) -> ApiResult<Stored> {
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
pub(super) fn has_room(s: &AppState, pin: &str, p: &PlanOf, blocks: u64, bytes: u64) -> ApiResult<()> {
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
pub(super) fn declared(s: &AppState, ip: &str, pin: &str, headers: &HeaderMap) -> ApiResult<()> {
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

pub(super) fn too_long() -> ApiError {
    ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large", format!("a staged stream holds at most {}", human(MAX_CAR_BYTES as u64)))
}

/// Blocks of a stream are stored in groups of at most this many, or this
/// many bytes: each group is one database transaction.
pub(super) const GROUP_BLOCKS: usize = 512;
pub(super) const GROUP_BYTES: usize = 16 << 20;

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
pub(super) struct Upload {
    pub(super) body: axum::body::BodyDataStream,
    pub(super) idle: std::time::Duration,
    pub(super) until: tokio::time::Instant,
    pub(super) wire: u64,
}

impl Upload {
    pub(super) async fn next(&mut self) -> ApiResult<Option<Bytes>> {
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

pub(super) async fn receive_car(s: &AppState, headers: &HeaderMap, addr: Option<Extension<ConnectInfo<SocketAddr>>>, body: &mut Upload) -> ApiResult<Response> {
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
pub(super) async fn store_group(s: &AppState, ip: &str, pin: &str, group: &mut Vec<(Cid, Bytes)>, fresh: &mut HashSet<Cid>, sum: &mut Stored) -> ApiResult<()> {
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
pub(super) fn take_upload(s: &AppState, ip: &str, pin: &str, p: &PlanOf, bytes: u64) -> ApiResult<()> {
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
