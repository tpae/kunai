//! Verified reads from any source of blocks and IPNS records: a kunai
//! instance, a public IPFS gateway or a local Kubo node. The caller supplies
//! the transport; every byte is checked here before it is trusted.

use crate::access::Access;
use crate::cids::Cid;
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

/// The verified latest state of a pin. A publish deletes the head record of
/// before, so a head that is not there is asked for again under the name the
/// newest IPNS record gives, if that is another one.
pub fn latest<S: Source + ?Sized>(src: &S, pin: &PinId, now: u64) -> Result<(PinState, HeadRecord, VersionRecord)> {
    let mut ipns = src.ipns(pin)?;
    let mut info = verify::verify_ipns(pin, &ipns, now)?;
    let mut tries = 0;
    let head_bytes = loop {
        match src.block(&info.head) {
            Ok(b) => break b,
            Err(e) => {
                let newer = src.ipns(pin)?;
                let next = verify::verify_ipns(pin, &newer, now)?;
                if next.head == info.head || tries == 3 {
                    return Err(e);
                }
                (ipns, info) = (newer, next);
                tries += 1;
            }
        }
    };
    let head = verify::verify_head(pin, &info.head, &head_bytes)?;
    let vbytes = src.block(&head.head)?;
    verify::verify_state(pin, &ipns, &head_bytes, &vbytes, now)
}

/// Every version that `start` follows from, over all parents, newest number
/// first, each record and each link verified. Stops below number `stop_at`.
/// For a pin with one branch this is its line of versions.
pub fn walk<S: Source + ?Sized>(src: &S, pin: &PinId, start: (Cid, VersionRecord), stop_at: Option<u64>) -> Result<Vec<(Cid, VersionRecord)>> {
    walk_all(src, pin, vec![start], stop_at)
}

/// The same from several versions at once.
fn walk_all<S: Source + ?Sized>(src: &S, pin: &PinId, from: Vec<(Cid, VersionRecord)>, stop_at: Option<u64>) -> Result<Vec<(Cid, VersionRecord)>> {
    let mut out: Vec<(Cid, VersionRecord)> = vec![];
    let mut seen: std::collections::HashSet<Cid> = from.iter().map(|v| v.0).collect();
    let mut open = std::collections::BTreeMap::new();
    for v in from {
        if open.insert(v.1.n, v).is_some() {
            return Err(Error::Record("two versions have one number".into()));
        }
    }
    while let Some((_, (cid, cur))) = open.pop_last() {
        for p in cur.all_parents() {
            // A parent's number is lower than its child's, so nothing below
            // `stop_at` leads back above it.
            if stop_at.is_some_and(|n| cur.n <= n) || !seen.insert(*p) {
                continue;
            }
            let v = verify::verify_version(pin, p, &src.block(p)?)?;
            verify::verify_link(&cur, p, &v)?;
            if stop_at.is_some_and(|n| v.n < n) {
                continue;
            }
            if open.insert(v.n, (*p, v)).is_some() {
                return Err(Error::Record("two versions have one number".into()));
            }
        }
        out.push((cid, cur));
    }
    Ok(out)
}

/// The commit IDs of a version's parents, in order; `None` when a parent's
/// record cannot be fetched, or was sealed under a root key this access does
/// not have by a client older than `meta.git.parents` (then the commit cannot
/// be checked; everything else still is).
pub fn parent_commits<S: Source + ?Sized>(src: &S, pin: &PinId, version: &VersionRecord, access: &Access) -> Result<Option<Vec<crate::git::Oid>>> {
    if let Some(ids) = access.meta(version)?.map(|m| m.git.parent_ids()).transpose()?.flatten() {
        return Ok(Some(ids));
    }
    let mut out = vec![];
    for cid in version.all_parents() {
        let Ok(bytes) = src.block(cid) else { return Ok(None) };
        let p = verify::verify_version(pin, cid, &bytes)?;
        verify::verify_link(version, cid, &p)?;
        let Ok(root) = access.root_key(&p) else { return Ok(None) };
        out.push(verify::open_meta(&p, &root)?.git.id20()?);
    }
    Ok(Some(out))
}

