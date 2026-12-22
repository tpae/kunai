use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use kunai_cli::*;
use kunai_core::build::findings;
use kunai_core::fetch::{Source, Which};
use kunai_core::lang::{guess, meta_for};
use kunai_core::records::Finding;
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
    /// new pin. Prints the pin's address, which only you can open.
    Publish {
        /// A file, `-` for stdin, or a directory. A directory skips `.git` and
        /// honours `.gitignore` files.
        file: String,
        #[arg(long)]
        title: Option<String>,
        /// Language: markdown, text, rust, python, ... Guessed when omitted.
        #[arg(long)]
        lang: Option<String>,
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

/// Say what the scan found. The pin is published anyway: nobody else can
/// open it, and what was found is kept in the owner's note, so that making
/// a share link asks again.
fn warn(found: &[Finding], name: &str) {
    for f in found {
        let path = if f.path.is_empty() { name } else { &f.path };
        eprintln!("warning: {path}:{} looks like a {}", f.line, f.kind);
    }
    if !found.is_empty() {
        eprintln!("only you can open this pin, so it is published; a share link that reaches this needs --allow-secrets");
    }
}

fn scan_text(text: &[u8]) -> Vec<Finding> {
    let f = findings("", &kunai_core::scan::scan(&String::from_utf8_lossy(text)));
    warn(&f, "line");
    f
}

fn scan_repo(files: &std::collections::BTreeMap<String, repo::FileNode>) -> Vec<Finding> {
    let f: Vec<Finding> = dir::scan_files(files).into_iter().map(|(path, line, kind)| Finding { n: 0, path, line: line as u64, kind }).collect();
    warn(&f, "");
    f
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
            let bytes = dir::read_file(inst, &c)?;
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
            let bytes = dir::read_file(inst, &c)?;
            if json {
                let v = serde_json::json!({ "path": path, "kind": dir::kind_name(&c), "size": c.entry.size, "text": String::from_utf8(bytes).ok() });
                return print(true, &v, |_| {});
            }
            std::io::Write::write_all(&mut std::io::stdout(), &bytes)?;
            Ok(())
        }
        dir::At::Dir(node) => {
            let children = dir::list(inst, &node)?;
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
fn diff_cmd(json: bool, inst: &Instance, r: &Reader, from: Option<u64>, to: Option<u64>, path: &str, name_only: bool) -> Result<()> {
    let new = dir::open_version(inst, &to.map_or(r.clone(), |n| r.at(Which::Number(n))))?;
    let from_n = match from {
        Some(n) => n,
        None if new.record.n > 1 => new.record.n - 1,
        None => bail!("version 1 has no previous version; pass --from"),
    };
    let old = dir::open_version(inst, &r.at(Which::Number(from_n)))?;
    if !new.record.is_tree() || !old.record.is_tree() {
        // Single-file pins: a line diff of the two texts.
        let a = get(inst, &inst.base, &r.at(Which::Number(from_n)))?;
        let b = get(inst, &inst.base, &r.at(Which::Number(new.record.n)))?;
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
    let mut src = |c: &kunai_core::cids::Cid| inst.block(c);
    match (a, b) {
        (Ok(dir::At::Dir(x)), Ok(dir::At::Dir(y))) => dir::diff_dirs(&mut src, &x, &y, path, &mut changes)?,
        (Ok(dir::At::File(x)), Ok(dir::At::File(y))) => {
            // A file of several chunks at the top of a link has no git ID.
            if x.entry.git != y.entry.git || x.entry.exec != y.entry.exec || x.cid != y.cid {
                changes.push(dir::Change::Modified(path.to_string(), x, y));
            }
        }
        (Ok(dir::At::File(x)), Err(_)) => changes.push(dir::Change::Deleted(path.to_string(), x)),
        (Err(_), Ok(dir::At::File(y))) => changes.push(dir::Change::Added(path.to_string(), y)),
        (Err(e), Err(_)) => return Err(e),
        _ => bail!("{path} is a directory in one version and a file in the other"),
    }
    let text = |c: &kunai_core::tree::Child| -> Result<Option<String>> {
        if c.entry.kind != kunai_core::tree::Kind::File {
            return Ok(None);
        }
        let b = dir::read_file(inst, c)?;
        Ok(kunai_core::tree::is_text(c.entry.kind, &b).then(|| String::from_utf8(b).unwrap_or_default()))
    };
    let mut out = vec![];
    for ch in &changes {
        let mut v = serde_json::json!({ "change": ch.letter().to_string(), "path": ch.path() });
        if !name_only {
            let (a, b) = match ch {
                dir::Change::Added(_, y) => (Some(String::new()), text(y)?),
                dir::Change::Deleted(_, x) => (text(x)?, Some(String::new())),
                dir::Change::Modified(_, x, y) => (text(x)?, text(y)?),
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
    let pin = own_pin(&inst, &l)?;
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
        println!("  over     {}: no new versions until under the limit (reads, unpins and share links still work)", u["over"]);
    }
}

#[derive(serde::Serialize)]
struct Report {
    source: String,
    pin: String,
    signer: String,
    version: String,
    n: u64,
    latest: u64,
    content: String,
    /// How far the content was read and checked.
    checked: String,
    history: Vec<HistoryEntry>,
}

/// Verify one version from the pin ID down and open what the reader covers:
/// a single file whole, a repository's or folder's top directory.
fn verify_report(src: &dyn Source, r: &Reader, source: String) -> Result<Report> {
    let rv = dir::open_version(src, r)?;
    let checked = if rv.record.is_tree() {
        match dir::resolve(src, &rv, "")? {
            dir::At::Dir(_) if rv.access.whole_pin() => "the root directory opens and matches the signed commit; files are checked when read",
            dir::At::Dir(_) => "a folder of the signed version, opened with the link's key; names above it were not checked",
            dir::At::File(c) => {
                dir::read_file(src, &c)?;
                "a file of the signed version, read and checked with the link's key; names above it were not checked"
            }
        }
    } else {
        get(src, "", r)?;
        "read, hash and commit checked"
    };
    Ok(Report {
        source,
        pin: rv.pin.to_string(),
        signer: rv.pin.to_string(),
        version: rv.cid.to_string(),
        n: rv.record.n,
        latest: rv.latest_n,
        content: rv.record.body_cid().to_string(),
        checked: checked.into(),
        history: history(src, r)?,
    })
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let json = cli.json;
    match cli.cmd {
        Cmd::Publish { file, title, lang, account, no_ignore } if std::path::Path::new(&file).is_dir() => {
            let _ = lang;
            let (files, notes) = dir::read_dir(std::path::Path::new(&file), !no_ignore)?;
            for n in &notes {
                eprintln!("{n}");
            }
            let found = scan_repo(&files);
            let seed = load_seed(true)?;
            let inst = Instance::new(&cli.instance).with_fresh(fresh(false));
            let p = repo::publish_tree_new(&inst, &seed, title, account, &|root| Ok(repo::TreeDraft { findings: found.clone(), ..repo::build_files(&files, root)? }), &progress)?;
            report_upload(&p);
            print(json, &p, |p| println!("{}", p.published.address))
        }
        Cmd::Publish { file, title, lang, account, .. } => {
            let text = read_input(&file)?;
            let found = scan_text(&text);
            let lang = lang.unwrap_or_else(|| guess(&String::from_utf8_lossy(&text)).to_string());
            let seed = load_seed(true)?;
            let inst = Instance::new(&cli.instance).with_fresh(fresh(false));
            let p = publish_new(&inst, &seed, &text, meta_for(&lang, title), &found)?;
            if account {
                let pin = kunai_core::pinid::PinId::parse(&p.pin)?;
                repo::claim(&inst, &seed, &pin, "claim")?;
            }
            print(json, &p, |p| println!("{}", p.address))
        }
        Cmd::Account => {
            let seed = load_seed(false)?;
            let inst = Instance::new(&cli.instance);
            let u = repo::account(&inst, &seed)?;
            print(json, &u, |u| print_usage(&inst.base, u))
        }
        Cmd::Claim { link } => claim_cmd(&cli.instance, json, &link, "claim"),
        Cmd::Unclaim { link } => claim_cmd(&cli.instance, json, &link, "unclaim"),
        Cmd::Update { link, file, title, lang: _, accept_rollback, no_ignore } if std::path::Path::new(&file).is_dir() => {
            let (files, notes) = dir::read_dir(std::path::Path::new(&file), !no_ignore)?;
            for n in &notes {
                eprintln!("{n}");
            }
            let (l, inst) = parse_link(&link, &cli.instance)?;
            let inst = inst.with_fresh(fresh(accept_rollback));
            let seed = load_seed(false)?;
            let pin = own_pin(&inst, &l)?;
            let found = scan_repo(&files);
            let p = repo::update_tree(
                &inst,
                &seed,
                &pin,
                title,
                &|root, state| {
                    let mut src = |c: &kunai_core::cids::Cid| inst.block(c);
                    Ok(repo::TreeDraft { findings: found.clone(), ..dir::build_update(&mut src, state.record.tree, &files, root)? })
                },
                &progress,
            )?;
            report_upload(&p);
            print(json, &p, |p| println!("{}", p.published.permanent))
        }
        Cmd::Update { link, file, title, lang, accept_rollback, .. } => {
            let text = read_input(&file)?;
            let (l, inst) = parse_link(&link, &cli.instance)?;
            let inst = inst.with_fresh(fresh(accept_rollback));
            let seed = load_seed(false)?;
            let pin = own_pin(&inst, &l)?;
            let found = scan_text(&text);
            let meta = (title.is_some() || lang.is_some()).then(|| meta_for(lang.as_deref().unwrap_or_else(|| guess(&String::from_utf8_lossy(&text))), title));
            let p = update(&inst, &seed, &pin, &text, meta, &found)?;
            print(json, &p, |p| println!("{}", p.permanent))
        }
        Cmd::Get { link, output, accept_rollback } => {
            let (l, inst) = parse_link(&link, &cli.instance)?;
            let inst = inst.with_fresh(fresh(accept_rollback));
            let r = open(&inst, &l)?;
            let rv = dir::open_version(&inst, &r)?;
            if !rv.access.whole_pin() {
                eprintln!("this link covers one path of a pin: it is checked to belong to the signed version; names above it are not shown and were not checked");
            }
            if rv.record.is_tree() {
                return get_repo(json, &inst, &rv, l.path.as_deref().unwrap_or(""), output.as_deref());
            }
            if l.path.is_some() {
                bail!("version {} is a single file; it has no paths", rv.record.n);
            }
            let g = get(&inst, &inst.base, &r)?;
            if let Some(o) = output {
                std::fs::write(&o, &g.text)?;
                return print(json, &g, |_| eprintln!("wrote {} (verified)", o.display()));
            }
            print(json, &g, |g| print!("{}", g.text))
        }
        Cmd::Diff { link, from, to, path, name_only, accept_rollback } => {
            let (l, inst) = parse_link(&link, &cli.instance)?;
            let inst = inst.with_fresh(fresh(accept_rollback));
            let r = open(&inst, &l)?;
            let path = path.or(l.path.clone()).unwrap_or_default();
            diff_cmd(json, &inst, &r, from, to, &path, name_only)
        }
        Cmd::History { link, path, accept_rollback } => {
            let (l, inst) = parse_link(&link, &cli.instance)?;
            let inst = inst.with_fresh(fresh(accept_rollback));
            let r = open(&inst, &l)?;
            if let Some(path) = path.or(l.path.clone()).or((!r.access.whole_pin()).then(String::new)) {
                let h = dir::path_history(&inst, &r, &path)?;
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
            let h = history(&inst, &r)?;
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
        Cmd::Unpin { link, version } => {
            let (l, inst) = parse_link(&link, &cli.instance)?;
            let seed = load_seed(false)?;
            let pin = own_pin(&inst, &l)?;
            let v = unpin(&inst, &seed, &pin, version)?;
            print(json, &v, |_| {
                println!("removed {} from {}", version.map(|n| format!("version {n} of {pin}")).unwrap_or_else(|| pin.to_string()), inst.base);
                eprintln!("Copies that other IPFS nodes already fetched are outside this instance's control.");
            })
        }
        Cmd::Verify { link, gateway, accept_rollback } => {
            let (l, inst) = parse_link(&link, &cli.instance)?;
            let (src, name): (Box<dyn Source>, String) = match &gateway {
                Some(g) => (Box::new(Gateway::new(g)), g.clone()),
                None => (Box::new(Instance::new(&inst.base)), inst.base.clone()),
            };
            let src = Checked::accepting(src.as_ref(), SeenSeqs::default_store(), accept_rollback);
            let r = open::open_with(&inst, &l, &src)?;
            let rep = verify_report(&src, &r, name)?;
            print(json, &rep, |r| {
                println!("verified via {}", r.source);
                println!("  signer   {}", r.signer);
                println!("  version  v{} of {}  {}", r.n, r.latest, r.version);
                println!("  content  {} ({})", r.content, r.checked);
                println!("  history  {} versions, each signed and linked", r.history.len());
                println!("  latest   the source's word: signatures cannot show that no newer version exists;");
                println!("           this machine refuses a head older than one it has verified before");
            })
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
