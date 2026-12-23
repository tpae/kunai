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

#[derive(Clone)]
pub struct Store {
    objects: Arc<dyn ObjectStore>,
    pub counters: Arc<Counters>,
    /// The store keeps response headers with an object. (Local disk has
    /// nowhere to put them; there the server is the only way in.)
    headers: bool,
}

/// Block reads, writes and deletes since start, for tests that check an
/// operation's cost follows the change and not the repository.
#[derive(Default, Debug)]
pub struct Counters {
    pub reads: std::sync::atomic::AtomicU64,
    pub writes: std::sync::atomic::AtomicU64,
    pub deletes: std::sync::atomic::AtomicU64,
}

impl Counters {
    /// (reads, writes, deletes)
    pub fn get(&self) -> (u64, u64, u64) {
        use std::sync::atomic::Ordering::SeqCst;
        (self.reads.load(SeqCst), self.writes.load(SeqCst), self.deletes.load(SeqCst))
    }
}

fn bump(c: &std::sync::atomic::AtomicU64) {
    c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

impl Store {
    pub fn open(cfg: &Config) -> Result<Self> {
        let s: Arc<dyn ObjectStore> = match cfg.blockstore.as_str() {
            "local" => {
                let dir = std::path::Path::new(&cfg.data).join("store");
                std::fs::create_dir_all(&dir)?;
                Arc::new(object_store::local::LocalFileSystem::new_with_prefix(dir)?)
            }
            "s3" => {
                let mut b = object_store::aws::AmazonS3Builder::from_env()
                    .with_bucket_name(cfg.s3_bucket.clone().context("KUNAI_S3_BUCKET is required for s3")?);
                if let Some(e) = &cfg.s3_endpoint {
                    // A store on the same machine or network has no TLS.
                    b = b.with_endpoint(e).with_allow_http(e.starts_with("http://"));
                }
                Arc::new(b.build()?)
            }
            other => bail!("unknown block store {other}"),
        };
        Ok(Store { objects: s, counters: Default::default(), headers: cfg.blockstore == "s3" })
    }

    fn block_path(cid: &str) -> Path {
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

    /// Refuse a store another kunai laid out, by name, and put the probe
    /// object. Called once, when the server or a command opens the store.
    pub async fn prepare(&self) -> Result<()> {
        if self.objects.list(Some(&Path::from("blocks"))).try_next().await?.is_some() {
            bail!(
                "the block store has objects under blocks/, made by an older kunai. This one keeps blocks under ipfs/ and does not \
                 convert a store: start with an empty store and an empty KUNAI_DATA directory, and publish again"
            );
        }
        if self.headers {
            let probe = Self::block_path(PROBE);
            if let Err(object_store::Error::NotFound { .. }) = self.objects.head(&probe).await {
                self.objects.put_opts(&probe, PutPayload::new(), self.options(RAW, IMMUTABLE.into(), format!("{PROBE}.bin"))).await?;
            }
        }
        Ok(())
    }

    #[doc(hidden)]
    pub async fn put_raw_for_tests(&self, name: &str, bytes: &'static [u8]) -> Result<()> {
        self.objects.put(&Path::from(name), PutPayload::from_static(bytes)).await?;
        Ok(())
    }

    pub async fn put_block(&self, cid: &str, bytes: &[u8]) -> Result<()> {
        self.put(cid, Bytes::copy_from_slice(bytes)).await
    }

    async fn put(&self, cid: &str, bytes: Bytes) -> Result<()> {
        bump(&self.counters.writes);
        let o = self.options(RAW, IMMUTABLE.into(), format!("{cid}.bin"));
        self.objects.put_opts(&Self::block_path(cid), PutPayload::from(bytes), o).await?;
        Ok(())
    }

    /// Several blocks, a few at a time.
    pub async fn put_blocks(&self, blocks: Vec<(kunai_core::cids::Cid, Bytes)>) -> Result<()> {
        futures::stream::iter(blocks)
            .map(|(c, b)| {
                let s = self.clone();
                async move { s.put(&c.to_string(), b).await }
            })
            .buffer_unordered(16)
            .try_collect()
            .await
    }

    pub async fn get_block(&self, cid: &str) -> Result<Option<Bytes>> {
        bump(&self.counters.reads);
        match self.objects.get(&Self::block_path(cid)).await {
            Ok(r) => Ok(Some(r.bytes().await?)),
            Err(object_store::Error::NotFound { .. }) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// A block's size, without reading it.
    pub async fn block_size(&self, cid: &str) -> Result<Option<u64>> {
        match self.objects.head(&Self::block_path(cid)).await {
            Ok(m) => Ok(Some(m.size)),
            Err(object_store::Error::NotFound { .. }) => Ok(None),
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
        let paths: Vec<_> = cids.iter().map(|c| Ok(Self::block_path(c))).collect();
        // Results come in the order of the paths.
        let r: Vec<_> = self.objects.delete_stream(futures::stream::iter(paths).boxed()).collect().await;
        let mut failed: Vec<(String, anyhow::Error)> = vec![];
        let mut answered = 0;
        for (cid, r) in cids.iter().zip(r) {
            answered += 1;
            match r {
                Ok(_) | Err(object_store::Error::NotFound { .. }) => {}
                Err(e) => failed.push((cid.clone(), e.into())),
            }
        }
        // A request that failed as a whole ends the stream early.
        failed.extend(cids[answered..].iter().map(|c| (c.clone(), anyhow::anyhow!("the store did not answer for it"))));
        failed
    }

    pub async fn put_ipns(&self, pin: &str, record: &[u8]) -> Result<()> {
        let o = self.options(IPNS_RECORD, record_cache(record), format!("{pin}.ipns-record"));
        self.objects.put_opts(&Self::ipns_path(pin), PutPayload::from(Bytes::copy_from_slice(record)), o).await?;
        Ok(())
    }

    pub async fn delete_ipns(&self, pin: &str) -> Result<()> {
        match self.objects.delete(&Self::ipns_path(pin)).await {
            Ok(()) | Err(object_store::Error::NotFound { .. }) => Ok(()),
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

    /// A marker that version `n` of `pin` was unpinned by its author. The
    /// block store is the source `reindex` rebuilds from, and a removed
    /// version's content can still be present when another version or pin
    /// shares it, so the removal itself is recorded.
    pub async fn put_tombstone(&self, pin: &str, n: u64) -> Result<()> {
        self.objects.put(&Path::from(format!("removed/{pin}/{n}")), PutPayload::from(Bytes::new())).await?;
        Ok(())
    }

    /// Every tombstone, as (pin, n).
    pub async fn list_tombstones(&self) -> Result<Vec<(String, u64)>> {
        let metas: Vec<_> = self.objects.list(Some(&Path::from("removed"))).try_collect().await?;
        let mut out = Vec::new();
        for m in metas {
            let parts: Vec<_> = m.location.parts().map(|p| p.as_ref().to_string()).collect();
            if let [_, pin, n] = parts.as_slice() {
                if let Ok(n) = n.parse() {
                    out.push((pin.clone(), n));
                }
            }
        }
        Ok(out)
    }

    pub async fn healthy(&self) -> bool {
        self.objects.list(Some(&Path::from("ipns"))).try_next().await.is_ok()
    }
}
