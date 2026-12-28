use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use kunai_cli::names::Named;
use kunai_cli::*;
use kunai_core::build::{findings, reached};
use kunai_core::fetch::{Source, Which};
use kunai_core::lang::{guess, meta_for};
use kunai_core::records::Finding;
use kunai_core::util::shown;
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
    /// Use the seed of this agent, one that got it by `kunai key agent`, in
    /// place of your own: to list, open and change its pins.
    #[arg(long, global = true, value_name = "NAME", env = "KUNAI_AGENT")]
    agent: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Publish a file (or - for stdin), or a directory as a repository, as a
    /// new pin. Prints the pin's address, which only you can open; with
    /// --share, a share link instead.
    Publish {
        /// A file, `-` for stdin, or a directory. Of a directory, `.git` is
        /// never taken, and what `.gitignore` files name, system files,
        /// files that may hold secrets such as `.env`, dependencies and
        /// build output are left out.
        file: String,
        #[arg(long)]
        title: Option<String>,
        /// Language: markdown, text, rust, python, ... Guessed when omitted.
        #[arg(long)]
        lang: Option<String>,
        /// Link the new pin to your account on this instance: it is kept, and
        /// your account's plan applies to it (see `kunai account`). Without
        /// this a pin that nobody opens is removed after some time. An agent's
        /// key does it unasked; `--account=false` does not.
        #[arg(long, value_name = "true|false", num_args = 0..=1, require_equals = true, default_missing_value = "true")]
        account: Option<bool>,
        /// Do not compress what this pin holds, now or in later versions (see
        /// `kunai compression`).
        #[arg(long)]
        no_compress: bool,
        /// Make a share link too, which ends after 1h, 7d, ... or never.
        #[arg(long, value_name = "EXPIRES")]
        share: Option<String>,
        /// Make the share link although the scan found possible secrets.
        #[arg(long, requires = "share")]
        allow_secrets: bool,
        #[command(flatten)]
        take: Take,
        #[command(flatten)]
        made: Made,
    },
    /// Publish a new version of a pin you own, from a file or a directory.
    Update {
        /// The pin's ID or address.
        #[arg(value_name = "PIN")]
        link: String,
        file: String,
        #[command(flatten)]
        take: Take,
        #[command(flatten)]
        made: Made,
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
        /// A share link, or the address or ID of a pin of yours. `-` reads it
        /// from standard input. Without it, KUNAI_LINK. Other users of the
        /// machine can see an argument, and neither of these.
        link: Option<String>,
        /// Write here instead of printing: a new directory for a repository
        /// (or one directory of it), a file otherwise.
        #[arg(short = 'o', long)]
        output: Option<std::path::PathBuf>,
        /// Only these bytes of one file: <first>-<last> (counted from 0, the
        /// last one included), <first>- or -<count>. Fetches only the blocks
        /// that hold them.
        #[arg(long, value_name = "FIRST-LAST", allow_hyphen_values = true)]
        range: Option<String>,
        #[command(flatten)]
        of: Of,
        /// Accept a head older than one this machine verified before (after the
        /// instance was restored from a backup). Says which sequence is accepted
        /// and which is abandoned; later versions are lost on that instance.
        #[arg(long)]
        accept_rollback: bool,
    },
    /// Wait until what a share link follows has a newer version, then print
    /// that version as `kunai get` does. Without --after, newer than what the
    /// link shows now. Several published at once are given one after another.
    /// The instance learns the link's lookup ID, never the link. Ends with 3
    /// when --timeout runs out first, and with 1 when the link ends.
    Wait {
        /// A share link, or the address or ID of a pin of yours. `-` reads it
        /// from standard input. Without it, KUNAI_LINK. Other users of the
        /// machine can see an argument, and neither of these.
        link: Option<String>,
        /// The next version after this number, which may be there already.
        #[arg(long, value_name = "N")]
        after: Option<u64>,
        /// The longest to wait for a version: 30s, 10m, 2h, ... No limit when
        /// left out.
        #[arg(long, value_name = "TIME")]
        timeout: Option<String>,
        /// Go on waiting, and run this command (with `sh -c`) for each new
        /// version. The content is on its standard input, and KUNAI_NUMBER,
        /// KUNAI_VERSION and KUNAI_PIN say which version it is. Waiting ends
        /// when the command fails.
        #[arg(long, value_name = "COMMAND")]
        exec: Option<String>,
    },
    /// Serve kunai's commands as tools to an agent on this machine, by the
    /// Model Context Protocol over standard input and output. It opens no
    /// port. An agent's client starts this; see docs/agents.md.
    Mcp,
    /// List a pin's versions, verified back to version 1. With --path (or a
    /// link to a path), what that path of a repository was in each version.
    History {
        /// A share link, or the address or ID of a pin of yours. `-` reads it
        /// from standard input. Without it, KUNAI_LINK. Other users of the
        /// machine can see an argument, and neither of these.
        link: Option<String>,
        #[command(flatten)]
        of: Of,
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
        /// A share link, or the address or ID of a pin of yours. `-` reads it
        /// from standard input. Without it, KUNAI_LINK. Other users of the
        /// machine can see an argument, and neither of these.
        link: Option<String>,
        #[command(flatten)]
        of: Of,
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
    /// Make a share link for one of your pins, or for one file or folder in
    /// it. Prints the link. Whoever has it can read what it covers until it
    /// ends or you revoke it. This is the only copy: it cannot be shown again.
    /// Stamps the version if it has no timestamp, as `kunai stamp` does;
    /// KUNAI_CALENDARS=off turns that off.
    Share {
        /// The pin's ID or address.
        pin: String,
        /// A file or folder in the pin. All of it when left out.
        path: Option<String>,
        /// When the link ends: 1h, 1d, 7d, ... or never.
        #[arg(long, default_value = "7d")]
        expires: String,
        /// End this long after the link is first used, too: 10m, 1h, ...
        #[arg(long)]
        window: Option<String>,
        #[command(flatten)]
        of: Of,
        /// A note that only you can read, shown by `kunai links`.
        #[arg(long)]
        label: Option<String>,
        /// Let whoever has the link make a fork: a pin of their own with this
        /// content, which says where it is from. This gives permission and
        /// nothing else. Whoever can read can copy, with or without it.
        #[arg(long)]
        allow_fork: bool,
        /// Make the link although it reaches possible secrets.
        #[arg(long)]
        allow_secrets: bool,
        /// See `kunai get --help`.
        #[arg(long)]
        accept_rollback: bool,
    },
    /// Make a pin of your own with what a share link shows, which says where it
    /// is from to everybody who can read it. A text or a folder is copied as
    /// the link shows it; a repository with its history, so that git can fetch
    /// from the link, merge, and push to the fork. It is a full copy and counts
    /// against your plan. The link has to allow it (kunai share --allow-fork).
    /// The instance is not told that the two pins belong together.
    Fork {
        /// The share link. `-` reads it from standard input. Without it,
        /// KUNAI_LINK. Other users of the machine can see an argument, and
        /// neither of these.
        link: Option<String>,
        /// Take only the version that the link shows, also of a repository.
        #[arg(long)]
        no_history: bool,
        /// Link the new pin to your account on this instance, as `kunai
        /// publish` does.
        #[arg(long, value_name = "true|false", num_args = 0..=1, require_equals = true, default_missing_value = "true")]
        account: Option<bool>,
        /// Make a share link for the fork too, which ends after 1h, 7d, ... or
        /// never.
        #[arg(long, value_name = "EXPIRES")]
        share: Option<String>,
        /// Make the share link although the scan found possible secrets.
        #[arg(long, requires = "share")]
        allow_secrets: bool,
    },
    /// List the share links of one of your pins.
    Links { pin: String },
    /// Turn off a share link: give the link itself, or the pin and the link's
    /// ID from `kunai links`. The link can come from standard input, with `-`,
    /// or from KUNAI_LINK, where other users of the machine do not see it.
    Unshare {
        /// The link, or the pin's ID or address when the ID of the link follows.
        #[arg(value_name = "LINK or PIN")]
        pin: Option<String>,
        // One in 64 of the short IDs starts with a "-".
        #[arg(allow_hyphen_values = true, value_name = "ID")]
        link: Option<String>,
    },
    /// Lock out whoever kept a key of a pin you own, or of one file or
    /// folder in it: everything under the path is sealed again under new keys
    /// and uploaded, as a new version. Share links to it end; make new ones
    /// afterwards. Versions already published stay readable with the old key.
    Rekey {
        /// The pin's ID or address.
        pin: String,
        /// A file or folder in the pin. All of it when left out.
        path: Option<String>,
        /// See `kunai get --help`.
        #[arg(long)]
        accept_rollback: bool,
    },
    /// Print the address of a new pin, to push a git repository to with all of
    /// its history: git remote add kunai $(kunai new); git push kunai --all.
    /// The pin is made by the first push; until then this prints the same one.
    New,
    /// List the branches of a pin you own. The default one has a star.
    Branches {
        pin: String,
        /// Make this branch the default: what the pin's address, new clones
        /// and share links that follow the default branch show.
        #[arg(long, value_name = "BRANCH")]
        default: Option<String>,
    },
    /// Say whether new content of a pin you own is compressed before it is
    /// encrypted, or change it. Compression makes a pin smaller. Turn it off
    /// for a pin where a stranger can add text to a file that also holds a
    /// secret: how much a block shrinks can then tell of the secret. What is
    /// stored already stays as it is.
    Compression {
        pin: String,
        #[arg(value_parser = ["on", "off"])]
        set: Option<String>,
    },
    /// List the tags of a pin you own.
    Tags { pin: String },
    /// Remove the versions of a pin you own that no branch and no tag leads
    /// to: what force pushes and deleted branches left. Lists them and asks
    /// first. Nothing else removes them, and until then they are stored and
    /// counted.
    Prune {
        pin: String,
        /// Do not ask.
        #[arg(long)]
        yes: bool,
    },
    /// Remove one version (--version N) or the whole pin from the instance.
    Unpin {
        /// The pin's ID or address.
        #[arg(value_name = "PIN")]
        link: String,
        #[arg(long)]
        version: Option<u64>,
    },
    /// Verify a pin, against any IPFS gateway with --gateway (no kunai server involved).
    Verify {
        /// A share link, or the address or ID of a pin of yours. `-` reads it
        /// from standard input. Without it, KUNAI_LINK. Other users of the
        /// machine can see an argument, and neither of these.
        link: Option<String>,
        #[command(flatten)]
        of: Of,
        #[arg(long)]
        gateway: Option<String>,
        /// Accept a head older than one this machine verified before (after the
        /// instance was restored from a backup). Says which sequence is accepted
        /// and which is abandoned; later versions are lost on that instance.
        #[arg(long)]
        accept_rollback: bool,
    },
    /// Stamp a version of one of your pins, so that it can be shown later that
    /// it existed by now. The hash of its signed record, and nothing else, goes
    /// from this machine to public OpenTimestamps calendars, and Bitcoin
    /// confirms it within hours. The proof is kept here and on the instance,
    /// which completes it; --upgrade does that from this machine.
    Stamp {
        /// The pin's ID or address. With --upgrade it can be left out: then
        /// every pending proof that this machine keeps is completed.
        #[arg(required_unless_present = "upgrade")]
        pin: Option<String>,
        /// The latest version when left out.
        #[arg(long)]
        version: Option<u64>,
        /// Ask the calendars whether Bitcoin has confirmed a pending proof.
        #[arg(long)]
        upgrade: bool,
    },
    /// Check a version's timestamp, from its content ID to a Bitcoin block
    /// header that two sources agree on, and print by when it existed.
    Proof {
        /// A share link, or the address or ID of a pin of yours. `-` reads it
        /// from standard input. Without it, KUNAI_LINK. Other users of the
        /// machine can see an argument, and neither of these.
        link: Option<String>,
        #[command(flatten)]
        of: Of,
    },
    /// Say of two pins, or two share links, by when each existed, which has the
    /// earlier Bitcoin block, and whether their content is the same.
    Compare {
        /// As for `kunai proof`. With - for both, one line of standard input
        /// each; without both, KUNAI_LINK holds the two with a space between.
        a: Option<String>,
        b: Option<String>,
    },
    /// List your pins, the last changed first. The list is kept in your
    /// account pin, where every device with this key finds it.
    Pins {
        /// Only pins with these words in their name. Runs on this machine.
        #[arg(long, value_name = "WORDS", default_value = "")]
        search: String,
        /// Only the pins you starred.
        #[arg(long)]
        favorites: bool,
        /// Look for every pin again, by asking the instance for each pin
        /// this key can have.
        #[arg(long)]
        rebuild: bool,
    },
    /// Your account on the instance: its plan, limits and what your linked pins store.
    Account,
    /// Link one of your pins to your account on its instance, so your plan applies to it.
    Claim {
        #[arg(value_name = "PIN")]
        link: String,
    },
    /// Unlink one of your pins from your account; it goes back to the instance's default plan.
    Unclaim {
        #[arg(value_name = "PIN")]
        link: String,
    },
    /// Check that an instance serves exactly the web app of a signed release,
    /// and say which one. The app is the code that handles your key in a
    /// browser. Ends with 1 if anything is not as it was signed. This sees
    /// what the instance serves to this machine now, and no more.
    CheckApp {
        /// The instance's address, instead of --instance.
        address: Option<String>,
        /// A file with another public key than the release key, for an
        /// instance whose operator signs builds of their own.
        #[arg(long, value_name = "FILE")]
        key: Option<std::path::PathBuf>,
    },
    /// Manage the key file.
    Key {
        #[command(subcommand)]
        cmd: KeyCmd,
    },
}

