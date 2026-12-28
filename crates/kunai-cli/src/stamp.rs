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
use crate::{Instance, config_dir, dir, index_of, now, open, pace, repo};
use anyhow::{Context, Result, anyhow, bail};
use kunai_core::access::Access;
use kunai_core::cids::{self, Cid};
use kunai_core::fetch::{self, Source};
use kunai_core::keys::Seed;
use kunai_core::links::{Link, Target};
use kunai_core::names::Names;
use kunai_core::ots::{self, Answer, Asked, Calendars, Existed, Header, Proof, ProofError};
use kunai_core::pinid::PinId;
use kunai_core::records::{After, Cited};
use kunai_core::{build, verify};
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

    /// Ask the node of one's own.
    fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        let rq = self.http.post(self.node.as_deref().unwrap_or_default());
        let b = self.read(rq.json(&json!({ "jsonrpc": "1.0", "id": "kunai", "method": method, "params": params })))?;
        let v: Value = serde_json::from_slice(&b).map_err(|_| "it gave no JSON".to_string())?;
        Ok(v["result"].clone())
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
                    let v = self.call(method, params)?;
                    v.as_str().map(String::from).ok_or_else(|| "it does not have the block".to_string())
                };
                let hash = call("getblockhash", json!([height]))?;
                let raw = call("getblockheader", json!([hash, false]))?;
                (hash, raw)
            }
        };
        Header::parse(&hash, &raw).map_err(|e| format!("it gave {e}"))
    }

    /// The sources of block headers; `None` is the node of one's own.
    fn all(&self) -> Vec<Option<&str>> {
        self.sources.iter().map(|s| Some(s.as_str())).chain(self.node.iter().map(|_| None)).collect()
    }

    /// The highest block that a source knows of.
    fn tip_from(&self, at: Option<&str>) -> Result<u64, String> {
        let tip = match at {
            Some(at) => std::str::from_utf8(&self.read(self.http.get(format!("{at}/blocks/tip/height")))?).ok().and_then(|t| t.trim().parse().ok()),
            None => self.call("getblockcount", json!([]))?.as_u64(),
        };
        tip.ok_or_else(|| "it gave no block height".into())
    }

    /// A block that is there now and will stay: two under the lowest tip that a
    /// source gives, as the last blocks are replaced at times. Two sources have
    /// to have it.
    pub fn recent(&self) -> Result<After> {
        let tips: Vec<u64> = at_once(&self.all(), |s| self.tip_from(*s)).into_iter().flatten().collect();
        let tip = tips.iter().min().ok_or_else(|| anyhow!("no source of block headers answered"))?;
        let height = tip.saturating_sub(BELOW_TIP);
        let (h, _) = self.header(height).map_err(refused)?;
        Ok(After { height, hash: h.hash.iter().rev().copied().collect::<Vec<u8>>().into() })
    }

    /// The header that the sources agree on, and which these are.
    fn header(&self, height: u64) -> Result<(Header, Vec<String>), ProofError> {
        let all = self.all();
        let name = |s: &Option<&str>| s.map_or("your node".to_string(), |s| ots::host_of(s).to_string());
        let said: Vec<_> = all.iter().map(name).zip(at_once(&all, |s| self.header_from(*s, height))).collect();
        let h = ots::agreed(height, &said)?;
        Ok((h, said.into_iter().filter(|(_, r)| r.is_ok()).map(|(n, _)| n).collect()))
    }
}

/// How far below the last block the one is that `kunai publish --after` names.
const BELOW_TIP: u64 = 2;

