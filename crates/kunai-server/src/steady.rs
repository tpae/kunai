//! A block store over a network that does not always answer. Every operation
//! ends within a time limit, its retries included. After a few that failed
//! in a row, the store is taken to be away: operations fail at once instead
//! of waiting for it one after another, while one request a second looks
//! whether it is back (D302).
//!
//! Reading and writing are judged apart, so that a store that is full still
//! serves readers.

use crate::store::{LAYOUT_AT, Unavailable};
use bytes::Bytes;
use futures::stream::BoxStream;
use futures::{StreamExt, TryStreamExt};
use object_store::path::Path;
use object_store::{
    CopyOptions, Error, GetOptions, GetResult, GetResultPayload, ListResult, MultipartUpload, ObjectMeta, ObjectStore, ObjectStoreExt, PutMultipartOptions,
    PutOptions, PutPayload, PutResult, Result,
};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

/// Failures in a row after which the store is taken to be away.
const AWAY_AFTER: u32 = 3;
/// How often it is asked then.
const LOOK: Duration = Duration::from_secs(1);
/// What the look at writing writes.
const LOOK_AT: &str = "meta/answers";

/// How long an attempt of a request may take, and how many there are, for an
/// operation that may take `limit` in all: a second one still fits when the
/// first got no answer.
pub fn client(b: object_store::aws::AmazonS3Builder, limit: Duration, allow_http: bool) -> object_store::aws::AmazonS3Builder {
    let o = object_store::ClientOptions::new()
        .with_allow_http(allow_http)
        .with_connect_timeout((limit / 4).min(Duration::from_secs(5)))
        .with_timeout(limit / 2);
    let r = object_store::RetryConfig { max_retries: 2, retry_timeout: limit, ..Default::default() };
    b.with_client_options(o).with_retry(r)
}

/// For a backup, whose files are of any size: what counts is that bytes keep
/// coming. Nobody waits for it, so it tries longer.
pub fn patient(b: object_store::aws::AmazonS3Builder, allow_http: bool) -> object_store::aws::AmazonS3Builder {
    let o = object_store::ClientOptions::new()
        .with_allow_http(allow_http)
        .with_connect_timeout(Duration::from_secs(5))
        .with_read_timeout(Duration::from_secs(30))
        .with_timeout(Duration::from_secs(600));
    let r = object_store::RetryConfig { max_retries: 5, retry_timeout: Duration::from_secs(120), ..Default::default() };
    b.with_client_options(o).with_retry(r)
}

/// What a store says is no failure of the store.
fn answered<T>(r: &Result<T>) -> bool {
    match r {
        Ok(_) => true,
        Err(e) => !matches!(e, Error::Generic { .. } | Error::JoinError { .. }),
    }
}

struct Gate {
    what: &'static str,
    failed: AtomicU32,
    away: AtomicBool,
    why: Mutex<String>,
}

impl Gate {
    fn new(what: &'static str) -> Arc<Self> {
        Arc::new(Gate { what, failed: AtomicU32::new(0), away: AtomicBool::new(false), why: Mutex::default() })
    }
    fn error(&self) -> Error {
        let why = self.why.lock().unwrap_or_else(|e| e.into_inner()).clone();
        Error::Generic { store: "blocks", source: Box::new(Unavailable(why)) }
    }
}

#[derive(Clone)]
pub struct Steady {
    inner: Arc<dyn ObjectStore>,
    limit: Duration,
    read: Arc<Gate>,
    write: Arc<Gate>,
}

impl std::fmt::Debug for Steady {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.inner)
    }
}

impl std::fmt::Display for Steady {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.inner)
    }
}

impl Steady {
    pub fn new(inner: Arc<dyn ObjectStore>, limit: Duration) -> Self {
        Steady { inner, limit, read: Gate::new("reads"), write: Gate::new("writes") }
    }

    /// Whether the store answered when it was last asked.
    pub fn answers(&self) -> bool {
        !self.read.away.load(Ordering::Relaxed) && !self.write.away.load(Ordering::Relaxed)
    }

    /// `f` by `until`, unless the store is away.
    async fn by<T>(&self, g: &Arc<Gate>, until: Instant, f: impl Future<Output = Result<T>>) -> Result<T> {
        if g.away.load(Ordering::Relaxed) {
            return Err(g.error());
        }
        let r = match tokio::time::timeout_at(until, f).await {
            Ok(r) => r,
            Err(_) => {
                Err(Error::Generic { store: "blocks", source: Box::new(Unavailable(format!("the store does not answer within {} s", self.limit.as_secs_f32()))) })
            }
        };
        self.judge(g, r)
    }

    async fn soon<T>(&self, g: &Arc<Gate>, f: impl Future<Output = Result<T>>) -> Result<T> {
        self.by(g, Instant::now() + self.limit, f).await
    }

