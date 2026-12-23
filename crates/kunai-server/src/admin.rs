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

/// Denylist a pin or CID. It stops being served or accepted for publishing
/// at once. Its pins in Kubo are queued for removal in the same
/// transaction, and Kubo deletes the blocks at its next collection
/// (`collect` runs one now). They are deleted from the block store, which is
/// what the block address serves, before the command ends. A block is denied
/// if its CID is, or if every pin and version that references it is (see
/// `Db::block_servable`): a block that another pin still uses keeps being
/// served for that pin.
/// Denying a version denies its record. A single file's content block is
/// not denied by CID with it, because anyone can publish a copy of someone
/// else's ciphertext under their own key (DECISIONS D59).
pub async fn deny(cfg: Config, target: &str, reason: &str) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let t = normalize(target)?;
    let mut own = vec![];
    let mut urls = vec![];
    let mut candidates = vec![];
    // Repositories that have the denied block inside: Kubo pins them whole
    // or not at all.
    let mut withheld = vec![];
    let version = s.db.version_by_cid(&t)?;
    if PinId::parse(&t).is_ok() {
        for v in s.db.versions(&t)? {
            urls.extend(crate::api::version_urls(&s, &v));
        }
        urls.extend(crate::api::latest_urls(&s, &t));
        candidates = s.db.cids_of(&t)?;
    } else if let Some(v) = &version {
        urls.extend(crate::api::version_urls(&s, v));
        urls.extend(crate::api::latest_urls(&s, &v.pin));
        candidates.extend([v.cid.clone(), v.content_cid.clone()]);
        if v.tree {
            // A repository version: the blocks of its tree that no other
            // live version of any pin uses are denied with it (D86).
            own = only_in_version(&s, v).await?;
            candidates.extend(own.iter().cloned());
        }
    } else {
        let mut roots = vec![];
        for p in s.db.holders(&t)? {
            urls.extend(crate::api::latest_urls(&s, &p));
            roots.extend(s.db.versions(&p)?.into_iter().filter(|v| v.tree && !v.removed).map(|v| (p.clone(), v.content_cid)));
        }
        let all: Vec<String> = roots.iter().map(|r| r.1.clone()).collect();
        let having: std::collections::HashSet<String> = crate::kubo_queue::roots_with(&s, &all, &t).await?.into_iter().collect();
        withheld = roots.into_iter().filter(|r| having.contains(&r.1)).collect();
        candidates.push(t.clone());
    }
    {
        let mut c = s.db.conn();
        let tx = c.transaction()?;
        let add = |x: &str, why: String| {
            tx.execute("INSERT OR REPLACE INTO denylist (target, reason, created) VALUES (?1, ?2, ?3)", params![x, why, now()])
        };
        add(&t, reason.to_string())?;
        for b in &own {
            add(b, format!("part of {t}: {reason}"))?;
        }
        // Whatever is still wanted by then keeps its pin.
        if PinId::parse(&t).is_ok() {
            crate::grants::delete_of_pin(&tx, &t)?;
            crate::kubo_queue::drop_pin(&s, &tx, &t)?;
        } else if let Some(v) = &version {
            crate::grants::delete_of_version(&tx, &v.cid)?;
            crate::kubo_queue::unpin(&s, &tx, &v.pin, &v.cid)?;
            crate::kubo_queue::unpin(&s, &tx, &v.pin, &v.content_cid)?;
        } else {
            crate::kubo_queue::unpin(&s, &tx, "", &t)?;
            for (pin, root) in &withheld {
                tx.execute("INSERT OR IGNORE INTO kubo_withheld (root, target) VALUES (?1, ?2)", params![root, t])?;
                crate::kubo_queue::unpin(&s, &tx, pin, root)?;
            }
        }
        tx.commit()?;
        crate::grants::erase(&c);
    }
    let mut evicted: Vec<String> = vec![];
    for c in &candidates {
        urls.extend(s.block_urls(c));
        // A block still used by a pin that is not denied stays.
        if s.db.block_servable(c)? != Some(true) {
            evicted.push(c.clone());
        }
    }
    // Always deleted, at once: the block address may be the store itself,
    // which knows no denylist. The index rows stay, so the denied block is known.
    let kept = s.store.delete_blocks(&evicted).await;
    for (c, e) in &kept {
        tracing::error!("delete {c}: {e}");
    }
    if PinId::parse(&t).is_ok() {
        s.store.delete_ipns(&t).await?;
    }
    urls.sort();
    urls.dedup();
    let failed = s.purge_now(urls).await;
    println!(
        "denied {} ({} block(s) deleted from the block store, {} still used elsewhere){}{}",
        t,
        evicted.len() - kept.len(),
        candidates.len() - evicted.len(),
        if failed > 0 { format!("; {failed} CDN purge request(s) failed, see the log") } else { String::new() },
        if s.kubo.is_some() {
            format!(
                "\nKubo drops them within {} s of now while it is up; `kunai-server collect` does it at once",
                s.cfg.kubo_gc_ceiling_secs
            )
        } else {
            String::new()
        }
    );
    if !kept.is_empty() {
        bail!("{} block(s) could not be deleted from the block store and may still be served at the block address: run this again", kept.len());
    }
    Ok(())
}

