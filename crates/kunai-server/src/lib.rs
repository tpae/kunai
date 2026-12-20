//! kunai-server: the HTTP API, pages, storage, Kubo client, IPNS
//! republisher and rate limits.
//!
//! The server never holds a seed, a pin signing key, a content key or a
//! link key at rest. Writes are authenticated by the signed records alone.
//! A link key reaches it only inside a `?k=` request, is used in memory for
//! that request, and is never logged or stored.

pub mod admin;
pub mod api;
pub mod config;
pub mod db;
pub mod error;
pub mod headers;
pub mod keychain;
pub mod kubo;
pub mod limits;
pub mod pages;
pub mod serve;
pub mod state;
pub mod store;

pub use config::Config;
pub use state::{AppState, router};

/// Run the server until the process is stopped.
pub async fn run(cfg: Config) -> anyhow::Result<()> {
    let state = AppState::open(cfg.clone()).await?;
    state.spawn_republisher();
    let listener = tokio::net::TcpListener::bind(&cfg.bind).await?;
    tracing::info!("kunai listening on {} as {}", listener.local_addr()?, cfg.public_url);
    axum::serve(listener, router(state).into_make_service_with_connect_info::<std::net::SocketAddr>()).await?;
    Ok(())
}
