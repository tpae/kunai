//! Client-side builders for publish and unpin. Everything here runs
//! on the author's device: the seed and pin keys never leave it.

use crate::cids::Cid;
use crate::crypto::{ALG, ad_meta, ad_own, seal, seal_padded};
use crate::git::{self, Oid};
use crate::ipns::{DEFAULT_TTL_NS, DEFAULT_VALIDITY_SECS, IpnsRecord};
use crate::keys::{NodeKey, Seed};
use crate::pinid::PinId;
use crate::records::{Command, Enc, Finding, HeadRecord, MAX_FINDINGS, Meta, Note, Rekeyed, Signed, VersionRecord, to_cbor};
use crate::tree::{Child, Kind};
use crate::verify::{PinState, check_text};
use crate::wire::{BatchBody, BatchVersion, CommandBody, PublishBody};
use crate::{Error, MAX_RECORD, MAX_TEXT, Result, SCHEMA};

pub struct Draft<'a> {
    pub text: &'a [u8],
    pub meta: Meta,
    /// What the secret scan found in `text`.
    pub findings: Vec<Finding>,
}

/// A publish ready to send. Its links are known before the upload.
#[derive(Debug, Clone)]
pub struct Prepared {
    pub body: PublishBody,
    pub pin: PinId,
    pub n: u64,
    pub version_cid: Cid,
    /// The content block, or for a repository the root tree block.
    pub content_cid: Cid,
    pub head_cid: Cid,
    pub seq: u64,
}

fn ipns_for(seed: &Seed, index: u64, head: &Cid, seq: u64, now: u64) -> Vec<u8> {
    IpnsRecord::sign(&seed.pin_key(index), head, seq, now + DEFAULT_VALIDITY_SECS, DEFAULT_TTL_NS).encode()
}

/// The root key new blocks of a pin are sealed under: that of the epoch its
/// latest version has, 0 for a new pin.
pub fn root_key(seed: &Seed, index: u64, prev: Option<&PinState>) -> NodeKey {
    seed.root_key(index, prev.map_or(0, |p| p.record.enc.epoch))
}

/// The commit ID of the pin's latest version, the parent of the next one.
pub fn parent_commit(seed: &Seed, index: u64, prev: Option<&PinState>) -> Result<Option<Oid>> {
    let Some(p) = prev else { return Ok(None) };
    let meta = crate::verify::open_meta(&p.record, &seed.root_key(index, p.record.enc.epoch))?;
    Ok(Some(meta.git.id20()?))
}

pub(crate) fn check_prev(pin: &crate::pinid::PinId, prev: Option<&PinState>) -> Result<()> {
    match prev {
        Some(p) if &p.pin != pin => Err(Error::Invalid("state belongs to another pin".into())),
        _ => Ok(()),
    }
}

/// Everything the scans of this pin have found: what the version before
/// carried, then what is new in version `n`. Older findings stay, because a
/// link to the pin reaches older versions too.
fn note(seed: &Seed, index: u64, prev: Option<&PinState>, n: u64, new: &[Finding], rekeyed: Option<Vec<Rekeyed>>) -> Note {
    // A note that does not open (it is ours, so a damaged one) starts over.
    let old = prev.and_then(|p| crate::verify::open_note(&p.record, &seed.owner_key(index)).ok()).unwrap_or_default();
    let mut all = old.findings;
    for f in new {
        if !all.iter().any(|a| (&a.path, a.line, &a.kind) == (&f.path, f.line, &f.kind)) {
            all.push(Finding { n, ..f.clone() });
        }
    }
    // The newest are what the owner can still act on.
    let drop = all.len().saturating_sub(MAX_FINDINGS);
    Note { findings: all.split_off(drop), rekeyed: rekeyed.unwrap_or(old.rekeyed) }
}

/// `rekeyed` replaces what the note before remembers of re-keyed paths.
#[allow(clippy::too_many_arguments)]
pub(crate) fn enc(
    seed: &Seed,
    index: u64,
    prev: Option<&PinState>,
    n: u64,
    root: &NodeKey,
    meta: &Meta,
    findings: &[Finding],
    rekeyed: Option<Vec<Rekeyed>>,
) -> Enc {
    Enc {
        alg: ALG.into(),
        epoch: root.epoch,
        meta: seal(&root.meta_key(), &ad_meta(&root.pin, n), &to_cbor(meta)),
        own: seal_padded(&seed.owner_key(index), &ad_own(&root.pin, n), &to_cbor(&note(seed, index, prev, n, findings, rekeyed))),
    }
}

