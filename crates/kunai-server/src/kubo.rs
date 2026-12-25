//! Kubo RPC client. Kubo is the only part that talks to the IPFS network,
//! and its RPC port is only ever reached over localhost or a private network.

use anyhow::{Result, bail};
use http_body_util::BodyExt;
use reqwest::multipart;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct Kubo {
    url: String,
    http: reqwest::Client,
    offline: bool,
    /// How long one call may take.
    timeout: Duration,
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
    #[expect(clippy::expect_used, reason = "made once, before the server listens")]
    pub fn new(url: &str, offline: bool) -> Self {
        Kubo {
            url: url.trim_end_matches('/').to_string(),
            // Notices a node that vanished in the middle of a long call.
            http: reqwest::Client::builder().connect_timeout(Duration::from_secs(5)).tcp_keepalive(Duration::from_secs(30)).build().expect("http client"),
            offline,
            timeout: Duration::from_secs(120),
            timings: Default::default(),
        }
    }

    /// The same node, with another limit on how long one call may take.
    pub fn within(&self, timeout: Duration) -> Self {
        Kubo { timeout, ..self.clone() }
    }

    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// One call; its answer as text. An error Kubo meets after it has begun
    /// to answer comes in a trailer, behind a status of 200.
    async fn send(&self, path: &str, query: &[(&str, &str)], files: &[&[u8]]) -> Result<String> {
        let _t = Timed(self, path, Instant::now());
        let mut req = self.http.post(format!("{}/api/v0/{path}", self.url)).query(query).timeout(self.timeout);
        if !files.is_empty() {
            let mut form = multipart::Form::new();
            for b in files {
                form = form.part("file", multipart::Part::bytes(b.to_vec()).file_name("data"));
            }
            req = req.multipart(form);
        }
        let r = req.send().await?;
        let status = r.status();
        let body = reqwest::Body::from(r).collect().await?;
        let late = body.trailers().and_then(|t| t.get("x-stream-error")).map(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
        let text = String::from_utf8_lossy(&body.to_bytes()).into_owned();
        if !status.is_success() {
            bail!("kubo {path}: {status}: {}", text.trim());
        }
        if let Some(e) = late.filter(|e| !e.is_empty()) {
            bail!("kubo {path}: {e}");
        }
        Ok(text)
    }

    async fn call(&self, path: &str, query: &[(&str, &str)], file: Option<&[u8]>) -> Result<serde_json::Value> {
        let text = self.send(path, query, file.as_slice()).await?;
        Ok(serde_json::from_str(&text).unwrap_or(serde_json::Value::Null))
    }

    /// Pin blocks Kubo has already, directly: Kubo keeps and announces these
    /// blocks and not what they link to, which it does not have.
    pub async fn pin_direct(&self, cids: &[String]) -> Result<()> {
        if cids.is_empty() {
            return Ok(());
        }
        // `offline`: fail at once on a block that is not there, rather than
        // look for it on the network.
        let mut q = vec![("recursive", "false"), ("offline", "true")];
        q.extend(cids.iter().map(|c| ("arg", c.as_str())));
        self.call("pin/add", &q, None).await.map(|_| ())
    }

    /// Put blocks of one codec in one request, unpinned, and check that Kubo
    /// computed the same CIDs.
    pub async fn put_blocks(&self, codec: &str, blocks: &[(String, &[u8])]) -> Result<()> {
        if blocks.is_empty() {
            return Ok(());
        }
        let files: Vec<&[u8]> = blocks.iter().map(|b| b.1).collect();
        let out = lines(&self.send("block/put", &[("cid-codec", codec), ("mhtype", "sha2-256")], &files).await?);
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

    /// Remove a block and its pin, if they are there.
    pub async fn remove(&self, cid: &str) -> Result<()> {
        match self.call("pin/rm", &[("arg", cid)], None).await {
            Err(e) if !e.to_string().contains("not pinned") => return Err(e),
            _ => {}
        }
        // `force`: a block that is not there is no error. One that something
        // else pins is, inside an answer of 200.
        let v = self.call("block/rm", &[("arg", cid), ("force", "true")], None).await?;
        match v.get("Error").and_then(|e| e.as_str()).filter(|e| !e.is_empty()) {
            Some(e) => bail!("kubo block/rm {cid}: {e}"),
            None => Ok(()),
        }
    }

    /// `direct`, `recursive`, `indirect`, or None when not pinned.
    pub async fn pin_type(&self, cid: &str) -> Result<Option<String>> {
        match self.call("pin/ls", &[("arg", cid)], None).await {
            Ok(v) => Ok(v.pointer(&format!("/Keys/{cid}/Type")).and_then(|t| t.as_str()).map(|t| t.split_whitespace().next().unwrap_or(t).to_string())),
            Err(e) if e.to_string().contains("not pinned") => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Whether a block is still in Kubo's blockstore (pinned or not).
    pub async fn has_block(&self, cid: &str) -> bool {
        self.call("block/stat", &[("arg", cid), ("offline", "true")], None).await.is_ok()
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
        let r = self.http.post(format!("{}/api/v0/block/get", self.url)).query(&[("arg", cid), ("offline", "true")]).timeout(self.timeout).send().await?;
        if !r.status().is_success() {
            bail!("kubo block/get {cid}: {}", r.status());
        }
        Ok(r.bytes().await?.to_vec())
    }

    pub async fn is_pinned(&self, cid: &str) -> Result<bool> {
        Ok(self.pin_type(cid).await?.as_deref() == Some("direct"))
    }

    /// What the node says it is.
    pub async fn version(&self) -> Result<String> {
        let v = self.call("version", &[], None).await?;
        match v.get("Version").and_then(|v| v.as_str()) {
            Some(v) => Ok(v.to_string()),
            None => bail!("the answer is not Kubo's"),
        }
    }

    pub async fn healthy(&self) -> bool {
        self.within(Duration::from_secs(2)).call("version", &[], None).await.is_ok()
    }
}

/// Streaming RPCs answer one JSON object a line.
fn lines(text: &str) -> Vec<serde_json::Value> {
    text.lines().filter(|l| !l.trim().is_empty()).filter_map(|l| serde_json::from_str(l).ok()).collect()
}

#[cfg(test)]
mod tests {
    /// Kubo reports an error in the middle of a stream in a trailer, after
    /// a status of 200: a put that broke off is not a finished one.
    #[tokio::test]
    async fn an_error_in_the_trailer_is_an_error() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for (trailer, ok) in [("", true), ("X-Stream-Error: disk full\r\n", false)] {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", l.local_addr().unwrap());
            tokio::spawn(async move {
                let (mut s, _) = l.accept().await.unwrap();
                let mut b = [0; 4096];
                let _ = s.read(&mut b).await.unwrap();
                let line = "{\"Key\":\"bafy\"}\n";
                let r =
                    format!("HTTP/1.1 200 OK\r\nTrailer: X-Stream-Error\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{line}\r\n0\r\n{trailer}\r\n", line.len());
                s.write_all(r.as_bytes()).await.unwrap();
            });
            let r = super::Kubo::new(&url, true).put_blocks("raw", &[("bafy".into(), b"x")]).await;
            assert_eq!(r.is_ok(), ok, "{r:?}");
        }
    }
}
