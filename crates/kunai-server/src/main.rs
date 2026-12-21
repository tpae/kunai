use clap::{Parser, Subcommand};
use kunai_server::{Config, admin};

#[derive(Parser)]
#[command(name = "kunai-server", about = "kunai: immutable, signed, verifiable pins")]
struct Cli {
    #[command(flatten)]
    cfg: Config,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the HTTP server (the default).
    Serve,
    /// Denylist a pin ID or CID: stop serving it and refuse re-publishing.
    Deny { target: String, #[arg(long, default_value = "")] reason: String },
    /// Remove a pin ID or CID from the denylist.
    Allow { target: String },
    /// List the denylist.
    Denylist,
    /// Rebuild pins and versions in the index from the block store.
    Reindex,
    /// Re-put every block and IPNS record into Kubo (after losing Kubo's datastore).
    ResyncKubo,
    /// Copy every indexed block from Kubo into the block store (after losing the bucket).
    RestoreStore,
    /// Back up the index database, blocks and IPNS records into a directory
    /// (incremental; safe while the server runs).
    Backup { dir: String },
    /// Restore a backup into the data directory and block store (server stopped).
    Restore { dir: String, #[arg(long)] force: bool },
    /// Exit 0 if the server on KUNAI_BIND's port answers /healthz with 200
    /// (for container health checks).
    Healthcheck,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
    let cli = Cli::parse();
    match cli.cmd.unwrap_or(Cmd::Serve) {
        Cmd::Serve => kunai_server::run(cli.cfg).await,
        Cmd::Deny { target, reason } => admin::deny(cli.cfg, &target, &reason).await,
        Cmd::Allow { target } => admin::allow(cli.cfg, &target).await,
        Cmd::Denylist => admin::list_denied(cli.cfg).await,
        Cmd::Reindex => admin::reindex(cli.cfg).await,
        Cmd::ResyncKubo => admin::resync_kubo(cli.cfg).await,
        Cmd::RestoreStore => admin::restore_store(cli.cfg).await,
        Cmd::Backup { dir } => admin::backup(cli.cfg, &dir).await,
        Cmd::Restore { dir, force } => admin::restore(cli.cfg, &dir, force).await,
        Cmd::Healthcheck => admin::healthcheck(cli.cfg).await,
    }
}
