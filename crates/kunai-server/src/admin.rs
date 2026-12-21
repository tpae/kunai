//! Operator commands: denylist, recovery, backup and restore.
//!
//! | Lost             | Rebuilt by                                   |
//! | ---------------- | -------------------------------------------- |
//! | Index database   | `reindex`: version and IPNS records in the block store |
//! | Block store      | `restore-store`: Kubo's pinned blocks         |
//! | Kubo datastore   | `resync-kubo`: re-put every block from the store |

use crate::api::now;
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
/// and every block that is now denied is unpinned from Kubo so the network
/// stops fetching it from here; with `KUNAI_DENY_PURGE=1` it is also deleted
/// from the block store. A block is denied if its CID is, or if every pin
/// and version that references it is (see `Db::block_servable`): a block
/// that another pin still uses keeps being served for that pin.
/// Denying a public version record also denies its content block: the
/// version CID is what an operator sees in a `/v/<cid>` link, and the text
/// is in the content block. A private version's ciphertext is not denied
/// by CID, because anyone can publish a copy of someone else's ciphertext
/// under their own key (DECISIONS D59).
pub async fn deny(cfg: Config, target: &str, reason: &str) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let t = normalize(target)?;
    let mut targets = vec![t.clone()];
    let version = s.db.version_by_cid(&t)?;
    if let Some(v) = &version {
        let public = s.db.pin(&v.pin)?.is_some_and(|p| !p.private);
        if public {
            targets.push(v.content_cid.clone());
        }
    }
    for x in &targets {
        s.db.conn().execute(
            "INSERT OR REPLACE INTO denylist (target, reason, created) VALUES (?1, ?2, ?3)",
            params![x, if x == &t { reason.to_string() } else { format!("content of {t}: {reason}") }, now()],
        )?;
    }
    let purge = s.cfg.deny_purge;
    let mut urls = vec![];
    let candidates: Vec<String> = if PinId::parse(&t).is_ok() {
        for v in s.db.versions(&t)? {
            urls.extend(crate::api::version_urls(&s, &t, &v));
        }
        urls.extend(crate::api::latest_urls(&s, &t));
        s.db.cids_of(&t)?
    } else if let Some(v) = &version {
        urls.extend(crate::api::version_urls(&s, &v.pin, v));
        urls.extend(crate::api::latest_urls(&s, &v.pin));
        vec![v.cid.clone(), v.content_cid.clone()]
    } else {
        for r in s.db.refs(&t)? {
            urls.extend(crate::api::latest_urls(&s, &r.pin));
        }
        vec![t.clone()]
    };
    let mut evicted = 0;
    for c in &candidates {
        urls.push(s.url(&format!("/api/v1/blocks/{c}")));
        if s.db.block_servable(c)? == Some(true) {
            continue; // still used by a pin that is not denied
        }
        crate::api::evict(&s, c, purge).await.map_err(|e| anyhow::anyhow!("{e:?}"))?;
        evicted += 1;
    }
    urls.sort();
    urls.dedup();
    let failed = s.purge_now(urls).await;
    println!(
        "denied {} ({evicted} block(s) {}, {} still used elsewhere){}",
        targets.join(" and "),
        if purge { "deleted" } else { "unpinned from Kubo" },
        candidates.len() - evicted,
        if failed > 0 { format!("; {failed} Cloudflare purge request(s) failed, see the log") } else { String::new() }
    );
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

/// Rebuild pins, versions and block references from the IPNS and version
/// records in the block store. A version is removed if its content block is
/// missing or a tombstone records its unpinning. Aliases, keychains and the denylist are not in the
/// block store and come from backups.
pub async fn reindex(cfg: Config) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let t = now();
    let (mut pins, mut versions) = (0, 0);
    let tombstones: std::collections::HashSet<(String, u64)> = s.store.list_tombstones().await?.into_iter().collect();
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
            let present = !tombstones.contains(&(pin.to_string(), v.n)) && s.store.get_block(&v.body_cid().to_string()).await?.is_some();
            rows.push((c.to_string(), v.clone(), present));
        }
        let mut c = s.db.conn();
        let tx = c.transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO pins (id, private, seq, head_cid, version_cid, latest_n, generation, ipns, created, updated, removed)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0)",
            params![ps, head.is_private(), head.seq, hs, latest_cid.to_string(), latest.n, head.generation, rec.to_vec(), chain.last().unwrap().1.created, t],
        )?;
        tx.execute("DELETE FROM refs WHERE pin = ?1", [&ps])?;
        crate::db::add_ref(&tx, &hs, &ps, 0, "head")?;
        for (vc, v, present) in rows {
            let m = v.meta.as_ref();
            tx.execute(
                "INSERT OR REPLACE INTO versions (pin, n, cid, content_cid, created, title, mime, lang, removed)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![ps, v.n, vc, v.body_cid().to_string(), v.created, m.and_then(|m| m.title.clone()), m.map(|m| m.mime.clone()), m.and_then(|m| m.lang.clone()), !present],
            )?;
            crate::db::add_ref(&tx, &vc, &ps, v.n, "version")?;
            if present {
                crate::db::add_ref(&tx, &v.body_cid().to_string(), &ps, v.n, "content")?;
            }
            versions += 1;
        }
        tx.commit()?;
        pins += 1;
    }
    println!("reindexed {pins} pins, {versions} versions");
    Ok(())
}

