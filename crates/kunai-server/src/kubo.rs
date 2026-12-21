//! Kubo RPC client. Kubo is the only part that talks to the IPFS network,
//! and its RPC port is only ever reached over localhost or a private network.

use anyhow::{Result, bail};
use reqwest::multipart;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct Kubo {
    url: String,
    http: reqwest::Client,
    offline: bool,
    /// Calls and time per RPC, for `stats`.
    pub timings: Arc<crate::stats::Timings>,
}

/// Adds the time from its creation until it is dropped, so a call that
/// fails or is given up on counts too.
struct Timed<'a>(&'a Kubo, &'a str, Instant);

impl Drop for Timed<'_> {
    fn drop(&mut self) {
        self.0.timings.add(self.1, self.2.elapsed());
    }
}

impl Kubo {
    pub fn new(url: &str, offline: bool) -> Self {
        Kubo {
            url: url.trim_end_matches('/').to_string(),
            http: reqwest::Client::builder().timeout(Duration::from_secs(120)).build().expect("http client"),
            offline,
            timings: Default::default(),
        }
    }

    async fn call(&self, path: &str, query: &[(&str, &str)], file: Option<&[u8]>) -> Result<serde_json::Value> {
        let _t = Timed(self, path, Instant::now());
        let mut req = self.http.post(format!("{}/api/v0/{path}", self.url)).query(query);
        if let Some(b) = file {
            let part = multipart::Part::bytes(b.to_vec()).file_name("data");
            req = req.multipart(multipart::Form::new().part("file", part));
        }
        let r = req.send().await?;
        let status = r.status();
        let text = r.text().await?;
        if !status.is_success() {
            bail!("kubo {path}: {status}: {}", text.trim());
        }
        Ok(serde_json::from_str(&text).unwrap_or(serde_json::Value::Null))
    }

