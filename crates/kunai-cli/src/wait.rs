//! `kunai wait`: hold until what a share link follows has a newer version.
//! The instance is asked by the link's lookup ID whether the pin's record has
//! changed, and nothing it says is believed: the record, the version and the
//! content are read and checked here, as `kunai get` does (D359).

use crate::dir::{self, At};
use crate::open::Reader;
use crate::{Got, Instance, get, now};
use anyhow::{Context, Result, bail};
use kunai_core::cids::Cid;
use kunai_core::fetch::{self, Source, Which};
use kunai_core::grant::Token;
use kunai_core::links::{Link, Target};
use kunai_core::tree::{Child, Kind};
use kunai_core::util::shown;
use std::io::Write;
use std::time::{Duration, Instant};

/// The longest one request asks to be held. Below what proxies and this
/// program's own client allow a request to take.
const HOLD: u64 = 50;

/// How long an instance that does not answer is asked again before the wait
/// fails: longer than a restart takes.
const AWAY: Duration = Duration::from_secs(300);

/// The time was up and there was no newer version.
#[derive(Debug)]
pub struct TimedOut {
    pub n: u64,
}

impl std::fmt::Display for TimedOut {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "no newer version than {} yet", self.n)
    }
}

impl std::error::Error for TimedOut {}

pub struct Waiter<'a> {
    inst: &'a Instance,
    token: Token,
    pub reader: Reader,
    /// The number of the version that the next one comes after.
    pub after: u64,
}

impl<'a> Waiter<'a> {
    /// For what comes after version `after`, or after what the link shows now.
    pub fn new(inst: &'a Instance, link: &Link, after: Option<u64>) -> Result<Self> {
        let Target::Share(token, n) = &link.target else {
            bail!("kunai wait takes a share link; make one with `kunai share`");
        };
        let reader = Reader::shared(inst, token, *n)?;
        if matches!(reader.which, Which::Version(_)) {
            bail!("this link shows one version, which never changes");
        }
        let after = match after {
            Some(n) => n,
            None => fetch::at(inst, &reader.pin, reader.which, now())?.version.n,
        };
        Ok(Waiter { inst, token: token.clone(), reader, after })
    }

    /// The first version after `self.after` on what the link follows, waited
    /// for until `ends`. It becomes the one that the next call goes on from.
    pub fn next(&mut self, ends: Option<Instant>) -> Result<Reader> {
        let (mut away, mut strange) = (None::<Instant>, 0);
        loop {
            let left = ends.map(|e| e.saturating_duration_since(Instant::now()));
            // The instance may start again while it is asked.
            if strange > 0 {
                std::thread::sleep(Duration::from_millis(300 * strange));
            }
            let step = self.look(left);
            match step {
                Ok(Some((cid, n))) => {
                    self.after = n;
                    return Ok(self.reader.at(Which::Version(cid)));
                }
                Ok(None) if left.is_some_and(|l| l.is_zero()) => return Err(TimedOut { n: self.after }.into()),
                Ok(None) => (away, strange) = (None, 0),
                // It may be starting again.
                Err(e) if absent(&e) && away.get_or_insert_with(Instant::now).elapsed() < AWAY => {
                    if left.is_some_and(|l| l.is_zero()) {
                        return Err(TimedOut { n: self.after }.into());
                    }
                    std::thread::sleep(Duration::from_secs(1).min(left.unwrap_or(Duration::MAX)));
                }
                Err(e) if strange < 2 && !settled(&e) => strange += 1,
                Err(e) => return Err(e),
            }
        }
    }

    /// One look at the pin's record and, if there is nothing new in it, one
    /// held request.
    fn look(&self, left: Option<Duration>) -> Result<Option<(Cid, u64)>> {
        let seq = match self.newer() {
            Ok(Ok(found)) => return Ok(Some(found)),
            Ok(Err(seq)) => seq,
            // An instance that is away, or a link that ended, says so to this:
            // whatever else went wrong did because of it.
            Err(e) => return Err(self.inst.grant(&self.token).err().unwrap_or(e)),
        };
        // Rounded up: a second too many is a look at the end, not a loop.
        let secs = left.map_or(HOLD, |l| (l.as_millis().div_ceil(1000) as u64).min(HOLD));
        if secs > 0 {
            self.inst.grant_after(&self.token, seq, secs)?;
        }
        Ok(None)
    }

    /// The first version after `self.after`, or the number of the record that
    /// has none.
    fn newer(&self) -> Result<std::result::Result<(Cid, u64), u64>> {
        let tip = fetch::at(self.inst, &self.reader.pin, self.reader.which, now())?;
        if tip.version.n <= self.after {
            return Ok(Err(tip.state.seq));
        }
        let line = fetch::walk(self.inst, &self.reader.pin, (tip.cid, tip.version), Some(self.after + 1))?;
        // The oldest that was not removed since.
        for (cid, v) in line.iter().rev().filter(|(_, v)| v.n > self.after) {
            if let crate::blocks::Got::Bytes(_) = self.inst.blocks.get(&v.body_cid())? {
                return Ok(Ok((*cid, v.n)));
            }
        }
        Ok(Err(tip.state.seq))
    }
}

