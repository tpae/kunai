//! The connections to the index, and room on the disk.

use super::*;

/// One connection writes. Reads have connections of their own, which the
/// write-ahead log lets work beside it and beside each other (D257). A read
/// that starts after a write was committed sees it.
pub(super) struct Conns {
    pub(super) write: Mutex<Connection>,
    pub(super) read: Vec<Mutex<Connection>>,
    pub(super) turn: std::sync::atomic::AtomicUsize,
    pub(super) disk: Disk,
    /// The commits up to which the log was emptied (`grants::erase`), and the
    /// connection that copies most of it before.
    pub(super) erased: Mutex<(Option<u64>, Option<Connection>)>,
    /// Writes that come together (`Db::write`); started with the first.
    pub(super) batches: std::sync::OnceLock<crate::batch::Batches>,
}

/// The index, for a thread that must not keep it open.
#[derive(Clone)]
pub struct WeakDb(pub(super) std::sync::Weak<Conns>);

impl WeakDb {
    pub fn open(&self) -> Option<Db> {
        self.0.upgrade().map(Db)
    }
}

/// Gets commits onto the disk, many with one flush (D319). SQLite writes a
/// commit to its log and does not wait (`synchronous = NORMAL`). Whoever
/// wrote gives the connection back and then waits here until the log was
/// flushed after their commit; those who wait while a flush runs share the next.
pub(super) struct Disk {
    /// The write-ahead log. None: the index has none, and SQLite flushes.
    pub(super) log: Option<String>,
    pub(super) file: Mutex<Option<std::fs::File>>,
    /// Commits written, in the order of the log.
    pub(super) written: std::sync::atomic::AtomicU64,
    /// Commits that are on the disk, and whether somebody is flushing.
    pub(super) down: Mutex<(u64, bool)>,
    pub(super) changed: std::sync::Condvar,
    pub(super) flushes: std::sync::atomic::AtomicU64,
    /// Who copies the log into the database, and the pages that had been
    /// written when it was last woken.
    pub(super) copier: std::sync::OnceLock<std::sync::mpsc::SyncSender<()>>,
    pub(super) copied_at: std::sync::atomic::AtomicU32,
}

impl Disk {
    /// Wait until commit `n` is on the disk.
    pub(super) fn wait(&self, n: u64) {
        let lock = || self.down.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = lock();
        while s.0 < n {
            if s.1 {
                s = self.changed.wait(s).unwrap_or_else(|e| e.into_inner());
                continue;
            }
            s.1 = true;
            drop(s);
            let covers = self.written.load(std::sync::atomic::Ordering::SeqCst);
            if let Err(e) = self.flush() {
                // Nobody can say what is on the disk now, and asking again
                // would be told that all is well. The next start reads what is.
                tracing::error!("flushing the index's log: {e}: this server stops, since it can promise nothing");
                std::process::abort();
            }
            s = lock();
            *s = (s.0.max(covers), false);
            self.changed.notify_all();
        }
    }
    pub(super) fn flush(&self) -> std::io::Result<()> {
        let Some(log) = &self.log else { return Ok(()) };
        let mut f = self.file.lock().unwrap_or_else(|e| e.into_inner());
        if f.is_none() {
            *f = Some(std::fs::File::open(log)?);
        }
        self.flushes.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        f.as_ref().map_or(Ok(()), |f| f.sync_data())
    }
}

/// The connection that writes. Letting go of it waits until what was
/// committed on it is on the disk, so that nobody is told of it before.
pub struct Writing<'a> {
    /// Some until it is dropped.
    pub(super) c: Option<MutexGuard<'a, Connection>>,
    pub(super) disk: &'a Disk,
    pub(super) changes: u64,
}

impl std::ops::Deref for Writing<'_> {
    type Target = Connection;
    #[expect(clippy::expect_used, reason = "only `drop` takes the connection out")]
    fn deref(&self) -> &Connection {
        self.c.as_ref().expect("held until the drop")
    }
}

impl std::ops::DerefMut for Writing<'_> {
    #[expect(clippy::expect_used, reason = "only `drop` takes the connection out")]
    fn deref_mut(&mut self) -> &mut Connection {
        self.c.as_mut().expect("held until the drop")
    }
}

impl Writing<'_> {
    /// Let go without waiting. Nobody may be told of what was written before
    /// `Db::on_the_disk` has returned for this number.
    pub fn release(mut self) -> u64 {
        self.let_go()
    }

    pub(super) fn let_go(&mut self) -> u64 {
        use std::sync::atomic::Ordering::SeqCst;
        let Some(c) = self.c.take() else { return 0 };
        // Under the lock, so that the numbers are in the order of the log. One
        // who wrote nothing may have read what another has just committed, and
        // waits for that.
        let n = if c.total_changes() == self.changes { self.disk.written.load(SeqCst) } else { self.disk.written.fetch_add(1, SeqCst) + 1 };
        if let Some(copier) = self.disk.copier.get() {
            let (pages, last) = (pages_written(&c), &self.disk.copied_at);
            if pages.wrapping_sub(last.load(SeqCst)) >= crate::batch::COPY {
                last.store(pages, SeqCst);
                let _ = copier.try_send(()); // one is under way
            }
        }
        drop(c);
        n
    }
}

impl Drop for Writing<'_> {
    fn drop(&mut self) {
        self.disk.until_down(self.let_go());
    }
}

/// Pages that this connection has put into the log since it opened, which may
/// have gone round.
pub(super) fn pages_written(c: &Connection) -> u32 {
    let (mut n, mut most) = (0, 0);
    // SAFETY: the handle is that of an open connection, which is held here.
    unsafe { rusqlite::ffi::sqlite3_db_status(c.handle(), rusqlite::ffi::SQLITE_DBSTATUS_CACHE_WRITE, &mut n, &mut most, 0) };
    n as u32
}

impl Disk {
    /// Wait until commit `n` is on the disk. 0 is none.
    pub(super) fn until_down(&self, n: u64) {
        if self.log.is_none() || self.down.lock().unwrap_or_else(|e| e.into_inner()).0 >= n {
            return;
        }
        waiting(|| self.wait(n));
    }
}

/// Wait for the disk or for others who do. The threads that answer requests
/// are few: another takes over the work of this one, and can bring its own
/// commit to the same flush.
pub(super) fn waiting<T>(f: impl FnOnce() -> T) -> T {
    match tokio::runtime::Handle::try_current() {
        Ok(h) if h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => tokio::task::block_in_place(f),
        _ => f(),
    }
}