/// Which version to show, of a pin you own. A branch and a tag are looked up
/// on this machine: the instance is never told a name.
#[derive(clap::Args)]
struct Of {
    /// What this branch leads to, instead of the default one.
    #[arg(long, conflicts_with_all = ["tag", "version"])]
    branch: Option<String>,
    /// What this tag leads to.
    #[arg(long, conflicts_with = "version")]
    tag: Option<String>,
    /// The version with this number, on any branch.
    #[arg(long, value_name = "N")]
    version: Option<u64>,
}

impl Of {
    fn named(&self) -> Option<Named> {
        self.branch.clone().map(Named::Branch).or(self.tag.clone().map(Named::Tag))
    }
    /// `r`, at the version asked for.
    fn of(&self, src: &dyn Source, r: Reader) -> Result<Reader> {
        let which = match (self.named(), self.version, &r.access) {
            (None, None, _) => return Ok(r),
            (Some(n), _, kunai_core::access::Access::Owner { seed, .. }) => Which::Version(n.find(&names::read_from(src, seed, &r.pin)?.1)?.at),
            (Some(_), ..) => bail!("a share link shows the branch, tag or version it was made for, and no other names; --branch and --tag need a pin of yours"),
            (None, Some(n), kunai_core::access::Access::Owner { .. }) => Which::Version(kunai_core::fetch::at(src, &r.pin, Which::Number(n), now())?.cid),
            (None, Some(n), _) => {
                let tip = kunai_core::fetch::at(src, &r.pin, r.which, now())?;
                Which::Version(kunai_core::fetch::behind(src, &r.pin, (tip.cid, tip.version), n)?.0)
            }
        };
        Ok(r.at(which))
    }
}

