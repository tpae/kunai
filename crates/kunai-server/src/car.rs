//! One version as a CAR stream (SPEC "One-stream fetch", D112, D113).
//!
//! The stream holds the version record, then its tree blocks and chunk
//! lists from the root down, then its file blocks; each block once, every
//! parent before what it links to. It never follows `prev`. With
//! `?have=<version>` it leaves out what that version of the same pin holds
//! already, and finds that out by walking the two trees side by side, so
//! the work follows the difference and not the repository.
//!
//! `POST /api/v1/car` streams many versions of a history in one answer: every
//! block once, and for each version what none of its given versions holds
//! (D284). A walk through a history asks it for the records alone, or for
//! each record and root.
//!
//! The blocks are the stored ones: ciphertext, which does not shrink, so
//! the stream is not compressed, and no key is read here. A block on the
//! denylist is left out; a client that asks for it on its own is told why.

use crate::db::{PinRow, VersionRow};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use axum::body::Body;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures::StreamExt;
use kunai_core::car::{self, Links};
use kunai_core::cids::{self, Cid, RAW};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;

/// Blocks read ahead of the client, per stream: at most this many MiB.
const READ_AHEAD: usize = 16;
/// Version records read ahead of the version that is being sent.
const RECORDS_AHEAD: usize = 32;
/// The stream is sent in pieces of about this size.
const PIECE: usize = 128 << 10;

// ------------------------------------------------------------------ slots

/// Streams running now, in all and per client address.
pub struct Streams {
    max: usize,
    running: Arc<Mutex<HashMap<String, usize>>>,
}

/// One running stream; dropped when it ends.
pub struct Slot {
    running: Arc<Mutex<HashMap<String, usize>>>,
    ip: String,
}

impl Streams {
    pub fn new(max: usize) -> Self {
        Streams { max, running: Default::default() }
    }

    /// A slot for a stream to or from `ip`, or 503: every other way to
    /// move the same blocks still works, so clients use that at once.
    pub fn open(&self, ip: &str) -> ApiResult<Slot> {
        let mut m = self.running.lock().unwrap_or_else(|e| e.into_inner());
        let mine = m.get(ip).copied().unwrap_or(0);
        if m.values().sum::<usize>() >= self.max || mine >= self.max.div_ceil(4) {
            let mut e = ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "busy",
                "too many streams are running; fetch or send the blocks one request at a time, or try again",
            );
            e.retry_after = Some(5);
            return Err(e);
        }
        *m.entry(ip.to_string()).or_default() += 1;
        Ok(Slot { running: self.running.clone(), ip: ip.to_string() })
    }

    pub fn running(&self) -> usize {
        self.running.lock().unwrap_or_else(|e| e.into_inner()).values().sum()
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut m = self.running.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = m.get_mut(&self.ip) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.ip);
            }
        }
    }
}

// ------------------------------------------------------------------- body

/// A piece of the body, or why there is no more. An empty piece is the end:
/// the channel closing without it means the sender failed.
type Piece = Result<Vec<u8>, String>;

/// The response body. A stream that broke off ends with an error, so a
/// client never takes it for a whole one.
fn body(rx: mpsc::Receiver<Piece>) -> Body {
    Body::from_stream(futures::stream::unfold(Some(rx), |rx| async move {
        let mut rx = rx?;
        match rx.recv().await {
            Some(Ok(b)) if b.is_empty() => None,
            Some(Ok(b)) => Some((Ok(Bytes::from(b)), Some(rx))),
            Some(Err(e)) => {
                tracing::debug!("car stream: {e}");
                Some((Err(std::io::Error::other("the stream broke off")), None))
            }
            None => Some((Err(std::io::Error::other("the stream broke off")), None)),
        }
    }))
}

// ------------------------------------------------------------------- walk

/// Read blocks in parallel, in order, leaving out denied ones. A block no
/// longer stored comes as `None`.
fn read<'a>(s: &'a AppState, cids: &'a [Cid]) -> impl futures::Stream<Item = Result<(Cid, Option<Bytes>), String>> + 'a {
    // A few small files are read at once; many, or of a store elsewhere, by
    // several threads.
    let here = s.store.is_here() && cids.len() <= READ_AHEAD;
    futures::stream::iter(cids.iter().copied())
        .map(move |c| async move {
            let b = if here { s.store.block_here(&c) } else { s.store.get_block_near(&c.to_string()).await };
            Ok((c, b.map_err(|e| e.to_string())?))
        })
        .buffered(READ_AHEAD)
}