/// Delete what was removed from Kubo now, without waiting for the minimum
/// gap between collections.
pub async fn collect(cfg: Config) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let r = crate::kubo_queue::force(&s).await?;
    println!("Kubo deleted {} unpinned blocks in {:.1} s", r["removed"], r["secs"].as_f64().unwrap_or(0.0));
    let left: u64 = s.db.conn().query_row("SELECT count(*) FROM kubo_queue WHERE op IN ('unpin', 'drop')", [], |r| r.get(0))?;
    if left > 0 {
        bail!("{left} removal(s) are still queued for Kubo; see the server's log and run this again");
    }
    Ok(())
}

/// The blocks of a repository version that no other live version uses:
/// not held by another pin, and not reachable from another live version
/// of the same pin. An operator command, so it may read the pin's trees.
async fn only_in_version(s: &AppState, v: &crate::db::VersionRow) -> Result<Vec<String>> {
    let mut mine = std::collections::HashSet::new();
    crate::gc::tree_blocks(s, &v.content_cid, &mut mine).await?;
    let mut others = std::collections::HashSet::new();
    for o in s.db.versions(&v.pin)? {
        if o.cid != v.cid && !o.removed && o.tree {
            crate::gc::tree_blocks(s, &o.content_cid, &mut others).await?;
        }
    }
    let mut out = vec![];
    for b in mine {
        if b == v.content_cid || others.contains(&b) {
            continue;
        }
        if s.db.holders(&b)?.iter().all(|p| p == &v.pin) {
            out.push(b);
        }
    }
    out.sort();
    Ok(out)
}

/// Take a pin or CID off the denylist. Its blocks were deleted with the
/// takedown: only a backup, or its owner publishing it as a new pin, brings
/// the content back.
pub async fn allow(cfg: Config, target: &str) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let t = normalize(target)?;
    let n = s.db.conn().execute("DELETE FROM denylist WHERE target = ?1", [&t])?;
    s.db.conn().execute("DELETE FROM kubo_withheld WHERE target = ?1", [&t])?;
    println!("{}", if n == 1 { format!("allowed {t}. Its blocks were deleted when it was denied: restore them from a backup, then run resync-kubo") } else { format!("{t} was not denied") });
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