/// Which findings a share link reaches: those under `path`, for a link to
/// one version none first found after it.
pub fn reached<'a>(findings: &'a [Finding], path: &str, version: Option<u64>) -> Vec<&'a Finding> {
    let under = |p: &str| path.is_empty() || p.strip_prefix(path).is_some_and(|r| r.is_empty() || r.starts_with('/'));
    findings.iter().filter(|f| under(&f.path) && version.is_none_or(|n| f.n <= n)).collect()
}

/// [`Finding`]s of one file, from the scanner's.
pub fn findings(path: &str, found: &[crate::scan::Finding]) -> Vec<Finding> {
    found.iter().map(|f| Finding { n: 0, path: path.into(), line: f.line as u64, kind: f.kind.into() }).collect()
}

/// Build the four parts of a publish: content block, version record, head
/// record and IPNS record. `prev` is the verified current state of the pin,
/// or `None` for a new pin.
pub fn prepare_publish(seed: &Seed, index: u64, prev: Option<&PinState>, draft: &Draft, now: u64) -> Result<Prepared> {
    let pin = seed.pin_key(index).pin_id();
    check_text(draft.text)?;
    if draft.text.len() > MAX_TEXT {
        return Err(Error::TooLarge(format!("text is over {MAX_TEXT} bytes")));
    }
    check_prev(&pin, prev)?;
    if git::is_tree_meta(&draft.meta) {
        return Err(Error::Invalid("a single-file version cannot have the repository media type".into()));
    }
    let n = prev.map_or(1, |p| p.latest_n + 1);
    let mut meta = draft.meta.clone();
    let parent = parent_commit(seed, index, prev)?;
    let tree = git::single_file_tree(&meta, draft.text);
    git::stamp(&mut meta, &pin.to_string(), now, &tree, parent.as_ref());
    meta.check_shape(false)?;
    let root = root_key(seed, index, prev);
    let (cid, content) = crate::tree::seal_text(&root, draft.text);
    let enc = enc(seed, index, prev, n, &root, &meta, &draft.findings, None);
    finish(seed, index, prev, n, Some(content), cid, None, enc, now)
}

/// Publish a repository version whose blocks were built with
/// [`crate::tree`] (and uploaded separately): `root` is the root
/// directory's entry and CID, sealed under [`root_key`].
pub fn prepare_publish_tree(
    seed: &Seed,
    index: u64,
    prev: Option<&PinState>,
    root: &Child,
    title: Option<String>,
    findings: &[Finding],
    now: u64,
) -> Result<Prepared> {
    prepare_publish_commit(seed, index, prev, root, title, findings, None, now)
}

