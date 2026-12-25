//! The remote a `kunai://` URL names: the instance, the pin or the share
//! link, and the place blocks are read from (the instance, or an IPFS
//! gateway). Every request carries only CIDs, pin IDs and lookup IDs: no
//! token, seed or key is ever sent anywhere.

use crate::blocks::{BlockAddress, Got as Found};
use crate::car::{CarSource, Spool};
use crate::pace::Patience;
use crate::{Fresh, SeenSeqs};
use anyhow::{Context, Result, anyhow, bail};
use kunai_core::cids::{self, Cid};
use kunai_core::fetch::Source;
use kunai_core::grant::Token;
use kunai_core::keys::Seed;
use kunai_core::links;
use kunai_core::pinid::PinId;
use reqwest::blocking::Client;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

/// What a remote URL names on its instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Name {
    /// The owner's pin.
    Pin(PinId),
    /// A share link: read-only.
    Share(Token),
}

/// A parsed remote URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Url {
    /// The instance, as an `http(s)://host[:port]` base.
    pub base: String,
    pub name: Name,
}

/// The address of a pin for git, as `parse_url` reads it.
pub fn address(base: &str, pin: &PinId) -> String {
    let (scheme, host) = base.split_once("://").unwrap_or(("https", base));
    if (scheme == "http") == links::loopback(host) {
        return format!("kunai://{host}/{pin}");
    }
    format!("kunai::{scheme}://{host}/{pin}")
}

/// `kunai://<host>/<pin id>` or `kunai://<host>/s/<token>`, or, for an
/// instance at an explicit scheme, `kunai::https://<host>/...` (git passes
/// the part after `kunai::`). `kunai://` means HTTPS, except for loopback
/// hosts, which are spoken to in plain HTTP. Errors never repeat the URL: it
/// may hold a token.
pub fn parse_url(url: &str) -> Result<Url> {
    if url.contains(['#', '?']) {
        bail!("addresses with ?k= or #k= were made by an older kunai and no longer work; ask the owner for a share link");
    }
    let (scheme, rest) = if let Some(r) = url.strip_prefix("kunai://") {
        let host = r.split('/').next().unwrap_or_default();
        (if links::loopback(host) { "http" } else { "https" }, r)
    } else if let Some(r) = url.strip_prefix("https://") {
        ("https", r)
    } else if let Some(r) = url.strip_prefix("http://") {
        ("http", r)
    } else {
        bail!("a kunai remote is kunai://<instance host>/<pin id> or kunai://<instance host>/s/<token>");
    };
    let (host, path) = rest.split_once('/').ok_or_else(|| anyhow!("no pin ID or share link after the instance host"))?;
    if host.is_empty() || host.contains('@') {
        bail!("bad instance host in the remote's address");
    }
    let base = format!("{scheme}://{host}");
    let path = path.trim_end_matches('/');
    if let Some(t) = path.strip_prefix("s/") {
        if t.contains('/') {
            bail!("a kunai remote names a whole share link, with nothing after it");
        }
        return Ok(Url { base, name: Name::Share(Token::parse(t)?) });
    }
    let id = path.strip_prefix("p/").unwrap_or(path);
    if id.contains('/') {
        bail!("a kunai remote names a whole pin: kunai://<instance host>/<pin id>");
    }
    Ok(Url { base, name: Name::Pin(PinId::parse(id).context("the remote's address does not name a pin")?) })
}

// ------------------------------------------------------------------ sources

/// Where blocks and IPNS records are read from. A block that the source
/// says does not exist (404 or 410) is `None`, so a removed version can be
/// told apart from a failure.
pub trait Blocks: Send + Sync {
    fn block(&self, cid: &Cid) -> Result<Option<Vec<u8>>>;
    /// The pin's IPNS record, or `None` if the source has no such pin.
    fn ipns(&self, pin: &PinId) -> Result<Option<Vec<u8>>>;
    fn describe(&self) -> String;
    /// As many of these blocks as this source gives in one answer.
    fn many(&self, _cids: &[Cid]) -> Vec<(Cid, Vec<u8>)> {
        vec![]
    }
    /// The records of these versions, given with their bodies, and with
    /// `bodies` those too, as far as this source has them in one stream.
    fn records(&self, _versions: &[[Cid; 2]], _bodies: bool) -> HashMap<Cid, Vec<u8>> {
        HashMap::new()
    }
    /// This source as one of whole-version streams.
    fn car(&self) -> CarSource;
    /// Whether blocks are read somewhere else than where streams are.
    fn elsewhere(&self) -> bool {
        false
    }
    /// Versions at the tips of names whose content was removed, as this source
    /// says. Nothing proves it: it says where to look.
    fn gone(&self, _pin: &PinId) -> Option<HashSet<Cid>> {
        None
    }
    /// The records and bodies of up to `limit` versions below number
    /// `before`, newest first, if this source has a list of them. Nothing
    /// proves it: it says what to read ahead, never what a history is.
    fn versions(&self, _pin: &PinId, _before: u64, _limit: usize) -> Option<Vec<[Cid; 2]>> {
        None
    }
}

