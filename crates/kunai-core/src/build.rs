//! Client-side builders for publish, revoke and unpin. Everything here runs
//! on the author's device: the seed and pin keys never leave it.

use crate::cids::{Cid, raw_cid};
use crate::crypto::{ALG, ad_content, ad_meta, ad_wrap, seal};
use crate::ipns::{DEFAULT_TTL_NS, DEFAULT_VALIDITY_SECS, IpnsRecord};
use crate::keys::Seed;
use crate::pinid::PinId;
use crate::records::{Command, Enc, HeadRecord, Meta, Signed, VersionRecord, WrappedKey, to_cbor};
use crate::git::{self, Oid};
use crate::tree::{Child, Kind, Sealing};
use crate::verify::{PinState, check_text};
use crate::wire::{BatchBody, BatchVersion, CommandBody, PublishBody};
use crate::{Error, MAX_PRIVATE_TEXT, MAX_RECORD, MAX_PUBLIC_TEXT, Result, SCHEMA};

pub struct Draft<'a> {
    pub text: &'a [u8],
    pub meta: Meta,
    pub private: bool,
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
    /// The share key for private pins. Goes in the link, nowhere else.
    pub link_key: Option<[u8; 32]>,
    pub generation: Option<u64>,
}

fn wrapped_keys(seed: &Seed, index: u64, pin: &[u8; 32], generation: u64) -> Vec<WrappedKey> {
    let lk = seed.link_key(index, generation);
    (0..=generation)
        .map(|epoch| WrappedKey {
            epoch,
            key: seal(&lk, &ad_wrap(pin, epoch, generation), &seed.content_key(index, epoch)),
        })
        .collect()
}

/// Refuse a head record over the record size cap, saying why.
fn check_head(bytes: &[u8], generation: Option<u64>) -> Result<()> {
    if bytes.len() <= MAX_RECORD { Ok(()) } else { Err(over_cap(generation.unwrap_or(0), Some(bytes.len()))) }
}

fn over_cap(g: u64, size: Option<usize>) -> Error {
    let size = size.map_or(String::new(), |n| format!(" ({n} bytes)"));
    Error::TooLarge(format!(
        "this pin's share link cannot be revoked again: generation {g} would make the head record larger than the \
         {MAX_RECORD}-byte record cap{size}, because every head record carries one wrapped key per revocation. \
         A pin can be revoked at most {MAX_GENERATION} times; publish the text as a new pin"
    ))
}

fn ipns_for(seed: &Seed, index: u64, head: &Cid, seq: u64, now: u64) -> Vec<u8> {
    IpnsRecord::sign(&seed.pin_key(index), head, seq, now + DEFAULT_VALIDITY_SECS, DEFAULT_TTL_NS).encode()
}

/// The highest share-link generation a private pin can reach: every head
/// record carries one wrapped key per generation (88 bytes each), and
/// a head record must fit in [`MAX_RECORD`]. So a pin's share link can be
/// revoked at most this many times.
pub const MAX_GENERATION: u64 = 744;

/// The sealing new blocks of a private pin use: the content key of the
/// pin's current generation (a new version is always sealed under the
/// newest epoch).
pub fn sealing(seed: &Seed, index: u64, generation: u64) -> Sealing {
    Sealing { pin: seed.pin_key(index).public(), epoch: generation, key: seed.content_key(index, generation) }
}

/// The commit ID of the pin's latest version, the parent of the next one.
/// The author can open a private pin's metadata with its own seed.
pub fn parent_commit(seed: &Seed, index: u64, prev: Option<&PinState>) -> Result<Option<Oid>> {
    let Some(p) = prev else { return Ok(None) };
    let meta = match (&p.record.meta, &p.record.enc) {
        (Some(m), _) => m.clone(),
        (None, Some(e)) => crate::verify::open_meta(&p.record, &seed.content_key(index, e.epoch))?,
        _ => return Err(Error::Record("version has neither meta nor enc".into())),
    };
    Ok(Some(meta.git.id20()?))
}

fn check_prev(pin: &crate::pinid::PinId, prev: Option<&PinState>, private: bool) -> Result<()> {
    if let Some(p) = prev {
        if &p.pin != pin {
            return Err(Error::Invalid("state belongs to another pin".into()));
        }
        if p.private != private {
            return Err(Error::Invalid("a pin cannot change between public and private".into()));
        }
    }
    Ok(())
}

