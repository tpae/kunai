//! The command line: commands, options and their help.

use super::*;

#[derive(Parser)]
#[command(name = "kunai", version, about = "Publish, fetch and verify kunai pins")]
pub struct Cli {
    /// Instance to talk to when a link does not name one.
    #[arg(long, global = true, env = "KUNAI_INSTANCE", default_value = DEFAULT_INSTANCE)]
    pub instance: String,
    /// Print JSON instead of plain text.
    #[arg(long, global = true)]
    pub json: bool,
    /// Use the seed of this agent, one that got it by `kunai key agent`, in
    /// place of your own: to list, open and change its pins.
    #[arg(long, global = true, value_name = "NAME", env = "KUNAI_AGENT")]
    pub agent: Option<String>,
    #[command(subcommand)]
    pub cmd: Cmd,
}

#[derive(Subcommand)]
pub enum Cmd {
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
    /// Check that an instance serves exactly the web app of a release on
    /// GitHub, and say which one. The app is the code that handles your key
    /// in a browser. Ends with 1 if anything is not as it was released. This
    /// sees what the instance serves to this machine now, and no more.
    CheckApp {
        /// The instance's address, instead of --instance.
        address: Option<String>,
        /// Hold it against this file and not against a release: what
        /// `kunai-server app-manifest` printed for a build of your own.
        #[arg(long, value_name = "FILE")]
        manifest: Option<std::path::PathBuf>,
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
pub struct Of {
    /// What this branch leads to, instead of the default one.
    #[arg(long, conflicts_with_all = ["tag", "version"])]
    pub branch: Option<String>,
    /// What this tag leads to.
    #[arg(long, conflicts_with = "version")]
    pub tag: Option<String>,
    /// The version with this number, on any branch.
    #[arg(long, value_name = "N")]
    pub version: Option<u64>,
}

impl Of {
    pub fn named(&self) -> Option<Named> {
        self.branch.clone().map(Named::Branch).or(self.tag.clone().map(Named::Tag))
    }
    /// `r`, at the version asked for.
    pub fn of(&self, src: &dyn Source, r: Reader) -> Result<Reader> {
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
pub struct Made {
    /// Name a pin or a share link that this was made with; again for more. The
    /// version holds the source's pin ID, version and content ID, sealed: who
    /// can read the pin can read them. A link is used to look these up, and is
    /// stored nowhere. `-` takes those in KUNAI_LINK: other users of the
    /// machine can see an argument.
    #[arg(long = "source", value_name = "PIN or LINK")]
    pub sources: Vec<String>,
    /// Name a recent Bitcoin block in the version, which shows that it was not
    /// made before that block. Two block explorers on the web are asked for it and
    /// learn this machine's address, and nothing of the pin.
    #[arg(long)]
    pub after: bool,
}

impl Made {
    /// Looked up before anything is published.
    pub fn with(&self, inst: &Instance) -> Result<kunai_core::build::With> {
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
pub struct Take {
    /// Take every file of a directory but `.git`.
    #[arg(long)]
    pub include_all: bool,
    /// Take files that `.gitignore` files name.
    #[arg(long)]
    pub no_ignore: bool,
}

impl Take {
    pub fn keep(&self) -> dir::Keep {
        match (self.include_all, self.no_ignore) {
            (true, _) => dir::Keep::All,
            (_, true) => dir::Keep::Ignored,
            _ => dir::Keep::Source,
        }
    }
}

#[derive(Subcommand)]
pub enum KeyCmd {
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
