//! Serves the fixtures of IPFS's gateway conformance suite from kunai's own
//! router, store and index (scripts/gateway-conformance.sh). The fixtures
//! are other people's blocks, which no client could publish to a kunai
//! server; they are put into the store and the index by hand.
//!
//!     conformance <port> <data directory> <fixture.car> <name>.ipns-record...

use anyhow::{Context, Result};
use kunai_core::cids::Cid;
use kunai_server::{AppState, Config};

fn varint(b: &mut &[u8]) -> usize {
    let (mut n, mut shift) = (0, 0);
    while let Some((&x, rest)) = b.split_first() {
        *b = rest;
        n |= ((x & 0x7f) as usize) << shift;
        shift += 7;
        if x & 0x80 == 0 {
            break;
        }
    }
    n
}

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let port = args.next().context("port")?;
    let mut cfg = Config::for_tests(&args.next().context("data directory")?, None);
    cfg.public_url = format!("http://127.0.0.1:{port}");
    let s = AppState::open(cfg).await?;
    for file in args {
        let name = std::path::Path::new(&file).file_stem().context("a file name")?.to_string_lossy().into_owned();
        let bytes = std::fs::read(&file)?;
        if file.ends_with(".ipns-record") {
            let pin = name.split('_').next().unwrap_or(&name);
            s.store.put_ipns(pin, &bytes).await?;
            s.db.conn().execute(
                "INSERT OR REPLACE INTO pins (id, seq, head_cid, version_cid, latest_n, ipns, created, updated) VALUES (?1, 1, '', '', 1, ?2, 0, 0)",
                rusqlite::params![pin, bytes],
            )?;
            println!("record {pin}");
            continue;
        }
        let mut rest = &bytes[..];
        let header = varint(&mut rest);
        rest = &rest[header..];
        while !rest.is_empty() {
            let n = varint(&mut rest);
            let (mut block, after) = rest.split_at(n);
            rest = after;
            let cid = Cid::read_bytes(&mut block)?.to_string();
            s.store.put_block(&cid, block).await?;
            s.db.conn().execute("INSERT OR REPLACE INTO held VALUES ('fixture', ?1, '', ?2, 1, 1)", rusqlite::params![cid, block.len()])?;
            println!("block {cid}");
        }
    }
    println!("store {} {}", s.cfg.blockstore, s.cfg.s3_bucket.as_deref().unwrap_or("-"));
    kunai_server::serve(tokio::net::TcpListener::bind(format!("127.0.0.1:{port}")).await?, s).await
}
