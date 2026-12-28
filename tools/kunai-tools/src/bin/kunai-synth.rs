//! Fill the index of a stopped kunai-server with rows as a large instance
//! has them, to measure what grows with them (docs/performance.md).
//!
//!   kunai-synth held <data dir> <blocks>            made-up pins of 500 blocks
//!   kunai-synth pins <data dir> <pins> <versions>   real, signed pins with
//!                                                   their records in the store,
//!                                                   and each version queued for Kubo
//!
//! The directory must hold an index already: run `kunai-server removals` in
//! an empty one.

use anyhow::{Context, Result, bail};
use kunai_core::build::{self, Draft};
use kunai_core::cids;
use kunai_core::keys::Seed;
use kunai_core::lang::meta_for;
use rusqlite::{Connection, params};
use std::path::Path;
use std::time::{Instant, SystemTime};

/// Blocks each made-up pin holds.
const EACH: u64 = 500;

fn now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs()
}

fn mh(c: &cids::Cid) -> String {
    c.hash().digest().iter().map(|b| format!("{b:02x}")).collect()
}

fn open(data: &str) -> Result<Connection> {
    let p = Path::new(data).join("kunai.db");
    if !p.exists() {
        bail!("no index in {data}: run kunai-server removals there first");
    }
    let c = Connection::open(p)?;
    c.execute_batch("PRAGMA synchronous = OFF; PRAGMA cache_size = -1000000; PRAGMA foreign_keys = OFF;")?;
    // Sorting an index of millions of rows needs room, which /tmp may not have.
    c.execute_batch(&format!("PRAGMA temp_store_directory = '{data}'"))?;
    Ok(c)
}

fn held(data: &str, blocks: u64) -> Result<()> {
    let mut c = open(data)?;
    let t = now();
    c.execute_batch("DROP INDEX held_cid; DROP INDEX held_mh;")?;
    let mut pins: Vec<(String, u64)> = (0..blocks.div_ceil(EACH))
        .map(|i| {
            let h: String = cids::raw_cid(format!("pin {i} {t}").as_bytes()).to_string().chars().skip(4).collect();
            (format!("k51qzi5uqu5d{:0>50}", h.get(..50).unwrap_or(&h)), i)
        })
        .collect();
    pins.sort();
    for part in pins.chunks(2000) {
        let tx = c.transaction()?;
        for (pin, i) in part {
            // In the order of the primary key: a large index is written once.
            let mut own: Vec<(String, String)> = (0..EACH)
                .map(|b| {
                    let c = cids::raw_cid(format!("block {i} {b} {t}").as_bytes());
                    (c.to_string(), mh(&c))
                })
                .collect();
            own.sort();
            let (a, b) = (own[0].0.clone(), own[1].0.clone());
            tx.prepare_cached(
                "INSERT INTO pins (id, seq, head_cid, version_cid, latest_n, ipns, created, updated, ipns_put) VALUES (?1, 1, ?2, ?3, 1, zeroblob(400), ?4, ?4, ?4)",
            )?
            .execute(params![pin, a, b, t])?;
            tx.prepare_cached("INSERT INTO versions (pin, n, cid, content_cid, created, tree, files, bytes) VALUES (?1, 1, ?2, ?3, ?4, 0, 1, 1000)")?
                .execute(params![pin, b, own[2].0, t])?;
            for (cid, mh) in &own {
                tx.prepare_cached("INSERT INTO held (pin, cid, mh, size, count, data) VALUES (?1, ?2, ?3, 65536, 1, 1)")?.execute(params![pin, cid, mh])?;
            }
            tx.prepare_cached("INSERT INTO usage (pin, blocks, bytes) VALUES (?1, ?2, ?3)")?.execute(params![pin, EACH, EACH * 65536])?;
        }
        tx.commit()?;
    }
    c.execute_batch("CREATE INDEX held_cid ON held(cid); CREATE INDEX held_mh ON held(mh);")?;
    Ok(())
}

