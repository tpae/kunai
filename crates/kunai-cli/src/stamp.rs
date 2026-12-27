//! `kunai stamp`, `kunai proof` and `kunai compare`: OpenTimestamps proofs
//! that a version existed by a Bitcoin block (D364; the format is
//! `kunai_core::ots`).
//!
//! What goes to a calendar is a value that hides the version (`ots::Asked`) and
//! nothing else, straight from this machine. A proof is checked here, from the
//! version's CID, whose record is checked first, to a block header that two
//! sources agree on. The instance is where proofs are kept, and never whom to
//! ask whether one is right.

use crate::open::Reader;
use crate::{Instance, config_dir, dir, index_of, now, pace, repo};
use anyhow::{Context, Result, anyhow, bail};
use kunai_core::access::Access;
use kunai_core::cids::{self, Cid};
use kunai_core::fetch::Source;
use kunai_core::keys::Seed;
use kunai_core::ots::{self, Answer, Asked, Calendars, Existed, Header, Proof, ProofError};
use kunai_core::pinid::PinId;
use serde::Serialize;
use serde_json::{Value, json};
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

/// How long one calendar or source may take.
const PATIENCE: Duration = Duration::from_secs(10);
/// All the time that stamping may take after a link was made.
const AFTER_SHARE: Duration = Duration::from_secs(5);

/// A time in whole seconds, which is what a block and a record have.
fn when(secs: u64) -> String {
    kunai_core::util::rfc3339(secs).replace(".000000000", "")
}

/// Why a proof is refused, with a code that a program can tell apart.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{code}: {message}")]
pub struct Refused {
    pub code: String,
    pub message: String,
}

impl From<ProofError> for Refused {
    fn from(e: ProofError) -> Self {
        Refused { code: e.code().into(), message: e.to_string() }
    }
}

fn refused(e: ProofError) -> anyhow::Error {
    Refused::from(e).into()
}

/// The code and the sentence of a failure, as `--json` prints them.
pub fn failure(e: &anyhow::Error) -> Value {
    match e.downcast_ref::<Refused>() {
        Some(r) => json!({ "error": r.code, "message": r.message }),
        None => json!({ "error": "failed", "message": format!("{e:#}") }),
    }
}

// ------------------------------------------------------- calendars and sources

/// The servers that timestamps need: those that this machine is set to use,
/// and never one that a proof names.
pub struct Servers {
    pub calendars: Calendars,
    sources: Vec<String>,
    node: Option<String>,
    http: reqwest::blocking::Client,
}

fn setting(name: &str, default: &str) -> String {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| default.into())
}

/// The calendars this machine is set to use.
pub fn calendars() -> Result<Calendars> {
    Calendars::parse(&setting("KUNAI_CALENDARS", ots::CALENDARS)).map_err(|e| anyhow!("KUNAI_CALENDARS: {e}"))
}

