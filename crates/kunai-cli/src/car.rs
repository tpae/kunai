//! Fetching a version as one CAR stream (docs/http-api.md, "One-stream fetch").
//!
//! A [`Spool`] receives streams in the background, checks every block
//! against its CID as it arrives, and keeps the blocks in an unnamed
//! temporary file. The readers that verify a version (its trees, git IDs
//! and signatures) run on top of it as they do on single block requests:
//! asking for a block waits until it has arrived. A block no stream
//! brought is `None`, and the caller fetches it on its own, so a source
//! that offers no streams, or one that breaks off, costs time and nothing
//! else.

use crate::pieces::Stock;
use anyhow::{Result, anyhow, bail};
use kunai_core::car::{self, Decoder};
use kunai_core::cids::Cid;
use reqwest::blocking::{Client, Response};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

/// Streams received at once.
const PARALLEL: usize = 4;

/// Versions of a history asked for in one stream, and the CIDs in the
/// request at most: the instance takes 256 and 4096.
const TOGETHER: usize = 64;
const MAX_CIDS: usize = 4096;
/// Versions whose records are asked for in one stream.
const RECORDS: usize = 128;

/// How blocks are moved: `KUNAI_TRANSFER` is `stream` (streams or an
/// error), `per-block` (one request per block, batches for uploads), or
/// unset (streams where the other side offers them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transfer {
    Auto,
    Stream,
    PerBlock,
}

pub fn transfer() -> Result<Transfer> {
    match std::env::var("KUNAI_TRANSFER").as_deref() {
        Err(_) | Ok("" | "auto") => Ok(Transfer::Auto),
        Ok("stream") => Ok(Transfer::Stream),
        Ok("per-block") => Ok(Transfer::PerBlock),
        Ok(v) => bail!("KUNAI_TRANSFER={v}: use auto, stream or per-block"),
    }
}

/// Where streams come from.
#[derive(Clone)]
pub struct CarSource {
    base: String,
    http: Client,
    gateway: bool,
}

/// One version to fetch.
#[derive(Clone, Debug)]
pub struct Job {
    pub version: Cid,
    /// The version's root tree (or content).
    pub body: Cid,
    /// Versions of the same pin whose files the caller has already or gets
    /// from another job.
    pub have: Vec<Cid>,
}

impl CarSource {
    /// A kunai instance.
    pub fn instance(base: &str, http: Client) -> Self {
        CarSource { base: base.trim_end_matches('/').into(), http, gateway: false }
    }

    /// An IPFS gateway: `?format=car`. A gateway cannot leave out what the
    /// caller has, so it is asked only for whole versions.
    pub fn gateway(base: &str, http: Client) -> Self {
        CarSource { base: base.trim_end_matches('/').into(), http, gateway: true }
    }

    /// Ask for a stream. `None` if this source has none to offer; whatever
    /// the reason, single block requests then give the exact answer.
    fn open(&self, j: &Job) -> Result<Option<Response>> {
        let rq = if self.gateway {
            if !j.have.is_empty() {
                return Ok(None);
            }
            // From the root tree: from the version record the stream would
            // follow `prev` through the whole history.
            self.http
                .get(format!("{}/ipfs/{}?format=car&dag-scope=all", self.base, j.body))
                .header("Accept", "application/vnd.ipld.car; version=1; order=dfs; dups=n")
        } else {
            let q = j.have.first().map(|h| format!("?have={h}")).unwrap_or_default();
            self.http.get(format!("{}/api/v1/car/{}{q}", self.base, j.version)).header("Accept", car::MEDIA_TYPE)
        };
        send(rq)
    }

    /// Many versions as one stream. `None` from a gateway, and from an
    /// instance that is older or busy.
    fn ask(&self, versions: Vec<Vec<String>>, what: &str) -> Result<Option<Response>> {
        if self.gateway {
            return Ok(None);
        }
        send(
            self.http
                .post(format!("{}/api/v1/car", self.base))
                .header("Accept", car::MEDIA_TYPE)
                .json(&serde_json::json!({ "versions": versions, "send": what })),
        )
    }

    /// The records of these versions, given with their bodies, and with
    /// `bodies` those too (a root tree, not what is below it). What does not
    /// come is asked for alone by whoever needs it.
    pub fn records(&self, versions: &[[Cid; 2]], bodies: bool) -> HashMap<Cid, Vec<u8>> {
        let some: Vec<_> = versions.chunks(RECORDS).collect();
        let one = |some: &&[[Cid; 2]]| {
            let mut out = HashMap::new();
            let r = self.ask(some.iter().map(|v| vec![v[0].to_string()]).collect(), if bodies { "tops" } else { "records" });
            let Ok(Some(mut r)) = r else { return out };
            let want: HashSet<&Cid> = some.iter().flat_map(|v| &v[..if bodies { 2 } else { 1 }]).collect();
            let mut d = Decoder::new(64 << 10);
            let mut buf = vec![0u8; 256 << 10];
            // What came before a stream broke off is good: each is checked.
            while let Ok(n @ 1..) = r.read(&mut buf) {
                d.feed(&buf[..n]);
                loop {
                    match d.next_block() {
                        Ok(Some((c, b))) if want.contains(&c) => out.insert(c, b),
                        Ok(None) => break,
                        _ => return out,
                    };
                }
            }
            out
        };
        std::thread::scope(|s| {
            let running: Vec<_> = some.iter().map(|v| s.spawn(|| one(v))).collect();
            running.into_iter().filter_map(|h| h.join().ok()).flatten().collect()
        })
    }
}

