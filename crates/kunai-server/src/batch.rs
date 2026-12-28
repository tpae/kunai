//! Writes to the index that come together go in one transaction (D329).
//!
//! A publish on its own writes the same few pages of the index as every other
//! publish: the ends of its tables, the roots of its trees. In a transaction
//! each, a thousand publishes write those pages a thousand times. Here one
//! thread begins a transaction, runs whatever waits, each job in a savepoint
//! of its own, and commits once. A job that fails takes back what it did and
//! nothing else. A second thread gets the commit onto the disk and only then
//! answers; meanwhile the first is at the next transaction.

use crate::db::Db;
use rusqlite::{Transaction, TransactionBehavior::Immediate};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Receiver, Sender, channel, sync_channel};
use std::time::{Duration, Instant};

/// Says how the commit ended, to the one who waits for this job.
type Answer = Box<dyn FnOnce(Result<(), &str>) + Send>;
/// Does the work. Whether to keep it, and what to do when that is known.
type Work = Box<dyn FnOnce(&Transaction) -> (bool, Answer) + Send>;

/// Jobs in one transaction, and how long it takes more of them: whoever writes
/// without this thread, or a reader's checkpoint, waits that long at most.
const JOBS: usize = 256;
const TIME: Duration = Duration::from_millis(10);
/// Pages written to the log after which they are copied into the database, as
/// SQLite does it by itself; and pages in the log from which on it is made to
/// start over.
pub const COPY: u32 = 1000;
const LONG: i64 = 1500;

pub struct Batches(Sender<Work>);

impl Batches {
    /// The threads end when this is dropped. They hold the index only while
    /// they work, so that they do not keep it open.
    pub fn start(db: crate::db::WeakDb) -> std::io::Result<Self> {
        let (tx, rx) = channel::<Work>();
        let (down, committed) = channel();
        let (long, full) = sync_channel(1);
        let (flushed, copied) = (db.clone(), db.clone());
        std::thread::Builder::new().name("index".into()).spawn(move || {
            if let Some(db) = db.open() {
                // `copy` does it now; the writer, if that falls behind.
                let _ = db.conn().pragma_update(None, "wal_autocheckpoint", 4 * LONG);
                db.wake_when_long(long);
            }
            while let Ok(first) = rx.recv() {
                let Some(db) = db.open() else { return };
                let _ = down.send(commit(&db, first, &rx));
            }
        })?;
        std::thread::Builder::new().name("index-copy".into()).spawn(move || copy(&copied, &full))?;
        std::thread::Builder::new().name("index-log".into()).spawn(move || answer(&flushed, &committed))?;
        Ok(Batches(tx))
    }

    /// Run `f` in a transaction. What it wrote is on the disk when this
    /// returns `Ok`; an error it returns takes its writes back.
    pub async fn run<T, E>(&self, f: impl FnOnce(&Transaction) -> Result<T, E> + Send + 'static) -> Result<T, E>
    where
        T: Send + 'static,
        E: From<anyhow::Error> + Send + 'static,
    {
        let (done, told) = tokio::sync::oneshot::channel();
        let work = move |tx: &Transaction| -> (bool, Answer) {
            let r = f(tx);
            let keep = r.is_ok();
            let answer = move |end: Result<(), &str>| {
                let _ = done.send(end.map_err(|e| anyhow::anyhow!("writing the index: {e}").into()).and(r)); // the request may have ended
            };
            (keep, Box::new(answer))
        };
        let gone = || E::from(anyhow::anyhow!("a write to the index did not end"));
        self.0.send(Box::new(work)).map_err(|_| gone())?;
        told.await.map_err(|_| gone())?
    }
}

/// A transaction that ended.
struct Ended {
    /// The commit to wait for, or why there is none.
    end: Result<u64, String>,
    answers: Vec<Answer>,
}

fn commit(db: &Db, first: Work, more: &Receiver<Work>) -> Ended {
    let mut answers = vec![];
    let mut c = db.conn();
    let all = || -> rusqlite::Result<()> {
        let tx = c.transaction_with_behavior(Immediate)?;
        let begun = Instant::now();
        let mut next = Some(first);
        while let Some(work) = next {
            tx.execute_batch("SAVEPOINT job")?;
            // One that panics is answered by the end of its channel.
            let keep = match catch_unwind(AssertUnwindSafe(|| work(&tx))) {
                Ok((keep, answer)) => (keep, answers.push(answer)).0,
                Err(_) => false,
            };
            // After some errors (a full disk) SQLite takes everything back:
            // then this fails, and nobody is told that anything was stored.
            tx.execute_batch(if keep { "RELEASE job" } else { "ROLLBACK TO job; RELEASE job" })?;
            next = if answers.len() < JOBS && begun.elapsed() < TIME { more.try_recv().ok() } else { None };
        }
        tx.commit()
    };
    let r = all();
    let n = c.release();
    Ended { end: r.map(|()| n).map_err(|e| e.to_string()), answers }
}

/// Copy the log into the database while others write. SQLite would do that
/// within a commit, and hold up all that wait for the next.
fn copy(db: &crate::db::WeakDb, full: &Receiver<()>) {
    let passive = |c: &rusqlite::Connection| c.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| r.get::<_, i64>(1));
    let mut own = None;
    while full.recv().is_ok() {
        let Some(db) = db.open() else { return };
        let copied = db.beside(&mut own).and_then(passive);
        // The log starts over when all of it was copied and nobody reads it.
        // Under steady writing that never comes by itself.
        let r = match copied {
            Ok(pages) if pages >= LONG => passive(&db.conn()).map(drop),
            r => r.map(drop),
        };
        if let Err(e) = r {
            tracing::warn!("copying the index's log: {e}"); // the writer does it, later
        }
    }
}