/// `from`, for reading ahead.
pub fn getter(from: Arc<dyn Blocks>) -> crate::blocks::Get {
    let (one, many) = (from.clone(), from);
    crate::blocks::Get::new(move |c| one.block(c)?.ok_or_else(|| anyhow!("block {c} is missing on {}", one.describe()))).with(move |c| many.many(c))
}

/// Blocks from streams, and one at a time from `rest` when no stream
/// brought them.
pub struct Streamed {
    pub spool: Spool,
    pub rest: Arc<dyn Blocks>,
}

impl Blocks for Streamed {
    fn block(&self, cid: &Cid) -> Result<Option<Vec<u8>>> {
        match self.spool.block(cid)? {
            Some(b) => Ok(Some(b)),
            None => self.rest.block(cid),
        }
    }
    fn ipns(&self, pin: &PinId) -> Result<Option<Vec<u8>>> {
        self.rest.ipns(pin)
    }
    fn describe(&self) -> String {
        self.rest.describe()
    }
    fn car(&self) -> CarSource {
        self.rest.car()
    }
}

pub(crate) fn client() -> Client {
    Client::builder()
        .timeout(Duration::from_secs(120))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("git-remote-kunai/", env!("CARGO_PKG_VERSION")))
        .pool_max_idle_per_host(32)
        .build()
        .expect("http client")
}

enum Got {
    Bytes(Vec<u8>),
    Missing,
    Gone,
}

/// GET what is no block, with a few retries for connection errors and 5xx answers, waiting
/// out 429 answers (`KUNAI_WAIT`); never a retry for another 4xx.
fn get(http: &Client, url: &str, accept: Option<&str>, tell: Option<&BlockAddress>) -> Result<Got> {
    let patience = Patience { retries: 2, ..Patience::cli() };
    let r = patience
        .send(&mut || {
            let rq = http.get(url);
            Ok(match accept {
                Some(a) => rq.header("Accept", a),
                None => rq,
            })
        })
        .with_context(|| format!("GET {url}"))?;
    if let Some(at) = tell {
        at.heard(&r);
    }
    match r.status().as_u16() {
        200 => Ok(Got::Bytes(crate::pace::read(r).with_context(|| format!("GET {url}"))?)),
        404 => Ok(Got::Missing),
        410 => Ok(Got::Gone),
        451 => bail!("GET {url}: unavailable for legal reasons: the operator of this instance denied it"),
        _ => bail!("GET {url}: {}", r.status()),
    }
}

/// A kunai instance's IPNS endpoint, and the address of its blocks.
pub struct InstanceBlocks {
    base: String,
    http: Client,
    at: BlockAddress,
}

impl InstanceBlocks {
    pub fn new(base: &str) -> Self {
        let http = client();
        InstanceBlocks { base: base.trim_end_matches('/').into(), at: BlockAddress::new(base, http.clone()), http }
    }
}