/// Rebuild pins, versions and held blocks from the IPNS and version
/// records in the block store. A version is removed if its content block
/// or root tree is missing or a tombstone records its unpinning. A
/// repository's blocks are found by walking the trees of its live
/// versions; each block's count is the number of live versions naming it
/// plus the number of links to it from the pin's other blocks. Grants,
/// keychains, claims, account plans and the denylist are not in the block
/// store and come from backups.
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
        let Some(hbytes) = s.store.get_block(&hs).await? else {
            eprintln!("skip {pin}: its head record {hs} is not in the store");
            continue;
        };
        let head = verify::verify_head(&pin, &info.head, &hbytes)?;
        let mut cur = Some(head.head);
        let mut chain = vec![];
        while let Some(c) = cur {
            // A takedown deletes a version's record, and with it the way
            // to the versions before it.
            let Some(vb) = s.store.get_block(&c.to_string()).await? else {
                eprintln!("{pin}: version record {c} is not in the store; it and the versions before it are left out");
                break;
            };
            let v = verify::verify_version(&pin, &c, &vb)?;
            cur = v.prev;
            chain.push((c, v, vb.len() as u64));
        }
        let Some((latest_cid, latest, _)) = chain.first() else { continue };
        let ps = pin.to_string();
        let mut rows = vec![];
        // Held data blocks: (count, size), found by walking each live body.
        let mut held: std::collections::BTreeMap<String, (i64, u64)> = Default::default();
        let mut walked = std::collections::HashSet::new();
        for (c, v, vsize) in &chain {
            let body = v.body_cid().to_string();
            let present = !tombstones.contains(&(pin.to_string(), v.n)) && s.store.get_block(&body).await?.is_some();
            if present {
                held.entry(body.clone()).or_insert((0, 0)).0 += 1;
                let mut stack = vec![body];
                while let Some(b) = stack.pop() {
                    if !walked.insert(b.clone()) {
                        continue;
                    }
                    let Some(bytes) = s.store.get_block(&b).await? else {
                        eprintln!("{pin}: block {b} is missing from the store");
                        continue;
                    };
                    held.entry(b.clone()).or_insert((0, 0)).1 = bytes.len() as u64;
                    for l in crate::gc::links(&cids::parse(&b)?, &bytes) {
                        let l = l.to_string();
                        held.entry(l.clone()).or_insert((0, 0)).0 += 1;
                        stack.push(l);
                    }
                }
            }
            rows.push((c.to_string(), v.clone(), present, *vsize));
        }
        let mut c = s.db.conn();
        let tx = c.transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO pins (id, seq, head_cid, version_cid, latest_n, ipns, created, updated, removed)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0)",
            params![ps, head.seq, hs, latest_cid.to_string(), latest.n, rec.to_vec(), chain.last().unwrap().1.created, t],
        )?;
        tx.execute("DELETE FROM held WHERE pin = ?1", [&ps])?;
        tx.execute("DELETE FROM usage WHERE pin = ?1", [&ps])?;
        crate::db::hold(&tx, &ps, &hs, Some(hbytes.len() as u64), false, 1)?;
        for (vc, v, present, vsize) in rows {
            // Files and bytes of a repository version are filled in again
            // only for versions published after the reindex.
            let (files, bytes) = if v.is_tree() { (None, None) } else { (Some(1u64), held.get(&v.body_cid().to_string()).map(|h| h.1.saturating_sub(kunai_core::SEAL_OVERHEAD as u64))) };
            tx.execute(
                "INSERT OR REPLACE INTO versions (pin, n, cid, content_cid, created, removed, tree, files, bytes)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![ps, v.n, vc, v.body_cid().to_string(), v.created, !present, v.is_tree(), files, bytes],
            )?;
            crate::db::hold(&tx, &ps, &vc, Some(vsize), false, 1)?;
            versions += 1;
        }
        for (cid, (count, size)) in &held {
            crate::db::hold(&tx, &ps, cid, Some(*size), true, *count)?;
        }
        tx.commit()?;
        pins += 1;
    }
    println!("reindexed {pins} pins, {versions} versions");
    Ok(())
}

