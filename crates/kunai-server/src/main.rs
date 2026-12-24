use clap::{Parser, Subcommand};
use kunai_server::{Config, admin, moderation};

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
    /// Remove a pin ID or CID from the denylist.
    Allow { target: String },
    /// List the denylist.
    Denylist,
    /// Remove a pin (its ID) or one version of it (its CID) from this instance.
    /// Its address, its links and its owner are told that the instance did.
    /// The reason goes into the log of removals only.
    Remove {
        target: String,
        #[arg(long)]
        reason: String,
    },
    /// Print the log of removals, oldest first.
    Removals,
    /// Reports of share links.
    Report {
        #[command(subcommand)]
        cmd: ReportCmd,
    },
    /// Stop a key from publishing: a pin's, or an account's with every pin
    /// linked to it. Removes nothing.
    Block {
        key: String,
        #[arg(long)]
        reason: String,
    },
    /// Let a blocked key publish again.
    Unblock { key: String },
    /// List the blocked keys.
    Blocked,
    /// List every pin linked to the same account as this pin, or to this
    /// account. A pin linked to none stands alone: the instance cannot tell
    /// whose it is.
    Owned { key: String },
    /// Rebuild pins and versions in the index from the block store.
    Reindex,
    /// Re-put every record, tree root and IPNS record into Kubo (after losing Kubo's datastore).
    ResyncKubo,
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
enum ReportCmd {
    /// List the open reports.
    List,
    /// Show what a reported link opens: its pin and version, whose it is, and
    /// what is in it. With --to, write its files into a new directory.
    Open {
        id: i64,
        #[arg(long)]
        to: Option<std::path::PathBuf>,
    },
    /// Close a report and every other report of the same link. The link is erased.
    Close { id: i64 },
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
    kunai_server::guard::quiet_panics();
    let cli = Cli::parse();
    match cli.cmd.unwrap_or(Cmd::Serve) {
        Cmd::Serve => kunai_server::run(cli.cfg).await,
        Cmd::Deny { target, reason } => admin::deny(cli.cfg, &target, &reason).await,
        Cmd::Allow { target } => admin::allow(cli.cfg, &target).await,
        Cmd::Denylist => admin::list_denied(cli.cfg).await,
        Cmd::Remove { target, reason } => moderation::remove(cli.cfg, &target, &reason).await,
        Cmd::Removals => moderation::removals(cli.cfg).await,
        Cmd::Report { cmd: ReportCmd::List } => moderation::reports(cli.cfg).await,
        Cmd::Report { cmd: ReportCmd::Open { id, to } } => moderation::open_report(cli.cfg, id, to.as_deref()).await,
        Cmd::Report { cmd: ReportCmd::Close { id } } => moderation::close_report(cli.cfg, id).await,
        Cmd::Block { key, reason } => moderation::block(cli.cfg, &key, &reason).await,
        Cmd::Unblock { key } => moderation::unblock(cli.cfg, &key).await,
        Cmd::Blocked => moderation::blocked(cli.cfg).await,
        Cmd::Owned { key } => moderation::owned(cli.cfg, &key).await,
        Cmd::Reindex => admin::reindex(cli.cfg).await,
        Cmd::ResyncKubo => admin::resync_kubo(cli.cfg).await,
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
