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
/// 1, `None` when the previous record cannot be fetched or was sealed under
/// a root key this access does not have (then the commit cannot be checked;
/// everything else still is).
pub fn parent_commit<S: Source + ?Sized>(src: &S, pin: &PinId, version: &VersionRecord, access: &Access) -> Result<Option<Option<crate::git::Oid>>> {
    let Some(prev_cid) = version.prev else { return Ok(Some(None)) };
    let Ok(bytes) = src.block(&prev_cid) else { return Ok(None) };
    let prev = verify::verify_version(pin, &prev_cid, &bytes)?;
    verify::verify_link(version, &prev_cid, &prev)?;
    let Ok(root) = access.root_key(&prev) else { return Ok(None) };
    Ok(Some(Some(verify::open_meta(&prev, &root)?.git.id20()?)))
}

/// Which version of a pin to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    Latest,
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
        Which::Version(c) if c != state.version => {
            let bytes = src.block(&c)?;
            (c, verify::verify_version(pin, &c, &bytes)?)
        }
        Which::Number(n) => {
            if n == 0 || n > state.latest_n {
                return Err(Error::Invalid(format!("version {n} does not exist")));
            }
            walk(src, pin, (state.version, latest), Some(n))?.pop().unwrap()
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
    if let Some(parent) = parent_commit(src, pin, &version, access)? {
        verify::check_single_file_git(&version, &opened.meta, &opened.text, parent.as_ref())?;
    }
    Ok(Read {
        pin: *pin,
        n: version.n,
        latest_n: a.state.latest_n,
        version_cid: a.cid,
        version,
        head: a.head,
        text: opened.text,
        meta: opened.meta,
    })
}
