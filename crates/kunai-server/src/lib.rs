//! kunai-server: the HTTP API, pages, storage, Kubo client, IPNS
//! republisher and rate limits.
//!
//! The server never receives a seed or a signing key. Writes are
//! authenticated by the signed records alone. What it stores is ciphertext,
//! and it holds nothing that opens it. A share link's token reaches it only
//! in a request to that link's address, opens what the link covers in memory
//! for that request, and is never logged or stored.

// A stranger's request must never end in a panic: what could is an error
// here, and each exception says why it cannot happen (D243).
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::unreachable,
        clippy::todo,
        clippy::unimplemented,
        clippy::indexing_slicing,
        clippy::string_slice
    )
)]

pub mod admin;
pub mod api;
pub mod assets;
pub mod backup;
mod batch;
pub mod canary;
pub mod car;
pub mod check;
pub mod config;
pub mod db;
pub mod error;
pub mod fsck;
pub mod gateway;
pub mod gc;
pub mod grants;
pub mod guard;
pub mod headers;
pub mod keychain;
pub mod kubo;
pub mod kubo_queue;
pub mod layout;
pub mod limits;
pub mod link;
pub mod locks;
pub mod metrics;
pub mod moderation;
pub mod official;
pub mod operator;
pub mod packs;
pub mod pages;
pub mod plans;
pub mod policy;
pub mod purge;
pub mod removal;
pub mod repo;
pub mod reports;
pub mod sample;
pub mod serve;
pub mod stamps;
pub mod state;
pub mod stats;
pub mod steady;
pub mod store;
pub mod together;
pub mod waits;
pub mod work;

use std::sync::atomic::Ordering::Relaxed;

pub use config::Config;
pub use state::{AppState, router};

/// Run the server until the process is told to stop (SIGTERM or SIGINT; a
/// second one stops it at once).
pub async fn run(cfg: Config) -> anyhow::Result<()> {
    use tokio::signal::unix::{SignalKind, signal};
    check::or_stop(&cfg)?;
    std::fs::create_dir_all(&cfg.data)?;
    // Held until this process ends, however it ends.
    let _lock = state::serving(&cfg.data)?.ok_or_else(|| anyhow::anyhow!("another kunai-server serves {}", cfg.data))?;
    let (mut term, mut int) = (signal(SignalKind::terminate())?, signal(SignalKind::interrupt())?);
    let state = AppState::open_as(cfg.clone(), true).await?;
    backup::after_a_cut(&state).await?;
    let (tell, told) = tokio::sync::watch::channel(false);
    tokio::spawn(async move {
        for n in 0.. {
            tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }
            if n > 0 {
                tracing::warn!("told to stop again: stopping at once");
                std::process::exit(1);
            }
            tracing::info!("told to stop: finishing what is under way");
            let _ = tell.send(true);
        }
    });
    state.spawn_republisher();
    // The operator's address answers by the time the public one does.
    operator_address(&state).await?;
    let listener = tokio::net::TcpListener::bind(&cfg.bind).await.map_err(|e| anyhow::anyhow!("KUNAI_BIND {}: {e}", cfg.bind))?;
    tracing::info!("kunai listening on {} as {}", listener.local_addr()?, cfg.public_url);
    serve_until(listener, state, told).await
}

/// `serve_until` with no end, and the operator's address.
pub async fn serve(listener: tokio::net::TcpListener, state: AppState) -> anyhow::Result<()> {
    let (_never, told) = tokio::sync::watch::channel(false);
    operator_address(&state).await?;
    serve_until(listener, state, told).await
}

/// Serve `KUNAI_OPERATOR_BIND`, if it is set.
async fn operator_address(state: &AppState) -> anyhow::Result<()> {
    if let Some(at) = &state.cfg.operator_bind {
        let l = tokio::net::TcpListener::bind(at).await.map_err(|e| anyhow::anyhow!("KUNAI_OPERATOR_BIND {at}: {e}"))?;
        tracing::info!("the operator's address is {}", l.local_addr()?);
        let app = operator::router(state.clone());
        tokio::spawn(async move { axum::serve(l, app).await });
    }
    Ok(())
}

/// Until the server is told to stop.
async fn stopped(told: &mut tokio::sync::watch::Receiver<bool>) {
    if told.wait_for(|t| *t).await.is_err() {
        std::future::pending().await
    }
}

/// A connection that is open, for `metrics`.
struct Open(AppState);

impl Open {
    fn new(s: &AppState) -> Self {
        s.connections.fetch_add(1, Relaxed);
        Open(s.clone())
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        self.0.connections.fetch_sub(1, Relaxed);
    }
}