/// [`prepare_publish_tree`] for a version that comes from a git commit:
/// `fields` are the commit's author, committer, extra headers and message,
/// stored as raw bytes in `meta.git`, so the version's commit ID is the
/// commit's. `None` synthesizes them, as for any other version.
#[allow(clippy::too_many_arguments)]
pub fn prepare_publish_commit(
    seed: &Seed,
    index: u64,
    prev: Option<&PinState>,
    root: &Child,
    title: Option<String>,
    findings: &[Finding],
    fields: Option<&git::Fields>,
    now: u64,
) -> Result<Prepared> {
    let pin = seed.pin_key(index).pin_id();
    check_prev(&pin, prev)?;
    let n = prev.map_or(1, |p| p.latest_n + 1);
    if root.entry.kind != Kind::Dir || root.key != root_key(seed, index, prev) {
        return Err(Error::Invalid("the root must be a directory sealed under the pin's current root key".into()));
    }
    let mut g = git::unstamped();
    if let Some(f) = fields {
        g.author = Some(f.author.clone());
        g.committer = Some(f.committer.clone());
        g.headers = Some(f.headers.clone());
        g.message = Some(f.message.clone());
    }
    let mut meta = Meta { title, mime: crate::records::TREE_MIME.into(), lang: None, git: g };
    let parent = parent_commit(seed, index, prev)?;
    git::stamp(&mut meta, &pin.to_string(), now, &root.entry.oid(), parent.as_ref());
    meta.check_shape(true)?;
    let enc = enc(seed, index, prev, n, &root.key, &meta, findings, None);
    finish(seed, index, prev, n, None, root.cid, Some(root.cid), enc, now)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn finish(
    seed: &Seed,
    index: u64,
    prev: Option<&PinState>,
    n: u64,
    content: Option<Vec<u8>>,
    content_cid: Cid,
    tree: Option<Cid>,
    enc: Enc,
    now: u64,
) -> Result<Prepared> {
    let key = seed.pin_key(index);
    let pin = key.pin_id();
    let pk = *pin.public();
    let seq = prev.map_or(1, |p| p.seq + 1);
    let version = VersionRecord {
        schema: SCHEMA,
        pin: pk.to_vec(),
        n,
        content: if tree.is_some() { None } else { Some(content_cid) },
        tree,
        origin: None,
        parents: None,
        prev: prev.map(|p| p.version),
        created: now,
        enc,
        author: None,
        sig: vec![],
    }
    .sign_with(&key);
    let (version_cid, version_bytes) = version.to_block();
    if version_bytes.len() > MAX_RECORD {
        return Err(Error::TooLarge(format!(
            "the version record would be {} bytes, over the {MAX_RECORD}-byte record cap (a commit's message and headers are stored in it)",
            version_bytes.len()
        )));
    }
    let head = HeadRecord { schema: SCHEMA, pin: pk.to_vec(), seq, head: version_cid, sig: vec![] }.sign_with(&key);
    let (head_cid, head_bytes) = head.to_block();
    let ipns = ipns_for(seed, index, &head_cid, seq, now);
    Ok(Prepared {
        body: PublishBody { schema: SCHEMA, content, version: version_bytes, head: head_bytes, ipns },
        pin,
        n,
        version_cid,
        content_cid,
        head_cid,
        seq,
    })
}

/// The pin's state once `p` is its latest version, for preparing the next
/// one before `p` is sent. The head sequence stays `prev`'s: in a batch
/// only the last version gets a head, and that head follows `prev`'s.
fn after(prev: &PinState, p: &Prepared) -> Result<PinState> {
    Ok(PinState { version: p.version_cid, latest_n: p.n, record: crate::verify::verify_version(&p.pin, &p.version_cid, &p.body.version)?, ..prev.clone() })
}

/// Several versions ready to be published together.
#[derive(Debug, Clone)]
pub struct PreparedBatch {
    pub body: BatchBody,
    /// (n, record) of each version, oldest first.
    pub versions: Vec<(u64, Cid)>,
    pub seq: u64,
    /// The pin's state once the batch is published.
    pub state: PinState,
}

/// Chain versions onto `state`: `next(i, prev)` prepares version `i` of
/// `count` on top of `prev`. Of the heads made on the way only the last,
/// which points at the last version, is kept.
pub fn prepare_batch(state: &PinState, count: usize, next: &mut dyn FnMut(usize, &PinState) -> Result<Prepared>) -> Result<PreparedBatch> {
    let mut at = state.clone();
    let mut out = vec![];
    let mut cids = vec![];
    let mut last = None;
    for i in 0..count {
        let mut p = next(i, &at)?;
        at = after(&at, &p)?;
        out.push(BatchVersion { content: p.body.content.take(), version: p.body.version.clone() });
        cids.push((p.n, p.version_cid));
        last = Some(p);
    }
    let p = last.ok_or_else(|| Error::Invalid("an empty batch".into()))?;
    at.seq = p.seq;
    at.head_record = p.head_cid;
    Ok(PreparedBatch { body: BatchBody { schema: SCHEMA, versions: out, head: p.body.head, ipns: p.body.ipns }, versions: cids, seq: p.seq, state: at })
}

/// A signed unpin command for one version (by record CID) or the whole pin,
/// for the instance at `instance` (any URL of it; its origin is signed).
pub fn prepare_unpin(seed: &Seed, index: u64, instance: &str, target: Option<Cid>, now: u64) -> Result<CommandBody> {
    let key = seed.pin_key(index);
    let origin = crate::util::origin(instance)?;
    let cmd = Command { schema: SCHEMA, op: "unpin".into(), origin, pin: key.public().to_vec(), target, ts: now, sig: vec![] }.sign_with(&key);
    Ok(CommandBody { schema: SCHEMA, command: cmd.encode() })
}

/// A signed command for the instance at `instance`, by any key (a pin key,
/// or the account key for `usage`).
pub fn sign_command(key: &crate::keys::PinKey, instance: &str, op: &str, target: Option<Cid>, now: u64) -> Result<Command> {
    let origin = crate::util::origin(instance)?;
    Ok(Command { schema: SCHEMA, op: op.into(), origin, pin: key.public().to_vec(), target, ts: now, sig: vec![] }.sign_with(key))
}

/// Stage blocks for a pin's next publish (see [`crate::wire::StageBody`]).
pub fn prepare_stage(seed: &Seed, index: u64, instance: &str, blocks: &[crate::tree::Block], now: u64) -> Result<crate::wire::StageBody> {
    let cids: Vec<Cid> = blocks.iter().map(|b| b.0).collect();
    let cmd = sign_command(&seed.pin_key(index), instance, "stage", Some(crate::wire::batch_target(&cids)), now)?;
    Ok(crate::wire::StageBody { schema: SCHEMA, command: cmd.encode(), cids, blocks: blocks.iter().map(|b| serde_bytes::ByteBuf::from(b.1.clone())).collect() })
}

/// Ask which of `cids` the instance already holds for this pin.
pub fn prepare_have(seed: &Seed, index: u64, instance: &str, cids: &[Cid], now: u64) -> Result<crate::wire::HaveBody> {
    let cmd = sign_command(&seed.pin_key(index), instance, "have", Some(crate::wire::batch_target(cids)), now)?;
    Ok(crate::wire::HaveBody { schema: SCHEMA, command: cmd.encode(), cids: cids.to_vec() })
}

/// Link pin `index` to the seed's account (`claim`) or unlink it (`unclaim`).
///
/// The account pin is linked to itself: that keeps it on an instance that
/// removes pins without an account, and names no other key (D247).
pub fn prepare_claim(seed: &Seed, index: u64, instance: &str, op: &str, now: u64) -> Result<crate::wire::ClaimBody> {
    let pk = seed.pin_key(index);
    let ak = if crate::account::is_account(index) { seed.pin_key(index) } else { seed.profile_key() };
    let origin = crate::util::origin(instance)?;
    let c = crate::records::Claim {
        schema: SCHEMA,
        op: op.into(),
        origin,
        pin: pk.public().to_vec(),
        account: ak.public().to_vec(),
        ts: now,
        sig: vec![],
        account_sig: vec![],
    }
    .sign_with(&pk, &ak);
    Ok(crate::wire::ClaimBody { schema: SCHEMA, claim: c.encode() })
}

/// A signed question for a pin's or an account's plan, limits and usage.
pub fn prepare_usage(key: &crate::keys::PinKey, instance: &str, now: u64) -> Result<CommandBody> {
    Ok(CommandBody { schema: SCHEMA, command: sign_command(key, instance, "usage", None, now)?.encode() })
}

/// A signed command that revokes the share link whose grant is `grant`.
pub fn prepare_unshare(seed: &Seed, index: u64, instance: &str, grant: &Cid, now: u64) -> Result<CommandBody> {
    Ok(CommandBody { schema: SCHEMA, command: sign_command(&seed.pin_key(index), instance, "unshare", Some(*grant), now)?.encode() })
}

/// A signed question for a pin's share links.
pub fn prepare_grants(seed: &Seed, index: u64, instance: &str, now: u64) -> Result<CommandBody> {
    Ok(CommandBody { schema: SCHEMA, command: sign_command(&seed.pin_key(index), instance, "grants", None, now)?.encode() })
}

/// Find the derivation index of a pin, scanning `0..limit`.
pub fn find_index(seed: &Seed, pin: &PinId, limit: u64) -> Option<u64> {
    (0..limit).find(|i| &seed.pin_key(*i).pin_id() == pin)
}