/// Collects blocks into pieces for the body. A client that takes nothing
/// for `idle` ends the stream.
struct Sink {
    tx: mpsc::Sender<Piece>,
    buf: Vec<u8>,
    idle: Duration,
}

impl Sink {
    async fn block(&mut self, cid: &Cid, b: &[u8]) -> Result<(), String> {
        car::put_block(&mut self.buf, cid, b);
        if self.buf.len() >= PIECE { self.flush().await } else { Ok(()) }
    }
    async fn flush(&mut self) -> Result<(), String> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let b = std::mem::replace(&mut self.buf, Vec::with_capacity(PIECE));
        match tokio::time::timeout(self.idle, self.tx.send(Ok(b))).await {
            Ok(r) => r.map_err(|_| "the client is gone".to_string()),
            Err(_) => Err("the client stopped reading".into()),
        }
    }
}

/// Take the CIDs not seen before out of `cids`, and drop the denied ones.
fn fresh(s: &AppState, cids: Vec<Cid>, seen: &mut HashSet<Cid>) -> Result<Vec<Cid>, String> {
    let new: Vec<Cid> = cids.into_iter().filter(|c| seen.insert(*c)).collect();
    let denied = s.db.denied_among(&new).map_err(|e| e.to_string())?;
    Ok(if denied.is_empty() { new } else { new.into_iter().filter(|c| !denied.contains(c)).collect() })
}

/// Blocks read for one stream and kept a moment: in a history the older side
/// of one version is the newer side of the next.
#[derive(Default)]
struct Near {
    kept: HashMap<Cid, Bytes>,
    size: usize,
}

/// Bytes [`Near`] keeps at most.
const NEAR: usize = 4 << 20;

impl Near {
    fn keep(&mut self, c: Cid, b: &Bytes) {
        if self.size + b.len() > NEAR {
            *self = Near::default();
        }
        if self.kept.insert(c, b.clone()).is_none() {
            self.size += b.len();
        }
    }

    /// The nodes `cids`, in order. A level of a tree is at most as large as
    /// one version's directories.
    async fn read(&mut self, s: &AppState, cids: &[Cid]) -> Result<Vec<(Cid, Option<Bytes>)>, String> {
        let missing: Vec<Cid> = cids.iter().copied().filter(|c| !self.kept.contains_key(c)).collect();
        let mut got: HashMap<Cid, Option<Bytes>> = cids.iter().filter_map(|c| Some((*c, Some(self.kept.get(c)?.clone())))).collect();
        let mut st = std::pin::pin!(read(s, &missing));
        while let Some(r) = st.next().await {
            let (c, b) = r?;
            if let Some(b) = &b {
                self.keep(c, b);
            }
            got.insert(c, b);
        }
        Ok(cids.iter().map(|c| (*c, got.get(c).cloned().flatten())).collect())
    }
}

/// Nodes of one level read at once.
const NODES: usize = 256;

/// Send every block under `root` that is not under one of `have`, and not
/// sent on this stream already (`seen`).
///
/// The two graphs are walked level by level. A CID both have at some level
/// is dropped from both, unread, so equal subtrees cost nothing. A subtree
/// that moved to another depth may be sent though the client has it, which
/// costs bytes and nothing else. The chunks of a file that changed are all
/// sent: what clients keep of a version is its files, not its blocks, and
/// a file is rebuilt from all its chunks.
async fn walk(s: &AppState, root: Cid, have: &[Cid], seen: &mut HashSet<Cid>, near: &mut Near, sink: &mut Sink) -> Result<(), String> {
    let mut old_seen: HashSet<Cid> = have.iter().copied().collect();
    let mut old: Vec<Cid> = have.to_vec();
    let mut leaves: Vec<Cid> = vec![];
    let mut level = vec![root];
    // Everything under a chunk list is sent, whatever the client has.
    let mut whole: HashSet<Cid> = HashSet::new();
    while !level.is_empty() {
        let here: HashSet<Cid> = level.iter().copied().collect();
        let level_new: Vec<Cid> = level.iter().copied().filter(|c| whole.contains(c) || !old_seen.contains(c)).collect();
        // The other version's next level, of the subtrees that differ.
        let open: Vec<Cid> = old.iter().copied().filter(|c| c.codec() != RAW && !here.contains(c)).collect();
        let mut old_next = vec![];
        for some in open.chunks(NODES) {
            for (c, b) in near.read(s, some).await? {
                let Some(b) = b else { continue };
                old_next.extend(car::links(&c, &b).map_err(|e| e.to_string())?.into_vec().into_iter().filter(|l| old_seen.insert(*l)));
            }
        }
        let (raw, nodes): (Vec<Cid>, Vec<Cid>) = level_new.into_iter().partition(|c| c.codec() == RAW);
        leaves.extend(raw);
        let nodes = fresh(s, nodes, seen)?;
        let mut next = vec![];
        for some in nodes.chunks(NODES) {
            for (c, b) in near.read(s, some).await? {
                let Some(b) = b else { continue };
                sink.block(&c, &b).await?;
                match car::links(&c, &b).map_err(|e| e.to_string())? {
                    Links::None => {}
                    Links::Tree(l) => next.extend(l),
                    Links::Chunks(l) => {
                        whole.extend(l.iter().copied());
                        next.extend(l);
                    }
                }
            }
        }
        level = next;
        old = old_next;
    }
    // A file may sit deeper in the other version than in this one.
    leaves.retain(|c| whole.contains(c) || !old_seen.contains(c));
    for some in leaves.chunks(1024) {
        let some = fresh(s, some.to_vec(), seen)?;
        let mut st = std::pin::pin!(read(s, &some));
        while let Some(r) = st.next().await {
            if let (c, Some(b)) = r? {
                sink.block(&c, &b).await?;
            }
        }
    }
    Ok(())
}

