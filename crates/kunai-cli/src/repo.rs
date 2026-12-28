//! Repository uploads (SPEC "Uploading a repository"): find what the pin
//! lacks with `have`, walking down from the root and stopping at every
//! block the pin already holds; stage the rest in parallel batches; then
//! publish the version, which names only the root. An interrupted upload
//! resumes: staged blocks stay on the instance until they expire, and the
//! next `have` reports them.

use crate::car::{self, Transfer};
use crate::pace::{Body, Payload, Refused};
use crate::pieces::{self, Both, Content, Pieces, Stock, Stream};
use crate::{Instance, PublishError, Published, local_state, now, published, save_local_state};
use anyhow::{Result, anyhow, bail};
use kunai_core::build;
use kunai_core::cids::Cid;
use kunai_core::fetch::{self, Source};
use kunai_core::keys::{NodeKey, Seed};
use kunai_core::pinid::PinId;
use kunai_core::records::Finding;
use kunai_core::rekey;
use kunai_core::tree::{Child, Linking};
use kunai_core::verify::PinState;
use kunai_core::wire::MAX_HAVE;
use serde_json::Value;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

/// A built repository version: its root, every block of it the client
/// has (all of them for a fresh build; for an update made with
/// `tree::apply`, only the changed ones), and what it adds up to.
pub struct TreeDraft {
    pub root: Child,
    pub blocks: HashMap<Cid, Vec<u8>>,
    /// Blocks that are not in memory: they are made when they are sent.
    pub pieces: Pieces,
    pub summary: Summary,
    pub least: Least,
    /// What the secret scan found, for the owner's note.
    pub findings: Vec<Finding>,
}

impl TreeDraft {
    /// Its blocks, wherever they are.
    pub fn stock(&self) -> Both<'_> {
        Both(&self.blocks, &self.pieces)
    }
}

/// Files, bytes and the largest file of a version, for the plan check.
#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
pub struct Summary {
    pub files: u64,
    pub bytes: u64,
    pub largest: u64,
}

impl Summary {
    pub(crate) fn add(&mut self, f: &FileNode) {
        self.files += 1;
        self.bytes += f.size();
        if !matches!(f, FileNode::Symlink(_)) {
            self.largest = self.largest.max(f.size());
        }
    }
}

/// What a version takes on the instance at least: its files that were built
/// here, by the bytes of their blocks. A plan counts those. How large the
/// files are is not said to the instance, as it would tell what compresses.
#[derive(Clone, Copy, Debug, Default)]
pub struct Least {
    pub bytes: u64,
    pub largest: u64,
}

impl Least {
    /// One file: its blocks, wherever they are.
    pub fn add<'a>(&mut self, blocks: impl IntoIterator<Item = &'a (Cid, Vec<u8>)>, pieces: &Pieces) {
        let here = blocks.into_iter().filter(|b| b.0.codec() == kunai_core::cids::RAW).map(|b| b.1.len());
        let n = here.chain(pieces.values().map(|p| p.size as usize)).map(|n| n.saturating_sub(kunai_core::SEAL_OVERHEAD) as u64).sum();
        self.bytes += n;
        self.largest = self.largest.max(n);
    }
}

/// Upload progress: blocks and bytes sent so far, of the totals.
pub type Progress<'a> = &'a (dyn Fn(usize, usize, u64, u64) + Sync);

/// Upload progress on stderr, when it is a terminal.
pub fn show_progress(blocks: usize, total: usize, bytes: u64, total_bytes: u64) {
    use std::io::IsTerminal;
    if std::io::stderr().is_terminal() && total > 0 {
        eprint!("\ruploading {blocks}/{total} blocks, {} of {}   ", human(bytes), human(total_bytes));
        if blocks == total {
            eprintln!();
        }
    }
}

