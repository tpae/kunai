//! What an operator does about abuse, from the command line (D248 to D250):
//! read reports, remove, block. The commands work on the index and the store
//! themselves, also beside a running server, which looks for what they
//! queued every second.
//!
//! None of them opens a pin. The one exception opens a link that somebody
//! reported and so handed over.

use crate::admin::normalize;
use crate::api::now;
use crate::config::Config;
use crate::pages::utc;
use crate::removal::{self, By};
use crate::state::AppState;
use anyhow::{Context, Result, bail};
use kunai_core::cids::Cid;
use kunai_core::grant::{Grant, Token};
use kunai_core::pinid::PinId;
use kunai_core::records::Signed;
use kunai_core::tree::{self, Child, Kind};
use kunai_core::util::shown;
use rusqlite::{OptionalExtension, params};
use std::path::Path;

/// `kunai-server remove <pin ID | version CID> --reason <text>`.
pub async fn remove(cfg: Config, target: &str, reason: &str) -> Result<()> {
    if reason.trim().is_empty() {
        bail!("give a reason: it goes into the log of removals");
    }
    let s = AppState::open(cfg).await?;
    let t = normalize(target)?;
    let (what, pin, purge) = if PinId::parse(&t).is_ok() {
        let r = s.db.pin(&t)?.with_context(|| format!("there is no pin {t} here"))?;
        ("pin", t.clone(), removal::pin(&s, &r, By::Operator, reason).await?)
    } else {
        let v = s.db.version_by_cid(&t)?.with_context(|| format!("{t} is no version of a pin here. A single block can be denied: kunai-server deny"))?;
        ("version", v.pin.clone(), removal::version(&s, &v, By::Operator, reason).await?)
    };
    if purge.is_none() {
        bail!("the {what} {t} was removed before");
    }
    removal::finish(&s, Some(&pin), &purge.unwrap_or_default()).await?;
    if let Err(e) = s.store.sweep_now().await {
        println!("no removed block is served, and the bytes of some are still in the store ({e:#}): the server tries again each minute");
    }
    let waiting: u64 = s.db.conn().query_row("SELECT (SELECT count(*) FROM gc_queue) + (SELECT count(*) FROM gc_blocks)", [], |r| r.get(0))?;
    println!("removed the {what} {t}");
    if waiting > 0 {
        println!("{waiting} block(s) are still to be deleted from the store: the server goes on with it, or the next start");
    }
    Ok(())
}

pub async fn removals(cfg: Config) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let c = s.db.conn();
    let mut st = c.prepare("SELECT at, by, pin, version, account, reason FROM removals ORDER BY id")?;
    type Row = (u64, String, String, Option<String>, Option<String>, String);
    for r in st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))? {
        let (at, by, pin, version, account, reason): Row = r?;
        println!("{}\t{by}\t{pin}\t{}\t{}\t{}", utc(at), version.as_deref().unwrap_or("whole pin"), account.as_deref().unwrap_or("-"), shown(&reason));
    }
    Ok(())
}

// ------------------------------------------------------------------ blocks

pub async fn block(cfg: Config, key: &str, reason: &str) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let id = PinId::parse(key).with_context(|| format!("{key} is neither a pin ID nor an account ID"))?.to_string();
    s.db.conn().execute("INSERT OR REPLACE INTO blocked (id, reason, created) VALUES (?1, ?2, ?3)", params![id, reason, now()])?;
    println!("blocked {id}: it publishes nothing more here. Nothing was removed");
    match s.db.claim_of(&id)? {
        Some(a) => println!("this pin is linked to account {a}: kunai-server owned {id} lists its pins, kunai-server block {a} blocks them all"),
        None => {
            let (pins, _) = s.db.account_usage(&id)?;
            println!("{pins} pin(s) are linked to it: kunai-server owned {id} lists them");
        }
    }
    Ok(())
}

pub async fn unblock(cfg: Config, key: &str) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let id = PinId::parse(key)?.to_string();
    let n = s.db.conn().execute("DELETE FROM blocked WHERE id = ?1", [&id])?;
    println!("{id} {}", if n == 1 { "may publish again" } else { "was not blocked" });
    Ok(())
}