impl Servers {
    /// `not`: an instance, which is no source of a header for what it holds.
    pub fn new(not: &str, patience: Duration) -> Result<Self> {
        let node = std::env::var("KUNAI_BITCOIN_NODE").ok().filter(|n| !n.is_empty());
        let mut sources = ots::sources(&setting("KUNAI_BITCOIN_SOURCES", ots::SOURCES), node.is_some()).map_err(|e| anyhow!("KUNAI_BITCOIN_SOURCES: {e}"))?;
        sources.retain(|s| !ots::host_of(s).eq_ignore_ascii_case(ots::host_of(not)));
        let http = reqwest::blocking::Client::builder()
            .timeout(patience)
            // One that redirects would choose whom this machine asks.
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("kunai-cli/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Servers { calendars: calendars()?, sources, node, http })
    }

    fn read(&self, rq: reqwest::blocking::RequestBuilder) -> Result<Vec<u8>, String> {
        // Without the address: a node's may hold a password.
        let said = |e: reqwest::Error| if e.is_timeout() { "no answer in time".into() } else { format!("no connection ({})", e.without_url()) };
        let r = rq.send().map_err(said)?;
        if r.status().as_u16() != 200 {
            return Err(format!("it answered {}", r.status().as_u16()));
        }
        capped(r, ots::MAX_ANSWER).map_err(|e| e.to_string())
    }

    fn answer(&self, ask: reqwest::blocking::RequestBuilder, value: &[u8]) -> Result<Answer, String> {
        let b = self.read(ask.header("Accept", ots::MIME))?;
        let a = Answer::decode(value, &b).map_err(|e| e.to_string())?;
        a.check_calendars(&self.calendars).map_err(|e| e.to_string())?;
        Ok(a)
    }

    /// Ask every calendar to stamp a version. Which failed, and why.
    fn begin(&self, version: &Cid) -> Result<(Option<Proof>, Vec<Failed>)> {
        let asked = Asked::new(version).map_err(refused)?;
        let said = at_once(self.calendars.list(), |c| {
            let ask = self.http.post(format!("{c}/digest")).body(asked.value().to_vec());
            self.answer(ask, asked.value()).and_then(|a| Proof::begin(&asked, a).map_err(|e| e.to_string()))
        });
        let (mut proof, mut failed): (Option<Proof>, _) = (None, vec![]);
        for (c, r) in self.calendars.list().iter().zip(said) {
            match (r, &mut proof) {
                (Ok(p), None) => proof = Some(p),
                (Ok(p), Some(all)) => all.join(p).map_err(refused)?,
                (Err(why), _) => failed.push(Failed { calendar: c.clone(), why }),
            }
        }
        Ok((proof, failed))
    }

    /// Ask the calendars that a pending proof names what they have now.
    fn complete(&self, p: &mut Proof) -> Vec<Failed> {
        let ask: Vec<(&str, Vec<u8>)> = p.pending().into_iter().filter_map(|(u, v)| Some((self.calendars.listed(&u)?, v))).collect();
        let said = at_once(&ask, |(c, value)| {
            let hex: String = value.iter().map(|b| format!("{b:02x}")).collect();
            self.answer(self.http.get(format!("{c}/timestamp/{hex}")), value)
        });
        let mut failed = vec![];
        for ((c, _), r) in ask.iter().zip(said) {
            match r {
                Ok(a) => p.add(a),
                Err(why) if why == "it answered 404" => failed.push(Failed { calendar: c.to_string(), why: "Bitcoin has not confirmed it yet".into() }),
                Err(why) => failed.push(Failed { calendar: c.to_string(), why }),
            }
        }
        failed
    }

    fn header_from(&self, at: Option<&str>, height: u64) -> Result<Header, String> {
        let (hash, raw) = match at {
            Some(at) => {
                let text = |b: Vec<u8>| String::from_utf8(b).unwrap_or_default().trim().to_string();
                let hash = text(self.read(self.http.get(format!("{at}/block-height/{height}")))?);
                if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err("it gave no block hash".into());
                }
                let raw = text(self.read(self.http.get(format!("{at}/block/{hash}/header")))?);
                (hash, raw)
            }
            None => {
                let call = |method: &str, params: Value| {
                    let rq = self.http.post(self.node.as_deref().unwrap_or_default());
                    let b = self.read(rq.json(&json!({ "jsonrpc": "1.0", "id": "kunai", "method": method, "params": params })))?;
                    let v: Value = serde_json::from_slice(&b).map_err(|_| "it gave no JSON".to_string())?;
                    v["result"].as_str().map(String::from).ok_or_else(|| "it does not have the block".to_string())
                };
                let hash = call("getblockhash", json!([height]))?;
                let raw = call("getblockheader", json!([hash, false]))?;
                (hash, raw)
            }
        };
        Header::parse(&hash, &raw).map_err(|e| format!("it gave {e}"))
    }

    /// The header that the sources agree on, and which these are.
    fn header(&self, height: u64) -> Result<(Header, Vec<String>), ProofError> {
        let all: Vec<Option<&str>> = self.sources.iter().map(|s| Some(s.as_str())).chain(self.node.iter().map(|_| None)).collect();
        let name = |s: &Option<&str>| s.map_or("your node".to_string(), |s| ots::host_of(s).to_string());
        let said: Vec<_> = all.iter().map(name).zip(at_once(&all, |s| self.header_from(*s, height))).collect();
        let h = ots::agreed(height, &said)?;
        Ok((h, said.into_iter().filter(|(_, r)| r.is_ok()).map(|(n, _)| n).collect()))
    }
}

