//! Client-side builders for publish and unpin. Everything here runs
//! on the author's device: the seed and pin keys never leave it.

use crate::cids::Cid;
use crate::crypto::{ALG, ad_meta, ad_own, ad_proof, open_det, pad, seal_as, seal_det, seal_padded_as, unpad};
use crate::git::{self, Oid};
use crate::ipns::{DEFAULT_TTL_NS, DEFAULT_VALIDITY_SECS, IpnsRecord};
use crate::keys::{NodeKey, Seed};
use crate::names::{MAIN, Names, Ref};
use crate::pinid::PinId;
use crate::records::{After, Cited, Command, Enc, Finding, MAX_FINDINGS, Meta, Note, Origin, Rekeyed, Signed, V4, VersionRecord, to_cbor};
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

/// What a version says of where it comes from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct With {
    /// It was not made before this block.
    pub after: Option<After>,
    pub sources: Vec<Cited>,
    /// What the pin is a fork of. Asked for only where the pin has no head yet;
    /// from then on its head says it, whoever writes.
    pub forked: Option<Origin>,
    /// Proofs that the next head names beside those it has: a version and the
    /// block of its proof.
    pub proofs: Vec<(Cid, Cid)>,
}

impl With {
    fn mark(&self, meta: &mut Meta, names: Option<&Names>) {
        meta.sources = self.sources.clone();
        meta.forked = names.and_then(|n| n.forked.clone()).or_else(|| self.forked.clone());
    }
}

