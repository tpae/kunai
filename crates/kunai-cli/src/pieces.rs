//! Blocks that are made when they are sent. A file is read twice: once for
//! the CIDs of its pieces and its git ID, and again, piece by piece, for the
//! blocks the instance lacks. Sealing the same bytes at the same path gives
//! the same block, so nothing sealed has to be kept in between, and a file
//! that changed in between is found out by its hash.

use crate::blocks::Get;
use crate::repo::human;
use anyhow::{Context, Result, anyhow, bail};
use bytes::Bytes;
use kunai_core::SEAL_OVERHEAD;
use kunai_core::car;
use kunai_core::cids::Cid;
use kunai_core::cut::{BEFORE, Cuts, Knife, LEAST, Mark};
use kunai_core::git::{BlobHasher, Oid};
use kunai_core::keys::NodeKey;
use kunai_core::scan::{self, Finding};
use kunai_core::tree::{self, CHUNK, Child, Cut, Kind};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::File;
use std::io::{IsTerminal, Read};
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How much of a file waits for each step of the first pass, in pieces.
const WAITING: usize = 4;

/// A file up to this size is read once and kept.
pub const SMALL: u64 = 256 << 10;

// ------------------------------------------------------------ where bytes are

/// A file's bytes, outside of memory.
pub enum Content {
    /// Opened for every read, so that a folder of many files needs no more
    /// open files than are being read.
    Disk(PathBuf),
    /// A part of an unnamed temporary file: where it starts, and what to
    /// call it.
    Spool(Arc<File>, u64, String),
}

impl Content {
    fn read_at(&self, buf: &mut [u8], at: u64) -> std::io::Result<()> {
        match self {
            Content::Disk(p) => File::open(p)?.read_exact_at(buf, at),
            Content::Spool(f, start, _) => f.read_exact_at(buf, start + at),
        }
    }

    fn name(&self) -> String {
        match self {
            Content::Disk(p) => p.display().to_string(),
            Content::Spool(_, _, n) => n.clone(),
        }
    }

    /// From its first byte. A file on disk is read to its end, which may
    /// not be where it was.
    pub fn reader(&self, size: u64) -> std::io::Result<Box<dyn Read + '_>> {
        Ok(match self {
            Content::Disk(p) => Box::new(File::open(p)?),
            Content::Spool(f, start, _) => Box::new(Cursor { f, at: *start }.take(size)),
        })
    }
}

struct Cursor<'a> {
    f: &'a File,
    at: u64,
}

impl Read for Cursor<'_> {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        let n = self.f.read_at(b, self.at)?;
        self.at += n as u64;
        Ok(n)
    }
}

/// A temporary file in `dir` that has no name: nothing is left behind
/// however the program ends.
pub fn unnamed(dir: &Path) -> Result<File> {
    let path = dir.join(format!("tmp-kunai-{}-{}.blocks", std::process::id(), kunai_core::util::b64url(&kunai_core::keys::random_bytes::<9>())));
    let file = File::options().read(true).write(true).create_new(true).mode(0o600).open(&path).with_context(|| format!("creating {}", path.display()))?;
    std::fs::remove_file(&path)?;
    Ok(file)
}

// -------------------------------------------------------------------- pieces

enum From {
    File {
        content: Content,
        key: NodeKey,
    },
    /// A block that is stored already, to be sealed under another key.
    Again {
        get: Get,
        kind: Kind,
        old: NodeKey,
        new: NodeKey,
        cid: Cid,
    },
}

/// One block of a file, sealed when it is asked for.
#[derive(Clone)]
pub struct Piece {
    from: Arc<From>,
    /// Where it is in the file, and how long there.
    at: u64,
    len: u32,
    /// The size of the sealed block.
    pub size: u32,
}

pub type Pieces = HashMap<Cid, Piece>;

impl Piece {
    pub fn again(get: Get, kind: Kind, old: NodeKey, new: NodeKey, cid: Cid, size: usize) -> Self {
        Piece { from: Arc::new(From::Again { get, kind, old, new, cid }), at: 0, len: 0, size: size as u32 }
    }

    /// Where it starts in what it is read from.
    pub fn at(&self) -> u64 {
        let start = match &*self.from {
            From::File { content: Content::Spool(_, start, _), .. } => *start,
            _ => 0,
        };
        start + self.at
    }