/// What an upload sent.
#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
pub struct Sent {
    /// Blocks and bytes staged by this upload.
    pub blocks: usize,
    pub bytes: u64,
    /// Blocks the instance already had for this pin (held or staged).
    pub skipped: usize,
    /// CIDs asked about with `have`.
    pub asked: usize,
}

/// Signed POSTs to an instance: the CLI's, or the git helper's, which is
/// more patient. `build` is called for every attempt.
pub trait Signed: Sync {
    fn base(&self) -> &str;
    fn post(&self, path: &str, build: &mut dyn FnMut() -> Result<Body>) -> Result<Value>;
}

/// Parallel staging requests.
pub const PARALLEL: usize = 4;
/// A staging batch closes at this many bytes (below the request cap).
pub const BATCH_BYTES: usize = 15 << 20;
/// An uploaded stream closes at this many bytes: what is sent again after
/// a refusal, and at most what a client holds in memory for each one.
pub const STREAM_BYTES: usize = 64 << 20;

pub(crate) fn links_of(cid: &Cid, bytes: &[u8]) -> Vec<Cid> {
    if cid.codec() != kunai_core::cids::DAG_CBOR {
        return vec![];
    }
    Linking::decode(bytes).map(Linking::links).unwrap_or_default()
}

impl Instance {
    /// Which of `cids` pin `index` holds, and which it has staged.
    pub fn have(&self, seed: &Seed, index: u64, cids: &[Cid]) -> Result<(HashSet<Cid>, HashSet<Cid>)> {
        let v = self.post_signed("/api/v1/have", &mut || Ok(build::prepare_have(seed, index, &self.base, cids, now())?.encode())).map_err(err)?;
        let set = |k: &str| -> Result<HashSet<Cid>> {
            v[k].as_array().into_iter().flatten().map(|c| Ok(kunai_core::cids::parse(c.as_str().unwrap_or_default())?)).collect()
        };
        Ok((set("held")?, set("staged")?))
    }

    /// Stage one batch of blocks for pin `index`.
    pub fn stage(&self, seed: &Seed, index: u64, blocks: &[(Cid, Vec<u8>)]) -> Result<Value> {
        stage_batch(self, seed, index, blocks)
    }

    /// Plan, limits and usage of a pin (signed by its key) or of the
    /// seed's account (`index` None).
    pub fn usage(&self, seed: &Seed, index: Option<u64>) -> Result<Value> {
        let key = match index {
            Some(i) => seed.pin_key(i),
            None => seed.profile_key(),
        };
        self.post_signed("/api/v1/usage", &mut || Ok(build::prepare_usage(&key, &self.base, now())?.encode())).map_err(err)
    }

    /// Link pin `index` to the seed's account (`claim`) or unlink it.
    pub fn claim(&self, seed: &Seed, index: u64, op: &str) -> Result<Value> {
        self.post_signed("/api/v1/claim", &mut || Ok(build::prepare_claim(seed, index, &self.base, op, now())?.encode())).map_err(err)
    }
}

pub(crate) fn err(e: PublishError) -> anyhow::Error {
    match e {
        PublishError::Conflict(v) => anyhow!("conflict: {v}"),
        PublishError::Other(e) => e,
    }
}

/// Says with every staging request what the version adds up to, so that an
/// instance can refuse it before it takes the bytes.
pub(crate) struct Declaring<'a> {
    pub to: &'a dyn Signed,
    pub files: u64,
    pub least: Least,
}

impl Signed for Declaring<'_> {
    fn base(&self) -> &str {
        self.to.base()
    }
    fn post(&self, path: &str, build: &mut dyn FnMut() -> Result<Body>) -> Result<Value> {
        let (files, Least { bytes, largest }) = (self.files, self.least);
        self.to.post(path, &mut || {
            let mut b = build()?;
            b.headers.push((kunai_core::wire::UPLOAD_HEADER, format!("files={files}; bytes={bytes}; largest={largest}")));
            Ok(b)
        })
    }
}

