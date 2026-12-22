//! Verification. Given a pin ID, a client checks everything itself:
//! 1. The IPNS record is signed by the key in the pin ID.
//! 2. It points to a head record, and through it a version record, both
//!    signed by the same key.
//! 3. The record's `content` CID matches the hash of the bytes received.
//! 4. Following `prev` walks the full history, each step signed.

use crate::cids::{Cid, check};
use crate::crypto::{ad_content, ad_meta, ad_wrap, open};
use crate::ipns::{IpnsInfo, IpnsRecord};
use crate::pinid::PinId;
use crate::records::{HeadRecord, Meta, Signed, VersionRecord, from_cbor_strict};
use crate::{Error, MAX_BLOCK, Result};

/// What a client needs to know about a pin before writing to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinState {
    pub pin: PinId,
    pub seq: u64,
    pub head_record: Cid,
    pub version: Cid,
    pub latest_n: u64,
    pub private: bool,
    pub generation: Option<u64>,
    /// The latest version record.
    pub record: VersionRecord,
}

pub fn verify_ipns(pin: &PinId, bytes: &[u8], now: u64) -> Result<IpnsInfo> {
    IpnsRecord::decode(bytes)?.verify(pin, now)
}

fn same_pin(pin: &PinId, got: PinId, what: &str) -> Result<()> {
    if &got != pin {
        return Err(Error::Record(format!("{what} belongs to another pin")));
    }
    Ok(())
}

pub fn verify_head(pin: &PinId, cid: &Cid, bytes: &[u8]) -> Result<HeadRecord> {
    let h = HeadRecord::decode_verified(cid, bytes)?;
    same_pin(pin, h.pin_id()?, "head record")?;
    h.check_shape()?;
    Ok(h)
}

pub fn verify_version(pin: &PinId, cid: &Cid, bytes: &[u8]) -> Result<VersionRecord> {
    let v = VersionRecord::decode_verified(cid, bytes)?;
    same_pin(pin, v.pin_id()?, "version record")?;
    v.check_shape()?;
    Ok(v)
}

/// Verify a version record without knowing its pin in advance (permanent
/// links name only the version CID). Returns the pin it is signed by.
pub fn verify_version_any(cid: &Cid, bytes: &[u8]) -> Result<(PinId, VersionRecord)> {
    let v = VersionRecord::decode_verified(cid, bytes)?;
    v.check_shape()?;
    Ok((v.pin_id()?, v))
}

pub fn verify_content(version: &VersionRecord, bytes: &[u8]) -> Result<()> {
    if bytes.len() > MAX_BLOCK {
        return Err(Error::TooLarge("content block".into()));
    }
    check(&version.content_cid()?, bytes)
}

/// `parent` must be the record `child.prev` names, one step back.
pub fn verify_link(child: &VersionRecord, parent_cid: &Cid, parent: &VersionRecord) -> Result<()> {
    if child.prev.as_ref() != Some(parent_cid) {
        return Err(Error::Record("prev does not name this record".into()));
    }
    if parent.pin != child.pin || parent.n + 1 != child.n || parent.is_private() != child.is_private() {
        return Err(Error::Record("broken version chain".into()));
    }
    Ok(())
}

/// Verify IPNS → head → latest version and return the pin's state.
pub fn verify_state(
    pin: &PinId,
    ipns: &[u8],
    head_bytes: &[u8],
    version_bytes: &[u8],
    now: u64,
) -> Result<(PinState, HeadRecord, VersionRecord)> {
    let info = verify_ipns(pin, ipns, now)?;
    let head = verify_head(pin, &info.head, head_bytes)?;
    if head.seq != info.sequence {
        return Err(Error::Record("ipns sequence does not match head seq".into()));
    }
    let version = verify_version(pin, &head.head, version_bytes)?;
    if version.is_private() != head.is_private() {
        return Err(Error::Record("head and version disagree on privacy".into()));
    }
    if let (Some(e), Some(g)) = (&version.enc, head.generation) {
        if e.epoch > g {
            return Err(Error::Record("version epoch is ahead of the head".into()));
        }
    }
    let state = PinState {
        pin: *pin,
        seq: head.seq,
        head_record: info.head,
        version: head.head,
        latest_n: version.n,
        private: head.is_private(),
        generation: head.generation,
        record: version.clone(),
    };
    Ok((state, head, version))
}

