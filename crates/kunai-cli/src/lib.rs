//! kunai CLI library: the HTTP client, key file handling and the
//! operations behind each command. `get` and `verify` never trust the
//! server: they fetch raw blocks and check them with kunai-core.

use anyhow::{Context, Result, anyhow, bail};
use kunai_core::build::{Draft, Prepared, find_index, prepare_unpin};
use kunai_core::cids::{self, Cid};
use kunai_core::fetch::{self, Source};
use kunai_core::grant::{Grant, Token};
use kunai_core::keys::Seed;
use kunai_core::links::{self, Link, Target};
use kunai_core::pinid::PinId;
use kunai_core::records::{Finding, Meta};
use kunai_core::verify::{self, PinState};
use pace::Patience;
use reqwest::blocking::Client as Http;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub mod account;
pub mod agent;
pub mod blocks;
pub mod car;
pub mod dir;
pub mod fork;
pub mod given;
pub mod history;
pub mod mcp;
pub mod names;
pub mod open;
pub mod pace;
pub mod par;
pub mod phrase;
pub mod pieces;
pub mod private;
pub mod rekey;
pub mod release;
pub mod remote_helper;
pub mod repo;
pub mod share;
pub mod stamp;
pub mod wait;

/// Give freed blocks back to the system at once. glibc raises the size from
/// which it does so each time a larger piece is freed. After the first block of
/// 1 MiB every later one then stays in the arena of the thread that freed it, and a
/// program that hands blocks from thread to thread grows with what has passed
/// through it (D287). The first thing a program does; a size that is set stays.
pub fn return_freed_blocks() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: a plain call that changes a number of the allocator.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 << 10);
    }
}

pub use open::{Reader, open, own_pin};

pub const DEFAULT_INSTANCE: &str = "https://kunai.io";

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

fn http() -> Http {
    Http::builder()
        .timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("kunai-cli/", env!("CARGO_PKG_VERSION")))
        .build()
        .expect("http client")
}

// ---------------------------------------------------------------------------
// Key file

static ACTING: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// From here on, use the seed of this agent of the key's owner.
pub fn act_as(agent: &str) {
    let _ = ACTING.set(agent.into());
}

/// The agent whose seed is used in place of the key's own: `--agent`, or
/// `KUNAI_AGENT`, which git's helper reads.
pub fn acting() -> Option<String> {
    ACTING.get().cloned().or_else(|| std::env::var("KUNAI_AGENT").ok().filter(|a| !a.is_empty()))
}

/// Where this key's notes are: [`key_dir`], and below it for an agent.
pub fn config_dir() -> PathBuf {
    match acting() {
        // Checked before a seed is derived; here it must be no path.
        Some(a) if kunai_core::keys::agent_name(&a).is_ok() => key_dir().join("agents").join(a),
        _ => key_dir(),
    }
}

/// `KUNAI_CONFIG_DIR`, else `$XDG_CONFIG_HOME/kunai`, else `~/.config/kunai`.
pub fn key_dir() -> PathBuf {
    if let Ok(d) = std::env::var("KUNAI_CONFIG_DIR") {
        return d.into();
    }
    if let Ok(d) = std::env::var("XDG_CONFIG_HOME") {
        return PathBuf::from(d).join("kunai");
    }
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".config/kunai")
}

/// The seed from `KUNAI_SEED`, or the key file. With `create`, a missing key
/// file is generated with mode 0600. For an agent, its seed of that one.
pub fn load_seed(create: bool) -> Result<Seed> {
    match acting() {
        Some(a) => Ok(owner_seed(false)?.agent(&a)?),
        None => owner_seed(create),
    }
}

/// [`load_seed`], whoever acts.
pub fn owner_seed(create: bool) -> Result<Seed> {
    if let Ok(s) = std::env::var("KUNAI_SEED") {
        return Seed::from_text(&s).context("KUNAI_SEED is not a valid seed");
    }
    let path = key_dir().join("seed");
    match std::fs::read_to_string(&path) {
        Ok(s) => Seed::from_text(&s).with_context(|| format!("{} is not a valid seed", path.display())),
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) && create => {
            let seed = Seed::generate();
            if let Err(e) = write_secret(&path, &seed.to_text()) {
                // Another kunai was first: its key is the one of this machine.
                if path.exists() {
                    return owner_seed(false);
                }
                return Err(e.context("this machine has no key yet, and one cannot be kept there; KUNAI_CONFIG_DIR names another directory"));
            }
            account::remember_made(&seed);
            eprintln!(
                "created a new key file at {}\n\
                 It is the only thing that opens and updates your pins, and nobody can give it back. To back it up, copy that\n\
                 file to a safe place, or run `kunai key phrase` and write down the 24 words.",
                path.display()
            );
            Ok(seed)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            bail!("no key file at {} and KUNAI_SEED is not set", path.display())
        }
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// Whether the seed in use says that it is an agent's (D391).
pub fn agents_seed() -> bool {
    acting().is_some() || std::env::var("KUNAI_SEED").or_else(|_| std::fs::read_to_string(key_dir().join("seed"))).is_ok_and(|s| Seed::is_agent_text(&s))
}

/// Whether a new pin is linked to the account of the key that makes it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Linking {
    #[default]
    No,
    Asked,
    /// What an agent's seed does unasked: a pin that nobody opens in time is
    /// removed, and no person reads what an agent is told about that.
    Usual,
}