    /// The block, which has to be `cid`.
    pub fn seal(&self, cid: &Cid) -> Result<Vec<u8>> {
        let (got, block) = match &*self.from {
            From::File { content, key } => {
                // Kept by the thread that sends, for its next piece.
                thread_local!(static READ: RefCell<Vec<u8>> = const { RefCell::new(vec![]) });
                let mut buf = READ.take();
                buf.resize(self.len as usize, 0);
                // What was not worth compressing the first time is not tried again.
                let key = &key.clone().squeezing(key.squeezes() && self.size < self.len + SEAL_OVERHEAD as u32);
                content.read_at(&mut buf, self.at).map_err(|e| anyhow!("reading {} again: {e}", content.name()))?;
                let b = tree::seal_piece(key, &buf);
                READ.set(buf);
                if b.0 != *cid {
                    bail!("{} changed while it was being uploaded; run the same command again", content.name());
                }
                b
            }
            From::Again { get, kind, old, new, cid } => tree::reseal_leaf(*kind, old, new, cid, &get.one(cid)?)?,
        };
        if got != *cid {
            bail!("block {cid} came out as {got}");
        }
        Ok(block)
    }
}

/// How far the first pass over a large file has come, on stderr, when it is
/// a terminal.
fn say_read(name: &str, done: u64, size: u64) {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    if !std::io::stderr().is_terminal() {
        return;
    }
    let mut last = LAST.lock().unwrap();
    if done == size || last.is_none_or(|t| t.elapsed() > Duration::from_millis(500)) {
        *last = Some(Instant::now());
        eprint!("\rreading {name}: {} of {}   {}", human(done), human(size), if done == size { "\n" } else { "" });
    }
}

/// First pass: the pieces of a file, its git ID and its entry. `blocks` gets
/// the chunk lists.
pub fn file(name: &str, content: Content, size: u64, exec: bool, key: &NodeKey, blocks: &mut HashMap<Cid, Vec<u8>>) -> Result<(Child, Pieces)> {
    let what = content.name();
    let mut hasher = BlobHasher::new(size);
    // Its CID, its length and that of its block.
    let mut made: Vec<(Cid, u64, u32)> = Vec::with_capacity(size.div_ceil(LEAST as u64).max(1) as usize);
    let seal = |p: &[u8]| {
        let (cid, b) = tree::seal_piece(key, p);
        (cid, p.len() as u64, b.len() as u32)
    };
    if size <= CHUNK as u64 {
        each_chunk(&content, size, |p| {
            hasher.update(p);
            made.push(seal(p));
            Ok(())
        })
    } else {
        // Reading, the git ID, cutting and sealing side by side (D336). The
        // queues hold a few MiB each, whatever the file has.
        let (to_hash, hashed) = sync_channel::<Chunk>(WAITING);
        let (to_cut, uncut) = sync_channel::<Chunk>(WAITING);
        let (to_marked, marked) = sync_channel(WAITING);
        let (to_seal, unsealed) = sync_channel::<(usize, Vec<u8>)>(WAITING);
        let unsealed = Arc::new(Mutex::new(unsealed));
        let sealed = Mutex::new(vec![]);
        let read = std::thread::scope(|s| {
            s.spawn(|| {
                for p in hashed {
                    hasher.update(&p);
                }
            });
            s.spawn(|| mark(key, uncut, to_marked));
            s.spawn(|| cut(size, marked, to_seal));
            for _ in 0..std::thread::available_parallelism().map_or(1, |n| n.get()) {
                let (unsealed, sealed, seal) = (unsealed.clone(), &sealed, &seal);
                s.spawn(move || {
                    loop {
                        let next = unsealed.lock().unwrap().recv();
                        let Ok((n, p)) = next else { return };
                        let b = seal(&p);
                        sealed.lock().unwrap().push((n, b));
                    }
                });
            }
            // Who sends is stopped when nobody is left to receive: then a
            // thread has panicked, which the scope passes on.
            drop(unsealed);
            each_chunk(&content, size, move |p| {
                let p = Arc::new(p.to_vec());
                let gone = |_| anyhow!("stopped");
                to_hash.send(p.clone()).map_err(gone)?;
                to_cut.send(p).map_err(gone)
            })
        });
        let mut sealed = sealed.into_inner().unwrap();
        sealed.sort_unstable_by_key(|p| p.0);
        made.extend(sealed.into_iter().map(|p| p.1));
        read
    }
    .with_context(|| format!("reading {what}"))?;
    let mut lists = vec![];
    let child = tree::file_of_pieces(name, &made.iter().map(|m| (m.0, m.1)).collect::<Vec<_>>(), Cut::Keyed, exec, hasher.finish()?, key, &mut lists)?;
    blocks.extend(lists);
    let from = Arc::new(From::File { content, key: key.clone() });
    let mut at = 0;
    let pieces = made
        .into_iter()
        .map(|(c, len, sealed)| {
            let p = Piece { from: from.clone(), at, len: len as u32, size: sealed };
            at += len;
            (c, p)
        })
        .collect();
    Ok((child, pieces))
}

