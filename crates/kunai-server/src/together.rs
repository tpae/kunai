//! Small files of a store on local disk, written many at a time (D320).
//!
//! A file is flushed before it gets its name, and its folder after, as
//! `object_store` does it. One at a time, each of these flushes is a commit
//! of the file system's own journal, and that is what limited how much a
//! server could take in. Here one thread takes all files that wait: it writes
//! them, flushes every one (the first flush carries most of the others with
//! it), names them, and flushes each folder once. Nobody is answered before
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

struct Job {
    /// The file's name when it is whole.
    to: PathBuf,
    bytes: Bytes,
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

    /// Write a file under its name, on the disk when this returns. The folder
    /// must exist: `NotFound` says that it does not.
    pub async fn write(&self, to: PathBuf, bytes: Bytes) -> Result<()> {
        let (done, told) = oneshot::channel();
        let gone = || Error::other("the thread that writes the store has ended");
        self.0.send(Job { to, bytes, done }).map_err(|_| gone())?;
        told.await.map_err(|_| gone())?
    }
}

fn work(jobs: &Receiver<Job>) {
    while let Ok(first) = jobs.recv() {
        let mut group = vec![first];
        while group.len() < GROUP
            && let Ok(j) = jobs.try_recv()
        {
            group.push(j);
        }
        let results = write_all(&group);
        for (j, r) in group.into_iter().zip(results) {
            let _ = j.done.send(r); // the request may have ended
        }
    }
}

fn write_all(group: &[Job]) -> Vec<Result<()>> {
    let mut files: Vec<Result<(File, PathBuf)>> = group.iter().map(|j| begin(&j.to, &j.bytes)).collect();
    if group.len() > 1 {
        files.iter().flatten().for_each(|(f, _)| start_writing(f));
    }
    for (j, f) in group.iter().zip(&mut files) {
        let named = match f {
            Ok((file, at)) => file.sync_all().and_then(|()| std::fs::rename(&*at, &j.to)).inspect_err(|_| drop(std::fs::remove_file(&*at))),
            Err(_) => continue,
        };
        if let Err(e) = named {
            *f = Err(e);
        }
    }
    let mut folders: Vec<(&Path, Result<()>)> = vec![];
    files
        .into_iter()
        .zip(group)
        .map(|(f, j)| {
            f?;
            let d = j.to.parent().unwrap_or(Path::new("/"));
            if !folders.iter().any(|x| x.0 == d) {
                folders.push((d, File::open(d).and_then(|f| f.sync_all())));
            }
            match folders.iter().find(|x| x.0 == d) {
                Some((_, Err(e))) => Err(Error::new(e.kind(), e.to_string())),
                _ => Ok(()),
            }
        })
        .collect()
}

/// The file under a name that `object_store` and `fsck` know as unfinished.
fn begin(to: &Path, bytes: &[u8]) -> Result<(File, PathBuf)> {
    for n in 1u32.. {
        let mut at = to.as_os_str().to_owned();
        at.push(format!("#{n}"));
        let at = PathBuf::from(at);
        match OpenOptions::new().write(true).create_new(true).open(&at) {
            Ok(mut f) => return f.write_all(bytes).inspect_err(|_| drop(std::fs::remove_file(&at))).map(|()| (f, at)),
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
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_group_is_written_and_a_failure_is_its_own() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("a")).unwrap();
        std::fs::create_dir_all(d.path().join("b/taken")).unwrap();
        std::fs::write(d.path().join("a/1#1"), "left by a power cut").unwrap();
        let job = |p: &str, b: &'static [u8]| Job { to: d.path().join(p), bytes: Bytes::from_static(b), done: oneshot::channel().0 };
        let r = write_all(&[job("a/1", b"one"), job("a/1", b"one"), job("none/2", b"two"), job("b/3", b"three"), job("b/taken", b"a folder has this name")]);
        assert_eq!(r.iter().map(Result::is_ok).collect::<Vec<_>>(), [true, true, false, true, false]);
        assert_eq!(r[2].as_ref().unwrap_err().kind(), ErrorKind::NotFound);
        assert_eq!((std::fs::read(d.path().join("a/1")).unwrap(), std::fs::read(d.path().join("b/3")).unwrap()), (b"one".to_vec(), b"three".to_vec()));
        let mut left: Vec<_> = ["a", "b"].iter().flat_map(|x| std::fs::read_dir(d.path().join(x)).unwrap()).map(|e| e.unwrap().file_name()).collect();
        left.sort();
        assert_eq!(left, ["1", "1#1", "3", "taken"], "nothing unfinished is left");
    }
}