impl From<bool> for Linking {
    fn from(asked: bool) -> Self {
        if asked { Linking::Asked } else { Linking::No }
    }
}

impl Linking {
    /// `--account`, `--account=false` or neither.
    pub fn of(asked: Option<bool>) -> Self {
        asked.map_or_else(|| if agents_seed() { Linking::Usual } else { Linking::No }, Into::into)
    }
    pub fn yes(self) -> bool {
        self != Linking::No
    }
    /// Link pin `index`, before anything of it is sent. Unasked, an instance
    /// that takes no more new accounts today is no reason not to publish.
    /// Whether it is linked now.
    pub(crate) fn link(self, inst: &Instance, seed: &Seed, index: u64) -> Result<bool> {
        if !self.yes() {
            return Ok(false);
        }
        match inst.claim(seed, index, "claim") {
            Err(e) if self == Linking::Usual && e.downcast_ref::<pace::Refused>().is_some_and(|r| r.code.as_deref() == Some("new_accounts")) => {
                eprintln!("{} takes no more new accounts from this address today: publishing without one", inst.base);
                Ok(false)
            }
            r => r.map(|_| true),
        }
    }
}

/// Write a file that is not there yet, for its owner alone, and on the disk
/// when this returns: a key must not be lost to a power cut a moment later.
/// Whoever sees the file sees all of it.
pub fn write_secret(path: &std::path::Path, text: &str) -> Result<()> {
    if let Some(d) = path.parent() {
        private::dir(d).with_context(|| format!("creating {}", d.display()))?;
    }
    private::write_new(path, &format!("{text}\n")).with_context(|| format!("creating {}", path.display()))
}

#[derive(Serialize, Deserialize, Default)]
pub(crate) struct LocalState {
    next_index: u64,
    #[serde(skip)]
    asked: bool,
}

impl LocalState {
    /// The number just tried is used, by another device or because this one
    /// is new to the key: go on where the list of pins ends. The numbers
    /// have no gaps, since a scan stops at one.
    pub(crate) fn skip(&mut self, inst: &Instance, seed: &Seed) {
        if !std::mem::replace(&mut self.asked, true)
            && let Some(next) = account::next(inst, seed)
        {
            self.next_index = self.next_index.max(next);
        }
    }
}