/// The same for each, side by side, in order.
fn at_once<T: Sync, R: Send>(of: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    std::thread::scope(|s| {
        let all: Vec<_> = of.iter().map(|x| s.spawn(|| f(x))).collect();
        all.into_iter().map(|t| t.join().expect("a request does not panic")).collect()
    })
}

fn capped(r: reqwest::blocking::Response, max: usize) -> Result<Vec<u8>> {
    let mut out = vec![];
    r.take(max as u64 + 1).read_to_end(&mut out).context("the answer was cut off")?;
    if out.len() > max {
        bail!("its answer is too large");
    }
    Ok(out)
}

#[derive(Clone, Debug, Serialize)]
pub struct Failed {
    pub calendar: String,
    pub why: String,
}

// ------------------------------------------------------------ where proofs are

fn file_of(version: &Cid) -> PathBuf {
    config_dir().join("proofs").join(format!("{version}.ots"))
}

/// The proof that this machine kept.
fn kept(version: &Cid) -> Result<Option<Proof>> {
    match std::fs::read(file_of(version)) {
        Ok(b) => Proof::decode(version, &b).map(Some).map_err(refused).with_context(|| format!("reading {}", file_of(version).display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", file_of(version).display())),
    }
}

fn keep(version: &Cid, p: &Proof) -> Result<()> {
    let to = file_of(version);
    std::fs::create_dir_all(to.parent().expect("it has one"))?;
    let new = to.with_extension(format!("{}.new", std::process::id()));
    std::fs::write(&new, p.encode()).and_then(|()| std::fs::rename(&new, &to)).with_context(|| format!("writing {}", to.display()))
}

/// As whom the instance is asked for a proof: it gives none to anyone else.
#[derive(Clone, Copy)]
enum As<'a> {
    Owner(&'a Seed, u64),
    /// Who has a share link, by its lookup ID.
    Link(&'a [u8; 32]),
}

impl<'a> As<'a> {
    fn of(r: &'a Reader) -> Result<Self> {
        match (&r.access, &r.link) {
            (Access::Owner { seed, index }, _) => Ok(As::Owner(seed, *index)),
            (_, Some(l)) => Ok(As::Link(l)),
            _ => bail!("the instance gives a timestamp to who has a link, and to the pin's owner"),
        }
    }
}

/// The proof that the instance has, as it gives it.
fn held(inst: &Instance, by: As, version: &Cid) -> Result<Option<Vec<u8>>> {
    let r = match by {
        As::Link(l) => inst.get_paced(&format!("/api/v1/grants/{}/proof/{version}", kunai_core::util::b64url(l)))?,
        As::Owner(seed, index) => {
            inst.post_paced("/api/v1/proofs/get", &mut || Ok(kunai_core::build::prepare_proof_read(seed, index, &inst.base, Some(version), now())?.encode()))?
        }
    };
    match r.status().as_u16() {
        200 => capped(r, ots::MAX_PROOF).map(Some).map_err(|_| refused(ProofError::Invalid("it is too large"))),
        // Also from an instance that knows of no proofs.
        404 => Ok(None),
        _ => {
            let status = r.status();
            Err(pace::refusal(status, &pace::json(r).unwrap_or(Value::Null)))
        }
    }
}

fn upload(inst: &Instance, seed: &Seed, pin: &PinId, version: &Cid, p: &Proof) -> Result<()> {
    let (index, bytes) = (index_of(seed, pin)?, p.encode());
    inst.post_signed("/api/v1/proofs", &mut || Ok(kunai_core::build::prepare_proof(seed, index, &inst.base, version, bytes.clone(), now())?.encode()))
        .map(|_| ())
        .map_err(repo::err)
}

// ----------------------------------------------------------------------- stamp

#[derive(Clone, Debug, Serialize)]
pub struct Stamped {
    pub pin: Option<String>,
    pub n: Option<u64>,
    pub version: String,
    /// `pending` or `complete`.
    pub state: &'static str,
    pub block: Option<u64>,
    /// Unix seconds, and the same as text.
    pub time: Option<u64>,
    pub existed_by: Option<String>,
    pub calendars: Vec<String>,
    pub failed: Vec<Failed>,
    /// Whether the version was sent to the calendars now.
    pub sent: bool,
    /// Whether the instance has the proof as it is here.
    pub uploaded: bool,
    /// Where this machine keeps it.
    pub file: String,
    /// What did not work and does not matter to the proof itself.
    pub warnings: Vec<String>,
}

/// Which version, of which pin. `None`: it is not on the instance.
type Of<'a> = Option<(&'a Seed, PinId, u64)>;

/// Stamp a version that has no proof; with `upgrade`, complete one that is
/// pending. What there is already is never sent again.
fn stamp_one(inst: &Instance, at: &Servers, version: &Cid, of: Of, upgrade: bool) -> Result<Stamped> {
    let mut warnings = vec![];
    let mut proof = kept(version)?;
    let mut there = None;
    if let Some((seed, pin, _)) = &of
        && let Some(b) = held(inst, As::Owner(seed, index_of(seed, pin)?), version)?
    {
        match Proof::decode(version, &b).and_then(|p| p.check_calendars(&at.calendars).map(|()| p)) {
            Ok(p) => {
                match &mut proof {
                    Some(mine) => mine.join(p.clone()).map_err(refused)?,
                    None => proof = Some(p.clone()),
                }
                there = Some(p);
            }
            Err(e) => warnings.push(format!("the instance's proof is not used: {e}")),
        }
    }
    let (mut failed, sent) = (vec![], proof.is_none());
    let mut p = match proof {
        Some(p) => p,
        None if upgrade => bail!("this version has no timestamp to complete; kunai stamp without --upgrade makes one"),
        None if at.calendars.off() => bail!("KUNAI_CALENDARS is off: there is no calendar to ask"),
        None => {
            let (p, f) = at.begin(version)?;
            failed = f;
            p.ok_or_else(|| anyhow!("no calendar answered: {}", failed.iter().map(|f| format!("{}: {}", f.calendar, f.why)).collect::<Vec<_>>().join("; ")))?
        }
    };
    if upgrade && p.blocks().is_empty() {
        failed = at.complete(&mut p);
    }
    let shown = match p.check(|height| Ok(at.header(height)?.0)) {
        Ok(e) => e,
        Err(e @ ProofError::Mismatch(_)) => return Err(refused(e)),
        Err(e) => {
            warnings.push(format!("the block was not checked: {e}"));
            None
        }
    };
    keep(version, &p)?;
    let mut uploaded = there.as_ref() == Some(&p);
    if let Some((seed, pin, _)) = of.filter(|_| !uploaded) {
        match upload(inst, seed, &pin, version, &p) {
            Ok(()) => uploaded = true,
            Err(e) => warnings.push(format!("the proof is on this machine only, {} did not take it: {e:#}", inst.base)),
        }
    }
    Ok(Stamped {
        pin: of.map(|o| o.1.to_string()),
        n: of.map(|o| o.2),
        version: version.to_string(),
        state: if p.blocks().is_empty() { "pending" } else { "complete" },
        block: p.blocks().first().map(|b| b.0),
        time: shown.map(|e| e.time),
        existed_by: shown.map(|e| when(e.time)),
        calendars: p.calendars(),
        failed,
        sent,
        uploaded,
        file: file_of(version).display().to_string(),
        warnings,
    })
}

/// `kunai stamp <pin>`: the version that `r` names, whose record is checked
/// before its CID goes anywhere.
pub fn stamp(inst: &Instance, seed: &Seed, r: &Reader, upgrade: bool) -> Result<Stamped> {
    let rv = dir::open_version(inst, r)?;
    stamp_one(inst, &Servers::new(&inst.base, PATIENCE)?, &rv.cid, Some((seed, rv.pin, rv.record.n)), upgrade)
}

/// `kunai stamp --upgrade`: every pending proof that this machine keeps.
pub fn upgrade_all(inst: &Instance, seed: &Seed) -> Result<Vec<Stamped>> {
    let at = Servers::new(&inst.base, PATIENCE)?;
    let mut out = vec![];
    let Ok(files) = std::fs::read_dir(config_dir().join("proofs")) else { return Ok(out) };
    let mut all: Vec<Cid> = files.flatten().filter_map(|f| cids::parse(f.file_name().to_str()?.strip_suffix(".ots")?).ok()).collect();
    all.sort();
    for version in all {
        match kept(&version) {
            Ok(Some(p)) if p.blocks().is_empty() => {}
            Ok(_) => continue,
            Err(e) => {
                eprintln!("warning: {e:#}");
                continue;
            }
        }
        // Whose it is: told by its record, which this machine checks.
        let known = inst.block(&version).ok().and_then(|b| kunai_core::verify::verify_version_any(&version, &b).ok());
        let of = known.filter(|(pin, _)| index_of(seed, pin).is_ok()).map(|(pin, v)| (seed, pin, v.n));
        match stamp_one(inst, &at, &version, of, true) {
            Ok(mut s) => {
                if of.is_none() {
                    s.warnings.push(format!("{} does not have this version, so the proof is on this machine only", inst.base));
                }
                out.push(s);
            }
            Err(e) => eprintln!("warning: {version}: {e:#}"),
        }
    }
    Ok(out)
}

/// After a link was made and shown: stamp the version it shows if that has no
/// proof. Whatever happens is a warning, and it ends in time.
pub fn after_share(inst: &Instance, seed: &Seed, reader: impl FnOnce(&Instance) -> Result<Reader> + Send + 'static) {
    match calendars() {
        Ok(c) if c.off() => return,
        Ok(_) => {}
        Err(e) => return eprintln!("warning: not stamped: {e:#}"),
    }
    let (inst, seed) = (Instance::new(&inst.base).impatient(), seed.clone());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let done = || -> Result<Stamped> {
            let rv = dir::open_version(&inst, &reader(&inst)?)?;
            let at = Servers::new(&inst.base, AFTER_SHARE - Duration::from_secs(1))?;
            stamp_one(&inst, &at, &rv.cid, Some((&seed, rv.pin, rv.record.n)), false)
        };
        let _ = tx.send(done());
    });
    match rx.recv_timeout(AFTER_SHARE) {
        Ok(Ok(s)) => {
            for w in s.warnings.iter().cloned().chain(s.failed.iter().map(|f| format!("{}: {}", f.calendar, f.why))) {
                eprintln!("warning: timestamp: {w}");
            }
            if s.sent {
                eprintln!("version {} was sent to be stamped; `kunai proof` checks it once Bitcoin has confirmed it, in some hours", s.n.unwrap_or(0));
            }
        }
        Ok(Err(e)) => eprintln!("warning: the link works, and its version was not stamped: {e:#}"),
        Err(_) => eprintln!("warning: the link works, and its version may not be stamped: that took too long. `kunai stamp` tries again"),
    }
}