type Chunk = Arc<Vec<u8>>;

/// Where each part of the file says it may be cut.
fn mark(key: &NodeKey, from: Receiver<Chunk>, to: SyncSender<(Chunk, Vec<Mark>)>) {
    let (knife, mut before, mut at) = (Knife::new(key), vec![], 0);
    for p in from {
        let marks = knife.marks(&before, &p, at);
        before = p[p.len().saturating_sub(BEFORE)..].to_vec();
        at += p.len() as u64;
        if to.send((p, marks)).is_err() {
            return;
        }
    }
}

/// Cut a file of `size` bytes into numbered pieces.
fn cut(size: u64, from: Receiver<(Chunk, Vec<Mark>)>, to: SyncSender<(usize, Vec<u8>)>) {
    let mut cuts = Cuts::new(size);
    // What was read of the piece that is not ended yet, and where it is.
    let (mut left, mut start, mut n) = (Vec::with_capacity(2 * CHUNK), 0u64, 0);
    for (p, marks) in from {
        cuts.add(marks);
        left.extend_from_slice(&p);
        let (seen, mut done) = (start + left.len() as u64, 0);
        while let Some(end) = cuts.next(seen) {
            let to_end = left.len() - (seen - end) as usize;
            if to.send((n, left[done..to_end].to_vec())).is_err() {
                return;
            }
            (start, done, n) = (end, to_end, n + 1);
        }
        left.drain(..done);
    }
}

/// The git blob ID of a file.
pub fn blob_id(content: &Content, size: u64) -> Result<Oid> {
    let mut h = BlobHasher::new(size);
    each_chunk(content, size, |p| {
        h.update(p);
        Ok(())
    })
    .with_context(|| format!("reading {}", content.name()))?;
    Ok(h.finish()?)
}

/// The file, [`CHUNK`] bytes at a time. An empty file has one, empty.
fn each_chunk(content: &Content, size: u64, mut f: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let mut r = content.reader(size)?;
    let mut buf = vec![0u8; size.min(CHUNK as u64) as usize];
    let mut done = 0u64;
    loop {
        let n = (size - done).min(buf.len() as u64) as usize;
        r.read_exact(&mut buf[..n])
            .map_err(|e| if e.kind() == std::io::ErrorKind::UnexpectedEof { anyhow!("it got shorter while it was being read") } else { e.into() })?;
        f(&buf[..n])?;
        done += n as u64;
        if size > 64 << 20 {
            say_read(&content.name(), done, size);
        }
        if done == size {
            break;
        }
    }
    if r.read(&mut [0])? != 0 {
        bail!("it got longer while it was being read");
    }
    Ok(())
}

// ------------------------------------------------------------- what is to send

/// Blocks to upload, in memory or not.
pub trait Stock: Sync {
    fn size(&self, cid: &Cid) -> Option<usize>;
    /// The block, if it is here or can be made.
    fn block(&self, cid: &Cid) -> Result<Cow<'_, [u8]>>;
    /// How to make the block, if it is not in memory.
    fn piece(&self, _: &Cid) -> Option<Piece> {
        None
    }
}

fn not_here(c: &Cid) -> anyhow::Error {
    anyhow!("block {c} is neither on the instance nor built here")
}

impl Stock for HashMap<Cid, Vec<u8>> {
    fn size(&self, cid: &Cid) -> Option<usize> {
        self.get(cid).map(Vec::len)
    }
    fn block(&self, cid: &Cid) -> Result<Cow<'_, [u8]>> {
        self.get(cid).map(|b| Cow::Borrowed(&b[..])).ok_or_else(|| not_here(cid))
    }
}

/// Blocks in memory and pieces that are not.
#[derive(Clone, Copy)]
pub struct Both<'a>(pub &'a HashMap<Cid, Vec<u8>>, pub &'a Pieces);