/// Put every served block into Kubo and pin it directly, then republish
/// every IPNS record. Also upgrades a Kubo node pinned by kunai before
/// schema 1: recursive pins become direct pins, and content of unpinned
/// versions that a recursive head pin was still keeping is removed.
pub async fn resync_kubo(cfg: Config) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let k = s.kubo.clone().context("KUNAI_KUBO_API is not set")?;
    crate::api::retry_kubo_unpins(&s).await;
    let (mut n, mut converted, mut removed) = (0, 0, 0);
    let live = s.db.live_cids()?;
    let mut served = vec![];
    for cid in &live {
        if s.db.block_servable(cid)? != Some(true) {
            continue;
        }
        let Some(b) = s.store.get_block(cid).await? else {
            eprintln!("missing from store: {cid}");
            continue;
        };
        let codec = if cids::parse(cid)?.codec() == cids::RAW { "raw" } else { "dag-cbor" };
        k.put_block(cid, codec, &b).await?;
        served.push(cid.clone());
        n += 1;
    }
    // Only once every served block has its own pin can a recursive pin go.
    for cid in &served {
        converted += k.make_direct(cid).await? as usize;
    }
    // Content of removed versions that nothing references any more.
    let orphans: Vec<String> = {
        let c = s.db.conn();
        let mut st = c.prepare("SELECT DISTINCT content_cid FROM versions WHERE removed = 1 AND content_cid NOT IN (SELECT cid FROM refs)")?;
        st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for cid in orphans {
        let shared_hash = s.db.same_hash(&cid)?.iter().any(|o| served.contains(o));
        if k.has_block(&cid).await && !shared_hash {
            match k.unpin(&cid, true).await {
                Ok(()) => removed += 1,
                Err(e) => eprintln!("could not remove {cid} from Kubo: {e}"),
            }
        }
    }
    let r = s.republish_all().await;
    println!("re-put {n} blocks into Kubo ({converted} recursive pins made direct, {removed} unreferenced blocks removed); ipns {} ok, {} failed", r.ok, r.failed);
    Ok(())
}

pub async fn restore_store(cfg: Config) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let k = s.kubo.clone().context("KUNAI_KUBO_API is not set")?;
    let (mut n, mut missing, mut denied) = (0, 0, 0);
    for cid in s.db.live_cids()? {
        if s.db.block_servable(&cid)? != Some(true) {
            denied += 1;
            continue;
        }
        // Kubo's local copy only: never fetched from the network.
        let b = match k.get_block(&cid).await {
            Ok(b) => b,
            Err(e) => {
                eprintln!("not in Kubo: {cid} ({e})");
                missing += 1;
                continue;
            }
        };
        cids::check(&cids::parse(&cid)?, &b)?;
        s.store.put_block(&cid, &b).await?;
        n += 1;
    }
    for p in s.db.live_pins()? {
        s.store.put_ipns(&p.id, &p.ipns).await?;
    }
    println!("restored {n} blocks from Kubo into the block store; {missing} not in Kubo, {denied} denied and skipped");
    if missing > 0 {
        bail!("{missing} block(s) could not be restored");
    }
    Ok(())
}

