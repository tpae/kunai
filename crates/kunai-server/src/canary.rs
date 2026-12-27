//! The canary (D305): on a timer, this server does to itself what people do
//! with it, and looks at every answer. It publishes a small pin, reads it
//! through a share link and from the block address, re-keys it and unpins it.
//! Each run has a new key, which is nowhere but in memory, and takes away
//! all that it made. It counts against no limit and is in no list.
//!
//! Requests go through the whole of the server but its sockets. That
//! somebody outside can reach it is for a monitor outside to say.

use crate::api::now;
use crate::state::AppState;
use anyhow::{Context, Result, bail};
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use kunai_core::build::{self, Draft, Prepared};
use kunai_core::cids;
use kunai_core::grant::{self, Terms, Token};
use kunai_core::keys::Seed;
use kunai_core::pinid::PinId;
use kunai_core::verify::{self, PinState};
use serde_json::{Value, json};
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tower::ServiceExt;

/// The steps, in order.
pub const STEPS: [&str; 6] = ["publish", "share", "link", "block", "rekey", "unpin"];
/// How long one step may take.
const PATIENCE: Duration = Duration::from_secs(30);
/// Where the pin of a run that is under way is written down, so that the
/// next one can take away what a run that was cut short has left.
const LEFT: &str = "canary_pin";

/// Keys of limits that are never charged: the canary's address and pin.
#[derive(Default)]
pub struct Free(Mutex<Vec<String>>);

impl Free {
    pub fn has(&self, key: &str) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|k| k == key)
    }
    fn set(&self, keys: Vec<String>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = keys;
    }
}

