//! Fetching a version as one CAR stream (SPEC "One-stream fetch").
//!
//! A [`Spool`] receives streams in the background, checks every block
//! against its CID as it arrives, and keeps the blocks in an unnamed
//! temporary file. The readers that verify a version (its trees, git IDs
//! and signatures) run on top of it as they do on single block requests:
//! asking for a block waits until it has arrived. A block no stream
//! brought is `None`, and the caller fetches it on its own, so a source
//! that offers no streams, or one that breaks off, costs time and nothing
//! else.

use anyhow::{Context, Result, anyhow, bail};
use kunai_core::car::{self, Decoder};
use kunai_core::cids::Cid;
use reqwest::blocking::{Client, Response};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

/// Streams received at once.
const PARALLEL: usize = 4;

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
#[derive(Clone, Copy, Debug)]
pub struct Job {
    pub version: Cid,
    /// The version's root tree (or content).
    pub body: Cid,
    /// A version of the same pin whose files the caller has already.
    pub have: Option<Cid>,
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
            if j.have.is_some() {
                return Ok(None);
            }
            // From the root tree: from the version record the stream would
            // follow `prev` through the whole history.
            self.http
                .get(format!("{}/ipfs/{}?format=car&dag-scope=all", self.base, j.body))
                .header("Accept", "application/vnd.ipld.car; version=1; order=dfs; dups=n")
        } else {
            let q = j.have.map(|h| format!("?have={h}")).unwrap_or_default();
            self.http.get(format!("{}/v/{}/car{q}", self.base, j.version)).header("Accept", car::MEDIA_TYPE)
        };
        // The client's timeout is per read here, so a stream may take as
        // long as it needs while bytes keep coming.
        let r = rq.header("Accept-Encoding", "zstd").send()?;
        let is_car = r.headers().get("content-type").and_then(|v| v.to_str().ok()).is_some_and(|t| t.starts_with(car::MEDIA_TYPE));
        Ok((r.status().is_success() && is_car).then_some(r))
    }
}

#[derive(Default)]
struct State {
    /// Where each block is in the file.
    index: HashMap<Cid, (u64, u32)>,
    end: u64,
    jobs: VecDeque<Job>,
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
    /// Bytes on the wire (compressed, with framing).
    pub wire: u64,
}

struct Shared {
    file: File,
    state: Mutex<State>,
    arrived: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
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
        let path = dir.join(format!("tmp-kunai-{}-{}.blocks", std::process::id(), kunai_core::util::b64url(&kunai_core::keys::random_bytes::<9>())));
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .with_context(|| format!("creating {}", path.display()))?;
        // Unnamed from here on: nothing is left behind however this ends.
        std::fs::remove_file(&path)?;
        let workers = PARALLEL.min(jobs.len());
        let shared = Arc::new(Shared { file, state: Mutex::new(State { jobs: jobs.into(), open: workers, ..Default::default() }), arrived: Condvar::new() });
        for _ in 0..workers {
            let (shared, src) = (shared.clone(), src.clone());
            std::thread::spawn(move || {
                // Counted down even if this thread panics, so that nobody
                // waits for it forever.
                struct Done(Arc<Shared>);
                impl Drop for Done {
                    fn drop(&mut self) {
                        self.0.lock().open -= 1;
                        self.0.arrived.notify_all();
                    }
                }
                let _done = Done(shared.clone());
                loop {
                    let job = {
                        let mut s = shared.lock();
                        if s.stop {
                            return;
                        }
                        match s.jobs.pop_front() {
                            Some(j) => j,
                            None => return,
                        }
                    };
                    let r = match src.open(&job) {
                        Ok(Some(r)) => receive(&shared, &job, r, src.gateway),
                        Ok(None) => Err(anyhow!("not offered by {}", src.base)),
                        Err(e) => Err(e),
                    };
                    if let Err(e) = r {
                        shared.lock().failed.get_or_insert(format!("stream of version {}: {e:#}", job.version));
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

    /// Why a stream failed or was not offered, if one was.
    pub fn failed(&self) -> Option<String> {
        self.shared.lock().failed.clone()
    }
}

impl Drop for Spool {
    fn drop(&mut self) {
        self.shared.lock().stop = true;
    }
}

/// Read one stream to its end. Only blocks that belong to the version are
/// taken: the first is the one asked for, and each other one must be
/// linked from a block before it, so a source cannot fill the disk.
fn receive(shared: &Shared, job: &Job, r: Response, gateway: bool) -> Result<()> {
    let coding = r.headers().get("content-encoding").and_then(|v| v.to_str().ok()).unwrap_or("identity").to_string();
    let wire = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let r = Counted { r, n: wire.clone() };
    let mut r: Box<dyn Read> = match coding.as_str() {
        "identity" | "" => Box::new(r),
        "zstd" => Box::new(zstd::stream::read::Decoder::new(r)?),
        c => bail!("unknown content encoding {c:?}"),
    };
    let mut d = Decoder::new(64 << 10);
    let mut expected: HashSet<Cid> = HashSet::from([if gateway { job.body } else { job.version }]);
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
                if cid == job.version {
                    expected.insert(job.body);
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
pub fn encode(cids: &[Cid], blocks: &HashMap<Cid, Vec<u8>>, compress: bool) -> Result<Vec<u8>> {
    use std::io::Write;
    let head = car::header(cids);
    let mut section = Vec::new();
    let mut each = |out: &mut dyn Write| -> Result<()> {
        out.write_all(&head)?;
        for c in cids {
            section.clear();
            car::put_block(&mut section, c, blocks.get(c).ok_or_else(|| anyhow!("block {c} is not here"))?);
            out.write_all(&section)?;
        }
        Ok(())
    };
    let size: usize = cids.iter().filter_map(|c| blocks.get(c)).map(|b| b.len() + 40).sum::<usize>() + head.len();
    if !compress {
        let mut out = Vec::with_capacity(size);
        each(&mut out)?;
        return Ok(out);
    }
    let mut z = zstd::stream::write::Encoder::new(Vec::with_capacity(size / 3), 1)?;
    each(&mut z)?;
    Ok(z.finish()?)
}