/// The body to leave out for `?have=`: the root or content of a version of
/// this pin. A version whose content its author removed cannot be compared
/// with, so everything is sent.
fn have_of(s: &AppState, pin: &PinRow, query: Option<&str>) -> ApiResult<Option<Cid>> {
    let Some(h) = crate::api::query_param(query, "have") else { return Ok(None) };
    let h = crate::api::canonical_cid(h).map_err(ApiError::plain)?.to_string();
    let v = s.db.version_by_cid(&h)?.filter(|v| v.pin == pin.id).ok_or_else(|| ApiError::not_found("the version in `have`").plain())?;
    if v.removed || s.db.denied(&[&v.cid, &v.content_cid])? {
        return Ok(None);
    }
    Ok(Some(cids::parse(&v.content_cid)?))
}

/// `GET /api/v1/car/<version>`. The caller has checked that the pin and
/// version are neither removed nor denied.
pub async fn serve(s: &AppState, pin: &PinRow, v: &VersionRow, query: Option<&str>, ip: &str) -> ApiResult<Response> {
    let have = have_of(s, pin, query)?;
    let version = cids::parse(&v.cid)?;
    let one = Part { version, body: cids::parse(&v.content_cid)?, have: have.into_iter().collect() };
    s.store.get_block(&v.cid).await?.ok_or_else(|| ApiError::internal("missing version record"))?;
    let mut r = stream(s, vec![one], Depth::All, ip)?;
    let h = r.headers_mut();
    h.insert(header::CONTENT_DISPOSITION, HeaderValue::from_str(&format!("attachment; filename=\"{version}.car\"")).map_err(ApiError::internal)?);
    // A purge cannot name every stream a block denied later is in.
    let cache = if query.is_some() { "no-store" } else { "private, no-cache" };
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    Ok(r)
}

// ---------------------------------------------------------- many versions