/// What the last run found.
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub at: u64,
    /// The step that failed, and how.
    pub failed: Option<(&'static str, String)>,
    pub took: Vec<(&'static str, f64)>,
}

pub struct Canary {
    /// The address its requests come from. It is made up anew at each start
    /// and in a range that nothing on a network has (100::/8), so no client
    /// can pass for it.
    ip: IpAddr,
    pub free: Arc<Free>,
    last: Mutex<Option<Report>>,
    pub ok: AtomicU64,
    pub failed: AtomicU64,
    /// When all went well, in Unix seconds; 0 if never since the start.
    pub well_at: AtomicU64,
}

impl Default for Canary {
    fn default() -> Self {
        let r: [u8; 16] = Seed::generate().owner_key(0)[..16].try_into().unwrap_or_default();
        let mut a = u128::from_be_bytes(r);
        a = (a >> 8) | (1 << 120);
        Canary { ip: Ipv6Addr::from(a).into(), free: Default::default(), last: Default::default(), ok: 0.into(), failed: 0.into(), well_at: 0.into() }
    }
}

impl Canary {
    /// Whether this pin is the canary's.
    pub fn is(&self, pin: &str) -> bool {
        self.free.has(pin)
    }

    pub fn last(&self) -> Option<Report> {
        self.last.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn own(&self, pin: &str) {
        self.free.set(vec![crate::api::bucket_key(self.ip), pin.to_string()]);
    }
}

/// For the operator's `/healthz`.
pub fn status(s: &AppState) -> Value {
    if s.cfg.canary_secs == 0 {
        return json!("off");
    }
    match s.canary.last() {
        None => json!({ "ok": null }),
        Some(r) => json!({
            "ok": r.failed.is_none(),
            "at": r.at,
            "failed": r.failed.as_ref().map(|f| f.0),
            "why": r.failed.as_ref().map(|f| &f.1),
            "secs": r.took.iter().map(|(k, v)| (k.to_string(), json!(v))).collect::<serde_json::Map<_, _>>(),
        }),
    }
}

/// Run on the timer, if there is one.
pub fn spawn(s: &AppState) {
    if s.cfg.canary_secs == 0 {
        return;
    }
    let s = s.clone();
    tokio::spawn(async move {
        let every = Duration::from_secs(s.cfg.canary_secs);
        tokio::time::sleep(every.min(Duration::from_secs(10))).await;
        loop {
            run(&s).await;
            tokio::time::sleep(every).await;
        }
    });
}

/// One run.
pub async fn run(s: &AppState) -> Report {
    let mut r = Report { at: now(), ..Default::default() };
    let app = crate::router(s.clone());
    let seed = Seed::generate();
    let pin = seed.pin_key(0).pin_id();
    let mut c = Run { s, app, seed, pin, text: String::new(), held: None };
    c.text = format!("kunai canary {}\n", c.pin);
    if let Err(e) = c.sweep().await {
        r.failed = Some(("unpin", format!("what the last run left could not be removed: {e:#}")));
    }
    if r.failed.is_none() {
        s.canary.own(&c.pin.to_string());
        for step in STEPS {
            let t = Instant::now();
            let done = match tokio::time::timeout(PATIENCE, c.step(step)).await {
                Ok(d) => d,
                Err(_) => Err(anyhow::anyhow!("no answer within {} s", PATIENCE.as_secs())),
            };
            r.took.push((step, t.elapsed().as_secs_f64()));
            if let Err(e) = done {
                r.failed = Some((step, format!("{e:#}")));
                break;
            }
        }
        if let Err(e) = c.sweep().await {
            r.failed.get_or_insert(("unpin", format!("{e:#}")));
        }
    }
    s.canary.free.set(vec![]);
    match &r.failed {
        None => {
            s.canary.ok.fetch_add(1, Relaxed);
            s.canary.well_at.store(now(), Relaxed);
        }
        Some((step, why)) => {
            s.canary.failed.fetch_add(1, Relaxed);
            tracing::error!("the canary's step `{step}` failed: {why}");
        }
    }
    *s.canary.last.lock().unwrap_or_else(|e| e.into_inner()) = Some(r.clone());
    r
}

/// The pin as the last step left it.
struct Held {
    state: PinState,
    /// The sealed content.
    block: Vec<u8>,
    content: cids::Cid,
    ipns: Vec<u8>,
    link: Option<(Token, cids::Cid)>,
}

struct Run<'a> {
    s: &'a AppState,
    app: axum::Router,
    seed: Seed,
    pin: PinId,
    text: String,
    held: Option<Held>,
}

impl Run<'_> {
    async fn step(&mut self, step: &str) -> Result<()> {
        match step {
            "publish" => {
                self.s.db.set_meta(LEFT, &self.pin.to_string())?;
                let meta = kunai_core::lang::meta_for("text", None);
                let draft = Draft { text: self.text.as_bytes(), meta, findings: vec![] };
                let p = build::prepare_publish(&self.seed, 0, None, &draft, now())?;
                self.publish(p).await
            }
            "share" => self.share().await,
            "link" => {
                let token = self.token()?;
                self.reads(&token).await
            }
            "block" => self.block().await,
            "rekey" => {
                let old = self.token()?;
                let h = self.held.as_ref().context("nothing is published")?;
                let p = kunai_core::rekey::prepare_text(&self.seed, 0, &h.state, &h.block, &Default::default(), now())?;
                let (_, id) = h.link.clone().context("no link")?;
                if p.content_cid == h.content {
                    bail!("the content is under the same key as before");
                }
                let end = build::prepare_unshare(&self.seed, 0, &self.s.cfg.public_url, &id, now())?;
                self.post("/api/v1/grants/revoke", end.encode()).await?;
                self.publish(p).await?;
                self.gone(&format!("/s/{}", old.text())).await?;
                self.share().await?;
                let new = self.token()?;
                self.reads(&new).await
            }
            _ => {
                let link = self.token()?;
                let c = build::prepare_unpin(&self.seed, 0, &self.s.cfg.public_url, None, now())?;
                self.post("/api/v1/unpin", c.encode()).await?;
                self.gone(&format!("/s/{}", link.text())).await?;
                let content = self.held.as_ref().context("nothing is published")?.content;
                self.gone(&format!("/ipfs/{content}")).await
            }
        }
    }

    fn token(&self) -> Result<Token> {
        Ok(self.held.as_ref().and_then(|h| h.link.clone()).context("no link")?.0)
    }

    async fn ask(&self, method: &str, path: &str, body: Vec<u8>) -> Result<(StatusCode, bytes::Bytes)> {
        let mut req = Request::builder().method(method).uri(path).header("host", "canary").header("accept", "*/*").body(Body::from(body))?;
        req.extensions_mut().insert(ConnectInfo(SocketAddr::new(self.s.canary.ip, 0)));
        let r = match self.app.clone().oneshot(req).await {
            Ok(r) => r,
            Err(e) => match e {},
        };
        let status = r.status();
        Ok((status, axum::body::to_bytes(r.into_body(), 1 << 21).await?))
    }

    async fn post(&self, path: &str, body: Vec<u8>) -> Result<()> {
        let (code, b) = self.ask("POST", path, body).await?;
        if !code.is_success() {
            let v: Value = serde_json::from_slice(&b).unwrap_or_default();
            bail!("{path} answered {code} {}", v.get("error").and_then(|e| e.as_str()).unwrap_or_default());
        }
        Ok(())
    }

    /// An address that must not answer with content any more. The path of a
    /// link is not said: it holds the token.
    async fn gone(&self, path: &str) -> Result<()> {
        let (code, _) = self.ask("GET", path, vec![]).await?;
        if !matches!(code, StatusCode::NOT_FOUND | StatusCode::GONE) {
            bail!("{} still answers, with {code}", if path.starts_with("/s/") { "the old share link" } else { "the content's block" });
        }
        Ok(())
    }

    async fn publish(&mut self, p: Prepared) -> Result<()> {
        let head = verify::verify_head(&self.pin, &p.head_cid, &p.body.head)?;
        let state = PinState {
            pin: self.pin,
            seq: p.seq,
            head_record: p.head_cid,
            version: p.version_cid,
            latest_n: p.n,
            record: verify::verify_version(&self.pin, &p.version_cid, &p.body.version)?,
            schema: head.schema,
            names: head.names,
        };
        let block = p.body.content.clone().context("no content")?;
        self.post("/api/v1/publish", p.body.encode()).await?;
        self.held = Some(Held { state, block, content: p.content_cid, ipns: p.body.ipns, link: None });
        Ok(())
    }

    async fn share(&mut self) -> Result<()> {
        let h = self.held.as_ref().context("nothing is published")?;
        let (token, key) = (Token::generate(), self.seed.root_key(0, h.state.record.enc.epoch));
        let terms = Terms {
            key: &key,
            path: "",
            route: &[],
            version: None,
            follow: None,
            label: None,
            expires: Some(now() + 3600),
            window: None,
            fork: false,
            forked: None,
        };
        let g = grant::prepare_grant(&self.seed, 0, &self.s.cfg.public_url, &token, &terms, now())?;
        let id = cids::cbor_cid(&kunai_core::records::Signed::encode(&g));
        self.post("/api/v1/grants", grant::grant_body(&g).encode()).await?;
        if let Some(h) = &mut self.held {
            h.link = Some((token, id));
        }
        Ok(())
    }

    async fn reads(&self, t: &Token) -> Result<()> {
        let (code, b) = self.ask("GET", &format!("/s/{}", t.text()), vec![]).await?;
        if code != StatusCode::OK {
            bail!("the share link answered {code}");
        }
        if b != self.text.as_bytes() {
            bail!("the share link showed something else than was published");
        }
        Ok(())
    }

    /// The signed record of the version, the content, and the pin's record,
    /// as an IPFS node or a client gets them: from KUNAI_BLOCK_URL if there is one.
    async fn block(&self) -> Result<()> {
        let h = self.held.as_ref().context("nothing is published")?;
        for cid in [h.state.version, h.content] {
            let b = self.fetch(&format!("/ipfs/{cid}")).await?;
            cids::check(&cid, &b).map_err(|_| anyhow::anyhow!("the block address gave other bytes for {cid}"))?;
        }
        if self.fetch(&format!("/ipns/{}", self.pin)).await? != h.ipns {
            bail!("the block address gave another record for the pin");
        }
        Ok(())
    }

    async fn fetch(&self, path: &str) -> Result<bytes::Bytes> {
        let Some(at) = &self.s.cfg.block_url else {
            let (code, b) = self.ask("GET", path, vec![]).await?;
            if code != StatusCode::OK {
                bail!("{path} answered {code}");
            }
            return Ok(b);
        };
        let r = self.s.http.get(format!("{}{path}", at.trim_end_matches('/'))).send().await.context("the block address")?;
        if !r.status().is_success() {
            bail!("{at}{path} answered {}", r.status());
        }
        Ok(r.bytes().await?)
    }

    /// Take away every trace of the run that is written down.
    async fn sweep(&self) -> Result<()> {
        let s = self.s;
        let Some(pin) = s.db.meta(LEFT)?.filter(|p| !p.is_empty()) else { return Ok(()) };
        s.canary.own(&pin);
        let lock = s.locks.lock(format!("pin:{pin}")).await;
        if let Some(r) = s.db.pin(&pin)?.filter(|r| !r.removed) {
            let purge = crate::removal::pin(s, &r, crate::removal::By::Owner, "").await?.unwrap_or_default();
            drop(lock);
            crate::removal::finish(s, Some(&pin), &purge).await?;
        }
        // It never was: nothing can bring it back, its key is gone.
        s.store.delete_tombstone(&pin).await?;
        {
            let mut c = s.db.conn();
            let tx = c.transaction()?;
            for t in ["parents", "refs", "kept", "versions", "usage"] {
                tx.execute(&format!("DELETE FROM {t} WHERE pin = ?1"), [&pin])?;
            }
            tx.execute("DELETE FROM pins WHERE id = ?1", [&pin])?;
            tx.commit()?;
        }
        s.db.set_meta(LEFT, "")?;
        Ok(())
    }
}
