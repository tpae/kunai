//! Operator commands: denylist and recovery.
//!
//! | Lost             | Rebuilt by                                   |
//! | ---------------- | -------------------------------------------- |
//! | Index database   | `reindex`: version and IPNS records in the block store |
//! | Block store      | `restore-store`: Kubo's pinned blocks         |
//! | Kubo datastore   | `resync-kubo`: re-put every block from the store |

use crate::api::{drop_block, now};
use crate::config::Config;
use crate::state::AppState;
use anyhow::{Context, Result, bail};
use kunai_core::cids;
use kunai_core::pinid::PinId;
use kunai_core::verify;
use rusqlite::params;

fn normalize(target: &str) -> Result<String> {
    if let Ok(p) = PinId::parse(target) {
        return Ok(p.to_string());
    }
    if let Ok(c) = cids::parse(target) {
        return Ok(c.to_string());
    }
    bail!("{target} is neither a pin ID nor a CID")
}

/// Denylist a pin or CID. It stops being served or accepted for publishing,
/// is unpinned from Kubo so the network stops fetching it from here, and
/// with `KUNAI_DENY_PURGE=1` is also deleted from the block store.
pub async fn deny(cfg: Config, target: &str, reason: &str) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let t = normalize(target)?;
    s.db.conn().execute(
        "INSERT OR REPLACE INTO denylist (target, reason, created) VALUES (?1, ?2, ?3)",
        params![t, reason, now()],
    )?;
    let purge = std::env::var("KUNAI_DENY_PURGE").is_ok_and(|v| v == "1");
    let blocks: Vec<String> = if PinId::parse(&t).is_ok() {
        s.db.blocks_of(&t)?.into_iter().map(|(c, _)| c).collect()
    } else {
        vec![t.clone()]
    };
    for c in &blocks {
        if purge {
            drop_block(&s, c).await;
        } else if let Some(k) = &s.kubo {
            k.unpin(c).await.ok();
        }
    }
    let mut urls = vec![];
    for c in &blocks {
        urls.push(s.url(&format!("/api/v1/blocks/{c}")));
        urls.push(s.url(&format!("/v/{c}/raw")));
    }
    if PinId::parse(&t).is_ok() {
        urls.push(s.url(&format!("/p/{t}/raw")));
    }
    s.purge(urls);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    println!("denied {t} ({} block(s) {})", blocks.len(), if purge { "deleted" } else { "unpinned from Kubo" });
    Ok(())
}

pub async fn allow(cfg: Config, target: &str) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let t = normalize(target)?;
    let n = s.db.conn().execute("DELETE FROM denylist WHERE target = ?1", [&t])?;
    println!("{}", if n == 1 { format!("allowed {t}; run resync-kubo to pin it again") } else { format!("{t} was not denied") });
    Ok(())
}

pub async fn list_denied(cfg: Config) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let c = s.db.conn();
    let mut st = c.prepare("SELECT target, reason, created FROM denylist ORDER BY created")?;
    for r in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, u64>(2)?)))? {
        let (t, reason, created) = r?;
        println!("{created}\t{t}\t{reason}");
    }
    Ok(())
}

/// Rebuild pins, versions and block rows from the IPNS and version records
/// in the block store. Aliases, keychains and the denylist are not in the
/// block store and come from backups.
pub async fn reindex(cfg: Config) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let t = now();
    let (mut pins, mut versions) = (0, 0);
    for (name, rec) in s.store.list_ipns().await? {
        let pin = PinId::parse(&name).with_context(|| format!("bad ipns object {name}"))?;
        let info = match verify::verify_ipns(&pin, &rec, t) {
            Ok(i) => i,
            Err(e) => {
                eprintln!("skip {pin}: {e}");
                continue;
            }
        };
        let hs = info.head.to_string();
        let hbytes = s.store.get_block(&hs).await?.context("head record missing from store")?;
        let head = verify::verify_head(&pin, &info.head, &hbytes)?;
        let mut cur = Some(head.head);
        let mut chain = vec![];
        while let Some(c) = cur {
            let vb = s.store.get_block(&c.to_string()).await?.with_context(|| format!("version {c} missing"))?;
            let v = verify::verify_version(&pin, &c, &vb)?;
            cur = v.prev;
            chain.push((c, v));
        }
        let (latest_cid, latest) = &chain[0];
        let ps = pin.to_string();
        let mut rows = vec![];
        for (c, v) in &chain {
            let present = s.store.get_block(&v.content.to_string()).await?.is_some();
            rows.push((c.to_string(), v.clone(), present));
        }
        let mut c = s.db.conn();
        let tx = c.transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO pins (id, private, seq, head_cid, version_cid, latest_n, generation, ipns, created, updated, removed)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0)",
            params![ps, head.is_private(), head.seq, hs, latest_cid.to_string(), latest.n, head.generation, rec.to_vec(), chain.last().unwrap().1.created, t],
        )?;
        tx.execute("INSERT OR REPLACE INTO blocks (cid, pin, kind) VALUES (?1, ?2, 'head')", params![hs, ps])?;
        for (vc, v, present) in rows {
            let m = v.meta.as_ref();
            tx.execute(
                "INSERT OR REPLACE INTO versions (pin, n, cid, content_cid, created, title, mime, lang, removed)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![ps, v.n, vc, v.content.to_string(), v.created, m.and_then(|m| m.title.clone()), m.map(|m| m.mime.clone()), m.and_then(|m| m.lang.clone()), !present],
            )?;
            tx.execute("INSERT OR REPLACE INTO blocks (cid, pin, kind) VALUES (?1, ?2, 'version')", params![vc, ps])?;
            if present {
                tx.execute("INSERT OR REPLACE INTO blocks (cid, pin, kind) VALUES (?1, ?2, 'content')", params![v.content.to_string(), ps])?;
            }
            versions += 1;
        }
        tx.commit()?;
        pins += 1;
    }
    println!("reindexed {pins} pins, {versions} versions");
    Ok(())
}

pub async fn resync_kubo(cfg: Config) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let k = s.kubo.clone().context("KUNAI_KUBO_API is not set")?;
    let mut n = 0;
    for (cid, pin, _) in s.db.all_blocks()? {
        if s.db.denied(&[&pin, &cid])? {
            continue;
        }
        let Some(b) = s.store.get_block(&cid).await? else {
            eprintln!("missing from store: {cid}");
            continue;
        };
        let codec = if cids::parse(&cid)?.codec() == cids::RAW { "raw" } else { "dag-cbor" };
        k.put_block(&cid, codec, &b).await?;
        n += 1;
    }
    let (ok, failed) = s.republish_all().await;
    println!("re-put {n} blocks into Kubo; ipns {ok} ok, {failed} failed");
    Ok(())
}

pub async fn restore_store(cfg: Config) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let k = s.kubo.clone().context("KUNAI_KUBO_API is not set")?;
    let mut n = 0;
    for (cid, _, _) in s.db.all_blocks()? {
        let b = k.get_block(&cid).await?;
        cids::check(&cids::parse(&cid)?, &b)?;
        s.store.put_block(&cid, &b).await?;
        n += 1;
    }
    for p in s.db.live_pins()? {
        s.store.put_ipns(&p.id, &p.ipns).await?;
    }
    println!("restored {n} blocks from Kubo into the block store");
    Ok(())
}
