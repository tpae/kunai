//! The block store, the only copy of content: R2 (or any S3-compatible
//! store) or local disk, through `object_store`. An object's name is the path
//! an IPFS client asks a gateway for, `ipfs/<cid>` or `ipns/<pin id>`, and it
//! carries the headers of the answer, so that a CDN or the store's own public
//! address can serve it with no kunai server in the path (D200). Tombstones
//! under `removed/` are for `reindex` and are not public.

use crate::config::Config;
use anyhow::{Context, Result, bail};
use bytes::Bytes;
use futures::{StreamExt, TryStreamExt};
use object_store::path::Path;
use object_store::{Attribute, Attributes, ObjectStore, ObjectStoreExt, PutOptions, PutPayload};
use std::sync::Arc;

pub const RAW: &str = "application/vnd.ipld.raw";
pub const IPNS_RECORD: &str = "application/vnd.ipfs.ipns-record";
/// A block never changes.
pub const IMMUTABLE: &str = "public, max-age=31536000, immutable";
/// The CID of nothing: the hash is the content itself. IPFS clients ask an
/// address for it to see whether a gateway answers there.
pub const PROBE: &str = "bafkqaaa";

/// How long a pin's record may be cached: the time it gives itself.
pub fn record_cache(record: &[u8]) -> String {
    let ttl = kunai_core::ipns::IpnsRecord::decode(record).ok().and_then(|r| r.signed_ttl()).unwrap_or(60);
    format!("public, max-age={}", ttl.min(86_400))
}

/// Where the store says how it is laid out, and what this kunai writes.
/// 1: `ipfs/`, `ipns/` and `removed/<pin>/<n>`. 2: a pin that was removed as a
/// whole has `removed/<pin>/all`, and a tombstone says whether the instance
/// removed it (see `layout`). 3: there can be packs of small blocks under
/// `packs/` (see `packs`), which only an index that knows of them finds.
pub const LAYOUT_AT: &str = "meta/layout";
pub const LAYOUT: u32 = 3;

/// A removal, as the store remembers it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Tombstone {
    pub pin: String,
    /// `None`: the whole pin.
    pub n: Option<u64>,
    pub by_instance: bool,
}

impl Tombstone {
    pub fn path(&self) -> String {
        format!("removed/{}/{}", self.pin, self.n.map_or("all".into(), |n| n.to_string()))
    }
    pub fn parse(path: &str, size: u64) -> Option<Self> {
        let mut p = path.rsplit('/');
        let (n, pin) = (p.next()?, p.next()?);
        let n = if n == "all" { None } else { Some(n.parse().ok()?) };
        Some(Tombstone { pin: pin.to_string(), n, by_instance: size > 0 })
    }
}

#[derive(Clone)]
pub struct Store {
    pub(crate) objects: Arc<dyn ObjectStore>,
    pub(crate) packs: crate::packs::Packs,
    pub counters: Arc<Counters>,
    /// The store keeps response headers with an object. (Local disk has
    /// nowhere to put them; there the server is the only way in.)
    headers: bool,
    /// The folder of a store on local disk.
    dir: Option<std::path::PathBuf>,
    /// Its changes are written through (KUNAI_STORE_FSYNC).
    fsync: bool,
    /// Writes its small files, where they are written through.
    together: Option<crate::together::Together>,
    /// The store has said once that it is kunai's: `meta/layout` was there.
    /// From then on it must be (see [`Store::present`]).
    known: Arc<std::sync::atomic::AtomicBool>,
    /// When it last was, for a store that is asked over a network.
    seen_at: Arc<std::sync::Mutex<Option<std::time::Instant>>>,
    /// What stands between here and a store over a network.
    steady: Option<crate::steady::Steady>,
}

/// The block store as a whole does not answer, or is not the one it was: its
/// directory was moved, its disk is not mounted, its bucket is gone. Readers
/// get a 503 for this and never the 404 of a block that does not exist (D289).
#[derive(Debug, thiserror::Error)]
#[error("the block store is not available: {0}")]
pub struct Unavailable(pub String);