impl Stock for Both<'_> {
    fn size(&self, cid: &Cid) -> Option<usize> {
        self.0.size(cid).or_else(|| Some(self.1.get(cid)?.size as usize))
    }
    fn block(&self, cid: &Cid) -> Result<Cow<'_, [u8]>> {
        if let Some(b) = self.0.get(cid) {
            return Ok(Cow::Borrowed(b));
        }
        Ok(Cow::Owned(self.1.get(cid).ok_or_else(|| not_here(cid))?.seal(cid)?))
    }
    fn piece(&self, cid: &Cid) -> Option<Piece> {
        if self.0.contains_key(cid) { None } else { self.1.get(cid).cloned() }
    }
}

// ---------------------------------------------------------------- a CAR stream

#[derive(Clone)]
enum Part {
    Here(Bytes),
    Made(Cid, Piece),
}

/// A CAR stream whose blocks are made as they are sent. It can be read
/// again from the start, for another attempt.
#[derive(Clone)]
pub struct Stream {
    parts: Arc<Vec<Part>>,
    pub len: u64,
    /// Why reading ended early.
    pub failed: Arc<Mutex<Option<anyhow::Error>>>,
}

impl Stream {
    pub fn new(cids: &[Cid], from: &dyn Stock) -> Result<Self> {
        let head = car::header(cids);
        let mut len = head.len() as u64;
        let mut parts = vec![Part::Here(head.into())];
        for c in cids {
            // Everything before the bytes of a block has the same length
            // whatever the bytes are.
            let size = from.size(c).ok_or_else(|| not_here(c))?;
            len += (car::framing(c, size) + size) as u64;
            parts.push(match from.piece(c) {
                Some(p) => Part::Made(*c, p),
                None => {
                    let mut b = Vec::with_capacity(size + 48);
                    car::put_block(&mut b, c, &from.block(c)?);
                    Part::Here(b.into())
                }
            });
        }
        Ok(Stream { parts: Arc::new(parts), len, failed: Default::default() })
    }

    /// Read it from the start; `moved` hears of the bytes as they go.
    pub fn read(&self, moved: Arc<dyn Fn(u64) + Send + Sync>) -> impl Read + Send + 'static {
        Reading { s: self.clone(), next: 0, now: Bytes::new(), then: Bytes::new(), moved }
    }
}

struct Reading {
    s: Stream,
    next: usize,
    now: Bytes,
    /// The block whose frame is `now`.
    then: Bytes,
    moved: Arc<dyn Fn(u64) + Send + Sync>,
}

impl Read for Reading {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.now.is_empty() {
            if !self.then.is_empty() {
                self.now = std::mem::take(&mut self.then);
                break;
            }
            let Some(p) = self.s.parts.get(self.next) else { return Ok(0) };
            self.now = match p {
                Part::Here(b) => b.clone(),
                Part::Made(c, p) => {
                    let b = p.seal(c).map_err(|e| {
                        let said = std::io::Error::other(format!("{e:#}"));
                        self.s.failed.lock().unwrap().get_or_insert(e);
                        said
                    })?;
                    let frame = car::frame(c, b.len());
                    self.then = b.into();
                    frame.into()
                }
            };
            self.next += 1;
        }
        let n = out.len().min(self.now.len());
        out[..n].copy_from_slice(&self.now.split_to(n));
        (self.moved)(n as u64);
        Ok(n)
    }
}

// ------------------------------------------------------------- secrets in text

/// Text scanned at a time, and the most that is held for one line.
const SCAN: usize = 4 << 20;
const LONG: usize = 16 << 20;

/// `scan::scan` of a file of any size: nothing if it is not all text.
pub fn scan(r: impl Read) -> std::io::Result<Vec<Finding>> {
    scan_by(r, SCAN, LONG)
}