// ----------------------------------------------------------------------- proof

/// What a version's proof shows, checked on this machine.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Shown {
    /// `none`, `pending`, `complete`, `failed`, or `not asked`.
    pub state: &'static str,
    pub block: Option<u64>,
    pub block_hash: Option<String>,
    /// Unix seconds, and the same as text: the version existed by then.
    pub time: Option<u64>,
    pub existed_by: Option<String>,
    pub calendars: Vec<String>,
    /// Who gave the block header.
    pub sources: Vec<String>,
    /// Of a failed check.
    pub error: Option<String>,
    pub message: Option<String>,
}

impl Shown {
    pub fn not_asked() -> Self {
        Shown { state: "not asked", ..Default::default() }
    }
    fn failed(e: &anyhow::Error) -> Self {
        let f = failure(e);
        let text = |k: &str| f[k].as_str().map(String::from);
        Shown { state: "failed", error: text("error"), message: text("message"), ..Default::default() }
    }
    /// In a few words.
    pub fn line(&self) -> String {
        match (&self.existed_by, self.block, &self.error, &self.message) {
            (Some(by), Some(block), ..) => format!("Existed by {by}, block {block}"),
            (_, _, Some(code), Some(why)) => format!("the timestamp failed its check: {code}: {why}"),
            _ if self.state == "pending" => "Timestamp pending: it proves nothing yet".into(),
            _ if self.state == "none" => "no timestamp".into(),
            _ => "the timestamp was not asked for".into(),
        }
    }
}

