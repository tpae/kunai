//! kunai CLI library: the HTTP client, key file handling and the
//! operations behind each command. `get` and `verify` never trust the
//! server: they fetch raw blocks and check them with kunai-core.

use anyhow::{Context, Result, anyhow, bail};
use kunai_core::build::{Draft, Prepared, find_index, prepare_publish, prepare_revoke, prepare_unpin};
use kunai_core::cids::{self, Cid};
use kunai_core::fetch::{self, Source};
use kunai_core::keys::Seed;
use kunai_core::links::{self, Link, Target};
use kunai_core::pinid::PinId;
use kunai_core::records::Meta;
use kunai_core::verify::{self, PinState};
use reqwest::blocking::Client as Http;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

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

/// `KUNAI_CONFIG_DIR`, else `$XDG_CONFIG_HOME/kunai`, else `~/.config/kunai`.
pub fn config_dir() -> PathBuf {
    if let Ok(d) = std::env::var("KUNAI_CONFIG_DIR") {
        return d.into();
    }
    if let Ok(d) = std::env::var("XDG_CONFIG_HOME") {
        return PathBuf::from(d).join("kunai");
    }
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".config/kunai")
}

/// The seed from `KUNAI_SEED`, or the key file. With `create`, a missing key
/// file is generated with mode 0600.
pub fn load_seed(create: bool) -> Result<Seed> {
    if let Ok(s) = std::env::var("KUNAI_SEED") {
        return Seed::from_text(&s).context("KUNAI_SEED is not a valid seed");
    }
    let path = config_dir().join("seed");
    match std::fs::read_to_string(&path) {
        Ok(s) => Seed::from_text(&s).with_context(|| format!("{} is not a valid seed", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && create => {
            let seed = Seed::generate();
            write_secret(&path, &seed.to_text())?;
            eprintln!("created a new key file at {} (back it up: it is the only way to update your pins)", path.display());
            Ok(seed)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            bail!("no key file at {} and KUNAI_SEED is not set", path.display())
        }
        Err(e) => Err(e.into()),
    }
}

pub fn write_secret(path: &std::path::Path, text: &str) -> Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    use std::io::Write;
    let mut f = o.open(path).with_context(|| format!("creating {}", path.display()))?;
    writeln!(f, "{text}")?;
    Ok(())
}

#[derive(Serialize, Deserialize, Default)]
struct LocalState {
    next_index: u64,
}

fn local_state() -> LocalState {
    std::fs::read_to_string(config_dir().join("state.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_local_state(s: &LocalState) -> Result<()> {
    let p = config_dir().join("state.json");
    std::fs::create_dir_all(config_dir())?;
    std::fs::write(p, serde_json::to_string(s)?)?;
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

    /// Remember a sequence this machine just wrote (publish, update,
    /// revoke): the server accepted it, so it is the newest this machine knows.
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
            let _ = std::fs::create_dir_all(d);
        }
        // Best effort: failing to remember is not a reason to refuse a read.
        let tmp = self.path.with_extension(format!("tmp{}", std::process::id()));
        if std::fs::write(&tmp, serde_json::to_string(m).unwrap_or_default()).is_ok() {
            let _ = std::fs::rename(&tmp, &self.path);
        }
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
    let limit = local_state().next_index + 4096;
    find_index(seed, pin, limit).ok_or_else(|| anyhow!("pin {pin} was not made with this key"))
}

// ---------------------------------------------------------------------------
// Sources

/// A kunai instance's raw block and IPNS endpoints.
pub struct Instance {
    pub base: String,
    http: Http,
    /// When set, every IPNS record read through this instance is checked
    /// against the remembered sequences, and every head this machine
    /// publishes through it is remembered.
    fresh: Option<Fresh>,
}

#[derive(Debug)]
pub enum PublishError {
    Conflict(Value),
    Other(anyhow::Error),
}

impl Instance {
    pub fn new(base: &str) -> Self {
        Instance { base: base.trim_end_matches('/').to_string(), http: http(), fresh: None }
    }

    /// Check reads against, and record writes in, `fresh`.
    pub fn with_fresh(mut self, fresh: Fresh) -> Self {
        self.fresh = Some(fresh);
        self
    }

    /// Remember a head sequence this machine just published.
    pub fn record_seq(&self, pin: &PinId, seq: u64) {
        if let Some(f) = &self.fresh {
            f.seen.record(pin, seq);
        }
    }

    fn post_cbor(&self, path: &str, body: Vec<u8>) -> std::result::Result<Value, PublishError> {
        let r = self
            .http
            .post(format!("{}{path}", self.base))
            .header("Content-Type", "application/cbor")
            .body(body)
            .send()
            .map_err(|e| PublishError::Other(e.into()))?;
        let status = r.status();
        let v: Value = r.json().unwrap_or(Value::Null);
        if status.as_u16() == 409 {
            return Err(PublishError::Conflict(v));
        }
        if !status.is_success() {
            return Err(PublishError::Other(anyhow!("{status}: {}", v["message"].as_str().unwrap_or("request failed"))));
        }
        Ok(v)
    }

    pub fn publish(&self, p: &Prepared) -> std::result::Result<Value, PublishError> {
        self.post_cbor("/api/v1/publish", p.body.encode())
    }

    pub fn revoke(&self, p: &Prepared) -> Result<Value> {
        self.post_cbor("/api/v1/revoke", p.body.encode()).map_err(|e| match e {
            PublishError::Conflict(v) => anyhow!("conflict: {v}"),
            PublishError::Other(e) => e,
        })
    }

    pub fn unpin(&self, body: Vec<u8>) -> Result<Value> {
        self.post_cbor("/api/v1/unpin", body).map_err(|e| match e {
            PublishError::Conflict(v) => anyhow!("conflict: {v}"),
            PublishError::Other(e) => e,
        })
    }

    pub fn pin_exists(&self, pin: &PinId) -> Result<bool> {
        let r = self.http.get(format!("{}/api/v1/pins/{pin}", self.base)).send()?;
        match r.status().as_u16() {
            200 | 410 | 451 => Ok(true),
            404 => Ok(false),
            s => bail!("{}: unexpected status {s}", self.base),
        }
    }

    pub fn pin_info(&self, pin: &PinId) -> Result<Value> {
        let r = self.http.get(format!("{}/api/v1/pins/{pin}", self.base)).send()?;
        if !r.status().is_success() {
            bail!("{}", r.status());
        }
        Ok(r.json()?)
    }

    pub fn alias(&self, pin: &PinId) -> Result<String> {
        let r = self.http.post(format!("{}/api/v1/alias", self.base)).json(&serde_json::json!({ "pin": pin.to_string() })).send()?;
        let status = r.status();
        let v: Value = r.json()?;
        if !status.is_success() {
            bail!("{status}: {}", v["message"]);
        }
        Ok(v["url"].as_str().unwrap_or_default().to_string())
    }

    /// Follow a short alias to its pin without following the redirect.
    pub fn resolve_alias(&self, alias: &str) -> Result<PinId> {
        let r = self.http.get(format!("{}/s/{alias}", self.base)).send()?;
        let loc = r.headers().get("location").and_then(|v| v.to_str().ok()).ok_or_else(|| anyhow!("alias {alias} not found"))?;
        let id = loc.trim_start_matches("/p/").split(['?', '/']).next().unwrap_or_default();
        Ok(PinId::parse(id)?)
    }

    fn get(&self, path: &str) -> kunai_core::Result<Vec<u8>> {
        let r = self.http.get(format!("{}{path}", self.base)).send().map_err(|e| kunai_core::Error::Invalid(e.to_string()))?;
        let status = r.status();
        if !status.is_success() {
            return Err(kunai_core::Error::Invalid(format!("GET {path}: {status}")));
        }
        r.bytes().map(|b| b.to_vec()).map_err(|e| kunai_core::Error::Invalid(e.to_string()))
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
        let b = self.get(&format!("/api/v1/blocks/{cid}"))?;
        cids::check(cid, &b)?;
        Ok(b)
    }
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
        let r = self
            .http
            .get(format!("{}{path}", self.base))
            .header("Accept", accept)
            .send()
            .map_err(|e| kunai_core::Error::Invalid(e.to_string()))?;
        if !r.status().is_success() {
            return Err(kunai_core::Error::Invalid(format!("GET {path}: {}", r.status())));
        }
        r.bytes().map(|b| b.to_vec()).map_err(|e| kunai_core::Error::Invalid(e.to_string()))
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

/// Parse a link; resolve a short alias through its instance.
pub fn parse_link(input: &str, instance: &str) -> Result<(Link, Instance)> {
    let mut link = links::parse(input)?;
    let inst = Instance::new(link.base.as_deref().unwrap_or(instance));
    if let Target::Alias(a) = &link.target {
        link.target = Target::Latest(inst.resolve_alias(a)?);
    }
    Ok((link, inst))
}

pub fn pin_of(target: &Target, src: &dyn Source) -> Result<PinId> {
    Ok(match target {
        Target::Latest(p) | Target::Number(p, _) => *p,
        Target::Version(c) => verify::verify_version_any(c, &src.block(c)?)?.0,
        Target::Alias(_) => bail!("resolve the alias first"),
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct Published {
    pub pin: String,
    pub n: u64,
    pub version: String,
    pub content: String,
    pub private: bool,
    /// Share link (`?k=`) for private pins, latest link for public ones.
    pub link: String,
    /// Browser-only link (`#k=`), private pins only.
    pub browser_link: Option<String>,
    pub latest: String,
    pub permanent: String,
}

fn published(inst: &Instance, p: &Prepared, private: bool) -> Published {
    let key = p.link_key.as_ref();
    let base = &inst.base;
    Published {
        pin: p.pin.to_string(),
        n: p.n,
        version: p.version_cid.to_string(),
        content: p.content_cid.to_string(),
        private,
        link: links::format(base, &Target::Latest(p.pin), key, false),
        browser_link: key.map(|k| links::format(base, &Target::Latest(p.pin), Some(k), true)),
        latest: links::format(base, &Target::Latest(p.pin), None, false),
        permanent: links::format(base, &Target::Version(p.version_cid), key, false),
    }
}

/// Publish a new pin under the next free index of this seed.
pub fn publish_new(inst: &Instance, seed: &Seed, text: &[u8], meta: Meta, private: bool) -> Result<Published> {
    let mut st = local_state();
    for _ in 0..64 {
        let index = st.next_index;
        st.next_index += 1;
        let pin = seed.pin_key(index).pin_id();
        if inst.pin_exists(&pin)? {
            continue;
        }
        let p = prepare_publish(seed, index, None, &Draft { text, meta: meta.clone(), private }, now())?;
        match inst.publish(&p) {
            Ok(_) => {
                save_local_state(&st)?;
                inst.record_seq(&p.pin, p.seq);
                return Ok(published(inst, &p, private));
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
pub fn update(inst: &Instance, seed: &Seed, pin: &PinId, text: &[u8], meta: Option<Meta>) -> Result<Published> {
    for _ in 0..3 {
        let (index, state, _head, latest) = owned_state(inst, seed, pin)?;
        let meta = match &meta {
            Some(m) => m.clone(),
            None => previous_meta(inst, seed, index, &latest)?,
        };
        let p = prepare_publish(seed, index, Some(&state), &Draft { text, meta, private: state.private }, now())?;
        match inst.publish(&p) {
            Ok(_) => {
                inst.record_seq(pin, p.seq);
                return Ok(published(inst, &p, state.private));
            }
            // Someone published in between: fetch the new head and rebase.
            Err(PublishError::Conflict(_)) => continue,
            Err(PublishError::Other(e)) => return Err(e),
        }
    }
    bail!("the pin kept changing; try again")
}

fn previous_meta(src: &dyn Source, seed: &Seed, index: u64, v: &kunai_core::records::VersionRecord) -> Result<Meta> {
    match &v.enc {
        None => Ok(v.meta.clone().unwrap_or_default()),
        Some(e) => {
            let content = src.block(&v.content)?;
            let ck = seed.content_key(index, e.epoch);
            Ok(verify::open_with_content_key(v, &ck, &content)?.meta)
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Revoked {
    pub pin: String,
    pub generation: u64,
    pub link: String,
    pub browser_link: String,
}

pub fn revoke(inst: &Instance, seed: &Seed, pin: &PinId) -> Result<Revoked> {
    let (index, state, _, _) = owned_state(inst, seed, pin)?;
    let p = prepare_revoke(seed, index, &state, now())?;
    inst.revoke(&p)?;
    inst.record_seq(pin, p.seq);
    let k = p.link_key.unwrap();
    Ok(Revoked {
        pin: pin.to_string(),
        generation: p.generation.unwrap_or(0),
        link: links::format(&inst.base, &Target::Latest(*pin), Some(&k), false),
        browser_link: links::format(&inst.base, &Target::Latest(*pin), Some(&k), true),
    })
}

/// Unpin one version (by number) or the whole pin.
pub fn unpin(inst: &Instance, seed: &Seed, pin: &PinId, version: Option<u64>) -> Result<Value> {
    let index = index_of(seed, pin)?;
    let target = match version {
        None => None,
        Some(n) => {
            let (state, _, latest) = fetch::latest(inst, pin, now())?;
            if n == 0 || n > state.latest_n {
                bail!("version {n} does not exist");
            }
            Some(fetch::walk(inst, pin, (state.version, latest), Some(n))?.pop().unwrap().0)
        }
    };
    inst.unpin(prepare_unpin(seed, index, &inst.base, target, now())?.encode())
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

pub fn get(src: &dyn Source, base: &str, link: &Link) -> Result<Got> {
    let r = fetch::read(src, &link.target, link.key.as_ref(), now())?;
    Ok(Got {
        pin: r.pin.to_string(),
        n: r.n,
        latest: r.latest_n,
        version: r.version_cid.to_string(),
        content: r.version.content.to_string(),
        signer: r.pin.to_string(),
        title: r.meta.title.clone(),
        mime: r.meta.mime.clone(),
        lang: r.meta.lang.clone(),
        created: r.version.created,
        permalink: links::format(base, &Target::Version(r.version_cid), None, false),
        text: String::from_utf8(r.text).context("content is not UTF-8")?,
    })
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

/// The verified history, newest first. Titles are decrypted when a key is given.
pub fn history(src: &dyn Source, pin: &PinId, key: Option<&[u8; 32]>) -> Result<Vec<HistoryEntry>> {
    let (state, head, latest) = fetch::latest(src, pin, now())?;
    let chain = fetch::walk(src, pin, (state.version, latest), None)?;
    let mut out = vec![];
    for (cid, v) in chain {
        let content = src.block(&v.content).ok();
        let title = match (&v.meta, &v.enc, key, &content) {
            (Some(m), _, _, _) => m.title.clone(),
            (None, Some(_), Some(k), Some(c)) => verify::open_version(&head, k, &v, c).ok().and_then(|o| o.meta.title),
            _ => None,
        };
        out.push(HistoryEntry { n: v.n, version: cid.to_string(), content: v.content.to_string(), created: v.created, title, available: content.is_some() });
    }
    Ok(out)
}
