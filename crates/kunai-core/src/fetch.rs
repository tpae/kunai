//! Verified reads from any source of blocks and IPNS records: a kunai
//! instance, a public IPFS gateway or a local Kubo node. The caller supplies
//! the transport; every byte is checked here before it is trusted.

use crate::cids::Cid;
use crate::links::Target;
use crate::pinid::PinId;
use crate::records::{HeadRecord, Meta, VersionRecord};
use crate::verify::{self, PinState};
use crate::{Error, Result};

pub trait Source {
    /// The signed IPNS record for a pin, protobuf bytes.
    fn ipns(&self, pin: &PinId) -> Result<Vec<u8>>;
    /// A block by CID. Its hash is checked by the caller of this trait.
    fn block(&self, cid: &Cid) -> Result<Vec<u8>>;
}

/// The verified latest state of a pin.
pub fn latest<S: Source + ?Sized>(src: &S, pin: &PinId, now: u64) -> Result<(PinState, HeadRecord, VersionRecord)> {
    let ipns = src.ipns(pin)?;
    let info = verify::verify_ipns(pin, &ipns, now)?;
    let head_bytes = src.block(&info.head)?;
    let head = verify::verify_head(pin, &info.head, &head_bytes)?;
    let vbytes = src.block(&head.head)?;
    verify::verify_state(pin, &ipns, &head_bytes, &vbytes, now)
}

/// Walk `prev` from `start`, verifying every record and every link.
/// Returns newest first. Stops early once version `stop_at` is reached.
pub fn walk<S: Source + ?Sized>(
    src: &S,
    pin: &PinId,
    start: (Cid, VersionRecord),
    stop_at: Option<u64>,
) -> Result<Vec<(Cid, VersionRecord)>> {
    let mut out = vec![start];
    loop {
        let (_, cur) = out.last().unwrap();
        if stop_at.is_some_and(|n| cur.n <= n) {
            break;
        }
        let Some(prev_cid) = cur.prev else { break };
        let bytes = src.block(&prev_cid)?;
        let prev = verify::verify_version(pin, &prev_cid, &bytes)?;
        verify::verify_link(cur, &prev_cid, &prev)?;
        out.push((prev_cid, prev));
    }
    Ok(out)
}

/// The commit ID of the version before `version`: `Some(None)` for version
/// 1, `None` when the previous record cannot be fetched (then the commit
/// cannot be checked; everything else still is).
pub fn parent_commit<S: Source + ?Sized>(
    src: &S,
    pin: &PinId,
    version: &VersionRecord,
    head: &HeadRecord,
    key: Option<&[u8; 32]>,
) -> Result<Option<Option<crate::git::Oid>>> {
    let Some(prev_cid) = version.prev else { return Ok(Some(None)) };
    let Ok(bytes) = src.block(&prev_cid) else { return Ok(None) };
    let prev = verify::verify_version(pin, &prev_cid, &bytes)?;
    verify::verify_link(version, &prev_cid, &prev)?;
    let meta = verify::version_meta(&prev, &|e| match key {
        Some(k) => verify::unwrap_content_key(head, k, e),
        None => Err(Error::Decrypt("this pin is private and the link has no key")),
    })?;
    Ok(Some(Some(meta.git.id20()?)))
}

/// One verified, decrypted version.
#[derive(Debug, Clone)]
pub struct Read {
    pub pin: PinId,
    pub n: u64,
    pub latest_n: u64,
    pub version_cid: Cid,
    pub version: VersionRecord,
    pub head: HeadRecord,
    pub text: Vec<u8>,
    pub meta: Meta,
}

/// Resolve a link target to one verified version and its plaintext.
/// Aliases are instance-local and must be resolved by the caller first.
pub fn read<S: Source + ?Sized>(src: &S, target: &Target, key: Option<&[u8; 32]>, now: u64) -> Result<Read> {
    let pin = match target {
        Target::Latest(p) | Target::Number(p, _) => *p,
        Target::Version(c) => {
            let bytes = src.block(c)?;
            verify::verify_version_any(c, &bytes)?.0
        }
        Target::Alias(_) => return Err(Error::Link("aliases resolve only on their instance".into())),
    };
    let (state, head, latest) = latest(src, &pin, now)?;
    let (version_cid, version) = match target {
        Target::Version(c) => {
            let bytes = src.block(c)?;
            (*c, verify::verify_version(&pin, c, &bytes)?)
        }
        Target::Number(_, n) => {
            if *n == 0 || *n > state.latest_n {
                return Err(Error::Invalid(format!("version {n} does not exist")));
            }
            walk(src, &pin, (state.version, latest), Some(*n))?.pop().unwrap()
        }
        _ => (state.version, latest),
    };
    if version.is_tree() {
        return Err(Error::Invalid(format!("version {} is a repository, not a single file", version.n)));
    }
    let content = src.block(&version.content_cid()?)?;
    let opened = if version.is_private() {
        let k = key.ok_or(Error::Decrypt("this pin is private and the link has no key"))?;
        verify::open_version(&head, k, &version, &content)?
    } else {
        verify::open_public(&version, &content)?
    };
    if let Some(parent) = parent_commit(src, &pin, &version, &head, key)? {
        verify::check_single_file_git(&version, &opened.meta, &opened.text, parent.as_ref())?;
    }
    Ok(Read {
        pin,
        n: version.n,
        latest_n: state.latest_n,
        version_cid,
        version,
        head,
        text: opened.text,
        meta: opened.meta,
    })
}