/// Whether the instance was not reached, or said that something is wrong with
/// it, rather than answered.
fn absent(e: &anyhow::Error) -> bool {
    let http = |e: &(dyn std::error::Error + 'static)| e.downcast_ref::<reqwest::Error>().is_some();
    e.chain().any(http) || e.downcast_ref::<crate::pace::Refused>().is_some_and(|r| r.status >= 500)
}

/// Whether an error is the instance's answer, and asking again changes nothing.
fn settled(e: &anyhow::Error) -> bool {
    e.downcast_ref::<crate::pace::Refused>().is_some() || e.to_string() == crate::open::DEAD_LINK
}

/// What a version holds at `path`, as `kunai get` prints it.
pub enum Shown {
    Text(Box<Got>),
    Tree { n: u64, latest: u64, version: Cid, pin: String, created: u64, path: String, at: At },
}

pub fn show(inst: &Instance, r: &Reader, path: &str) -> Result<Shown> {
    let rv = dir::open_version(inst, r)?;
    if !rv.record.is_tree() {
        if !path.is_empty() {
            bail!("version {} is a single file; it has no paths", rv.record.n);
        }
        return Ok(Shown::Text(Box::new(get(inst, &inst.base, r)?)));
    }
    let at = dir::resolve(inst, &rv, path)?;
    Ok(Shown::Tree { n: rv.record.n, latest: rv.latest_n, version: rv.cid, pin: rv.pin.to_string(), created: rv.record.created, path: path.into(), at })
}

/// The text of a file, if it is text of one block (`tree::is_text`).
pub fn text_of(src: &dyn Source, c: &Child) -> Result<Option<String>> {
    Ok(if c.entry.kind == Kind::Chunked { None } else { String::from_utf8(dir::read_file(src, c)?).ok() })
}

/// A directory's entries, as `kunai get --json` lists them.
pub fn entries(children: &[Child]) -> Vec<serde_json::Value> {
    children
        .iter()
        .map(|c| serde_json::json!({ "name": c.entry.name, "kind": kunai_core::tree::kind_name(c), "size": c.entry.size, "cid": c.cid.to_string() }))
        .collect()
}

/// The exact bytes of a file, or a line for each entry of a directory.
pub fn write_plain(inst: &Instance, at: &At, out: &mut dyn Write) -> Result<()> {
    match at {
        At::File(c) => dir::read_file_to(inst, c, None, out),
        At::Dir(node) => {
            for c in dir::list(inst, node)? {
                let slash = if c.entry.kind == Kind::Dir { "/" } else { "" };
                writeln!(out, "{}\t{}\t{}{slash}", kunai_core::tree::kind_name(&c), c.entry.size, shown(&c.entry.name))?;
            }
            Ok(())
        }
    }
}

impl Shown {
    pub fn n(&self) -> u64 {
        match self {
            Shown::Text(g) => g.n,
            Shown::Tree { n, .. } => *n,
        }
    }

    fn ids(&self) -> (String, String) {
        match self {
            Shown::Text(g) => (g.pin.clone(), g.version.clone()),
            Shown::Tree { pin, version, .. } => (pin.clone(), version.to_string()),
        }
    }

    pub fn plain(&self, inst: &Instance, out: &mut dyn Write) -> Result<()> {
        match self {
            Shown::Text(g) => Ok(out.write_all(g.text.as_bytes())?),
            Shown::Tree { at, .. } => write_plain(inst, at, out),
        }
    }

    /// The same fields for a text, a file and a folder.
    pub fn json(&self, inst: &Instance) -> Result<serde_json::Value> {
        let (n, latest, created) = match self {
            Shown::Text(g) => (g.n, g.latest, g.created),
            Shown::Tree { n, latest, created, .. } => (*n, *latest, *created),
        };
        let (pin, version) = self.ids();
        let mut v = serde_json::json!({ "changed": true, "pin": pin, "n": n, "latest": latest, "version": version, "created": created });
        match self {
            Shown::Text(g) => {
                (v["kind"], v["path"], v["size"], v["text"]) = ("text".into(), "".into(), g.text.len().into(), g.text.clone().into());
            }
            Shown::Tree { path, at: At::File(c), .. } => {
                (v["kind"], v["path"], v["size"], v["text"]) = ("file".into(), path.clone().into(), c.entry.size.into(), serde_json::json!(text_of(inst, c)?));
            }
            Shown::Tree { path, at: At::Dir(d), .. } => {
                (v["kind"], v["path"], v["entries"]) = ("dir".into(), path.clone().into(), entries(&dir::list(inst, d)?).into());
            }
        }
        Ok(v)
    }

    /// Run `command` with the content on its standard input. It is told the
    /// version in its environment, and nothing of the link.
    pub fn run(&self, inst: &Instance, command: &str, json: bool) -> Result<()> {
        let (pin, version) = self.ids();
        // Read whole first: a command does not run on half of a version.
        let mut content = tempfile()?;
        if json {
            writeln!(content, "{}", self.json(inst)?)?;
        } else {
            self.plain(inst, &mut content)?;
        }
        std::io::Seek::rewind(&mut content)?;
        #[cfg(unix)]
        let mut c = std::process::Command::new("sh");
        #[cfg(unix)]
        c.arg("-c");
        #[cfg(not(unix))]
        let mut c = std::process::Command::new("cmd");
        #[cfg(not(unix))]
        c.arg("/C");
        let status = crate::given::keep_from(&mut c)
            .arg(command)
            .env("KUNAI_NUMBER", self.n().to_string())
            .env("KUNAI_VERSION", version)
            .env("KUNAI_PIN", pin)
            .stdin(content)
            .status()
            .context("starting the command")?;
        if !status.success() {
            bail!("the command failed on version {} ({status}); waiting ends here", self.n());
        }
        Ok(())
    }
}

/// A file with no name, for its owner alone.
fn tempfile() -> Result<std::fs::File> {
    let dir = crate::config_dir();
    crate::private::dir(&dir)?;
    let path = dir.join(format!("wait.tmp{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let f = crate::private::options().read(true).create_new(true).open(&path).with_context(|| format!("creating {}", path.display()))?;
    std::fs::remove_file(&path)?;
    Ok(f)
}
