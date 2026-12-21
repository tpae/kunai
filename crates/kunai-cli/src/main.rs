use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use kunai_cli::*;
use kunai_core::lang::{guess, meta_for};
use kunai_core::fetch::Source;
use kunai_core::links::Target;
use std::io::Read;

#[derive(Parser)]
#[command(name = "kunai", version, about = "Publish, fetch and verify kunai pins")]
struct Cli {
    /// Instance to talk to when a link does not name one.
    #[arg(long, global = true, env = "KUNAI_INSTANCE", default_value = DEFAULT_INSTANCE)]
    instance: String,
    /// Print JSON instead of plain text.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Publish a file (or - for stdin), or a directory as a repository, as a
    /// new pin. Private by default; prints the share link.
    Publish {
        /// A file, `-` for stdin, or a directory. A directory skips `.git` and
        /// honours `.gitignore` files.
        file: String,
        /// Publish as a public pin.
        #[arg(long)]
        public: bool,
        #[arg(long)]
        title: Option<String>,
        /// Language: markdown, text, rust, python, ... Guessed when omitted.
        #[arg(long)]
        lang: Option<String>,
        /// Publish a public pin even if it looks like it contains a secret.
        #[arg(long)]
        allow_secrets: bool,
        /// Link the new pin to your account on this instance, so your
        /// account's plan applies to it (see `kunai account`). Off by default.
        #[arg(long)]
        account: bool,
        /// Publish files that `.gitignore` files exclude too (`.git` is always skipped).
        #[arg(long)]
        no_ignore: bool,
    },
    /// Publish a new version of a pin you own, from a file or a directory.
    Update {
        link: String,
        file: String,
        /// Include files that `.gitignore` files exclude (`.git` is always skipped).
        #[arg(long)]
        no_ignore: bool,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        lang: Option<String>,
        #[arg(long)]
        allow_secrets: bool,
        /// Accept a head older than one this machine verified before (after the
        /// instance was restored from a backup). Says which sequence is accepted
        /// and which is abandoned; later versions are lost on that instance.
        #[arg(long)]
        accept_rollback: bool,
    },
    /// Fetch a pin, verify every hash and signature, decrypt locally, print the
    /// text. For a repository: print a file or a directory listing, or write
    /// a verified copy of a directory with -o.
    Get {
        link: String,
        /// Write here instead of printing: a new directory for a repository
        /// (or one directory of it), a file otherwise.
        #[arg(short = 'o', long)]
        output: Option<std::path::PathBuf>,
        /// Accept a head older than one this machine verified before (after the
        /// instance was restored from a backup). Says which sequence is accepted
        /// and which is abandoned; later versions are lost on that instance.
        #[arg(long)]
        accept_rollback: bool,
    },
    /// List a pin's versions, verified back to version 1. With --path (or a
    /// link to a path), what that path of a repository was in each version.
    History {
        link: String,
        #[arg(long)]
        path: Option<String>,
        /// Accept a head older than one this machine verified before (after the
        /// instance was restored from a backup). Says which sequence is accepted
        /// and which is abandoned; later versions are lost on that instance.
        #[arg(long)]
        accept_rollback: bool,
    },
    /// Show what changed between two versions: the previous one and the one
    /// the link names, or --from and --to. For a repository, the files that
    /// changed (only under --path, or the link's path) and their text diffs.
    Diff {
        link: String,
        #[arg(long)]
        from: Option<u64>,
        #[arg(long)]
        to: Option<u64>,
        #[arg(long)]
        path: Option<String>,
        /// Only list the paths that changed.
        #[arg(long)]
        name_only: bool,
        #[arg(long)]
        accept_rollback: bool,
    },
    /// Print the current share link of a pin you own. Changes nothing: a
    /// private pin's link is worked out from your key.
    Link { link: String },
    /// Revoke a private pin's share links and print the new one. A pin can be
    /// revoked at most 744 times (the head record size cap).
    Revoke {
        link: String,
        /// Accept a head older than one this machine verified before (after the
        /// instance was restored from a backup). Says which sequence is accepted
        /// and which is abandoned; later versions are lost on that instance.
        #[arg(long)]
        accept_rollback: bool,
    },
    /// Remove one version (--version N) or the whole pin from the instance.
    Unpin {
        link: String,
        #[arg(long)]
        version: Option<u64>,
    },
    /// Verify a pin, against any IPFS gateway with --gateway (no kunai server involved).
    Verify {
        link: String,
        #[arg(long)]
        gateway: Option<String>,
        /// Accept a head older than one this machine verified before (after the
        /// instance was restored from a backup). Says which sequence is accepted
        /// and which is abandoned; later versions are lost on that instance.
        #[arg(long)]
        accept_rollback: bool,
    },
    /// Your account on the instance: its plan, limits and what your linked pins store.
    Account,
    /// Link one of your pins to your account on its instance, so your plan applies to it.
    Claim { link: String },
    /// Unlink one of your pins from your account; it goes back to the instance's default plan.
    Unclaim { link: String },
    /// Create a short alias for a pin (works only on that instance).
    Alias { link: String },
    /// Manage the key file.
    Key {
        #[command(subcommand)]
        cmd: KeyCmd,
    },
}