/// Write a backup to `dir`: a consistent snapshot of the index database
/// (the only copy of aliases, keychains and the denylist), then every block
/// and IPNS record the snapshot refers to. Safe while the server runs.
/// Blocks are immutable, so a block already in `dir` is not copied again:
/// running it nightly into the same directory is incremental.
pub async fn backup(cfg: Config, dir: &str) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let root = std::path::Path::new(dir);
    std::fs::create_dir_all(root.join("store/blocks"))?;
    std::fs::create_dir_all(root.join("store/ipns"))?;
    // 1. The database first, so every block it names exists below (blocks
    //    published after the snapshot are copied too, and are harmless).
    let tmp = root.join("kunai.db.tmp");
    let _ = std::fs::remove_file(&tmp);
    s.db.conn().execute("VACUUM INTO ?1", [tmp.to_str().context("backup path is not UTF-8")?])?;
    std::fs::rename(&tmp, root.join("kunai.db"))?;
    // 2. Blocks, checked against their CIDs on the way.
    let (mut copied, mut kept, mut missing) = (0, 0, 0);
    for cid in s.db.live_cids()? {
        let path = root.join("store/blocks").join(&cid);
        if path.exists() {
            kept += 1;
            continue;
        }
        match s.store.get_block(&cid).await? {
            Some(b) => {
                cids::check(&cids::parse(&cid)?, &b)?;
                write_atomic(&path, &b)?;
                copied += 1;
            }
            None => missing += 1, // unpinned or denied with purge
        }
    }
    // 3. Tombstones of unpinned versions, which reindex needs.
    let mut tombs = 0;
    for (pin, n) in s.store.list_tombstones().await? {
        let d = root.join("store/removed").join(PinId::parse(&pin)?.to_string());
        std::fs::create_dir_all(&d)?;
        std::fs::write(d.join(n.to_string()), b"")?;
        tombs += 1;
    }
    // 4. The latest IPNS record of each pin (these change; always rewritten).
    let mut ipns = 0;
    for (name, rec) in s.store.list_ipns().await? {
        let pin = PinId::parse(&name)?.to_string();
        write_atomic(&root.join("store/ipns").join(pin), &rec)?;
        ipns += 1;
    }
    let summary = format!("kunai backup\ncreated {}\nblocks copied {copied}, already present {kept}, not in store {missing}\nipns records {ipns}\ntombstones {tombs}\n", now());
    std::fs::write(root.join("BACKUP.txt"), &summary)?;
    print!("{summary}");
    Ok(())
}

fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Restore a backup written by `backup` into the configured data directory
/// and block store. Run it with the server stopped. Refuses to replace an
/// existing index database unless `force` is set. Kubo is not touched: run
/// `resync-kubo` afterwards to pin everything there again.
pub async fn restore(cfg: Config, dir: &str, force: bool) -> Result<()> {
    let root = std::path::Path::new(dir);
    let db_src = root.join("kunai.db");
    if !db_src.exists() {
        bail!("{} has no kunai.db; is it a kunai backup?", root.display());
    }
    std::fs::create_dir_all(&cfg.data)?;
    let db_dst = std::path::Path::new(&cfg.data).join("kunai.db");
    if db_dst.exists() && !force {
        bail!("{} exists; stop the server and pass --force to replace it", db_dst.display());
    }
    for ext in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{ext}", db_dst.display()));
    }
    std::fs::copy(&db_src, &db_dst)?;
    let s = AppState::open(cfg).await?;
    let (mut blocks, mut ipns) = (0, 0);
    for e in std::fs::read_dir(root.join("store/blocks"))? {
        let e = e?;
        let name = e.file_name().into_string().map_err(|_| anyhow::anyhow!("bad file name in backup"))?;
        let Ok(cid) = cids::parse(&name) else { continue }; // leftovers such as *.tmp
        let b = std::fs::read(e.path())?;
        cids::check(&cid, &b).with_context(|| format!("{name} in the backup is corrupt"))?;
        s.store.put_block(&cid.to_string(), &b).await?;
        blocks += 1;
    }
    for e in std::fs::read_dir(root.join("store/ipns"))? {
        let e = e?;
        let name = e.file_name().into_string().map_err(|_| anyhow::anyhow!("bad file name in backup"))?;
        let Ok(pin) = PinId::parse(&name) else { continue };
        let rec = std::fs::read(e.path())?;
        verify::verify_ipns(&pin, &rec, now()).with_context(|| format!("IPNS record of {pin} in the backup does not verify"))?;
        s.store.put_ipns(&pin.to_string(), &rec).await?;
        ipns += 1;
    }
    let removed = root.join("store/removed");
    if removed.exists() {
        for e in std::fs::read_dir(&removed)? {
            let e = e?;
            let Ok(pin) = PinId::parse(&e.file_name().to_string_lossy()) else { continue };
            for f in std::fs::read_dir(e.path())? {
                if let Ok(n) = f?.file_name().to_string_lossy().parse::<u64>() {
                    s.store.put_tombstone(&pin.to_string(), n).await?;
                }
            }
        }
    }
    println!("restored the index, {blocks} blocks and {ipns} IPNS records; run resync-kubo to pin them in Kubo again");
    Ok(())
}

pub async fn healthcheck(cfg: Config) -> Result<()> {
    let port = cfg.bind.rsplit(':').next().context("KUNAI_BIND has no port")?;
    let r = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(4))
        .no_proxy()
        .build()?
        .get(format!("http://127.0.0.1:{port}/healthz"))
        .send()
        .await?;
    if !r.status().is_success() {
        bail!("healthz answered {}", r.status());
    }
    Ok(())
}