    /// Put a block with the same codec and hash kunai used, check that Kubo
    /// computed the same CID, and pin it directly. Direct, not recursive: a
    /// recursive pin on a head record would also keep every version and
    /// content block it links to, so unpinning one version could never
    /// remove its content from Kubo. kunai counts references to each block
    /// itself (see `api::release`).
    pub async fn put_block(&self, cid: &str, codec: &str, bytes: &[u8]) -> Result<()> {
        let v = self.call("block/put", &[("cid-codec", codec), ("mhtype", "sha2-256")], Some(bytes)).await?;
        if v["Key"].as_str() != Some(cid) {
            bail!("kubo computed {} for {cid}", v["Key"]);
        }
        match self.call("pin/add", &[("arg", cid), ("recursive", "false")], None).await {
            Ok(_) => Ok(()),
            // Pinned by kunai before direct pins (schema 0); resync-kubo converts it.
            Err(e) if e.to_string().contains("already pinned recursively") => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Lines of JSON from a streaming RPC (block/put and block/rm answer
    /// one object per block).
    async fn call_lines(&self, path: &str, query: &[(&str, &str)], files: &[&[u8]]) -> Result<Vec<serde_json::Value>> {
        let _t = Timed(self, path, Instant::now());
        let mut req = self.http.post(format!("{}/api/v0/{path}", self.url)).query(query);
        if !files.is_empty() {
            let mut form = multipart::Form::new();
            for b in files {
                form = form.part("file", multipart::Part::bytes(b.to_vec()).file_name("data"));
            }
            req = req.multipart(form);
        }
        let r = req.send().await?;
        let status = r.status();
        let text = r.text().await?;
        if !status.is_success() {
            bail!("kubo {path}: {status}: {}", text.trim());
        }
        Ok(text.lines().filter(|l| !l.trim().is_empty()).filter_map(|l| serde_json::from_str(l).ok()).collect())
    }

    /// Put many blocks of one codec in one request, unpinned, and check
    /// that Kubo computed the same CIDs. Repository blocks are kept by a
    /// recursive pin on their version's root tree (`pin_root`).
    pub async fn put_blocks(&self, codec: &str, blocks: &[(String, &[u8])]) -> Result<()> {
        if blocks.is_empty() {
            return Ok(());
        }
        let files: Vec<&[u8]> = blocks.iter().map(|b| b.1).collect();
        let out = self.call_lines("block/put", &[("cid-codec", codec), ("mhtype", "sha2-256")], &files).await?;
        if out.len() != blocks.len() {
            bail!("kubo block/put answered {} of {} blocks", out.len(), blocks.len());
        }
        for (v, (cid, _)) in out.iter().zip(blocks) {
            if v["Key"].as_str() != Some(cid) {
                bail!("kubo computed {} for {cid}", v["Key"]);
            }
        }
        Ok(())
    }

    /// Pin a version's root tree recursively (its blocks are already in
    /// Kubo). With the previous version's root, `pin/update` moves a copy
    /// of that pin, walking only what differs; the previous pin stays.
    /// The same root again is pinned already.
    pub async fn pin_root(&self, root: &str, prev: Option<&str>) -> Result<()> {
        if let Some(p) = prev
            && self.pin_type(p).await?.as_deref() == Some("recursive")
        {
            if p != root {
                return match self.call("pin/update", &[("arg", p), ("arg", root), ("unpin", "false")], None).await {
                    // Another pin, or an earlier try of this publish, pinned it.
                    Err(e) if e.to_string().contains("already recursively pinned") => Ok(()),
                    r => r.map(|_| ()),
                };
            }
            return Ok(());
        }
        self.call("pin/add", &[("arg", root), ("recursive", "true")], None).await.map(|_| ())
    }

    /// Remove the recursive pin on a root tree. Its blocks stay until
    /// kunai deletes the ones nothing else uses (`block_rm_many`).
    pub async fn unpin_root(&self, root: &str) -> Result<()> {
        match self.call("pin/rm", &[("arg", root), ("recursive", "true")], None).await {
            Ok(_) => Ok(()),
            Err(e) if e.to_string().contains("not pinned") => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Delete blocks in one request. Returns the CIDs Kubo did not
    /// delete, with its reason (a pinned block, for example); a block it
    /// does not have counts as deleted.
    pub async fn block_rm_many(&self, cids: &[String]) -> Result<Vec<(String, String)>> {
        if cids.is_empty() {
            return Ok(vec![]);
        }
        let mut q: Vec<(&str, &str)> = cids.iter().map(|c| ("arg", c.as_str())).collect();
        q.push(("force", "true"));
        let out = self.call_lines("block/rm", &q, &[]).await?;
        Ok(out
            .into_iter()
            .filter_map(|v| {
                let e = v["Error"].as_str().filter(|e| !e.is_empty())?.to_string();
                if e.contains("not found") || e.contains("could not find") {
                    return None;
                }
                Some((v["Hash"].as_str().unwrap_or_default().to_string(), e))
            })
            .collect())
    }

    /// Turn a recursive pin left by an older kunai into a direct one.
    /// Returns whether there was one.
    pub async fn make_direct(&self, cid: &str) -> Result<bool> {
        if self.pin_type(cid).await?.as_deref() != Some("recursive") {
            return Ok(false);
        }
        self.call("pin/rm", &[("arg", cid)], None).await?;
        self.call("pin/add", &[("arg", cid), ("recursive", "false")], None).await?;
        Ok(true)
    }

    /// `direct`, `recursive`, `indirect`, or None when not pinned.
    pub async fn pin_type(&self, cid: &str) -> Result<Option<String>> {
        match self.call("pin/ls", &[("arg", cid)], None).await {
            Ok(v) => Ok(v["Keys"][cid]["Type"].as_str().map(|t| t.split_whitespace().next().unwrap_or(t).to_string())),
            Err(e) if e.to_string().contains("not pinned") => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Whether a block is still in Kubo's blockstore (pinned or not).
    pub async fn has_block(&self, cid: &str) -> bool {
        self.call("block/stat", &[("arg", cid), ("offline", "true")], None).await.is_ok()
    }

    /// Unpin a CID. With `remove_block`, also delete the block so Kubo stops
    /// providing it; callers pass false when another CID with the same
    /// multihash (Kubo's block key) is still in use.
    pub async fn unpin(&self, cid: &str, remove_block: bool) -> Result<()> {
        match self.call("pin/rm", &[("arg", cid)], None).await {
            Ok(_) => {}
            Err(e) if e.to_string().contains("not pinned") => {}
            Err(e) => return Err(e),
        }
        // Remove the block itself so Kubo stops providing it.
        if remove_block {
            let v = self.call("block/rm", &[("arg", cid), ("force", "true")], None).await?;
            if let Some(e) = v["Error"].as_str() {
                bail!("block/rm {cid}: {e}");
            }
        }
        Ok(())
    }

    /// Put a signed IPNS record to the routing system.
    pub async fn put_ipns(&self, pin: &str, record: &[u8]) -> Result<()> {
        let name = format!("/ipns/{pin}");
        let mut q = vec![("arg", name.as_str())];
        if self.offline {
            q.push(("allow-offline", "true"));
        }
        self.call("routing/put", &q, Some(record)).await?;
        Ok(())
    }

    /// A block Kubo already holds. `offline`: never fetch it from the
    /// network (kunai only serves what it pinned).
    pub async fn get_block(&self, cid: &str) -> Result<Vec<u8>> {
        let _t = Timed(self, "block/get", Instant::now());
        let r = self.http.post(format!("{}/api/v0/block/get", self.url)).query(&[("arg", cid), ("offline", "true")]).send().await?;
        if !r.status().is_success() {
            bail!("kubo block/get {cid}: {}", r.status());
        }
        Ok(r.bytes().await?.to_vec())
    }

    /// Pinned by kunai: directly, or recursively by an older kunai. A block
    /// only reachable from another pin does not count.
    pub async fn is_pinned(&self, cid: &str) -> Result<bool> {
        Ok(matches!(self.pin_type(cid).await?.as_deref(), Some("direct" | "recursive")))
    }

    pub async fn healthy(&self) -> bool {
        self.call("version", &[], None).await.is_ok()
    }
}
