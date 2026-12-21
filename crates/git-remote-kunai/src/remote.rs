//! The remote a `kunai://` URL names: the instance, the pin, the keys that
//! open it, and the place blocks are read from (the instance, or an IPFS
//! gateway). Every request carries only CIDs and pin IDs: no link key, seed
//! or content key is ever sent anywhere.

use anyhow::{Context, Result, anyhow, bail};
use kunai_cli::car::{CarSource, Spool};
use kunai_cli::pace::Patience;
use kunai_cli::{Fresh, SeenSeqs};
use kunai_core::cids::{self, Cid};
use kunai_core::fetch::Source;
use kunai_core::keys::Seed;
use kunai_core::pinid::PinId;
use kunai_core::records::HeadRecord;
use reqwest::blocking::Client;
use std::time::Duration;

/// A parsed remote URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Url {
    /// The instance, as an `http(s)://host[:port]` base.
    pub base: String,
    pub pin: PinId,
    /// A link key given in the URL fragment (`#k=<key>`).
    pub key: Option<[u8; 32]>,
}

fn loopback(host: &str) -> bool {
    let h = host.rsplit_once(':').map_or(host, |(h, p)| if p.chars().all(|c| c.is_ascii_digit()) { h } else { host });
    h == "localhost" || h.starts_with("127.") || h == "[::1]"
}

/// `kunai://<host>/<pin id>[#k=<key>]`, or, for an instance at an explicit
/// scheme, `kunai::https://<host>/<pin id>` (git passes the part after
/// `kunai::`). `kunai://` means HTTPS, except for loopback hosts, which
/// are spoken to in plain HTTP.
pub fn parse_url(url: &str) -> Result<Url> {
    let (rest, frag) = match url.split_once('#') {
        Some((r, f)) => (r, Some(f)),
        None => (url, None),
    };
    let (scheme, rest) = if let Some(r) = rest.strip_prefix("kunai://") {
        let host = r.split('/').next().unwrap_or_default();
        (if loopback(host) { "http" } else { "https" }, r)
    } else if let Some(r) = rest.strip_prefix("https://") {
        ("https", r)
    } else if let Some(r) = rest.strip_prefix("http://") {
        ("http", r)
    } else {
        bail!("{url}: a kunai remote is kunai://<instance host>/<pin id>");
    };
    let (host, path) = rest.split_once('/').ok_or_else(|| anyhow!("{url}: no pin ID after the instance host"))?;
    if host.is_empty() || host.contains(['?', '@']) {
        bail!("{url}: bad instance host");
    }
    let id = path.trim_end_matches('/');
    let id = id.strip_prefix("p/").unwrap_or(id);
    if id.contains(['/', '?']) {
        bail!("{url}: a kunai remote names a whole pin: kunai://<instance host>/<pin id>");
    }
    let pin = PinId::parse(id).with_context(|| format!("{url}: {id:?} is not a pin ID"))?;
    let key = match frag {
        None | Some("") => None,
        Some(f) => {
            let k = f.strip_prefix("k=").ok_or_else(|| anyhow!("{url}: the fragment is #k=<link key>"))?;
            Some(kunai_core::util::key_from_b64url(k).context("the link key in the URL is not a 43-character key")?)
        }
    };
    Ok(Url { base: format!("{scheme}://{host}"), pin, key })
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
    /// This source as one of whole-version streams.
    fn car(&self) -> CarSource;
}

/// Blocks from streams, and one at a time from `rest` when no stream
/// brought them.
pub struct Streamed<'a> {
    pub spool: Spool,
    pub rest: &'a dyn Blocks,
}

impl Blocks for Streamed<'_> {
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

/// GET with a few retries for connection errors and 5xx answers, waiting
/// out 429 answers (`KUNAI_WAIT`); never a retry for another 4xx.
fn get(http: &Client, url: &str, accept: Option<&str>) -> Result<Got> {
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
    match r.status().as_u16() {
        200 => Ok(Got::Bytes(r.bytes().with_context(|| format!("GET {url}"))?.to_vec())),
        404 => Ok(Got::Missing),
        410 => Ok(Got::Gone),
        451 => bail!("GET {url}: unavailable for legal reasons: the operator of this instance denied it"),
        _ => bail!("GET {url}: {}", r.status()),
    }
}

/// A kunai instance's block and IPNS endpoints.
pub struct InstanceBlocks {
    base: String,
    http: Client,
}

impl InstanceBlocks {
    pub fn new(base: &str) -> Self {
        InstanceBlocks { base: base.trim_end_matches('/').into(), http: client() }
    }
}

