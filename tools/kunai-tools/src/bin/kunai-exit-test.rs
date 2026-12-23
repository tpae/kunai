//! The exit test: kunai's content survives without kunai.
//!
//! `publish` writes a pin's blocks and IPNS records straight into a Kubo
//! node (no kunai server), three versions. `fetch` then reads everything
//! back through an IPFS gateway, verifies every hash and signature with
//! kunai-core, and decrypts locally with the owner's seed. (A share link
//! needs the instance that keeps its grant; the owner needs nothing.)
//! `interop` checks CID parity and record acceptance against Kubo's RPC.

use anyhow::{Result, ensure};
use clap::{Parser, Subcommand};
use kunai_core::access::Access;
use kunai_core::build::{Draft, prepare_publish};
use kunai_core::cids;
use kunai_core::fetch::{self, Source, Which};
use kunai_core::keys::Seed;
use kunai_core::lang::meta_for;
use kunai_core::pinid::PinId;
use kunai_core::verify;
use kunai_core::wire::PublishBody;
use kunai_tools::{Gateway, Kubo};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Publish a pin of three versions directly to a Kubo node.
    Publish {
        #[arg(long, default_value = "http://127.0.0.1:5001")]
        kubo: String,
        /// Write the pin ID, its throwaway seed and the CIDs here.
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
    /// Made for this run and used for nothing else.
    seed: String,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

fn publish(kubo: &str, out: &str, offline: bool) -> Result<()> {
    let k = Kubo::new(kubo);
    let seed = Seed::generate();
    let idx = 0;
    let pin = seed.pin_key(idx).pin_id();
    let t = now();
    let texts = [
        "# Exit test\n\nVersion 1, published straight to IPFS.\n",
        "# Exit test\n\nVersion 2, straight to IPFS too.\n",
        "# Exit test\n\nVersion 3, the latest.\n",
    ];
    let draft = |s: &'static str| Draft { text: s.as_bytes(), meta: meta_for("markdown", Some("Exit test".into())), findings: vec![] };

    let p1 = prepare_publish(&seed, idx, None, &draft(texts[0]), t)?;
    k.put_body(&p1.body, &pin, offline)?;
    let s1 = state_of(&pin, &p1.body)?;
    let p2 = prepare_publish(&seed, idx, Some(&s1), &draft(texts[1]), t + 1)?;
    k.put_body(&p2.body, &pin, offline)?;
    let s2 = state_of(&pin, &p2.body)?;
    let p3 = prepare_publish(&seed, idx, Some(&s2), &draft(texts[2]), t + 2)?;
    k.put_body(&p3.body, &pin, offline)?;

    let state = State {
        pin: pin.to_string(),
        texts: texts.iter().map(|s| s.to_string()).collect(),
        version_cids: [&p1, &p2, &p3].iter().map(|p| p.version_cid.to_string()).collect(),
        content_cids: [&p1, &p2, &p3].iter().map(|p| p.content_cid.to_string()).collect(),
        seed: seed.to_text(),
    };
    std::fs::write(out, serde_json::to_string_pretty(&state)?)?;
    println!("published {pin}");
    println!("  3 versions; every CID Kubo returned matched kunai-core");
    println!("  state written to {out}");
    Ok(())
}

fn state_of(pin: &PinId, b: &PublishBody) -> Result<verify::PinState> {
    Ok(verify::verify_state(pin, &b.ipns, &b.head, &b.version, now())?.0)
}

fn fetch_check(gateway: &str, state: &str, wait: u64) -> Result<()> {
    let s: State = serde_json::from_str(&std::fs::read_to_string(state)?)?;
    let gw = Gateway::new(gateway, wait);
    let pin = PinId::parse(&s.pin)?;
    let owner = Access::Owner { seed: Seed::from_text(&s.seed)?, index: 0 };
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

    check(
        "ipns record resolves, signed by the pin key, points at a signed head",
        (|| {
            let (st, _, _) = fetch::latest(&gw, &pin, t)?;
            ensure!(st.latest_n == 3, "expected 3 versions, got {}", st.latest_n);
            ensure!(st.version.to_string() == s.version_cids[2], "latest version CID differs");
            Ok(())
        })(),
    )?;
    check(
        "the owner decrypts the latest version",
        (|| {
            let r = fetch::read(&gw, &pin, Which::Latest, &owner, t)?;
            ensure!(r.text == s.texts[2].as_bytes(), "text differs");
            Ok(())
        })(),
    )?;
    check(
        "the owner decrypts every version before it",
        (|| {
            for n in 1..=2u64 {
                let r = fetch::read(&gw, &pin, Which::Number(n), &owner, t)?;
                ensure!(r.text == s.texts[n as usize - 1].as_bytes(), "v{n} text differs");
                ensure!(r.version_cid.to_string() == s.version_cids[n as usize - 1], "v{n} CID changed");
                ensure!(r.version.body_cid().to_string() == s.content_cids[n as usize - 1], "v{n} content CID changed");
            }
            Ok(())
        })(),
    )?;
    check(
        "a version by its own CID verifies and decrypts",
        (|| {
            let c = cids::parse(&s.version_cids[0])?;
            let r = fetch::read(&gw, &pin, Which::Version(c), &owner, t)?;
            ensure!(r.n == 1 && r.text == s.texts[0].as_bytes(), "v1 differs");
            Ok(())
        })(),
    )?;
    check(
        "history walks back to version 1, each step signed",
        (|| {
            let (st, _, latest) = fetch::latest(&gw, &pin, t)?;
            let h = fetch::walk(&gw, &pin, (st.version, latest), None)?;
            ensure!(h.iter().map(|(_, v)| v.n).collect::<Vec<_>>() == vec![3, 2, 1], "bad history");
            Ok(())
        })(),
    )?;
    check(
        "another seed opens none of it",
        (|| {
            let other = Access::Owner { seed: Seed::generate(), index: 0 };
            for w in [Which::Latest, Which::Number(1)] {
                ensure!(fetch::read(&gw, &pin, w, &other, t).is_err(), "opened with another seed");
            }
            Ok(())
        })(),
    )?;
    check(
        "no block holds the text or the title in the clear",
        (|| {
            let clear = |b: &[u8]| ["Exit test", "straight to IPFS", "markdown"].iter().any(|w| b.windows(w.len()).any(|x| x == w.as_bytes()));
            for c in s.version_cids.iter().chain(&s.content_cids) {
                ensure!(!clear(&gw.block(&cids::parse(c)?)?), "{c} has readable text");
            }
            Ok(())
        })(),
    )?;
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
    // Records from two pins.
    for idx in [0u64, 1] {
        let pin = seed.pin_key(idx).pin_id();
        let d = Draft { text: b"interop\n", meta: meta_for("rust", Some("t".into())), findings: vec![] };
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
        ensure!(k.post("name/resolve", &[("arg", &pin.to_string()), ("nocache", "true")]).is_err(), "kubo resolved a record with a {label}");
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
