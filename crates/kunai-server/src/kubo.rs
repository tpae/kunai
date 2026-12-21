//! Kubo RPC client. Kubo is the only part that talks to the IPFS network,
//! and its RPC port is only ever reached over localhost or a private network.

use anyhow::{Result, bail};
use reqwest::multipart;
use std::time::Duration;

#[derive(Clone)]
pub struct Kubo {
    url: String,
    http: reqwest::Client,
    offline: bool,
}

impl Kubo {
    pub fn new(url: &str, offline: bool) -> Self {
        Kubo {
            url: url.trim_end_matches('/').to_string(),
            http: reqwest::Client::builder().timeout(Duration::from_secs(120)).build().expect("http client"),
            offline,
        }
    }

    async fn call(&self, path: &str, query: &[(&str, &str)], file: Option<&[u8]>) -> Result<serde_json::Value> {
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

    /// Put and pin a block with the same codec and hash kunai used, and check
    /// that Kubo computed the same CID.
    pub async fn put_block(&self, cid: &str, codec: &str, bytes: &[u8]) -> Result<()> {
        let v = self.call("block/put", &[("cid-codec", codec), ("mhtype", "sha2-256"), ("pin", "true")], Some(bytes)).await?;
        if v["Key"].as_str() != Some(cid) {
            bail!("kubo computed {} for {cid}", v["Key"]);
        }
        Ok(())
    }

    pub async fn unpin(&self, cid: &str) -> Result<()> {
        match self.call("pin/rm", &[("arg", cid)], None).await {
            Ok(_) => {}
            Err(e) if e.to_string().contains("not pinned") => {}
            Err(e) => return Err(e),
        }
        // Remove the block itself so Kubo stops providing it.
        let _ = self.call("block/rm", &[("arg", cid), ("force", "true")], None).await;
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
        let r = self.http.post(format!("{}/api/v0/block/get", self.url)).query(&[("arg", cid), ("offline", "true")]).send().await?;
        if !r.status().is_success() {
            bail!("kubo block/get {cid}: {}", r.status());
        }
        Ok(r.bytes().await?.to_vec())
    }

    pub async fn is_pinned(&self, cid: &str) -> Result<bool> {
        Ok(self.call("pin/ls", &[("arg", cid), ("type", "recursive")], None).await.is_ok())
    }

    pub async fn healthy(&self) -> bool {
        self.call("version", &[], None).await.is_ok()
    }
}