/// Put every served block into Kubo, then republish every IPNS record: a
/// `sync` for every live pin, and an unpin for everything a removed version
/// may have left pinned, through the same queue as every other change (a
/// running server works on it; without one, this command does). Ends with a collection, so nothing
/// unreferenced is left.
pub async fn resync_kubo(cfg: Config) -> Result<()> {
    let s = AppState::open(cfg).await?;
    s.kubo.as_ref().context("KUNAI_KUBO_API is not set")?;
    let (pins, blocks) = {
        let mut c = s.db.conn();
        let tx = c.transaction()?;
        let rows: Vec<(String, bool)> = tx
            .prepare("SELECT id, removed FROM pins ORDER BY id")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (pin, removed) in &rows {
            if *removed {
                crate::kubo_queue::drop_pin(&s, &tx, pin)?;
                continue;
            }
            crate::kubo_queue::sync(&tx, pin)?;
            let gone: Vec<String> = tx
                .prepare_cached("SELECT DISTINCT content_cid FROM versions WHERE pin = ?1 AND removed = 1")?
                .query_map([pin], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for cid in gone {
                crate::kubo_queue::unpin(&s, &tx, pin, &cid)?;
            }
        }
        let blocks: u64 = tx.query_row("SELECT count(DISTINCT cid) FROM held", [], |r| r.get(0))?;
        tx.commit()?;
        (rows.iter().filter(|r| !r.1).count(), blocks)
    };
    crate::kubo_queue::settle(&s).await?;
    let gc = crate::kubo_queue::force(&s).await?;
    let r = s.republish_all().await;
    println!(
        "re-put {pins} pins ({blocks} blocks) into Kubo; {} unreferenced blocks removed; ipns {} ok, {} failed",
        gc["removed"], r.ok, r.failed
    );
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
/// (the only copy of keychains, claims and the denylist), then every block
/// and IPNS record the snapshot refers to. Safe while the server runs.
/// Blocks are immutable, so a block already in `dir` is not copied again:
/// running it nightly into the same directory is incremental.
pub async fn backup(cfg: Config, dir: &str) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let root = std::path::Path::new(dir);
    std::fs::create_dir_all(root.join("store/ipfs"))?;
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
        let path = root.join("store/ipfs").join(&cid);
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
///
/// Share links are dropped unless `keep_grants` is set: a backup does not
/// know which were revoked after it was made.
pub async fn restore(cfg: Config, dir: &str, force: bool, keep_grants: bool) -> Result<()> {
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
    crate::db::check_file(&db_src).with_context(|| format!("the backup in {}", root.display()))?;
    for ext in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{ext}", db_dst.display()));
    }
    std::fs::copy(&db_src, &db_dst)?;
    let s = AppState::open(cfg).await?;
    let mut dropped = 0;
    if !keep_grants {
        let c = s.db.conn();
        dropped = c.execute("DELETE FROM grants", [])?;
        crate::grants::erase(&c);
    }
    let (mut blocks, mut ipns) = (0, 0);
    for e in std::fs::read_dir(root.join("store/ipfs"))? {
        let e = e?;
        let name = e.file_name().into_string().map_err(|_| anyhow::anyhow!("bad file name in backup"))?;
        let Ok(cid) = cids::parse(&name) else {
            continue;
        }; // leftovers such as *.tmp
        let b = std::fs::read(e.path())?;
        cids::check(&cid, &b).with_context(|| format!("{name} in the backup is corrupt"))?;
        s.store.put_block(&cid.to_string(), &b).await?;
        blocks += 1;
    }
    for e in std::fs::read_dir(root.join("store/ipns"))? {
        let e = e?;
        let name = e.file_name().into_string().map_err(|_| anyhow::anyhow!("bad file name in backup"))?;
        let Ok(pin) = PinId::parse(&name) else {
            continue;
        };
        let rec = std::fs::read(e.path())?;
        verify::verify_ipns(&pin, &rec, now()).with_context(|| format!("IPNS record of {pin} in the backup does not verify"))?;
        s.store.put_ipns(&pin.to_string(), &rec).await?;
        ipns += 1;
    }
    let removed = root.join("store/removed");
    if removed.exists() {
        for e in std::fs::read_dir(&removed)? {
            let e = e?;
            let Ok(pin) = PinId::parse(&e.file_name().to_string_lossy()) else {
                continue;
            };
            for f in std::fs::read_dir(e.path())? {
                if let Ok(n) = f?.file_name().to_string_lossy().parse::<u64>() {
                    s.store.put_tombstone(&pin.to_string(), n).await?;
                }
            }
        }
    }
    if dropped > 0 {
        println!("dropped {dropped} share links: some may have been revoked since the backup (--keep-grants keeps them)");
    }
    println!("restored the index, {blocks} blocks and {ipns} IPNS records; run resync-kubo to pin them in Kubo again");
    Ok(())
}

/// `plan set <account> <plan>`: assign a plan to an account. Its linked
/// pins follow at once; a pin over a limit of its new plan becomes
/// read-only for new versions, and nothing is deleted (D84).
pub async fn plan_set(cfg: Config, account: &str, plan: &str) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let a = PinId::parse(account).context("an account is written like a pin ID (k51…)")?.to_string();
    if s.plans.get(plan).is_none() {
        bail!("no plan {plan:?}; the plans are {}", s.plans.plans.keys().cloned().collect::<Vec<_>>().join(", "));
    }
    s.db.conn().execute(
        "INSERT INTO accounts (id, plan, updated) VALUES (?1, ?2, ?3) ON CONFLICT(id) DO UPDATE SET plan = ?2, updated = ?3",
        params![a, plan, now()],
    )?;
    let u = crate::repo::usage_json(&s, &a).map_err(|e| anyhow::anyhow!("{}", e.message))?;
    println!("{a} is on the {plan} plan; {}", usage_line(&u));
    Ok(())
}