#[derive(Subcommand)]
enum KeyCmd {
    /// Create a key file if there is none.
    Init,
    /// Print the seed (keep it secret: it controls every pin you made).
    Export,
    /// Print where the key file lives.
    Path,
}

fn read_input(file: &str) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    if file == "-" {
        std::io::stdin().read_to_end(&mut buf)?;
    } else {
        buf = std::fs::read(file).with_context(|| format!("reading {file}"))?;
    }
    Ok(buf)
}

fn print<T: serde::Serialize>(json: bool, v: &T, text: impl FnOnce(&T)) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(v)?);
    } else {
        text(v);
    }
    Ok(())
}

/// Rollback memory for this machine (`seen.json`), accepting a rollback only when asked.
fn fresh(accept: bool) -> Fresh {
    Fresh::new(SeenSeqs::default_store(), accept)
}

fn check_secrets(text: &[u8], public: bool, allow: bool) -> Result<()> {
    if !public {
        return Ok(());
    }
    let hits = kunai_core::scan::scan(&String::from_utf8_lossy(text));
    if hits.is_empty() {
        return Ok(());
    }
    for h in &hits {
        eprintln!("warning: line {} looks like a {}", h.line, h.kind);
    }
    if allow {
        return Ok(());
    }
    bail!("this public pin looks like it contains a secret; publish privately, remove it, or pass --allow-secrets")
}

fn check_repo_secrets(files: &std::collections::BTreeMap<String, repo::FileNode>, public: bool, allow: bool) -> Result<()> {
    if !public {
        return Ok(());
    }
    let hits = dir::scan_files(files);
    if hits.is_empty() {
        return Ok(());
    }
    for (p, line, kind) in &hits {
        eprintln!("warning: {p}:{line} looks like a {kind}");
    }
    if allow {
        return Ok(());
    }
    bail!("this public repository looks like it contains a secret; publish privately, remove it, or pass --allow-secrets")
}

/// Upload progress on stderr, when it is a terminal.
fn progress(blocks: usize, total: usize, bytes: u64, total_bytes: u64) {
    use std::io::IsTerminal;
    if std::io::stderr().is_terminal() && total > 0 {
        eprint!("\ruploading {blocks}/{total} blocks, {} of {}   ", repo::human(bytes), repo::human(total_bytes));
        if blocks == total {
            eprintln!();
        }
    }
}

fn report_upload(p: &repo::TreePublished) {
    eprintln!(
        "{} files, {}; uploaded {} new blocks ({}), {} already on the instance",
        p.summary.files,
        repo::human(p.summary.bytes),
        p.sent.blocks,
        repo::human(p.sent.bytes),
        p.sent.skipped
    );
}