/// The block that holds the proof of a version's timestamp, sealed under the
/// root key that the version is under.
pub fn seal_proof(root: &NodeKey, proof: &[u8]) -> (Cid, Vec<u8>) {
    let b = seal_det(&root.seal_key(), &ad_proof(&root.pin), &pad(proof));
    (crate::cids::raw_cid(&b), b)
}
pub fn open_proof(root: &NodeKey, cid: &Cid, block: &[u8]) -> Result<Vec<u8>> {
    crate::cids::check(cid, block)?;
    unpad(open_det(&root.seal_key(), &ad_proof(&root.pin), block, "proof")?, "proof")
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
/// head names, 0 for a new pin. What is built with it is compressed, unless
/// [`plain`] says no.
pub fn root_key(seed: &Seed, index: u64, prev: Option<&PinState>) -> NodeKey {
    seed.root_key(index, prev.map_or(0, PinState::epoch)).squeezing(!plain(seed, index, prev))
}

/// Whether new blocks of a pin stay uncompressed: its owner said so, or what
/// they said cannot be read. An account pin's always do: it keeps the tokens
/// of share links beside titles that others may have chosen, and how small a
/// block gets would tell of both.
pub fn plain(seed: &Seed, index: u64, prev: Option<&PinState>) -> bool {
    crate::account::is_account(index) || prev.is_some_and(|p| Names::of_owner(seed, index, p).map_or(true, |n| n.plain))
}

/// The names of a pin at `prev`, for its owner; those of a new pin have only
/// a default branch that points nowhere yet.
pub fn names_of(seed: &Seed, index: u64, prev: Option<&PinState>) -> Result<Names> {
    match prev {
        Some(p) => Names::of_owner(seed, index, p),
        None => Ok(Names { default: Some(MAIN.into()), ..Names::default() }),
    }
}

/// The commit ID of the pin's latest version, the parent of the next one.
pub fn parent_commits(seed: &Seed, index: u64, prev: Option<&PinState>) -> Result<Vec<Oid>> {
    let Some(p) = prev else { return Ok(vec![]) };
    let meta = crate::verify::open_meta(&p.record, &seed.root_key(index, p.record.enc.epoch))?;
    Ok(vec![meta.git.id20()?])
}

pub(crate) fn check_prev(pin: &crate::pinid::PinId, prev: Option<&PinState>) -> Result<()> {
    match prev {
        Some(p) if &p.pin != pin => Err(Error::Invalid("state belongs to another pin".into())),
        _ => Ok(()),
    }
}

/// Everything the scans of this pin have found: what the versions before
/// carried, then what is new in version `n`. Older findings stay, because a
/// link to the pin reaches older versions too.
fn note(old: &[&[Finding]], n: u64, new: &[Finding]) -> Note {
    let mut all: Vec<Finding> = vec![];
    let fresh: Vec<Finding> = new.iter().map(|f| Finding { n, ..f.clone() }).collect();
    for f in old.iter().copied().chain([&fresh[..]]).flatten() {
        if !all.iter().any(|a| (&a.path, a.line, &a.kind) == (&f.path, f.line, &f.kind)) {
            all.push(f.clone());
        }
    }
    // The newest are what the owner can still act on.
    let drop = all.len().saturating_sub(MAX_FINDINGS);
    Note { findings: all.split_off(drop), rekeyed: vec![] }
}

/// What the note of a version of ours says was found.
pub fn found_before(seed: &Seed, index: u64, v: &VersionRecord) -> Vec<Finding> {
    // A note that does not open (it is ours, so a damaged one) starts over.
    crate::verify::open_note(v, &seed.owner_key(index)).unwrap_or_default().findings
}

fn seal_enc(seed: &Seed, index: u64, n: u64, root: &NodeKey, meta: &Meta, note: &Note) -> Enc {
    Enc {
        alg: ALG.into(),
        epoch: root.epoch,
        meta: seal_as(V4, &root.meta_key(), &ad_meta(&root.pin, n), &to_cbor(meta)),
        own: seal_padded_as(V4, &seed.owner_key(index), &ad_own(&root.pin, n), &to_cbor(note)),
    }
}

pub(crate) fn enc(seed: &Seed, index: u64, prev: Option<&PinState>, n: u64, root: &NodeKey, meta: &Meta, findings: &[Finding]) -> Enc {
    let old = prev.map(|p| found_before(seed, index, &p.record)).unwrap_or_default();
    seal_enc(seed, index, n, root, meta, &note(&[&old], n, findings))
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
    prepare_publish_with(seed, index, prev, draft, &root_key(seed, index, prev), &With::default(), now)
}

/// [`prepare_publish`] with the root key to seal under: [`root_key`]'s, which
/// for a new pin may say not to compress. The pin then remembers that.
pub fn prepare_publish_with(seed: &Seed, index: u64, prev: Option<&PinState>, draft: &Draft, root: &NodeKey, with: &With, now: u64) -> Result<Prepared> {
    let pin = seed.pin_key(index).pin_id();
    check_text(draft.text)?;
    if draft.text.len() > MAX_TEXT {
        return Err(Error::TooLarge(format!("text is over {MAX_TEXT} bytes")));
    }
    check_prev(&pin, prev)?;
    if git::is_tree_meta(&draft.meta) {
        return Err(Error::Invalid("a single-file version cannot have the repository media type".into()));
    }
    let n = next_n(prev);
    let mut meta = draft.meta.clone();
    let parents = parent_commits(seed, index, prev)?;
    let tree = git::single_file_tree(&meta, draft.text);
    git::stamp(&mut meta, &pin.to_string(), now, &tree, &parents, older(prev, root.epoch));
    let names = names_of(seed, index, prev)?;
    with.mark(&mut meta, Some(&names));
    meta.check_shape(false)?;
    let (cid, content) = crate::tree::seal_text(root, draft.text);
    let enc = enc(seed, index, prev, n, root, &meta, &draft.findings);
    finish(seed, index, prev, n, Some(content), cid, None, enc, &meta, with, None, !root.squeezes(), now)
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
    prepare_publish_commit(seed, index, prev, root, title, findings, None, &With::default(), now)
}

/// [`prepare_publish_tree`] for a version that comes from a git commit:
/// `fields` are the commit's author, committer, extra headers and message,
/// stored as raw bytes in `meta.git`, so the version's commit ID is the
/// commit's. `None` synthesizes them, as for any other version.
#[expect(clippy::too_many_arguments, reason = "the parts of one version")]
pub fn prepare_publish_commit(
    seed: &Seed,
    index: u64,
    prev: Option<&PinState>,
    root: &Child,
    title: Option<String>,
    findings: &[Finding],
    fields: Option<&git::Fields>,
    with: &With,
    now: u64,
) -> Result<Prepared> {
    let pin = seed.pin_key(index).pin_id();
    check_prev(&pin, prev)?;
    let n = next_n(prev);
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
    let mut meta = Meta { title, mime: crate::records::TREE_MIME.into(), lang: None, git: g, ..Meta::default() };
    with.mark(&mut meta, Some(&names_of(seed, index, prev)?));
    let parents = parent_commits(seed, index, prev)?;
    git::stamp(&mut meta, &pin.to_string(), now, &root.entry.oid(), &parents, older(prev, root.key.epoch));
    meta.check_shape(true)?;
    let enc = enc(seed, index, prev, n, &root.key, &meta, findings);
    finish(seed, index, prev, n, None, root.cid, Some(root.cid), enc, &meta, with, None, !root.key.squeezes(), now)
}

/// Whether the version before was sealed under an older key than `epoch`'s.
pub(crate) fn older(prev: Option<&PinState>, epoch: u64) -> bool {
    prev.is_some_and(|p| p.record.enc.epoch != epoch)
}

fn next_n(prev: Option<&PinState>) -> u64 {
    prev.map_or(0, PinState::last_n) + 1
}

/// What a version adds to a pin beside its data.
struct Place<'a> {
    n: u64,
    /// The first parent and the others.
    parents: &'a [Cid],
    content: Option<Cid>,
    tree: Option<Cid>,
    after: Option<&'a After>,
}