/// The block that `kunai publish --after` puts into a version. The sources of
/// headers learn this machine's address and nothing of the version.
pub fn after(inst: &Instance) -> Result<After> {
    Servers::new(&inst.base, PATIENCE)?.recent().context("--after needs two sources that agree on a block")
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

// ----------------------------------------------- proofs that travel with a pin

/// Most proofs that one head takes on. The next takes more.
const AT_ONCE: usize = 64;

/// Before a head is signed: the complete proofs that the instance has and the
/// pin's head does not name yet are sealed and given to the instance as blocks
/// of the pin. What goes wrong is a warning: the next head tries again.
pub(crate) fn gather(inst: &Instance, seed: &Seed, index: u64, names: &Names) -> Vec<(Cid, Cid)> {
    if kunai_core::account::is_account(index) {
        return vec![];
    }
    let mut blocks = vec![];
    match gather_into(inst, seed, index, names, &mut blocks) {
        Ok(named) => named,
        Err(e) => {
            eprintln!("warning: the pin does not carry its new timestamps yet: {e:#}");
            vec![]
        }
    }
}

fn gather_into(inst: &Instance, seed: &Seed, index: u64, names: &Names, blocks: &mut Vec<(Cid, Vec<u8>)>) -> Result<Vec<(Cid, Cid)>> {
    let r = inst.post_paced("/api/v1/proofs/list", &mut || Ok(build::prepare_proof_read(seed, index, &inst.base, None, now())?.encode()))?;
    if !r.status().is_success() {
        // It keeps no proofs, or the pin is not there yet.
        return Ok(vec![]);
    }
    let v: Value = pace::json(r)?;
    let mut named = vec![];
    for (version, p) in v["proofs"].as_object().into_iter().flatten() {
        let version = cids::parse(version)?;
        if p["state"] != "complete" || names.proofs.contains_key(&version) || names.proofs.len() + named.len() >= kunai_core::names::MAX_PROOFS {
            continue;
        }
        let Some(bytes) = held(inst, As::Owner(seed, index), &version)? else { continue };
        // Only what is a proof of this version. Whoever reads it checks the rest.
        let p = Proof::decode(&version, &bytes).map_err(refused)?;
        let rec = verify::verify_version(&seed.pin_key(index).pin_id(), &version, &inst.block(&version)?)?;
        let (cid, block) = build::seal_proof(&seed.root_key(index, rec.enc.epoch), &p.encode());
        blocks.push((cid, block));
        named.push((version, cid));
        if named.len() == AT_ONCE {
            break;
        }
    }
    if !named.is_empty() {
        inst.post_signed("/api/v1/aside", &mut || Ok(build::prepare_aside(seed, index, &inst.base, blocks, now())?.encode())).map_err(repo::err)?;
    }
    Ok(named)
}

/// The proof that the pin itself holds for a version, for its owner and for
/// who has a link to the whole pin.
fn carried(src: &dyn Source, r: &Reader, rv: &dir::RepoVersion) -> Result<Option<Vec<u8>>> {
    if !r.access.whole_pin() {
        return Ok(None);
    }
    let (state, _, _) = fetch::latest(src, &r.pin, now())?;
    let names = match &r.access {
        Access::Owner { seed, index } => Names::of_owner(seed, *index, &state)?,
        // After a re-key the head has a key that an older link does not.
        Access::Shared(s) if s.key.epoch != state.epoch() => return Ok(None),
        Access::Shared(s) => Names::open(&state, &s.key)?,
    };
    let Some(cid) = names.proofs.get(&rv.cid) else { return Ok(None) };
    Ok(Some(build::open_proof(&r.access.root_key(&rv.record)?, cid, &src.block(cid)?)?))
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

/// Where a version is read from, and its timestamp asked for.
#[derive(Clone, Copy)]
pub struct Where<'a> {
    /// The pin's instance.
    pub inst: &'a Instance,
    pub src: &'a dyn Source,
    /// `src` is a gateway: no instance is asked for a proof.
    pub gateway: bool,
}

impl<'a> Where<'a> {
    pub fn instance(inst: &'a Instance) -> Self {
        Where { inst, src: inst, gateway: false }
    }
}

/// Check one proof, up to a header that two sources agree on.
fn shown(at: &Servers, p: &Proof) -> Result<Shown> {
    p.check_calendars(&at.calendars).map_err(refused)?;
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
        calendars: p.calendars(),
        sources: from,
        ..Default::default()
    })
}

/// Fetch and check the proof of a version whose record has been checked: the
/// instance's, the one that this machine kept, the one that the pin holds. The
/// first that is complete and right counts.
fn check(at: &Servers, from: Where, r: &Reader, rv: &dir::RepoVersion) -> Result<Shown> {
    type Ask<'a> = &'a dyn Fn() -> Result<Option<Vec<u8>>>;
    let theirs = || if from.gateway { Ok(None) } else { held(from.inst, As::of(r)?, &rv.cid) };
    // One that was made here and did not reach the instance, or was completed here.
    let mine = || Ok(kept(&rv.cid).unwrap_or_default().map(|p| p.encode()));
    let pins = || carried(from.src, r, rv);
    let (mut pending, mut wrong) = (None, None);
    for ask in [&theirs as Ask, &mine, &pins] {
        let one = || -> Result<Option<Shown>> {
            let Some(b) = ask()? else { return Ok(None) };
            shown(at, &Proof::decode(&rv.cid, &b).map_err(refused)?).map(Some)
        };
        match one() {
            Ok(Some(s)) if s.state == "complete" => return Ok(s),
            Ok(s) => pending = pending.or(s),
            Err(e) => wrong = wrong.or(Some(e)),
        }
    }
    match (wrong, pending) {
        (Some(e), _) => Err(e),
        (_, Some(s)) => Ok(s),
        _ if from.gateway => Ok(Shown::not_asked()),
        _ => Ok(Shown { state: "none", ..Default::default() }),
    }
}

