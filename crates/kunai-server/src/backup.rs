//! Backups of the index and the block store together, and restoring them
//! (D253). A backup is a directory, or a prefix in an S3-compatible bucket:
//!
//! ```text
//! kunai.db              the newest snapshot of the index, written last
//! older/<when>.db       the ones before it
//! store/ipfs/<cid>      every block a snapshot kept here names
//! store/ipns/<pin>      the signed record of each pin in the newest snapshot
//! store/removed/...     what was removed, so that it can stay so
//! BACKUP.txt            what the last run did
//! ```
//!
//! A run that is cut short leaves the backup before it whole: the new
//! snapshot comes after everything it names, and what only older ones named
//! goes after that.

use crate::api::now;
use crate::config::Config;
use crate::state::AppState;
use crate::store::{Store, Tombstone};
use anyhow::{Context, Result, bail};
use bytes::Bytes;
use futures::{StreamExt, TryStreamExt};
use kunai_core::cids;
use kunai_core::pinid::PinId;
use kunai_core::verify;
use object_store::path::Path;
use object_store::{ObjectStore, ObjectStoreExt, PutPayload};
use rusqlite::{Connection, params};
use std::sync::Arc;

/// Blocks copied at once.
const AT_ONCE: usize = 16;

/// Where a backup is.
struct Place {
    objects: Arc<dyn ObjectStore>,
    name: String,
}

impl Place {
    /// `s3://<bucket>/<prefix>` or a directory. A bucket is reached with the
    /// AWS_* variables, or KUNAI_BACKUP_ACCESS_KEY_ID and
    /// KUNAI_BACKUP_SECRET_ACCESS_KEY so that the server's own key cannot
    /// touch its backups, and at KUNAI_BACKUP_S3_ENDPOINT or
    /// KUNAI_S3_ENDPOINT.
    fn open(cfg: &Config, target: &str, create: bool) -> Result<Place> {
        let var = |n: &str| std::env::var(n).ok().filter(|v| !v.is_empty());
        let objects: Arc<dyn ObjectStore> = if let Some(at) = target.strip_prefix("s3://") {
            let mut http = false;
            let (bucket, prefix) = at.split_once('/').unwrap_or((at, ""));
            let mut b = object_store::aws::AmazonS3Builder::from_env().with_bucket_name(bucket);
            if let (Some(id), Some(secret)) = (var("KUNAI_BACKUP_ACCESS_KEY_ID"), var("KUNAI_BACKUP_SECRET_ACCESS_KEY")) {
                b = b.with_access_key_id(id).with_secret_access_key(secret);
            }
            if let Some(e) = var("KUNAI_BACKUP_S3_ENDPOINT").or(cfg.s3_endpoint.clone()) {
                http = e.starts_with("http://");
                b = b.with_endpoint(e);
            }
            b = crate::steady::patient(b, http);
            Arc::new(object_store::prefix::PrefixStore::new(b.build()?, prefix.trim_end_matches('/')))
        } else {
            if create {
                std::fs::create_dir_all(target)?;
            }
            Arc::new(
                object_store::local::LocalFileSystem::new_with_prefix(target).with_context(|| format!("no backup at {target}"))?.with_fsync(cfg.store_fsync),
            )
        };
        Ok(Place { objects, name: target.to_string() })
    }

