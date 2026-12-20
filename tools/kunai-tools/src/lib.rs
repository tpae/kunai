//! Shared helpers for kunai's test tools: a Kubo RPC client and a
//! trustless-gateway block source.

use anyhow::{Result, anyhow, bail, ensure};
use kunai_core::cids::{self, Cid};
use kunai_core::fetch::Source;
use kunai_core::pinid::PinId;
use kunai_core::wire::PublishBody;
use reqwest::blocking::{Client, multipart};
use std::time::{Duration, SystemTime};

pub struct Kubo {
    pub url: String,
    pub http: Client,
}

impl Kubo {
    pub fn new(url: &str) -> Self {
        Kubo { url: url.trim_end_matches('/').to_string(), http: Client::builder().timeout(Duration::from_secs(120)).build().unwrap() }
    }
    pub fn post_file(&self, path: &str, query: &[(&str, &str)], bytes: &[u8]) -> Result<serde_json::Value> {
        let form = multipart::Form::new().part("file", multipart::Part::bytes(bytes.to_vec()).file_name("data"));
        let r = self.http.post(format!("{}/api/v0/{path}", self.url)).query(query).multipart(form).send()?;
        let status = r.status();
        let body = r.text()?;
        if !status.is_success() {
            bail!("kubo {path}: {status}: {body}");
        }
        Ok(serde_json::from_str(&body).unwrap_or(serde_json::Value::String(body)))
    }
    pub fn post(&self, path: &str, query: &[(&str, &str)]) -> Result<Vec<u8>> {
        let r = self.http.post(format!("{}/api/v0/{path}", self.url)).query(query).send()?;
        let status = r.status();
        let body = r.bytes()?.to_vec();
        if !status.is_success() {
            bail!("kubo {path}: {status}: {}", String::from_utf8_lossy(&body));
        }
        Ok(body)
    }
    /// Put and pin a block; return the CID Kubo computed.
    pub fn block_put(&self, codec: &str, bytes: &[u8]) -> Result<String> {
        let v = self.post_file("block/put", &[("cid-codec", codec), ("mhtype", "sha2-256"), ("pin", "true")], bytes)?;
        Ok(v["Key"].as_str().ok_or_else(|| anyhow!("no Key in {v}"))?.to_string())
    }
    pub fn ipns_put(&self, pin: &PinId, record: &[u8], offline: bool) -> Result<()> {
        let name = format!("/ipns/{pin}");
        let mut q = vec![("arg", name.as_str())];
        if offline {
            q.push(("allow-offline", "true"));
        }
        self.post_file("routing/put", &q, record)?;
        Ok(())
    }
    pub fn put_body(&self, body: &PublishBody, pin: &PinId, offline: bool) -> Result<()> {
        if let Some(c) = &body.content {
            let got = self.block_put("raw", c)?;
            ensure!(got == cids::raw_cid(c).to_string(), "content CID mismatch: kubo {got}");
        }
        if let Some(v) = &body.version {
            let got = self.block_put("dag-cbor", v)?;
            ensure!(got == cids::cbor_cid(v).to_string(), "version CID mismatch: kubo {got}");
        }
        let got = self.block_put("dag-cbor", &body.head)?;
        ensure!(got == cids::cbor_cid(&body.head).to_string(), "head CID mismatch: kubo {got}");
        self.ipns_put(pin, &body.ipns, offline)
    }
}

/// A trustless gateway: `?format=raw` blocks and `?format=ipns-record`.
pub struct Gateway {
    pub url: String,
    pub http: Client,
    pub wait: u64,
}

impl Gateway {
    pub fn new(url: &str, wait: u64) -> Self {
        Gateway { url: url.trim_end_matches('/').into(), http: Client::builder().timeout(Duration::from_secs(60)).build().unwrap(), wait }
    }
    pub fn get(&self, path: &str, accept: &str) -> kunai_core::Result<Vec<u8>> {
        let deadline = SystemTime::now() + Duration::from_secs(self.wait);
        loop {
            let res = self.http.get(format!("{}{path}", self.url)).header("Accept", accept).send();
            match res {
                Ok(r) if r.status().is_success() => {
                    return r.bytes().map(|b| b.to_vec()).map_err(|e| kunai_core::Error::Invalid(e.to_string()));
                }
                Ok(r) if SystemTime::now() >= deadline => {
                    return Err(kunai_core::Error::Invalid(format!("GET {path}: {}", r.status())));
                }
                Err(e) if SystemTime::now() >= deadline => return Err(kunai_core::Error::Invalid(e.to_string())),
                _ => std::thread::sleep(Duration::from_secs(5)),
            }
        }
    }
}

impl Source for Gateway {
    fn ipns(&self, pin: &PinId) -> kunai_core::Result<Vec<u8>> {
        self.get(&format!("/ipns/{pin}?format=ipns-record"), "application/vnd.ipfs.ipns-record")
    }
    fn block(&self, cid: &Cid) -> kunai_core::Result<Vec<u8>> {
        let b = self.get(&format!("/ipfs/{cid}?format=raw"), "application/vnd.ipld.raw")?;
        cids::check(cid, &b)?;
        Ok(b)
    }
}

