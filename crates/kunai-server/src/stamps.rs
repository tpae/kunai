//! Timestamps of versions: OpenTimestamps proofs, by the version's CID (D364
//! to D370; the format is `kunai_core::ots`).
//!
//! An owner uploads a proof, or asks the instance to have a version stamped.
//! Then the instance sends a value that hides the version (`ots::Asked`) to the
//! calendars of its configuration, and that is all that a calendar gets. It
//! asks them again, with longer and longer pauses, until Bitcoin has confirmed it, and
//! says that a proof is complete once two sources of block headers agree that
//! the block is as the proof has it.
//!
//! Whether a version has a proof tells that it was shared, and when. So the
//! instance says it to those who have a link that shows the version, and to
//! the pin's key, and to nobody else (D373).
//!
//! None of that is what a reader relies on: `kunai proof` checks the proof
//! from the version's CID to the block header, and does not ask here for one.

use crate::api::{client_ip, limit_ip, limit_pin, now};
use crate::db::Db;
use crate::error::{ApiError, ApiResult};
use crate::repo::signed_command;
use crate::state::AppState;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use futures::future::join_all;
use kunai_core::cids::{self, Cid};
use kunai_core::ots::{self, Answer, Asked, Calendars, Existed, Header, Proof, ProofError};
use kunai_core::wire::{CommandBody, ProofBody, batch_target};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::time::Duration;

/// How long one server may take to answer.
const PATIENCE: Duration = Duration::from_secs(10);
/// The longest pause between two questions about one proof.
const LONGEST: u64 = 86_400;
/// After so many the instance asks no more by itself: about two months.
const TRIES: u32 = 60;

/// The other servers this instance speaks to about timestamps, from its
/// configuration and from nowhere else.
pub struct Stamping {
    pub calendars: Calendars,
    sources: Vec<String>,
    node: Option<String>,
    http: reqwest::Client,
}

impl Stamping {
    pub fn new(cfg: &crate::Config) -> anyhow::Result<Self> {
        let named = |k: &'static str| move |e: String| anyhow::anyhow!("{k}: {e}");
        let node = cfg.bitcoin_node.clone().filter(|n| !n.is_empty());
        // One that redirects would choose whom this instance asks.
        let http = reqwest::Client::builder().timeout(PATIENCE).redirect(reqwest::redirect::Policy::none()).build()?;
        Ok(Stamping {
            calendars: Calendars::parse(&cfg.calendars).map_err(named("KUNAI_CALENDARS"))?,
            sources: ots::sources(&cfg.bitcoin_sources, node.is_some()).map_err(named("KUNAI_BITCOIN_SOURCES"))?,
            node,
            http,
        })
    }

    async fn read(&self, rq: reqwest::RequestBuilder) -> Result<Vec<u8>, String> {
        // Without the address: a node's may hold a password.
        let said = |e: reqwest::Error| if e.is_timeout() { "no answer in time".into() } else { e.without_url().to_string() };
        let mut r = rq.send().await.map_err(said)?;
        if r.status() != StatusCode::OK {
            return Err(format!("it answered {}", r.status().as_u16()));
        }
        let mut out = vec![];
        while let Some(b) = r.chunk().await.map_err(said)? {
            out.extend_from_slice(&b);
            if out.len() > ots::MAX_ANSWER {
                return Err("its answer is too large".into());
            }
        }
        Ok(out)
    }

    /// One calendar about one value: `ask` is the request.
    async fn answer(&self, ask: reqwest::RequestBuilder, value: &[u8]) -> Result<Answer, String> {
        let b = self.read(ask.header(header::ACCEPT, ots::MIME)).await?;
        let a = Answer::decode(value, &b).map_err(|e| e.to_string())?;
        a.check_calendars(&self.calendars).map_err(|e| e.to_string())?;
        Ok(a)
    }

    /// A proof by the calendars that answer, and which did not and why.
    async fn begin(&self, version: &Cid) -> Result<(Option<Proof>, Vec<(String, String)>), ProofError> {
        let asked = &Asked::new(version)?;
        let all = join_all(self.calendars.list().iter().map(|c| async move {
            let ask = self.http.post(format!("{c}/digest")).body(asked.value().to_vec());
            (c.clone(), self.answer(ask, asked.value()).await.and_then(|a| Proof::begin(asked, a).map_err(|e| e.to_string())))
        }))
        .await;
        let (mut proof, mut failed): (Option<Proof>, _) = (None, vec![]);
        for (c, r) in all {
            match (r, &mut proof) {
                (Ok(p), None) => proof = Some(p),
                (Ok(p), Some(all)) => all.join(p)?,
                (Err(e), _) => failed.push((c, e)),
            }
        }
        Ok((proof, failed))
    }

