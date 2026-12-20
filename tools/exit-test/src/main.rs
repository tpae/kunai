//! The exit test: kunai's content survives without kunai.
//!
//! `publish` writes a private pin's blocks and IPNS records straight into a
//! Kubo node (no kunai server): version 1, version 2, a revoke, version 3.
//! `fetch` then reads everything back through an IPFS gateway, verifies
//! every hash and signature with kunai-core, and decrypts locally.
//! `interop` checks CID parity and record acceptance against Kubo's RPC.

use anyhow::{Context, Result, anyhow, bail, ensure};
use clap::{Parser, Subcommand};
use kunai_core::build::{Draft, prepare_publish, prepare_revoke};
use kunai_core::cids::{self, Cid};
use kunai_core::fetch::{self, Source};
use kunai_core::keys::Seed;
use kunai_core::lang::meta_for;
use kunai_core::links::Target;
use kunai_core::pinid::PinId;
use kunai_core::records::Signed;
use kunai_core::util::{b64url, key_from_b64url};
use kunai_core::verify;
use kunai_core::wire::PublishBody;
use reqwest::blocking::{Client, multipart};
use serde::{Deserialize, Serialize};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Publish a private pin (v1, v2, revoke, v3) directly to a Kubo node.
    Publish {
        #[arg(long, default_value = "http://127.0.0.1:5001")]
        kubo: String,
        /// Write the pin ID, link keys and CIDs here.
        #[arg(long, default_value = "exit-test.json")]
        out: String,
        /// Pass allow-offline to routing/put (Kubo running with --offline).
        #[arg(long)]
        offline: bool,
    },
    /// Fetch, verify and decrypt through a gateway, with no kunai server.
    Fetch {
        /// Gateway base URL, e.g. https://ipfs.io or http://127.0.0.1:8080
        #[arg(long)]
        gateway: String,
        #[arg(long, default_value = "exit-test.json")]
        state: String,
        /// Retry each request this many seconds (DHT propagation).
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
    /// Check CID parity and IPNS acceptance against Kubo's RPC.
    Interop {
        #[arg(long, default_value = "http://127.0.0.1:5001")]
        kubo: String,
    },
}