pub(crate) fn local_state() -> LocalState {
    std::fs::read_to_string(config_dir().join("state.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub(crate) fn save_local_state(s: &LocalState) -> Result<()> {
    private::dir(&config_dir())?;
    private::write(&config_dir().join("state.json"), &serde_json::to_string(s)?)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Rollback detection

/// The highest head sequence this machine has verified for each pin, kept
/// in `seen.json` in the config directory. Signatures prove who wrote a
/// record, not that it is the newest: an instance or cache can serve an
/// older, correctly signed state. Remembering the highest sequence turns
/// that into an error, for pins this machine has read before.
#[derive(Clone)]
pub struct SeenSeqs {
    path: PathBuf,
}

impl SeenSeqs {
    pub fn at(path: impl Into<PathBuf>) -> Self {
        SeenSeqs { path: path.into() }
    }

    /// `seen.json` in the config directory.
    pub fn default_store() -> Self {
        Self::at(config_dir().join("seen.json"))
    }

    fn load(&self) -> std::collections::BTreeMap<String, u64> {
        std::fs::read_to_string(&self.path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn get(&self, pin: &PinId) -> Option<u64> {
        self.load().get(&pin.to_string()).copied()
    }

    /// Refuse `seq` if a higher one was seen; otherwise remember it.
    pub fn check(&self, pin: &PinId, seq: u64) -> std::result::Result<(), String> {
        self.check_or_accept(pin, seq, false)
    }

    /// Like `check`; with `accept`, a lower sequence is accepted instead of
    /// refused: the remembered sequence for this pin is reset to it, and a
    /// notice naming both sequences is printed. Never silent.
    pub fn check_or_accept(&self, pin: &PinId, seq: u64, accept: bool) -> std::result::Result<(), String> {
        let mut m = self.load();
        let key = pin.to_string();
        match m.get(&key) {
            Some(&seen) if seq < seen && accept => {
                eprintln!("{}", rollback_accepted(pin, seq, seen));
                m.insert(key, seq);
                self.save(&m);
                return Ok(());
            }
            Some(&seen) if seq < seen => return Err(rollback_refused(pin, seq, seen)),
            Some(&seen) if seq == seen => return Ok(()),
            _ => {}
        }
        m.insert(key, seq);
        self.save(&m);
        Ok(())
    }

    /// Remember a sequence this machine just wrote (publish or
    /// update): the server accepted it, so it is the newest this machine knows.
    pub fn record(&self, pin: &PinId, seq: u64) {
        let mut m = self.load();
        let e = m.entry(pin.to_string()).or_insert(0);
        if seq > *e {
            *e = seq;
            self.save(&m);
        }
    }

    fn save(&self, m: &std::collections::BTreeMap<String, u64>) {
        if let Some(d) = self.path.parent() {
            let _ = private::dir(d);
        }
        // Best effort: failing to remember is not a reason to refuse a read.
        let _ = private::write(&self.path, &serde_json::to_string(m).unwrap_or_default());
    }
}

pub fn rollback_refused(pin: &PinId, seq: u64, seen: u64) -> String {
    format!(
        "rollback: the source served head sequence {seq} for {pin}, but this machine has already verified sequence {seen}. \
         It is serving an older state of the pin (a rolled-back instance or a stale cache); refusing it. If the instance \
         was restored from a backup and you accept that versions after sequence {seq} are lost on it, run the command \
         again with --accept-rollback"
    )
}

pub fn rollback_accepted(pin: &PinId, seq: u64, seen: u64) -> String {
    format!(
        "warning: accepting a rollback of {pin}: accepting head sequence {seq} and abandoning sequence {seen}, which this \
         machine verified before. Versions published after sequence {seq} are lost on this instance. This machine now \
         remembers sequence {seq} for this pin"
    )
}

/// Rollback memory and whether to accept a rollback, for one command.
#[derive(Clone)]
pub struct Fresh {
    pub seen: SeenSeqs,
    pub accept: bool,
}

impl Fresh {
    pub fn new(seen: SeenSeqs, accept: bool) -> Self {
        Fresh { seen, accept }
    }
    fn check(&self, pin: &PinId, rec: &[u8]) -> kunai_core::Result<()> {
        // Only a record that verifies counts; a bad one fails later anyway.
        if let Ok(info) = verify::verify_ipns(pin, rec, now()) {
            self.seen.check_or_accept(pin, info.sequence, self.accept).map_err(kunai_core::Error::Record)?;
        }
        Ok(())
    }
}

/// A source whose IPNS records are checked against `SeenSeqs` before
/// anything else is fetched.
pub struct Checked<'a, S: Source + ?Sized> {
    inner: &'a S,
    fresh: Fresh,
}

impl<'a, S: Source + ?Sized> Checked<'a, S> {
    pub fn new(inner: &'a S, seen: SeenSeqs) -> Self {
        Checked { inner, fresh: Fresh::new(seen, false) }
    }
    /// With `accept`, a rolled-back head is accepted with a notice (`--accept-rollback`).
    pub fn accepting(inner: &'a S, seen: SeenSeqs, accept: bool) -> Self {
        Checked { inner, fresh: Fresh::new(seen, accept) }
    }
}

impl<S: Source + ?Sized> Source for Checked<'_, S> {
    fn ipns(&self, pin: &PinId) -> kunai_core::Result<Vec<u8>> {
        let rec = self.inner.ipns(pin)?;
        self.fresh.check(pin, &rec)?;
        Ok(rec)
    }
    fn block(&self, cid: &Cid) -> kunai_core::Result<Vec<u8>> {
        self.inner.block(cid)
    }
}

/// The derivation index of a pin this seed owns.
pub fn index_of(seed: &Seed, pin: &PinId) -> Result<u64> {
    if let Some(g) = kunai_core::account::generation_of(seed, pin) {
        return Ok(kunai_core::account::index(g)?);
    }
    // A command asks several times, and each try takes a key's derivation.
    static LAST: std::sync::Mutex<u64> = std::sync::Mutex::new(0);
    let last = *LAST.lock().unwrap_or_else(|e| e.into_inner());
    if &seed.pin_key(last).pin_id() == pin {
        return Ok(last);
    }
    let limit = local_state().next_index.max(account::known_next(seed)) + 4096;
    let i = find_index(seed, pin, limit).ok_or_else(|| anyhow!("pin {pin} was not made with this key"))?;
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = i;
    Ok(i)
}

// ---------------------------------------------------------------------------
// Sources

/// A kunai instance's raw block and IPNS endpoints.
pub struct Instance {
    pub base: String,
    http: Http,
    /// Where this instance's blocks are read.
    pub blocks: blocks::BlockAddress,
    /// When set, every IPNS record read through this instance is checked
    /// against the remembered sequences, and every head this machine
    /// publishes through it is remembered.
    fresh: Option<Fresh>,
    /// New pins are made with compression off.
    pub plain: bool,
    /// What is said of where the next versions come from.
    pub with: kunai_core::build::With,
    patience: Patience,
}

#[derive(Debug)]
pub enum PublishError {
    Conflict(Value),
    Other(anyhow::Error),
}

impl Instance {
    pub fn new(base: &str) -> Self {
        let http = http();
        Instance {
            base: base.trim_end_matches('/').to_string(),
            blocks: blocks::BlockAddress::new(base, http.clone()),
            http,
            fresh: None,
            plain: plain_wanted(),
            with: Default::default(),
            patience: Patience::cli(),
        }
    }

    /// Check reads against, and record writes in, `fresh`.
    pub fn with_fresh(mut self, fresh: Fresh) -> Self {
        self.fresh = Some(fresh);
        self
    }

    /// Give up on a request rather than wait long: for what can be done
    /// again later.
    pub fn impatient(mut self) -> Self {
        self.patience.max_wait = self.patience.max_wait.min(Duration::from_millis(600));
        self
    }

    /// Remember a head sequence this machine just published.
    pub fn record_seq(&self, pin: &PinId, seq: u64) {
        if let Some(f) = &self.fresh {
            f.seen.record(pin, seq);
        }
    }

    /// `with`, and the proofs that the next head of a pin takes on.
    pub(crate) fn with_proofs(&self, seed: &Seed, index: u64, state: &PinState) -> Result<kunai_core::build::With> {
        let names = kunai_core::names::Names::of_owner(seed, index, state)?;
        Ok(kunai_core::build::With { proofs: stamp::gather(self, seed, index, &names), ..self.with.clone() })
    }

    pub(crate) fn post_cbor(&self, path: &str, body: Vec<u8>) -> std::result::Result<Value, PublishError> {
        self.post_signed(path, &mut || Ok(body.clone()))
    }

    /// POST a body made by `build`, which is called again for every
    /// attempt when the instance asks to slow down.
    pub(crate) fn post_signed(&self, path: &str, build: &mut dyn FnMut() -> Result<Vec<u8>>) -> std::result::Result<Value, PublishError> {
        self.post_body(path, &mut || Ok(build()?.into()))
    }

    fn post_body(&self, path: &str, build: &mut dyn FnMut() -> Result<pace::Body>) -> std::result::Result<Value, PublishError> {
        let url = format!("{}{path}", self.base);
        let r = self.patience.send(&mut || Ok(build()?.on(self.http.post(&url)))).map_err(PublishError::Other)?;
        self.blocks.heard(&r);
        let status = r.status();
        let v: Value = pace::json(r).unwrap_or(Value::Null);
        if status.as_u16() == 409 {
            return Err(PublishError::Conflict(v));
        }
        if !status.is_success() {
            return Err(PublishError::Other(pace::refusal(status, &v)));
        }
        Ok(v)
    }

    /// This instance as a source of whole-version streams.
    pub fn car(&self) -> car::CarSource {
        car::CarSource::instance(&self.base, self.http.clone())
    }

    pub fn publish(&self, p: &Prepared) -> std::result::Result<Value, PublishError> {
        self.post_cbor("/api/v1/publish", p.body.encode())
    }

    pub fn unpin(&self, body: Vec<u8>) -> Result<Value> {
        self.post_cbor("/api/v1/unpin", body).map_err(|e| match e {
            PublishError::Conflict(v) => anyhow!("conflict: {v}"),
            PublishError::Other(e) => e,
        })
    }

    pub fn pin_exists(&self, pin: &PinId) -> Result<bool> {
        let r = self.get_paced(&format!("/api/v1/pins/{pin}"))?;
        match r.status().as_u16() {
            200 | 410 | 451 => Ok(true),
            404 => Ok(false),
            s => bail!("{}: unexpected status {s}", self.base),
        }
    }

    pub fn pin_info(&self, pin: &PinId) -> Result<Value> {
        let r = self.get_paced(&format!("/api/v1/pins/{pin}"))?;
        if !r.status().is_success() {
            bail!("{}", r.status());
        }
        pace::json(r)
    }

    /// The signed grant behind a share link, asked for by the lookup ID
    /// that `token` gives: the token itself is not sent. Errors do not name
    /// the link.
    pub fn grant(&self, token: &Token) -> Result<Grant> {
        let lookup = token.lookup();
        let r = self.get_paced(&format!("/api/v1/grants/{}", kunai_core::util::b64url(&lookup)))?;
        match r.status().as_u16() {
            200 => {}
            404 => bail!("{}", open::DEAD_LINK),
            _ => {
                let status = r.status();
                return Err(pace::refusal(status, &pace::json(r).unwrap_or(Value::Null)));
            }
        }
        let g = Grant::decode(&pace::read(r)?)?;
        if g.lookup != lookup {
            bail!("{} answered with another link's grant", self.base);
        }
        Ok(g)
    }

    /// Hold until the pin behind a share link has a record with a higher number
    /// than `seq`, for at most `secs`: whether it has one. Only the lookup ID
    /// is sent.
    pub fn grant_after(&self, token: &Token, seq: u64, secs: u64) -> Result<bool> {
        let url = format!("{}/api/v1/grants/{}/after/{seq}", self.base, kunai_core::util::b64url(&token.lookup()));
        let r = self.patience.send(&mut || Ok(self.http.get(&url).header("Prefer", format!("wait={secs}"))))?;
        match r.status().as_u16() {
            200 => Ok(true),
            204 => Ok(false),
            _ => {
                let status = r.status();
                let v = pace::json(r).unwrap_or(Value::Null);
                match (status.as_u16(), v["error"].as_str()) {
                    (404, Some("link")) => bail!("{}", open::DEAD_LINK),
                    (404 | 405, _) => bail!("{} is an instance from before links could be waited on; ask its operator to update it", self.base),
                    _ => Err(pace::refusal(status, &v)),
                }
            }
        }
    }

    /// The answer to a signed request, whatever it is.
    pub(crate) fn post_paced(&self, path: &str, build: &mut dyn FnMut() -> Result<Vec<u8>>) -> Result<reqwest::blocking::Response> {
        let url = format!("{}{path}", self.base);
        let r = self.patience.send(&mut || Ok(self.http.post(&url).body(build()?)))?;
        self.blocks.heard(&r);
        Ok(r)
    }

    pub(crate) fn get_paced(&self, path: &str) -> Result<reqwest::blocking::Response> {
        let url = format!("{}{path}", self.base);
        let r = self.patience.send(&mut || Ok(self.http.get(&url)))?;
        self.blocks.heard(&r);
        Ok(r)
    }

    /// Fetches one block, for [`blocks::Ahead`].
    pub fn getter(&self) -> blocks::Get {
        let (at, all) = (self.blocks.clone(), self.blocks.clone());
        blocks::Get::new(move |c| match at.get(c)? {
            blocks::Got::Bytes(b) => Ok(b),
            blocks::Got::Missing => bail!("GET {}/ipfs/{c}: 404 Not Found (its author may have removed it)", at.at()),
            blocks::Got::Gone => bail!("GET {}/ipfs/{c}: 410 Gone: removed by its author or the instance", at.at()),
        })
        .with(move |cids| all.many(cids))
    }

    fn get(&self, path: &str) -> kunai_core::Result<Vec<u8>> {
        let r = self.get_paced(path).map_err(|e| kunai_core::Error::Invalid(e.to_string()))?;
        let status = r.status();
        if !status.is_success() {
            return Err(kunai_core::Error::Invalid(format!("GET {path}: {status}")));
        }
        pace::read(r).map_err(|e| kunai_core::Error::Invalid(e.to_string()))
    }
}

impl repo::Signed for Instance {
    fn base(&self) -> &str {
        &self.base
    }
    fn post(&self, path: &str, build: &mut dyn FnMut() -> Result<pace::Body>) -> Result<Value> {
        self.post_body(path, build).map_err(repo::err)
    }
}

impl Source for Instance {
    fn ipns(&self, pin: &PinId) -> kunai_core::Result<Vec<u8>> {
        let rec = self.get(&format!("/api/v1/ipns/{pin}"))?;
        if let Some(f) = &self.fresh {
            f.check(pin, &rec)?;
        }
        Ok(rec)
    }
    fn block(&self, cid: &Cid) -> kunai_core::Result<Vec<u8>> {
        self.getter().one(cid).map_err(blocks::core)
    }
}

/// Print what went wrong, as `main` would, but nothing that a terminal obeys:
/// an error may repeat a name or an instance's words.
pub fn say_error(start: &str, e: &anyhow::Error) {
    eprintln!("{start}{}", kunai_core::util::shown_lines(&format!("{e:?}")));
}

/// Any IPFS trustless gateway: no kunai server involved.
pub struct Gateway {
    pub base: String,
    http: Http,
}

impl Gateway {
    pub fn new(base: &str) -> Self {
        Gateway { base: base.trim_end_matches('/').to_string(), http: http() }
    }
    fn get(&self, path: &str, accept: &str) -> kunai_core::Result<Vec<u8>> {
        let url = format!("{}{path}", self.base);
        let r = Patience::cli().send(&mut || Ok(self.http.get(&url).header("Accept", accept))).map_err(|e| kunai_core::Error::Invalid(e.to_string()))?;
        if !r.status().is_success() {
            return Err(kunai_core::Error::Invalid(format!("GET {path}: {}", r.status())));
        }
        pace::read(r).map_err(|e| kunai_core::Error::Invalid(e.to_string()))
    }
}

impl Source for Gateway {
    fn ipns(&self, pin: &PinId) -> kunai_core::Result<Vec<u8>> {
        self.get(&format!("/ipns/{pin}?format=ipns-record"), "application/vnd.ipfs.ipns-record")
    }
    fn block(&self, cid: &Cid) -> kunai_core::Result<Vec<u8>> {
        let b = self.get(&format!("/ipfs/{cid}?format=raw"), "application/vnd.ipld.raw")?;
        cids::check(cid, &b)?;
        Ok(b)
    }
}

// ---------------------------------------------------------------------------
// Operations

/// Parse a link or pin ID, with the instance it names or `instance`.
pub fn parse_link(input: &str, instance: &str) -> Result<(Link, Instance)> {
    let link = links::parse(input)?;
    let inst = Instance::new(link.base.as_deref().unwrap_or(instance));
    Ok((link, inst))
}

/// The pin that one of a pin's own addresses names.
pub fn pin_of(target: &Target, src: &dyn Source) -> Result<PinId> {
    Ok(match target {
        Target::Latest(p) | Target::Number(p, _) => *p,
        Target::Version(c) => verify::verify_version_any(c, &src.block(c)?)?.0,
        Target::Share(..) => bail!("a share link does not say which pin it opens"),
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct Published {
    pub pin: String,
    pub n: u64,
    pub version: String,
    pub content: String,
    /// The pin's own address. Only its owner can open it.
    pub address: String,
    /// This version's own address.
    pub permanent: String,
    /// When the instance removes the pin if nobody opens it through a link:
    /// it is linked to no account. Unix seconds.
    pub removed_after: Option<u64>,
    /// This command linked the pin to an account.
    #[serde(skip)]
    pub linked: bool,
}

impl Published {
    pub fn say_kept(&self) {
        say_kept(self.removed_after, self.linked, &self.address);
    }
}

/// What is said, on one line, with everything that is published: whether the
/// instance keeps the pin, and what to do when it does not. `linked`: this
/// command linked it.
pub fn say_kept(removed_after: Option<u64>, linked: bool, address: &str) {
    match removed_after {
        Some(t) => {
            let day = kunai_core::util::rfc3339(t);
            eprintln!(
                "This pin will not be kept: it is linked to no account, and the instance removes it after {} unless somebody opens it through a share link. To keep it: kunai claim {address}",
                day.get(..10).unwrap_or(&day)
            );
        }
        None if linked => eprintln!("This pin will be kept: it is linked to the account of this key."),
        None => eprintln!("This pin will be kept: the instance does not remove it for being old or unopened."),
    }
}

pub(crate) fn published(inst: &Instance, p: &Prepared, answer: &Value, linked: bool) -> Published {
    Published {
        pin: p.pin.to_string(),
        n: p.n,
        version: p.version_cid.to_string(),
        content: p.content_cid.to_string(),
        address: links::format(&inst.base, &Target::Latest(p.pin)),
        permanent: links::format(&inst.base, &Target::Version(p.version_cid)),
        removed_after: answer["unclaimed"]["removed_after"].as_u64(),
        linked,
    }
}

/// The pin that the next new one will be. Nothing is taken: the numbers of a
/// seed's pins have no gaps, so one is used only by what is published there.
pub fn new_pin(inst: &Instance, seed: &Seed) -> Result<PinId> {
    let mut st = local_state();
    for _ in 0..64 {
        let pin = seed.pin_key(st.next_index).pin_id();
        if !inst.pin_exists(&pin)? {
            return Ok(pin);
        }
        st.next_index += 1;
        st.skip(inst, seed);
    }
    bail!("could not find a free pin index")
}

/// `KUNAI_COMPRESS=off`: new pins are made with compression off, by `kunai
/// publish` and by a first `git push` alike (SPEC.md, "Compression").
pub fn plain_wanted() -> bool {
    std::env::var("KUNAI_COMPRESS").is_ok_and(|v| matches!(v.trim(), "off" | "0" | "false" | "no"))
}

/// Publish a new pin under the next free index of this seed.
pub fn publish_new(inst: &Instance, seed: &Seed, text: &[u8], meta: Meta, findings: &[Finding]) -> Result<Published> {
    publish_new_in(inst, seed, text, meta, findings, Linking::No)
}

/// The same; with `account`, the pin is linked to the seed's account first,
/// so that it is never a pin without one.
pub fn publish_new_in(inst: &Instance, seed: &Seed, text: &[u8], meta: Meta, findings: &[Finding], account: Linking) -> Result<Published> {
    let mut st = local_state();
    for _ in 0..64 {
        let index = st.next_index;
        st.next_index += 1;
        let pin = seed.pin_key(index).pin_id();
        if inst.pin_exists(&pin)? {
            st.skip(inst, seed);
            continue;
        }
        let root = kunai_core::build::root_key(seed, index, None).squeezing(!inst.plain);
        let p = kunai_core::build::prepare_publish_with(
            seed,
            index,
            None,
            &Draft { text, meta: meta.clone(), findings: findings.to_vec() },
            &root,
            &inst.with,
            now(),
        )?;
        let linked = account.link(inst, seed, index)?;
        match inst.publish(&p) {
            Ok(a) => {
                save_local_state(&st)?;
                inst.record_seq(&p.pin, p.seq);
                return Ok(published(inst, &p, &a, linked));
            }
            // Another device took this index between the probe and the publish.
            Err(PublishError::Conflict(_)) => continue,
            Err(PublishError::Other(e)) => return Err(e),
        }
    }
    bail!("could not find a free pin index")
}

/// The verified current state of a pin this seed owns.
pub fn owned_state(inst: &Instance, seed: &Seed, pin: &PinId) -> Result<(u64, PinState, kunai_core::records::HeadRecord, kunai_core::records::VersionRecord)> {
    let index = index_of(seed, pin)?;
    let (state, head, version) = fetch::latest(inst, pin, now())?;
    Ok((index, state, head, version))
}

/// Publish a new version. `meta` of `None` keeps the previous metadata.
pub fn update(inst: &Instance, seed: &Seed, pin: &PinId, text: &[u8], meta: Option<Meta>, findings: &[Finding]) -> Result<Published> {
    for _ in 0..3 {
        let (index, state, _head, latest) = owned_state(inst, seed, pin)?;
        let meta = match &meta {
            Some(m) => m.clone(),
            None => verify::open_meta(&latest, &seed.root_key(index, latest.enc.epoch))?,
        };
        let root = kunai_core::build::root_key(seed, index, Some(&state));
        let with = inst.with_proofs(seed, index, &state)?;
        let p = kunai_core::build::prepare_publish_with(seed, index, Some(&state), &Draft { text, meta, findings: findings.to_vec() }, &root, &with, now())?;
        match inst.publish(&p) {
            Ok(a) => {
                inst.record_seq(pin, p.seq);
                return Ok(published(inst, &p, &a, false));
            }
            // Someone published in between: fetch the new head and rebase.
            Err(PublishError::Conflict(_)) => continue,
            Err(PublishError::Other(e)) => return Err(e),
        }
    }
    bail!("the pin kept changing; try again")
}

/// Unpin one version (by number) or the whole pin.
pub fn unpin(inst: &Instance, seed: &Seed, pin: &PinId, version: Option<u64>) -> Result<Value> {
    let index = index_of(seed, pin)?;
    let target = match version {
        None => None,
        Some(n) => Some(names::numbered(inst, seed, pin, n)?.0),
    };
    inst.post_signed("/api/v1/unpin", &mut || Ok(prepare_unpin(seed, index, &inst.base, target, now())?.encode())).map_err(|e| match e {
        PublishError::Conflict(v) => anyhow!("conflict: {v}"),
        PublishError::Other(e) => e,
    })
}

/// One verified version, decrypted on this machine.
#[derive(Debug, Clone, Serialize)]
pub struct Got {
    pub pin: String,
    pub n: u64,
    pub latest: u64,
    pub version: String,
    pub content: String,
    pub signer: String,
    pub title: Option<String>,
    pub mime: String,
    pub lang: Option<String>,
    pub created: u64,
    pub permalink: String,
    pub text: String,
}

pub fn get(src: &dyn Source, base: &str, r: &Reader) -> Result<Got> {
    let r = fetch::read(src, &r.pin, r.which, &r.access, now())?;
    Ok(Got {
        pin: r.pin.to_string(),
        n: r.n,
        latest: r.latest_n,
        version: r.version_cid.to_string(),
        content: r.version.body_cid().to_string(),
        signer: r.pin.to_string(),
        title: r.meta.title.clone(),
        mime: r.meta.mime.clone(),
        lang: r.meta.lang.clone(),
        created: r.version.created,
        permalink: links::format(base, &Target::Version(r.version_cid)),
        text: String::from_utf8(r.text).context("content is not UTF-8")?,
    })
}

/// Bytes `range` of the file at `path` (empty for a pin of one file), read
/// from the blocks that hold them and nothing more. Every block is checked;
/// the git ID of the file covers all of it and is not.
pub fn read_range(inst: &Instance, r: &Reader, path: &str, range: std::ops::Range<u64>, out: &mut dyn std::io::Write) -> Result<()> {
    read_part(inst, r, path, out, |_| Ok(range))
}

/// [`read_range`], with the range chosen when the file's size is known.
pub fn read_part(
    inst: &Instance,
    r: &Reader,
    path: &str,
    out: &mut dyn std::io::Write,
    choose: impl FnOnce(u64) -> Result<std::ops::Range<u64>>,
) -> Result<()> {
    let rv = dir::open_version(inst, r)?;
    if !rv.record.is_tree() {
        if !path.is_empty() {
            bail!("version {} is a single file; it has no paths", rv.record.n);
        }
        let text = fetch::read(inst, &r.pin, r.which, &r.access, now())?.text;
        let g = choose(text.len() as u64)?;
        let end = g.end.min(text.len() as u64);
        out.write_all(&text[g.start.min(end) as usize..end as usize])?;
        return Ok(());
    }
    match dir::resolve(inst, &rv, path)? {
        dir::At::File(c) => {
            let g = choose(c.entry.size)?;
            dir::read_file_to(inst, &c, Some(g), out)
        }
        dir::At::Dir(_) => bail!("a range is of one file; name the file"),
    }
}

/// `<first>-<last>`, `<first>-` or `-<count>`, counted from 0 with the last
/// byte included, as in HTTP: the bytes of a file of `size` it names.
pub fn parse_range(spec: &str, size: u64) -> Result<std::ops::Range<u64>> {
    let bad = || anyhow!("range {spec:?}: give <first>-<last>, <first>- or -<count>, counted from 0 (the file has {size} bytes)");
    let (a, b) = spec.trim().split_once('-').ok_or_else(bad)?;
    let num = |s: &str| s.parse::<u64>().map_err(|_| bad());
    let r = match (a, b) {
        ("", b) => size.saturating_sub(num(b)?)..size,
        (a, "") => num(a)?..size,
        (a, b) => num(a)?..num(b)?.saturating_add(1).min(size),
    };
    if r.is_empty() { Err(bad()) } else { Ok(r) }
}

#[derive(Debug, Clone, Serialize)]
pub struct HistoryEntry {
    pub n: u64,
    pub version: String,
    pub content: String,
    pub created: u64,
    pub title: Option<String>,
    /// False when the content block is gone (unpinned by the author).
    pub available: bool,
}

/// The verified history, newest first. A link that names one version shows
/// the history up to it; one that covers a path shows no titles.
pub fn history(src: &dyn Source, r: &Reader) -> Result<Vec<HistoryEntry>> {
    let at = fetch::at(src, &r.pin, if matches!(r.which, fetch::Which::Version(_)) { r.which } else { fetch::Which::Latest }, now())?;
    let mut out = vec![];
    for (cid, v) in fetch::walk(src, &r.pin, (at.cid, at.version), None)? {
        let available = src.block(&v.body_cid()).is_ok();
        let title = r.access.meta(&v).ok().flatten().and_then(|m| m.title);
        out.push(HistoryEntry { n: v.n, version: cid.to_string(), content: v.body_cid().to_string(), created: v.created, title, available });
    }
    Ok(out)
}