pub async fn blocked(cfg: Config) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let c = s.db.conn();
    let mut st = c.prepare("SELECT created, id, reason FROM blocked ORDER BY created")?;
    for r in st.query_map([], |r| Ok((r.get::<_, u64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))? {
        let (at, id, reason) = r?;
        println!("{}\t{id}\t{}", utc(at), shown(&reason));
    }
    Ok(())
}

/// Every pin linked to the account of `key`, or to `key` as an account.
pub async fn owned(cfg: Config, key: &str) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let id = PinId::parse(key)?.to_string();
    let account = s.db.claim_of(&id)?.unwrap_or(id);
    let c = s.db.conn();
    let mut st = c.prepare(
        "SELECT c.pin, p.created, p.updated, p.latest_n, coalesce(u.bytes, 0), EXISTS (SELECT 1 FROM blocked WHERE id = c.pin)
         FROM claims c JOIN pins p ON p.id = c.pin LEFT JOIN usage u ON u.pin = c.pin WHERE c.account = ?1 ORDER BY p.created, c.pin",
    )?;
    type Row = (String, u64, u64, u64, i64, bool);
    let rows: Vec<Row> =
        st.query_map([&account], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?.collect::<rusqlite::Result<_>>()?;
    println!("account {account}: {} pin(s)", rows.len());
    for (pin, created, updated, n, bytes, blocked) in rows {
        println!("{pin}\tmade {}\tlast version {n} on {}\t{bytes} bytes{}", utc(created), utc(updated), if blocked { "\tblocked" } else { "" });
    }
    let gone: u64 = c.query_row("SELECT count(*) FROM removals WHERE account = ?1 AND version IS NULL", [&account], |r| r.get(0))?;
    if gone > 0 {
        println!("{gone} more pin(s) of it were removed by the instance: kunai-server removals");
    }
    Ok(())
}

// ----------------------------------------------------------------- reports

pub async fn reports(cfg: Config) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let c = s.db.conn();
    let mut st = c.prepare(
        "SELECT r.id, r.created, r.pin, r.link, r.reason, EXISTS (SELECT 1 FROM grants WHERE lookup = r.lookup) FROM reports r ORDER BY r.pin, r.id",
    )?;
    type Row = (i64, u64, String, String, String, bool);
    for r in st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))? {
        let (id, at, pin, link, reason, live): Row = r?;
        println!("{id}\t{}\t{pin}\t{link}{}\t{}", utc(at), if live { "" } else { " (ended)" }, shown(&reason));
    }
    Ok(())
}

pub async fn close_report(cfg: Config, id: i64) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let c = s.db.conn();
    let n = c.execute("DELETE FROM reports WHERE lookup = (SELECT lookup FROM reports WHERE id = ?1)", [id])?;
    if n == 0 {
        bail!("there is no open report {id}");
    }
    drop(c);
    crate::grants::erase(&s.db);
    println!("closed {n} report(s) of this link, and erased it from the queue");
    Ok(())
}