/// How long a store over a network is taken to be there after it was.
const SEEN: std::time::Duration = std::time::Duration::from_secs(10);

/// Block reads, writes and deletes since start, for tests that check an
/// operation's cost follows the change and not the repository.
#[derive(Default)]
pub struct Counters {
    pub reads: std::sync::atomic::AtomicU64,
    pub writes: std::sync::atomic::AtomicU64,
    pub deletes: std::sync::atomic::AtomicU64,
    /// Times a pack was read, whole or in part: a round trip to the store.
    pub pack_reads: std::sync::atomic::AtomicU64,
    /// Operations the store failed, by kind.
    pub errors: crate::stats::Named,
}

/// Records of one publish on their way to the store at once. A push of a long
/// history has one for each version, and each is a round trip.
const RECORDS: usize = 64;

/// The kinds of `Counters::errors`.
pub const OPERATIONS: [&str; 4] = ["read", "write", "delete", "list"];

impl Counters {
    /// (reads, writes, deletes)
    pub fn get(&self) -> (u64, u64, u64) {
        use std::sync::atomic::Ordering::SeqCst;
        (self.reads.load(SeqCst), self.writes.load(SeqCst), self.deletes.load(SeqCst))
    }
}

/// Write a folder itself to the disk: the names in it. A folder that is not
/// there has none.
pub fn sync_dir(d: &std::path::Path) -> std::io::Result<()> {
    match std::fs::File::open(d) {
        Ok(f) => f.sync_all(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn bump(c: &std::sync::atomic::AtomicU64) {
    c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

impl Store {
    pub fn open(cfg: &Config) -> Result<Self> {
        let dir = (cfg.blockstore == "local").then(|| std::path::Path::new(&cfg.data).join("store"));
        let mut steady = None;
        let s: Arc<dyn ObjectStore> = match cfg.blockstore.as_str() {
            "local" => {
                let dir = std::path::Path::new(&cfg.data).join("store");
                std::fs::create_dir_all(&dir)?;
                // The index is written through to the disk; a block it names
                // must not be behind it when the power goes (D252).
                Arc::new(object_store::local::LocalFileSystem::new_with_prefix(dir)?.with_fsync(cfg.store_fsync))
            }
            "s3" => {
                let mut b =
                    object_store::aws::AmazonS3Builder::from_env().with_bucket_name(cfg.s3_bucket.clone().context("KUNAI_S3_BUCKET is required for s3")?);
                if let Some(e) = &cfg.s3_endpoint {
                    b = b.with_endpoint(e);
                }
                let limit = std::time::Duration::from_secs(cfg.store_timeout_secs);
                // A store on the same machine or network has no TLS.
                b = crate::steady::client(b, limit, cfg.s3_endpoint.as_ref().is_some_and(|e| e.starts_with("http://")));
                let s = crate::steady::Steady::new(Arc::new(b.build()?), limit);
                steady = Some(s.clone());
                Arc::new(s)
            }
            other => bail!("unknown block store {other}"),
        };
        let together = if dir.is_some() && cfg.store_fsync { Some(crate::together::Together::start()?) } else { None };
        Ok(Store {
            together,
            objects: s,
            packs: crate::packs::Packs::new(cfg.packs()),
            counters: Default::default(),
            headers: cfg.blockstore == "s3",
            dir,
            fsync: cfg.store_fsync,
            known: Default::default(),
            seen_at: Default::default(),
            steady,
        })
    }

    /// Whether the store answered when it was last asked. One on local disk
    /// always does.
    pub fn answers(&self) -> bool {
        self.steady.as_ref().is_none_or(|s| s.answers())
    }

    /// Count an operation that failed. Not finding something is no failure.
    pub(crate) fn seen<T>(&self, op: &'static str, r: object_store::Result<T>) -> object_store::Result<T> {
        if let Err(e) = &r
            && !matches!(e, object_store::Error::NotFound { .. })
        {
            self.counters.errors.add(op);
        }
        r
    }

    /// From now on an answer of "not found" is checked against the store's own
    /// mark. Called once the store has it.
    pub fn is_known(&self) {
        self.known.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether the store is there at all. Something that is not found is
    /// missing only in a store that is. Costs a look at one file, or, in a
    /// store over a network, a request now and then.
    async fn present(&self) -> Result<()> {
        if !self.known.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(());
        }
        let why = match &self.dir {
            Some(d) => match std::fs::symlink_metadata(d.join(LAYOUT_AT)) {
                Ok(_) => return Ok(()),
                Err(e) => format!("{} cannot be read ({e}). Is its disk mounted?", d.join(LAYOUT_AT).display()),
            },
            None => {
                let recent = |t: std::time::Instant| t.elapsed() < SEEN;
                if self.seen_at.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(recent) {
                    return Ok(());
                }
                match self.objects.head(&Path::from(LAYOUT_AT)).await {
                    Ok(_) => {
                        *self.seen_at.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
                        return Ok(());
                    }
                    Err(e) => format!("{LAYOUT_AT} cannot be read: {e}"),
                }
            }
        };
        Err(Unavailable(why).into())
    }

    /// [`Store::present`], counted as a failure of `op` and logged.
    pub(crate) async fn or_gone(&self, op: &'static str) -> Result<()> {
        let r = self.present().await;
        if let Err(e) = &r {
            self.counters.errors.add(op);
            tracing::error!("{e}");
        }
        r
    }

    pub(crate) fn block_path(cid: &str) -> Path {
        Path::from(format!("ipfs/{cid}"))
    }
    fn ipns_path(pin: &str) -> Path {
        Path::from(format!("ipns/{pin}"))
    }

    fn options(&self, kind: &'static str, cache: String, file: String) -> PutOptions {
        if !self.headers {
            return PutOptions::default();
        }
        let a: [(Attribute, object_store::AttributeValue); 3] = [
            (Attribute::ContentType, kind.into()),
            (Attribute::CacheControl, cache.into()),
            (Attribute::ContentDisposition, format!("attachment; filename=\"{file}\"").into()),
        ];
        PutOptions { attributes: Attributes::from_iter(a), ..Default::default() }
    }

    /// The version of the store's layout: `meta/layout` says it. A store from
    /// before there was such an object is version 1, and an empty one has the
    /// newest. Refuses, by name, a store that this kunai cannot read.
    pub async fn layout(&self) -> Result<u32> {
        match self.objects.get(&Path::from(LAYOUT_AT)).await {
            Ok(r) => {
                let b = r.bytes().await?;
                let v = std::str::from_utf8(&b).ok().and_then(|t| t.trim().parse().ok());
                let v: u32 = v.with_context(|| format!("the block store's {LAYOUT_AT} does not hold a number"))?;
                if v > LAYOUT {
                    bail!("the block store has layout {v}, made by a newer kunai; this kunai-server knows up to {LAYOUT}");
                }
                return Ok(v);
            }
            Err(object_store::Error::NotFound { .. }) => {}
            Err(e) => return Err(e.into()),
        }
        if self.objects.list(Some(&Path::from("blocks"))).try_next().await?.is_some() {
            bail!(
                "the block store has objects under blocks/, made by an older kunai. This one keeps blocks under ipfs/ and does not \
                 convert a store: start with an empty store and an empty KUNAI_DATA directory, and publish again"
            );
        }
        let any = self.objects.list(None).try_next().await?.is_some();
        Ok(if any { 1 } else { 0 })
    }

    /// Say which layout the store has now.
    pub async fn set_layout(&self, v: u32) -> Result<()> {
        self.objects.put(&Path::from(LAYOUT_AT), PutPayload::from(format!("{v}\n").into_bytes())).await?;
        Ok(())
    }

    /// Put the probe object. Called when the store is new.
    pub async fn put_probe(&self) -> Result<()> {
        let probe = Self::block_path(PROBE);
        if let Err(object_store::Error::NotFound { .. }) = self.objects.head(&probe).await {
            self.objects.put_opts(&probe, PutPayload::new(), self.options(RAW, IMMUTABLE.into(), format!("{PROBE}.bin"))).await?;
        }
        Ok(())
    }

    /// Write, read and delete an object, for `check`.
    pub async fn probe(&self) -> Result<()> {
        let at = Path::from("meta/check");
        let said = format!("kunai-server check, process {}\n", std::process::id()).into_bytes();
        self.objects.put(&at, PutPayload::from(said.clone())).await.context("cannot write")?;
        let back = self.objects.get(&at).await.context("cannot read")?.bytes().await.context("cannot read")?;
        self.objects.delete(&at).await.context("cannot delete")?;
        if back != said {
            bail!("does not give back what was written");
        }
        self.objects.list(Some(&Path::from("ipns"))).try_next().await.context("cannot list")?;
        Ok(())
    }

    /// The store as the server of this configuration sees it: with the packs
    /// that its index knows.
    #[doc(hidden)]
    pub fn open_for_tests(cfg: &Config) -> Result<Self> {
        let s = Self::open(cfg)?;
        s.use_index(&crate::db::Db::open(&format!("{}/kunai.db", cfg.data))?)?;
        Ok(s)
    }

    #[doc(hidden)]
    pub async fn put_raw_for_tests(&self, name: &str, bytes: impl Into<Bytes>) -> Result<()> {
        self.objects.put(&Path::from(name), PutPayload::from_bytes(bytes.into())).await?;
        Ok(())
    }

    pub async fn put_block(&self, cid: &str, bytes: &[u8]) -> Result<()> {
        self.put(cid, Bytes::copy_from_slice(bytes)).await
    }

    async fn put(&self, cid: &str, bytes: Bytes) -> Result<()> {
        bump(&self.counters.writes);
        self.for_writing().await?;
        let o = self.options(RAW, IMMUTABLE.into(), format!("{cid}.bin"));
        self.write(Self::block_path(cid), bytes, o).await
    }

    async fn write(&self, at: Path, bytes: Bytes, o: PutOptions) -> Result<()> {
        if let (Some(t), Some(d), true) = (&self.together, &self.dir, bytes.len() <= crate::together::SMALL) {
            match t.write(vec![(d.join(at.as_ref()), bytes.clone())], None).await {
                Ok(()) => return Ok(()),
                // The first file of its folder: object_store makes that.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    self.counters.errors.add("write");
                    return Err(anyhow::Error::new(e).context(format!("writing {at}")));
                }
            }
        }
        self.seen("write", self.objects.put_opts(&at, PutPayload::from(bytes), o).await)?;
        Ok(())
    }

    /// A store on local disk makes the directories it needs, and would so
    /// begin a new store where the old one is not mounted.
    pub(crate) async fn for_writing(&self) -> Result<()> {
        if self.dir.is_some() { self.or_gone("write").await } else { Ok(()) }
    }

    /// Files were deleted from a folder of a store on local disk: make that
    /// last. Else a power cut brings them back when the index has forgotten
    /// that they were to go. (object_store does this for writes alone.)
    pub(crate) async fn deleted_from(&self, folder: &'static str) -> Result<()> {
        if let (Some(d), true) = (&self.dir, self.fsync) {
            let d = d.join(folder);
            tokio::task::spawn_blocking(move || sync_dir(&d)).await??;
        }
        Ok(())
    }

    /// Several blocks, a few at a time; small ones together, where that is on.
    pub async fn put_blocks(&self, blocks: Vec<(kunai_core::cids::Cid, Bytes)>) -> Result<()> {
        let (small, own) = self.split(blocks);
        futures::try_join!(self.put_packed(small), self.put_alone(own))?;
        Ok(())
    }

    async fn put_alone(&self, blocks: Vec<(kunai_core::cids::Cid, Bytes)>) -> Result<()> {
        futures::stream::iter(blocks)
            .map(|(c, b)| {
                let s = self.clone();
                async move { s.put(&c.to_string(), b).await }
            })
            .buffer_unordered(if self.together.is_some() { 64 } else { 16 })
            .try_collect()
            .await
    }

    pub async fn get_block(&self, cid: &str) -> Result<Option<Bytes>> {
        self.get(cid, false).await
    }

    /// A block whose neighbours will be asked for next, as when a version is
    /// read from its root down.
    pub async fn get_block_near(&self, cid: &str) -> Result<Option<Bytes>> {
        self.get(cid, true).await
    }

    async fn get(&self, cid: &str, near: bool) -> Result<Option<Bytes>> {
        bump(&self.counters.reads);
        if let Some(b) = self.get_packed(cid, near).await? {
            return Ok(Some(b));
        }
        match self.seen("read", self.objects.get(&Self::block_path(cid)).await) {
            Ok(r) => Ok(Some(self.seen("read", r.bytes().await)?)),
            Err(object_store::Error::NotFound { .. }) => self.or_gone("read").await.map(|()| None),
            Err(e) => Err(e.into()),
        }
    }

    /// Whether blocks are files here, and [`Store::block_here`] can be used.
    pub fn is_here(&self) -> bool {
        self.dir.is_some()
    }

    /// A block of a store on local disk, read on this thread: for a stream,
    /// which has a thread of its own. Going to another thread for each costs
    /// ten times the read.
    pub fn block_here(&self, cid: &kunai_core::cids::Cid) -> Result<Option<Bytes>> {
        bump(&self.counters.reads);
        let dir = self.dir.as_ref().context("the block store is not on this disk")?;
        // A pack can be written again between the look and the read.
        for _ in 0..3 {
            use std::os::unix::fs::FileExt;
            let Some(at) = self.packed(&cid.to_string())? else { break };
            let mut b = vec![0; at.len as usize];
            match std::fs::File::open(dir.join("packs").join(&at.pack)).and_then(|f| f.read_exact_at(&mut b, at.from)) {
                Ok(()) => return Ok(Some(b.into())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        match std::fs::read(dir.join("ipfs").join(cid.to_string())) {
            Ok(b) => Ok(Some(b.into())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => match std::fs::symlink_metadata(dir.join(LAYOUT_AT)) {
                Err(e) if self.known.load(std::sync::atomic::Ordering::Relaxed) => {
                    self.counters.errors.add("read");
                    Err(Unavailable(format!("{}: {e}", dir.join(LAYOUT_AT).display())).into())
                }
                _ => Ok(None),
            },
            Err(e) => {
                self.counters.errors.add("read");
                Err(e.into())
            }
        }
    }

    /// A block's size, without reading it.
    pub async fn block_size(&self, cid: &str) -> Result<Option<u64>> {
        if let Some(n) = self.packed_size(cid).await? {
            return Ok(Some(n));
        }
        match self.seen("read", self.objects.head(&Self::block_path(cid)).await) {
            Ok(m) => Ok(Some(m.size)),
            Err(object_store::Error::NotFound { .. }) => self.or_gone("read").await.map(|()| None),
            Err(e) => Err(e.into()),
        }
    }

    pub async fn delete_block(&self, cid: &str) -> Result<()> {
        match self.delete_blocks(&[cid.to_string()]).await.pop() {
            Some((_, e)) => Err(e),
            None => Ok(()),
        }
    }

    /// Delete blocks, many in one request where the store can (S3 takes a
    /// thousand). A block that was not there counts as deleted. Returns
    /// those that could not be, each with the reason.
    pub async fn delete_blocks(&self, cids: &[String]) -> Vec<(String, anyhow::Error)> {
        self.counters.deletes.fetch_add(cids.len() as u64, std::sync::atomic::Ordering::SeqCst);
        if let Err(e) = self.delete_packed(cids).await {
            return cids.iter().map(|c| (c.clone(), anyhow::anyhow!("taking it out of its pack: {e:#}"))).collect();
        }
        // Results come in the order of the paths.
        let r: Vec<anyhow::Result<()>> = if let Some(d) = &self.dir {
            // One thread for all: each of its own would wait for the others,
            // and for those who write, at the folder's lock.
            let paths: Vec<_> = cids.iter().map(|c| d.join(Self::block_path(c).as_ref())).collect();
            let gone = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
            let each = move |p| std::fs::remove_file(p).or_else(|e| if gone(&e) { Ok(()) } else { Err(e.into()) });
            tokio::task::spawn_blocking(move || paths.into_iter().map(each).collect()).await.unwrap_or_default()
        } else {
            let paths: Vec<_> = cids.iter().map(|c| Ok(Self::block_path(c))).collect();
            let r = self.objects.delete_stream(futures::stream::iter(paths).boxed());
            r.map(|r| r.map(drop).or_else(|e| if matches!(e, object_store::Error::NotFound { .. }) { Ok(()) } else { Err(e.into()) })).collect().await
        };
        let mut failed: Vec<(String, anyhow::Error)> = vec![];
        let mut answered = 0;
        for (cid, r) in cids.iter().zip(r) {
            answered += 1;
            if let Err(e) = r {
                failed.push((cid.clone(), e));
            }
        }
        // A request that failed as a whole ends the stream early.
        for _ in &failed {
            self.counters.errors.add("delete");
        }
        if let Err(e) = self.deleted_from("ipfs").await {
            return cids.iter().map(|c| (c.clone(), anyhow::anyhow!("flushing the store's folder: {e}"))).collect();
        }
        failed.extend(cids.iter().skip(answered).map(|c| (c.clone(), anyhow::anyhow!("the store did not answer for it"))));
        failed
    }

    pub async fn put_ipns(&self, pin: &str, record: &[u8]) -> Result<()> {
        self.for_writing().await?;
        let o = self.options(IPNS_RECORD, record_cache(record), format!("{pin}.ipns-record"));
        self.write(Self::ipns_path(pin), Bytes::copy_from_slice(record), o).await
    }

    /// What a publish stores: blocks, and then the record that leads to them.
    /// Small files on local disk go in one round, the record last.
    pub async fn put_published(&self, blocks: Vec<(String, Bytes)>, pin: &str, record: &[u8]) -> Result<()> {
        if let (Some(t), Some(d), true) = (&self.together, &self.dir, blocks.iter().all(|b| b.1.len() <= crate::together::SMALL)) {
            self.for_writing().await?;
            let files = blocks.iter().map(|(c, b)| (d.join(Self::block_path(c).as_ref()), b.clone())).collect();
            match t.write(files, Some((d.join(Self::ipns_path(pin).as_ref()), Bytes::copy_from_slice(record)))).await {
                Ok(()) => {
                    blocks.iter().for_each(|_| bump(&self.counters.writes));
                    return Ok(());
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {} // a folder's first file
                Err(e) => {
                    self.counters.errors.add("write");
                    return Err(anyhow::Error::new(e).context(format!("writing what {pin} publishes")));
                }
            }
        }
        futures::stream::iter(blocks).map(Ok).try_for_each_concurrent(RECORDS, |(c, b)| async move { self.put(&c, b).await }).await?;
        self.put_ipns(pin, record).await
    }

    pub async fn get_ipns(&self, pin: &str) -> Result<Option<Bytes>> {
        match self.seen("read", self.objects.get(&Self::ipns_path(pin)).await) {
            Ok(r) => Ok(Some(self.seen("read", r.bytes().await)?)),
            Err(object_store::Error::NotFound { .. }) => self.or_gone("read").await.map(|()| None),
            Err(e) => Err(e.into()),
        }
    }

    /// The pins that have an IPNS record.
    pub async fn list_ipns_names(&self) -> Result<Vec<String>> {
        let at = Path::from("ipns");
        self.objects.list(Some(&at)).map(|m| Ok(m?.location.filename().unwrap_or_default().to_string())).try_collect().await
    }

    pub async fn delete_ipns(&self, pin: &str) -> Result<()> {
        match self.seen("delete", self.objects.delete(&Self::ipns_path(pin)).await) {
            Ok(()) | Err(object_store::Error::NotFound { .. }) => self.deleted_from("ipns").await,
            Err(e) => Err(e.into()),
        }
    }

    /// Every stored IPNS record, for rebuilding the index.
    pub async fn list_ipns(&self) -> Result<Vec<(String, Bytes)>> {
        let metas: Vec<_> = self.objects.list(Some(&Path::from("ipns"))).try_collect().await?;
        let mut out = Vec::new();
        for m in metas {
            let name = m.location.filename().unwrap_or_default().to_string();
            out.push((name, self.objects.get(&m.location).await?.bytes().await?));
        }
        Ok(out)
    }

    /// A marker that a version of `pin` was removed, or the whole pin (`n` is
    /// `None`), and by whom. The block store is the source `reindex` rebuilds
    /// from, and a removed version's content can still be present when another
    /// version or pin shares it, so the removal itself is recorded.
    pub async fn put_tombstone(&self, t: &Tombstone) -> Result<()> {
        self.for_writing().await?;
        let bytes: &'static [u8] = if t.by_instance { b"instance" } else { b"" };
        self.seen("write", self.objects.put(&Path::from(t.path()), PutPayload::from_static(bytes)).await)?;
        Ok(())
    }

    /// Forget that a pin was removed: only for one that nobody ever knew of.
    pub async fn delete_tombstone(&self, pin: &str) -> Result<()> {
        let at = Path::from(Tombstone { pin: pin.into(), n: None, by_instance: false }.path());
        match self.seen("delete", self.objects.delete(&at).await) {
            Ok(()) | Err(object_store::Error::NotFound { .. }) => {}
            Err(e) => return Err(e.into()),
        }
        // Its folder in a local store.
        if let Some(d) = &self.dir {
            let _ = std::fs::remove_dir(d.join("removed").join(pin));
        }
        Ok(())
    }

    /// Every tombstone.
    pub async fn list_tombstones(&self) -> Result<Vec<Tombstone>> {
        let metas: Vec<_> = self.objects.list(Some(&Path::from("removed"))).try_collect().await?;
        Ok(metas.iter().filter_map(|m| Tombstone::parse(m.location.as_ref(), m.size)).collect())
    }

    /// Every block in the store with its size and when it was written (Unix
    /// seconds), a few thousand at a time. In no order.
    pub fn list_blocks(&self) -> impl futures::Stream<Item = Result<Vec<(String, u64, i64)>>> + '_ {
        let packed = futures::stream::once(self.list_packed());
        let alone = self.objects.list(Some(&Path::from("ipfs"))).chunks(4096).map(|part| {
            part.into_iter()
                .map(|m| {
                    let m = m?;
                    Ok((m.location.filename().unwrap_or_default().to_string(), m.size, m.last_modified.timestamp()))
                })
                .filter(|r: &Result<(String, _, _)>| !matches!(r, Ok((c, ..)) if c == PROBE))
                .collect()
        });
        packed.chain(alone)
    }

    pub async fn healthy(&self) -> bool {
        self.or_gone("list").await.is_ok() && self.seen("list", self.objects.list(Some(&Path::from("ipns"))).try_next().await).is_ok()
    }
}