fn get_repo(json: bool, inst: &Instance, rv: &dir::RepoVersion, path: &str, output: Option<&std::path::Path>) -> Result<()> {
    if let Some(o) = output {
        if let dir::At::File(c) = dir::resolve(inst, rv, path)? {
            let bytes = dir::read_file(inst, rv, &c)?;
            std::fs::write(o, &bytes)?;
            let v = serde_json::json!({ "path": path, "bytes": bytes.len(), "version": rv.cid.to_string() });
            return print(json, &v, |_| eprintln!("wrote {} ({} bytes, verified)", o.display(), bytes.len()));
        }
        let w = dir::write_tree(inst, Some(&inst.car()), rv, path, o)?;
        return print(json, &w, |w| {
            eprintln!("wrote {}: {} files, {} directories, {} symlinks, {} (every block verified)", o.display(), w.files, w.dirs, w.symlinks, repo::human(w.bytes))
        });
    }
    match dir::resolve(inst, rv, path)? {
        dir::At::File(c) => {
            let bytes = dir::read_file(inst, rv, &c)?;
            if json {
                let v = serde_json::json!({ "path": path, "kind": dir::kind_name(&c), "size": c.entry.size, "text": String::from_utf8(bytes).ok() });
                return print(true, &v, |_| {});
            }
            std::io::Write::write_all(&mut std::io::stdout(), &bytes)?;
            Ok(())
        }
        dir::At::Dir(node) => {
            let children = dir::list(inst, rv, &node)?;
            let v: Vec<serde_json::Value> = children
                .iter()
                .map(|c| serde_json::json!({ "name": c.entry.name, "kind": dir::kind_name(c), "size": c.entry.size, "cid": c.cid.to_string() }))
                .collect();
            print(json, &v, |_| {
                for c in &children {
                    let slash = if c.entry.kind == kunai_core::tree::Kind::Dir { "/" } else { "" };
                    println!("{}\t{}\t{}{slash}", dir::kind_name(c), c.entry.size, c.entry.name);
                }
            })
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn diff_cmd(json: bool, inst: &Instance, pin: &kunai_core::pinid::PinId, l: &kunai_core::links::Link, from: Option<u64>, to: Option<u64>, path: &str, name_only: bool) -> Result<()> {
    let to_t = match to {
        Some(n) => Target::Number(*pin, n),
        None => l.target.clone(),
    };
    let new = dir::open_version(inst, pin, &to_t, l.key)?;
    let from_n = match from {
        Some(n) => n,
        None if new.record.n > 1 => new.record.n - 1,
        None => bail!("version 1 has no previous version; pass --from"),
    };
    let old = dir::open_version(inst, pin, &Target::Number(*pin, from_n), l.key)?;
    if !new.record.is_tree() || !old.record.is_tree() {
        // Single-file pins: a line diff of the two texts.
        let a = get(inst, &inst.base, &kunai_core::links::Link { target: Target::Number(*pin, from_n), ..l.clone() })?;
        let b = get(inst, &inst.base, &kunai_core::links::Link { target: Target::Number(*pin, new.record.n), ..l.clone() })?;
        let h = dir::hunks(&a.text, &b.text);
        return print(json, &h, |h| {
            println!("--- v{from_n}\n+++ v{}", new.record.n);
            for x in h {
                println!("{x}");
            }
        });
    }
    let a = dir::resolve(inst, &old, path);
    let b = dir::resolve(inst, &new, path);
    let mut changes = vec![];
    dir::with_access(&new, |access| {
        let mut src = |c: &kunai_core::cids::Cid| inst.block(c);
        match (a, b) {
            (Ok(dir::At::Dir(x)), Ok(dir::At::Dir(y))) => dir::diff_dirs(access, &mut src, &x, &y, path, &mut changes)?,
            (Ok(dir::At::File(x)), Ok(dir::At::File(y))) => {
                if x.entry.git != y.entry.git || x.entry.exec != y.entry.exec {
                    changes.push(dir::Change::Modified(path.to_string(), x, y));
                }
            }
            (Ok(dir::At::File(x)), Err(_)) => changes.push(dir::Change::Deleted(path.to_string(), x)),
            (Err(_), Ok(dir::At::File(y))) => changes.push(dir::Change::Added(path.to_string(), y)),
            (Err(e), Err(_)) => return Err(e),
            _ => bail!("{path} is a directory in one version and a file in the other"),
        }
        Ok(())
    })?;
    let text = |rv: &dir::RepoVersion, c: &kunai_core::tree::Child| -> Result<Option<String>> {
        if c.entry.kind != kunai_core::tree::Kind::File {
            return Ok(None);
        }
        let b = dir::read_file(inst, rv, c)?;
        Ok(kunai_core::tree::is_text(c.entry.kind, &b).then(|| String::from_utf8(b).unwrap_or_default()))
    };
    let mut out = vec![];
    for ch in &changes {
        let mut v = serde_json::json!({ "change": ch.letter().to_string(), "path": ch.path() });
        if !name_only {
            let (a, b) = match ch {
                dir::Change::Added(_, y) => (Some(String::new()), text(&new, y)?),
                dir::Change::Deleted(_, x) => (text(&old, x)?, Some(String::new())),
                dir::Change::Modified(_, x, y) => (text(&old, x)?, text(&new, y)?),
            };
            v["hunks"] = match (a, b) {
                (Some(a), Some(b)) => serde_json::json!(dir::hunks(&a, &b)),
                _ => serde_json::Value::Null,
            };
        }
        out.push(v);
    }
    print(json, &out, |out| {
        for v in out {
            let (c, p) = (v["change"].as_str().unwrap_or("?"), v["path"].as_str().unwrap_or("?"));
            if name_only {
                println!("{c}\t{p}");
                continue;
            }
            println!("{c} {p}");
            match v["hunks"].as_array() {
                Some(h) => {
                    println!("--- a/{p}\n+++ b/{p}");
                    for x in h {
                        println!("{}", x.as_str().unwrap_or(""));
                    }
                }
                None => println!("Binary files differ"),
            }
        }
    })
}

fn claim_cmd(instance: &str, json: bool, link: &str, op: &str) -> Result<()> {
    let (l, inst) = parse_link(link, instance)?;
    let seed = load_seed(false)?;
    let pin = pin_of(&l.target, &inst)?;
    let v = repo::claim(&inst, &seed, &pin, op)?;
    print(json, &v, |v| {
        if v["linked"] == true {
            println!("{pin} is linked to your account on {} ({} plan)", inst.base, v["plan"].as_str().unwrap_or("?"));
        } else {
            println!("{pin} is no longer linked to your account on {} ({} plan)", inst.base, v["plan"].as_str().unwrap_or("?"));
        }
    })
}

/// Plan, limits and usage in plain text.
fn print_usage(base: &str, u: &serde_json::Value) {
    let lim = |k: &str, size: bool| match u["limits"][k].as_u64() {
        None => "no limit".to_string(),
        Some(n) if size => repo::human(n),
        Some(n) => n.to_string(),
    };
    println!("{} on {base}", u["id"].as_str().unwrap_or("?"));
    println!("  plan     {}", u["plan"].as_str().unwrap_or("?"));
    if u["kind"] == "account" {
        println!("  stored   {} in {} linked pins (limit {})", repo::human(u["usage"]["bytes"].as_u64().unwrap_or(0)), u["usage"]["pins"], lim("live_bytes_per_account", true));
    } else {
        println!("  stored   {} (limit {} per pin)", repo::human(u["usage"]["bytes"].as_u64().unwrap_or(0)), lim("live_bytes_per_pin", true));
    }
    println!(
        "  limits   files up to {}, {} files and {} per version, {} per pin, {} per account",
        lim("file_size", true),
        lim("files_per_version", false),
        lim("bytes_per_version", true),
        lim("live_bytes_per_pin", true),
        lim("live_bytes_per_account", true)
    );
    if u["read_only"] == true {
        println!("  over     {}: no new versions until under the limit (reads, unpins and revokes still work)", u["over"]);
    }
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let json = cli.json;
    match cli.cmd {
        Cmd::Publish { file, public, title, lang, allow_secrets, account, no_ignore } if std::path::Path::new(&file).is_dir() => {
            let _ = lang;
            let (files, notes) = dir::read_dir(std::path::Path::new(&file), !no_ignore)?;
            for n in &notes {
                eprintln!("{n}");
            }
            check_repo_secrets(&files, public, allow_secrets)?;
            let seed = load_seed(true)?;
            let inst = Instance::new(&cli.instance).with_fresh(fresh(false));
            let p = repo::publish_tree_new(&inst, &seed, !public, title, account, &|seal| repo::build_files(&files, seal), &progress)?;
            report_upload(&p);
            print(json, &p, |p| println!("{}", p.published.link))
        }
        Cmd::Publish { file, public, title, lang, allow_secrets, account, .. } => {
            let text = read_input(&file)?;
            check_secrets(&text, public, allow_secrets)?;
            let lang = lang.unwrap_or_else(|| guess(&String::from_utf8_lossy(&text)).to_string());
            let seed = load_seed(true)?;
            let inst = Instance::new(&cli.instance).with_fresh(fresh(false));
            let p = publish_new(&inst, &seed, &text, meta_for(&lang, title), !public)?;
            if account {
                let pin = kunai_core::pinid::PinId::parse(&p.pin)?;
                repo::claim(&inst, &seed, &pin, "claim")?;
            }
            print(json, &p, |p| println!("{}", p.link))
        }
        Cmd::Account => {
            let seed = load_seed(false)?;
            let inst = Instance::new(&cli.instance);
            let u = repo::account(&inst, &seed)?;
            print(json, &u, |u| print_usage(&inst.base, u))
        }
        Cmd::Claim { link } => claim_cmd(&cli.instance, json, &link, "claim"),
        Cmd::Unclaim { link } => claim_cmd(&cli.instance, json, &link, "unclaim"),
        Cmd::Update { link, file, title, lang: _, allow_secrets, accept_rollback, no_ignore } if std::path::Path::new(&file).is_dir() => {
            let (files, notes) = dir::read_dir(std::path::Path::new(&file), !no_ignore)?;
            for n in &notes {
                eprintln!("{n}");
            }
            let (l, inst) = parse_link(&link, &cli.instance)?;
            let inst = inst.with_fresh(fresh(accept_rollback));
            let seed = load_seed(false)?;
            let pin = pin_of(&l.target, &inst)?;
            let index = index_of(&seed, &pin)?;
            let p = repo::update_tree(
                &inst,
                &seed,
                &pin,
                title,
                &|seal, state| {
                    if !state.private {
                        check_repo_secrets(&files, true, allow_secrets)?;
                    }
                    let keys = |e: u64| Ok(seed.content_key(index, e));
                    let access = if state.private {
                        kunai_core::tree::Access::Private { pin: *pin.public(), keys: &keys }
                    } else {
                        kunai_core::tree::Access::Public
                    };
                    let old = state.record.tree.map(|r| (r, state.record.enc.as_ref().map(|e| e.epoch)));
                    let mut src = |c: &kunai_core::cids::Cid| inst.block(c);
                    dir::build_update(&access, &mut src, old, &files, seal)
                },
                &progress,
            )?;
            report_upload(&p);
            print(json, &p, |p| println!("{}", if p.published.private { &p.published.permanent } else { &p.published.latest }))
        }
        Cmd::Update { link, file, title, lang, allow_secrets, accept_rollback, .. } => {
            let text = read_input(&file)?;
            let (l, inst) = parse_link(&link, &cli.instance)?;
            let inst = inst.with_fresh(fresh(accept_rollback));
            let seed = load_seed(false)?;
            let pin = pin_of(&l.target, &inst)?;
            let state = kunai_core::fetch::latest(&inst, &pin, now())?.0;
            check_secrets(&text, !state.private, allow_secrets)?;
            let meta = (title.is_some() || lang.is_some()).then(|| meta_for(lang.as_deref().unwrap_or_else(|| guess(&String::from_utf8_lossy(&text))), title));
            let p = update(&inst, &seed, &pin, &text, meta)?;
            print(json, &p, |p| println!("{}", if p.private { &p.permanent } else { &p.latest }))
        }
        Cmd::Get { link, output, accept_rollback } => {
            let (l, inst) = parse_link(&link, &cli.instance)?;
            let inst = inst.with_fresh(fresh(accept_rollback));
            let pin = pin_of(&l.target, &inst)?;
            let rv = dir::open_version(&inst, &pin, &l.target, l.key)?;
            if rv.record.is_tree() {
                return get_repo(json, &inst, &rv, l.path.as_deref().unwrap_or(""), output.as_deref());
            }
            if l.path.is_some() {
                bail!("version {} is a single file; it has no paths", rv.record.n);
            }
            let g = get(&inst, &inst.base, &l)?;
            if let Some(o) = output {
                std::fs::write(&o, &g.text)?;
                return print(json, &g, |_| eprintln!("wrote {} (verified)", o.display()));
            }
            print(json, &g, |g| print!("{}", g.text))
        }
        Cmd::Diff { link, from, to, path, name_only, accept_rollback } => {
            let (l, inst) = parse_link(&link, &cli.instance)?;
            let inst = inst.with_fresh(fresh(accept_rollback));
            let pin = pin_of(&l.target, &inst)?;
            let path = path.or(l.path.clone()).unwrap_or_default();
            diff_cmd(json, &inst, &pin, &l, from, to, &path, name_only)
        }
        Cmd::History { link, path, accept_rollback } => {
            let (l, inst) = parse_link(&link, &cli.instance)?;
            let inst = inst.with_fresh(fresh(accept_rollback));
            let pin = pin_of(&l.target, &inst)?;
            if let Some(path) = path.or(l.path.clone()) {
                let h = dir::path_history(&inst, &pin, l.key, &path)?;
                return print(json, &h, |h| {
                    for e in h.iter().rev() {
                        println!(
                            "v{}\t{}\t{}\t{}{}",
                            e.n,
                            e.version,
                            e.created,
                            e.change,
                            e.git.as_ref().map(|g| format!("\t{} {} {}", e.kind.unwrap_or("?"), e.size.unwrap_or(0), g)).unwrap_or_default()
                        );
                    }
                });
            }
            let h = history(&inst, &pin, l.key.as_ref())?;
            print(json, &h, |h| {
                for e in h {
                    println!(
                        "v{}\t{}\t{}\t{}{}",
                        e.n,
                        e.version,
                        e.created,
                        e.title.as_deref().unwrap_or("-"),
                        if e.available { "" } else { "\t(removed)" }
                    );
                }
            })
        }
        Cmd::Link { link } => {
            let (l, inst) = parse_link(&link, &cli.instance)?;
            let inst = inst.with_fresh(fresh(false));
            let pin = pin_of(&l.target, &inst)?;
            print(json, &share_link(&inst, &load_seed(false)?, &pin)?, |s| println!("{}", s.link))
        }
        Cmd::Revoke { link, accept_rollback } => {
            let (l, inst) = parse_link(&link, &cli.instance)?;
            let inst = inst.with_fresh(fresh(accept_rollback));
            let seed = load_seed(false)?;
            let pin = pin_of(&l.target, &inst)?;
            let r = revoke(&inst, &seed, &pin)?;
            if !json {
                eprintln!("Old share links no longer open this pin. Anyone who used them may have kept the text,");
                eprintln!("and anyone who also kept the old head record can still read versions from before now.");
            }
            print(json, &r, |r| println!("{}", r.link))
        }
        Cmd::Unpin { link, version } => {
            let (l, inst) = parse_link(&link, &cli.instance)?;
            let seed = load_seed(false)?;
            let pin = pin_of(&l.target, &inst)?;
            let v = unpin(&inst, &seed, &pin, version)?;
            print(json, &v, |_| {
                println!("removed {} from {}", version.map(|n| format!("version {n} of {pin}")).unwrap_or_else(|| pin.to_string()), inst.base);
                eprintln!("Copies that other IPFS nodes already fetched are outside this instance's control.");
            })
        }
        Cmd::Verify { link, gateway, accept_rollback } => {
            let (l, inst) = parse_link(&link, &cli.instance)?;
            let (src, name): (Box<dyn kunai_core::fetch::Source>, String) = match &gateway {
                Some(g) => (Box::new(Gateway::new(g)), g.clone()),
                None => (Box::new(Instance::new(&inst.base)), inst.base.clone()),
            };
            let src = Checked::accepting(src.as_ref(), SeenSeqs::default_store(), accept_rollback);
            let pin = pin_of(&l.target, &src)?;
            let g = get(&src, &inst.base, &l)?;
            let h = history(&src, &pin, l.key.as_ref())?;
            #[derive(serde::Serialize)]
            struct Report {
                source: String,
                pin: String,
                signer: String,
                version: String,
                n: u64,
                latest: u64,
                content: String,
                history: Vec<HistoryEntry>,
                decrypted: bool,
            }
            let rep = Report { source: name, pin: g.pin.clone(), signer: g.signer.clone(), version: g.version.clone(), n: g.n, latest: g.latest, content: g.content.clone(), history: h, decrypted: l.key.is_some() };
            print(json, &rep, |r| {
                println!("verified via {}", r.source);
                println!("  signer   {}", r.signer);
                println!("  version  v{} of {}  {}", r.n, r.latest, r.version);
                println!("  content  {} (hash checked)", r.content);
                println!("  history  {} versions, each signed and linked", r.history.len());
                println!("  latest   the source's word: signatures cannot show that no newer version exists;");
                println!("           this machine refuses a head older than one it has verified before");
            })
        }
        Cmd::Alias { link } => {
            let (l, inst) = parse_link(&link, &cli.instance)?;
            let pin = pin_of(&l.target, &inst)?;
            let url = inst.alias(&pin)?;
            let shown = match (l.key, l.key_in_fragment) {
                (Some(k), true) => format!("{url}#k={}", kunai_core::util::b64url(&k)),
                (Some(k), false) => format!("{url}?k={}", kunai_core::util::b64url(&k)),
                _ => url,
            };
            let _ = Target::Latest(pin);
            print(json, &serde_json::json!({ "alias": shown }), |_| println!("{shown}"))
        }
        Cmd::Key { cmd } => match cmd {
            KeyCmd::Init => {
                load_seed(true)?;
                println!("{}", config_dir().join("seed").display());
                Ok(())
            }
            KeyCmd::Export => {
                println!("{}", load_seed(false)?.to_text());
                Ok(())
            }
            KeyCmd::Path => {
                println!("{}", config_dir().join("seed").display());
                Ok(())
            }
        },
    }
}
