//! git-remote-kunai: the remote helper git runs for `kunai://` URLs.
//!
//! Capabilities: `fetch` (objects are made here from verified blocks and
//! written into the repository), `push` (each pushed commit becomes one
//! version) and `option`. See DECISIONS.md, D99.

pub mod fetch;
pub mod gitdb;
pub mod pack;
pub mod push;
pub mod remote;

use anyhow::{Result, anyhow};
use std::io::{BufRead, Write};

/// Options git sets with `option`.
#[derive(Debug, Clone)]
pub struct Options {
    pub verbosity: u32,
    pub progress: bool,
    pub dry_run: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { verbosity: 1, progress: false, dry_run: false }
    }
}

/// Run the helper protocol over `input` and `output` for the remote `url`.
pub fn run(url: &str, input: &mut dyn BufRead, output: &mut dyn Write) -> Result<()> {
    let u = remote::parse_url(url)?;
    let blocks: Box<dyn remote::Blocks> = match std::env::var("KUNAI_GATEWAY") {
        Ok(g) if !g.is_empty() => Box::new(remote::GatewayBlocks::new(&g)),
        _ => Box::new(remote::InstanceBlocks::new(&u.base)),
    };
    let link = remote::link_key(&u)?;
    let owner = remote::owner(&u.pin);
    let mut s = fetch::Session {
        url: u,
        blocks,
        fresh: Some(remote::fresh()),
        owner,
        link,
        progress: false,
        listed: None,
        stats: Default::default(),
    };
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
                "cloning" | "followtags" => "ok",
                _ => "unsupported",
            };
            s.progress = opts.verbosity > 0;
            writeln!(output, "{ans}")?;
        } else if cmd == "list" || cmd == "list for-push" {
            let for_push = cmd == "list for-push";
            match s.list()? {
                None => {}
                Some(l) => {
                    // For a push, the pin's real head: a push builds on the
                    // latest version even when its content was removed.
                    let v = if for_push { Some(&l.latest) } else { l.main.as_ref() };
                    if let Some(v) = v {
                        writeln!(output, "{} refs/heads/main", kunai_core::git::hex(&v.commit))?;
                        writeln!(output, "@refs/heads/main HEAD")?;
                    }
                }
            }
            writeln!(output)?;
        } else if cmd.starts_with("fetch ") {
            // A batch of fetch lines, ended by a blank line. There is one
            // ref, so the batch is one walk.
            loop {
                line.clear();
                if input.read_line(&mut line)? == 0 || line.trim().is_empty() {
                    break;
                }
            }
            if let Some(keep) = s.fetch()? {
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