    fn judge<T>(&self, g: &Arc<Gate>, r: Result<T>) -> Result<T> {
        if answered(&r) {
            g.failed.store(0, Ordering::Relaxed);
            return r;
        }
        let Err(e) = r else { return r };
        *g.why.lock().unwrap_or_else(|e| e.into_inner()) = e.to_string();
        if g.failed.fetch_add(1, Ordering::Relaxed) + 1 >= AWAY_AFTER && !g.away.swap(true, Ordering::Relaxed) {
            tracing::error!("the block store does not answer ({}): {e}. Requests that need it are refused until it does", g.what);
            let (s, g) = (self.clone(), g.clone());
            tokio::spawn(async move { s.look(&g).await });
        }
        Err(match e {
            Error::Generic { source, .. } if source.is::<Unavailable>() => Error::Generic { store: "blocks", source },
            e => Error::Generic { store: "blocks", source: Box::new(Unavailable(e.to_string())) },
        })
    }

    /// Ask the store until it answers.
    async fn look(&self, g: &Arc<Gate>) {
        let since = Instant::now();
        let reads = Arc::ptr_eq(g, &self.read);
        loop {
            tokio::time::sleep(LOOK).await;
            let once = async {
                if reads {
                    self.inner.get(&Path::from(LAYOUT_AT)).await?.bytes().await.map(|_| ())
                } else {
                    self.inner.put(&Path::from(LOOK_AT), PutPayload::from_static(b"kunai\n")).await.map(|_| ())
                }
            };
            if tokio::time::timeout(self.limit, once).await.is_ok_and(|r| answered(&r)) {
                break;
            }
        }
        g.failed.store(0, Ordering::Relaxed);
        g.away.store(false, Ordering::Relaxed);
        tracing::warn!("the block store answers again ({}) after {} s", g.what, since.elapsed().as_secs());
    }

    /// Each item within the limit, after the one before it.
    fn each<T: Send + 'static>(&self, g: &Arc<Gate>, s: BoxStream<'static, Result<T>>, until: Option<Instant>) -> BoxStream<'static, Result<T>> {
        let (me, g) = (self.clone(), g.clone());
        futures::stream::unfold(Some(s), move |s| {
            let (me, g) = (me.clone(), g.clone());
            async move {
                let mut s = s?;
                let until = until.unwrap_or_else(|| Instant::now() + me.limit);
                // The end of the stream is an answer too.
                match me.by(&g, until, async { s.next().await.transpose() }).await {
                    Ok(None) => None,
                    Ok(Some(v)) => Some((Ok(v), Some(s))),
                    // A request that failed as a whole; one object that is
                    // not there does not end the others.
                    Err(e @ Error::Generic { .. }) => Some((Err(e), None)),
                    Err(e) => Some((Err(e), Some(s))),
                }
            }
        })
        .boxed()
    }
}

#[async_trait::async_trait]
impl ObjectStore for Steady {
    async fn put_opts(&self, at: &Path, payload: PutPayload, opts: PutOptions) -> Result<PutResult> {
        self.soon(&self.write, self.inner.put_opts(at, payload, opts)).await
    }
    async fn put_multipart_opts(&self, at: &Path, opts: PutMultipartOptions) -> Result<Box<dyn MultipartUpload>> {
        self.soon(&self.write, self.inner.put_multipart_opts(at, opts)).await
    }
    async fn get_opts(&self, at: &Path, opts: GetOptions) -> Result<GetResult> {
        let (until, head) = (Instant::now() + self.limit, opts.head);
        if head {
            return self.by(&self.read, until, self.inner.get_opts(at, opts)).await;
        }
        // The headers alone are no answer: only a body that came whole says
        // that the store is well.
        let failed = self.read.failed.load(Ordering::Relaxed);
        let mut r = self.by(&self.read, until, self.inner.get_opts(at, opts)).await?;
        self.read.failed.fetch_max(failed, Ordering::Relaxed);
        if let GetResultPayload::Stream(s) = r.payload {
            r.payload = GetResultPayload::Stream(self.whole(s, until));
        }
        Ok(r)
    }
    fn delete_stream(&self, locations: BoxStream<'static, Result<Path>>) -> BoxStream<'static, Result<Path>> {
        self.each(&self.write, self.inner.delete_stream(locations), None)
    }
    fn list(&self, prefix: Option<&Path>) -> BoxStream<'static, Result<ObjectMeta>> {
        self.each(&self.read, self.inner.list(prefix), None)
    }
    async fn list_with_delimiter(&self, prefix: Option<&Path>) -> Result<ListResult> {
        self.soon(&self.read, self.inner.list_with_delimiter(prefix)).await
    }
    async fn copy_opts(&self, from: &Path, to: &Path, opts: CopyOptions) -> Result<()> {
        self.soon(&self.write, self.inner.copy_opts(from, to, opts)).await
    }
}

impl Steady {
    /// A body, all of it by `until`. Blocks are small, so it is read whole.
    fn whole(&self, s: BoxStream<'static, Result<Bytes>>, until: Instant) -> BoxStream<'static, Result<Bytes>> {
        let me = self.clone();
        futures::stream::once(async move {
            let parts: Vec<Bytes> = me.by(&me.read, until, s.try_collect()).await?;
            Ok(match <[Bytes; 1]>::try_from(parts) {
                Ok([one]) => one,
                Err(parts) => parts.concat().into(),
            })
        })
        .boxed()
    }
}
