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

pub struct Inner {
    pub cfg: Config,
    pub db: Db,
    pub store: Store,
    pub kubo: Option<Kubo>,
    pub limits: Limits,
    /// Serializes writes so head checks and index updates cannot interleave.
    pub write_lock: tokio::sync::Mutex<()>,
    pub http: reqwest::Client,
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
        std::fs::create_dir_all(&cfg.data)?;
        let db = Db::open(&format!("{}/kunai.db", cfg.data))?;
        let store = Store::open(&cfg)?;
        let kubo = cfg.kubo_api.as_deref().map(|u| Kubo::new(u, cfg.kubo_offline));
        if kubo.is_none() {
            tracing::warn!("KUNAI_KUBO_API is not set: blocks are stored but not pinned on IPFS");
        }
        let limits = Limits {
            ip: Bucket::new(cfg.rate_ip_burst, cfg.rate_ip_per_min),
            pin: Bucket::new(cfg.rate_pin_burst, cfg.rate_pin_per_min),
        };
        Ok(AppState(Arc::new(Inner {
            cfg,
            db,
            store,
            kubo,
            limits,
            write_lock: tokio::sync::Mutex::new(()),
            http: reqwest::Client::builder().timeout(Duration::from_secs(30)).build()?,
        })))
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{}", self.cfg.public_url.trim_end_matches('/'), path)
    }

    /// Re-put every live pin's signed IPNS record. DHT nodes drop records
    /// after 48 hours whatever their validity says.
    pub async fn republish_all(&self) -> (usize, usize) {
        let Some(kubo) = &self.kubo else { return (0, 0) };
        let pins = match self.db.live_pins() {
            Ok(p) => p,
            Err(e) => {
                tracing::error!("republish: {e}");
                return (0, 0);
            }
        };
        let (mut ok, mut failed) = (0, 0);
        for p in pins {
            // A denied pin, or one whose head or latest version is denied,
            // is not announced again.
            if self.db.denied(&[&p.id, &p.head_cid, &p.version_cid]).unwrap_or(true) {
                continue;
            }
            match kubo.put_ipns(&p.id, &p.ipns).await {
                Ok(()) => ok += 1,
                Err(e) => {
                    failed += 1;
                    tracing::warn!("republish {}: {e}", p.id);
                }
            }
        }
        (ok, failed)
    }

    pub fn spawn_republisher(&self) {
        let s = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(60)).await;
            loop {
                let (ok, failed) = s.republish_all().await;
                tracing::info!("ipns republish: {ok} ok, {failed} failed");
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
        let (Some(zone), Some(token)) = (self.cfg.cf_zone.clone(), self.cfg.cf_token.clone()) else { return 0 };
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
        .route("/me", get(pages::me))
        .route("/static/{build}/{file}", get(pages::asset))
        .route("/static/{file}", get(pages::asset_unversioned))
        .route("/p/{pin}", get(serve::latest))
        .route("/p/{pin}/raw", get(serve::latest_raw))
        .route("/p/{pin}/v/{n}", get(serve::number))
        .route("/p/{pin}/v/{n}/raw", get(serve::number_raw))
        .route("/v/{cid}", get(serve::permanent))
        .route("/v/{cid}/raw", get(serve::permanent_raw))
        .route("/s/{alias}", get(serve::alias))
        .route("/api/v1/publish", post(api::publish))
        .route("/api/v1/revoke", post(api::revoke))
        .route("/api/v1/unpin", post(api::unpin))
        .route("/api/v1/alias", post(api::create_alias))
        .route("/api/v1/pins/{pin}", get(api::pin_info))
        .route("/api/v1/blocks/{cid}", get(api::block))
        .route("/api/v1/ipns/{pin}", get(api::ipns))
        .route("/api/v1/keychain", get(keychain::get).put(keychain::put))
        .route("/healthz", get(api::healthz))
        .layer(DefaultBodyLimit::max(kunai_core::wire::MAX_BODY))
        .layer(axum::middleware::from_fn(headers::security))
        .with_state(state)
}
