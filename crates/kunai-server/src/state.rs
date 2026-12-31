use crate::config::Config;
use crate::db::Db;
use crate::kubo::Kubo;
use crate::limits::{Bucket, Limits};
use crate::store::Store;
use crate::{api, headers, keychain, pages, serve};
use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::{get, post};
use std::sync::Arc;
use std::time::Duration;

/// One republish cycle.
#[derive(Debug, Default, Clone)]
pub struct RepublishReport {
    pub ok: usize,
    /// Failed or timed out.
    pub failed: usize,
    pub timed_out: usize,
    pub secs: f64,
    /// Longer than `republish_warn_secs`.
    pub over_budget: bool,
}

enum Outcome {
    Ok,
    Failed,
    TimedOut,
}

pub struct Inner {
    pub canary: crate::canary::Canary,
    pub sample: crate::sample::Sample,
    pub work: crate::work::Work,
    pub stamping: crate::stamps::Stamping,
    /// Requests held until a pin changes.
    pub waits: crate::waits::Waits,
    /// Keys unwrapped to answer a request for a share link.
    pub link_keys: std::sync::atomic::AtomicU64,
    pub cfg: Config,
    pub db: Db,
    pub store: Store,
    pub kubo: Option<Kubo>,
    pub limits: Limits,
    pub plans: crate::plans::Plans,
    pub official: crate::official::Officials,
    /// Wakes the background garbage collector (see `gc`).
    pub gc_wake: tokio::sync::Notify,
    /// Drawn by whoever waits for freed blocks to be deleted, and the last
    /// number that a complete pass over them covers (see `gc::run_inline`).
    pub gc_tickets: std::sync::atomic::AtomicU64,
    pub gc_swept: std::sync::atomic::AtomicU64,
    /// Wakes the worker on the Kubo queue (see `kubo_queue`).
    pub kubo_wake: tokio::sync::Notify,
    /// Wakes the worker on the purge queue (see `purge`).
    pub purge_wake: tokio::sync::Notify,
    /// The last public `/healthz`: when, up, accepting pins.
    pub health: tokio::sync::Mutex<Option<(std::time::Instant, bool, bool)>>,
    /// Write locks per pin and per block (D65).
    pub locks: crate::locks::KeyedLocks,
    pub http: reqwest::Client,
    /// Requests by route, for `stats`.
    pub requests: crate::stats::Requests,
    /// Requests refused by a limit, by the error's code.
    pub limit_hits: crate::stats::Named,
    /// Connections open now, and those refused since the start because there
    /// were too many.
    pub connections: std::sync::atomic::AtomicU64,
    pub connections_refused: std::sync::atomic::AtomicU64,
    pub traffic: crate::stats::Traffic,
    /// CAR streams being served or received.
    pub streams: crate::car::Streams,
    /// What uploaded streams may still hold, in KiB.
    pub upload_room: std::sync::Arc<tokio::sync::Semaphore>,
    /// Files and folders being read out through share links.
    pub link_streams: crate::car::Streams,
    /// Whose word about a client's address is believed.
    pub proxies: crate::guard::Proxies,
    /// What the bodies of requests may still take, in `guard::STEP`s, and what
    /// each address has of it.
    pub body_room: std::sync::Arc<tokio::sync::Semaphore>,
    pub body_counts: crate::guard::Counts,
    /// Held by what must not be cut short (see `AppState::whole`).
    pub writing: Arc<tokio::sync::RwLock<()>>,
}

#[derive(Clone)]
pub struct AppState(pub Arc<Inner>);

impl std::ops::Deref for AppState {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl AppState {
    /// Open the index and the store for a command, beside a running server or
    /// without one.
    pub async fn open(cfg: Config) -> anyhow::Result<Self> {
        Self::open_as(cfg, false).await
    }