/// Build the four parts of a publish: content block, version record, head
/// record and IPNS record. `prev` is the verified current state of the pin,
/// or `None` for a new pin.
pub fn prepare_publish(seed: &Seed, index: u64, prev: Option<&PinState>, draft: &Draft, now: u64) -> Result<Prepared> {
    let key = seed.pin_key(index);
    let pin = key.pin_id();
    let pk = *pin.public();
    check_text(draft.text)?;
    let limit = if draft.private { MAX_PRIVATE_TEXT } else { MAX_PUBLIC_TEXT };
    if draft.text.len() > limit {
        return Err(Error::TooLarge(format!("text is over {limit} bytes")));
    }
    check_prev(&pin, prev, draft.private)?;
    if git::is_tree_meta(&draft.meta) {
        return Err(Error::Invalid("a single-file version cannot have the repository media type".into()));
    }
    let n = prev.map_or(1, |p| p.latest_n + 1);
    let generation = if draft.private { Some(prev.and_then(|p| p.generation).unwrap_or(0)) } else { None };
    let mut meta = draft.meta.clone();
    let parent = parent_commit(seed, index, prev)?;
    let tree = git::single_file_tree(&meta, draft.text);
    git::stamp(&mut meta, &pin.to_string(), now, &tree, parent.as_ref());
    meta.check_shape(false)?;

    let (content, meta, enc) = match generation {
        None => (draft.text.to_vec(), Some(meta), None),
        Some(g) => {
            let ck = seed.content_key(index, g);
            let content = seal(&ck, &ad_content(&pk, n), draft.text);
            let sealed_meta = seal(&ck, &ad_meta(&pk, n), &to_cbor(&meta));
            (content, None, Some(Enc { alg: ALG.into(), epoch: g, meta: sealed_meta }))
        }
    };
    let content_cid = raw_cid(&content);
    finish(seed, index, prev, n, generation, Some(content), content_cid, None, meta, enc, now)
}

/// Publish a repository version whose blocks were built with
/// [`crate::tree`] (and uploaded separately): `root` is the root
/// directory's entry and CID. A private pin's root must be sealed under the
/// pin's current generation (see [`sealing`]).
pub fn prepare_publish_tree(
    seed: &Seed,
    index: u64,
    prev: Option<&PinState>,
    root: &Child,
    title: Option<String>,
    private: bool,
    now: u64,
) -> Result<Prepared> {
    prepare_publish_commit(seed, index, prev, root, title, private, None, now)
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
    private: bool,
    fields: Option<&git::Fields>,
    now: u64,
) -> Result<Prepared> {
    let key = seed.pin_key(index);
    let pin = key.pin_id();
    let pk = *pin.public();
    check_prev(&pin, prev, private)?;
    let n = prev.map_or(1, |p| p.latest_n + 1);
    let generation = if private { Some(prev.and_then(|p| p.generation).unwrap_or(0)) } else { None };
    if root.entry.kind != Kind::Dir || root.entry.epoch != generation {
        return Err(Error::Invalid("the root must be a directory sealed under the current epoch".into()));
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
    let (meta, enc) = match generation {
        None => (Some(meta), None),
        Some(g) => {
            let sealed_meta = seal(&seed.content_key(index, g), &ad_meta(&pk, n), &to_cbor(&meta));
            (None, Some(Enc { alg: ALG.into(), epoch: g, meta: sealed_meta }))
        }
    };
    finish(seed, index, prev, n, generation, None, root.cid, Some(root.cid), meta, enc, now)
}

#[allow(clippy::too_many_arguments)]
fn finish(
    seed: &Seed,
    index: u64,
    prev: Option<&PinState>,
    n: u64,
    generation: Option<u64>,
    content: Option<Vec<u8>>,
    content_cid: Cid,
    tree: Option<Cid>,
    meta: Option<Meta>,
    enc: Option<Enc>,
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
        meta,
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
    let head = HeadRecord {
        schema: SCHEMA,
        pin: pk.to_vec(),
        seq,
        head: version_cid,
        generation,
        keys: generation.map(|g| wrapped_keys(seed, index, &pk, g)),
        sig: vec![],
    }
    .sign_with(&key);
    let (head_cid, head_bytes) = head.to_block();
    check_head(&head_bytes, generation)?;
    let ipns = ipns_for(seed, index, &head_cid, seq, now);
    Ok(Prepared {
        body: PublishBody { schema: SCHEMA, content, version: Some(version_bytes), head: head_bytes, ipns },
        pin,
        n,
        version_cid,
        content_cid,
        head_cid,
        seq,
        link_key: generation.map(|g| seed.link_key(index, g)),
        generation,
    })
}

/// The pin's state once `p` is its latest version, for preparing the next
/// one before `p` is sent. The head sequence stays `prev`'s: in a batch
/// only the last version gets a head, and that head follows `prev`'s.
fn after(prev: &PinState, p: &Prepared) -> Result<PinState> {
    let bytes = p.body.version.as_ref().ok_or_else(|| Error::Invalid("not a publish".into()))?;
    Ok(PinState {
        version: p.version_cid,
        latest_n: p.n,
        record: crate::verify::verify_version(&p.pin, &p.version_cid, bytes)?,
        ..prev.clone()
    })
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
        out.push(BatchVersion { content: p.body.content.take(), version: p.body.version.clone().unwrap_or_default() });
        cids.push((p.n, p.version_cid));
        last = Some(p);
    }
    let p = last.ok_or_else(|| Error::Invalid("an empty batch".into()))?;
    at.seq = p.seq;
    at.head_record = p.head_cid;
    Ok(PreparedBatch { body: BatchBody { schema: SCHEMA, versions: out, head: p.body.head, ipns: p.body.ipns }, versions: cids, seq: p.seq, state: at })
}