fn pins(data: &str, pins: u64, versions: usize) -> Result<()> {
    let mut c = open(data)?;
    let store = Path::new(data).join("store");
    std::fs::create_dir_all(store.join("ipfs"))?;
    std::fs::create_dir_all(store.join("ipns"))?;
    let threads = std::thread::available_parallelism()?.get() as u64;
    let (tx, rx) = std::sync::mpsc::sync_channel(256);
    for th in 0..threads {
        let (tx, store) = (tx.clone(), store.clone());
        std::thread::spawn(move || {
            let seed = Seed::generate();
            let make = |i: u64| -> Result<_> {
                let mut state = None;
                let mut rows = vec![];
                let mut last = None;
                for n in 0..versions {
                    let text = format!("pin {i} version {n}\n");
                    let d = Draft { text: text.as_bytes(), meta: meta_for("text", None), findings: vec![] };
                    let p = build::prepare_publish(&seed, i, state.as_ref(), &d, now())?;
                    let put = |cid: &cids::Cid, b: &[u8]| std::fs::write(store.join("ipfs").join(cid.to_string()), b);
                    put(&p.version_cid, &p.body.version)?;
                    let content = p.body.content.as_ref().context("a text has content")?;
                    put(&p.content_cid, content)?;
                    rows.push((p.version_cid, p.content_cid, p.body.version.len(), content.len()));
                    state = Some(kunai_core::verify::PinState {
                        pin: p.pin,
                        seq: p.seq,
                        head_record: p.head_cid,
                        version: p.version_cid,
                        latest_n: p.n,
                        record: kunai_core::verify::verify_version(&p.pin, &p.version_cid, &p.body.version)?,
                        schema: kunai_core::records::V4,
                        names: kunai_core::verify::verify_head(&p.pin, &p.head_cid, &p.body.head)?.names,
                    });
                    last = Some(p);
                }
                let p = last.context("at least one version")?;
                std::fs::write(store.join("ipfs").join(p.head_cid.to_string()), &p.body.head)?;
                std::fs::write(store.join("ipns").join(p.pin.to_string()), &p.body.ipns)?;
                let names = kunai_core::verify::verify_head(&p.pin, &p.head_cid, &p.body.head)?.names.context("a head has names")?;
                let main = names.refs.first().context("a new pin has a branch")?.0.to_vec();
                Ok((p.pin.to_string(), p.seq, p.head_cid, p.body.head.len(), p.body.ipns, rows, main))
            };
            for i in (th..pins).step_by(threads as usize) {
                if tx.send(make(i)).is_err() {
                    return;
                }
            }
        });
    }
    drop(tx);
    let t = now();
    let mut left = true;
    while left {
        let tx = c.transaction()?;
        for _ in 0..2000 {
            let Ok(p) = rx.recv() else {
                left = false;
                break;
            };
            let (pin, seq, head, head_len, ipns, rows, main) = p?;
            let newest = rows.last().context("at least one version")?.0.to_string();
            tx.prepare_cached(
                "INSERT INTO pins (id, seq, head_cid, version_cid, latest_n, ipns, created, updated, last_n) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?5)",
            )?
            .execute(params![pin, seq, head.to_string(), newest, rows.len() as u64, ipns, t])?;
            tx.prepare_cached("INSERT INTO refs (pin, handle, n) VALUES (?1, ?2, ?3)")?.execute(params![pin, main, rows.len() as u64])?;
            let mut hold = tx.prepare_cached("INSERT INTO held (pin, cid, mh, size, count, data) VALUES (?1, ?2, ?3, ?4, 1, ?5)")?;
            let mut bytes = head_len;
            hold.execute(params![pin, head.to_string(), mh(&head), head_len as u64, false])?;
            for (n, (v, body, a, b)) in rows.iter().enumerate() {
                tx.prepare_cached("INSERT INTO versions (pin, n, cid, content_cid, created, tree, files, bytes) VALUES (?1, ?2, ?3, ?4, ?5, 0, 1, ?6)")?
                    .execute(params![pin, n as u64 + 1, v.to_string(), body.to_string(), t, *b as u64])?;
                if n > 0 {
                    tx.prepare_cached("INSERT INTO parents (pin, n, i, parent) VALUES (?1, ?2, 0, ?3)")?.execute(params![pin, n as u64 + 1, n as u64])?;
                }
                hold.execute(params![pin, v.to_string(), mh(v), *a as u64, false])?;
                hold.execute(params![pin, body.to_string(), mh(body), *b as u64, true])?;
                bytes += a + b;
                tx.prepare_cached("INSERT INTO kubo_queue (pin, op, cid, first, last, created) VALUES (?1, 'put', ?2, ?3, ?3, ?4)")?.execute(params![
                    pin,
                    head.to_string(),
                    n as u64 + 1,
                    t
                ])?;
                tx.prepare_cached("INSERT INTO kubo_queue (pin, op, created) VALUES (?1, 'ipns', ?2)")?.execute(params![pin, t])?;
            }
            tx.prepare_cached("INSERT INTO usage (pin, blocks, bytes) VALUES (?1, ?2, ?3)")?.execute(params![pin, rows.len() as u64 * 2 + 1, bytes as u64])?;
        }
        tx.commit()?;
    }
    Ok(())
}

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let t = Instant::now();
    match a.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["held", data, n] => held(data, n.parse()?)?,
        ["pins", data, n, v] => pins(data, n.parse()?, v.parse()?)?,
        _ => bail!("usage: kunai-synth held <data dir> <blocks> | pins <data dir> <pins> <versions>"),
    }
    println!("made in {:.0?}", t.elapsed());
    Ok(())
}