    /// `alone`: the caller holds the lock of `serving`.
    pub async fn open_as(cfg: Config, alone: bool) -> anyhow::Result<Self> {
        // Unpin commands are signed for this origin (D70).
        kunai_core::util::origin(&cfg.public_url).map_err(|e| anyhow::anyhow!("KUNAI_PUBLIC_URL: {e}"))?;
        if let Some(u) = &cfg.block_url {
            check_block_url(u)?;
        }
        std::fs::create_dir_all(&cfg.data)?;
        let path = format!("{}/kunai.db", cfg.data);
        let old = crate::layout::index_is_old(&path)?;
        let store = Store::open(&cfg)?;
        let layout = store.layout().await?;
        // Old data is brought up to date by one process with nobody else at it.
        let mut lock = None;
        if (old || layout < crate::store::LAYOUT) && !alone {
            lock = serving(&cfg.data)?;
            if lock.is_none() {
                anyhow::bail!("the stored data is of an older version and a kunai-server is running on it: stop it, start the new one, then try again");
            }
        }
        let db = Db::open(&path)?;
        // An index that names pins beside a store with nothing in it: the
        // store is somewhere else. Taking it for a new one would hide that.
        if layout == 0 && db.conn().query_row("SELECT EXISTS (SELECT 1 FROM held)", [], |r| r.get::<_, bool>(0))? {
            anyhow::bail!(
                "the block store is empty, and the index in {} names blocks in it. Is the store's disk mounted, or its bucket the right one? \
                 If the blocks are lost, `kunai-server restore --force <backup>` brings them back",
                cfg.data
            );
        }
        if layout < crate::store::LAYOUT {
            crate::layout::migrate(&db, &store, layout).await?;
        }
        store.is_known();
        store.use_index(&db)?;
        drop(lock);
        let kubo = cfg.kubo_api.as_deref().map(|u| Kubo::new(u, cfg.kubo_offline));
        if kubo.is_none() {
            tracing::warn!("KUNAI_KUBO_API is not set: blocks are stored but not pinned on IPFS");
        }
        let plans = crate::plans::Plans::load(cfg.plans.as_deref())?;
        let official = crate::official::Officials::load(cfg.official.as_deref())?;
        let canary = crate::canary::Canary::default();
        let mut limits = Limits {
            pin_upload: Default::default(),
            ip_upload: Bucket::new(cfg.rate_ip_upload_burst, cfg.rate_ip_upload_per_hour / 60.0),
            ip: Bucket::new(cfg.rate_ip_burst, cfg.rate_ip_per_min),
            new_keychains: Bucket::new(cfg.rate_ip_new_keychains_per_day, cfg.rate_ip_new_keychains_per_day / 1440.0),
            pin: Bucket::new(cfg.rate_pin_burst, cfg.rate_pin_per_min),
            link: Bucket::new(cfg.rate_link_burst, cfg.rate_link_per_min),
            link_miss: Bucket::new(cfg.rate_link_miss_burst, cfg.rate_link_miss_per_min),
            ip_bytes: Bucket::new(cfg.rate_ip_bytes_burst, cfg.rate_ip_bytes_per_min),
            pin_bytes: Bucket::new(cfg.rate_pin_bytes_burst, cfg.rate_pin_bytes_per_min),
            unclaimed_pins: plans.unclaimed.pins_per_address_per_day.map(Bucket::daily),
            unclaimed_bytes: plans.unclaimed.bytes_per_address_per_day.map(Bucket::daily),
            new_accounts: plans.unclaimed.accounts_per_address_per_day.map(Bucket::daily),
            reports: Bucket::new(cfg.rate_reports_per_hour, cfg.rate_reports_per_hour / 60.0),
            stamp_ip: Bucket::new(cfg.rate_ip_stamps_per_hour, cfg.rate_ip_stamps_per_hour / 60.0),
            stamp_pin: Bucket::new(cfg.rate_pin_stamps_per_hour, cfg.rate_pin_stamps_per_hour / 60.0),
        };
        limits.spare(&canary.free);
        let proxies = crate::guard::Proxies::new(&cfg)?;
        let body_room = std::sync::Arc::new(tokio::sync::Semaphore::new(cfg.body_buffer_mib.max(1) as usize * (1 << 20) / crate::guard::STEP));
        let (streams, link_streams) = (crate::car::Streams::new(cfg.max_streams), crate::car::Streams::new(cfg.max_streams));
        let upload_room = std::sync::Arc::new(tokio::sync::Semaphore::new(cfg.upload_buffer_mib.max(1) as usize * 1024));
        let stamping = crate::stamps::Stamping::new(&cfg)?;
        let s = AppState(Arc::new(Inner {
            stamping,
            cfg,
            db,
            store,
            kubo,
            limits,
            plans,
            official,
            gc_wake: Default::default(),
            gc_tickets: Default::default(),
            gc_swept: Default::default(),
            kubo_wake: Default::default(),
            purge_wake: Default::default(),
            health: Default::default(),
            locks: Default::default(),
            http: reqwest::Client::builder().timeout(Duration::from_secs(30)).build()?,
            requests: Default::default(),
            limit_hits: Default::default(),
            connections: Default::default(),
            connections_refused: Default::default(),
            traffic: Default::default(),
            streams,
            upload_room,
            link_streams,
            proxies,
            body_room,
            body_counts: Default::default(),
            writing: Default::default(),
            canary,
            sample: Default::default(),
            work: Default::default(),
            waits: Default::default(),
            link_keys: Default::default(),
        }));
        crate::kubo_queue::trim_all(&s)?;
        Ok(s)
    }