    async fn get(&self, path: &str) -> Result<Option<Bytes>> {
        match self.objects.get(&Path::from(path)).await {
            Ok(r) => Ok(Some(r.bytes().await?)),
            Err(object_store::Error::NotFound { .. }) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    async fn put(&self, path: &str, b: Bytes) -> Result<()> {
        self.objects.put(&Path::from(path), PutPayload::from(b)).await?;
        Ok(())
    }

    /// A file of any size, piece by piece. The object appears when it is whole.
    async fn upload(&self, from: &std::path::Path, to: &str) -> Result<()> {
        let mut r = tokio::fs::File::open(from).await?;
        let mut w = object_store::buffered::BufWriter::new(self.objects.clone(), Path::from(to));
        tokio::io::copy(&mut r, &mut w).await?;
        tokio::io::AsyncWriteExt::shutdown(&mut w).await?;
        Ok(())
    }

    async fn download(&self, from: &str, to: &std::path::Path) -> Result<()> {
        let r = match self.objects.get(&Path::from(from)).await {
            Err(object_store::Error::NotFound { .. }) => bail!("{} has no {from}; is it a kunai backup?", self.name),
            r => r?,
        };
        let mut f = tokio::fs::File::create(to).await?;
        let mut s = r.into_stream();
        while let Some(b) = s.try_next().await? {
            tokio::io::AsyncWriteExt::write_all(&mut f, &b).await?;
        }
        f.sync_all().await?;
        Ok(())
    }

    async fn names(&self, dir: &str) -> Result<Vec<String>> {
        let l: Vec<_> = self.objects.list(Some(&Path::from(dir))).try_collect().await?;
        let mut n: Vec<String> = l.iter().filter_map(|m| m.location.filename().map(String::from)).collect();
        n.sort();
        Ok(n)
    }

    async fn delete(&self, path: &str) -> Result<()> {
        match self.objects.delete(&Path::from(path)).await {
            Ok(()) | Err(object_store::Error::NotFound { .. }) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

/// A file that goes when this does.
struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new(cfg: &Config, what: &str) -> Self {
        let p = std::path::Path::new(&cfg.data).join(format!("{what}-{}.tmp", std::process::id()));
        let _ = std::fs::remove_file(&p);
        Scratch(p)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        for ext in ["", "-wal", "-shm", "-journal"] {
            let _ = std::fs::remove_file(format!("{}{ext}", self.0.display()));
        }
    }
}

/// The names under `store/ipfs/` of a backup, in the table `there` of `c`.
/// It is a temporary table, so the disk holds it and not the memory.
async fn list_there(p: &Place, c: &Connection) -> Result<()> {
    c.execute_batch("CREATE TEMP TABLE there (cid TEXT PRIMARY KEY, size INTEGER NOT NULL) WITHOUT ROWID")?;
    let at = Path::from("store/ipfs");
    let mut l = p.objects.list(Some(&at)).chunks(4096);
    while let Some(part) = l.next().await {
        c.execute_batch("BEGIN")?;
        for m in part {
            let m = m?;
            c.prepare_cached("INSERT OR REPLACE INTO there VALUES (?1, ?2)")?.execute(params![m.location.filename().unwrap_or_default(), m.size])?;
        }
        c.execute_batch("COMMIT")?;
    }
    Ok(())
}

/// `sql` selects one column of text, more than `?1`, at most `?2` of it in order.
fn page(c: &Connection, sql: &str, after: &str) -> Result<Vec<String>> {
    Ok(c.prepare_cached(sql)?.query_map(params![after, 4096], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
}

/// Write a backup to `target`. Safe while the server runs. Blocks never
/// change, so one that is there already is not copied again. `keep`
/// snapshots of the index are kept, this one included.
pub async fn backup(cfg: Config, target: &str, keep: usize) -> Result<()> {
    let s = AppState::open(cfg.clone()).await?;
    let to = &Place::open(&cfg, target, true)?;
    // 1. The index, at one moment. Reports are left out, since they hold
    //    tokens (D249), and what waits for a publish, whose blocks are not here.
    let snap = Scratch::new(&cfg, "backup");
    s.db.conn().execute("VACUUM INTO ?1", [snap.0.to_str().context("KUNAI_DATA is not UTF-8")?])?;
    let c = Connection::open(&snap.0)?;
    c.execute_batch("PRAGMA secure_delete = ON; DELETE FROM reports; DELETE FROM staged; DELETE FROM staged_usage; DELETE FROM purge_queue;")?;
    let at = now();
    c.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('backup_at', ?1)", [at.to_string()])?;
    // 2. Its blocks, each checked against its CID on the way.
    list_there(to, &c).await?;
    let (mut copied, mut missing, mut gone) = (0u64, vec![], 0u64);
    let kept: u64 = c.query_row("SELECT count(*) FROM there WHERE cid IN (SELECT cid FROM held)", [], |r| r.get(0))?;
    let mut after = String::new();
    loop {
        let part = page(
            &c,
            "SELECT DISTINCT h.cid FROM held h LEFT JOIN there t ON t.cid = h.cid WHERE t.cid IS NULL AND h.cid > ?1 ORDER BY h.cid LIMIT ?2",
            &after,
        )?;
        let Some(last) = part.last() else { break };
        after = last.clone();
        let got: Vec<(String, bool)> = futures::stream::iter(part)
            .map(|cid| {
                let s = &s;
                async move {
                    let Some(b) = s.store.get_block(&cid).await? else { return Ok((cid, false)) };
                    cids::check(&cids::parse(&cid)?, &b).with_context(|| format!("the block {cid} in the store is damaged: kunai-server fsck --read"))?;
                    to.put(&format!("store/ipfs/{cid}"), b).await?;
                    anyhow::Ok((cid, true))
                }
            })
            .buffer_unordered(AT_ONCE)
            .try_collect()
            .await?;
        for (cid, there) in got {
            if there {
                copied += 1;
            } else if s.db.block_servable(&cid)? == Some(true) {
                missing.push(cid);
            } else {
                gone += 1; // denied, or removed since the snapshot
            }
        }
    }
    // 3. What was removed, also since the snapshot.
    let tombs = s.store.list_tombstones().await?;
    let had: std::collections::HashSet<(String, String)> = {
        let l: Vec<_> = to.objects.list(Some(&Path::from("store/removed"))).try_collect().await?;
        l.iter().filter_map(|m| Tombstone::parse(m.location.as_ref(), m.size)).map(|t| (t.pin, format!("{:?}", t.n))).collect()
    };
    for t in tombs.iter().filter(|t| !had.contains(&(t.pin.clone(), format!("{:?}", t.n)))) {
        to.put(&format!("store/{}", t.path()), Bytes::from_static(if t.by_instance { b"instance" } else { b"" })).await?;
    }
    // 4. The signed record of each pin, as the snapshot has it.
    let mut ipns = std::collections::HashSet::new();
    let mut after = String::new();
    loop {
        let part: Vec<(String, Vec<u8>)> = c
            .prepare_cached("SELECT id, ipns FROM pins WHERE removed = 0 AND id > ?1 ORDER BY id LIMIT 1024")?
            .query_map([&after], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let Some(last) = part.last() else { break };
        after = last.0.clone();
        ipns.extend(part.iter().map(|p| p.0.clone()));
        futures::stream::iter(part)
            .map(|(pin, rec)| async move { to.put(&format!("store/ipns/{pin}"), Bytes::from(rec)).await })
            .buffer_unordered(AT_ONCE)
            .try_collect::<()>()
            .await?;
    }
    for old in to.names("store/ipns").await? {
        if !ipns.contains(&old) {
            to.delete(&format!("store/ipns/{old}")).await?;
        }
    }
    // 5. The snapshot. The one before it is put aside.
    if keep > 1 && to.objects.head(&Path::from("kunai.db")).await.is_ok() {
        let before = Scratch::new(&cfg, "backup-before");
        to.download("kunai.db", &before.0).await?;
        let when = backup_at(&before.0).unwrap_or(0);
        to.upload(&before.0, &format!("older/{when:012}.db")).await?;
    }
    c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?;
    to.upload(&snap.0, "kunai.db").await?;
    crate::grants::step("backup.written");
    // 6. What no snapshot that is kept names.
    let older = to.names("older").await?;
    let out = older.len().saturating_sub(keep.saturating_sub(1));
    for o in older.iter().take(out) {
        to.delete(&format!("older/{o}")).await?;
    }
    c.execute_batch("CREATE TEMP TABLE wanted (cid TEXT PRIMARY KEY) WITHOUT ROWID; INSERT OR IGNORE INTO wanted SELECT cid FROM held;")?;
    for o in older.iter().skip(out) {
        let f = Scratch::new(&cfg, "backup-older");
        to.download(&format!("older/{o}"), &f.0).await?;
        c.execute("ATTACH ?1 AS older", [f.0.to_str().unwrap_or_default()])?;
        c.execute_batch("INSERT OR IGNORE INTO wanted SELECT cid FROM older.held; DETACH older;")?;
    }
    let (mut dropped, mut after) = (0, String::new());
    loop {
        let part =
            page(&c, "SELECT t.cid FROM there t LEFT JOIN wanted w ON w.cid = t.cid WHERE w.cid IS NULL AND t.cid > ?1 ORDER BY t.cid LIMIT ?2", &after)?;
        let Some(last) = part.last() else { break };
        after = last.clone();
        dropped += part.len();
        futures::stream::iter(part)
            .map(|cid| async move { to.delete(&format!("store/ipfs/{cid}")).await })
            .buffer_unordered(AT_ONCE)
            .try_collect::<()>()
            .await?;
    }
    let summary = format!(
        "kunai backup\ncreated {at}\nblocks copied {copied}, already present {kept}, removed meanwhile or denied {gone}, missing from the store {}\nblocks dropped {dropped}: no index kept here names them\nipns records {}\nremovals {}\nolder indexes {}\n",
        missing.len(),
        ipns.len(),
        tombs.len(),
        older.len() - out,
    );
    to.put("BACKUP.txt", Bytes::from(summary.clone())).await?;
    print!("{summary}");
    if let Some(first) = missing.first() {
        bail!("{} block(s) that pins need are not in the store, such as {first}: the backup is complete but for them. Run kunai-server fsck", missing.len());
    }
    Ok(())
}

fn backup_at(db: &std::path::Path) -> Option<u64> {
    let c = Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    c.query_row("SELECT value FROM meta WHERE key = 'backup_at'", [], |r| r.get::<_, String>(0)).ok()?.parse().ok()
}

#[derive(Clone, Debug, Default)]
pub struct Restore {
    /// Replace an index that is there.
    pub force: bool,
    /// Keep the share links in the backup, also those revoked since.
    pub keep_grants: bool,
    /// Take the instance back to the backup, even if its store survived and
    /// knows of newer versions and removals.
    pub exact: bool,
    /// An older index of the backup, by its name under `older/`.
    pub index: Option<String>,
}

/// Where an index comes back from.
#[derive(Clone, Copy, Debug)]
pub enum Source<'a> {
    /// What `backup` made: a directory or a prefix of a bucket.
    Backup(&'a str),
    /// A file with the index as it was moments before it was lost. The blocks
    /// are not in it: they are in the store, which survived (D303).
    Replica(&'a str),
}

/// A file next to the index while a restore is under way.
const RESTORING: &str = "restoring";

/// A restore was cut short: its packs may be in the store and in no index, and
/// what is removed from the store later would stay in them. For the server's
/// start, when nobody else writes. Blocks that no pin names are left to `fsck`:
/// they can belong to a pin that only the store knows.
pub async fn after_a_cut(s: &AppState) -> Result<()> {
    let under_way = std::path::Path::new(&s.cfg.data).join(RESTORING);
    if under_way.exists() {
        let found = s.store.adopt(true, true).await?;
        tracing::warn!("a restore was cut short: {} packs it left are in the index now. Run it again, or kunai-server fsck", found.unknown.len());
        std::fs::remove_file(&under_way)?;
    }
    Ok(())
}

/// Restore a backup into the data directory and the block store, with the
/// server stopped. The index is replaced last: cut short, this leaves the old
/// one and can be run again.
///
/// The store may have survived the index (a bucket does). Then it knows more
/// than the backup: pins and versions published since are taken from it, and
/// what was removed since stays removed.
pub async fn restore(cfg: Config, from: Source<'_>, how: &Restore) -> Result<()> {
    std::fs::create_dir_all(&cfg.data)?;
    let _lock = crate::state::serving(&cfg.data)?.with_context(|| format!("a kunai-server is running on {}: stop it first", cfg.data))?;
    let (target, from) = match from {
        Source::Backup(t) => (t, Some(Place::open(&cfg, t, false)?)),
        Source::Replica(f) => (f, None),
    };
    let dst = std::path::Path::new(&cfg.data).join("kunai.db");
    if dst.exists() && !how.force {
        bail!("{} exists; pass --force to replace it", dst.display());
    }
    let new = Scratch::new(&cfg, "restore");
    let src = how.index.as_ref().map_or("kunai.db".into(), |i| format!("older/{i}"));
    match &from {
        Some(from) => from.download(&src, &new.0).await?,
        None => {
            std::fs::copy(target, &new.0).with_context(|| format!("reading {target}"))?;
        }
    }
    let old = crate::db::version_of(&new.0).with_context(|| format!("the index in {target}"))?;
    tracing::debug!("the backup has index schema {old}");
    drop(crate::db::Db::open(new.0.to_str().context("KUNAI_DATA is not UTF-8")?)?); // brought up to date
    let store = Store::open(&cfg)?;
    let layout = store.layout().await?;
    let c = Connection::open(&new.0)?;

    if from.is_none() && layout == 0 {
        bail!("the block store is empty: a copy of the index is of no use without the blocks. Restore a backup (kunai-server restore <target>)");
    }

    // Packs the store has now, and not those it had.
    store.use_index(&crate::db::Db::open(new.0.to_str().unwrap_or_default())?)?;
    store.adopt(true, true).await?;

    // What was removed since, as far as the store remembers it.
    let mut removals: Vec<Tombstone> = if how.exact { vec![] } else { store.list_tombstones().await? };
    c.execute_batch("CREATE TEMP TABLE gone (pin TEXT PRIMARY KEY)")?;
    for t in removals.iter().filter(|t| t.n.is_none()) {
        c.execute("INSERT OR IGNORE INTO gone VALUES (?1)", [&t.pin])?;
    }

    // Until this has ended, the index in place does not know what it writes.
    let under_way = std::path::Path::new(&cfg.data).join(RESTORING);
    std::fs::File::create(&under_way)?.sync_all()?;
    crate::store::sync_dir(std::path::Path::new(&cfg.data))?;

    // 1. Blocks.
    let (mut blocks, mut missing, mut after) = (0u64, vec![], String::new());
    while let Some(from) = &from {
        let part = page(
            &c,
            "SELECT DISTINCT cid FROM held WHERE cid > ?1 AND pin NOT IN (SELECT pin FROM gone) AND pin NOT IN (SELECT target FROM denylist)
             AND cid NOT IN (SELECT target FROM denylist) ORDER BY cid LIMIT ?2",
            &after,
        )?;
        let Some(last) = part.last() else { break };
        after = last.clone();
        let read = futures::stream::iter(part)
            .map(|cid| async move {
                let c = cids::parse(&cid)?;
                let b = from.get(&format!("store/ipfs/{cid}")).await?;
                if let Some(b) = &b {
                    cids::check(&c, b).with_context(|| format!("{cid} in the backup is corrupt"))?;
                }
                anyhow::Ok((c, b))
            })
            .buffer_unordered(AT_ONCE);
        let mut read = std::pin::pin!(read);
        let (mut group, mut size) = (vec![], 0);
        while let Some((c, b)) = read.try_next().await? {
            let Some(b) = b else {
                missing.push(c.to_string());
                continue;
            };
            blocks += 1;
            size += b.len();
            group.push((c, b));
            if size >= 4 * crate::packs::PACK {
                store.put_blocks(std::mem::take(&mut group)).await?;
                size = 0;
            }
        }
        store.put_blocks(group).await?;
    }
    store.put_probe().await?;
    crate::grants::step("restore.blocks");

    // 2. Removals the backup knows.
    let known: Vec<_> = match &from {
        Some(from) => from.objects.list(Some(&Path::from("store/removed"))).try_collect().await?,
        None => vec![],
    };
    for t in known.iter().filter_map(|m| Tombstone::parse(m.location.as_ref(), m.size)) {
        store.put_tombstone(&t).await?;
        // A backup lists removals up to the time it was made, its index up to
        // the time it was begun.
        removals.push(t);
    }

    // 3. Each pin's signed record, unless the store has a newer one.
    let (mut ipns, mut newer, mut after) = (0u64, vec![], String::new());
    loop {
        let part: Vec<(String, u64, Vec<u8>)> = c
            .prepare_cached(
                "SELECT id, seq, ipns FROM pins WHERE removed = 0 AND id > ?1 AND id NOT IN (SELECT pin FROM gone) AND id NOT IN (SELECT target FROM denylist)
                 ORDER BY id LIMIT 1024",
            )?
            .query_map([&after], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let Some(last) = part.last() else { break };
        after = last.0.clone();
        for (id, seq, rec) in part {
            let pin = PinId::parse(&id)?;
            verify::verify_ipns(&pin, &rec, now()).with_context(|| format!("IPNS record of {id} in the backup does not verify"))?;
            if !how.exact
                && let Some(r) = store.get_ipns(&id).await?
                && r != rec
                && head_seq(&store, &pin, &r).await.is_some_and(|x| x > seq)
            {
                newer.push(id);
                continue;
            }
            store.put_ipns(&id, &rec).await?;
            ipns += 1;
        }
    }
    if !how.exact {
        for id in store.list_ipns_names().await? {
            let known = c.prepare_cached("SELECT 1 FROM pins WHERE id = ?1")?.exists([&id])?;
            if !known && PinId::parse(&id).is_ok() {
                newer.push(id);
            }
        }
    }

    // 4. The index.
    // A replica was seconds behind, not a day: a link that was turned off in
    // the last of them is the exception, and the output says so.
    let grants = if how.keep_grants || from.is_none() { 0 } else { c.execute("DELETE FROM grants", [])? };
    c.execute_batch("DELETE FROM grants_gone; DELETE FROM claims_seen;")?;
    drop(c);
    // It has the new index open, which moves now.
    drop(store);
    let store = Store::open(&cfg)?;
    crate::db::Db::open(new.0.to_str().unwrap_or_default())?.conn().query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    std::fs::File::open(&new.0)?.sync_all()?;
    // The old index takes in its log before that goes: until the rename it is
    // the one that counts. (One that cannot be opened is being replaced.)
    if dst.exists()
        && let Ok(c) = Connection::open(&dst)
    {
        let _ = c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    }
    for ext in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{ext}", dst.display()));
    }
    // The old log must not come back beside the new index: SQLite would play
    // it into that.
    crate::store::sync_dir(std::path::Path::new(&cfg.data))?;
    std::fs::rename(&new.0, &dst)?;
    crate::store::sync_dir(std::path::Path::new(&cfg.data))?;
    crate::grants::step("restore.index");
    if layout < crate::store::LAYOUT {
        crate::layout::migrate(&crate::db::Db::open(dst.to_str().unwrap_or_default())?, &store, layout.max(1)).await?;
    }

    // 5. What the store knows and the backup does not.
    let s = AppState::open_as(cfg, true).await?;
    let mut again = 0;
    for t in &removals {
        again += u64::from(remove_again(&s, t).await?);
    }
    while crate::gc::run(&s, 5000).await? {}
    let mut taken = 0;
    let tombs: std::collections::HashSet<Tombstone> = s.store.list_tombstones().await?.into_iter().collect();
    for id in &newer {
        let Some(rec) = s.store.get_ipns(id).await? else { continue };
        taken += u64::from(crate::admin::index_pin(&s, &PinId::parse(id)?, &rec, &tombs).await?.is_some());
    }
    s.store.forget_unused(&s.db)?;
    while crate::gc::run(&s, 5000).await? {}
    std::fs::remove_file(&under_way)?;
    if grants > 0 {
        println!("dropped {grants} share links: some may have been revoked since the backup (--keep-grants keeps them)");
    }
    if again > 0 {
        println!("{again} removal(s) made since the backup were made again");
    }
    if taken > 0 {
        println!("{taken} pin(s) published or updated since the backup were in the store and are in the index again");
    }
    if from.is_none() {
        println!(
            "restored the index from its replica, and {ipns} IPNS records. Share links that were made in the last seconds are gone, and any that were turned off then work again: tell your users to look"
        );
        return Ok(());
    }
    println!("restored the index, {blocks} blocks and {ipns} IPNS records; run resync-kubo to pin them in Kubo again");
    if let Some(first) = missing.first() {
        bail!("{} block(s) that the index names are not in the backup, such as {first}. Run kunai-server fsck to see which pins need them", missing.len());
    }
    Ok(())
}

/// The sequence number of the head a record names, if all of it verifies.
async fn head_seq(store: &Store, pin: &PinId, rec: &[u8]) -> Option<u64> {
    let i = verify::verify_ipns(pin, rec, now()).ok()?;
    let b = store.get_block(&i.head.to_string()).await.ok()??;
    Some(verify::verify_head(pin, &i.head, &b).ok()?.seq)
}

/// Make a removal again that the index does not have. Its share links went
/// with it, and the log says when it was found.
async fn remove_again(s: &AppState, t: &Tombstone) -> Result<bool> {
    let by = if t.by_instance { crate::removal::By::Operator } else { crate::removal::By::Owner };
    const WHY: &str = "removed after the backup that was restored";
    match t.n {
        None => match s.db.pin(&t.pin)?.filter(|r| !r.removed) {
            Some(r) => Ok(crate::removal::pin(s, &r, by, WHY).await?.is_some()),
            None => Ok(false),
        },
        Some(n) => match s.db.version_by_n(&t.pin, n)?.filter(|v| !v.removed) {
            Some(v) => Ok(crate::removal::version(s, &v, by, WHY).await?.is_some()),
            None => Ok(false),
        },
    }
}