/// `plan list`: the plans and their limits, then the accounts with an
/// assigned plan.
pub async fn plan_list(cfg: Config) -> Result<()> {
    let s = AppState::open(cfg).await?;
    for (name, p) in &s.plans.plans {
        let lim = |v: Option<u64>, size: bool| match v {
            None => "no limit".to_string(),
            Some(n) if size => crate::plans::human(n),
            Some(n) => n.to_string(),
        };
        println!(
            "{name}{}: file {}, {} files and {} per version, {} per pin, {} per account, upload {} burst + {}/h, {} share links per pin",
            if *name == s.plans.default { " (default)" } else { "" },
            lim(p.file_size, true),
            lim(p.files_per_version, false),
            lim(p.bytes_per_version, true),
            lim(p.live_bytes_per_pin, true),
            lim(p.live_bytes_per_account, true),
            lim(p.upload_burst, true),
            lim(p.upload_per_hour, true),
            lim(p.grants_per_pin, false),
        );
    }
    let c = s.db.conn();
    let mut st = c.prepare("SELECT id, plan, updated FROM accounts ORDER BY id")?;
    for r in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, u64>(2)?)))? {
        let (id, plan, updated) = r?;
        println!("account {id}\t{plan}\tset {updated}");
    }
    Ok(())
}

/// `plan usage <account or pin>`: what it stores against its plan.
pub async fn plan_usage(cfg: Config, id: &str) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let id = PinId::parse(id).context("give an account or pin ID (k51…)")?.to_string();
    let u = crate::repo::usage_json(&s, &id).map_err(|e| anyhow::anyhow!("{}", e.message))?;
    println!("{}", serde_json::to_string_pretty(&u)?);
    println!("{}", usage_line(&u));
    Ok(())
}