/// Revoke share links: start a new generation and epoch, wrap every
/// content key under the new link key, sign a new head and IPNS record.
/// No content is re-encrypted.
pub fn prepare_revoke(seed: &Seed, index: u64, state: &PinState, now: u64) -> Result<Prepared> {
    let key = seed.pin_key(index);
    let pin = key.pin_id();
    if state.pin != pin {
        return Err(Error::Invalid("state belongs to another pin".into()));
    }
    let g = state.generation.ok_or_else(|| Error::Invalid("only private pins have share links".into()))? + 1;
    if g > MAX_GENERATION {
        return Err(over_cap(g, None));
    }
    let pk = *pin.public();
    let seq = state.seq + 1;
    let head = HeadRecord {
        schema: SCHEMA,
        pin: pk.to_vec(),
        seq,
        head: state.version,
        generation: Some(g),
        keys: Some(wrapped_keys(seed, index, &pk, g)),
        sig: vec![],
    }
    .sign_with(&key);
    let (head_cid, head_bytes) = head.to_block();
    check_head(&head_bytes, Some(g))?;
    let ipns = ipns_for(seed, index, &head_cid, seq, now);
    Ok(Prepared {
        body: PublishBody { schema: SCHEMA, content: None, version: None, head: head_bytes, ipns },
        pin,
        n: state.latest_n,
        version_cid: state.version,
        content_cid: state.version, // unchanged; not meaningful for a revoke
        head_cid,
        seq,
        link_key: Some(seed.link_key(index, g)),
        generation: Some(g),
    })
}

/// A signed unpin command for one version (by record CID) or the whole pin,
/// for the instance at `instance` (any URL of it; its origin is signed).
pub fn prepare_unpin(seed: &Seed, index: u64, instance: &str, target: Option<Cid>, now: u64) -> Result<CommandBody> {
    let key = seed.pin_key(index);
    let origin = crate::util::origin(instance)?;
    let cmd = Command { schema: SCHEMA, op: "unpin".into(), origin, pin: key.public().to_vec(), target, ts: now, sig: vec![] }
        .sign_with(&key);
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
    Ok(crate::wire::StageBody {
        schema: SCHEMA,
        command: cmd.encode(),
        cids,
        blocks: blocks.iter().map(|b| serde_bytes::ByteBuf::from(b.1.clone())).collect(),
    })
}

/// Ask which of `cids` the instance already holds for this pin.
pub fn prepare_have(seed: &Seed, index: u64, instance: &str, cids: &[Cid], now: u64) -> Result<crate::wire::HaveBody> {
    let cmd = sign_command(&seed.pin_key(index), instance, "have", Some(crate::wire::batch_target(cids)), now)?;
    Ok(crate::wire::HaveBody { schema: SCHEMA, command: cmd.encode(), cids: cids.to_vec() })
}

/// Link pin `index` to the seed's account (`claim`) or unlink it (`unclaim`).
pub fn prepare_claim(seed: &Seed, index: u64, instance: &str, op: &str, now: u64) -> Result<crate::wire::ClaimBody> {
    let (pk, ak) = (seed.pin_key(index), seed.profile_key());
    let origin = crate::util::origin(instance)?;
    let c = crate::records::Claim {
        schema: SCHEMA, op: op.into(), origin, pin: pk.public().to_vec(), account: ak.public().to_vec(), ts: now,
        sig: vec![], account_sig: vec![],
    }
    .sign_with(&pk, &ak);
    Ok(crate::wire::ClaimBody { schema: SCHEMA, claim: c.encode() })
}

/// A signed question for a pin's or an account's plan, limits and usage.
pub fn prepare_usage(key: &crate::keys::PinKey, instance: &str, now: u64) -> Result<CommandBody> {
    Ok(CommandBody { schema: SCHEMA, command: sign_command(key, instance, "usage", None, now)?.encode() })
}

/// Find the derivation index of a pin, scanning `0..limit`.
pub fn find_index(seed: &Seed, pin: &PinId, limit: u64) -> Option<u64> {
    (0..limit).find(|i| &seed.pin_key(*i).pin_id() == pin)
}
