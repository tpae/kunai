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
        let mut c = vec![v.cid.clone(), v.content_cid.clone()];
        if v.tree {
            // A repository version: the blocks of its tree that no other
            // live version of any pin uses are denied with it (D86).
            let own = only_in_version(&s, v).await?;
            for b in &own {
                s.db.conn().execute(
                    "INSERT OR REPLACE INTO denylist (target, reason, created) VALUES (?1, ?2, ?3)",
                    params![b, format!("part of {t}: {reason}"), now()],
                )?;
            }
            c.extend(own);
        }
        c
    } else {
        for p in s.db.holders(&t)? {
            urls.extend(crate::api::latest_urls(&s, &p));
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

/// Every block reachable from a repository root, read from the store.
async fn tree_blocks(s: &AppState, root: &str, out: &mut std::collections::HashSet<String>) -> Result<()> {
    let mut stack = vec![root.to_string()];
    while let Some(c) = stack.pop() {
        if !out.insert(c.clone()) {
            continue;
        }
        let cid = cids::parse(&c)?;
        if cid.codec() != cids::DAG_CBOR {
            continue;
        }
        if let Some(b) = s.store.get_block(&c).await? {
            stack.extend(crate::gc::links(&cid, &b).into_iter().map(|l| l.to_string()));
        }
    }
    Ok(())
}

/// The blocks of a repository version that no other live version uses:
/// not held by another pin, and not reachable from another live version
/// of the same pin. An operator command, so it may read the pin's trees.
async fn only_in_version(s: &AppState, v: &crate::db::VersionRow) -> Result<Vec<String>> {
    let mut mine = std::collections::HashSet::new();
    tree_blocks(s, &v.content_cid, &mut mine).await?;
    let mut others = std::collections::HashSet::new();
    for o in s.db.versions(&v.pin)? {
        if o.cid != v.cid && !o.removed && o.tree {
            tree_blocks(s, &o.content_cid, &mut others).await?;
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

/// Rebuild pins, versions and held blocks from the IPNS and version
/// records in the block store. A version is removed if its content block
/// or root tree is missing or a tombstone records its unpinning. A
/// repository's blocks are found by walking the trees of its live
/// versions; each block's count is the number of live versions naming it
/// plus the number of links to it from the pin's other blocks. Aliases,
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
        let hbytes = s.store.get_block(&hs).await?.context("head record missing from store")?;
        let head = verify::verify_head(&pin, &info.head, &hbytes)?;
        let mut cur = Some(head.head);
        let mut chain = vec![];
        while let Some(c) = cur {
            let vb = s.store.get_block(&c.to_string()).await?.with_context(|| format!("version {c} missing"))?;
            let v = verify::verify_version(&pin, &c, &vb)?;
            cur = v.prev;
            chain.push((c, v, vb.len() as u64));
        }
        let (latest_cid, latest, _) = &chain[0];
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
            "INSERT OR REPLACE INTO pins (id, private, seq, head_cid, version_cid, latest_n, generation, ipns, created, updated, removed)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0)",
            params![ps, head.is_private(), head.seq, hs, latest_cid.to_string(), latest.n, head.generation, rec.to_vec(), chain.last().unwrap().1.created, t],
        )?;
        tx.execute("DELETE FROM held WHERE pin = ?1", [&ps])?;
        tx.execute("DELETE FROM usage WHERE pin = ?1", [&ps])?;
        crate::db::hold(&tx, &ps, &hs, Some(hbytes.len() as u64), false, 1)?;
        for (vc, v, present, vsize) in rows {
            let m = v.meta.as_ref();
            // Files and bytes of a repository version are filled in again
            // only for versions published after the reindex.
            let (files, bytes) = if v.is_tree() { (None, None) } else { (Some(1u64), held.get(&v.body_cid().to_string()).map(|h| h.1)) };
            tx.execute(
                "INSERT OR REPLACE INTO versions (pin, n, cid, content_cid, created, title, mime, lang, removed, tree, files, bytes)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![ps, v.n, vc, v.body_cid().to_string(), v.created, m.and_then(|m| m.title.clone()), m.map(|m| m.mime.clone()), m.and_then(|m| m.lang.clone()), !present, v.is_tree(), files, bytes],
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

/// Put every served block into Kubo, then republish every IPNS record.
/// Records and single-file content are pinned directly; a repository's
/// blocks go in batches and each live version's root tree is pinned
/// recursively. Also upgrades a Kubo node pinned by kunai before schema 1:
/// recursive pins on records become direct pins, and content of unpinned
/// versions that a recursive head pin was still keeping is removed.
pub async fn resync_kubo(cfg: Config) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let k = s.kubo.clone().context("KUNAI_KUBO_API is not set")?;
    crate::api::retry_kubo_unpins(&s).await;
    let (mut n, mut converted, mut removed, mut roots) = (0, 0, 0, 0);
    let live = s.db.live_cids()?;
    // Blocks pinned directly: records (held as data = 0) and the content of
    // single-file versions.
    let direct: std::collections::HashSet<String> = {
        let c = s.db.conn();
        let mut st = c.prepare(
            "SELECT cid FROM held WHERE data = 0 UNION SELECT content_cid FROM versions WHERE tree = 0 AND removed = 0",
        )?;
        st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
    };
    let mut served = vec![];
    let mut batch: Vec<(String, Vec<u8>)> = vec![];
    for cid in &live {
        if s.db.block_servable(cid)? != Some(true) {
            continue;
        }
        let Some(b) = s.store.get_block(cid).await? else {
            eprintln!("missing from store: {cid}");
            continue;
        };
        let parsed = cids::parse(cid)?;
        let codec = if parsed.codec() == cids::RAW { "raw" } else { "dag-cbor" };
        if direct.contains(cid) {
            k.put_block(cid, codec, &b).await?;
        } else {
            batch.push((cid.clone(), b.to_vec()));
            if batch.len() >= 256 {
                put_batches(&k, &mut batch).await?;
            }
        }
        served.push(cid.clone());
        n += 1;
    }
    put_batches(&k, &mut batch).await?;
    for v in s.db.live_pins()?.iter().flat_map(|p| s.db.versions(&p.id).unwrap_or_default()) {
        if v.tree && !v.removed && s.db.block_servable(&v.content_cid)? == Some(true) {
            k.pin_root(&v.content_cid, None).await?;
            roots += 1;
        }
    }
    // Only once every served block has its own pin can a recursive pin go.
    for cid in served.iter().filter(|c| direct.contains(*c)) {
        converted += k.make_direct(cid).await? as usize;
    }
    // Content of removed versions that nothing holds any more.
    let orphans: Vec<String> = {
        let c = s.db.conn();
        let mut st = c.prepare("SELECT DISTINCT content_cid FROM versions WHERE removed = 1 AND content_cid NOT IN (SELECT cid FROM held)")?;
        st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for cid in orphans {
        let shared_hash = s.db.same_hash_cids(&cid)?.iter().any(|o| served.contains(o));
        if k.has_block(&cid).await && !shared_hash {
            let _ = k.unpin_root(&cid).await;
            match k.unpin(&cid, true).await {
                Ok(()) => removed += 1,
                Err(e) => eprintln!("could not remove {cid} from Kubo: {e}"),
            }
        }
    }
    let r = s.republish_all().await;
    println!(
        "re-put {n} blocks into Kubo ({roots} repository roots pinned, {converted} recursive pins made direct, {removed} unreferenced blocks removed); ipns {} ok, {} failed",
        r.ok, r.failed
    );
    Ok(())
}

/// Put a batch of blocks into Kubo, one request per codec.
async fn put_batches(k: &crate::kubo::Kubo, batch: &mut Vec<(String, Vec<u8>)>) -> Result<()> {
    for (codec, name) in [(cids::RAW, "raw"), (cids::DAG_CBOR, "dag-cbor")] {
        let part: Vec<(String, &[u8])> =
            batch.iter().filter(|(c, _)| cids::parse(c).map(|p| p.codec() == codec).unwrap_or(false)).map(|(c, b)| (c.clone(), b.as_slice())).collect();
        k.put_blocks(name, &part).await?;
    }
    batch.clear();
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
            "{name}{}: file {}, {} files and {} per version, {} per pin, {} per account, upload {} burst + {}/h",
            if *name == s.plans.default { " (default)" } else { "" },
            lim(p.file_size, true),
            lim(p.files_per_version, false),
            lim(p.bytes_per_version, true),
            lim(p.live_bytes_per_pin, true),
            lim(p.live_bytes_per_account, true),
            lim(p.upload_burst, true),
            lim(p.upload_per_hour, true),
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
