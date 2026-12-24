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
pub mod car;
pub mod config;
pub mod db;
pub mod error;
pub mod gateway;
pub mod gc;
pub mod grants;
pub mod guard;
pub mod headers;
pub mod keychain;
pub mod kubo;
pub mod kubo_queue;
pub mod limits;
pub mod link;
pub mod locks;
pub mod moderation;
pub mod official;
pub mod operator;
pub mod pages;
pub mod plans;
pub mod policy;
pub mod purge;
pub mod removal;
pub mod repo;
pub mod reports;
pub mod serve;
pub mod state;
pub mod stats;
pub mod store;

pub use config::Config;
pub use state::{AppState, router};

/// Run the server until the process is stopped.
pub async fn run(cfg: Config) -> anyhow::Result<()> {
    let state = AppState::open(cfg.clone()).await?;
    // Held until this process ends, however it ends.
    let _lock = state::serving(&cfg.data)?.ok_or_else(|| anyhow::anyhow!("another kunai-server serves {}", cfg.data))?;
    state.spawn_republisher();
    let listener = tokio::net::TcpListener::bind(&cfg.bind).await?;
    tracing::info!("kunai listening on {} as {}", listener.local_addr()?, cfg.public_url);
    serve(listener, state).await
}

/// Serve HTTP on `listener`. Unlike `axum::serve` this sets limits for
/// clients that never finish: a header-read timeout (slowloris, and idle
/// connections), a total request timeout (slow bodies), an end to answers that
/// nobody reads, and a cap on open connections, in all and per address. It
/// speaks HTTP/1.1 alone: proxies speak it to what is behind them, and one
/// connection is then one request at a time (D240).
pub async fn serve(listener: tokio::net::TcpListener, state: AppState) -> anyhow::Result<()> {
    use hyper::server::conn::http1::Builder;
    use hyper_util::rt::{TokioIo, TokioTimer};
    use hyper_util::service::TowerToHyperService;
    use std::time::Duration;
    use tower::ServiceExt;

    let cfg = state.cfg.clone();
    gc::spawn(&state);
    grants::spawn(&state);
    kubo_queue::spawn(&state);
    purge::spawn(&state);
    policy::spawn(&state);
    removal::spawn_watch(&state);
    if let Some(at) = &cfg.operator_bind {
        let l = tokio::net::TcpListener::bind(at).await.map_err(|e| anyhow::anyhow!("KUNAI_OPERATOR_BIND {at}: {e}"))?;
        tracing::info!("the operator's address is {}", l.local_addr()?);
        let app = operator::router(state.clone());
        tokio::spawn(async move { axum::serve(l, app).await });
    }
    let total = Duration::from_secs(cfg.request_timeout_secs);
    let app = router(state.clone()).layer(axum::middleware::from_fn(move |req: axum::extract::Request, next: axum::middleware::Next| async move {
        // An uploaded stream may take longer; it has limits of its own.
        if req.uri().path() == repo::STAGE_CAR {
            return next.run(req).await;
        }
        match tokio::time::timeout(total, next.run(req)).await {
            Ok(r) => r,
            Err(_) => axum::response::IntoResponse::into_response(axum::http::StatusCode::REQUEST_TIMEOUT),
        }
    }));
    let slots = std::sync::Arc::new(tokio::sync::Semaphore::new(cfg.max_connections));
    let of_one = cfg.max_connections_per_ip.unwrap_or(cfg.max_connections.div_ceil(4));
    let by_address = guard::Counts::default();
    let header_timeout = Duration::from_secs(cfg.header_timeout_secs);
    let idle = Duration::from_secs(cfg.stream_idle_secs.max(1));
    loop {
        let (sock, addr) = match listener.accept().await {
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
            drop(sock);
            continue;
        };
        let mine = match guard::connection_key(&state, addr.ip()).map(|k| by_address.take(k, of_one)) {
            Some(None) => continue,
            m => m,
        };
        let svc = app.clone().map_request(move |mut req: axum::http::Request<hyper::body::Incoming>| {
            req.extensions_mut().insert(axum::extract::ConnectInfo(addr));
            req
        });
        tokio::spawn(async move {
            let mut b = Builder::new();
            b.timer(TokioTimer::new()).header_read_timeout(header_timeout);
            let _ = b.serve_connection(TokioIo::new(guard::Stall::new(sock, idle)), TowerToHyperService::new(svc)).await;
            drop((slot, mine));
        });
    }
}