/// Serve HTTP on `listener`. Unlike `axum::serve` this sets limits for
/// clients that never finish: a header-read timeout (slowloris, and idle
/// connections), a total request timeout (slow bodies), an end to answers that
/// nobody reads, and a cap on open connections, in all and per address. It
/// speaks HTTP/1.1 alone: proxies speak it to what is behind them, and one
/// connection is then one request at a time (D240).
///
/// Once `told` is true it takes no more connections or requests, gives those
/// under way `shutdown_secs`, waits for writes that have begun, and returns.
/// What the background workers still have to do is in the index.
pub async fn serve_until(listener: tokio::net::TcpListener, state: AppState, mut told: tokio::sync::watch::Receiver<bool>) -> anyhow::Result<()> {
    use hyper::server::conn::http1::Builder;
    use hyper_util::rt::{TokioIo, TokioTimer};
    use hyper_util::service::TowerToHyperService;
    use std::time::Duration;
    use tower::ServiceExt;

    let cfg = state.cfg.clone();
    canary::spawn(&state);
    sample::spawn(&state);
    gc::spawn(&state);
    grants::spawn(&state);
    kubo_queue::spawn(&state);
    purge::spawn(&state);
    policy::spawn(&state);
    stamps::spawn(&state);
    removal::spawn_watch(&state);
    let total = Duration::from_secs(cfg.request_timeout_secs);
    // A request for a link may be held for so long before it is answered.
    let held = Duration::from_secs(cfg.wait_max);
    let app = router(state.clone()).layer(axum::middleware::from_fn(move |req: axum::extract::Request, next: axum::middleware::Next| async move {
        // An uploaded stream may take longer; it has limits of its own.
        if req.uri().path() == repo::STAGE_CAR {
            return next.run(req).await;
        }
        let link = ["/s/", "/api/v1/grants/"].iter().any(|p| req.uri().path().starts_with(p));
        let ours = ["/s/", "/api/"].iter().any(|p| req.uri().path().starts_with(p));
        let json = error::wants_json(req.headers());
        match tokio::time::timeout(if link { total + held } else { total }, next.run(req)).await {
            Ok(r) => r,
            Err(_) => {
                let r = axum::response::IntoResponse::into_response(axum::http::StatusCode::REQUEST_TIMEOUT);
                if ours { error::told(r, json) } else { r }
            }
        }
    }));
    let slots = std::sync::Arc::new(tokio::sync::Semaphore::new(cfg.max_connections));
    let of_one = cfg.max_connections_per_ip.unwrap_or(cfg.max_connections.div_ceil(4));
    let by_address = guard::Counts::default();
    let header_timeout = Duration::from_secs(cfg.header_timeout_secs);
    let idle = Duration::from_secs(cfg.stream_idle_secs.max(1));
    loop {
        let accepted = tokio::select! {
            a = listener.accept() => a,
            () = stopped(&mut told) => break,
        };
        let (sock, addr) = match accepted {
            Ok(c) => c,
            Err(e) => {
                // Out of file descriptors and similar: back off, keep serving.
                tracing::warn!("accept: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        // Send the last, short piece of an answer at once: held back, it waits
        // for the client's delayed acknowledgement, 40 ms on Linux.
        let _ = sock.set_nodelay(true);
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            state.connections_refused.fetch_add(1, Relaxed);
            drop(sock);
            continue;
        };
        let mine = match guard::connection_key(&state, addr.ip()).map(|k| by_address.take(k, of_one)) {
            Some(None) => {
                state.connections_refused.fetch_add(1, Relaxed);
                continue;
            }
            m => m,
        };
        let svc = app.clone().map_request(move |mut req: axum::http::Request<hyper::body::Incoming>| {
            req.extensions_mut().insert(axum::extract::ConnectInfo(addr));
            req
        });
        let (mut told, open) = (told.clone(), Open::new(&state));
        tokio::spawn(async move {
            let mut b = Builder::new();
            b.timer(TokioTimer::new()).header_read_timeout(header_timeout).max_buf_size(guard::READ_BUFFER);
            let mut conn = std::pin::pin!(b.serve_connection(TokioIo::new(guard::Stall::new(sock, idle)), TowerToHyperService::new(svc)));
            tokio::select! {
                _ = conn.as_mut() => {}
                () = stopped(&mut told) => {
                    conn.as_mut().graceful_shutdown();
                    let _ = conn.await;
                }
            }
            drop((slot, mine, open));
        });
    }
    drop(listener);
    state.waits.stop();
    let all = u32::try_from(cfg.max_connections).unwrap_or(u32::MAX);
    if tokio::time::timeout(Duration::from_secs(cfg.shutdown_secs), slots.acquire_many(all)).await.is_err() {
        tracing::warn!("{} connection(s) cut off after {} s", cfg.max_connections - slots.available_permits(), cfg.shutdown_secs);
    }
    // A write that has begun changes the store and then the index.
    if tokio::time::timeout(Duration::from_secs(10), state.writing.write()).await.is_err() {
        tracing::warn!("a write did not end: kunai-server fsck finds what it left");
    }
    grants::erase(&state.db);
    tracing::info!("stopped");
    Ok(())
}