impl Blocks for InstanceBlocks {
    fn block(&self, cid: &Cid) -> Result<Option<Vec<u8>>> {
        match self.at.get(cid)? {
            Found::Missing | Found::Gone => Ok(None),
            Found::Bytes(b) => Ok(Some(b)),
        }
    }
    fn elsewhere(&self) -> bool {
        self.at.elsewhere()
    }
    fn many(&self, cids: &[Cid]) -> Vec<(Cid, Vec<u8>)> {
        self.at.many(cids)
    }
    fn records(&self, versions: &[[Cid; 2]], bodies: bool) -> HashMap<Cid, Vec<u8>> {
        // The store's own address, if there is one, carries the load.
        if self.elsewhere() { HashMap::new() } else { self.car().records(versions, bodies) }
    }
    fn ipns(&self, pin: &PinId) -> Result<Option<Vec<u8>>> {
        match get(&self.http, &format!("{}/api/v1/ipns/{pin}", self.base), None, Some(&self.at))? {
            Got::Bytes(b) => Ok(Some(b)),
            Got::Missing => Ok(None),
            Got::Gone => bail!("the pin {pin} was removed by its author or the instance"),
        }
    }
    fn gone(&self, pin: &PinId) -> Option<HashSet<Cid>> {
        let Ok(Got::Bytes(b)) = get(&self.http, &format!("{}/api/v1/pins/{pin}?limit=1", self.base), None, None) else { return None };
        let v: serde_json::Value = serde_json::from_slice(&b).ok()?;
        v["gone"].as_array()?.iter().map(|c| cids::parse(c.as_str()?).ok()).collect()
    }
    fn versions(&self, pin: &PinId, before: u64, limit: usize) -> Option<Vec<[Cid; 2]>> {
        let url = format!("{}/api/v1/pins/{pin}?before={before}&limit={limit}", self.base);
        let Ok(Got::Bytes(b)) = get(&self.http, &url, None, None) else { return None };
        let v: serde_json::Value = serde_json::from_slice(&b).ok()?;
        let cid = |v: &serde_json::Value| cids::parse(v.as_str()?).ok();
        v["versions"].as_array()?.iter().take(limit).map(|v| Some([cid(&v["cid"])?, cid(&v["content_cid"])?])).collect()
    }
    fn describe(&self) -> String {
        self.base.clone()
    }
    fn car(&self) -> CarSource {
        CarSource::instance(&self.base, self.http.clone())
    }
}

/// Records and directories asked for once and kept: a push reads the
/// directories it changes to derive their keys, and again to rebuild them.
/// A block that is missing is asked for again, and so is one after
/// [`KEPT`] bytes of others: a history is not kept in memory.
pub struct Once {
    inner: Arc<dyn Blocks>,
    kept: std::sync::Mutex<(std::collections::HashMap<Cid, Vec<u8>>, usize)>,
}

/// Bytes [`Once`] keeps at most, and of one block: records and directories,
/// not files.
const KEPT: usize = 16 << 20;
const KEPT_BLOCK: usize = 128 << 10;

impl Once {
    pub fn new(inner: Arc<dyn Blocks>) -> Self {
        Once { inner, kept: Default::default() }
    }
}

impl Blocks for Once {
    fn many(&self, cids: &[Cid]) -> Vec<(Cid, Vec<u8>)> {
        self.inner.many(cids)
    }
    fn block(&self, cid: &Cid) -> Result<Option<Vec<u8>>> {
        if let Some(b) = self.kept.lock().unwrap().0.get(cid) {
            return Ok(Some(b.clone()));
        }
        let got = self.inner.block(cid)?;
        if let Some(b) = got.as_ref().filter(|b| b.len() <= KEPT_BLOCK) {
            let mut k = self.kept.lock().unwrap();
            if k.1 + b.len() > KEPT {
                *k = Default::default();
            }
            k.1 += b.len();
            k.0.insert(*cid, b.clone());
        }
        Ok(got)
    }
    fn elsewhere(&self) -> bool {
        self.inner.elsewhere()
    }
    fn records(&self, versions: &[[Cid; 2]], bodies: bool) -> HashMap<Cid, Vec<u8>> {
        self.inner.records(versions, bodies)
    }
    fn ipns(&self, pin: &PinId) -> Result<Option<Vec<u8>>> {
        self.inner.ipns(pin)
    }
    fn describe(&self) -> String {
        self.inner.describe()
    }
    fn gone(&self, pin: &PinId) -> Option<HashSet<Cid>> {
        self.inner.gone(pin)
    }
    fn versions(&self, pin: &PinId, before: u64, limit: usize) -> Option<Vec<[Cid; 2]>> {
        self.inner.versions(pin, before, limit)
    }
    fn car(&self) -> CarSource {
        self.inner.car()
    }
}

/// Any IPFS trustless gateway: no kunai server involved.
pub struct GatewayBlocks {
    base: String,
    http: Client,
}

impl GatewayBlocks {
    pub fn new(base: &str) -> Self {
        GatewayBlocks { base: base.trim_end_matches('/').into(), http: client() }
    }
}

impl Blocks for GatewayBlocks {
    fn block(&self, cid: &Cid) -> Result<Option<Vec<u8>>> {
        match get(&self.http, &format!("{}/ipfs/{cid}?format=raw", self.base), Some("application/vnd.ipld.raw"), None)? {
            Got::Missing | Got::Gone => Ok(None),
            Got::Bytes(b) => {
                cids::check(cid, &b)?;
                Ok(Some(b))
            }
        }
    }
    fn ipns(&self, pin: &PinId) -> Result<Option<Vec<u8>>> {
        match get(&self.http, &format!("{}/ipns/{pin}?format=ipns-record", self.base), Some("application/vnd.ipfs.ipns-record"), None)? {
            Got::Missing | Got::Gone => Ok(None),
            Got::Bytes(b) => Ok(Some(b)),
        }
    }
    fn describe(&self) -> String {
        format!("the IPFS gateway {}", self.base)
    }
    fn car(&self) -> CarSource {
        CarSource::gateway(&self.base, self.http.clone())
    }
}

