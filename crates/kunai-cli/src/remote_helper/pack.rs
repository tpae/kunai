//! Writing fetched objects into the local repository in bulk: one pack
//! file, written here and indexed by a single `git index-pack`, which
//! hashes every object again on its own.

use anyhow::{Context, Result, bail};
use flate2::write::ZlibEncoder;
use flate2::{Compress, Compression, FlushCompress, Status};
use kunai_core::git::Oid;
use sha1::{Digest, Sha1};
use std::cell::RefCell;
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Commit = 1,
    Tree = 2,
    Blob = 3,
    Tag = 4,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Commit => "commit",
            Kind::Tree => "tree",
            Kind::Blob => "blob",
            Kind::Tag => "tag",
        }
    }
}

/// A pack being written to a file without a name. Objects are written whole
/// (no deltas), each compressed with zlib.
pub struct PackWriter {
    out: BufWriter<File>,
    count: u32,
    /// About how large it is.
    bytes: u64,
}

fn header(kind: Kind, size: u64) -> Vec<u8> {
    let mut out = vec![];
    let mut b = ((kind as u8) << 4) | (size & 0x0f) as u8;
    let mut rest = size >> 4;
    while rest > 0 {
        out.push(b | 0x80);
        b = (rest & 0x7f) as u8;
        rest >>= 7;
    }
    out.push(b);
    out
}

/// One object as a pack holds it: its header and its compressed bytes.
pub fn packed(kind: Kind, body: &[u8]) -> Result<Vec<u8>> {
    // A thread keeps its state: making one costs more than a small object.
    thread_local!(static STATE: RefCell<Compress> = RefCell::new(Compress::new(Compression::fast(), true)));
    STATE.with_borrow_mut(|z| {
        z.reset();
        let mut out = header(kind, body.len() as u64);
        out.reserve(body.len() / 2 + 64);
        loop {
            let from = z.total_in() as usize;
            if z.compress_vec(&body[from..], &mut out, FlushCompress::Finish)? == Status::StreamEnd {
                return Ok(out);
            }
            out.reserve(body.len() / 4 + 64);
        }
    })
}

impl PackWriter {
    pub fn create() -> Result<Self> {
        let mut out = BufWriter::with_capacity(1 << 20, crate::pieces::unnamed(&git_dir().join("objects"))?);
        // The object count is written when the pack is finished.
        out.write_all(b"PACK\0\0\0\x02\0\0\0\0")?;
        Ok(PackWriter { out, count: 0, bytes: 0 })
    }

    pub fn count(&self) -> u32 {
        self.count
    }

    /// The objects another pack holds, too.
    fn append(&mut self, other: PackWriter) -> Result<()> {
        self.count += other.count;
        let mut f = other.out.into_inner().map_err(|e| e.into_error())?;
        f.seek(SeekFrom::Start(12))?;
        std::io::copy(&mut f, &mut self.out)?;
        Ok(())
    }

    /// One object whose bytes are all in memory.
    pub fn add(&mut self, kind: Kind, body: &[u8]) -> Result<()> {
        self.add_packed(&packed(kind, body)?)
    }

    /// One object made by [`packed`].
    pub fn add_packed(&mut self, object: &[u8]) -> Result<()> {
        self.out.write_all(object)?;
        self.count += 1;
        self.bytes += object.len() as u64;
        Ok(())
    }

    /// One object written in pieces; `size` must be its exact length.
    pub fn object(&mut self, kind: Kind, size: u64) -> Result<ObjectWriter<'_>> {
        self.out.write_all(&header(kind, size))?;
        self.count += 1;
        self.bytes += size;
        Ok(ObjectWriter { z: Some(ZlibEncoder::new(&mut self.out, Compression::fast())), want: size, got: 0 })
    }

    /// Patch in the object count, append the SHA-1 trailer. Returns
    /// the file at its start.
    fn finish(self) -> Result<File> {
        let mut f = self.out.into_inner().map_err(|e| e.into_error())?;
        f.seek(SeekFrom::Start(8))?;
        f.write_all(&self.count.to_be_bytes())?;
        f.seek(SeekFrom::Start(0))?;
        let mut h = Sha1::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        let sum: [u8; 20] = h.finalize().into();
        f.seek(SeekFrom::End(0))?;
        f.write_all(&sum)?;
        // Not synced: this is a temporary file, and git index-pack writes and
        // syncs its own copy.
        f.seek(SeekFrom::Start(0))?;
        Ok(f)
    }
}

/// Files after which git gets those it has not read yet.
const PART: u64 = 24 << 20;

/// The files of one fetch. git reads all objects again and hashes each,
/// on one core, so of a large fetch it gets the files in parts while the rest
/// still comes (D332). Trees, commits and tags are one pack, the last to
/// go in: whoever finds one of them takes it for complete. A file that
/// nothing names yet does no harm, whatever happens to this process.
#[derive(Default)]
pub struct FilePacks {
    now: Option<PackWriter>,
    /// Handed to git: how many packs, objects and bytes.
    parts: usize,
    count: u32,
    bytes: u64,
    running: Vec<std::thread::JoinHandle<Result<()>>>,
}

impl FilePacks {
    pub fn count(&self) -> u32 {
        self.count + self.now.as_ref().map_or(0, |f| f.count)
    }