    /// Run a write to its end whatever happens to the request it is for: a
    /// client that hangs up, or a time limit, must not leave the store changed
    /// and the index not. A server that stops waits for these.
    pub async fn whole<T: Send + 'static>(&self, f: impl Future<Output = T> + Send + 'static) -> T {
        let held = self.writing.clone().read_owned().await;
        let t = tokio::spawn(async move {
            let r = f.await;
            drop(held);
            r
        });
        match t.await {
            Ok(r) => r,
            // It is never cancelled: it panicked, and `guard::catch` answers.
            Err(e) => match e.try_into_panic() {
                Ok(p) => std::panic::resume_unwind(p),
                Err(_) => std::future::pending().await,
            },
        }
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{}", self.cfg.public_url.trim_end_matches('/'), path)
    }

    /// The address clients read blocks from, without a trailing slash.
    pub fn block_base(&self) -> &str {
        self.cfg.block_url.as_deref().unwrap_or(&self.cfg.public_url).trim_end_matches('/')
    }

    /// Every URL a block may be cached under: at the block address, and at
    /// this server if that is another.
    pub fn block_urls(&self, cid: &str) -> Vec<String> {
        let mut bases = vec![self.block_base(), self.cfg.public_url.trim_end_matches('/')];
        bases.dedup();
        bases.iter().flat_map(|b| [format!("{b}/ipfs/{cid}"), format!("{b}/ipfs/{cid}?format=raw")]).collect()
    }