/// What a reported link shows. The link is read from the queue and opened in
/// this process; it does not count as a use.
pub async fn open_report(cfg: Config, id: i64, to: Option<&Path>) -> Result<()> {
    let s = AppState::open(cfg).await?;
    let (link, reason): (String, String) =
        s.db.conn()
            .query_row("SELECT link, reason FROM reports WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?
            .with_context(|| format!("there is no open report {id}"))?;
    let token = Token::parse(link.rsplit('/').next().unwrap_or_default())?;
    let record: Option<Vec<u8>> = s.db.conn().query_row("SELECT record FROM grants WHERE lookup = ?1", [&token.lookup()[..]], |r| r.get(0)).optional()?;
    let record = record.context("this link has ended since it was reported, so it opens nothing. The pin is in `kunai-server report list`")?;
    let g = Grant::decode(&record)?;
    let access = g.open(&token.wrap())?;
    let pin = g.pin_id()?;
    let v = match &g.version {
        Some(c) => s.db.version_by_cid(&c.to_string())?,
        None => match crate::link::followed(&s, &pin.to_string(), &crate::link::Follow::of(&access))? {
            Some(tip) => s.db.remaining(&pin.to_string(), tip)?,
            None => None,
        },
    }
    .context("the version this link shows is gone")?;
    println!("report   {id}: {}", shown(&reason));
    println!("link     {link}");
    println!("pin      {pin}");
    println!("version  {} ({})", v.cid, v.n);
    println!("account  {}", s.db.claim_of(&pin.to_string())?.as_deref().unwrap_or("none"));
    let rt = tokio::runtime::Handle::current();
    let to = to.map(Path::to_path_buf);
    let s2 = s.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let s = s2;
        let mut src = |c: &Cid| match rt.block_on(s.store.get_block(&c.to_string())) {
            Ok(Some(b)) => Ok(b.to_vec()),
            _ => Err(kunai_core::Error::Invalid(format!("block {c} is no longer stored"))),
        };
        let cid = kunai_core::cids::parse(&v.cid)?;
        let record = kunai_core::verify::verify_version(&pin, &cid, &src(&cid)?)?;
        let title = access.meta(&record)?.and_then(|m| m.title);
        if let Some(n) = title.as_deref().or(access.path_name()) {
            println!("name     {}", shown(n));
        }
        let top = access.top(&mut src, &record)?.context("the version does not have what this link is for")?;
        if let Some(d) = &to {
            std::fs::create_dir(d).with_context(|| format!("{} must not exist yet", d.display()))?;
        }
        let mut out = Out { src: &mut src, tree: record.is_tree(), files: 0 };
        match top.entry.kind {
            Kind::Dir => {
                let node = tree::load_node(out.src, &top.cid, &top.key)?;
                out.folder(&node, "", to.as_deref())?;
            }
            _ => out.file(&top, "content", to.as_deref())?,
        }
        println!(
            "{} file(s){}",
            out.files,
            to.map_or(String::new(), |d| format!(" written to {}. Handle them as you would anything from a stranger", d.display()))
        );
        Ok(())
    })
    .await?
}

struct Out<'a> {
    src: &'a mut dyn FnMut(&Cid) -> kunai_core::Result<Vec<u8>>,
    tree: bool,
    files: u64,
}

impl Out<'_> {
    fn folder(&mut self, node: &tree::Node, at: &str, to: Option<&Path>) -> Result<()> {
        for c in tree::list_dir(self.src, node)? {
            let path = if at.is_empty() { c.entry.name.clone() } else { format!("{at}/{}", c.entry.name) };
            // Names were checked: no `/`, no `..`.
            let file = to.map(|d| d.join(&c.entry.name));
            if c.entry.kind == Kind::Dir {
                if let Some(d) = &file {
                    std::fs::create_dir(d)?;
                }
                let sub = tree::load_node(self.src, &c.cid, &c.key)?;
                self.folder(&sub, &path, file.as_deref())?;
            } else {
                self.file(&c, &path, to)?;
            }
        }
        Ok(())
    }

    /// Every file is written as a plain one: nothing here runs, and a
    /// symlink is a file that holds its target.
    fn file(&mut self, c: &Child, path: &str, to: Option<&Path>) -> Result<()> {
        self.files += 1;
        println!("  {:>12}  {}", c.entry.size, shown(path));
        let (Some(dir), true) = (to, matches!(c.entry.kind, Kind::File | Kind::Chunked | Kind::Symlink)) else { return Ok(()) };
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(dir.join(path.rsplit('/').next().unwrap_or("content")))?;
        if self.tree {
            tree::read_file_with(self.src, c, &mut |b| std::io::Write::write_all(&mut f, b).map_err(|e| kunai_core::Error::Invalid(e.to_string())))?;
        } else {
            std::io::Write::write_all(&mut f, &tree::open_text(&c.key, &(self.src)(&c.cid)?)?)?;
        }
        // A copy that is kept as evidence is often followed by a removal.
        f.sync_all()?;
        crate::store::sync_dir(dir)?;
        Ok(())
    }
}