fn usage_line(u: &serde_json::Value) -> String {
    let h = |v: &serde_json::Value| v.as_u64().map(crate::plans::human).unwrap_or_else(|| "no limit".into());
    let mut line = if u["kind"] == "account" {
        format!(
            "{} pins store {} of {} ({} plan)",
            u["usage"]["pins"],
            h(&u["usage"]["bytes"]),
            h(&u["limits"]["live_bytes_per_account"]),
            u["plan"].as_str().unwrap_or("?")
        )
    } else {
        format!("pin stores {} of {} ({} plan)", h(&u["usage"]["bytes"]), h(&u["limits"]["live_bytes_per_pin"]), u["plan"].as_str().unwrap_or("?"))
    };
    if u["read_only"] == true {
        line.push_str(&format!("; over {} and read-only for new versions", u["over"]));
    }
    line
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

/// One thing a block address must do.
#[derive(Debug)]
pub struct Check {
    pub ok: bool,
    pub what: String,
}

pub async fn check_block_url_command(cfg: &Config, url: Option<String>) -> Result<()> {
    let base = url.or_else(|| cfg.block_url.clone()).unwrap_or_else(|| cfg.public_url.clone());
    let found = check_block_url(cfg, &base).await?;
    for c in &found {
        println!("{}  {}", if c.ok { "ok  " } else { "FAIL" }, c.what);
    }
    if found.iter().any(|c| !c.ok) {
        bail!("{base} is not ready to serve blocks (see \"The CDN rule\" in docs/self-hosting.md)");
    }
    Ok(())
}

/// Read `base` as a stranger would. Uses the index only to pick a block and
/// a pin that should be there.
pub async fn check_block_url(cfg: &Config, base: &str) -> Result<Vec<Check>> {
    let base = base.trim_end_matches('/');
    let db = crate::db::Db::open(&format!("{}/kunai.db", cfg.data))?;
    let http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(std::time::Duration::from_secs(30)).build()?;
    let get = async |path: &str| -> Result<(reqwest::StatusCode, reqwest::Version, reqwest::header::HeaderMap, bytes::Bytes)> {
        let r = http.get(format!("{base}{path}")).header("Origin", "https://example.com").send().await.map_err(|e| e.without_url()).with_context(|| format!("{base} does not answer"))?;
        Ok((r.status(), r.version(), r.headers().clone(), r.bytes().await?))
    };
    let mut out: Vec<Check> = vec![];
    let mut say = |ok: bool, what: String| out.push(Check { ok, what });
    let header = |h: &reqwest::header::HeaderMap, k: &str| h.get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();

    let (st, version, h, body) = get(&format!("/ipfs/{}?format=raw", crate::store::PROBE)).await?;
    say(st.is_success() && body.is_empty(), format!("/ipfs/{} answers with no bytes ({st}): IPFS nodes ask it first", crate::store::PROBE));
    say(base.starts_with("https://") && version == reqwest::Version::HTTP_2, format!("HTTPS with HTTP/2 ({version:?}): IPFS nodes use no other"));
    say(["*", "https://example.com"].contains(&header(&h, "access-control-allow-origin").as_str()), "pages elsewhere may read it (Access-Control-Allow-Origin: *)".into());

    // One known block: a live version's record.
    let known = db.live_pins()?.into_iter().find(|p| !db.denied(&[&p.id, &p.version_cid]).unwrap_or(true));
    match &known {
        None => say(true, "nothing is published yet, so no block was tested: run this again after the first pin".into()),
        Some(p) => {
            let (st, _, h, body) = get(&format!("/ipfs/{}?format=raw", p.version_cid)).await?;
            say(st.is_success() && cids::check(&cids::parse(&p.version_cid)?, &body).is_ok(), format!("a block matches its hash ({st})"));
            let kind = header(&h, "content-type");
            say(kind == crate::store::RAW, format!("a block is sent as {} (got {kind:?})", crate::store::RAW));
            let cache = header(&h, "cache-control");
            say(cache.contains("immutable"), format!("a block may be cached for good (Cache-Control: {cache:?})"));
            say(header(&h, "x-content-type-options") == "nosniff", "nosniff is set (X-Content-Type-Options)".into());
            let (st, _, _, body) = get(&format!("/ipns/{}?format=ipns-record", p.id)).await?;
            let good = PinId::parse(&p.id).is_ok_and(|id| verify::verify_ipns(&id, &body, now()).is_ok());
            say(st.is_success() && good, format!("a pin's signed record is served ({st})"));
        }
    }
    let none = cids::raw_cid(format!("kunai check {}", now()).as_bytes());
    let (st, ..) = get(&format!("/ipfs/{none}?format=raw")).await?;
    say(matches!(st.as_u16(), 404 | 410), format!("an unknown block is 404 ({st}): IPFS nodes give up on an address that answers otherwise"));

    // What must not be reachable.
    let mut listed = vec![];
    for path in ["/", "/?list-type=2&max-keys=1", "/ipfs/", "/ipfs", "/ipns/"] {
        let (st, _, _, body) = get(path).await?;
        if st.is_success() && String::from_utf8_lossy(&body[..body.len().min(4096)]).contains("ListBucketResult") {
            listed.push(path);
        }
    }
    say(listed.is_empty(), format!("no listing of the store{}", if listed.is_empty() { String::new() } else { format!(": {} lists it", listed.join(", ")) }));
    // A name under removed/ that exists if one does.
    let gone: Option<(String, u64)> = {
        use rusqlite::OptionalExtension;
        db.conn().query_row("SELECT pin, n FROM versions WHERE removed != 0 LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?))).optional()?
    };
    let (pin, n) = gone.clone().unwrap_or_else(|| ("k51none".into(), 0));
    let (st, ..) = get(&format!("/removed/{pin}/{n}")).await?;
    // With nothing removed yet a refusal is the only proof; a 404 from a
    // store says that the name could be read if it were there.
    let open = st.is_success() || (gone.is_none() && base != cfg.public_url.trim_end_matches('/') && st == reqwest::StatusCode::NOT_FOUND);
    say(!open, format!("names outside ipfs/ and ipns/ (removed/…) are refused ({st})"));
    Ok(out)
}