/// Unwrap one epoch's content key from a head record with a link key.
pub fn unwrap_content_key(head: &HeadRecord, link_key: &[u8; 32], epoch: u64) -> Result<[u8; 32]> {
    let g = head.generation.ok_or(Error::Decrypt("pin is public"))?;
    let w = head
        .keys
        .as_ref()
        .and_then(|k| k.iter().find(|k| k.epoch == epoch))
        .ok_or(Error::Decrypt("no wrapped key for this epoch"))?;
    let pin: [u8; 32] = head.pin.as_slice().try_into().map_err(|_| Error::Decrypt("pin"))?;
    let k = open(link_key, &ad_wrap(&pin, epoch, g), &w.key, "link key does not unwrap this pin's keys")?;
    k.try_into().map_err(|_| Error::Decrypt("wrapped key has wrong length"))
}

/// Plaintext of one version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    pub text: Vec<u8>,
    pub meta: Meta,
}

/// Decrypt a private version with its epoch's content key.
pub fn open_with_content_key(version: &VersionRecord, content_key: &[u8; 32], content: &[u8]) -> Result<Opened> {
    verify_content(version, content)?;
    let enc = version.enc.as_ref().ok_or(Error::Decrypt("version is public"))?;
    let pin: [u8; 32] = version.pin.as_slice().try_into().map_err(|_| Error::Decrypt("pin"))?;
    let text = open(content_key, &ad_content(&pin, version.n), content, "content")?;
    let _ = enc;
    let meta = open_meta(version, content_key)?;
    Ok(Opened { text, meta })
}

/// Open a private version's metadata with its epoch's content key and check
/// its shape.
pub fn open_meta(version: &VersionRecord, content_key: &[u8; 32]) -> Result<Meta> {
    let enc = version.enc.as_ref().ok_or(Error::Decrypt("version is public"))?;
    let pin: [u8; 32] = version.pin.as_slice().try_into().map_err(|_| Error::Decrypt("pin"))?;
    let meta_bytes = open(content_key, &ad_meta(&pin, version.n), &enc.meta, "metadata")?;
    let meta: Meta = from_cbor_strict(&meta_bytes)?;
    meta.check_shape(version.is_tree())?;
    Ok(meta)
}

/// A version's metadata: in the clear, or opened with the key of its epoch.
pub fn version_meta(version: &VersionRecord, key_for: &dyn Fn(u64) -> Result<[u8; 32]>) -> Result<Meta> {
    match (&version.meta, &version.enc) {
        (Some(m), _) => Ok(m.clone()),
        (None, Some(e)) => open_meta(version, &key_for(e.epoch)?),
        _ => Err(Error::Record("version has neither meta nor enc".into())),
    }
}

/// Check a single-file version's `git.id`: the commit of a tree holding one
/// file, `pin.<ext>`, with the text, whose parent is the previous version's
/// commit (`parent`, null for version 1).
pub fn check_single_file_git(version: &VersionRecord, meta: &Meta, text: &[u8], parent: Option<&crate::git::Oid>) -> Result<()> {
    let tree = crate::git::single_file_tree(meta, text);
    crate::git::check_commit(meta, &version.pin_id()?.to_string(), version.created, &tree, parent)
}

/// Check a repository version's `git.id` against its root tree's git ID.
pub fn check_tree_git(version: &VersionRecord, meta: &Meta, root: &crate::git::Oid, parent: Option<&crate::git::Oid>) -> Result<()> {
    crate::git::check_commit(meta, &version.pin_id()?.to_string(), version.created, root, parent)
}

/// Decrypt a private version: unwrap its epoch's key, then open content and metadata.
pub fn open_version(head: &HeadRecord, link_key: &[u8; 32], version: &VersionRecord, content: &[u8]) -> Result<Opened> {
    if head.pin != version.pin {
        return Err(Error::Record("head and version belong to different pins".into()));
    }
    let epoch = version.enc.as_ref().ok_or(Error::Decrypt("version is public"))?.epoch;
    let ck = unwrap_content_key(head, link_key, epoch)?;
    open_with_content_key(version, &ck, content)
}

/// A public version's text and metadata, after checking the content hash.
pub fn open_public(version: &VersionRecord, content: &[u8]) -> Result<Opened> {
    verify_content(version, content)?;
    let meta = version.meta.clone().ok_or(Error::Record("version is private".into()))?;
    Ok(Opened { text: content.to_vec(), meta })
}

/// Text rules: valid UTF-8 and no NUL bytes. Binary content is rejected.
pub fn check_text(bytes: &[u8]) -> Result<()> {
    if bytes.contains(&0) || std::str::from_utf8(bytes).is_err() {
        return Err(Error::Invalid("only UTF-8 text without NUL bytes is accepted".into()));
    }
    Ok(())
}