/// Version `n` among those that `tip` follows from, itself included.
pub fn behind<S: Source + ?Sized>(src: &S, pin: &PinId, tip: (Cid, VersionRecord), n: u64) -> Result<(Cid, VersionRecord)> {
    numbered(src, pin, vec![tip], n)
}

fn numbered<S: Source + ?Sized>(src: &S, pin: &PinId, from: Vec<(Cid, VersionRecord)>, n: u64) -> Result<(Cid, VersionRecord)> {
    let from = from.into_iter().filter(|v| v.1.n >= n).collect();
    walk_all(src, pin, from, Some(n))?.pop().filter(|v| n > 0 && v.1.n == n).ok_or_else(|| Error::Invalid(format!("version {n} does not exist")))
}

/// Which version of a pin to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    /// What the default branch points at.
    Latest,
    /// What the name with this handle points at.
    Name(crate::names::Handle),
    /// The version with this number, on whatever branch.
    Number(u64),
    Version(Cid),
}

/// One verified version of a pin.
#[derive(Debug, Clone)]
pub struct At {
    pub state: PinState,
    pub head: HeadRecord,
    pub cid: Cid,
    pub version: VersionRecord,
}

/// Resolve one version of a pin, verified from the pin ID down.
pub fn at<S: Source + ?Sized>(src: &S, pin: &PinId, which: Which, now: u64) -> Result<At> {
    let (state, head, latest) = latest(src, pin, now)?;
    let (cid, version) = match which {
        Which::Latest if head.default_version().is_none() => return Err(Error::Invalid("this pin has no default branch".into())),
        Which::Name(h) => {
            // Only a share link asks by handle: it ends with the name.
            let gone = || Error::Invalid("this link does not work: it may have expired or been turned off".into());
            // A pin from before names has one, whose handle only its root key gives.
            let c = state.names.as_ref().and_then(|n| n.at(&h)).ok_or_else(gone)?;
            (c, verify::verify_version(pin, &c, &src.block(&c)?)?)
        }
        Which::Version(c) if c != state.version => {
            let bytes = src.block(&c)?;
            (c, verify::verify_version(pin, &c, &bytes)?)
        }
        Which::Number(n) => {
            // On the default branch or on any other: the head says every tip.
            let mut from = std::collections::BTreeMap::from([(state.version, latest)]);
            for c in state.names.iter().flat_map(|h| h.tips()) {
                if n <= state.last_n() && !from.contains_key(&c) {
                    from.insert(c, verify::verify_version(pin, &c, &src.block(&c)?)?);
                }
            }
            numbered(src, pin, from.into_iter().collect(), n)?
        }
        _ => (state.version, latest),
    };
    Ok(At { state, head, cid, version })
}

/// One verified, decrypted single-file version.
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

/// Read one verified version of a single-file pin and its plaintext.
pub fn read<S: Source + ?Sized>(src: &S, pin: &PinId, which: Which, access: &Access, now: u64) -> Result<Read> {
    let a = at(src, pin, which, now)?;
    let version = a.version;
    if version.is_tree() {
        return Err(Error::Invalid(format!("version {} is a repository, not a single file", version.n)));
    }
    let root = access.root_key(&version)?;
    let content = src.block(&version.content_cid()?)?;
    let opened = verify::open_version(&version, &root, &content)?;
    if let Some(parents) = parent_commits(src, pin, &version, access)? {
        verify::check_single_file_git(&version, &opened.meta, &opened.text, &parents)?;
    }
    Ok(Read { pin: *pin, n: version.n, latest_n: a.state.latest_n, version_cid: a.cid, version, head: a.head, text: opened.text, meta: opened.meta })
}