/// What a version says of its making.
#[derive(clap::Args)]
struct Made {
    /// Name a pin or a share link that this was made with; again for more. The
    /// version holds the source's pin ID, version and content ID, sealed: who
    /// can read the pin can read them. A link is used to look these up, and is
    /// stored nowhere. `-` takes those in KUNAI_LINK: other users of the
    /// machine can see an argument.
    #[arg(long = "source", value_name = "PIN or LINK")]
    sources: Vec<String>,
    /// Name a recent Bitcoin block in the version, which shows that it was not
    /// made before that block. Two block explorers on the web are asked for it and
    /// learn this machine's address, and nothing of the pin.
    #[arg(long)]
    after: bool,
}

impl Made {
    /// Looked up before anything is published.
    fn with(&self, inst: &Instance) -> Result<kunai_core::build::With> {
        let mut sources: Vec<kunai_core::records::Cited> = vec![];
        let mut set = vec![];
        for s in &self.sources {
            if s == "-" { set.extend(given::set()?) } else { set.push(given::argument(s)) }
        }
        for (i, s) in set.iter().enumerate() {
            // The link itself is not repeated: an error may be logged.
            let c = stamp::cite(s, &inst.base).with_context(|| format!("looking up source {}", i + 1))?;
            if !sources.contains(&c) {
                sources.push(c);
            }
        }
        if sources.len() > kunai_core::records::MAX_SOURCES {
            bail!("a version names at most {} sources", kunai_core::records::MAX_SOURCES);
        }
        Ok(kunai_core::build::With { after: self.after.then(|| stamp::after(inst)).transpose()?, sources, ..Default::default() })
    }
}