    /// Ask the calendars that a pending proof names, as far as they are on
    /// the list, whether they have more now.
    async fn complete(&self, p: &mut Proof) {
        let asked = p.pending();
        let all = join_all(asked.iter().filter_map(|(url, value)| Some((self.calendars.listed(url)?, value))).map(|(c, value)| async move {
            let hex: String = value.iter().map(|b| format!("{b:02x}")).collect();
            self.answer(self.http.get(format!("{c}/timestamp/{hex}")), value).await
        }))
        .await;
        for a in all.into_iter().flatten() {
            p.add(a);
        }
    }

    async fn explorer(&self, at: &str, height: u64) -> Result<Header, String> {
        let text = |b: Vec<u8>| String::from_utf8(b).unwrap_or_default().trim().to_string();
        let hash = text(self.read(self.http.get(format!("{at}/block-height/{height}"))).await?);
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("it gave no block hash".into());
        }
        let raw = text(self.read(self.http.get(format!("{at}/block/{hash}/header"))).await?);
        Header::parse(&hash, &raw).map_err(|e| format!("it gave {e}"))
    }

    async fn node(&self, at: &str, height: u64) -> Result<Header, String> {
        let call = |method: &'static str, params: Value| async move {
            let b = self.read(self.http.post(at).json(&json!({ "jsonrpc": "1.0", "id": "kunai", "method": method, "params": params }))).await?;
            let v: Value = serde_json::from_slice(&b).map_err(|_| "it gave no JSON".to_string())?;
            v.get("result").and_then(Value::as_str).map(String::from).ok_or_else(|| "it does not have the block".to_string())
        };
        let hash = call("getblockhash", json!([height])).await?;
        let raw = call("getblockheader", json!([hash, false])).await?;
        Header::parse(&hash, &raw).map_err(|e| format!("it gave {e}"))
    }

    /// The header that the sources agree on.
    async fn header(&self, height: u64) -> Result<Header, ProofError> {
        let explorers = self.sources.iter().map(|at| async move { (ots::host_of(at).to_string(), self.explorer(at, height).await) });
        let node = async {
            match &self.node {
                Some(at) => Some(("the node".to_string(), self.node(at, height).await)),
                None => None,
            }
        };
        let (mut said, node) = tokio::join!(join_all(explorers), node);
        said.extend(node);
        ots::agreed(height, &said)
    }

    /// What a proof shows, once it names a block.
    async fn check(&self, p: &Proof) -> Result<Option<Existed>, ProofError> {
        let Some((height, _)) = p.blocks().into_iter().next() else { return Ok(None) };
        let h = self.header(height).await;
        p.check(|_| h)
    }
}

impl From<ProofError> for ApiError {
    fn from(e: ProofError) -> Self {
        let mut a = ApiError::new(StatusCode::BAD_REQUEST, e.code(), e.to_string());
        if let ProofError::Disagree { .. } | ProofError::Few { .. } = e {
            a.status = StatusCode::BAD_GATEWAY;
        }
        a
    }
}

// ---------------------------------------------------------------- the index

/// What this instance says of a version's proof.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Shown {
    #[default]
    None,
    /// A calendar has promised, or Bitcoin has it and it is not checked yet.
    Pending,
    Complete(Existed),
}

impl Shown {
    fn of(height: Option<u64>, time: Option<u64>) -> Self {
        match (height, time) {
            (Some(block), Some(time)) => Shown::Complete(Existed { block, time }),
            _ => Shown::Pending,
        }
    }
    pub fn word(&self) -> &'static str {
        match self {
            Shown::None => "none",
            Shown::Pending => "pending",
            Shown::Complete(_) => "complete",
        }
    }
    /// The `Kunai-Timestamp` header.
    pub fn header(&self) -> String {
        match self {
            Shown::Complete(e) => format!("complete; block={}; time={}", e.block, e.time),
            s => s.word().into(),
        }
    }
    /// For a tag: what an answer that shows this depends on.
    pub fn tag(&self) -> String {
        match self {
            Shown::None => String::new(),
            Shown::Pending => "-pending".into(),
            Shown::Complete(e) => format!("-{}", e.block),
        }
    }
    pub fn json(&self) -> Value {
        match self {
            Shown::Complete(e) => json!({ "state": self.word(), "block": e.block, "time": e.time }),
            s => json!({ "state": s.word(), "block": null, "time": null }),
        }
    }
}