fn sign_version(seed: &Seed, index: u64, at: Place, enc: Enc, now: u64) -> Result<(Cid, Vec<u8>)> {
    let key = seed.pin_key(index);
    let version = VersionRecord {
        schema: V4,
        pin: key.public().to_vec(),
        n: at.n,
        content: at.content,
        tree: at.tree,
        origin: None,
        parents: at.parents.get(1..).filter(|p| !p.is_empty()).map(<[Cid]>::to_vec),
        prev: at.parents.first().copied(),
        created: now,
        enc,
        author: None,
        after: at.after.cloned(),
        ext: None,
        crit: None,
        sig: vec![],
        sigs: vec![],
    }
    .sign_with(&key);
    let (cid, bytes) = version.to_block();
    if bytes.len() > MAX_RECORD {
        return Err(Error::TooLarge(format!(
            "the version record would be {} bytes, over the {MAX_RECORD}-byte record cap (a commit's message and headers are stored in it)",
            bytes.len()
        )));
    }
    Ok((cid, bytes))
}

/// `names` of a head after `prev`, signed: the head record's CID and bytes,
/// its IPNS record and `seq`. `fallback` is a version of the pin, for `head`
/// when no branch is the default.
pub fn prepare_head(seed: &Seed, index: u64, prev: Option<&PinState>, names: &Names, fallback: Cid, now: u64) -> Result<(Cid, Vec<u8>, Vec<u8>, u64)> {
    let seq = prev.map_or(1, |p| p.seq + 1);
    let (cid, bytes) = names.head_record(seed, index, seq, prev.map(|p| p.head_record), fallback)?.to_block();
    let ipns = ipns_for(seed, index, &cid, seq, now);
    Ok((cid, bytes, ipns, seq))
}

/// A version on the default branch, and the head that moves the branch to it.
/// `rekeyed` is the pin's new list of re-keyed paths, if it changes; the
/// epoch of new versions is this version's.
#[expect(clippy::too_many_arguments, reason = "the parts of one version")]
pub(crate) fn finish(
    seed: &Seed,
    index: u64,
    prev: Option<&PinState>,
    n: u64,
    content: Option<Vec<u8>>,
    content_cid: Cid,
    tree: Option<Cid>,
    enc: Enc,
    meta: &Meta,
    with: &With,
    rekeyed: Option<Vec<Rekeyed>>,
    plain: bool,
    now: u64,
) -> Result<Prepared> {
    let pin = seed.pin_key(index).pin_id();
    let mut names = names_of(seed, index, prev)?;
    if prev.is_none() {
        // An account pin's blocks are never compressed; that needs no note.
        names.plain = plain && !crate::account::is_account(index);
        names.forked = with.forked.clone();
    }
    names.epoch = enc.epoch;
    if let Some(r) = rekeyed {
        names.rekeyed = r;
    }
    let parents: Vec<Cid> = prev.map(|p| p.version).into_iter().collect();
    let at = Place { n, parents: &parents, content: tree.is_none().then_some(content_cid), tree, after: with.after.as_ref() };
    let (version_cid, version_bytes) = sign_version(seed, index, at, enc, now)?;
    names.last = n;
    names.add_proofs(&with.proofs);
    let branch = names.default.get_or_insert_with(|| MAIN.into()).clone();
    names.refs.insert(branch, Ref::commit(version_cid, meta.git.id20()?));
    names.kept.retain(|k| Some(k) != parents.first());
    let (head_cid, head_bytes, ipns, seq) = prepare_head(seed, index, prev, &names, version_cid, now)?;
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
    let head = crate::verify::verify_head(&p.pin, &p.head_cid, &p.body.head)?;
    let record = crate::verify::verify_version(&p.pin, &p.version_cid, &p.body.version)?;
    Ok(PinState { version: p.version_cid, latest_n: p.n, record, schema: head.schema, names: head.names, ..prev.clone() })
}

/// A commit to publish as a version anywhere in a pin's history. Its number
/// and its parents' records are what a lost race changes; then it is signed
/// again and nothing below it is built again.
#[derive(Debug, Clone)]
pub struct Commit {
    pub root: Child,
    pub title: Option<String>,
    pub fields: git::Fields,
    /// What the scan found in what this commit changed.
    pub findings: Vec<Finding>,
}