/// What to take from a directory besides its source.
#[derive(clap::Args)]
struct Take {
    /// Take every file of a directory but `.git`.
    #[arg(long)]
    include_all: bool,
    /// Take files that `.gitignore` files name.
    #[arg(long)]
    no_ignore: bool,
}

impl Take {
    fn keep(&self) -> dir::Keep {
        match (self.include_all, self.no_ignore) {
            (true, _) => dir::Keep::All,
            (_, true) => dir::Keep::Ignored,
            _ => dir::Keep::Source,
        }
    }
}

#[derive(Subcommand)]
enum KeyCmd {
    /// Create a key file if there is none, and offer its recovery phrase: the
    /// key as 24 words to write on paper.
    #[command(alias = "init")]
    New {
        /// Show the recovery phrase without asking, and ask on stdin for a few
        /// of its words.
        #[arg(long)]
        phrase: bool,
    },
    /// Show the recovery phrase of the key that is here, and check that it was
    /// written down.
    Phrase,
    /// Bring a key back from its recovery phrase (or from a key file's text),
    /// read from stdin.
    Restore,
    /// Make the seed of an agent of yours, from your own by the agent's name:
    /// the agent has pins and an account like any user, and you can open its
    /// pins with --agent. Your own seed cannot be found from it. Without a
    /// name, list your agents.
    Agent {
        /// 1 to 64 lowercase letters, digits and -. It is kept encrypted in
        /// your account pin.
        name: Option<String>,
        /// Where to write the seed: a file that is not there yet, which only
        /// you will be able to read.
        #[arg(requires = "name", conflicts_with = "print")]
        file: Option<std::path::PathBuf>,
        /// Print the seed, instead of writing it to a file. Whoever sees it can
        /// use it.
        #[arg(long, requires = "name")]
        print: bool,
    },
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

/// Publish one text as a pin of its own.
#[allow(clippy::too_many_arguments)]
fn publish_text(
    instance: &str,
    json: bool,
    file: &str,
    title: Option<String>,
    lang: Option<String>,
    account: Option<bool>,
    no_compress: bool,
    life: Option<Option<u64>>,
    allow_secrets: bool,
    made: &Made,
) -> Result<()> {
    let text = read_input(file)?;
    let found = scan_text(&text);
    let lang = lang.unwrap_or_else(|| guess(&String::from_utf8_lossy(&text)).to_string());
    let seed = load_seed(true)?;
    let mut inst = Instance::new(instance).with_fresh(fresh(false));
    inst.plain |= no_compress;
    inst.with = made.with(&inst)?;
    let account = Linking::of(account);
    let p = publish_new_in(&inst, &seed, &text, meta_for(&lang, title), &found, account)?;
    let pin = kunai_core::pinid::PinId::parse(&p.pin)?;
    account::pin_changed(&inst.base, &seed, &pin);
    let link = life.map(|l| share_new(&inst, &seed, &p, l, allow_secrets)).transpose()?;
    print_published(json, &p, &inst, &seed, &p, link)
}

/// Publish one text as the next version of a pin.
#[allow(clippy::too_many_arguments)]
fn update_text(
    instance: &str,
    json: bool,
    link: &str,
    file: &str,
    title: Option<String>,
    lang: Option<String>,
    accept_rollback: bool,
    made: &Made,
) -> Result<()> {
    let text = read_input(file)?;
    let (l, inst) = parse_link(link, instance)?;
    let mut inst = inst.with_fresh(fresh(accept_rollback));
    let seed = load_seed(false)?;
    let pin = own_pin(&inst, &l)?;
    account::not_account(&seed, &pin)?;
    inst.with = made.with(&inst)?;
    let found = scan_text(&text);
    let meta = (title.is_some() || lang.is_some()).then(|| meta_for(lang.as_deref().unwrap_or_else(|| guess(&String::from_utf8_lossy(&text))), title));
    let p = update(&inst, &seed, &pin, &text, meta, &found)?;
    account::pin_changed(&inst.base, &seed, &pin);
    print(json, &p, |p| println!("{}", p.permanent))?;
    p.say_kept();
    Ok(())
}

fn check_app_cmd(json: bool, instance: &str, key: Option<&std::path::Path>) -> Result<()> {
    let line = match key {
        Some(p) => std::fs::read_to_string(p).with_context(|| format!("reading {}", p.display()))?,
        None => release::RELEASE_KEY.to_string(),
    };
    let key = release::public_key(&line).with_context(|| match key {
        Some(p) => p.display().to_string(),
        None => "this kunai was built before there was a release key; name one with --key".into(),
    })?;
    let r = release::check_app(instance, &key)?;
    print(json, &r, |r| {
        println!("{} serves kunai {}, build {}", r.instance, shown(&r.version), r.build);
        if r.wrong.is_empty() {
            println!("  signed   the release key signed this build");
            println!("  files    all {} are the ones that were signed", r.files);
            println!("  pages    {} load those files, each by its hash, and nothing else", r.pages);
            println!("This is what it serves to this machine, now. It could serve somebody else something else.");
        }
    })?;
    let mine = env!("CARGO_PKG_VERSION");
    if r.wrong.is_empty() && r.version != mine {
        eprintln!("this kunai is {mine}: see which release is the newest");
    }
    if !r.wrong.is_empty() {
        for w in &r.wrong {
            eprintln!("WRONG  {}", shown(w));
        }
        bail!("{} does not serve a signed release: {} wrong", r.instance, plural(r.wrong.len() as u64, "thing"));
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

fn stamp_cmd(json: bool, instance: &str, pin: Option<&str>, version: Option<u64>, upgrade: bool) -> Result<()> {
    let seed = load_seed(false)?;
    let tell = |s: &stamp::Stamped| {
        for w in &s.warnings {
            eprintln!("warning: {w}");
        }
        for f in &s.failed {
            eprintln!("{}: {}", f.calendar, f.why);
        }
        let what = s.n.map_or_else(|| s.version.clone(), |n| format!("version {n}"));
        match (&s.existed_by, s.block) {
            (Some(by), Some(block)) => println!("{what}: Existed by {by}, block {block}"),
            (None, Some(block)) => println!("{what}: the proof names block {block}, which was not checked"),
            _ if s.sent => println!("{what}: sent to be stamped. Bitcoin confirms it within hours; it proves nothing until then"),
            _ => println!("{what}: Timestamp pending: it proves nothing yet"),
        }
    };
    let Some(pin) = pin else {
        if version.is_some() {
            bail!("--version needs a pin");
        }
        let all = stamp::upgrade_all(&Instance::new(instance), &seed)?;
        return print(json, &serde_json::json!({ "proofs": all }), |_| {
            if all.is_empty() {
                println!("no proof on this machine is pending");
            }
            all.iter().for_each(tell);
        });
    };
    let (l, inst) = parse_link(pin, instance)?;
    let inst = inst.with_fresh(fresh(false));
    let pin = own_pin(&inst, &l)?;
    let which = version.map_or_else(|| open::which_of(&l.target), Which::Number);
    let s = stamp::stamp(&inst, &seed, &Reader::owner(&seed, &pin, which)?, upgrade)?;
    print(json, &s, |_| tell(&s))
}

fn compare_cmd(json: bool, instance: &str, a: Option<&str>, b: Option<&str>) -> Result<()> {
    let [a, b] = given::all([a, b])?;
    let side = |name: &str, link: &str| -> Result<stamp::Side> {
        let (l, inst) = parse_link(link, instance)?;
        let inst = inst.with_fresh(fresh(false));
        stamp::side(&inst, &open(&inst, &l)?, l.path.as_deref().unwrap_or("")).with_context(|| format!("reading {name}"))
    };
    let c = stamp::compare(side("A", &a)?, side("B", &b)?);
    print(json, &c, |c| {
        for (name, s) in [("A", &c.a), ("B", &c.b)] {
            println!("{name}  {}", s.report.proof.line());
            println!("   version  v{}  {}", s.report.n, s.report.version);
            println!(
                "   content  {} ({}{})",
                s.content.id,
                s.content.kind,
                if s.content.read { "" } else { ", as its signer has it: the files were not read" }
            );
        }
        println!("{}", c.says);
    })?;
    if [&c.a, &c.b].iter().any(|s| s.report.proof.state == "failed") {
        bail!("a proof failed its check, so this says nothing about which block is earlier");
    }
    Ok(())
}

/// By the link alone, or by the pin and what names the link in its list.
fn unshare_cmd(json: bool, instance: &str, pin: Option<&str>, link: Option<&str>) -> Result<()> {
    let first = pin.map(|p| if p == "-" { given::one(Some(p)) } else { Ok(given::argument(p)) }).transpose()?;
    let (pin, link) = match (first, link) {
        (Some(p), None) if given::is_share_link(&p) => (None, p),
        (Some(p), None) => (Some(p), given::one(None).context("give the link itself, or the pin and the link's ID")?),
        (p, l) => (p, given::one(l)?),
    };
    let r = match pin {
        Some(pin) => {
            let (l, inst) = parse_link(&pin, instance)?;
            let pin = own_pin(&inst, &l)?;
            let seed = load_seed(false)?;
            let r = share::find(&share::list(&inst, &seed, &pin)?.0, &link)?;
            share::revoke(&inst, &seed, &pin, &kunai_core::cids::parse(&r.id)?)?;
            r
        }
        None => {
            let (l, inst) = parse_link(&link, instance)?;
            share::revoke_link(&inst, &load_seed(false)?, &l)?
        }
    };
    print(json, &serde_json::json!({ "revoked": r.id }), |_| println!("revoked {}: that link no longer opens {}", r.short, covers(&r.path)))
}

/// Seconds in `10m`, `1h`, `7d`.
fn span(s: &str) -> Option<u64> {
    let (n, unit) = s.split_at_checked(s.len().checked_sub(1)?)?;
    let unit = match unit {
        "m" => 60,
        "h" => 3600,
        "d" => 86_400,
        _ => return None,
    };
    n.bytes().all(|b| b.is_ascii_digit()).then_some(n)?.parse::<u64>().ok().filter(|n| (1..=36_500).contains(n)).map(|n| n * unit)
}

/// Seconds in `30s` too, or in a bare number.
fn seconds(s: &str) -> Option<u64> {
    s.strip_suffix('s').unwrap_or(s).parse().ok().or_else(|| span(s))
}

/// `--expires` and `--share`: seconds from now, or None for `never`.
fn lifetime(s: &str) -> Result<Option<u64>> {
    if s == "never" {
        return Ok(None);
    }
    span(s).map(Some).with_context(|| format!("{s:?} is not a time a link can end after: give 1h, 7d or never"))
}

fn plural(n: u64, unit: &str) -> String {
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

/// About how long `secs` is.
fn human_span(secs: u64) -> String {
    match secs {
        0..60 => "less than a minute".into(),
        60..3600 => plural(secs / 60, "minute"),
        3600..86_400 => plural(secs / 3600, "hour"),
        _ => plural(secs / 86_400, "day"),
    }
}

fn covers(path: &str) -> &str {
    if path.is_empty() { "the whole pin" } else { path }
}

/// Make a link unless it reaches something the scans found, and say on
/// stderr what it is.
fn share_cmd(inst: &Instance, seed: &kunai_core::keys::Seed, pin: &kunai_core::pinid::PinId, ask: &share::Ask, allow_secrets: bool) -> Result<share::NewLink> {
    let found = share::findings(inst, seed, pin, ask)?;
    let found = reached(&found, ask.path.trim_matches('/'), ask.version);
    if !found.is_empty() && !allow_secrets {
        for f in &found {
            let path = if f.path.is_empty() { "line" } else { &f.path };
            eprintln!("warning: {path}:{} looked like a {} in version {}", f.line, f.kind, f.n);
        }
        bail!("this link would show possible secrets to whoever has it, in older versions too; --allow-secrets makes it anyway");
    }
    let l = share::create(inst, seed, pin, ask)?;
    let ends = match l.expires {
        Some(e) => format!("ends in {}", human_span(e.saturating_sub(now()) + 30)),
        None => "has no end".into(),
    };
    let window = l.window.map(|w| format!(", or {} after it is first used", human_span(w))).unwrap_or_default();
    eprintln!("this link shows {} and {ends}{window}. ID {}", covers(&l.path), l.short);
    Ok(l)
}

/// The last thing that is said of a new link. A model takes what a command
/// printed, and what it wrote between two commands, for something that its
/// reader saw (D392).
fn pass_on() {
    eprintln!(
        "Pass the link on: put it in the message that ends your turn, also if you wrote it between two commands before. Whoever you work for may see neither that nor what this command printed, and it cannot be shown again."
    );
}

/// A link for a pin just published. The pin is there whatever happens now.
fn share_new(inst: &Instance, seed: &kunai_core::keys::Seed, p: &Published, life: Option<u64>, allow_secrets: bool) -> Result<share::NewLink> {
    let pin = kunai_core::pinid::PinId::parse(&p.pin)?;
    let ask = share::Ask { expires: life.map(|s| now() + s), ..Default::default() };
    share_cmd(inst, seed, &pin, &ask, allow_secrets).with_context(|| format!("published {}, but made no link", p.address))
}

/// Print what was published: its address, or the link made for it.
fn print_published<T: serde::Serialize>(
    json: bool,
    v: &T,
    inst: &Instance,
    seed: &kunai_core::keys::Seed,
    p: &Published,
    link: Option<share::NewLink>,
) -> Result<()> {
    let address = &p.address;
    let mut j = serde_json::to_value(v)?;
    if let Some(l) = &link {
        j["share"] = serde_json::to_value(l)?;
    }
    print(json, &j, |_| println!("{}", link.as_ref().map_or(address, |l| &l.link)))?;
    p.say_kept();
    if link.is_some() {
        pass_on();
        let (me, version, pin) = (seed.clone(), kunai_core::cids::parse(&p.version)?, kunai_core::pinid::PinId::parse(&p.pin)?);
        stamp::after_share(inst, seed, move |_| Reader::owner(&me, &pin, Which::Version(version)));
    }
    Ok(())
}

fn scan_text(text: &[u8]) -> Vec<Finding> {
    let f = findings("", &kunai_core::scan::scan(&String::from_utf8_lossy(text)));
    warn(&f, "line");
    f
}

/// What `kunai publish` and `kunai update` make a folder of: a directory,
/// or one file that cannot be a pin of one text.
fn folder(file: &str, take: &Take) -> Result<Option<Files>> {
    let path = std::path::Path::new(file);
    if !path.is_dir() {
        return if file == "-" { Ok(None) } else { dir::lone_file(path) };
    }
    let (files, notes) = dir::read_dir(path, take.keep())?;
    for n in &notes {
        eprintln!("{n}");
    }
    Ok(Some(files))
}

type Files = std::collections::BTreeMap<String, repo::FileNode>;

/// Whether the pin holds this one file and no other.
fn holds_only(src: &mut kunai_core::tree::Fetch, root: Option<kunai_core::cids::Cid>, key: &kunai_core::keys::NodeKey, name: &str) -> Result<bool> {
    let Some(root) = root else { return Ok(false) };
    let node = kunai_core::tree::load_node(src, &root, key)?;
    let kids = kunai_core::tree::list_dir(src, &node)?;
    Ok(matches!(&kids[..], [c] if c.entry.name == name))
}

fn scan_repo(files: &Files) -> Result<Vec<Finding>> {
    let f: Vec<Finding> = dir::scan_files(files)?.into_iter().map(|(path, line, kind)| Finding { n: 0, path, line: line as u64, kind }).collect();
    warn(&f, "");
    Ok(f)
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
            dir::replace_file(o, |f| dir::read_file_to(inst, &c, None, f))?;
            let v = serde_json::json!({ "path": path, "bytes": c.entry.size, "version": rv.cid.to_string() });
            return print(json, &v, |_| eprintln!("wrote {} ({} bytes, verified)", o.display(), c.entry.size));
        }
        let w = dir::write_tree(inst, Some(inst), rv, path, o)?;
        return print(json, &w, |w| {
            eprintln!(
                "wrote {}: {} files, {} directories, {} symlinks, {} (every block verified)",
                o.display(),
                w.files,
                w.dirs,
                w.symlinks,
                repo::human(w.bytes)
            )
        });
    }
    let at = dir::resolve(inst, rv, path)?;
    let v = match &at {
        _ if !json => return wait::write_plain(inst, &at, &mut std::io::stdout()),
        dir::At::File(c) => serde_json::json!({ "path": path, "kind": dir::kind_name(c), "size": c.entry.size, "text": wait::text_of(inst, c)? }),
        dir::At::Dir(node) => wait::entries(&dir::list(inst, node)?).into(),
    };
    print(true, &v, |_| {})
}

/// `kunai wait`: one version, or each of them given to a command.
fn wait_cmd(json: bool, instance: &str, link: &str, after: Option<u64>, timeout: Option<&str>, exec: Option<&str>) -> Result<()> {
    let limit = timeout.map(|t| seconds(t).with_context(|| format!("{t:?} is not a length of time: give 30s, 10m or 2h"))).transpose()?;
    let (l, inst) = parse_link(link, instance)?;
    let inst = inst.with_fresh(fresh(false));
    let mut w = wait::Waiter::new(&inst, &l, after)?;
    let path = l.path.as_deref().unwrap_or("");
    loop {
        let r = match w.next(limit.map(|l| std::time::Instant::now() + std::time::Duration::from_secs(l))) {
            Err(e) if json && exec.is_none() && e.is::<wait::TimedOut>() => {
                print(true, &serde_json::json!({ "changed": false, "n": w.after }), |_| {})?;
                return Err(e);
            }
            r => r?,
        };
        let v = wait::show(&inst, &r, path)?;
        match exec {
            Some(c) => v.run(&inst, c, json)?,
            None if json => return print(true, &v.json(&inst)?, |_| {}),
            None => {
                eprintln!("version {}", v.n());
                return v.plain(&inst, &mut std::io::stdout());
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn diff_cmd(json: bool, inst: &Instance, r: &Reader, from: Option<u64>, to: Option<u64>, path: &str, name_only: bool) -> Result<()> {
    let new = dir::open_version(inst, &to.map_or(r.clone(), |n| r.at(Which::Number(n))))?;
    // The version it was built on: the first parent of a merge.
    let old = match (from, new.record.prev) {
        (Some(n), _) => r.at(Which::Number(n)),
        (None, Some(c)) => r.at(Which::Version(c)),
        (None, None) => bail!("version {} has no previous version; pass --from", new.record.n),
    };
    let old = dir::open_version(inst, &old)?;
    let from_n = old.record.n;
    if !new.record.is_tree() || !old.record.is_tree() {
        // Single-file pins: a line diff of the two texts.
        let a = get(inst, &inst.base, &r.at(Which::Version(old.cid)))?;
        let b = get(inst, &inst.base, &r.at(Which::Version(new.cid)))?;
        let h = kunai_core::diff::hunks(&a.text, &b.text);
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
                (Some(a), Some(b)) => serde_json::json!(kunai_core::diff::hunks(&a, &b)),
                _ => serde_json::Value::Null,
            };
        }
        out.push(v);
    }
    print(json, &out, |out| {
        for v in out {
            let (c, p) = (v["change"].as_str().unwrap_or("?"), shown(v["path"].as_str().unwrap_or("?")));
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
    account::not_account(&seed, &pin)?;
    let v = repo::claim(&inst, &seed, &pin, op)?;
    print(json, &v, |v| {
        if v["linked"] == true {
            println!("{pin} is linked to your account on {} ({} plan)", inst.base, v["plan"].as_str().unwrap_or("?"));
        } else {
            println!("{pin} is no longer linked to your account on {} ({} plan)", inst.base, v["plan"].as_str().unwrap_or("?"));
        }
    })
}

/// A pin this key made, by its ID or address.
fn mine(pin: &str, instance: &str) -> Result<(Instance, kunai_core::keys::Seed, kunai_core::pinid::PinId)> {
    let (l, inst) = parse_link(pin, instance)?;
    let inst = inst.with_fresh(fresh(false));
    let seed = load_seed(false)?;
    let pin = own_pin(&inst, &l)?;
    account::not_account(&seed, &pin)?;
    Ok((inst, seed, pin))
}

fn list_names(json: bool, rows: &Vec<names::Row>) -> Result<()> {
    print(json, rows, |rows| {
        for r in rows {
            let star = if r.default { "*" } else { " " };
            println!("{star} {}\t{}\tv{}\t{}", shown(&r.name), &r.commit[..12], r.n, shown(r.title.as_deref().unwrap_or("")));
        }
    })
}

/// List what no name leads to, ask, and remove it.
fn prune_cmd(json: bool, instance: &str, pin: &str, yes: bool) -> Result<()> {
    let (inst, seed, pin) = mine(pin, instance)?;
    let found = names::unreached(&inst, &seed, &pin)?;
    // With --json only the result goes to stdout.
    for u in &found {
        let line = format!("v{}\t{}\t{}\t{}", u.n, &u.commit[..12], &kunai_core::util::rfc3339(u.created)[..10], shown(u.title.as_deref().unwrap_or("")));
        if json { eprintln!("{line}") } else { println!("{line}") }
    }
    if found.is_empty() {
        eprintln!("every version is reached by a branch or a tag; there is nothing to remove");
    } else if !yes {
        eprint!("Remove {} for good? Links to exactly one of them end. [y/N] ", plural(found.len() as u64, "version"));
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer)?;
        if !matches!(answer.trim(), "y" | "Y" | "yes") {
            bail!("nothing was removed");
        }
    }
    let n = if found.is_empty() { 0 } else { names::prune(&inst, &seed, &pin, &found)? };
    print(json, &serde_json::json!({ "pin": pin.to_string(), "pruned": n, "versions": found }), |_| {
        if n > 0 {
            println!("removed {} from {}", plural(n, "version"), inst.base);
            eprintln!("Copies that other IPFS nodes already fetched are outside this instance's control.");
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
    if let Some(p) = u["account_pin"].as_str() {
        println!("  list     kept in your account pin, {p}; `kunai pins` shows it");
    }
    if u["kind"] == "account" {
        println!(
            "  stored   {} in {} linked pins (limit {})",
            repo::human(u["usage"]["bytes"].as_u64().unwrap_or(0)),
            u["usage"]["pins"],
            lim("live_bytes_per_account", true)
        );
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
    /// The git ID that the version holds for what was opened.
    content_id: stamp::Content,
    /// Not a part of what `verify` proves: it says when, not whether.
    proof: stamp::Shown,
    /// The block that it says it was made after.
    after: Option<stamp::NotBefore>,
    #[serde(flatten)]
    whence: stamp::Whence,
    history: Vec<HistoryEntry>,
}

/// Verify one version from the pin ID down and open what the reader covers:
/// a single file whole, a repository's or folder's top directory.
fn verify_report(from: stamp::Where, r: &Reader, source: String) -> Result<Report> {
    let src = from.src;
    let rv = dir::open_version(src, r)?;
    let checked = if rv.record.is_tree() {
        match dir::resolve(src, &rv, "")? {
            dir::At::Dir(_) if rv.access.whole_pin() => "the root directory opens and matches the signed commit; files are checked when read",
            dir::At::Dir(_) => "a folder of the signed version, opened with the link's key; names above it were not checked",
            dir::At::File(c) => {
                kunai_core::tree::read_file_with(&mut |x| src.block(x), &c, &mut |_| Ok(()))?;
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
        content_id: stamp::content(src, &rv, "")?,
        proof: stamp::look(from, r, &rv),
        after: stamp::look_after(from, &rv),
        whence: stamp::whence(from, r, &rv)?,
        history: history(src, r)?,
    })
}

/// What a version says of where it comes from, and what can be checked of it
/// without a link to that.
fn print_whence(w: &stamp::Whence) {
    if let Some(f) = &w.forked_from {
        println!("  forked from  {}", f.line());
    }
    for s in &w.sources {
        println!("  source   {}", s.line());
        if let Some(c) = &s.content {
            println!("           git ID {c}, as this version's author says");
        }
    }
}

/// What `kunai wait` ends with when its time is up (2 is a bad command line).
const TIMED_OUT: u8 = 3;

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
        Cmd::CheckApp { address, key } => check_app_cmd(json, address.as_deref().unwrap_or(&cli.instance), key.as_deref()),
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