/// The blocks pin `index` lacks, found top-down: a held block's subtree
/// is complete on the instance, so the walk stops there; a staged block's
/// children are still asked about.
pub fn missing(inst: &Instance, seed: &Seed, index: u64, root: &Cid, blocks: &dyn Stock) -> Result<(Vec<Cid>, Sent)> {
    let mut sent = Sent::default();
    let mut need = vec![];
    let mut seen = HashSet::new();
    let mut frontier = vec![*root];
    while !frontier.is_empty() {
        let ask: Vec<Cid> = frontier.drain(..).filter(|c| seen.insert(*c)).collect();
        let mut next = vec![];
        for chunk in ask.chunks(MAX_HAVE) {
            let (held, staged) = inst.have(seed, index, chunk)?;
            sent.asked += chunk.len();
            for c in chunk {
                if held.contains(c) {
                    sent.skipped += 1;
                    continue;
                }
                if blocks.size(c).is_none() {
                    bail!("block {c} is neither on the instance nor built here");
                }
                if staged.contains(c) {
                    sent.skipped += 1;
                } else {
                    need.push(*c);
                }
                if c.codec() == kunai_core::cids::DAG_CBOR {
                    next.extend(links_of(c, &blocks.block(c)?));
                }
            }
        }
        frontier = next;
    }
    Ok((need, sent))
}

/// One staging request.
pub fn stage_batch(to: &dyn Signed, seed: &Seed, index: u64, blocks: &[(Cid, Vec<u8>)]) -> Result<Value> {
    to.post("/api/v1/stage", &mut || Ok(build::prepare_stage(seed, index, to.base(), blocks, now())?.encode().into()))
}

/// Send blocks as one CAR stream; `moved` holds the bytes of it that have
/// gone. `Ok(false)`: the instance would not take a stream now, and single
/// batches may still go through.
fn stage_stream(to: &dyn Signed, seed: &Seed, index: u64, cids: &[Cid], blocks: &dyn Stock, moved: &Arc<AtomicU64>) -> Result<bool> {
    // One buffer is sent faster than a stream; what is not in memory is
    // never put there whole.
    let whole = if cids.iter().any(|c| blocks.piece(c).is_some()) { None } else { Some(bytes::Bytes::from(car::encode(cids, blocks)?)) };
    let stream = if whole.is_none() { Some(Stream::new(cids, blocks)?) } else { None };
    let r = to.post("/api/v1/stage/car", &mut || {
        let cmd = build::sign_command(&seed.pin_key(index), to.base(), "stage", Some(kunai_core::wire::batch_target(cids)), now())?;
        let headers = vec![
            ("Content-Type", kunai_core::car::MEDIA_TYPE.to_string()),
            (kunai_core::wire::COMMAND_HEADER, kunai_core::util::b64url(&kunai_core::records::to_cbor(&cmd))),
        ];
        moved.store(0, Ordering::Relaxed);
        let payload = match (&whole, &stream) {
            (Some(b), _) => Payload::Here(b.clone()),
            (_, Some(s)) => {
                if let Some(e) = s.failed.lock().unwrap().take() {
                    return Err(e);
                }
                let moved = moved.clone();
                Payload::Stream(
                    Box::new(s.read(Arc::new(move |n| {
                        moved.fetch_add(n, Ordering::Relaxed);
                    }))),
                    s.len,
                )
            }
            _ => unreachable!("one of them was made"),
        };
        Ok(Body { payload, headers })
    });
    match r {
        Ok(_) => Ok(true),
        Err(e) if e.downcast_ref::<Refused>().is_some_and(|r| matches!(r.status, 404 | 405 | 415 | 503)) => Ok(false),
        // What went wrong here says more than what became of the request.
        Err(e) => Err(stream.and_then(|s| s.failed.lock().unwrap().take()).unwrap_or(e)),
    }
}