/// `kunai_core::fetch::Source` over [`Blocks`]: a missing block is an
/// error, and every IPNS record is checked against the head sequences
/// this machine has seen (rollback detection, as in the CLI).
pub struct Src<'a> {
    pub blocks: &'a dyn Blocks,
    pub fresh: Option<Fresh>,
}

impl Source for Src<'_> {
    fn ipns(&self, pin: &PinId) -> kunai_core::Result<Vec<u8>> {
        let rec = self
            .blocks
            .ipns(pin)
            .map_err(|e| kunai_core::Error::Invalid(format!("{e:#}")))?
            .ok_or_else(|| kunai_core::Error::Invalid(format!("{} has no pin {pin}", self.blocks.describe())))?;
        if let Some(f) = &self.fresh
            && let Ok(info) = kunai_core::verify::verify_ipns(pin, &rec, crate::now())
        {
            f.seen.check_or_accept(pin, info.sequence, f.accept).map_err(kunai_core::Error::Record)?;
        }
        Ok(rec)
    }
    fn block(&self, cid: &Cid) -> kunai_core::Result<Vec<u8>> {
        self.blocks
            .block(cid)
            .map_err(|e| kunai_core::Error::Invalid(format!("{e:#}")))?
            .ok_or_else(|| kunai_core::Error::Invalid(format!("block {cid} is missing on {}", self.blocks.describe())))
    }
}

/// Rollback memory for this run: the CLI's `seen.json`, accepting a
/// rolled-back head only with `KUNAI_ACCEPT_ROLLBACK=1`.
pub fn fresh() -> Fresh {
    Fresh::new(SeenSeqs::default_store(), std::env::var("KUNAI_ACCEPT_ROLLBACK").is_ok_and(|v| v == "1"))
}

// ------------------------------------------------------------------ keys

/// The seed, if one is set up (`KUNAI_SEED` or the key file), and the
/// index of `pin` under it when this seed owns the pin.
pub fn owner(pin: &PinId) -> Option<(Seed, u64)> {
    let seed = crate::load_seed(false).ok()?;
    let index = crate::index_of(&seed, pin).ok()?;
    Some((seed, index))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        let pin = kunai_core::keys::Seed::from_bytes([1; 32]).pin_key(0).pin_id();
        let u = parse_url(&format!("kunai://kunai.io/{pin}")).unwrap();
        assert_eq!((u.base.as_str(), u.name), ("https://kunai.io", Name::Pin(pin)));
        for b in ["https://kunai.io", "http://127.0.0.1:8080", "http://localhost", "http://10.0.0.7:80", "https://localhost:8443"] {
            assert_eq!(parse_url(address(b, &pin).trim_start_matches("kunai::")).unwrap().base, b);
        }
        let u = parse_url(&format!("kunai://127.0.0.1:8080/{pin}/")).unwrap();
        assert_eq!(u.base, "http://127.0.0.1:8080");
        let u = parse_url(&format!("http://example.test:81/p/{pin}")).unwrap();
        assert_eq!(u.base, "http://example.test:81");
        let token = Token::from_bytes([7; 32]);
        let t = token.text();
        for u in [format!("kunai://kunai.io/s/{t}"), format!("https://kunai.io/s/{t}/")] {
            let u = parse_url(&u).unwrap();
            assert_eq!((u.base.as_str(), &u.name), ("https://kunai.io", &Name::Share(token.clone())));
            assert!(!format!("{u:?}").contains(&t));
        }
        assert!(parse_url(&format!("kunai://kunai.io/{pin}/files/a")).is_err());
        assert!(parse_url("kunai://kunai.io/notapin").is_err());
        assert!(parse_url(&format!("ftp://kunai.io/{pin}")).is_err());
        // What names a token wrongly is refused without repeating it.
        for bad in [
            format!("kunai://kunai.io/s/{t}/v/1"),
            format!("kunai://kunai.io/{pin}#k={t}"),
            format!("kunai://kunai.io/s/{t}x"),
            format!("kunai://kunai.io/{t}"),
        ] {
            let e = format!("{:#}", parse_url(&bad).unwrap_err());
            assert!(!e.contains(&t), "{e}");
        }
    }
}
