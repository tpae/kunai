//! Writing fetched objects into the local repository in bulk: one pack
//! file, written here and indexed by a single `git index-pack`, which
//! hashes every object again on its own.

use anyhow::{Context, Result, bail};
use flate2::Compression;
use flate2::write::ZlibEncoder;
use kunai_core::git::Oid;
use sha1::{Digest, Sha1};
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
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

/// A pack being written to a temporary file. Objects are written whole
/// (no deltas), each compressed with zlib.
pub struct PackWriter {
    path: PathBuf,
    out: Option<BufWriter<File>>,
    count: u32,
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
    let mut z = ZlibEncoder::new(header(kind, body.len() as u64), Compression::fast());
    z.write_all(body)?;
    Ok(z.finish()?)
}

impl PackWriter {
    pub fn create(path: &Path) -> Result<Self> {
        let f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
            .with_context(|| format!("creating {}", path.display()))?;
        let mut out = BufWriter::with_capacity(1 << 20, f);
        // The object count is written when the pack is finished.
        out.write_all(b"PACK\0\0\0\x02\0\0\0\0")?;
        Ok(PackWriter { path: path.into(), out: Some(out), count: 0 })
    }

    pub fn count(&self) -> u32 {
        self.count
    }

    /// One object whose bytes are all in memory.
    pub fn add(&mut self, kind: Kind, body: &[u8]) -> Result<()> {
        self.add_packed(&packed(kind, body)?)
    }

    /// One object made by [`packed`].
    pub fn add_packed(&mut self, object: &[u8]) -> Result<()> {
        self.out.as_mut().expect("pack is open").write_all(object)?;
        self.count += 1;
        Ok(())
    }

    /// One object written in pieces; `size` must be its exact length.
    pub fn object(&mut self, kind: Kind, size: u64) -> Result<ObjectWriter<'_>> {
        let out = self.out.as_mut().expect("pack is open");
        out.write_all(&header(kind, size))?;
        self.count += 1;
        Ok(ObjectWriter { z: Some(ZlibEncoder::new(out, Compression::fast())), want: size, got: 0 })
    }

    /// Patch in the object count, append the SHA-1 trailer, close the file.
    pub fn finish(mut self) -> Result<PathBuf> {
        let mut f = self.out.take().unwrap().into_inner().map_err(|e| e.into_error())?;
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
        Ok(self.path.clone())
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
/// kept by a `.keep` file until git has updated its refs. Returns the
/// path of the `.keep` file, for the `lock` answer of the fetch command.
pub fn index(pack: &Path) -> Result<Option<PathBuf>> {
    let f = File::open(pack)?;
    let out = Command::new("git")
        .args(["index-pack", "--stdin", "--keep=git-remote-kunai fetch"])
        .stdin(Stdio::from(f))
        .stderr(Stdio::inherit())
        .output()
        .context("running git index-pack")?;
    let _ = std::fs::remove_file(pack);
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