/// Fetch and check the proof of a version whose record has been checked.
fn check(inst: &Instance, r: &Reader, version: &Cid) -> Result<Shown> {
    let at = Servers::new(&inst.base, PATIENCE)?;
    let theirs = held(inst, As::of(r)?, version)?.map(|b| Proof::decode(version, &b).map_err(refused)).transpose()?;
    // One that was made here and did not reach the instance, or was completed here.
    let mine = kept(version).unwrap_or_default();
    let p = match (theirs, mine) {
        (Some(p), Some(m)) if p.blocks().is_empty() && !m.blocks().is_empty() => m,
        (Some(p), _) | (None, Some(p)) => p,
        (None, None) => return Ok(Shown { state: "none", ..Default::default() }),
    };
    p.check_calendars(&at.calendars).map_err(refused)?;
    let calendars = p.calendars();
    let mut from = vec![];
    let mut hash = None;
    let e: Option<Existed> = p
        .check(|height| {
            let (h, by) = at.header(height)?;
            (from, hash) = (by, Some(h.hash_text()));
            Ok(h)
        })
        .map_err(refused)?;
    Ok(Shown {
        state: if e.is_some() { "complete" } else { "pending" },
        block: e.map(|e| e.block),
        block_hash: hash,
        time: e.map(|e| e.time),
        existed_by: e.map(|e| when(e.time)),
        calendars,
        sources: from,
        ..Default::default()
    })
}