pub fn shown(c: &Connection, version: &str) -> rusqlite::Result<Shown> {
    let r = c.prepare_cached("SELECT height, time FROM proofs WHERE version = ?1")?.query_row([version], |r| Ok(Shown::of(r.get(0)?, r.get(1)?)));
    Ok(r.optional()?.unwrap_or_default())
}

/// The proofs of a pin or of a version go with it.
pub fn delete_of_pin(c: &Connection, pin: &str) -> rusqlite::Result<usize> {
    c.execute("DELETE FROM proofs WHERE pin = ?1", [pin])
}

pub fn delete_of_version(c: &Connection, cid: &str) -> rusqlite::Result<usize> {
    c.execute("DELETE FROM proofs WHERE version = ?1", [cid])
}

fn stored(db: &Db, version: &Cid) -> ApiResult<Option<(Proof, Shown)>> {
    let row = db
        .read()
        .prepare_cached("SELECT proof, height, time FROM proofs WHERE version = ?1")?
        .query_row([version.to_string()], |r| Ok((r.get::<_, Vec<u8>>(0)?, Shown::of(r.get(1)?, r.get(2)?))))
        .optional()?;
    row.map(|(b, s)| Ok((Proof::decode(version, &b).map_err(ApiError::internal)?, s))).transpose()
}

/// Keep a proof, unless its version is gone by now. `false`: it is.
fn keep(s: &AppState, pin: &str, version: &Cid, p: &Proof, shown: Shown) -> ApiResult<bool> {
    let (height, time) = match shown {
        Shown::Complete(e) => (Some(e.block), Some(e.time)),
        _ => (None, None),
    };
    // One that names a block and could not be checked is looked at soon.
    let next = height.is_none().then(|| now() + s.cfg.stamp_pause_secs);
    let n = s.db.conn().execute(
        "INSERT INTO proofs (version, pin, proof, height, time, attempts, next, created)
         SELECT cid, pin, ?3, ?4, ?5, 0, ?6, ?7 FROM versions WHERE cid = ?1 AND pin = ?2 AND removed = 0
         ON CONFLICT (version) DO UPDATE SET proof = ?3, height = ?4, time = ?5, attempts = 0, next = ?6",
        params![version.to_string(), pin, p.encode(), height, time, next, now()],
    )?;
    s.waits.wake(pin);
    Ok(n > 0)
}

// ---------------------------------------------------------------------- API

type Addr = Option<Extension<ConnectInfo<SocketAddr>>>;

/// A version that this pin has and that may be read.
fn of_pin(s: &AppState, pin: &str, version: &Cid) -> ApiResult<()> {
    let v = s.db.version_by_cid(&version.to_string())?.filter(|v| v.pin == pin).ok_or_else(|| ApiError::not_found("version"))?;
    if s.db.denied(&[pin, &v.cid, &v.content_cid])? {
        return Err(ApiError::denied());
    }
    if v.removed { Err(ApiError::removed("version", v.by_instance)) } else { Ok(()) }
}

fn limit(s: &AppState, ip: &str, pin: &str) -> ApiResult<()> {
    let slow = |w| ApiError::too_many("rate_limited", "too many timestamps for now: stamp the versions that matter, not each one", w);
    s.limits.stamp_ip.peek(ip).map_err(slow)?;
    s.limits.stamp_pin.take(pin).map_err(slow)?;
    s.limits.stamp_ip.take(ip).map_err(slow)
}

