//! The block store: R2 (or any S3-compatible store) or local disk, through
//! `object_store`. Blocks live under `blocks/<cid>`; the latest signed IPNS
//! record of each pin under `ipns/<pin id>`, so the index can be rebuilt.

use crate::config::Config;
use anyhow::{Context, Result, bail};
use bytes::Bytes;
use futures::TryStreamExt;
use object_store::path::Path;
use object_store::{ObjectStore, ObjectStoreExt, PutPayload};
use std::sync::Arc;

#[derive(Clone)]
pub struct Store(Arc<dyn ObjectStore>, pub Arc<Counters>);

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
                    b = b.with_endpoint(e);
                }
                Arc::new(b.build()?)
            }
            other => bail!("unknown block store {other}"),
        };
        Ok(Store(s, Default::default()))
    }

    fn block_path(cid: &str) -> Path {
        Path::from(format!("blocks/{cid}"))
    }
    fn ipns_path(pin: &str) -> Path {
        Path::from(format!("ipns/{pin}"))
    }

    pub async fn put_block(&self, cid: &str, bytes: &[u8]) -> Result<()> {
        bump(&self.1.writes);
        self.0.put(&Self::block_path(cid), PutPayload::from(Bytes::copy_from_slice(bytes))).await?;
        Ok(())
    }

    /// Several blocks, a few at a time.
    pub async fn put_blocks(&self, blocks: Vec<(kunai_core::cids::Cid, Bytes)>) -> Result<()> {
        use futures::StreamExt;
        futures::stream::iter(blocks)
            .map(|(c, b)| {
                let s = self.clone();
                async move {
                    bump(&s.1.writes);
                    s.0.put(&Self::block_path(&c.to_string()), PutPayload::from(b)).await?;
                    Ok(())
                }
            })
            .buffer_unordered(16)
            .try_collect()
            .await
    }

    pub async fn get_block(&self, cid: &str) -> Result<Option<Bytes>> {
        bump(&self.1.reads);
        match self.0.get(&Self::block_path(cid)).await {
            Ok(r) => Ok(Some(r.bytes().await?)),
            Err(object_store::Error::NotFound { .. }) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub async fn delete_block(&self, cid: &str) -> Result<()> {
        bump(&self.1.deletes);
        match self.0.delete(&Self::block_path(cid)).await {
            Ok(()) | Err(object_store::Error::NotFound { .. }) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    pub async fn put_ipns(&self, pin: &str, record: &[u8]) -> Result<()> {
        self.0.put(&Self::ipns_path(pin), PutPayload::from(Bytes::copy_from_slice(record))).await?;
        Ok(())
    }

    pub async fn delete_ipns(&self, pin: &str) -> Result<()> {
        match self.0.delete(&Self::ipns_path(pin)).await {
            Ok(()) | Err(object_store::Error::NotFound { .. }) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    /// Every stored IPNS record, for rebuilding the index.
    pub async fn list_ipns(&self) -> Result<Vec<(String, Bytes)>> {
        let metas: Vec<_> = self.0.list(Some(&Path::from("ipns"))).try_collect().await?;
        let mut out = Vec::new();
        for m in metas {
            let name = m.location.filename().unwrap_or_default().to_string();
            out.push((name, self.0.get(&m.location).await?.bytes().await?));
        }
        Ok(out)
    }

    /// A marker that version `n` of `pin` was unpinned by its author. The
    /// block store is the source `reindex` rebuilds from, and a removed
    /// version's content can still be present when another version or pin
    /// shares it, so the removal itself is recorded.
    pub async fn put_tombstone(&self, pin: &str, n: u64) -> Result<()> {
        self.0.put(&Path::from(format!("removed/{pin}/{n}")), PutPayload::from(Bytes::new())).await?;
        Ok(())
    }

    /// Every tombstone, as (pin, n).
    pub async fn list_tombstones(&self) -> Result<Vec<(String, u64)>> {
        let metas: Vec<_> = self.0.list(Some(&Path::from("removed"))).try_collect().await?;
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
        self.0.list(Some(&Path::from("ipns"))).try_next().await.is_ok()
    }
}
