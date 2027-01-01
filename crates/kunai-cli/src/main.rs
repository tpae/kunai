mod command;

use anyhow::{Context, Result, bail};
use clap::Parser;
use command::*;
use kunai_cli::*;
use kunai_core::fetch::{Source, Which};
use kunai_core::util::shown;
use std::io::Read;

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

fn main() -> std::process::ExitCode {
    // `kunai links | head -1`: end when the reader has gone, as other commands
    // do. Rust ignores the signal, and printing then panics.
    #[cfg(unix)]
    // SAFETY: the first statement of the program, before any other thread.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    kunai_cli::return_freed_blocks();
    kunai_cli::private::close(&kunai_cli::key_dir());
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        // Not a failure: a script tells the two apart by the code.
        Err(e) if e.is::<wait::TimedOut>() => {
            eprintln!("{e}");
            std::process::ExitCode::from(TIMED_OUT)
        }
        Err(e) => {
            kunai_cli::say_error("Error: ", &e);
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let json = cli.json;
    if let Some(a) = cli.agent.as_deref().filter(|a| !a.is_empty()) {
        if matches!(&cli.cmd, Cmd::Key { cmd } if !matches!(cmd, KeyCmd::Agent { .. })) {
            bail!("an agent's key is made by `kunai key agent {a} <file>`");
        }
        agent::known(&cli.instance, a)?;
        act_as(a);
    }
    match cli.cmd {
        Cmd::Publish { file, title, lang, account, no_compress, share, allow_secrets, take, made } => {
            let life = share.as_deref().map(lifetime).transpose()?;
            let Some(files) = folder(&file, &take)? else {
                return publish_text(&cli.instance, json, &file, title, lang, account, no_compress, life, allow_secrets, &made);
            };
            let found = scan_repo(&files)?;
            let seed = load_seed(true)?;
            let mut inst = Instance::new(&cli.instance).with_fresh(fresh(false));
            inst.plain |= no_compress;
            let account = Linking::of(account);
            inst.with = made.with(&inst)?;
            let p = repo::publish_tree_new(
                &inst,
                &seed,
                title,
                account,
                &|root| Ok(repo::TreeDraft { findings: found.clone(), ..repo::build_files(&files, root)? }),
                &repo::show_progress,
            )?;
            account::pin_changed(&inst.base, &seed, &kunai_core::pinid::PinId::parse(&p.published.pin)?);
            report_upload(&p);
            let link = life.map(|l| share_new(&inst, &seed, &p.published, l, allow_secrets)).transpose()?;
            print_published(json, &p, &inst, &seed, &p.published, link)
        }
        Cmd::Account => {
            let seed = load_seed(false)?;
            let inst = Instance::new(&cli.instance);
            let mut u = repo::account(&inst, &seed)?;
            u["account_pin"] = account::pin(&inst, &seed).to_string().into();
            print(json, &u, |u| print_usage(&inst.base, u))
        }
        Cmd::Pins { search, favorites, rebuild } => {
            let seed = load_seed(false)?;
            let inst = Instance::new(&cli.instance).with_fresh(fresh(false));
            let (mut book, late) = account::sync(&inst, &seed, if rebuild { account::Look::Always } else { account::Look::Lost })?;
            if let Some(e) = late {
                eprintln!("this list is ahead of the one in your account, which is not up to date yet: {e:#}");
            }
            let rows = account::list(&mut book, &inst.base, &search, favorites)?;
            print(json, &rows, |rows| {
                for r in rows {
                    let name = if r.name.is_empty() { "-".into() } else { shown(&r.name) };
                    let star = if r.favorite { "\t*" } else { "" };
                    println!("{}\t{}\tv{}\t{}\t{}\t{name}{star}", r.pin, r.kind, r.n, repo::human(r.size), &kunai_core::util::rfc3339(r.updated)[..10]);
                }
            })
        }
        Cmd::Claim { link } => claim_cmd(&cli.instance, json, &link, "claim"),
        Cmd::Unclaim { link } => claim_cmd(&cli.instance, json, &link, "unclaim"),
        Cmd::Update { link, file, title, lang, accept_rollback, take, made } => {
            let Some(files) = folder(&file, &take)? else {
                return update_text(&cli.instance, json, &link, &file, title, lang, accept_rollback, &made);
            };
            // One file goes over the same file, never over a folder.
            let lone = if std::path::Path::new(&file).is_dir() { None } else { files.keys().next().cloned() };
            let (l, inst) = parse_link(&link, &cli.instance)?;
            let mut inst = inst.with_fresh(fresh(accept_rollback));
            let seed = load_seed(false)?;
            let pin = own_pin(&inst, &l)?;
            account::not_account(&seed, &pin)?;
            let found = scan_repo(&files)?;
            inst.with = made.with(&inst)?;
            let p = repo::update_tree(
                &inst,
                &seed,
                &pin,
                title,
                &|root, state| {
                    let mut src = |c: &kunai_core::cids::Cid| inst.block(c);
                    if let Some(name) = &lone
                        && !holds_only(&mut src, state.record.tree, root, name)?
                    {
                        bail!(
                            "{file} is large or not text, so it can only replace a pin that holds this one file, {name}: update the pin with a folder, or publish the file as a new pin"
                        );
                    }
                    Ok(repo::TreeDraft {
                        findings: found.clone(),
                        ..dir::build_update(&mut src, state.record.tree, &rekey::floors(&seed, &pin, state)?, &files, root)?
                    })
                },
                &repo::show_progress,
            )?;
            account::pin_changed(&inst.base, &seed, &pin);
            report_upload(&p);
            print(json, &p, |p| println!("{}", p.published.permanent))?;
            p.published.say_kept();
            Ok(())
        }
        Cmd::Get { link, output, range, of, accept_rollback } => {
            let (l, inst) = parse_link(&given::one(link.as_deref())?, &cli.instance)?;
            let inst = inst.with_fresh(fresh(accept_rollback));
            let r = of.of(&inst, open(&inst, &l)?)?;
            if let Some(spec) = range {
                let part = |out: &mut dyn std::io::Write| read_part(&inst, &r, l.path.as_deref().unwrap_or(""), out, |size| parse_range(&spec, size));
                return match output {
                    Some(o) => dir::replace_file(&o, part),
                    None => part(&mut std::io::stdout()),
                };
            }
            let rv = dir::open_version(&inst, &r)?;
            if !rv.access.whole_pin() {
                eprintln!(
                    "this link covers one path of a pin: it is checked to belong to the signed version; names above it are not shown and were not checked"
                );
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
        Cmd::Wait { link, after, timeout, exec } => wait_cmd(json, &cli.instance, &given::one(link.as_deref())?, after, timeout.as_deref(), exec.as_deref()),
        Cmd::Mcp => mcp::serve(&cli.instance),
        Cmd::Diff { link, of, from, to, path, name_only, accept_rollback } => {
            let (l, inst) = parse_link(&given::one(link.as_deref())?, &cli.instance)?;
            let inst = inst.with_fresh(fresh(accept_rollback));
            let r = of.of(&inst, open(&inst, &l)?)?;
            let path = path.or(l.path.clone()).unwrap_or_default();
            diff_cmd(json, &inst, &r, from, to, &path, name_only)
        }
        Cmd::History { link, of, path, accept_rollback } => {
            let (l, inst) = parse_link(&given::one(link.as_deref())?, &cli.instance)?;
            let inst = inst.with_fresh(fresh(accept_rollback));
            let r = of.of(&inst, open(&inst, &l)?)?;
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
                        shown(e.title.as_deref().unwrap_or("-")),
                        if e.available { "" } else { "\t(removed)" }
                    );
                }
            })
        }
        Cmd::Share { pin, path, expires, window, of, label, allow_fork, allow_secrets, accept_rollback } => {
            let life = lifetime(&expires)?;
            let window = window.map(|w| span(&w).with_context(|| format!("{w:?} is not a length of time: give 10m, 1h or 1d"))).transpose()?;
            let (l, inst) = parse_link(&pin, &cli.instance)?;
            let inst = inst.with_fresh(fresh(accept_rollback));
            let pin = own_pin(&inst, &l)?;
            let seed = load_seed(false)?;
            let ask = share::Ask {
                path: path.or(l.path).unwrap_or_default(),
                expires: life.map(|s| now() + s),
                window,
                version: of.version,
                follow: of.named(),
                label,
                fork: allow_fork,
            };
            let made = share_cmd(&inst, &seed, &pin, &ask, allow_secrets)?;
            print(json, &made, |m| println!("{}", m.link))?;
            pass_on();
            let me = seed.clone();
            stamp::after_share(&inst, &seed, move |inst| of.of(inst, Reader::owner(&me, &pin, Which::Latest)?));
            Ok(())
        }
        Cmd::Fork { link, no_history, account, share, allow_secrets } => {
            if let Some(ran) = fork::run_clean()? {
                std::process::exit(ran.code().unwrap_or(1));
            }
            let life = share.as_deref().map(lifetime).transpose()?;
            let (l, from) = parse_link(&given::one(link.as_deref())?, &cli.instance)?;
            let from = from.with_fresh(fresh(false));
            let to = Instance::new(&cli.instance).with_fresh(fresh(false));
            let account = Linking::of(account);
            let f = fork::fork(&from, &to, || load_seed(true), &l, fork::How { account, no_history }, &repo::show_progress)?;
            let seed = load_seed(false)?;
            warn(&f.found, "line");
            eprintln!("forked from {}, version {}: the fork says so to everybody who can read it", f.forked_from.pin, f.forked_from.version);
            let link = life.map(|l| share_new(&to, &seed, &f.published, l, allow_secrets)).transpose()?;
            print_published(json, &f, &to, &seed, &f.published, link)
        }
        Cmd::Links { pin } => {
            let (l, inst) = parse_link(&pin, &cli.instance)?;
            let pin = own_pin(&inst, &l)?;
            let (rows, limit) = share::list(&inst, &load_seed(false)?, &pin)?;
            print(json, &serde_json::json!({ "links": rows, "limit": limit }), |_| {
                if rows.is_empty() {
                    eprintln!("no share links: only you can open this pin");
                }
                let t = now();
                for r in &rows {
                    let what = if r.path.is_empty() { "whole pin".into() } else { shown(&r.path) };
                    let version = match (&r.follows, &r.version) {
                        (Some(f), _) => format!(" ({})", shown(f.trim_start_matches("refs/").trim_start_matches("heads/"))),
                        (_, Some(_)) => " (one version)".into(),
                        _ => String::new(),
                    };
                    let ends = r.ends.map_or("no end".into(), |e| format!("ends in {}", human_span(e.saturating_sub(t))));
                    let used = r.last_used.map_or("never used".into(), |u| format!("used {} ago", human_span(t.saturating_sub(u))));
                    let fork = if r.fork { " (may be forked)" } else { "" };
                    println!("{}\t{what}{version}{fork}\t{ends}\t{used}\t{}", r.short, shown(r.label.as_deref().unwrap_or("-")));
                }
            })
        }
        Cmd::Unshare { pin, link } => unshare_cmd(json, &cli.instance, pin.as_deref(), link.as_deref()),
        Cmd::Rekey { pin, path, accept_rollback } => {
            let (l, inst) = parse_link(&pin, &cli.instance)?;
            let inst = inst.with_fresh(fresh(accept_rollback));
            let seed = load_seed(false)?;
            let pin = own_pin(&inst, &l)?;
            let r = rekey::rekey(&inst, &seed, &pin, &path.or(l.path).unwrap_or_default(), &repo::show_progress)?;
            account::pin_changed(&inst.base, &seed, &pin);
            eprintln!("version {} seals {} under new keys: a key kept from before opens nothing in it or after it", r.published.n, covers(&r.path));
            let old = r.published.n - 1;
            eprintln!(
                "{} readable with the old key; `kunai unpin --version <n>` takes one off this instance",
                if old == 1 { "version 1 stays".to_string() } else { format!("versions 1 to {old} stay") }
            );
            if !r.ended.is_empty() {
                eprintln!("{} to it ended; `kunai share` makes new ones", plural(r.ended.len() as u64, "share link"));
            }
            for a in &r.above {
                eprintln!("the link {} to {} still opens it, and so does a key kept from there: re-key that to end both", a.short, covers(&a.path));
            }
            print(json, &r, |r| println!("{}", r.published.permanent))
        }
        Cmd::New => {
            let seed = load_seed(true)?;
            let inst = Instance::new(&cli.instance);
            let pin = kunai_cli::new_pin(&inst, &seed)?;
            let to = kunai_cli::remote_helper::remote::address(&inst.base, &pin);
            print(json, &serde_json::json!({ "pin": pin.to_string(), "remote": to }), |_| println!("{to}"))
        }
        Cmd::Branches { pin, default } => {
            let (inst, seed, pin) = mine(&pin, &cli.instance)?;
            if let Some(d) = &default {
                names::set_default(&inst, &seed, &pin, d)?;
                account::pin_changed(&inst.base, &seed, &pin);
            }
            list_names(json, &names::list(&inst, &seed, &pin, false)?)
        }
        Cmd::Compression { pin, set } => {
            let (inst, seed, pin) = mine(&pin, &cli.instance)?;
            account::not_account(&seed, &pin)?;
            let on = names::compression(&inst, &seed, &pin, set.map(|s| s == "on"))?;
            print(json, &serde_json::json!({ "pin": pin.to_string(), "compression": on }), |_| println!("{}", if on { "on" } else { "off" }))
        }
        Cmd::Tags { pin } => {
            let (inst, seed, pin) = mine(&pin, &cli.instance)?;
            list_names(json, &names::list(&inst, &seed, &pin, true)?)
        }
        Cmd::Prune { pin, yes } => prune_cmd(json, &cli.instance, &pin, yes),
        Cmd::Unpin { link, version } => {
            let (l, inst) = parse_link(&link, &cli.instance)?;
            let seed = load_seed(false)?;
            let pin = own_pin(&inst, &l)?;
            account::not_account(&seed, &pin)?;
            let v = unpin(&inst, &seed, &pin, version)?;
            account::pin_changed(&inst.base, &seed, &pin);
            print(json, &v, |_| {
                println!("removed {} from {}", version.map(|n| format!("version {n} of {pin}")).unwrap_or_else(|| pin.to_string()), inst.base);
                eprintln!("Copies that other IPFS nodes already fetched are outside this instance's control.");
            })
        }
        Cmd::Verify { link, of, gateway, accept_rollback } => {
            let (l, inst) = parse_link(&given::one(link.as_deref())?, &cli.instance)?;
            let (src, name): (Box<dyn Source>, String) = match &gateway {
                Some(g) => (Box::new(Gateway::new(g)), g.clone()),
                None => (Box::new(Instance::new(&inst.base)), inst.base.clone()),
            };
            let src = Checked::accepting(src.as_ref(), SeenSeqs::default_store(), accept_rollback);
            let r = of.of(&src, open::open_with(&inst, &l, &src)?)?;
            // Through a gateway, a proof is found in the pin itself.
            let rep = verify_report(stamp::Where { inst: &inst, src: &src, gateway: gateway.is_some() }, &r, name)?;
            print(json, &rep, |r| {
                println!("verified via {}", r.source);
                println!("  signer   {}", r.signer);
                println!("  version  v{} of {}  {}", r.n, r.latest, r.version);
                println!("  content  {} ({})", r.content, r.checked);
                println!("  git ID   {} ({})", r.content_id.id, r.content_id.kind);
                println!("  time     {}", r.proof.line());
                if let Some(a) = &r.after {
                    println!("  after    {}", a.line());
                }
                print_whence(&r.whence);
                println!("  history  {} versions, each signed and linked", r.history.len());
                println!("  latest   the source's word: signatures cannot show that no newer version exists;");
                println!("           this machine refuses a head older than one it has verified before");
            })
        }
        Cmd::Stamp { pin, version, upgrade } => stamp_cmd(json, &cli.instance, pin.as_deref(), version, upgrade),
        Cmd::Proof { link, of } => {
            let done = given::one(link.as_deref()).and_then(|l| parse_link(&l, &cli.instance)).and_then(|(l, inst)| {
                let inst = inst.with_fresh(fresh(false));
                stamp::proof(&inst, &of.of(&inst, open(&inst, &l)?)?)
            });
            let p = done.inspect_err(|e| {
                if json {
                    println!("{:#}", stamp::failure(e));
                }
            })?;
            if let Some(none) = p.missing() {
                let e = none.into();
                if json {
                    let mut v = stamp::failure(&e);
                    v["whence"] = serde_json::to_value(&p.whence)?;
                    println!("{v:#}");
                } else {
                    print_whence(&p.whence);
                }
                return Err(e);
            }
            print(json, &p, |p| {
                println!("{}", p.proof.line());
                if let Some(a) = &p.after {
                    println!("{}", a.line());
                }
                println!("  version    v{}  {}", p.n, p.version);
                if !p.proof.calendars.is_empty() {
                    println!("  calendars  {}", p.proof.calendars.join(", "));
                }
                if let Some(h) = &p.proof.block_hash {
                    println!("  header     {h}");
                    println!("             {} agree on it", p.proof.sources.join(" and "));
                }
                println!("Author says {}", p.author_says);
                print_whence(&p.whence);
            })?;
            if let Some(w) = &p.warning {
                eprintln!("warning: {w}");
            }
            Ok(())
        }
        Cmd::Compare { a, b } => compare_cmd(json, &cli.instance, a.as_deref(), b.as_deref()),
        Cmd::CheckApp { address, manifest } => check_app_cmd(json, address.as_deref().unwrap_or(&cli.instance), manifest.as_deref()),
        Cmd::Key { cmd } => match cmd {
            KeyCmd::New { phrase } => kunai_cli::phrase::new(phrase),
            KeyCmd::Phrase => kunai_cli::phrase::write_down(&load_seed(false)?),
            KeyCmd::Restore => kunai_cli::phrase::restore(),
            KeyCmd::Agent { name: None, .. } => print(json, &agent::list(&cli.instance)?, |l| l.iter().for_each(|a| println!("{}", a.agent))),
            KeyCmd::Agent { name: Some(name), file, print: out } => {
                if file.is_none() && !out {
                    bail!("name a file for the seed: kunai key agent {name} <file>. `--print` prints it instead");
                }
                let a = agent::make(&cli.instance, &name, file, out)?;
                agent::say(&a);
                print(json, &a, |a| {
                    if let Some(s) = &a.seed {
                        println!("{s}");
                    }
                })
            }
            KeyCmd::Export => {
                println!("{}", load_seed(false)?.to_text());
                Ok(())
            }
            KeyCmd::Path => {
                println!("{}", kunai_cli::key_dir().join("seed").display());
                Ok(())
            }
        },
    }
}
