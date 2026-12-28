//! Operator commands: denylist, recovery, backup and restore.
//!
//! | Lost             | Rebuilt by                                   |
//! | ---------------- | -------------------------------------------- |
//! | Index database   | `reindex`: version and IPNS records in the block store |
//! | Block store      | `restore`, from a backup                      |
//! | Kubo datastore   | `resync-kubo`: re-put every block from the store |

use crate::api::now;
use crate::config::Config;
use crate::removal::By;
use crate::state::AppState;
use crate::store::Tombstone;
use anyhow::{Context, Result, bail};
use kunai_core::cids;
use kunai_core::pinid::PinId;
use kunai_core::verify;
use rusqlite::params;

pub fn normalize(target: &str) -> Result<String> {
    if let Ok(p) = PinId::parse(target) {
        return Ok(p.to_string());
    }
    if let Ok(c) = cids::parse(target) {
        return Ok(c.to_string());
    }
    bail!("{target} is neither a pin ID nor a CID")
}

/// Denylist a pin or CID. It stops being served or accepted for publishing
/// at once. The removal of its records from Kubo is queued in the
/// same transaction. Its blocks are deleted from the block store, which is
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
        for p in s.db.holders(&t)? {
            urls.extend(crate::api::latest_urls(&s, &p));
        }
        candidates.push(t.clone());
    }
    for c in &candidates {
        urls.extend(s.block_urls(c));
    }
    urls.sort();
    urls.dedup();
    {
        let mut c = s.db.conn();
        let tx = c.transaction()?;
        crate::purge::add(&s, &tx, &urls, crate::purge::HOLD)?;
        let add = |x: &str, why: String| tx.execute("INSERT OR REPLACE INTO denylist (target, reason, created) VALUES (?1, ?2, ?3)", params![x, why, now()]);
        add(&t, reason.to_string())?;
        for b in &own {
            add(b, format!("part of {t}: {reason}"))?;
        }
        // Whatever is still wanted by then keeps its pin.
        if PinId::parse(&t).is_ok() {
            crate::removal::log(&tx, By::Operator, &t, None, reason)?;
            crate::removal::keep_links(&tx, By::Operator, "pin", &t)?;
            crate::grants::delete_of_pin(&tx, &t)?;
            crate::stamps::delete_of_pin(&tx, &t)?;
            crate::kubo_queue::drop_pin(&s, &tx, &t)?;
        } else if let Some(v) = &version {
            crate::removal::log(&tx, By::Operator, &v.pin, Some(&v.cid), reason)?;
            crate::removal::keep_links(&tx, By::Operator, "version", &v.cid)?;
            crate::grants::delete_of_version(&tx, &v.cid)?;
            crate::stamps::delete_of_version(&tx, &v.cid)?;
            crate::kubo_queue::drop_block(&s, &tx, &v.pin, &v.cid)?;
            crate::kubo_queue::drop_block(&s, &tx, &v.pin, &v.content_cid)?;
        } else {
            for p in s.db.holders_in(&tx, &t)? {
                crate::removal::log(&tx, By::Operator, &p, Some(&t), reason)?;
            }
            crate::kubo_queue::drop_block(&s, &tx, "", &t)?;
        }
        tx.commit()?;
        drop(c);
        crate::grants::erase(&s.db);
    }
    let mut evicted: Vec<String> = vec![];
    for c in &candidates {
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
    if let Err(e) = s.store.sweep_now().await {
        tracing::error!("the denied blocks are not served, and their bytes are still in the store: {e:#}. The server tries again each minute");
    }
    if PinId::parse(&t).is_ok() {
        s.store.delete_ipns(&t).await?;
    }
    let failed = crate::purge::send_here(&s, &urls).await?;
    println!(
        "denied {} ({} block(s) deleted from the block store, {} still used elsewhere){}{}",
        t,
        evicted.len() - kept.len(),
        candidates.len() - evicted.len(),
        if failed > 0 { format!("; {failed} CDN purge(s) failed and stay queued: the server retries them") } else { String::new() },
        if s.kubo.is_some() { "\nKubo drops its records as soon as the server has told it" } else { "" }
    );
    if !kept.is_empty() {
        bail!("{} block(s) could not be deleted from the block store and may still be served at the block address: run this again", kept.len());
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
    println!(
        "{}",
        if n == 1 {
            format!("allowed {t}. Its blocks were deleted when it was denied: restore them from a backup, then run resync-kubo")
        } else {
            format!("{t} was not denied")
        }
    );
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
/// plus the number of links to it from the pin's other blocks. Grants, proofs
/// and which blocks hold them, keychains, claims, account plans and the denylist are not in the block
/// store and come from backups.
pub async fn reindex(cfg: Config) -> Result<()> {
    // One that is refused is left as it is, without even a lock in it.
    crate::layout::index_is_old(&format!("{}/kunai.db", cfg.data))?;
    let lock = crate::state::serving(&cfg.data)?;
    let s = AppState::open_as(cfg, lock.is_some()).await?;
    // Blocks in packs are found by the index alone.
    s.store.adopt(true, lock.is_some()).await?;
    let (mut pins, mut versions) = (0, 0);
    let tombstones: std::collections::HashSet<Tombstone> = s.store.list_tombstones().await?.into_iter().collect();
    for name in s.store.list_ipns_names().await? {
        let pin = PinId::parse(&name).with_context(|| format!("bad ipns object {name}"))?;
        let Some(rec) = s.store.get_ipns(&name).await? else { continue };
        if let Some(n) = index_pin(&s, &pin, &rec, &tombstones).await? {
            pins += 1;
            versions += n;
        }
    }
    // A pin that was removed stays removed: its key publishes nothing here,
    // and its address says who removed it.
    let mut gone = 0;
    for t in tombstones.iter().filter(|t| t.n.is_none()) {
        let mark = if t.by_instance { crate::db::BY_INSTANCE } else { crate::db::BY_OWNER };
        gone += s.db.conn().execute(
            "INSERT OR IGNORE INTO pins (id, seq, head_cid, version_cid, latest_n, ipns, created, updated, removed) VALUES (?1, 0, '', '', 0, x'', ?2, ?2, ?3)",
            params![t.pin, now(), mark],
        )?;
    }
    if lock.is_some() {
        s.store.forget_unused(&s.db)?;
        while crate::gc::run(&s, 5000).await? {}
    }
    println!("reindexed {pins} pins, {versions} versions{}", if gone > 0 { format!("; {gone} removed pins stay removed") } else { String::new() });
    Ok(())
}

/// Put one pin into the index from what the store has under its signed
/// record. Returns its versions, or `None` if it cannot be rebuilt.
pub async fn index_pin(s: &AppState, pin: &PinId, rec: &[u8], tombstones: &std::collections::HashSet<Tombstone>) -> Result<Option<usize>> {
    let t = now();
    let ps = pin.to_string();
    let tomb = |n: Option<u64>| [false, true].into_iter().find(|b| tombstones.contains(&Tombstone { pin: ps.clone(), n, by_instance: *b }));
    if tomb(None).is_some() {
        eprintln!("skip {pin}: it was removed");
        return Ok(None);
    }
    let info = match verify::verify_ipns(pin, rec, t) {
        Ok(i) => i,
        Err(e) => {
            eprintln!("skip {pin}: {e}");
            return Ok(None);
        }
    };
    let hs = info.head.to_string();
    let Some(hbytes) = s.store.get_block(&hs).await? else {
        eprintln!("skip {pin}: its head record {hs} is not in the store");
        return Ok(None);
    };
    let head = verify::verify_head(pin, &info.head, &hbytes)?;
    let names = head.names.as_ref();
    let mut open: Vec<cids::Cid> = names.into_iter().flat_map(|n| n.refs.iter().map(|r| r.1).chain(n.kept.iter().copied())).chain([head.head]).collect();
    let mut seen: std::collections::HashSet<cids::Cid> = Default::default();
    let mut chain = vec![];
    while let Some(c) = open.pop() {
        if !seen.insert(c) {
            continue;
        }
        // A takedown deletes a version's record, and with it the way
        // to the versions before it.
        let Some(vb) = s.store.get_block(&c.to_string()).await? else {
            eprintln!("{pin}: version record {c} is not in the store; it and the versions before it are left out");
            continue;
        };
        let v = verify::verify_version(pin, &c, &vb)?;
        open.extend(v.all_parents());
        chain.push((c, v, vb.len() as u64));
    }
    // Newest first, as its line was walked before there were branches.
    chain.sort_by_key(|(_, v, _)| std::cmp::Reverse(v.n));
    let number: std::collections::HashMap<cids::Cid, u64> = chain.iter().map(|(c, v, _)| (*c, v.n)).collect();
    let Some(latest_n) = number.get(&head.head).copied() else { return Ok(None) };
    let tips = match names {
        None => crate::db::Tips { refs: [(vec![], latest_n)].into(), kept: Default::default() },
        Some(n) => crate::db::Tips {
            refs: n.refs.iter().filter_map(|(h, c)| Some((h.to_vec(), *number.get(c)?))).collect(),
            kept: n.kept.iter().filter_map(|c| number.get(c).copied()).collect(),
        },
    };
    let last_n = names.map_or(latest_n, |n| n.last);
    let named = names.is_none() || head.default_version().is_some();
    let mut rows = vec![];
    let mut w = Walk::default();
    for (c, v, vsize) in &chain {
        let body = v.body_cid().to_string();
        let dead = tomb(Some(v.n));
        let present = dead.is_none() && s.store.block_size(&body).await?.is_some();
        if present {
            w.version(s, &body).await?;
        }
        let mark = if present {
            0
        } else if dead == Some(true) {
            crate::db::BY_INSTANCE
        } else {
            crate::db::BY_OWNER
        };
        rows.push((c.to_string(), v.clone(), mark, *vsize));
    }
    for b in &w.missing {
        eprintln!("{pin}: block {b} is missing from the store");
    }
    // Known to the index alone; one that lost them has none.
    let mut aside = vec![];
    let known = crate::db::aside(&s.db.conn(), &ps)?;
    for cid in known {
        if let Some(n) = s.store.block_size(&cid).await? {
            aside.push((cid, n));
        }
    }
    let created = chain.last().map_or(0, |(_, v, _)| v.created);
    let n = rows.len();
    let mut c = s.db.conn();
    let tx = c.transaction()?;
    tx.execute(
        "INSERT INTO pins (id, seq, head_cid, version_cid, latest_n, ipns, created, updated, removed, last_n, named)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9, ?10)
         ON CONFLICT(id) DO UPDATE SET seq = ?2, head_cid = ?3, version_cid = ?4, latest_n = ?5, ipns = ?6, updated = ?8, ipns_put = NULL, removed = 0,
             last_n = ?9, named = ?10",
        params![ps, head.seq, hs, head.head.to_string(), latest_n, rec, created, t, last_n, named],
    )?;
    tx.execute("DELETE FROM gc_queue WHERE pin = ?1", [&ps])?;
    tx.execute("INSERT OR IGNORE INTO gc_blocks (cid) SELECT cid FROM held WHERE pin = ?1", [&ps])?;
    tx.execute("DELETE FROM held WHERE pin = ?1", [&ps])?;
    tx.execute("DELETE FROM usage WHERE pin = ?1", [&ps])?;
    for t in ["refs", "kept", "parents"] {
        tx.execute(&format!("DELETE FROM {t} WHERE pin = ?1"), [&ps])?;
    }
    crate::db::hold(&tx, &ps, &hs, Some(hbytes.len() as u64), false, 1)?;
    for (vc, v, mark, vsize) in rows {
        // Files and bytes of a repository version stay as they were counted
        // when it was published; an index that lost them has none (D87).
        let (files, bytes) = if v.is_tree() {
            (None, None)
        } else {
            (Some(1u64), w.held.get(&v.body_cid().to_string()).map(|h| h.1.saturating_sub(kunai_core::SEAL_OVERHEAD as u64)))
        };
        tx.execute(
            "INSERT INTO versions (pin, n, cid, content_cid, created, removed, tree, files, bytes)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(pin, n) DO UPDATE SET cid = ?3, content_cid = ?4, created = ?5, removed = ?6, tree = ?7,
                 files = coalesce(?8, files), bytes = coalesce(?9, bytes)",
            params![ps, v.n, vc, v.body_cid().to_string(), v.created, mark, v.is_tree(), files, bytes],
        )?;
        let parents: Vec<u64> = v.all_parents().filter_map(|p| number.get(p).copied()).collect();
        crate::db::set_parents(&tx, &ps, v.n, &parents)?;
        crate::db::hold(&tx, &ps, &vc, Some(vsize), false, 1)?;
    }
    crate::db::set_tips(&tx, &ps, &Default::default(), &tips)?;
    for (cid, (count, size)) in &w.held {
        crate::db::hold(&tx, &ps, cid, Some(*size), true, *count)?;
    }
    for (cid, size) in aside {
        crate::db::hold(&tx, &ps, &cid, Some(size), true, 1)?;
    }
    tx.commit()?;
    Ok(Some(n))
}

/// The blocks below a pin's live versions, as `held` counts them: how often
/// each is named, by a version or by another block of the pin, and its size.
#[derive(Default)]
pub struct Walk {
    pub held: std::collections::BTreeMap<String, (i64, u64)>,
    pub missing: Vec<String>,
    walked: std::collections::HashSet<String>,
}

impl Walk {
    /// Add one live version, by its content block or root tree. Reads what
    /// links to other blocks; of the rest it asks for the size alone.
    pub async fn version(&mut self, s: &AppState, body: &str) -> Result<()> {
        self.held.entry(body.to_string()).or_insert((0, 0)).0 += 1;
        let mut stack = vec![body.to_string()];
        while let Some(b) = stack.pop() {
            if !self.walked.insert(b.clone()) {
                continue;
            }
            let cid = cids::parse(&b)?;
            if cid.codec() != cids::DAG_CBOR {
                match s.store.block_size(&b).await? {
                    Some(n) => self.held.entry(b).or_insert((0, 0)).1 = n,
                    None => self.missing.push(b),
                }
                continue;
            }
            let Some(bytes) = s.store.get_block(&b).await? else {
                self.missing.push(b);
                continue;
            };
            self.held.entry(b).or_insert((0, 0)).1 = bytes.len() as u64;
            for l in kunai_core::tree::links_of(&cid, &bytes) {
                let l = l.to_string();
                self.held.entry(l.clone()).or_insert((0, 0)).0 += 1;
                stack.push(l);
            }
        }
        Ok(())
    }
}

/// Put the records and tree roots of every live pin into Kubo again, then
/// republish every IPNS record, through the same queue as every other
/// change (a running server works on it; without one, this command does).
pub async fn resync_kubo(cfg: Config) -> Result<()> {
    let s = AppState::open(cfg).await?;
    s.kubo.as_ref().context("KUNAI_KUBO_API is not set")?;
    let pins = {
        let mut c = s.db.conn();
        let tx = c.transaction()?;
        let rows: Vec<(String, bool)> =
            tx.prepare("SELECT id, removed FROM pins ORDER BY id")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        for (pin, removed) in &rows {
            if *removed {
                crate::kubo_queue::drop_pin(&s, &tx, pin)?;
                continue;
            }
            crate::kubo_queue::sync(&tx, pin)?;
            let gone: Vec<String> = tx
                .prepare_cached("SELECT DISTINCT content_cid FROM versions WHERE pin = ?1 AND tree = 1 AND removed != 0")?
                .query_map([pin], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for cid in gone {
                crate::kubo_queue::drop_block(&s, &tx, pin, &cid)?;
            }
        }
        tx.commit()?;
        rows.iter().filter(|r| !r.1).count()
    };
    crate::kubo_queue::settle(&s).await?;
    let r = s.republish_all().await;
    println!("re-put the records and tree roots of {pins} pins into Kubo; ipns {} ok, {} failed", r.ok, r.failed);
    Ok(())
}

/// `backup` with the default number of older indexes.
pub async fn backup(cfg: Config, dir: &str) -> Result<()> {
    crate::backup::backup(cfg, dir, KEEP).await
}

/// Snapshots of the index a backup keeps.
pub const KEEP: usize = 7;

/// `restore` of the newest index in a backup.
pub async fn restore(cfg: Config, dir: &str, force: bool, keep_grants: bool) -> Result<()> {
    crate::backup::restore(cfg, crate::backup::Source::Backup(dir), &crate::backup::Restore { force, keep_grants, ..Default::default() }).await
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
            "{name}{}: file {}, {} files and {} per version, {} per pin, {} per account, upload {} burst + {}/h, {} share links, {} names and {} versions per pin, forks up to {}",
            if *name == s.plans.default { " (default)" } else { "" },
            lim(p.file_size, true),
            lim(p.files_per_version, false),
            lim(p.bytes_per_version, true),
            lim(p.live_bytes_per_pin, true),
            lim(p.live_bytes_per_account, true),
            lim(p.upload_burst, true),
            lim(p.upload_per_hour, true),
            lim(p.grants_per_pin, false),
            lim(p.names_per_pin, false),
            lim(p.versions_per_pin, false),
            lim(p.fork_size, true),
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

#[expect(clippy::indexing_slicing, reason = "an index into JSON finds null, or makes the key")]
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
    let path = format!("{}/kunai.db", cfg.data);
    if crate::layout::index_is_old(&path)? {
        bail!("the index is of an older version: start this kunai-server once, then try again");
    }
    let db = crate::db::Db::open(&path)?;
    let http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(std::time::Duration::from_secs(30)).build()?;
    let get = async |path: &str| -> Result<(reqwest::StatusCode, reqwest::Version, reqwest::header::HeaderMap, bytes::Bytes)> {
        let r = http
            .get(format!("{base}{path}"))
            .header("Origin", "https://example.com")
            .send()
            .await
            .map_err(|e| e.without_url())
            .with_context(|| format!("{base} does not answer"))?;
        Ok((r.status(), r.version(), r.headers().clone(), r.bytes().await?))
    };
    let mut out: Vec<Check> = vec![];
    let mut say = |ok: bool, what: String| out.push(Check { ok, what });
    let header = |h: &reqwest::header::HeaderMap, k: &str| h.get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();

    let (st, version, h, body) = get(&format!("/ipfs/{}?format=raw", crate::store::PROBE)).await?;
    say(st.is_success() && body.is_empty(), format!("/ipfs/{} answers with no bytes ({st}): IPFS nodes ask it first", crate::store::PROBE));
    say(base.starts_with("https://") && version == reqwest::Version::HTTP_2, format!("HTTPS with HTTP/2 ({version:?}): IPFS nodes use no other"));
    say(
        ["*", "https://example.com"].contains(&header(&h, "access-control-allow-origin").as_str()),
        "pages elsewhere may read it (Access-Control-Allow-Origin: *)".into(),
    );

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
    // Small blocks in packs, which the server has to cut out (rule 5).
    let packed: Option<String> = {
        use rusqlite::OptionalExtension;
        let sql = "SELECT cid FROM packed p WHERE EXISTS (SELECT 1 FROM held WHERE cid = p.cid) AND cid NOT IN (SELECT target FROM denylist) LIMIT 1";
        db.read().query_row(sql, [], |r| r.get(0)).optional()?
    };
    if let Some(cid) = packed {
        let (st, _, _, body) = get(&format!("/ipfs/{cid}?format=raw")).await?;
        let good = st.is_success() && cids::check(&cids::parse(&cid)?, &body).is_ok();
        say(
            good,
            format!(
                "a small block, which only kunai-server can cut out of its object, matches its hash ({st}): the CDN asks the server for what the store does not have"
            ),
        );
    }
    let none = cids::raw_cid(format!("kunai check {}", now()).as_bytes());
    let (st, ..) = get(&format!("/ipfs/{none}?format=raw")).await?;
    say(matches!(st.as_u16(), 404 | 410), format!("an unknown block is 404 ({st}): IPFS nodes give up on an address that answers otherwise"));

    // What must not be reachable.
    let mut listed = vec![];
    for path in ["/", "/?list-type=2&max-keys=1", "/ipfs/", "/ipfs", "/ipns/"] {
        let (st, _, _, body) = get(path).await?;
        if st.is_success() && String::from_utf8_lossy(body.get(..4096).unwrap_or(&body)).contains("ListBucketResult") {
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
    // This one is there from the first start on.
    let (meta, ..) = get(&format!("/{}", crate::store::LAYOUT_AT)).await?;
    say(!open && !meta.is_success(), format!("names outside ipfs/ and ipns/ (removed/…, {}) are refused ({st}, {meta})", crate::store::LAYOUT_AT));
    Ok(out)
}