/// A version made from a [`Commit`].
#[derive(Debug, Clone)]
pub struct Made {
    pub n: u64,
    pub cid: Cid,
    pub bytes: Vec<u8>,
    /// Its commit ID.
    pub id: Oid,
    /// What its note says was found, here and before.
    pub findings: Vec<Finding>,
}

/// What a version has to know of a parent.
pub struct Parent<'a> {
    pub cid: Cid,
    pub id: Oid,
    /// The epoch of its root key.
    pub epoch: u64,
    pub findings: &'a [Finding],
}

/// Sign `c` as version `n` with these parents, the first one first. `names` are
/// the pin's.
pub fn prepare_commit(seed: &Seed, index: u64, names: &Names, n: u64, parents: &[Parent], c: &Commit, now: u64) -> Result<Made> {
    let g = crate::records::Git {
        id: vec![0; 20],
        author: Some(c.fields.author.clone()),
        committer: Some(c.fields.committer.clone()),
        headers: Some(c.fields.headers.clone()),
        message: Some(c.fields.message.clone()),
        parents: None,
    };
    let mut meta = Meta { title: c.title.clone(), mime: crate::records::TREE_MIME.into(), lang: None, git: g, ..Meta::default() };
    With::default().mark(&mut meta, Some(names));
    let ids: Vec<Oid> = parents.iter().map(|p| p.id).collect();
    git::stamp(&mut meta, &seed.pin_key(index).pin_id().to_string(), now, &c.root.entry.oid(), &ids, parents.iter().any(|p| p.epoch != c.root.key.epoch));
    meta.check_shape(true)?;
    let old: Vec<&[Finding]> = parents.iter().map(|p| p.findings).collect();
    let note = note(&old, n, &c.findings);
    let cids: Vec<Cid> = parents.iter().map(|p| p.cid).collect();
    let at = Place { n, parents: &cids, content: None, tree: Some(c.root.cid), after: None };
    let (cid, bytes) = sign_version(seed, index, at, seal_enc(seed, index, n, &c.root.key, &meta, &note), now)?;
    Ok(Made { n, cid, bytes, id: meta.git.id20()?, findings: note.findings })
}

/// One more version on a branch or tag, ready to be published once the blocks
/// of its tree are staged.
#[derive(Clone, Debug)]
pub struct OnBranch {
    /// For `POST /api/v1/publish/batch`.
    pub body: Vec<u8>,
    pub seq: u64,
    pub version: Cid,
    pub n: u64,
    /// Its commit ID.
    pub id: Oid,
}

/// The commit that puts `root` on `name`, on top of `rec`, the version that
/// `names` have it at. The title stays; `findings` are what the scan found
/// in what the commit changes.
#[expect(clippy::too_many_arguments, reason = "the parts of one version")]
pub fn prepare_on_branch(
    seed: &Seed,
    index: u64,
    prev: &PinState,
    mut names: Names,
    name: &str,
    rec: &VersionRecord,
    root: Child,
    fields: git::Fields,
    findings: Vec<Finding>,
    now: u64,
) -> Result<OnBranch> {
    let at = names.refs.get(name).cloned().ok_or_else(|| Error::Invalid("the pin has no such branch".into()))?;
    let title = crate::verify::open_meta(rec, &seed.root_key(index, rec.enc.epoch))?.title;
    let before = found_before(seed, index, rec);
    let parent = Parent { cid: at.at, id: at.peeled()?, epoch: rec.enc.epoch, findings: &before };
    names.last += 1;
    let made = prepare_commit(seed, index, &names, names.last, &[parent], &Commit { root, fields, title, findings }, now)?;
    names.refs.insert(name.into(), Ref::commit(made.cid, made.id));
    let (_, head, ipns, seq) = prepare_head(seed, index, Some(prev), &names, prev.version, now)?;
    let versions = vec![BatchVersion { content: None, version: made.bytes }];
    Ok(OnBranch { body: BatchBody { schema: SCHEMA, versions, head, ipns }.encode(), seq, version: made.cid, n: names.last, id: made.id })
}

