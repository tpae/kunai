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
    pub cfg: Config,
    pub db: Db,
    pub store: Store,
    pub kubo: Option<Kubo>,
    pub limits: Limits,
    pub plans: crate::plans::Plans,
    pub official: crate::official::Officials,
    /// Wakes the background garbage collector (see `gc`).
    pub gc_wake: tokio::sync::Notify,
    /// Wakes the worker on the Kubo queue (see `kubo_queue`).
    pub kubo_wake: tokio::sync::Notify,
    /// Held for reading by operations on Kubo's blocks and pins, for
    /// writing by a collection.
    pub kubo_ops: tokio::sync::RwLock<()>,
    /// Write locks per pin and per block (D65).
    pub locks: crate::locks::KeyedLocks,
    pub http: reqwest::Client,
    /// Requests by route, for `stats`.
    pub requests: crate::stats::Timings,
    /// CAR streams being served or received.
    pub streams: crate::car::Streams,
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
    pub async fn open(cfg: Config) -> anyhow::Result<Self> {
        // Unpin commands are signed for this origin (D70).
        kunai_core::util::origin(&cfg.public_url).map_err(|e| anyhow::anyhow!("KUNAI_PUBLIC_URL: {e}"))?;
        if cfg.kubo_gc_min_gap_secs * 2 > cfg.kubo_gc_ceiling_secs {
            anyhow::bail!(
                "KUNAI_KUBO_GC_CEILING_SECS ({}) must be at least twice KUNAI_KUBO_GC_MIN_GAP_SECS ({})",
                cfg.kubo_gc_ceiling_secs,
                cfg.kubo_gc_min_gap_secs
            );
        }
        std::fs::create_dir_all(&cfg.data)?;
        let db = Db::open(&format!("{}/kunai.db", cfg.data))?;
        let store = Store::open(&cfg)?;
        let kubo = cfg.kubo_api.as_deref().map(|u| Kubo::new(u, cfg.kubo_offline));
        if kubo.is_none() {
            tracing::warn!("KUNAI_KUBO_API is not set: blocks are stored but not pinned on IPFS");
        }
        let plans = crate::plans::Plans::load(cfg.plans.as_deref())?;
        let official = crate::official::Officials::load(cfg.official.as_deref())?;
        let limits = Limits {
            pin_upload: Default::default(),
            ip_upload: Bucket::new(cfg.rate_ip_upload_burst, cfg.rate_ip_upload_per_hour / 60.0),
            ip: Bucket::new(cfg.rate_ip_burst, cfg.rate_ip_per_min),
            pin: Bucket::new(cfg.rate_pin_burst, cfg.rate_pin_per_min),
            ip_bytes: Bucket::new(cfg.rate_ip_bytes_burst, cfg.rate_ip_bytes_per_min),
            pin_bytes: Bucket::new(cfg.rate_pin_bytes_burst, cfg.rate_pin_bytes_per_min),
        };
        let streams = crate::car::Streams::new(cfg.max_streams);
        let s = AppState(Arc::new(Inner {
            cfg,
            db,
            store,
            kubo,
            limits,
            plans,
            official,
            gc_wake: Default::default(),
            kubo_wake: Default::default(),
            kubo_ops: Default::default(),
            locks: Default::default(),
            http: reqwest::Client::builder().timeout(Duration::from_secs(30)).build()?,
            requests: Default::default(),
            streams,
        }));
        crate::gc::backfill_sizes(&s).await?;
        Ok(s)
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{}", self.cfg.public_url.trim_end_matches('/'), path)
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
        // A denied pin, or one whose head or latest version is denied, is
        // not announced again.
        let pins: Vec<_> = pins.into_iter().filter(|p| !self.db.denied(&[&p.id, &p.head_cid, &p.version_cid]).unwrap_or(true)).collect();
        let results: Vec<Outcome> = futures::stream::iter(pins)
            .map(|p| async move {
                match tokio::time::timeout(timeout, kubo.put_ipns(&p.id, &p.ipns)).await {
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
                }
            })
            .buffer_unordered(self.cfg.republish_concurrency.max(1))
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
        let meta = serde_json::json!({ "secs": secs, "finished": api::now(), "ok": r.ok, "failed": r.failed, "timed_out": r.timed_out, "over_budget": r.over_budget });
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

    /// Purge URLs from Cloudflare's cache, when configured, in the
    /// background. Best effort.
    pub fn purge(&self, urls: Vec<String>) {
        let s = self.clone();
        tokio::spawn(async move { s.purge_now(urls).await });
    }

    /// Purge and wait for Cloudflare's answers (for one-shot commands,
    /// which would otherwise exit before the purge is sent). Returns the
    /// number of failed requests; 0 when no zone is configured.
    pub async fn purge_now(&self, mut urls: Vec<String>) -> usize {
        let (Some(zone), Some(token)) = (self.cfg.cf_zone.clone(), self.cfg.cf_token.clone()) else {
            return 0;
        };
        urls.sort();
        urls.dedup();
        let mut failed = 0;
        for chunk in urls.chunks(30) {
            let r = self
                .http
                .post(format!("{}/client/v4/zones/{zone}/purge_cache", self.cfg.cf_api.trim_end_matches('/')))
                .bearer_auth(&token)
                .json(&serde_json::json!({ "files": chunk }))
                .send()
                .await;
            if let Err(e) = r.and_then(|r| r.error_for_status()) {
                failed += 1;
                tracing::warn!("cloudflare purge failed: {e}");
            }
        }
        failed
    }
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
        .route("/static/{build}/{file}", get(pages::asset))
        .route("/static/{file}", get(pages::asset_unversioned))
        .route("/p/{pin}", get(serve::latest))
        .route("/p/{pin}/raw", get(serve::latest_raw))
        .route("/p/{pin}/v/{n}", get(serve::number))
        .route("/p/{pin}/v/{n}/raw", get(serve::number_raw))
        .route("/v/{cid}", get(serve::permanent))
        .route("/v/{cid}/raw", get(serve::permanent_raw))
        .route("/s/{alias}", get(serve::alias))
        .route("/p/{pin}/files", get(serve::pin_paths::files))
        .route("/p/{pin}/files/{*path}", get(serve::pin_paths::files))
        .route("/p/{pin}/raw/{*path}", get(serve::pin_paths::raw))
        .route("/p/{pin}/ls", get(serve::pin_paths::ls))
        .route("/p/{pin}/ls/{*path}", get(serve::pin_paths::ls))
        .route("/p/{pin}/bundle", get(serve::pin_paths::bundle))
        .route("/p/{pin}/car", get(serve::pin_paths::car))
        .route("/p/{pin}/v/{n}/car", get(serve::pin_paths::car))
        .route("/v/{cid}/car", get(serve::pin_paths::car))
        .route("/p/{pin}/v/{n}/files", get(serve::pin_paths::files))
        .route("/p/{pin}/v/{n}/files/{*path}", get(serve::pin_paths::files))
        .route("/p/{pin}/v/{n}/raw/{*path}", get(serve::pin_paths::raw))
        .route("/p/{pin}/v/{n}/ls", get(serve::pin_paths::ls))
        .route("/p/{pin}/v/{n}/ls/{*path}", get(serve::pin_paths::ls))
        .route("/p/{pin}/v/{n}/bundle", get(serve::pin_paths::bundle))
        .route("/v/{cid}/files", get(serve::pin_paths::files))
        .route("/v/{cid}/files/{*path}", get(serve::pin_paths::files))
        .route("/v/{cid}/raw/{*path}", get(serve::pin_paths::raw))
        .route("/v/{cid}/ls", get(serve::pin_paths::ls))
        .route("/v/{cid}/ls/{*path}", get(serve::pin_paths::ls))
        .route("/v/{cid}/bundle", get(serve::pin_paths::bundle))
        .route("/api/v1/publish", post(api::publish))
        .route("/api/v1/revoke", post(api::revoke))
        .route("/api/v1/unpin", post(api::unpin))
        .route("/api/v1/alias", post(api::create_alias))
        .route("/api/v1/have", post(crate::repo::have))
        .route("/api/v1/claim", post(crate::repo::claim))
        .route("/api/v1/usage", post(crate::repo::usage))
        .route("/api/v1/pins/{pin}", get(api::pin_info))
        .route("/api/v1/blocks/{cid}", get(api::block))
        .route("/api/v1/ipns/{pin}", get(api::ipns))
        .route("/api/v1/keychain", get(keychain::get).put(keychain::put))
        .route("/healthz", get(api::healthz))
        .route("/api/v1/stats", get(crate::stats::get))
        .layer(DefaultBodyLimit::max(kunai_core::wire::MAX_BODY))
        // Staging batches are larger than any other request (D79).
        .route("/api/v1/stage", post(crate::repo::stage).layer(DefaultBodyLimit::max(kunai_core::wire::MAX_STAGE_BODY)))
        .route("/api/v1/publish/batch", post(api::publish_batch).layer(DefaultBodyLimit::max(kunai_core::wire::MAX_BATCH_BODY)))
        // Reads its body itself, with its own limits.
        .route(crate::repo::STAGE_CAR, post(crate::repo::stage_car))
        .layer(axum::middleware::from_fn_with_state(state.clone(), crate::stats::count))
        .layer(axum::middleware::from_fn(headers::security))
        .with_state(state)
}
