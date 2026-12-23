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
    Deny {
        target: String,
        #[arg(long, default_value = "")]
        reason: String,
    },
    /// Have Kubo delete the blocks of everything removed or denied so far
    /// now, instead of within KUNAI_KUBO_GC_CEILING_SECS.
    Collect,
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
    Restore {
        dir: String,
        #[arg(long)]
        force: bool,
        /// Keep the share links in the backup, also those revoked after it was
        /// made. Without this they are dropped and owners make new ones.
        #[arg(long)]
        keep_grants: bool,
    },
    /// Plans: assign one to an account, list them, or show usage.
    Plan {
        #[command(subcommand)]
        cmd: PlanCmd,
    },
    /// Write the welcome, CLI and About guides, filled in for this instance,
    /// into a directory (scripts/official-pins.sh publishes them).
    Guides { dir: String },
    /// Test a public block address (KUNAI_BLOCK_URL, or the one given) from
    /// outside: what IPFS nodes and kunai's clients need from it, and that
    /// nothing but blocks and signed records can be read there.
    CheckBlockUrl { url: Option<String> },
    /// Exit 0 if the server on KUNAI_BIND's port answers /healthz with 200
    /// (for container health checks).
    Healthcheck,
}

#[derive(Subcommand)]
enum PlanCmd {
    /// Assign a plan to an account (its profile key, written like a pin ID).
    Set { account: String, plan: String },
    /// List the plans and the accounts with an assigned plan.
    List,
    /// Show what an account or pin stores against its plan.
    Usage { id: String },
}

/// The log on standard output, set by `RUST_LOG`. Libraries stay at `info`
/// whatever it says: below that an HTML parser logs the text it parses and
/// an HTTP library the paths it is sent, and those hold decrypted pins and
/// the tokens of share links.
fn log() {
    use tracing_subscriber::{EnvFilter, filter::filter_fn, prelude::*};
    let ours = filter_fn(|m| m.target().starts_with("kunai") || *m.level() <= tracing::Level::INFO);
    let env = EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into());
    tracing_subscriber::registry().with(env).with(ours).with(tracing_subscriber::fmt::layer()).init();
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    log();
    let cli = Cli::parse();
    match cli.cmd.unwrap_or(Cmd::Serve) {
        Cmd::Serve => kunai_server::run(cli.cfg).await,
        Cmd::Deny { target, reason } => admin::deny(cli.cfg, &target, &reason).await,
        Cmd::Collect => admin::collect(cli.cfg).await,
        Cmd::Allow { target } => admin::allow(cli.cfg, &target).await,
        Cmd::Denylist => admin::list_denied(cli.cfg).await,
        Cmd::Reindex => admin::reindex(cli.cfg).await,
        Cmd::ResyncKubo => admin::resync_kubo(cli.cfg).await,
        Cmd::RestoreStore => admin::restore_store(cli.cfg).await,
        Cmd::Backup { dir } => admin::backup(cli.cfg, &dir).await,
        Cmd::Restore { dir, force, keep_grants } => admin::restore(cli.cfg, &dir, force, keep_grants).await,
        Cmd::Plan { cmd: PlanCmd::Set { account, plan } } => admin::plan_set(cli.cfg, &account, &plan).await,
        Cmd::Plan { cmd: PlanCmd::List } => admin::plan_list(cli.cfg).await,
        Cmd::Plan { cmd: PlanCmd::Usage { id } } => admin::plan_usage(cli.cfg, &id).await,
        Cmd::Guides { dir } => kunai_server::official::write_guides(&cli.cfg, &dir),
        Cmd::CheckBlockUrl { url } => admin::check_block_url_command(&cli.cfg, url).await,
        Cmd::Healthcheck => admin::healthcheck(cli.cfg).await,
    }
}
