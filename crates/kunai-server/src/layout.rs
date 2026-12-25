//! Bringing stored data up to date when this kunai starts (D251). The index
//! has `db::MIGRATIONS`; this is the block store's part. A step can be cut
//! short at any point and run again: it writes nothing that a second run would
//! not write the same, and the store's version number changes last.
//!
//! From session 9 on stored data is migrated, never refused. What is older
//! than index schema 6 and store layout 1 is refused by name, as before.

use crate::db::{BY_INSTANCE, Db};
use crate::store::{LAYOUT, Store, Tombstone};
use anyhow::{Result, bail};

/// Whether `db_path` or the store are of an older version.
pub fn index_is_old(db_path: &str) -> Result<bool> {
    let p = std::path::Path::new(db_path);
    Ok(p.exists() && crate::db::version_of(p)? < crate::db::SCHEMA_VERSION)
}

pub async fn migrate(db: &Db, store: &Store, from: u32) -> Result<()> {
    let mut v = from;
    if v == 0 {
        // Nothing in it yet.
        store.put_probe().await?;
        return store.set_layout(LAYOUT).await;
    }
    while v < LAYOUT {
        match v {
            1 => tombstones(db, store).await?,
            // Nothing in it changes: packs are only allowed from now on.
            2 => {}
            _ => bail!("no migration from store layout {v}"),
        }
        crate::grants::step("migrate.store.written");
        v += 1;
        store.set_layout(v).await?;
        tracing::info!("the block store now has layout {v}");
    }
    Ok(())
}

/// To layout 2: every removal in the index has a tombstone that says whose.
async fn tombstones(db: &Db, store: &Store) -> Result<()> {
    let row = |r: &rusqlite::Row, whole: bool| {
        Ok(Tombstone { pin: r.get(0)?, n: if whole { None } else { Some(r.get(1)?) }, by_instance: r.get::<_, i64>(2)? == BY_INSTANCE })
    };
    let all: Vec<Tombstone> = {
        let c = db.conn();
        let mut a: Vec<Tombstone> =
            c.prepare("SELECT id, 0, removed FROM pins WHERE removed != 0")?.query_map([], |r| row(r, true))?.collect::<rusqlite::Result<_>>()?;
        a.extend(
            c.prepare("SELECT v.pin, v.n, v.removed FROM versions v JOIN pins p ON p.id = v.pin WHERE v.removed != 0 AND p.removed = 0")?
                .query_map([], |r| row(r, false))?
                .collect::<rusqlite::Result<Vec<_>>>()?,
        );
        a
    };
    for (i, t) in all.iter().enumerate() {
        store.put_tombstone(t).await?;
        if i == 0 {
            crate::grants::step("migrate.store.begun");
        }
    }
    Ok(())
}