impl Blocks for InstanceBlocks {
    fn block(&self, cid: &Cid) -> Result<Option<Vec<u8>>> {
        match get(&self.http, &format!("{}/api/v1/blocks/{cid}", self.base), None)? {
            Got::Missing | Got::Gone => Ok(None),
            Got::Bytes(b) => {
                cids::check(cid, &b)?;
                Ok(Some(b))
            }
        }
    }
    fn ipns(&self, pin: &PinId) -> Result<Option<Vec<u8>>> {
        match get(&self.http, &format!("{}/api/v1/ipns/{pin}", self.base), None)? {
            Got::Bytes(b) => Ok(Some(b)),
            Got::Missing => Ok(None),
            Got::Gone => bail!("the pin {pin} was removed by its author"),
        }
    }
    fn describe(&self) -> String {
        self.base.clone()
    }
    fn car(&self) -> CarSource {
        CarSource::instance(&self.base, self.http.clone())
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
        match get(&self.http, &format!("{}/ipfs/{cid}?format=raw", self.base), Some("application/vnd.ipld.raw"))? {
            Got::Missing | Got::Gone => Ok(None),
            Got::Bytes(b) => {
                cids::check(cid, &b)?;
                Ok(Some(b))
            }
        }
    }
    fn ipns(&self, pin: &PinId) -> Result<Option<Vec<u8>>> {
        match get(&self.http, &format!("{}/ipns/{pin}?format=ipns-record", self.base), Some("application/vnd.ipfs.ipns-record"))? {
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
        if let Some(f) = &self.fresh {
            if let Ok(info) = kunai_core::verify::verify_ipns(pin, &rec, kunai_cli::now()) {
                f.seen.check_or_accept(pin, info.sequence, f.accept).map_err(kunai_core::Error::Record)?;
            }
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

/// What opens a private pin: the owner's seed, or a reader's link key.
#[derive(Clone)]
pub enum Keys {
    Public,
    Owner { seed: Seed, index: u64 },
    Reader { link: [u8; 32], head: HeadRecord },
}

impl Keys {
    pub fn content_key(&self, epoch: u64) -> kunai_core::Result<[u8; 32]> {
        match self {
            Keys::Public => Err(kunai_core::Error::Decrypt("this pin is public")),
            Keys::Owner { seed, index } => Ok(seed.content_key(*index, epoch)),
            Keys::Reader { link, head } => kunai_core::verify::unwrap_content_key(head, link, epoch).map_err(|e| match e {
                kunai_core::Error::Decrypt(_) => kunai_core::Error::Decrypt(
                    "the link key does not open this pin: the owner replaced its share link (a revocation), or the key is wrong. \
                     Ask the owner for the current link",
                ),
                e => e,
            }),
        }
    }
}

/// The seed, if one is set up (`KUNAI_SEED` or the key file), and the
/// index of `pin` under it when this seed owns the pin.
pub fn owner(pin: &PinId) -> Option<(Seed, u64)> {
    let seed = kunai_cli::load_seed(false).ok()?;
    let index = kunai_cli::index_of(&seed, pin).ok()?;
    Some((seed, index))
}

/// A link key from `KUNAI_LINK_KEY`, else from the URL fragment.
pub fn link_key(url: &Url) -> Result<Option<[u8; 32]>> {
    match std::env::var("KUNAI_LINK_KEY") {
        Ok(k) if !k.trim().is_empty() => {
            Ok(Some(kunai_core::util::key_from_b64url(k.trim()).context("KUNAI_LINK_KEY is not a 43-character link key")?))
        }
        _ => Ok(url.key),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        let pin = kunai_core::keys::Seed::from_bytes([1; 32]).pin_key(0).pin_id();
        let u = parse_url(&format!("kunai://kunai.io/{pin}")).unwrap();
        assert_eq!((u.base.as_str(), u.pin, u.key), ("https://kunai.io", pin, None));
        let u = parse_url(&format!("kunai://127.0.0.1:8080/{pin}/")).unwrap();
        assert_eq!(u.base, "http://127.0.0.1:8080");
        let u = parse_url(&format!("http://example.test:81/p/{pin}")).unwrap();
        assert_eq!(u.base, "http://example.test:81");
        let k = kunai_core::util::b64url(&[7; 32]);
        let u = parse_url(&format!("kunai://kunai.io/{pin}#k={k}")).unwrap();
        assert_eq!(u.key, Some([7; 32]));
        assert!(parse_url(&format!("kunai://kunai.io/{pin}/files/a")).is_err());
        assert!(parse_url("kunai://kunai.io/notapin").is_err());
        assert!(parse_url(&format!("ftp://kunai.io/{pin}")).is_err());
    }
}