/// Split `need` into runs of at most `count` blocks and `size` bytes.
fn runs(need: &[Cid], blocks: &dyn Stock, count: usize, size: usize) -> Vec<Vec<Cid>> {
    let mut out: Vec<Vec<Cid>> = vec![];
    let (mut cur, mut bytes) = (vec![], 0usize);
    for c in need {
        let n = blocks.size(c).unwrap_or(0);
        if !cur.is_empty() && (cur.len() >= count || bytes + n > size) {
            out.push(std::mem::take(&mut cur));
            bytes = 0;
        }
        cur.push(*c);
        bytes += n;
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// The bytes of these blocks.
pub(crate) fn total(cids: &[Cid], blocks: &dyn Stock) -> u64 {
    cids.iter().filter_map(|c| blocks.size(c)).map(|n| n as u64).sum()
}

/// Stage `need`, `PARALLEL` requests at a time: as CAR streams when the
/// instance takes them (it says so in `usage`) and there is more than one
/// batch to send, else in batches.
pub fn stage_all(to: &dyn Signed, seed: &Seed, index: u64, need: &[Cid], blocks: &dyn Stock, usage: &Value, progress: Progress) -> Result<(usize, u64)> {
    let mode = car::transfer()?;
    let batches = runs(need, blocks, kunai_core::wire::MAX_STAGE_BLOCKS, BATCH_BYTES);
    let takes = usage["transfer"]["stage_car_blocks"].as_u64().unwrap_or(0) as usize;
    if mode == Transfer::Stream && takes == 0 {
        bail!("KUNAI_TRANSFER=stream: {} takes no CAR streams", to.base());
    }
    let stream = match mode {
        Transfer::PerBlock => false,
        Transfer::Stream => true,
        Transfer::Auto => takes > 0 && batches.len() > 1,
    };
    // (blocks, whether to send them as a stream)
    let queue: Vec<(Vec<Cid>, bool)> = if stream {
        let limit = usage["transfer"]["stage_car_bytes"].as_u64().map_or(STREAM_BYTES, |n| n as usize).min(STREAM_BYTES);
        runs(need, blocks, takes, limit).into_iter().map(|r| (r, true)).collect()
    } else {
        batches.into_iter().map(|r| (r, false)).collect()
    };
    let (total_blocks, total_bytes) = (need.len(), total(need, blocks));
    // Taken from the end.
    let queue = Mutex::new(queue.into_iter().rev().collect::<Vec<_>>());
    let (done_blocks, done_bytes) = (AtomicUsize::new(0), AtomicU64::new(0));
    let failed: Mutex<Option<anyhow::Error>> = Mutex::new(None);
    // What the streams on their way have sent.
    let moving: Vec<Arc<AtomicU64>> = (0..PARALLEL).map(|_| Default::default()).collect();
    progress(0, total_blocks, 0, total_bytes);
    let (alive, over) = mpsc::channel::<()>();
    std::thread::scope(|sc| {
        for moved in &moving {
            let alive = alive.clone();
            let (queue, failed, done_blocks, done_bytes) = (&queue, &failed, &done_blocks, &done_bytes);
            sc.spawn(move || {
                let _alive = alive;
                loop {
                    if failed.lock().unwrap().is_some() {
                        return;
                    }
                    let Some((run, stream)) = queue.lock().unwrap().pop() else { return };
                    let r = if stream {
                        stage_stream(to, seed, index, &run, blocks, moved).and_then(|taken| {
                            if !taken {
                                if mode == Transfer::Stream {
                                    bail!("KUNAI_TRANSFER=stream: {} refused a stream", to.base());
                                }
                                let small = runs(&run, blocks, kunai_core::wire::MAX_STAGE_BLOCKS, BATCH_BYTES);
                                queue.lock().unwrap().extend(small.into_iter().map(|r| (r, false)));
                            }
                            Ok(taken)
                        })
                    } else {
                        run.iter()
                            .map(|c| Ok((*c, blocks.block(c)?.into_owned())))
                            .collect::<Result<Vec<_>>>()
                            .and_then(|body| stage_batch(to, seed, index, &body))
                            .map(|_| true)
                    };
                    moved.store(0, Ordering::Relaxed);
                    match r {
                        Err(e) => {
                            failed.lock().unwrap().get_or_insert(e);
                            return;
                        }
                        Ok(false) => {}
                        Ok(true) => {
                            let bytes = total(&run, blocks);
                            let b = done_blocks.fetch_add(run.len(), Ordering::SeqCst) + run.len();
                            let y = done_bytes.fetch_add(bytes, Ordering::SeqCst) + bytes;
                            progress(b, total_blocks, y, total_bytes);
                        }
                    }
                }
            });
        }
        drop(alive);
        // Until every sender is gone, say how far they are.
        while let Err(mpsc::RecvTimeoutError::Timeout) = over.recv_timeout(Duration::from_millis(500)) {
            let bytes = done_bytes.load(Ordering::SeqCst) + moving.iter().map(|m| m.load(Ordering::Relaxed)).sum::<u64>();
            let blocks = done_blocks.load(Ordering::SeqCst);
            if blocks < total_blocks {
                progress(blocks, total_blocks, bytes.min(total_bytes), total_bytes);
            }
        }
    });
    if let Some(e) = failed.into_inner().unwrap() {
        return Err(e.context("upload interrupted; run the same command again to resume (staged blocks are kept for a day)"));
    }
    Ok((total_blocks, total_bytes))
}

/// Refuse early, before uploading, what the pin's plan would refuse at
/// publish. `adding` is the bytes the pin lacks.
pub fn precheck(usage: &Value, files: u64, s: &Least, adding: u64) -> Result<()> {
    let plan = usage["plan"].as_str().unwrap_or("?");
    let l = &usage["limits"];
    let h = |n: u64| human(n);
    let checks: [(&str, u64, String); 3] = [
        ("file_size", s.largest, format!("its largest file is {}", h(s.largest))),
        ("files_per_version", files, format!("it has {files} files")),
        ("bytes_per_version", s.bytes, format!("it holds {}", h(s.bytes))),
    ];
    for (k, v, what) in checks {
        if let Some(max) = l[k].as_u64()
            && v > max
        {
            let allowed = if k == "files_per_version" { max.to_string() } else { h(max) };
            bail!("this version is over the {plan} plan's {k} limit: {what}, and the plan allows {allowed}");
        }
    }
    let used = usage["usage"]["bytes"].as_u64().unwrap_or(0);
    if let Some(max) = l["live_bytes_per_pin"].as_u64()
        && used + adding > max
    {
        bail!("this pin stores {} and this version adds {}; the {plan} plan allows {} per pin (live_bytes_per_pin)", h(used), h(adding), h(max));
    }
    if let (Some(max), Some(acct)) = (l["live_bytes_per_account"].as_u64(), usage["account"]["bytes"].as_u64())
        && acct + adding > max
    {
        bail!(
            "the pins of your account store {} and this version adds {}; the {plan} plan allows {} per account (live_bytes_per_account)",
            h(acct),
            h(adding),
            h(max)
        );
    }
    Ok(())
}

pub fn human(n: u64) -> String {
    const MIB: f64 = (1u64 << 20) as f64;
    const GIB: f64 = (1u64 << 30) as f64;
    const TIB: f64 = (1u64 << 40) as f64;
    let x = n as f64;
    let t = |v: f64| {
        let s = format!("{v:.1}");
        s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
    };
    if x >= TIB {
        format!("{} TiB", t(x / TIB))
    } else if x >= GIB {
        format!("{} GiB", t(x / GIB))
    } else if x >= MIB {
        format!("{} MiB", t(x / MIB))
    } else if n >= 1024 {
        format!("{} KiB", t(x / 1024.0))
    } else {
        format!("{n} bytes")
    }
}

/// The result of publishing a repository version.
#[derive(Debug, Clone, serde::Serialize)]
pub struct TreePublished {
    #[serde(flatten)]
    pub published: Published,
    pub sent: Sent,
    pub summary: Summary,
}

/// Stage what pin `index` lacks of a version, after checking its plan.
pub(crate) fn upload(inst: &Instance, seed: &Seed, index: u64, draft: &TreeDraft, progress: Progress) -> Result<Sent> {
    // A version that cannot fit is refused before anything is asked or sent.
    let usage = inst.usage(seed, Some(index))?;
    precheck(&usage, draft.summary.files, &draft.least, 0)?;
    let stock = draft.stock();
    let (need, mut sent) = missing(inst, seed, index, &draft.root.cid, &stock)?;
    let adding = total(&need, &stock);
    precheck(&usage, draft.summary.files, &draft.least, adding)?;
    let (n, bytes) = stage_all(&Declaring { to: inst, files: draft.summary.files, least: draft.least }, seed, index, &need, &stock, &usage, progress)?;
    sent.blocks = n;
    sent.bytes = bytes;
    Ok(sent)
}

/// Upload and publish one version of pin `index`.
fn send(
    inst: &Instance,
    seed: &Seed,
    index: u64,
    prev: Option<&PinState>,
    draft: &TreeDraft,
    title: Option<String>,
    progress: Progress,
) -> std::result::Result<(build::Prepared, Sent, Value), PublishError> {
    let o = |e: anyhow::Error| PublishError::Other(e);
    let sent = upload(inst, seed, index, draft, progress).map_err(o)?;
    let with = prev.map_or_else(|| Ok(inst.with.clone()), |s| inst.with_proofs(seed, index, s)).map_err(o)?;
    let p = build::prepare_publish_commit(seed, index, prev, &draft.root, title, &draft.findings, None, &with, now()).map_err(|e| o(e.into()))?;
    let answer = inst.publish(&p)?;
    Ok((p, sent, answer))
}

/// Publish a new repository pin under the next free index of this seed.
/// `build` makes the version, given the pin's root key. With
/// `account`, the pin is linked to the seed's account before the upload,
/// so the account's plan applies from the first version.
pub fn publish_tree_new(
    inst: &Instance,
    seed: &Seed,
    title: Option<String>,
    account: impl Into<crate::Linking>,
    build: &dyn Fn(&NodeKey) -> Result<TreeDraft>,
    progress: Progress,
) -> Result<TreePublished> {
    let account = account.into();
    let mut st = local_state();
    for _ in 0..64 {
        let index = st.next_index;
        st.next_index += 1;
        let pin = seed.pin_key(index).pin_id();
        if inst.pin_exists(&pin)? {
            st.skip(inst, seed);
            continue;
        }
        let draft = build(&build::root_key(seed, index, None).squeezing(!inst.plain))?;
        let linked = account.link(inst, seed, index)?;
        match send(inst, seed, index, None, &draft, title.clone(), progress) {
            Ok((p, sent, answer)) => {
                save_local_state(&st)?;
                inst.record_seq(&p.pin, p.seq);
                return Ok(TreePublished { published: published(inst, &p, &answer, linked), sent, summary: draft.summary });
            }
            Err(PublishError::Conflict(_)) => continue,
            Err(PublishError::Other(e)) => return Err(e),
        }
    }
    bail!("could not find a free pin index")
}

/// Publish a new version of a repository pin. `build` gets the pin's root
/// key and the verified current state.
pub fn update_tree(
    inst: &Instance,
    seed: &Seed,
    pin: &PinId,
    title: Option<String>,
    build: &dyn Fn(&NodeKey, &PinState) -> Result<TreeDraft>,
    progress: Progress,
) -> Result<TreePublished> {
    for _ in 0..3 {
        let index = crate::index_of(seed, pin)?;
        let (state, _, _) = fetch::latest(inst, pin, now())?;
        let draft = build(&build::root_key(seed, index, Some(&state)), &state)?;
        // Without a new title the pin keeps the one it has.
        let title = match &title {
            Some(t) => Some(t.clone()),
            None => kunai_core::verify::open_meta(&state.record, &seed.root_key(index, state.record.enc.epoch))?.title,
        };
        match send(inst, seed, index, Some(&state), &draft, title, progress) {
            Ok((p, sent, answer)) => {
                inst.record_seq(pin, p.seq);
                return Ok(TreePublished { published: published(inst, &p, &answer, false), sent, summary: draft.summary });
            }
            Err(PublishError::Conflict(_)) => continue,
            Err(PublishError::Other(e)) => return Err(e),
        }
    }
    bail!("the pin kept changing; try again")
}

/// Plan, limits and usage of the seed's account on this instance.
pub fn account(inst: &Instance, seed: &Seed) -> Result<Value> {
    inst.usage(seed, None)
}

/// Link (`claim`) or unlink (`unclaim`) one of this seed's pins and its account.
pub fn claim(inst: &Instance, seed: &Seed, pin: &PinId, op: &str) -> Result<Value> {
    let index = crate::index_of(seed, pin)?;
    inst.claim(seed, index, op)
}

/// One file of a version to build: bytes and the executable bit, or a
/// symlink's target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileNode {
    File {
        data: Vec<u8>,
        exec: bool,
    },
    /// A file that is not read into memory.
    Disk {
        path: PathBuf,
        size: u64,
        exec: bool,
    },
    Symlink(Vec<u8>),
}

impl FileNode {
    pub fn size(&self) -> u64 {
        match self {
            FileNode::File { data, .. } => data.len() as u64,
            FileNode::Disk { size, .. } => *size,
            FileNode::Symlink(t) => t.len() as u64,
        }
    }

    /// Its entry and blocks. Pieces of a file on disk are made later.
    pub fn build(&self, name: &str, key: &NodeKey) -> Result<Built> {
        use kunai_core::tree;
        let (c, b) = match self {
            FileNode::File { data, exec } => tree::build_file(name, data, *exec, key)?,
            FileNode::Symlink(t) => tree::build_symlink(name, t, key)?,
            FileNode::Disk { path, size, exec } => {
                let mut lists = HashMap::new();
                let (c, pieces) = pieces::file(name, Content::Disk(path.clone()), *size, *exec, key, &mut lists)?;
                return Ok((c, lists.into_iter().collect(), pieces));
            }
        };
        Ok((c, b, Pieces::new()))
    }
}

/// An entry, its blocks in memory, and those that are not.
pub type Built = (Child, Vec<(Cid, Vec<u8>)>, Pieces);

/// Build many files at once. Large ones, each of which is read and sealed
/// on all processors, go one after the other.
pub(crate) fn build_each<T: Sync>(list: &[T], node: impl Fn(&T) -> &FileNode + Sync, build: impl Fn(&T) -> Result<Built> + Sync) -> Vec<Result<Built>> {
    let alone = |t: &T| matches!(node(t), FileNode::Disk { size, .. } if *size > kunai_core::tree::CHUNK as u64);
    let built = crate::par::map(list, |t| if alone(t) { None } else { Some(build(t)) });
    built.into_iter().zip(list).map(|(b, t)| b.unwrap_or_else(|| build(t))).collect()
}

/// Build a whole version from paths (`a/b/c.txt`, `/`-separated) to
/// files. Every block of the version is returned; `missing` then finds
/// the ones the pin lacks.
pub fn build_files(files: &std::collections::BTreeMap<String, FileNode>, root_key: &NodeKey) -> Result<TreeDraft> {
    use kunai_core::tree;
    let mut summary = Summary::default();
    let mut list = vec![];
    for (path, node) in files {
        let segs = tree::segments(path)?;
        let last = segs.last().ok_or_else(|| anyhow!("empty path"))?;
        list.push((path.clone(), last.to_string(), node));
        summary.add(node);
    }
    let built = build_each(&list, |(_, _, f)| f, |(p, n, f)| f.build(n, &tree::path_key(root_key, p)?));
    let (mut blocks, mut pieces) = (HashMap::new(), Pieces::new());
    let mut entries = vec![];
    let mut least = Least::default();
    for ((path, _, _), b) in list.into_iter().zip(built) {
        let (c, bl, p) = b?;
        least.add(&bl, &p);
        blocks.extend(bl);
        pieces.extend(p);
        entries.push((path, c));
    }
    let root = tree::build_root(entries, root_key, &mut |(c, b)| {
        blocks.insert(c, b);
    })?;
    Ok(TreeDraft { root, blocks, pieces, summary, least, findings: vec![] })
}

/// The root directory of a version as a child entry, for `tree::apply`.
pub fn root_child(src: &mut kunai_core::tree::Fetch, root: &Cid, key: &NodeKey) -> Result<Child> {
    use kunai_core::tree;
    let node = tree::load_node(src, root, key)?;
    let (oid, size) = tree::node_summary(src, &node)?;
    Ok(kunai_core::access::root_child(*root, key.clone(), size, oid))
}

/// Publish a new version from the latest one and a list of changes
/// (`None` deletes a path). Only the changed files and the directories
/// above them are built, uploaded and checked; unchanged subtrees keep
/// their blocks.
pub fn apply_changes(
    inst: &Instance,
    seed: &Seed,
    pin: &PinId,
    title: Option<String>,
    changes: &[(String, Option<FileNode>)],
    progress: Progress,
) -> Result<TreePublished> {
    use kunai_core::tree::{self, Change};
    let mut findings: Vec<Finding> = vec![];
    for (p, f) in changes {
        if let Some(f) = f {
            findings.extend(build::findings(p, &crate::dir::scan_node(f)?));
        }
    }
    let build = |root_key: &NodeKey, state: &PinState| -> Result<TreeDraft> {
        let root = state.record.tree.ok_or_else(|| anyhow!("the latest version is not a repository"))?;
        // Read once: for the keys, and again to rebuild.
        let mut kept: HashMap<Cid, Vec<u8>> = HashMap::new();
        let mut src = |c: &Cid| match kept.entry(*c) {
            Entry::Occupied(e) => Ok(e.get().clone()),
            Entry::Vacant(e) => inst.block(c).map(|b| e.insert(b).clone()),
        };
        let old = root_child(&mut src, &root, root_key)?;
        let floors = rekey::floors(seed, crate::index_of(seed, pin)?, Some(state));
        let mut keys = tree::PathKeys::new(&old).starting_at(floors.clone());
        let (mut blocks, mut pieces) = (HashMap::new(), Pieces::new());
        let mut list = vec![];
        let mut least = Least::default();
        for (path, node) in changes {
            let name = tree::segments(path)?.last().copied().ok_or_else(|| anyhow!("empty path"))?.to_string();
            match node {
                None => list.push(Change::Delete(path.clone())),
                Some(f) => {
                    let (c, b, p) = f.build(&name, &keys.key(&mut src, path)?)?;
                    least.add(&b, &p);
                    blocks.extend(b);
                    pieces.extend(p);
                    list.push(Change::Put(path.clone(), c));
                }
            }
        }
        let (new_root, b) = tree::apply_with(&mut src, &old, &floors, list)?;
        blocks.extend(b);
        let summary = Summary { files: 0, bytes: new_root.entry.size, largest: 0 };
        Ok(TreeDraft { root: new_root, blocks, pieces, summary, least, findings: findings.clone() })
    };
    update_tree(inst, seed, pin, title, &build, progress)
}