#[derive(Serialize, Deserialize)]
struct State {
    pin: String,
    texts: Vec<String>,
    version_cids: Vec<String>,
    content_cids: Vec<String>,
    old_link_key: String,
    new_link_key: String,
    old_head_cid: String,
    #[serde(default)]
    old_head_hex: String,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn unhex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

struct Kubo {
    url: String,
    http: Client,
}

impl Kubo {
    fn new(url: &str) -> Self {
        Kubo { url: url.trim_end_matches('/').to_string(), http: Client::builder().timeout(Duration::from_secs(120)).build().unwrap() }
    }
    fn post_file(&self, path: &str, query: &[(&str, &str)], bytes: &[u8]) -> Result<serde_json::Value> {
        let form = multipart::Form::new().part("file", multipart::Part::bytes(bytes.to_vec()).file_name("data"));
        let r = self.http.post(format!("{}/api/v0/{path}", self.url)).query(query).multipart(form).send()?;
        let status = r.status();
        let body = r.text()?;
        if !status.is_success() {
            bail!("kubo {path}: {status}: {body}");
        }
        Ok(serde_json::from_str(&body).unwrap_or(serde_json::Value::String(body)))
    }
    fn post(&self, path: &str, query: &[(&str, &str)]) -> Result<Vec<u8>> {
        let r = self.http.post(format!("{}/api/v0/{path}", self.url)).query(query).send()?;
        let status = r.status();
        let body = r.bytes()?.to_vec();
        if !status.is_success() {
            bail!("kubo {path}: {status}: {}", String::from_utf8_lossy(&body));
        }
        Ok(body)
    }
    /// Put and pin a block; return the CID Kubo computed.
    fn block_put(&self, codec: &str, bytes: &[u8]) -> Result<String> {
        let v = self.post_file("block/put", &[("cid-codec", codec), ("mhtype", "sha2-256"), ("pin", "true")], bytes)?;
        Ok(v["Key"].as_str().ok_or_else(|| anyhow!("no Key in {v}"))?.to_string())
    }
    fn ipns_put(&self, pin: &PinId, record: &[u8], offline: bool) -> Result<()> {
        let name = format!("/ipns/{pin}");
        let mut q = vec![("arg", name.as_str())];
        if offline {
            q.push(("allow-offline", "true"));
        }
        self.post_file("routing/put", &q, record)?;
        Ok(())
    }
    fn put_body(&self, body: &PublishBody, pin: &PinId, offline: bool) -> Result<()> {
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
struct Gateway {
    url: String,
    http: Client,
    wait: u64,
}

impl Gateway {
    fn get(&self, path: &str, accept: &str) -> kunai_core::Result<Vec<u8>> {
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

fn publish(kubo: &str, out: &str, offline: bool) -> Result<()> {
    let k = Kubo::new(kubo);
    let seed = Seed::generate();
    let idx = 0;
    let pin = seed.pin_key(idx).pin_id();
    let t = now();
    let texts = [
        "# Exit test\n\nVersion 1, published straight to IPFS.\n",
        "# Exit test\n\nVersion 2, still under the first share link.\n",
        "# Exit test\n\nVersion 3, published after the old link was revoked.\n",
    ];
    let draft = |s: &'static str| Draft { text: s.as_bytes(), meta: meta_for("markdown", Some("Exit test".into())), private: true };

    let p1 = prepare_publish(&seed, idx, None, &draft(texts[0]), t)?;
    k.put_body(&p1.body, &pin, offline)?;
    let s1 = state_of(&pin, &p1.body)?;
    let p2 = prepare_publish(&seed, idx, Some(&s1), &draft(texts[1]), t + 1)?;
    k.put_body(&p2.body, &pin, offline)?;
    let s2 = state_of(&pin, &p2.body)?;
    let old_head_hex = hex(&p2.body.head);
    let r = prepare_revoke(&seed, idx, &s2, t + 2)?;
    k.put_body(&r.body, &pin, offline)?;
    // The old head record is no longer the latest; kunai would unpin it.
    k.post("pin/rm", &[("arg", &p2.head_cid.to_string())]).ok();
    let mut s3 = s2.clone();
    s3.seq = r.seq;
    s3.head_record = r.head_cid;
    s3.generation = r.generation;
    let p3 = prepare_publish(&seed, idx, Some(&s3), &draft(texts[2]), t + 3)?;
    k.put_body(&p3.body, &pin, offline)?;

    let state = State {
        pin: pin.to_string(),
        texts: texts.iter().map(|s| s.to_string()).collect(),
        version_cids: [&p1, &p2, &p3].iter().map(|p| p.version_cid.to_string()).collect(),
        content_cids: [&p1, &p2, &p3].iter().map(|p| p.content_cid.to_string()).collect(),
        old_link_key: b64url(&p1.link_key.unwrap()),
        new_link_key: b64url(&r.link_key.unwrap()),
        old_head_cid: p2.head_cid.to_string(),
        old_head_hex,
    };
    std::fs::write(out, serde_json::to_string_pretty(&state)?)?;
    println!("published {pin}");
    println!("  3 versions and 1 revoke; every CID Kubo returned matched kunai-core");
    println!("  state written to {out}");
    Ok(())
}

fn state_of(pin: &PinId, b: &PublishBody) -> Result<verify::PinState> {
    let v = b.version.as_ref().context("no version")?;
    Ok(verify::verify_state(pin, &b.ipns, &b.head, v, now())?.0)
}

fn fetch_check(gateway: &str, state: &str, wait: u64) -> Result<()> {
    let s: State = serde_json::from_str(&std::fs::read_to_string(state)?)?;
    let gw = Gateway { url: gateway.trim_end_matches('/').into(), http: Client::builder().timeout(Duration::from_secs(60)).build()?, wait };
    let pin = PinId::parse(&s.pin)?;
    let new_key = key_from_b64url(&s.new_link_key)?;
    let old_key = key_from_b64url(&s.old_link_key)?;
    let t = now();
    let mut ok = 0;
    let mut check = |name: &str, r: Result<()>| -> Result<()> {
        match r {
            Ok(()) => {
                ok += 1;
                println!("ok   {name}");
                Ok(())
            }
            Err(e) => {
                println!("FAIL {name}: {e:#}");
                Err(e)
            }
        }
    };

    check("ipns record resolves, signed by the pin key, points at a signed head", (|| {
        let (st, _, _) = fetch::latest(&gw, &pin, t)?;
        ensure!(st.latest_n == 3, "expected 3 versions, got {}", st.latest_n);
        ensure!(st.version.to_string() == s.version_cids[2], "latest version CID differs");
        Ok(())
    })())?;
    check("latest version decrypts with the new link key", (|| {
        let r = fetch::read(&gw, &Target::Latest(pin), Some(&new_key), t)?;
        ensure!(r.text == s.texts[2].as_bytes(), "text differs");
        Ok(())
    })())?;
    check("every version before the revoke decrypts with the new link key", (|| {
        for n in 1..=2u64 {
            let r = fetch::read(&gw, &Target::Number(pin, n), Some(&new_key), t)?;
            ensure!(r.text == s.texts[n as usize - 1].as_bytes(), "v{n} text differs");
            ensure!(r.version_cid.to_string() == s.version_cids[n as usize - 1], "v{n} CID changed");
            ensure!(r.version.content.to_string() == s.content_cids[n as usize - 1], "v{n} content CID changed");
        }
        Ok(())
    })())?;
    check("permanent version link verifies and decrypts", (|| {
        let c = cids::parse(&s.version_cids[0])?;
        let r = fetch::read(&gw, &Target::Version(c), Some(&new_key), t)?;
        ensure!(r.n == 1 && r.text == s.texts[0].as_bytes(), "v1 differs");
        Ok(())
    })())?;
    check("history walks back to version 1, each step signed", (|| {
        let (st, _, latest) = fetch::latest(&gw, &pin, t)?;
        let h = fetch::walk(&gw, &pin, (st.version, latest), None)?;
        ensure!(h.iter().map(|(_, v)| v.n).collect::<Vec<_>>() == vec![3, 2, 1], "bad history");
        Ok(())
    })())?;
    check("the old link key fails against the current head", (|| {
        match fetch::read(&gw, &Target::Latest(pin), Some(&old_key), t) {
            Err(kunai_core::Error::Decrypt(_)) => Ok(()),
            other => bail!("expected a decryption failure, got {other:?}"),
        }
    })())?;
    check("version 3 is unreadable with the old head record and the old key", (|| {
        let old_head = kunai_core::records::HeadRecord::decode_verified(&cids::parse(&s.old_head_cid)?, &unhex(&s.old_head_hex))?;
        let c = cids::parse(&s.version_cids[2])?;
        let v3 = verify::verify_version(&pin, &c, &gw.block(&c)?)?;
        let content = gw.block(&v3.content)?;
        ensure!(verify::open_version(&old_head, &old_key, &v3, &content).is_err(), "v3 opened with old material");
        let ck0 = verify::unwrap_content_key(&old_head, &old_key, 0)?;
        ensure!(verify::open_with_content_key(&v3, &ck0, &content).is_err(), "v3 opened with epoch 0 key");
        Ok(())
    })())?;
    println!("{ok} checks passed against {gateway} with no kunai server");
    Ok(())
}

fn interop(kubo: &str) -> Result<()> {
    let k = Kubo::new(kubo);
    let seed = Seed::generate();
    let t = now();
    let mut n = 0;
    // Raw blocks of several sizes, including the 1 MiB cap.
    for size in [0usize, 1, 1000, 262_144, kunai_core::MAX_BLOCK] {
        let b: Vec<u8> = (0..size).map(|i| (i * 7 % 251) as u8).collect();
        ensure!(k.block_put("raw", &b)? == cids::raw_cid(&b).to_string(), "raw CID mismatch at {size} bytes");
        n += 1;
    }
    // Records from both a public and a private pin.
    for (idx, private) in [(0u64, false), (1, true)] {
        let pin = seed.pin_key(idx).pin_id();
        let d = Draft { text: b"interop\n", meta: meta_for("rust", Some("t".into())), private };
        let p = prepare_publish(&seed, idx, None, &d, t)?;
        k.put_body(&p.body, &pin, true)?;
        n += 3;
        // Kubo decodes our DAG-CBOR and re-encodes it to the same CID: our
        // encoding is canonical.
        for c in [p.version_cid, p.head_cid] {
            let json = k.post("dag/get", &[("arg", &c.to_string()), ("output-codec", "dag-json")])?;
            let v = k.post_file("dag/put", &[("store-codec", "dag-cbor"), ("input-codec", "dag-json"), ("pin", "false")], &json)?;
            ensure!(v["Cid"]["/"].as_str() == Some(c.to_string().as_str()), "dag round trip changed {c}: {v}");
            n += 1;
        }
        // Kubo accepted the IPNS record (routing/put validates it) and resolves it.
        let r = k.post("name/resolve", &[("arg", &pin.to_string()), ("nocache", "true")])?;
        let path: serde_json::Value = serde_json::from_slice(&r)?;
        ensure!(path["Path"].as_str() == Some(format!("/ipfs/{}", p.head_cid).as_str()), "resolve: {path}");
        n += 1;
        // Kubo's own pin-ID encoding of the same key matches ours.
        let sk = kunai_core::keys::hkdf32(seed.as_bytes(), &kunai_core::keys::info_pin(idx));
        let mut keyfile = vec![0x08, 0x01, 0x12, 0x40];
        keyfile.extend_from_slice(&sk);
        keyfile.extend_from_slice(pin.public());
        let name = format!("interop-{t}-{idx}");
        let v = k.post_file("key/import", &[("arg", &name), ("format", "libp2p-protobuf-cleartext"), ("ipns-base", "base36")], &keyfile)?;
        ensure!(v["Id"].as_str() == Some(pin.to_string().as_str()), "kubo key id {v} != {pin}");
        k.post("key/rm", &[("arg", &name)]).ok();
        n += 1;
    }
    // Kubo's offline routing/put stores records without validating them, so
    // acceptance is tested where Kubo validates: resolution. A record with a
    // corrupted signature, or signed by another key, must never resolve.
    for (label, idx, tamper) in [("corrupted signature", 2u64, true), ("signed by another key", 3, false)] {
        let pin = seed.pin_key(idx).pin_id();
        let head = cids::cbor_cid(b"not a head");
        let rec = if tamper {
            let mut r = kunai_core::ipns::IpnsRecord::sign(&seed.pin_key(idx), &head, 1, t + 1000, 1);
            r.sig_v2[0] ^= 1;
            r
        } else {
            kunai_core::ipns::IpnsRecord::sign(&seed.pin_key(99), &head, 1, t + 1000, 1)
        };
        k.ipns_put(&pin, &rec.encode(), true)?;
        ensure!(
            k.post("name/resolve", &[("arg", &pin.to_string()), ("nocache", "true")]).is_err(),
            "kubo resolved a record with a {label}"
        );
        n += 1;
    }
    println!("interop: {n} checks passed against {kubo}");
    Ok(())
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Publish { kubo, out, offline } => publish(&kubo, &out, offline),
        Cmd::Fetch { gateway, state, wait } => fetch_check(&gateway, &state, wait),
        Cmd::Interop { kubo } => interop(&kubo),
    }
}