/// `check` for `kunai verify`, which a proof does not fail.
pub fn look(inst: &Instance, r: &Reader, version: &Cid) -> Shown {
    check(inst, r, version).unwrap_or_else(|e| Shown::failed(&e))
}

#[derive(Clone, Debug, Serialize)]
pub struct Report {
    pub pin: String,
    pub n: u64,
    pub version: String,
    /// The version record's own time, which its author set.
    pub author_says: String,
    /// The block is from well before that.
    pub warning: Option<String>,
    #[serde(flatten)]
    pub proof: Shown,
}

/// `kunai proof`. A proof that is not right, or that is not there, is an
/// error.
pub fn proof(inst: &Instance, r: &Reader) -> Result<Report> {
    let rv = dir::open_version(inst, r)?;
    let proof = check(inst, r, &rv.cid)?;
    if proof.state == "none" {
        return Err(
            Refused { code: "no_proof".into(), message: format!("version {} has no timestamp. Its owner can make one with kunai stamp", rv.record.n) }.into()
        );
    }
    Ok(report(&rv, proof))
}

/// How far a block's time may be behind the time it was mined at. A header has
/// to be later than the median of the eleven before it, about an hour, and may
/// be two hours ahead of others' clocks.
const CLOCKS: u64 = 3 * 3600;

fn report(rv: &dir::RepoVersion, proof: Shown) -> Report {
    let made = rv.record.created;
    let warning = proof
        .existed_by
        .as_ref()
        .filter(|_| proof.time.is_some_and(|t| t + CLOCKS < made))
        .map(|by| format!("it existed by {by} and its author says it was made at {}, which is later: both cannot be true", when(made)));
    Report { pin: rv.pin.to_string(), n: rv.record.n, version: rv.cid.to_string(), author_says: when(made), warning, proof }
}

// --------------------------------------------------------------------- compare

/// The git ID that the version holds for what a reader covers.
#[derive(Clone, Debug, Serialize)]
pub struct Content {
    /// 40 hex digits: a git blob for a text or a file, a tree for a folder.
    pub id: String,
    pub kind: &'static str,
    /// Whether all of the content was read and gives this ID. Of a folder,
    /// the listings that were read give it, and the files are not read.
    pub read: bool,
}