/// [`prepare_commit`] for a pin that is a single file: its text, and the
/// version's metadata with the commit's fields in `meta.git`. Returns the
/// content block too.
#[expect(clippy::too_many_arguments, reason = "the parts of one version")]
pub fn prepare_commit_text(
    seed: &Seed,
    index: u64,
    root: &NodeKey,
    names: &Names,
    n: u64,
    parents: &[Parent],
    text: &[u8],
    meta: &Meta,
    findings: &[Finding],
    now: u64,
) -> Result<(Made, Vec<u8>)> {
    check_text(text)?;
    if text.len() > MAX_TEXT {
        return Err(Error::TooLarge(format!("text is over {MAX_TEXT} bytes")));
    }
    let mut meta = meta.clone();
    With::default().mark(&mut meta, Some(names));
    let ids: Vec<Oid> = parents.iter().map(|p| p.id).collect();
    let tree = git::single_file_tree(&meta, text);
    git::stamp(&mut meta, &seed.pin_key(index).pin_id().to_string(), now, &tree, &ids, parents.iter().any(|p| p.epoch != root.epoch));
    meta.check_shape(false)?;
    let (content_cid, content) = crate::tree::seal_text(root, text);
    let old: Vec<&[Finding]> = parents.iter().map(|p| p.findings).collect();
    let note = note(&old, n, findings);
    let cids: Vec<Cid> = parents.iter().map(|p| p.cid).collect();
    let at = Place { n, parents: &cids, content: Some(content_cid), tree: None, after: None };
    let (cid, bytes) = sign_version(seed, index, at, seal_enc(seed, index, n, root, &meta, &note), now)?;
    Ok((Made { n, cid, bytes, id: meta.git.id20()?, findings: note.findings }, content))
}

/// A signed request to remove versions that no name reaches.
pub fn prepare_prune(seed: &Seed, index: u64, instance: &str, versions: &[Cid], now: u64) -> Result<crate::wire::PruneBody> {
    let cmd = sign_command(&seed.pin_key(index), instance, "prune", Some(crate::wire::batch_target(versions)), now)?;
    Ok(crate::wire::PruneBody { schema: SCHEMA, command: cmd.encode(), versions: versions.to_vec() })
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

/// Ask the instance to have a version of this pin stamped.
pub fn prepare_stamp(seed: &Seed, index: u64, instance: &str, version: &Cid, now: u64) -> Result<crate::wire::CommandBody> {
    Ok(crate::wire::CommandBody { schema: SCHEMA, command: sign_command(&seed.pin_key(index), instance, "stamp", Some(*version), now)?.encode() })
}

/// Ask for the proof of a version of this pin that the instance holds, or
/// without one for what it says of each version that has one.
pub fn prepare_proof_read(seed: &Seed, index: u64, instance: &str, version: Option<&Cid>, now: u64) -> Result<crate::wire::CommandBody> {
    let op = if version.is_some() { "proof-get" } else { "proofs" };
    Ok(crate::wire::CommandBody { schema: SCHEMA, command: sign_command(&seed.pin_key(index), instance, op, version.copied(), now)?.encode() })
}

/// Give the instance blocks of this pin that no version leads to: those that
/// hold proofs. It is not told what they are.
pub fn prepare_aside(seed: &Seed, index: u64, instance: &str, blocks: &[crate::tree::Block], now: u64) -> Result<crate::wire::StageBody> {
    let cids: Vec<Cid> = blocks.iter().map(|b| b.0).collect();
    let cmd = sign_command(&seed.pin_key(index), instance, "aside", Some(crate::wire::batch_target(&cids)), now)?;
    Ok(crate::wire::StageBody { schema: SCHEMA, command: cmd.encode(), cids, blocks: blocks.iter().map(|b| serde_bytes::ByteBuf::from(b.1.clone())).collect() })
}

/// Upload a proof about a version of this pin.
pub fn prepare_proof(seed: &Seed, index: u64, instance: &str, version: &Cid, proof: Vec<u8>, now: u64) -> Result<crate::wire::ProofBody> {
    let target = crate::wire::batch_target(&[*version, crate::cids::raw_cid(&proof)]);
    let cmd = sign_command(&seed.pin_key(index), instance, "proof", Some(target), now)?;
    Ok(crate::wire::ProofBody { schema: SCHEMA, command: cmd.encode(), version: *version, proof })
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

/// A signed question for the passkeys that hold an account's seed.
pub fn prepare_passkeys(seed: &Seed, instance: &str, now: u64) -> Result<CommandBody> {
    Ok(CommandBody { schema: SCHEMA, command: sign_command(&seed.profile_key(), instance, "passkeys", None, now)?.encode() })
}

/// A signed command about one passkey of an account: `passkey-add` or
/// `passkey-remove`. It names the credential by its hash.
pub fn prepare_passkey(seed: &Seed, instance: &str, op: &str, credential: &[u8], now: u64) -> Result<CommandBody> {
    Ok(CommandBody { schema: SCHEMA, command: sign_command(&seed.profile_key(), instance, op, Some(crate::cids::raw_cid(credential)), now)?.encode() })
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