/// The answer if it is a stream. The client's timeout is per read, so one
/// may take as long as it needs while bytes keep coming.
fn send(rq: reqwest::blocking::RequestBuilder) -> Result<Option<Response>> {
    let r = rq.header("Accept-Encoding", "identity").send()?;
    let is_car = r.headers().get("content-type").and_then(|v| v.to_str().ok()).is_some_and(|t| t.starts_with(car::MEDIA_TYPE));
    Ok((r.status().is_success() && is_car).then_some(r))
}

#[derive(Default)]
struct State {
    /// Where each block is in the file.
    index: HashMap<Cid, (u64, u32)>,
    end: u64,
    jobs: VecDeque<Job>,
    /// No more jobs come.
    closed: bool,
    /// Each version is asked for alone: the source does not take several.
    alone: bool,
    /// Workers still running.
    open: usize,
    stop: bool,
    failed: Option<String>,
    got: Received,
}

/// What the streams brought.
#[derive(Clone, Copy, Debug, Default)]
pub struct Received {
    pub streams: usize,
    pub blocks: usize,
    pub bytes: u64,
    /// Bytes on the wire (with framing).
    pub wire: u64,
}

struct Shared {
    file: File,
    state: Mutex<State>,
    arrived: Condvar,
    /// A job came, or none will.
    more: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The jobs of the next stream, once there are enough for one.
    fn take(&self) -> Option<Vec<Job>> {
        let mut s = self.lock();
        while !s.stop && !s.closed && s.jobs.len() < TOGETHER {
            s = self.more.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        if s.stop {
            return None;
        }
        let mut out = vec![s.jobs.pop_front()?];
        let mut cids = 1 + out[0].have.len();
        while !s.alone && out.len() < TOGETHER {
            cids += match s.jobs.front() {
                Some(j) if cids + 1 + j.have.len() <= MAX_CIDS => 1 + j.have.len(),
                _ => break,
            };
            out.extend(s.jobs.pop_front());
        }
        Some(out)
    }
}

/// Blocks arriving on streams. Dropping it stops them.
pub struct Spool {
    shared: Arc<Shared>,
    must: bool,
}

/// Counts the bytes read through it.
struct Counted<R> {
    r: R,
    n: Arc<std::sync::atomic::AtomicU64>,
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        let n = self.r.read(b)?;
        self.n.fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed);
        Ok(n)
    }
}

impl Spool {
    /// Start fetching `jobs`, keeping blocks in a file in `dir`. With
    /// `must`, a stream that fails or is not offered is an error.
    pub fn start(src: &CarSource, jobs: Vec<Job>, dir: &Path, must: bool) -> Result<Self> {
        let s = Self::with(src, PARALLEL.min(jobs.len()), dir, must)?;
        s.shared.lock().jobs = jobs.into();
        s.close();
        Ok(s)
    }

    /// The same for jobs that are still being found: each is given to
    /// [`Spool::push`], and after the last [`Spool::close`] is called.
    pub fn open(src: &CarSource, dir: &Path, must: bool) -> Result<Self> {
        Self::with(src, PARALLEL, dir, must)
    }

    pub fn push(&self, job: Job) {
        self.shared.lock().jobs.push_back(job);
        self.shared.more.notify_one();
    }

    pub fn close(&self) {
        self.shared.lock().closed = true;
        self.shared.more.notify_all();
    }

    fn with(src: &CarSource, workers: usize, dir: &Path, must: bool) -> Result<Self> {
        let file = crate::pieces::unnamed(dir)?;
        let state = Mutex::new(State { open: workers, ..Default::default() });
        let shared = Arc::new(Shared { file, state, arrived: Condvar::new(), more: Condvar::new() });
        for _ in 0..workers {
            let (shared, src) = (shared.clone(), src.clone());
            std::thread::spawn(move || {
                // Counted down even if this thread panics, so that nobody
                // waits for it without end.
                struct Done(Arc<Shared>);
                impl Drop for Done {
                    fn drop(&mut self) {
                        self.0.lock().open -= 1;
                        self.0.arrived.notify_all();
                    }
                }
                let _done = Done(shared.clone());
                while let Some(jobs) = shared.take() {
                    if jobs.len() > 1 {
                        let ask = jobs.iter().map(|j| std::iter::once(&j.version).chain(&j.have).map(Cid::to_string).collect()).collect();
                        if let Ok(Some(r)) = src.ask(ask, "all") {
                            if let Err(e) = receive(&shared, &jobs, r, false) {
                                shared.lock().failed.get_or_insert(format!("stream of {} versions: {e:#}", jobs.len()));
                            }
                            continue;
                        }
                        shared.lock().alone = true;
                    }
                    for job in &jobs {
                        if shared.lock().stop {
                            return;
                        }
                        let r = match src.open(job) {
                            Ok(Some(r)) => receive(&shared, std::slice::from_ref(job), r, src.gateway),
                            Ok(None) => Err(anyhow!("not offered by {}", src.base)),
                            Err(e) => Err(e),
                        };
                        if let Err(e) = r {
                            shared.lock().failed.get_or_insert(format!("stream of version {}: {e:#}", job.version));
                        }
                    }
                }
            });
        }
        Ok(Spool { shared, must })
    }