fn scan_by(mut r: impl Read, step: usize, long: usize) -> std::io::Result<Vec<Finding>> {
    let mut found: Vec<Finding> = vec![];
    let mut buf: Vec<u8> = vec![];
    let mut lines = 0;
    loop {
        let had = buf.len();
        let n = r.by_ref().take(step as u64).read_to_end(&mut buf)?;
        if buf[had..].contains(&0) {
            return Ok(vec![]);
        }
        let text = match std::str::from_utf8(&buf) {
            Ok(t) => t,
            // A character cut in two by the end of what was read.
            Err(e) if e.error_len().is_none() && n > 0 => std::str::from_utf8(&buf[..e.valid_up_to()]).unwrap_or_default(),
            Err(_) => return Ok(vec![]),
        };
        // A finding may depend on the four lines after it, so the last
        // five are looked at again with what follows.
        let cut = if n == 0 {
            text.len()
        } else {
            match text.rmatch_indices('\n').nth(5) {
                Some((i, _)) => i + 1,
                None if text.len() < long => continue,
                None => text.len(),
            }
        };
        let whole = text[..cut].bytes().filter(|b| *b == b'\n').count();
        found.extend(scan::scan(text).into_iter().filter(|f| n == 0 || cut == text.len() || f.line <= whole).map(|f| Finding { line: f.line + lines, ..f }));
        if n == 0 {
            return Ok(found);
        }
        lines += whole;
        buf.drain(..cut);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives what it has in pieces of its own choice.
    struct Slow<'a>(&'a [u8], usize);
    impl Read for Slow<'_> {
        fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
            let n = b.len().min(self.1).min(self.0.len());
            b[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
            Ok(n)
        }
    }

    const STEP: usize = 64 << 10;

    #[test]
    fn a_scan_in_parts_finds_the_same() {
        let secret = format!("key = {}{}\n", "AKIA", "Q3EGRZ7N5T4BHJ2M");
        let pem = format!("-----BEGIN {} KEY-----\n\nMIIEowIBAAKCAQEA0123456789abcdefghijklmnopqrstuvwxyzABCD\n", "PRIVATE");
        let mut text = String::new();
        for i in 0..20_000 {
            text += &format!("line {i} of a long file, with é and 漢字 in it\n");
            if i % 4_000 == 3_999 {
                text += &secret;
            }
            if i % 3_333 == 0 {
                text += &pem;
            }
        }
        assert!(text.len() > 10 * STEP);
        let want = scan::scan(&text);
        assert!(want.len() > 10);
        for (read, step) in [(997, STEP), (usize::MAX, STEP), (65_536, 5_003), (usize::MAX, SCAN)] {
            assert_eq!(scan_by(Slow(text.as_bytes(), read), step, 4 * STEP).unwrap(), want);
        }
        assert_eq!(scan(secret.as_bytes()).unwrap().len(), 1);
        // No text: one byte at the very end is enough.
        for end in [&b"\0"[..], b"\xff", b"\xe6\xbc"] {
            assert!(scan_by([text.as_bytes(), end].concat().as_slice(), STEP, 4 * STEP).unwrap().is_empty());
        }
        assert!(scan(&b""[..]).unwrap().is_empty());
        // One line, longer than anything that is held.
        let long = format!("{}{secret}", "x ".repeat(9 * STEP));
        assert_eq!(scan_by(long.as_bytes(), STEP, 4 * STEP).unwrap().len(), 1);
    }

    #[test]
    fn a_stream_is_the_car_it_stands_for() {
        let dir = std::env::temp_dir();
        let key = kunai_core::keys::Seed::generate().root_key(0, 0);
        for size in [0, 1, CHUNK, CHUNK + 1, 18 * CHUNK + 77] {
            let data: Vec<u8> = (0..size).map(|i| (i as u32).wrapping_mul(2654435761).to_le_bytes()[3]).collect();
            let f = unnamed(&dir).unwrap();
            f.write_all_at(&data, 0).unwrap();
            let (want, all) = tree::build_file("f", &data, true, &key).unwrap();
            let mut lists = HashMap::new();
            let (child, pieces) = file("f", Content::Spool(Arc::new(f), 0, "f".into()), size as u64, true, &key, &mut lists).unwrap();
            assert_eq!(child, want);
            let all: HashMap<Cid, Vec<u8>> = all.into_iter().collect();
            let mut cids: Vec<Cid> = all.keys().copied().collect();
            cids.sort();
            let both = Both(&lists, &pieces);
            assert!(cids.iter().all(|c| both.size(c) == all.size(c) && both.block(c).unwrap() == all.block(c).unwrap()));
            let s = Stream::new(&cids, &both).unwrap();
            let mut got = vec![];
            s.read(Arc::new(|_| {})).read_to_end(&mut got).unwrap();
            assert!(got.len() as u64 == s.len && got == crate::car::encode(&cids, &all).unwrap(), "{size}");
        }
    }
}