pub fn content(src: &dyn Source, rv: &dir::RepoVersion, path: &str) -> Result<Content> {
    use kunai_core::tree::Kind;
    let mut fetch = |c: &Cid| src.block(c);
    let f = rv.access.find(&mut fetch, &rv.record, path)?.ok_or_else(|| anyhow!("version {} does not have what this link covers", rv.record.n))?;
    if rv.whole() {
        dir::check_commit(src, rv, &f.top.entry.oid())?;
    }
    let of_tree = rv.record.is_tree();
    let (kind, read) = match f.child.entry.kind {
        Kind::Dir => ("tree", false),
        Kind::Gitlink => ("commit", false),
        // One text was read to find its ID.
        _ if !of_tree => ("blob", true),
        _ => {
            kunai_core::tree::read_file_with(&mut fetch, &f.child, &mut |_| Ok(()))?;
            ("blob", true)
        }
    };
    Ok(Content { id: f.child.entry.git.iter().map(|b| format!("{b:02x}")).collect(), kind, read })
}

#[derive(Clone, Debug, Serialize)]
pub struct Side {
    #[serde(flatten)]
    pub report: Report,
    pub content: Content,
}

#[derive(Clone, Debug, Serialize)]
pub struct Compared {
    pub a: Side,
    pub b: Side,
    /// `a`, `b` or `tie`: whose block is earlier. Null while one has no
    /// completed proof.
    pub earlier: Option<&'static str>,
    pub same_content: bool,
    pub says: String,
}

/// One side: a version's proof and its content. A proof that fails is told in
/// the answer.
pub fn side(inst: &Instance, r: &Reader, path: &str) -> Result<Side> {
    let rv = dir::open_version(inst, r)?;
    let report = report(&rv, look(inst, r, &rv.cid));
    Ok(Side { report, content: content(inst, &rv, path)? })
}

pub fn compare(a: Side, b: Side) -> Compared {
    let done = |s: &Side| s.report.proof.block.filter(|_| s.report.proof.state == "complete");
    let (earlier, first) = match (done(&a), done(&b)) {
        (Some(x), Some(y)) if x < y => (Some("a"), "A has the earlier block".to_string()),
        (Some(x), Some(y)) if x > y => (Some("b"), "B has the earlier block".to_string()),
        (Some(_), Some(_)) => (Some("tie"), "They tie: both have the same block".to_string()),
        (None, None) => (None, "Neither has a completed proof".to_string()),
        (x, _) => (None, format!("{} has no completed proof", if x.is_none() { "A" } else { "B" })),
    };
    let same = a.content.id == b.content.id;
    let says = format!("{first}; the content IDs {}", if same { "match" } else { "differ" });
    Compared { a, b, earlier, same_content: same, says }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// By hand, once: the real explorers, about real proofs.
    /// `cargo test -p kunai-cli --lib -- --ignored real_sources`
    #[test]
    #[ignore = "asks blockstream.info and mempool.space"]
    fn real_sources_confirm_real_proofs() {
        let s = Servers::new("https://kunai.example", Duration::from_secs(20)).unwrap();
        let at = concat!(env!("CARGO_MANIFEST_DIR"), "/../kunai-core/tests/fixtures/ots");
        let mut seen = 0;
        for f in std::fs::read_dir(at).unwrap() {
            let p = f.unwrap().path();
            let b = std::fs::read(&p).unwrap();
            if p.extension().is_none_or(|e| e != "ots") {
                continue;
            }
            let version = Cid::try_from([&[1, 0x71, 0x12, 0x20][..], &b[33..65]].concat()).unwrap();
            let Ok(proof) = Proof::decode(&version, &b) else { continue };
            if let Some(e) = proof.check(|h| Ok(s.header(h)?.0)).unwrap() {
                println!("{}: Existed by {}, block {}", p.file_name().unwrap().display(), when(e.time), e.block);
                seen += 1;
            }
        }
        assert!(seen > 0);
    }
}
