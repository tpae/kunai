//! Small files of a store on local disk, written many at a time (D320).
//!
//! A file is flushed before it gets its name, and its folder after, as
//! `object_store` does it. One at a time, each of these flushes is a commit
//! of the file system's own journal, and that is what limited how much a
//! server could take in. Here one thread takes all files that wait: it writes
//! them, has them all flushed at once, names them, and flushes each folder
//! once. Nobody is answered before
//! the folder with their file was flushed.

use bytes::Bytes;
use std::fs::{File, OpenOptions};
use std::io::{Error, ErrorKind, Result, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use tokio::sync::oneshot;

/// Larger files go one by one: writing them takes longer than flushing them.
pub const SMALL: usize = 64 << 10;
/// Files in one group.
const GROUP: usize = 512;

/// A file's name when it is whole, and what is in it.
pub type Whole = (PathBuf, Bytes);

struct Job {
    files: Vec<Whole>,
    /// Gets its name when those of `files` are on the disk.
    last: Option<Whole>,
    done: oneshot::Sender<Result<()>>,
}

/// The thread that writes; it ends when the last of these is dropped.
#[derive(Clone)]
pub struct Together(Sender<Job>);

impl Together {
    pub fn start() -> Result<Self> {
        let (tx, rx) = channel();
        std::thread::Builder::new().name("store".into()).spawn(move || work(&rx))?;
        Ok(Together(tx))
    }

    /// Write files under their names, on the disk when this returns; and then
    /// `last`, which nobody can see before the others are there to stay.
    /// `NotFound` says that a folder does not exist.
    pub async fn write(&self, files: Vec<Whole>, last: Option<Whole>) -> Result<()> {
        let (done, told) = oneshot::channel();
        let gone = || Error::other("the thread that writes the store has ended");
        self.0.send(Job { files, last, done }).map_err(|_| gone())?;
        told.await.map_err(|_| gone())?
    }
}

fn work(jobs: &Receiver<Job>) {
    let helpers = Helpers::start();
    while let Ok(first) = jobs.recv() {
        let mut n = first.files.len();
        let mut group = vec![first];
        while n < GROUP
            && let Ok(j) = jobs.try_recv()
        {
            n += j.files.len();
            group.push(j);
        }
        let results = write_all(&group, &helpers);
        for (j, r) in group.into_iter().zip(results) {
            let _ = j.done.send(r); // the request may have ended
        }
    }
}

fn write_all(group: &[Job], helpers: &Helpers) -> Vec<Result<()>> {
    // Which job a file is of, and whether it comes last there.
    let first = group.iter().enumerate().flat_map(|(n, j)| j.files.iter().map(move |f| (n, false, f)));
    let all: Vec<(usize, bool, &Whole)> = first.chain(group.iter().enumerate().filter_map(|(n, j)| Some((n, true, j.last.as_ref()?)))).collect();
    // Names are made and changed one after the other: the folder is one, and
    // so is its lock. All else is done by many at once.
    let (mut at, mut files) = (vec![], vec![]);
    for (_, _, (to, bytes)) in &all {
        let (f, p) = create(to).map(|(f, p)| (Ok(f), Some(p))).unwrap_or_else(|e| (Err(e), None));
        files.push(f.map(|f| (f, bytes.clone())));
        at.push(p);
    }
    let many = all.len() > 1;
    let written = helpers.each(files, move |(mut f, bytes): (File, Bytes)| {
        f.write_all(&bytes)?;
        if many {
            start_writing(&f);
        }
        Ok(f)
    });
    // The first flush alone: it commits the file system's journal, for all of
    // them. Each of the others then still empties the disk's cache, which
    // many can share if they ask together.
    let flushed = helpers.each(first_alone(written), |f: Unflushed| f.flush());

    let mut results: Vec<Result<()>> = group.iter().map(|_| Ok(())).collect();
    for ((n, ..), f) in all.iter().zip(flushed) {
        note(&mut results, *n, f);
    }
    for last in [false, true] {
        // Only now their names; none for a job of which anything failed.
        let mut named: Vec<(usize, &Path)> = vec![];
        for ((n, _, (to, _)), at) in all.iter().zip(&mut at).filter(|(f, _)| f.1 == last) {
            let Some(at) = at.take() else { continue };
            let r = if matches!(results.get(*n), Some(Ok(()))) { std::fs::rename(&at, to) } else { Err(ErrorKind::Other.into()) };
            if r.is_err() {
                let _ = std::fs::remove_file(&at);
            } else {
                named.push((*n, to.parent().unwrap_or(Path::new("/"))));
            }
            note(&mut results, *n, r);
        }
        let mut folders: Vec<&Path> = named.iter().map(|n| n.1).collect();
        folders.sort_unstable();
        folders.dedup();
        let down = helpers.each(first_alone(folders.iter().map(File::open).collect()), |f: Unflushed| f.flush());
        for (n, d) in named {
            if let Some(Err(e)) = folders.binary_search(&d).ok().and_then(|i| down.get(i)) {
                note(&mut results, n, Err(Error::new(e.kind(), e.to_string())));
            }
        }
    }
    results
}

/// A job's first error is the one it is told.
fn note(results: &mut [Result<()>], n: usize, r: Result<()>) {
    if let (Err(e), Some(x)) = (r, results.get_mut(n))
        && x.is_ok()
    {
        *x = Err(e);
    }
}

/// A file that may have been flushed already.
struct Unflushed(File, bool);

impl Unflushed {
    fn flush(self) -> Result<()> {
        if self.1 { Ok(()) } else { self.0.sync_all() }
    }
}

fn first_alone(files: Vec<Result<File>>) -> Vec<Result<Unflushed>> {
    let mut first = true;
    files
        .into_iter()
        .map(|f| f.and_then(|f| if std::mem::take(&mut first) { f.sync_all().map(|()| Unflushed(f, true)) } else { Ok(Unflushed(f, false)) }))
        .collect()
}

/// Threads that do one step for the files of a group at once.
struct Helpers(Vec<Sender<Box<dyn FnOnce() + Send>>>);

/// More made no difference on the disk this was measured on (D328).
const HELPERS: usize = 7;

impl Helpers {
    /// As many as start; without any, the caller does it all.
    fn start() -> Self {
        let one = |n| {
            let (tx, rx) = channel::<Box<dyn FnOnce() + Send>>();
            let run = move || rx.iter().for_each(|f| f());
            std::thread::Builder::new().name(format!("store-{n}")).spawn(run).ok().map(|_| tx)
        };
        Helpers((0..HELPERS).map_while(one).collect())
    }

    /// `step` for each file that got this far, in their order. What a thread
    /// did not answer for is an error.
    fn each<A: Send + 'static, B: Send + 'static>(&self, files: Vec<Result<A>>, step: impl Fn(A) -> Result<B> + Copy + Send + 'static) -> Vec<Result<B>> {
        let n = files.len();
        let part = n.div_ceil(self.0.len() + 1).max(1);
        let mut files = files.into_iter();
        let mine: Vec<_> = files.by_ref().take(part).collect();
        let mut told = vec![];
        for h in &self.0 {
            let theirs: Vec<_> = files.by_ref().take(part).collect();
            if theirs.is_empty() {
                break;
            }
            let (done, r) = channel();
            told.push((theirs.len(), r));
            let run = move || drop(done.send(theirs.into_iter().map(|f| f.and_then(step)).collect::<Vec<_>>()));
            let _ = h.send(Box::new(run));
        }
        let mut out: Vec<Result<B>> = mine.into_iter().map(|f| f.and_then(step)).collect();
        for (n, r) in told {
            out.extend(r.recv().unwrap_or_else(|_| (0..n).map(|_| Err(Error::other("a thread that writes the store has ended"))).collect()));
        }
        out
    }
}

/// A file under a name that `object_store` and `fsck` know as unfinished.
fn create(to: &Path) -> Result<(File, PathBuf)> {
    for n in 1u32.. {
        let mut at = to.as_os_str().to_owned();
        at.push(format!("#{n}"));
        let at = PathBuf::from(at);
        match OpenOptions::new().write(true).create_new(true).open(&at) {
            Ok(f) => return Ok((f, at)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(ErrorKind::AlreadyExists.into())
}

/// Ask the kernel to begin writing a file out, so that the flushes that
/// follow find it under way. It promises nothing and may fail.
#[cfg(target_os = "linux")]
fn start_writing(f: &File) {
    use std::os::fd::AsRawFd;
    unsafe { libc::sync_file_range(f.as_raw_fd(), 0, 0, libc::SYNC_FILE_RANGE_WRITE) };
}
#[cfg(not(target_os = "linux"))]
fn start_writing(_: &File) {}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "a test fails by it")]
mod tests {
    use super::*;

    #[test]
    fn a_group_is_written_and_a_failure_is_its_own() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("a")).unwrap();
        std::fs::create_dir_all(d.path().join("b/taken")).unwrap();
        std::fs::write(d.path().join("a/1#1"), "left by a power cut").unwrap();
        let f = |p: &str, b: &'static [u8]| (d.path().join(p), Bytes::from_static(b));
        let job = |files: Vec<Whole>, last| Job { files, last, done: oneshot::channel().0 };
        let group = [
            job(vec![f("a/1", b"one")], None),
            job(vec![f("a/1", b"one")], Some(f("b/last", b"after one"))),
            job(vec![f("none/2", b"two")], None),
            job(vec![f("b/3", b"three")], None),
            job(vec![f("b/taken", b"a folder has this name"), f("b/4", b"four")], Some(f("b/not", b"its first file failed"))),
        ];
        let r = write_all(&group, &Helpers::start());
        assert_eq!(r.iter().map(Result::is_ok).collect::<Vec<_>>(), [true, true, false, true, false]);
        assert_eq!(r[2].as_ref().unwrap_err().kind(), ErrorKind::NotFound);
        assert_eq!((std::fs::read(d.path().join("a/1")).unwrap(), std::fs::read(d.path().join("b/3")).unwrap()), (b"one".to_vec(), b"three".to_vec()));
        let mut left: Vec<_> = ["a", "b"].iter().flat_map(|x| std::fs::read_dir(d.path().join(x)).unwrap()).map(|e| e.unwrap().file_name()).collect();
        left.sort();
        assert_eq!(left, ["1", "1#1", "3", "last", "taken"], "nothing unfinished is left, and no last file without the others");
    }
}