    /// The pack for the next file.
    pub fn open(&mut self) -> Result<&mut PackWriter> {
        // Each part is larger than half of what went before, so that a large
        // clone is a few packs and not hundreds.
        if self.now.as_ref().is_some_and(|f| f.bytes >= PART.max(self.bytes / 2)) {
            self.hand_over()?;
        }
        if self.now.is_none() {
            self.now = Some(PackWriter::create()?);
        }
        Ok(self.now.as_mut().expect("just made"))
    }

    fn hand_over(&mut self) -> Result<()> {
        let Some(f) = self.now.take() else { return Ok(()) };
        self.parts += 1;
        self.count += f.count;
        self.bytes += f.bytes;
        self.running.push(std::thread::spawn(move || index(f.finish()?, false).map(|_| ())));
        // Two at a time beside us, so that git does not fall behind.
        while self.running.len() > 2 {
            self.wait()?;
        }
        Ok(())
    }

    fn wait(&mut self) -> Result<()> {
        self.running.remove(0).join().unwrap_or_else(|p| std::panic::resume_unwind(p))
    }

    /// Everything into the repository, `main` last. Returns the `.keep` file
    /// of the pack that holds the commits, if there is one.
    pub fn finish(mut self, mut main: PackWriter) -> Result<Option<PathBuf>> {
        if self.parts > 0 {
            self.hand_over()?;
        } else if let Some(f) = self.now.take() {
            main.append(f)?;
        }
        if main.count == 0 {
            while !self.running.is_empty() {
                self.wait()?;
            }
            return Ok(None);
        }
        let main = main.finish()?;
        while !self.running.is_empty() {
            self.wait()?;
        }
        index(main, true)
    }
}

impl Drop for FilePacks {
    fn drop(&mut self) {
        while !self.running.is_empty() {
            let _ = self.wait();
        }
    }
}

pub struct ObjectWriter<'a> {
    z: Option<ZlibEncoder<&'a mut BufWriter<File>>>,
    want: u64,
    got: u64,
}

impl ObjectWriter<'_> {
    pub fn write(&mut self, bytes: &[u8]) -> Result<()> {
        self.got += bytes.len() as u64;
        if self.got > self.want {
            bail!("object is longer than its header says");
        }
        self.z.as_mut().unwrap().write_all(bytes)?;
        Ok(())
    }
    pub fn finish(mut self) -> Result<()> {
        if self.got != self.want {
            bail!("object is {} bytes, its header says {}", self.got, self.want);
        }
        self.z.take().unwrap().finish()?;
        Ok(())
    }
}

/// Move a finished pack into the repository with one `git index-pack`,
/// with `keep` held by a `.keep` file until git has updated its refs. Returns the
/// path of the `.keep` file, for the `lock` answer of the fetch command.
fn index(pack: File, keep: bool) -> Result<Option<PathBuf>> {
    let out = Command::new("git")
        .args(["index-pack", "--stdin"])
        .args(keep.then_some("--keep=git-remote-kunai fetch"))
        .stdin(Stdio::from(pack))
        .stderr(Stdio::inherit())
        .output()
        .context("running git index-pack")?;
    if !out.status.success() {
        bail!("git index-pack refused the objects fetched from kunai");
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let hash = text.trim().strip_prefix("keep\t").map(str::to_string);
    Ok(hash.map(|h| git_dir().join("objects/pack").join(format!("pack-{h}.keep"))))
}

/// The repository git is running the helper for.
pub fn git_dir() -> PathBuf {
    std::env::var_os("GIT_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(".git"))
}

/// Whether the repository has no object yet, as when `git clone` calls.
pub fn nothing_here() -> bool {
    let named = |e: std::fs::DirEntry| e.file_name().into_string().unwrap_or_default();
    let list = |d: &str| std::fs::read_dir(git_dir().join(d)).map(|l| l.flatten().map(named).collect::<Vec<_>>()).unwrap_or_default();
    // Loose objects are in folders of two digits.
    !list("objects").iter().any(|n| n.len() == 2)
        && !list("objects/pack").iter().any(|n| n.ends_with(".idx"))
        && !git_dir().join("objects/info/alternates").exists()
}

/// The commits whose parents this repository does not have.
pub fn shallow() -> Vec<Oid> {
    std::fs::read_to_string(git_dir().join("shallow")).unwrap_or_default().lines().filter_map(kunai_core::git::parse_oid).collect()
}

/// Change `$GIT_DIR/shallow`: `add` have parents that are not here (past the
/// depth asked for, or removed versions), `drop` have theirs now.
pub fn set_shallow(add: &[Oid], drop: &[Oid]) -> Result<()> {
    let before = shallow();
    let mut now: std::collections::BTreeSet<Oid> = before.iter().copied().collect();
    drop.iter().for_each(|c| {
        now.remove(c);
    });
    now.extend(add);
    if now.len() == before.len() && before.iter().all(|c| now.contains(c)) {
        return Ok(());
    }
    let p = git_dir().join("shallow");
    if now.is_empty() {
        return Ok(std::fs::remove_file(&p)?);
    }
    let tmp = p.with_extension("kunai-tmp");
    std::fs::write(&tmp, now.iter().map(|c| kunai_core::git::hex(c) + "\n").collect::<String>())?;
    std::fs::rename(&tmp, &p)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::header;
    #[test]
    fn object_headers() {
        assert_eq!(header(super::Kind::Blob, 5), vec![0x35]);
        assert_eq!(header(super::Kind::Blob, 16), vec![0xb0, 0x01]);
        assert_eq!(header(super::Kind::Commit, 300), vec![0x9c, 0x12]);
    }
}
