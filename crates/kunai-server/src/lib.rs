//! kunai-server: the HTTP API, pages, storage, Kubo client, IPNS
//! republisher and rate limits.
//!
//! The server never receives a seed or a signing key. Writes are
//! authenticated by the signed records alone. What it stores is ciphertext,
//! and it holds nothing that opens it. A share link's token reaches it only
//! in a request to that link's address, opens what the link covers in memory
//! for that request, and is never logged or stored.

pub mod admin;
pub mod api;
pub mod car;
pub mod config;
pub mod db;
pub mod error;
pub mod gateway;
pub mod gc;
pub mod grants;
pub mod headers;
pub mod keychain;
pub mod kubo;
pub mod kubo_queue;
pub mod limits;
pub mod link;
pub mod locks;
pub mod official;
pub mod operator;
pub mod pages;
pub mod plans;
pub mod purge;
pub mod repo;
pub mod serve;
pub mod state;
pub mod stats;
pub mod store;

pub use config::Config;
pub use state::{AppState, router};

/// Run the server until the process is stopped.
pub async fn run(cfg: Config) -> anyhow::Result<()> {
    let state = AppState::open(cfg.clone()).await?;
    state.spawn_republisher();
    let listener = tokio::net::TcpListener::bind(&cfg.bind).await?;
    tracing::info!("kunai listening on {} as {}", listener.local_addr()?, cfg.public_url);
    serve(listener, state).await
}

/// Serve HTTP on `listener`. Unlike `axum::serve` this sets limits for
/// clients that never finish: a header-read timeout (slowloris), a total
/// request timeout (slow bodies), and a cap on open connections.
pub async fn serve(listener: tokio::net::TcpListener, state: AppState) -> anyhow::Result<()> {
    use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
    use hyper_util::server::conn::auto::Builder;
    use hyper_util::service::TowerToHyperService;
    use std::time::Duration;
    use tower::ServiceExt;

    let cfg = state.cfg.clone();
    gc::spawn(&state);
    grants::spawn(&state);
    kubo_queue::spawn(&state);
    purge::spawn(&state);
    if let Some(at) = &cfg.operator_bind {
        let l = tokio::net::TcpListener::bind(at).await.map_err(|e| anyhow::anyhow!("KUNAI_OPERATOR_BIND {at}: {e}"))?;
        tracing::info!("the operator's address is {}", l.local_addr()?);
        let app = operator::router(state.clone());
        tokio::spawn(async move { axum::serve(l, app).await });
    }
    let total = Duration::from_secs(cfg.request_timeout_secs);
    let app = router(state).layer(axum::middleware::from_fn(move |req: axum::extract::Request, next: axum::middleware::Next| async move {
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
    let header_timeout = Duration::from_secs(cfg.header_timeout_secs);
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
        let svc = app.clone().map_request(move |mut req: axum::http::Request<hyper::body::Incoming>| {
            req.extensions_mut().insert(axum::extract::ConnectInfo(addr));
            req
        });
        tokio::spawn(async move {
            let mut b = Builder::new(TokioExecutor::new());
            b.http1().timer(TokioTimer::new()).header_read_timeout(header_timeout);
            b.http2().timer(TokioTimer::new());
            let _ = b.serve_connection_with_upgrades(TokioIo::new(sock), TowerToHyperService::new(svc)).await;
            drop(slot);
        });
    }
}