fn answer(status: StatusCode, version: &Cid, p: &Proof, shown: Shown, failed: &[(String, String)]) -> Response {
    let mut v = shown.json();
    if let Some(o) = v.as_object_mut() {
        o.insert("version".into(), version.to_string().into());
        o.insert("calendars".into(), p.calendars().into());
        o.insert("failed".into(), failed.iter().map(|(c, why)| json!({ "calendar": c, "why": why })).collect());
    }
    no_store((status, Json(v)).into_response())
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// `POST /api/v1/proofs/stamp`: the owner asks this instance to have a
/// version stamped. One that has a proof is not sent again.
pub async fn stamp(State(s): State<AppState>, headers: HeaderMap, addr: Addr, body: Bytes) -> ApiResult<Response> {
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    limit_ip(&s, &ip)?;
    let (pin, cmd) = signed_command(&s, &CommandBody::decode(&body)?.command, "stamp")?;
    limit_pin(&s, &pin)?;
    let (pin, version) = (pin.to_string(), cmd.target.ok_or_else(|| ApiError::bad("name the version to stamp"))?);
    let _one = s.locks.lock(format!("proof:{version}")).await;
    of_pin(&s, &pin, &version)?;
    if let Some((p, shown)) = stored(&s.db, &version)? {
        // One that the instance has given up is asked about again.
        s.db.conn()
            .execute("UPDATE proofs SET next = ?2, attempts = 0 WHERE version = ?1 AND height IS NULL AND next IS NULL", params![version.to_string(), now()])?;
        return Ok(answer(StatusCode::OK, &version, &p, shown, &[]));
    }
    if s.stamping.calendars.off() {
        return Err(ApiError::new(StatusCode::NOT_IMPLEMENTED, "stamping_off", "this instance asks no calendars: use kunai stamp"));
    }
    limit(&s, &ip, &pin)?;
    let (p, failed) = s.stamping.begin(&version).await?;
    for (c, why) in &failed {
        tracing::warn!("timestamps: {c}: {why}");
    }
    let Some(p) = p else {
        let mut e = ApiError::new(StatusCode::BAD_GATEWAY, "calendars_unavailable", "no calendar answered; the version is not stamped. Try again later");
        e.retry_after = Some(60);
        return Err(e);
    };
    if !keep(&s, &pin, &version, &p, Shown::Pending)? {
        return Err(ApiError::removed("version", false));
    }
    Ok(answer(StatusCode::CREATED, &version, &p, Shown::Pending, &failed))
}

/// `POST /api/v1/proofs`: a proof from the owner's machine. It is added to
/// what there is for the version.
pub async fn upload(State(s): State<AppState>, headers: HeaderMap, addr: Addr, body: Bytes) -> ApiResult<Response> {
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    limit_ip(&s, &ip)?;
    let body = ProofBody::decode(&body)?;
    let (pin, cmd) = signed_command(&s, &body.command, "proof")?;
    limit_pin(&s, &pin)?;
    if cmd.target != Some(batch_target(&[body.version, cids::raw_cid(&body.proof)])) {
        return Err(ApiError::bad("the command is not for this version and this proof"));
    }
    let (pin, version) = (pin.to_string(), body.version);
    of_pin(&s, &pin, &version)?;
    let mut p = Proof::decode(&version, &body.proof)?;
    p.check_calendars(&s.stamping.calendars)?;
    limit(&s, &ip, &pin)?;
    let _one = s.locks.lock(format!("proof:{version}")).await;
    let mut before = Shown::None;
    if let Some((old, shown)) = stored(&s.db, &version)? {
        before = shown;
        p.join(old)?;
    }
    let shown = match (before, p.blocks().first()) {
        (Shown::Complete(e), Some((h, _))) if *h == e.block => before,
        _ => match s.stamping.check(&p).await {
            Ok(Some(e)) => Shown::Complete(e),
            Ok(None) => Shown::Pending,
            Err(e @ ProofError::Mismatch(_)) => return Err(e.into()),
            // Not the proof's fault: it is kept, and looked at again.
            Err(e) => {
                tracing::warn!("timestamps: {e}");
                Shown::Pending
            }
        },
    };
    if !keep(&s, &pin, &version, &p, shown)? {
        return Err(ApiError::removed("version", false));
    }
    Ok(answer(StatusCode::OK, &version, &p, shown, &[]))
}

pub fn none() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "no_proof", "this version has no timestamp. Its owner can make one with kunai stamp")
}

/// The proof of a version as a file.
pub fn file(s: &AppState, version: &str) -> ApiResult<Response> {
    let row =
        s.db.read()
            .prepare_cached("SELECT proof, height, time FROM proofs WHERE version = ?1")?
            .query_row([version], |r| Ok((r.get::<_, Vec<u8>>(0)?, Shown::of(r.get(1)?, r.get(2)?))))
            .optional()?;
    let (bytes, shown) = row.ok_or_else(none)?;
    let mut r = no_store(bytes.into_response());
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ots::MIME));
    h.insert(header::CONTENT_DISPOSITION, crate::headers::plain(&format!("attachment; filename=\"{version}.ots\"")));
    h.insert(HEADER, crate::headers::plain(&shown.header()));
    Ok(r)
}