/// The block that a version names as one that its maker saw.
#[derive(Clone, Debug, Default, Serialize)]
pub struct NotBefore {
    pub block: u64,
    /// As the version says it.
    pub block_hash: String,
    /// Null when it was not checked: see `error`.
    pub time: Option<u64>,
    pub not_before: Option<String>,
    pub sources: Vec<String>,
    pub error: Option<String>,
    pub message: Option<String>,
}

impl NotBefore {
    pub fn line(&self) -> String {
        match (&self.not_before, &self.error, &self.message) {
            (Some(t), ..) => format!("Not before {t}, block {}", self.block),
            (_, Some(code), Some(why)) => format!("says it was made after block {}, which was not confirmed: {code}: {why}", self.block),
            _ => format!("says it was made after block {}, which was not checked", self.block),
        }
    }
}

/// Check `after` with the sources of headers.
fn not_before(at: &Servers, a: &After) -> Result<NotBefore> {
    let said: String = a.hash.iter().map(|b| format!("{b:02x}")).collect();
    let (h, sources) = at.header(a.height).map_err(refused)?;
    if h.hash_text() != said {
        let message = format!("the version names block {} as {said}, and it is {}: it does not show when it was made", a.height, h.hash_text());
        return Err(Refused { code: "after_mismatch".into(), message }.into());
    }
    Ok(NotBefore { block: a.height, block_hash: said, time: Some(h.time.into()), not_before: Some(when(h.time.into())), sources, ..Default::default() })
}

/// What is known of a source without a link to it.
#[derive(Clone, Debug, Serialize)]
pub struct Origin {
    pub pin: String,
    pub version: String,
    /// The git ID of what was used of it, as this version's author says.
    pub content: Option<String>,
    /// Whether its version record is there and that pin signed it. Null: it is
    /// not where this was read from.
    pub signed: Option<bool>,
    /// The time in that record, which its author set.
    pub author_says: Option<String>,
    /// By when it existed; `not asked` where only its owner, or who has a link
    /// to it, can have its proof.
    pub proof: Shown,
}

impl Origin {
    /// Never what it holds, and never that this one was made from it.
    pub fn line(&self) -> String {
        let signed = match self.signed {
            Some(true) => "its record is there and signed by that pin",
            Some(false) => "its record is NOT one of that pin",
            None => "its record was not found here",
        };
        let by = if self.proof.existed_by.is_some() { format!("; {}", self.proof.line()) } else { String::new() };
        format!("{}, version {}: {signed}{by}", self.pin, self.version)
    }
}

/// Look at what a version names, from outside.
fn origin(from: Where, r: &Reader, pin: &PinId, version: &Cid, content: Option<&[u8]>) -> Origin {
    let known = from.src.block(version).ok().map(|b| verify::verify_version_any(version, &b));
    let signed = known.as_ref().map(|k| k.as_ref().is_ok_and(|(p, _)| p == pin));
    let rec = known.and_then(|k| k.ok()).filter(|_| signed == Some(true)).map(|k| k.1);
    let mut proof = Shown::not_asked();
    // Of a pin of one's own the proof is there to be had.
    if let (Access::Owner { seed, .. }, Some(rec)) = (&r.access, &rec)
        && let Ok(own) = Reader::owner(seed, pin, fetch::Which::Version(*version))
    {
        let rv = dir::RepoVersion { pin: *pin, cid: *version, record: rec.clone(), latest_n: rec.n, access: own.access.clone() };
        proof = look(from, &own, &rv);
    }
    Origin {
        pin: pin.to_string(),
        version: version.to_string(),
        content: content.map(|c| c.iter().map(|b| format!("{b:02x}")).collect()),
        signed,
        author_says: rec.map(|r| when(r.created)),
        proof,
    }
}

