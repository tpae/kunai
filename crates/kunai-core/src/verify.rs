//! Verification. Given a pin ID, a client checks everything itself:
//! 1. The IPNS record is signed by the key in the pin ID.
//! 2. It points to a head record, and through it a version record, both
//!    signed by the same key.
//! 3. The record's `content` CID matches the hash of the bytes received.
//! 4. Following `prev` walks the full history, each step signed.

use crate::cids::{Cid, check};
use crate::crypto::{ad_meta, ad_own, open_as, open_padded_as};
use crate::ipns::{IpnsInfo, IpnsRecord};
use crate::keys::NodeKey;
use crate::pinid::PinId;
use crate::records::{HeadNames, HeadRecord, Meta, Note, Signed, VersionRecord, from_sealed};
use crate::{Error, MAX_BLOCK, Result};

/// What a client needs to know about a pin before writing to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinState {
    pub pin: PinId,
    pub seq: u64,
    pub head_record: Cid,
    pub version: Cid,
    pub latest_n: u64,
    /// The latest version record: that of the default branch.
    pub record: VersionRecord,
    /// The schema of the head record.
    pub schema: u64,
    /// What the head record says of names; none before schema 3.
    pub names: Option<HeadNames>,
}

impl PinState {
    /// The highest number given to a version of the pin.
    pub fn last_n(&self) -> u64 {
        self.names.as_ref().map_or(self.latest_n, |n| n.last)
    }
    /// The epoch of the root key that new versions are sealed under.
    pub fn epoch(&self) -> u64 {
        self.names.as_ref().map_or(self.record.enc.epoch, |n| n.epoch)
    }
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

/// `parent` must be the record `child` names as a parent, made before it.
pub fn verify_link(child: &VersionRecord, parent_cid: &Cid, parent: &VersionRecord) -> Result<()> {
    if !child.all_parents().any(|p| p == parent_cid) {
        return Err(Error::Record("prev does not name this record".into()));
    }
    // In schema 2 versions are a line. After it a parent has any lower number.
    let order = if child.schema < crate::records::GRAPH { parent.n.checked_add(1) == Some(child.n) } else { parent.n < child.n };
    if parent.pin != child.pin || !order {
        return Err(Error::Record("broken version chain".into()));
    }
    Ok(())
}

/// Verify IPNS → head → latest version and return the pin's state.
pub fn verify_state(pin: &PinId, ipns: &[u8], head_bytes: &[u8], version_bytes: &[u8], now: u64) -> Result<(PinState, HeadRecord, VersionRecord)> {
    let info = verify_ipns(pin, ipns, now)?;
    let head = verify_head(pin, &info.head, head_bytes)?;
    if head.seq != info.sequence {
        return Err(Error::Record("ipns sequence does not match head seq".into()));
    }
    let version = verify_version(pin, &head.head, version_bytes)?;
    let state = PinState {
        pin: *pin,
        seq: head.seq,
        head_record: info.head,
        version: head.head,
        latest_n: version.n,
        record: version.clone(),
        schema: head.schema,
        names: head.names.clone(),
    };
    Ok((state, head, version))
}

/// A version's text and metadata, opened with the pin's root key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    pub text: Vec<u8>,
    pub meta: Meta,
}

/// Open a single-file version.
pub fn open_version(version: &VersionRecord, root: &NodeKey, content: &[u8]) -> Result<Opened> {
    verify_content(version, content)?;
    Ok(Opened { text: crate::tree::open_text(root, content)?, meta: open_meta(version, root)? })
}

/// Open a version's metadata with the pin's root key and check its shape.
pub fn open_meta(version: &VersionRecord, root: &NodeKey) -> Result<Meta> {
    if version.pin != root.pin {
        return Err(Error::Decrypt("the key is another pin's"));
    }
    let bytes = open_as(version.schema, &root.meta_key(), &ad_meta(&root.pin, version.n), &version.enc.meta, "metadata")?;
    let meta: Meta = from_sealed(version.schema, &bytes)?;
    meta.check_shape(version.is_tree())?;
    if meta.git.parents.as_ref().is_some_and(|p| p.len() != version.all_parents().count()) {
        return Err(Error::Record("git.parents has one commit for each parent".into()));
    }
    Ok(meta)
}

/// Open the note a version carries for its owner.
pub fn open_note(version: &VersionRecord, owner_key: &[u8; 32]) -> Result<Note> {
    let bytes = open_padded_as(version.schema, owner_key, &ad_own(version.pin_id()?.public(), version.n), &version.enc.own, "owner's note")?;
    from_sealed(version.schema, &bytes)
}

/// Check a single-file version's `git.id`: the commit of a tree holding one
/// file, `pin.<ext>`, with the text, whose parents are the commits
/// of the versions before it (`parents`).
pub fn check_single_file_git(version: &VersionRecord, meta: &Meta, text: &[u8], parents: &[crate::git::Oid]) -> Result<()> {
    let tree = crate::git::single_file_tree(meta, text);
    crate::git::check_commit(meta, &version.pin_id()?.to_string(), version.created, &tree, parents)
}

/// Check a repository version's `git.id` against its root tree's git ID.
pub fn check_tree_git(version: &VersionRecord, meta: &Meta, root: &crate::git::Oid, parents: &[crate::git::Oid]) -> Result<()> {
    crate::git::check_commit(meta, &version.pin_id()?.to_string(), version.created, root, parents)
}

/// Text rules: valid UTF-8 and no NUL bytes. Binary content is rejected.
pub fn check_text(bytes: &[u8]) -> Result<()> {
    if bytes.contains(&0) || std::str::from_utf8(bytes).is_err() {
        return Err(Error::Invalid("only UTF-8 text without NUL bytes is accepted".into()));
    }
    Ok(())
}
