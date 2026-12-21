use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use kunai_cli::*;
use kunai_core::lang::{guess, meta_for};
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
    /// Publish a file (or - for stdin) as a new pin. Private by default; prints the share link.
    Publish {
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
    },
    /// Publish a new version of a pin you own.
    Update {
        link: String,
        file: String,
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
    /// Fetch a pin, verify every hash and signature, decrypt locally, print the text.
    Get {
        link: String,
        /// Accept a head older than one this machine verified before (after the
        /// instance was restored from a backup). Says which sequence is accepted
        /// and which is abandoned; later versions are lost on that instance.
        #[arg(long)]
        accept_rollback: bool,
    },
    /// List a pin's versions, verified back to version 1.
    History {
        link: String,
        /// Accept a head older than one this machine verified before (after the
        /// instance was restored from a backup). Says which sequence is accepted
        /// and which is abandoned; later versions are lost on that instance.
        #[arg(long)]
        accept_rollback: bool,
    },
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

fn main() -> Result<()> {
    let cli = Cli::parse();
    let json = cli.json;
    match cli.cmd {
        Cmd::Publish { file, public, title, lang, allow_secrets } => {
            let text = read_input(&file)?;
            check_secrets(&text, public, allow_secrets)?;
            let lang = lang.unwrap_or_else(|| guess(&String::from_utf8_lossy(&text)).to_string());
            let seed = load_seed(true)?;
            let inst = Instance::new(&cli.instance).with_fresh(fresh(false));
            let p = publish_new(&inst, &seed, &text, meta_for(&lang, title), !public)?;
            print(json, &p, |p| println!("{}", p.link))
        }
        Cmd::Update { link, file, title, lang, allow_secrets, accept_rollback } => {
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
        Cmd::Get { link, accept_rollback } => {
            let (l, inst) = parse_link(&link, &cli.instance)?;
            let inst = inst.with_fresh(fresh(accept_rollback));
            let g = get(&inst, &inst.base, &l)?;
            print(json, &g, |g| print!("{}", g.text))
        }
        Cmd::History { link, accept_rollback } => {
            let (l, inst) = parse_link(&link, &cli.instance)?;
            let inst = inst.with_fresh(fresh(accept_rollback));
            let pin = pin_of(&l.target, &inst)?;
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