fn answer(db: &crate::db::WeakDb, committed: &Receiver<Ended>) {
    while let Ok(first) = committed.recv() {
        let ended: Vec<Ended> = std::iter::once(first).chain(committed.try_iter()).collect();
        // One flush for all of them.
        let last = ended.iter().filter_map(|e| e.end.as_ref().ok()).max();
        if let (Some(n), Some(db)) = (last, db.open()) {
            db.on_the_disk(*n);
        }
        for e in ended {
            for a in e.answers {
                a(e.end.as_ref().map(|_| ()).map_err(String::as_str));
            }
        }
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "a test fails by it")]
mod tests {
    use super::*;
    use anyhow::{Result, bail};

    fn open() -> (tempfile::TempDir, Db) {
        let d = tempfile::tempdir().unwrap();
        let db = Db::open(d.path().join("kunai.db").to_str().unwrap()).unwrap();
        db.conn().execute_batch("CREATE TABLE t (x INTEGER NOT NULL)").unwrap();
        (d, db)
    }

    fn rows(db: &Db) -> Vec<i64> {
        let c = db.read();
        let mut q = c.prepare("SELECT x FROM t ORDER BY x").unwrap();
        q.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
    }

    /// Staged uploads and links are written beside the batches, and their log
    /// starts over just the same.
    #[test]
    fn the_log_stays_short_whoever_writes() {
        let (d, db) = open();
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(db.write(|tx| tx.execute("INSERT INTO t VALUES (1)", []).map_err(anyhow::Error::from))).unwrap();
        db.conn().execute_batch("CREATE TABLE b (x BLOB NOT NULL)").unwrap();
        for _ in 0..400 {
            db.conn().execute("INSERT INTO b VALUES (randomblob(100000))", []).unwrap();
        }
        let log = std::fs::metadata(d.path().join("kunai.db-wal")).unwrap().len() >> 20;
        assert!(log < 14, "a log of {log} MiB after 40 MB");
    }

    /// Many at once share commits; one that fails, or panics, is alone in it.
    #[test]
    fn each_job_stands_and_falls_alone() {
        let (_d, db) = open();
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(4).build().unwrap();
        let before = db.commits().0;
        // Hold the connection until all of them wait.
        let held = db.conn();
        let jobs: Vec<_> = (0..90i64)
            .map(|i| {
                let db = db.clone();
                rt.spawn(async move {
                    db.write(move |tx| -> Result<i64> {
                        tx.execute("INSERT INTO t VALUES (?1)", [i])?;
                        match i % 3 {
                            0 => Ok(i),
                            1 => bail!("no {i}"),
                            _ => panic!("job {i}"),
                        }
                    })
                    .await
                })
            })
            .collect();
        std::thread::sleep(Duration::from_millis(300));
        drop(held);
        for (i, j) in jobs.into_iter().enumerate() {
            let r = rt.block_on(j).unwrap();
            match i % 3 {
                0 => assert_eq!(r.unwrap(), i as i64),
                1 => assert_eq!(r.unwrap_err().to_string(), format!("no {i}")),
                _ => assert!(r.unwrap_err().to_string().contains("did not end")),
            }
        }
        assert_eq!(rows(&db), (0..30).map(|i| i * 3).collect::<Vec<_>>());
        let commits = db.commits().0 - before;
        assert!(commits <= 5, "90 jobs took {commits} commits");
    }

    /// When the transaction is lost, everybody in it is told so.
    #[test]
    fn nobody_is_told_of_what_was_lost() {
        let (_d, db) = open();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let held = db.conn();
        let put = |x: i64, spoil: bool| {
            let db = db.clone();
            let f = async move {
                db.write(move |tx| -> Result<()> {
                    tx.execute("INSERT INTO t VALUES (?1)", [x])?;
                    // As SQLite does by itself when the disk is full.
                    if spoil {
                        tx.execute_batch("ROLLBACK")?;
                    }
                    Ok(())
                })
                .await
            };
            let j = rt.spawn(f);
            std::thread::sleep(Duration::from_millis(100));
            j
        };
        let (one, two) = (put(1, false), put(2, true));
        drop(held);
        assert!(rt.block_on(one).unwrap().is_err() && rt.block_on(two).unwrap().is_err());
        assert_eq!(rows(&db), [0i64; 0]);
        rt.block_on(put(3, false)).unwrap().unwrap();
        assert_eq!(rows(&db), [3]);
    }
}