/// What a version says of where it comes from, each looked at from outside.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Whence {
    /// What the pin is a fork of.
    pub forked_from: Option<Origin>,
    /// What it was made with. (`sources` of a proof are those of the header.)
    #[serde(rename = "named_sources")]
    pub sources: Vec<Origin>,
}

pub fn whence(from: Where, r: &Reader, rv: &dir::RepoVersion) -> Result<Whence> {
    let forked = r.access.forked(&rv.record)?;
    let sources = r.access.meta(&rv.record)?.map(|m| m.sources).unwrap_or_default();
    Ok(Whence {
        forked_from: forked.map(|f| Ok::<_, anyhow::Error>(origin(from, r, &f.pin_id()?, &f.version, None))).transpose()?,
        sources: sources.iter().map(|c| Ok(origin(from, r, &c.pin_id()?, &c.version, c.content.as_deref().map(|c| &**c)))).collect::<Result<_>>()?,
    })
}

/// What `--source` names, as a version holds it: pin, version and the git ID
/// of what was opened. A link is used here and kept nowhere.
pub fn cite(link: &str, instance: &str) -> Result<Cited> {
    let (l, inst) = crate::parse_link(link, instance)?;
    let cited =
        |rv: &dir::RepoVersion, content: Option<Vec<u8>>| Cited { pin: rv.pin.public().to_vec().into(), version: rv.cid, content: content.map(Into::into) };
    match open::open(&inst, &l) {
        Ok(r) => {
            let rv = dir::open_version(&inst, &r)?;
            let id = content(&inst, &rv, l.path.as_deref().unwrap_or(""))?.id;
            Ok(cited(&rv, kunai_core::git::parse_oid(&id).map(|o| o.to_vec())))
        }
        Err(e) if matches!(l.target, Target::Share(..)) => Err(e),
        // Somebody else's pin by its ID: what it holds is not known.
        Err(_) => outside(&inst, &l),
    }
}

fn outside(inst: &Instance, l: &Link) -> Result<Cited> {
    let pin = crate::pin_of(&l.target, inst)?;
    let at = fetch::at(inst, &pin, open::which_of(&l.target), now())?;
    Ok(Cited { pin: pin.public().to_vec().into(), version: at.cid, content: None })
}

/// `check` for `kunai verify`, which a proof does not fail.
pub fn look(from: Where, r: &Reader, rv: &dir::RepoVersion) -> Shown {
    Servers::new(&from.inst.base, PATIENCE).and_then(|at| check(&at, from, r, rv)).unwrap_or_else(|e| Shown::failed(&e))
}

/// The block that a version says it was made after, for `kunai verify`.
pub fn look_after(from: Where, rv: &dir::RepoVersion) -> Option<NotBefore> {
    let a = rv.record.after.as_ref()?;
    Some(Servers::new(&from.inst.base, PATIENCE).and_then(|at| not_before(&at, a)).unwrap_or_else(|e| {
        let f = Shown::failed(&e);
        NotBefore { block: a.height, block_hash: a.hash.iter().map(|b| format!("{b:02x}")).collect(), error: f.error, message: f.message, ..Default::default() }
    }))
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
    /// The block that it says it was made after.
    pub after: Option<NotBefore>,
    #[serde(flatten)]
    pub whence: Whence,
}

/// `kunai proof`. A proof that is not right is an error.
pub fn proof(inst: &Instance, r: &Reader) -> Result<Report> {
    let (rv, from) = (dir::open_version(inst, r)?, Where::instance(inst));
    let at = Servers::new(&inst.base, PATIENCE)?;
    let proof = check(&at, from, r, &rv)?;
    let after = rv.record.after.as_ref().map(|a| not_before(&at, a)).transpose()?;
    Ok(Report { after, whence: whence(from, r, &rv)?, ..report(&rv, proof) })
}

impl Report {
    /// Of a version that nothing shows the time of: an error, whatever else is
    /// known of it.
    pub fn missing(&self) -> Option<Refused> {
        (self.proof.state == "none" && self.after.is_none())
            .then(|| Refused { code: "no_proof".into(), message: format!("version {} has no timestamp. Its owner can make one with kunai stamp", self.n) })
    }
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
    Report {
        pin: rv.pin.to_string(),
        n: rv.record.n,
        version: rv.cid.to_string(),
        author_says: when(made),
        warning,
        proof,
        after: None,
        whence: Whence::default(),
    }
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
    let report = report(&rv, look(Where::instance(inst), r, &rv));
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