pub const HEADER: &str = "kunai-timestamp";

/// `GET /api/v1/proofs/<anything>`: where session 14 served proofs to whoever
/// knew a version. It looks nothing up, so it says the same of each.
pub async fn closed() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "no_proof", "a timestamp is given to who has a share link, and to the pin's owner")
}

/// `POST /api/v1/proofs/get`: a version's proof, for the pin's key.
pub async fn get(State(s): State<AppState>, headers: HeaderMap, addr: Addr, body: Bytes) -> ApiResult<Response> {
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    limit_ip(&s, &ip)?;
    let (pin, cmd) = signed_command(&s, &CommandBody::decode(&body)?.command, "proof-get")?;
    let version = cmd.target.ok_or_else(|| ApiError::bad("name the version whose proof to give"))?;
    of_pin(&s, &pin.to_string(), &version)?;
    file(&s, &version.to_string())
}

/// `POST /api/v1/proofs/list`: what this instance says of each version of a
/// pin that has a proof, for the pin's key.
pub async fn list(State(s): State<AppState>, headers: HeaderMap, addr: Addr, body: Bytes) -> ApiResult<Response> {
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    limit_ip(&s, &ip)?;
    let (pin, _) = signed_command(&s, &CommandBody::decode(&body)?.command, "proofs")?;
    let c = s.db.read();
    let mut q = c.prepare_cached("SELECT version, height, time FROM proofs WHERE pin = ?1 ORDER BY version")?;
    let all = q.query_map([pin.to_string()], |r| Ok((r.get::<_, String>(0)?, Shown::of(r.get(1)?, r.get(2)?).json())))?;
    let all: serde_json::Map<String, Value> = all.collect::<rusqlite::Result<_>>()?;
    Ok(no_store(Json(json!({ "pin": pin.to_string(), "proofs": all })).into_response()))
}

// ----------------------------------------------------------------- the timer

/// Look at one proof that is due.
async fn again(s: &AppState, pin: &str, version: &Cid) -> ApiResult<()> {
    let _one = s.locks.lock(format!("proof:{version}")).await;
    let Some((mut p, Shown::Pending)) = stored(&s.db, version)? else { return Ok(()) };
    let before = p.clone();
    if p.blocks().is_empty() {
        s.stamping.complete(&mut p).await;
    }
    match s.stamping.check(&p).await {
        Ok(Some(e)) => {
            keep(s, pin, version, &p, Shown::Complete(e))?;
            return Ok(());
        }
        Ok(None) => {}
        Err(e @ ProofError::Mismatch(_)) if p == before => {
            // It says something that is not so, and there is nothing to wait for.
            tracing::warn!("timestamps: {e}; the proof is dropped");
            delete_of_version(&s.db.conn(), &version.to_string())?;
            return Ok(());
        }
        // A calendar said something wrong: what it said is not kept.
        Err(e @ ProofError::Mismatch(_)) => {
            tracing::warn!("timestamps: {e}");
            p = before;
        }
        Err(e) => tracing::warn!("timestamps: {e}"),
    }
    let c = s.db.conn();
    let v = version.to_string();
    let tries: u32 = c.query_row("SELECT attempts FROM proofs WHERE version = ?1", [&v], |r| r.get(0)).optional()?.unwrap_or(0) + 1;
    let pause = s.cfg.stamp_pause_secs.saturating_mul(1 << tries.min(20)).min(LONGEST);
    let next = (tries < TRIES).then(|| now() + pause);
    c.execute("UPDATE proofs SET proof = ?2, attempts = ?3, next = ?4 WHERE version = ?1", params![v, p.encode(), tries, next])?;
    Ok(())
}

async fn due(s: &AppState) -> ApiResult<()> {
    let rows: Vec<(String, String)> =
        s.db.read()
            .prepare_cached("SELECT pin, version FROM proofs WHERE next <= ?1 ORDER BY next LIMIT 16")?
            .query_map([now()], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
    for (pin, version) in rows {
        again(s, &pin, &cids::parse(&version)?).await?;
    }
    Ok(())
}

/// Complete what is pending, for as long as the server runs.
pub fn spawn(s: &AppState) {
    let s = s.clone();
    tokio::spawn(async move {
        loop {
            if let Err(e) = due(&s).await {
                tracing::warn!("timestamps: {}", e.message);
            }
            tokio::time::sleep(Duration::from_secs(s.cfg.stamp_pause_secs.clamp(1, 30))).await;
        }
    });
}
