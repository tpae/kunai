//! git-remote-kunai: the remote helper git runs for `kunai://` URLs.
//!
//! Capabilities: `fetch` (objects are made here from verified blocks and
//! written into the repository), `push` (each pushed commit becomes one
//! version) and `option`. Not `import` and `export`: fast-import and fast-export
//! lose raw bytes of commits, such as signatures, and with them the IDs. A
//! share link offers the one name it follows, so that an owner who shares a
//! pin does not share other branches by accident.

pub mod fetch;
pub mod gitdb;
pub mod pack;
pub mod push;
pub mod remote;

use anyhow::{Context, Result, anyhow};
use kunai_core::git;
use std::io::{BufRead, Write};

/// Options git sets with `option`.
#[derive(Debug, Clone)]
pub struct Options {
    pub verbosity: u32,
    pub progress: bool,
    pub dry_run: bool,
    /// All names of a push or none.
    pub atomic: bool,
    pub depth: fetch::Depth,
}

impl Default for Options {
    fn default() -> Self {
        Options { verbosity: 1, progress: false, dry_run: false, atomic: false, depth: Default::default() }
    }
}

/// Run the helper protocol over `input` and `output` for the remote `url`.
pub fn run(url: &str, input: &mut dyn BufRead, output: &mut dyn Write) -> Result<()> {
    // Git gives this program the address as an argument, and writes it into
    // the clone's configuration: this one has no token in it.
    let u = match url {
        "link" | "kunai://link" => remote::parse_url(&crate::given::one(None).context("the remote kunai::link is the share link in KUNAI_LINK")?)?,
        u => remote::parse_url(u)?,
    };
    let blocks: std::sync::Arc<dyn remote::Blocks> = match std::env::var("KUNAI_GATEWAY") {
        Ok(g) if !g.is_empty() => std::sync::Arc::new(remote::GatewayBlocks::new(&g)),
        _ => std::sync::Arc::new(remote::InstanceBlocks::new(&u.base)),
    };
    let mut s = fetch::Session::open(&u, blocks, Some(remote::fresh()))?;
    let mut opts = Options::default();
    let mut line = String::new();
    loop {
        line.clear();
        if input.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let cmd = line.trim_end_matches(['\n', '\r']).to_string();
        if cmd.is_empty() {
            return Ok(());
        }
        if cmd == "capabilities" {
            write!(output, "fetch\npush\noption\n\n")?;
        } else if let Some(rest) = cmd.strip_prefix("option ") {
            let (name, value) = rest.split_once(' ').unwrap_or((rest, ""));
            let ans = match name {
                "verbosity" => {
                    opts.verbosity = value.parse().unwrap_or(1);
                    "ok"
                }
                "progress" => {
                    opts.progress = value == "true";
                    "ok"
                }
                "dry-run" => {
                    opts.dry_run = value == "true";
                    "ok"
                }
                "atomic" => {
                    opts.atomic = value == "true";
                    "ok"
                }
                // 0 is no limit; `git fetch --unshallow` asks for a very large one.
                "depth" => match value.parse() {
                    Ok(n) => {
                        opts.depth.depth = Some(n).filter(|n| *n > 0);
                        "ok"
                    }
                    Err(_) => "unsupported",
                },
                "deepen-relative" => {
                    opts.depth.relative = value == "true";
                    "ok"
                }
                // Git compared what a name must be with what `list` said,
                // and a push moves a name only from there.
                "cloning" | "followtags" | "cas" | "force-if-includes" => "ok",
                _ => "unsupported",
            };
            s.progress = opts.verbosity > 0;
            writeln!(output, "{ans}")?;
        } else if cmd == "list" || cmd == "list for-push" {
            if let Some(l) = s.list()? {
                for n in &l.names {
                    writeln!(output, "{} {}", git::hex(&n.to.id), n.name)?;
                    if !n.to.tags.is_empty() && cmd == "list" {
                        writeln!(output, "{} {}^{{}}", git::hex(&n.to.peeled()?), n.name)?;
                    }
                }
                if let Some(h) = &l.head {
                    writeln!(output, "@{h} HEAD")?;
                }
            }
            writeln!(output)?;
        } else if cmd.starts_with("fetch ") {
            // A batch of fetch lines, ended by a blank line.
            let mut wants = vec![];
            let mut next = cmd;
            loop {
                let mut f = next.splitn(3, ' ').skip(1);
                if let Some(id) = f.next().and_then(git::parse_oid) {
                    wants.push((id, f.next().unwrap_or_default().to_string()));
                }
                line.clear();
                if input.read_line(&mut line)? == 0 || line.trim().is_empty() {
                    break;
                }
                next = line.trim_end_matches(['\n', '\r']).to_string();
            }
            if let Some(keep) = s.fetch(&wants, opts.depth)? {
                writeln!(output, "lock {}", keep.display())?;
            }
            writeln!(output)?;
        } else if cmd.starts_with("push ") {
            let mut specs = vec![cmd.trim_start_matches("push ").to_string()];
            loop {
                line.clear();
                if input.read_line(&mut line)? == 0 || line.trim().is_empty() {
                    break;
                }
                if let Some(p) = line.trim_end().strip_prefix("push ") {
                    specs.push(p.to_string());
                }
            }
            for (dst, res) in push::push(&mut s, &opts, &specs) {
                match res {
                    Ok(()) => writeln!(output, "ok {dst}")?,
                    Err(why) => writeln!(output, "error {dst} {}", quote(&why))?,
                }
            }
            writeln!(output)?;
        } else {
            return Err(anyhow!("unknown command {cmd:?} from git"));
        }
        output.flush()?;
    }
}

/// A reason for an `error` line: C-quoted when it has a newline or quote.
fn quote(s: &str) -> String {
    if !s.contains(['\n', '"', '\\']) {
        return s.to_string();
    }
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