/// A version to send, and the bodies of the versions the client has.
struct Part {
    version: Cid,
    body: Cid,
    have: Vec<Cid>,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Depth {
    /// The records alone.
    Records,
    /// The records, and of each version its content or root tree.
    Tops,
    #[default]
    All,
}

/// Versions in one request.
pub const MAX_VERSIONS: usize = 256;
/// CIDs in one request: a version, and what the client has of its parents.
const MAX_CIDS: usize = 4096;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ask {
    /// Each a version, followed by versions of the same pin that the client
    /// has or gets on another stream.
    versions: Vec<Vec<String>>,
    #[serde(default)]
    send: Depth,
}

/// `POST /api/v1/car`. A version that is unknown, removed or denied is left
/// out, as a denied block is: asking for it alone says why. So is a `have`,
/// which costs bytes and nothing else.
pub fn serve_many(s: &AppState, ask: Ask, ip: &str) -> ApiResult<Response> {
    if ask.versions.is_empty()
        || ask.versions.len() > MAX_VERSIONS
        || ask.versions.iter().any(Vec::is_empty)
        || ask.versions.iter().map(Vec::len).sum::<usize>() > MAX_CIDS
    {
        return Err(ApiError::bad(format!("1 to {MAX_VERSIONS} versions, and {MAX_CIDS} CIDs at most")));
    }
    let mut pins: HashMap<String, bool> = HashMap::new();
    let mut known: HashMap<Cid, Option<VersionRow>> = HashMap::new();
    let mut find = |text: &str| -> ApiResult<Option<VersionRow>> {
        let c = crate::api::canonical_cid(text)?;
        if let Some(v) = known.get(&c) {
            return Ok(v.clone());
        }
        let mut v = s.db.version_by_cid(text)?.filter(|v| !v.removed);
        if let Some(x) = &v {
            let open = match pins.get(&x.pin) {
                Some(o) => *o,
                None => {
                    let o = s.db.pin(&x.pin)?.is_some_and(|p| !p.removed) && !s.db.denied(&[&x.pin])?;
                    pins.insert(x.pin.clone(), o);
                    o
                }
            };
            if !open || s.db.denied(&[&x.cid, &x.content_cid])? {
                v = None;
            }
        }
        known.insert(c, v.clone());
        Ok(v)
    };
    let mut parts = vec![];
    for some in &ask.versions {
        let Some((version, holds)) = some.split_first() else { continue };
        let v = find(version)?;
        let mut have = vec![];
        for h in holds {
            if let (Some(h), Some(v)) = (find(h)?, &v)
                && h.pin == v.pin
            {
                have.push(cids::parse(&h.content_cid)?);
            }
        }
        if let Some(v) = v {
            parts.push(Part { version: cids::parse(&v.cid)?, body: cids::parse(&v.content_cid)?, have });
        }
    }
    let mut r = stream(s, parts, ask.send, ip)?;
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(r)
}

fn stream(s: &AppState, parts: Vec<Part>, depth: Depth, ip: &str) -> ApiResult<Response> {
    let slot = s.streams.open(ip)?;
    let roots: Vec<Cid> = parts.iter().map(|p| p.version).collect();
    let (tx, rx) = mpsc::channel(8);
    let st = s.clone();
    // A stream reads a store on this disk itself, so it may not hold up the
    // threads that answer requests.
    let run = tokio::runtime::Handle::current();
    let here = s.store.is_here();
    let work = async move {
        let mut sink = Sink { tx: tx.clone(), buf: car::header(&roots), idle: Duration::from_secs(st.cfg.stream_idle_secs) };
        let r = async {
            let (mut seen, mut near) = (HashSet::new(), Near::default());
            if depth != Depth::All {
                let cids = parts.iter().flat_map(|p| [Some(p.version), (depth == Depth::Tops).then_some(p.body)]).flatten().collect();
                let cids = fresh(&st, cids, &mut seen)?;
                let mut got = std::pin::pin!(read(&st, &cids));
                while let Some(r) = got.next().await {
                    if let (c, Some(b)) = r? {
                        sink.block(&c, &b).await?;
                    }
                }
                return sink.flush().await;
            }
            // A record is an object of its own, and a small push has a pack of
            // its own. A store may be far away, and a history has thousands: the
            // next ones are asked for meanwhile. The root is read again by the
            // walk, from memory, as is all that lies in one pack with it.
            let ahead = if here { 1 } else { RECORDS_AHEAD };
            let mut records = std::pin::pin!(
                futures::stream::iter(parts.into_iter().filter(|p| seen.insert(p.version)).collect::<Vec<_>>())
                    .map(|p| {
                        let store = st.store.clone();
                        async move {
                            let (record, body) = (p.version.to_string(), p.body.to_string());
                            let (record, _) = tokio::join!(store.get_block(&record), async {
                                if !here {
                                    let _ = store.get_block_near(&body).await;
                                }
                            });
                            (record, p)
                        }
                    })
                    .buffered(ahead)
            );
            while let Some((record, p)) = records.next().await {
                let Some(record) = record.map_err(|e| e.to_string())? else { continue };
                sink.block(&p.version, &record).await?;
                walk(&st, p.body, &p.have, &mut seen, &mut near, &mut sink).await?;
            }
            sink.flush().await
        }
        .await;
        let _ = tokio::time::timeout(sink.idle, tx.send(r.map(|()| vec![]))).await;
        drop(slot);
    };
    if here {
        tokio::task::spawn_blocking(move || run.block_on(work));
    } else {
        tokio::spawn(work);
    }
    let mut r = body(rx).into_response();
    r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/vnd.ipld.car; version=1; order=unk; dups=n"));
    Ok(r)
}