    /// Re-put every live pin's signed IPNS record. DHT nodes drop records
    /// after 48 hours whatever their validity says, so a cycle must finish
    /// well within that. Puts run `republish_concurrency` at a time, each
    /// bounded by `republish_put_timeout_secs`, stalest first; a successful
    /// put is recorded per pin and the cycle's numbers in `meta`.
    pub async fn republish_all(&self) -> RepublishReport {
        use futures::StreamExt;
        let Some(kubo) = &self.kubo else {
            return RepublishReport::default();
        };
        let started = std::time::Instant::now();
        let pins = match self.db.pins_to_republish() {
            Ok(p) => p,
            Err(e) => {
                tracing::error!("republish: {e}");
                return RepublishReport::default();
            }
        };
        let timeout = Duration::from_secs(self.cfg.republish_put_timeout_secs);
        let results: Vec<Outcome> = futures::stream::iter(pins)
            .map(|id| async move {
                // As it is now, and not as it was when the cycle began. A
                // denied pin, or one whose head or latest version is denied, is
                // not announced again.
                let p = match self.db.pin(&id) {
                    Ok(Some(p)) if !p.removed && !self.db.denied(&[&p.id, &p.head_cid, &p.version_cid]).unwrap_or(true) => p,
                    _ => return None,
                };
                Some(match tokio::time::timeout(timeout, kubo.put_ipns(&p.id, &p.ipns)).await {
                    Ok(Ok(())) => {
                        if let Err(e) = self.db.ipns_put_ok(&p.id, &p.ipns, api::now()) {
                            tracing::warn!("republish {}: recording the put: {e}", p.id);
                        }
                        Outcome::Ok
                    }
                    Ok(Err(e)) => {
                        tracing::warn!("republish {}: {e}", p.id);
                        Outcome::Failed
                    }
                    Err(_) => {
                        tracing::warn!("republish {}: timed out after {}s", p.id, timeout.as_secs());
                        Outcome::TimedOut
                    }
                })
            })
            .buffer_unordered(self.cfg.republish_concurrency.max(1))
            .filter_map(std::future::ready)
            .collect()
            .await;
        let secs = started.elapsed().as_secs_f64();
        let ok = results.iter().filter(|o| matches!(o, Outcome::Ok)).count();
        let timed_out = results.iter().filter(|o| matches!(o, Outcome::TimedOut)).count();
        let r = RepublishReport { ok, failed: results.len() - ok, timed_out, secs, over_budget: secs > self.cfg.republish_warn_secs as f64 };
        if r.over_budget {
            tracing::warn!(
                "ipns republish cycle took {secs:.0}s, over {}s (half the DHT's 48-hour record expiry): raise KUNAI_REPUBLISH_CONCURRENCY",
                self.cfg.republish_warn_secs
            );
        }
        let meta =
            serde_json::json!({ "secs": secs, "finished": api::now(), "ok": r.ok, "failed": r.failed, "timed_out": r.timed_out, "over_budget": r.over_budget });
        if let Err(e) = self.db.set_meta("republish_last_cycle", &meta.to_string()) {
            tracing::warn!("republish: recording the cycle: {e}");
        }
        r
    }

    pub fn spawn_republisher(&self) {
        let s = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(60)).await;
            loop {
                let r = s.republish_all().await;
                tracing::info!("ipns republish: {} ok, {} failed ({} timed out) in {:.0}s", r.ok, r.failed, r.timed_out, r.secs);
                tokio::time::sleep(Duration::from_secs(s.cfg.republish_secs)).await;
            }
        });
    }
}