    /// A block, once it has arrived; `None` when every stream has ended
    /// without it.
    pub fn block(&self, cid: &Cid) -> Result<Option<Vec<u8>>> {
        let (at, len) = {
            let mut s = self.shared.lock();
            loop {
                if let Some(x) = s.index.get(cid) {
                    break *x;
                }
                if s.open == 0 {
                    if let (true, Some(e)) = (self.must, &s.failed) {
                        bail!("KUNAI_TRANSFER=stream: {e}");
                    }
                    return Ok(None);
                }
                s = self.shared.arrived.wait(s).unwrap_or_else(|e| e.into_inner());
            }
        };
        let mut b = vec![0; len as usize];
        self.shared.file.read_exact_at(&mut b, at)?;
        Ok(Some(b))
    }

    pub fn received(&self) -> Received {
        self.shared.lock().got
    }

    /// Whether no stream is running and none is left to start.
    pub fn ended(&self) -> bool {
        self.shared.lock().open == 0
    }

    /// Why a stream failed or was not offered, if one was.
    pub fn failed(&self) -> Option<String> {
        self.shared.lock().failed.clone()
    }
}

impl Drop for Spool {
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.more.notify_all();
    }
}

/// Read one stream to its end. Only blocks that belong to the versions are
/// taken: a record that was asked for, its body after it, and else what is
/// linked from a block before it, so a source cannot fill the disk.
fn receive(shared: &Shared, jobs: &[Job], r: Response, gateway: bool) -> Result<()> {
    let coding = r.headers().get("content-encoding").and_then(|v| v.to_str().ok()).unwrap_or("identity").to_string();
    let wire = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let mut r = Counted { r, n: wire.clone() };
    if !matches!(coding.as_str(), "identity" | "") {
        bail!("unknown content encoding {coding:?}");
    }
    let mut d = Decoder::new(64 << 10);
    let bodies: HashMap<Cid, Cid> = jobs.iter().map(|j| (j.version, j.body)).collect();
    let mut expected: HashSet<Cid> = jobs.iter().map(|j| if gateway { j.body } else { j.version }).collect();
    let mut taken: HashSet<Cid> = HashSet::new();
    let mut again = 0u64;
    let mut buf = vec![0u8; 256 << 10];
    shared.lock().got.streams += 1;
    let mut counted = 0;
    let res = (|| -> Result<()> {
        loop {
            let n = r.read(&mut buf)?;
            if n == 0 {
                d.finish()?;
                return Ok(());
            }
            d.feed(&buf[..n]);
            while let Some((cid, bytes)) = d.next_block()? {
                if !expected.contains(&cid) {
                    bail!("block {cid} is not part of the version");
                }
                if !taken.insert(cid) {
                    again += bytes.len() as u64 + 40;
                    if again > 64 << 20 {
                        bail!("the same blocks over and over");
                    }
                    continue;
                }
                if let Some(body) = bodies.get(&cid) {
                    expected.insert(*body);
                } else {
                    expected.extend(car::links(&cid, &bytes)?.into_vec());
                }
                let mut s = shared.lock();
                if s.stop {
                    return Ok(());
                }
                let w = wire.load(std::sync::atomic::Ordering::Relaxed);
                s.got.wire += w - counted;
                counted = w;
                if !s.index.contains_key(&cid) {
                    let at = s.end;
                    s.end += bytes.len() as u64;
                    // Written before it is announced.
                    drop(s);
                    shared.file.write_all_at(&bytes, at)?;
                    s = shared.lock();
                    s.got.blocks += 1;
                    s.got.bytes += bytes.len() as u64;
                    s.index.insert(cid, (at, bytes.len() as u32));
                    drop(s);
                    shared.arrived.notify_all();
                }
            }
        }
    })();
    shared.lock().got.wire += wire.load(std::sync::atomic::Ordering::Relaxed) - counted;
    res
}

/// A CAR stream of `cids` for `POST /api/v1/stage/car`, whose header names
/// every block in it, in order: what the signed command covers.
pub fn encode(cids: &[Cid], blocks: &dyn Stock) -> Result<Vec<u8>> {
    let head = car::header(cids);
    let size: usize = cids.iter().filter_map(|c| blocks.size(c)).map(|n| n + 40).sum::<usize>() + head.len();
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(&head);
    for c in cids {
        car::put_block(&mut out, c, &blocks.block(c)?);
    }
    Ok(out)
}