/// Take the lock that a serving process holds on its data directory. `None`:
/// another one has it.
pub fn serving(data: &str) -> anyhow::Result<Option<std::fs::File>> {
    let f = std::fs::OpenOptions::new().create(true).append(true).open(format!("{data}/serving.lock"))?;
    match f.try_lock() {
        Ok(()) => Ok(Some(f)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
    }
}

/// A block address is an origin: IPFS clients ask for `/ipfs/<cid>` there,
/// and an announced address has no place for a path.
pub fn check_block_url(u: &str) -> anyhow::Result<()> {
    let ok = kunai_core::util::origin(u).is_ok() && u.trim_end_matches('/').split_once("://").is_some_and(|(_, r)| !r.contains(['/', '?', '#']));
    if !ok {
        anyhow::bail!("KUNAI_BLOCK_URL: {u:?} must be an address like https://blocks.example, with no path");
    }
    Ok(())
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(pages::editor))
        .route("/pins", get(pages::pins))
        .route("/me", get(pages::me))
        .route("/signin", get(pages::signin))
        .route("/plans", get(pages::plans))
        .route("/welcome", get(pages::guide))
        .route("/cli", get(pages::guide))
        .route("/about", get(pages::guide))
        .route("/welcome.md", get(pages::guide_text))
        .route("/cli.md", get(pages::guide_text))
        .route("/about.md", get(pages::guide_text))
        .route("/llms.txt", get(crate::assets::llms))
        .route("/sitemap.xml", get(pages::sitemap))
        .route("/favicon.ico", get(crate::assets::favicon))
        .route("/static/{build}/{file}", get(crate::assets::versioned))
        .route("/static/{file}", get(crate::assets::unversioned))
        .route("/robots.txt", get(crate::assets::robots))
        .route("/agents.txt", get(crate::assets::agents))
        .route("/agents/skill.md", get(crate::assets::skill))
        .route("/p/{*rest}", get(serve::private))
        .route("/v/{*rest}", get(serve::private))
        .route("/s/{*rest}", get(crate::link::serve))
        .route("/report", get(crate::reports::form).post(crate::reports::submit_form))
        .route("/api/v1/reports", post(crate::reports::submit))
        .route("/api/v1/grants", post(crate::grants::create))
        .route("/api/v1/grants/list", post(crate::grants::list))
        .route("/api/v1/grants/revoke", post(crate::grants::revoke))
        .route("/api/v1/grants/{lookup}", get(crate::grants::lookup))
        .route("/api/v1/grants/{lookup}/after/{seq}", get(crate::grants::after))
        .route("/api/v1/grants/{lookup}/proof/{version}", get(crate::grants::proof))
        .route("/api/v1/aside", post(crate::repo::aside))
        .route("/api/v1/proofs", post(crate::stamps::upload))
        .route("/api/v1/proofs/stamp", post(crate::stamps::stamp))
        .route("/api/v1/proofs/get", post(crate::stamps::get))
        .route("/api/v1/proofs/list", post(crate::stamps::list))
        .route("/api/v1/proofs/{version}", get(crate::stamps::closed))
        .route("/api/v1/publish", post(api::publish))
        .route("/api/v1/unpin", post(api::unpin))
        .route("/api/v1/prune", post(api::prune))
        .route("/api/v1/have", post(crate::repo::have))
        .route("/api/v1/claim", post(crate::repo::claim))
        .route("/api/v1/usage", post(crate::repo::usage))
        .route("/api/v1/pins/{pin}", get(api::pin_info))
        .route("/ipfs/{*rest}", get(crate::gateway::ipfs))
        .route("/ipns/{pin}", get(crate::gateway::ipns))
        .route("/api/v1/car/{cid}", get(api::car))
        .route("/api/v1/car", post(api::cars))
        .route("/api/v1/blocks", post(crate::gateway::blocks))
        .route("/api/v1/ipns/{pin}", get(api::ipns))
        .route("/api/v1/keychain", get(keychain::get).put(keychain::put))
        .route("/api/v1/passkeys", post(keychain::list))
        .route("/api/v1/passkeys/add", post(keychain::add))
        .route("/api/v1/passkeys/remove", post(keychain::remove))
        .route("/healthz", get(crate::operator::public_healthz))
        .route("/api/v1/stats", get(crate::stats::get))
        .layer(DefaultBodyLimit::max(kunai_core::wire::MAX_BODY))
        // Staging batches are larger than any other request (D79).
        .route("/api/v1/stage", post(crate::repo::stage).layer(DefaultBodyLimit::max(kunai_core::wire::MAX_STAGE_BODY)))
        .route("/api/v1/publish/batch", post(api::publish_batch).layer(DefaultBodyLimit::max(kunai_core::wire::MAX_BATCH_BODY)))
        // Reads its body itself, with its own limits.
        .route(crate::repo::STAGE_CAR, post(crate::repo::stage_car))
        .layer(axum::middleware::from_fn(crate::guard::catch))
        .layer(axum::middleware::from_fn_with_state(state.clone(), crate::guard::bodies))
        // Inside the counting, so that what an error says is counted as sent.
        .layer(axum::middleware::from_fn(crate::error::tell))
        .layer(axum::middleware::from_fn_with_state(state.clone(), crate::stats::count))
        .layer(axum::middleware::from_fn(crate::guard::heads))
        .layer(axum::middleware::from_fn_with_state(std::sync::Arc::new(headers::Addresses::new(&state)), headers::security))
        .with_state(state)
}
