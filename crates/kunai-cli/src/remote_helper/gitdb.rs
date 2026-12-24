//! The local repository's objects, through one long-running
//! `git cat-file --batch-command` process (git 2.36 or later): whether objects exist, and their bytes.
//! Never one git process per object.

use crate::pieces::{self, Content};
use anyhow::{Context, Result, bail};
use kunai_core::git::{Oid, hex};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::os::unix::fs::FileExt;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Arc;

/// Write one commit object into the repository, and check git gives it
/// the same ID.
pub fn write_commit(oid: &Oid, body: &[u8]) -> Result<()> {
    let mut child = Command::new("git")
        .args(["hash-object", "-t", "commit", "-w", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .context("running git hash-object")?;
    child.stdin.take().unwrap().write_all(body)?;
    let out = child.wait_with_output()?;
    if !out.status.success() || String::from_utf8_lossy(&out.stdout).trim() != hex(oid) {
        bail!("git hash-object did not store commit {}", hex(oid));
    }
    Ok(())
}

/// Large blobs of a push, one after the other in an unnamed file: they are
/// read twice, and git hands them out only from the start.
#[derive(Default)]
pub struct Spool {
    file: Option<Arc<File>>,
    end: u64,
}

impl Spool {
    /// Room for `size` more bytes, and where it starts.
    fn place(&mut self, size: u64) -> Result<(Arc<File>, u64)> {
        let file = match &self.file {
            Some(f) => f.clone(),
            None => self.file.insert(Arc::new(pieces::unnamed(&super::pack::git_dir().join("objects"))?)).clone(),
        };
        let at = self.end;
        self.end += size;
        Ok((file, at))
    }
}

struct OffsetWriter<'a> {
    f: &'a File,
    at: u64,
}

impl Write for OffsetWriter<'_> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let n = self.f.write_at(b, self.at)?;
        self.at += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A blob's bytes, in memory or in a [`Spool`].
pub enum Blob {
    Here(Vec<u8>),
    Kept(Content, u64),
}

pub struct GitDb {
    child: Child,
    input: BufWriter<ChildStdin>,
    output: BufReader<ChildStdout>,
    known: HashMap<Oid, bool>,
}

impl GitDb {
    pub fn open() -> Result<Self> {
        let mut child = Command::new("git")
            .args(["cat-file", "--batch-command"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .context("running git cat-file")?;
        let input = BufWriter::new(child.stdin.take().unwrap());
        let output = BufReader::new(child.stdout.take().unwrap());
        Ok(GitDb { child, input, output, known: HashMap::new() })
    }

    /// The type and bytes of an object, or `None` if the repository lacks it.
    pub fn read(&mut self, oid: &Oid) -> Result<Option<(String, Vec<u8>)>> {
        let Some((kind, size)) = self.ask(oid)? else { return Ok(None) };
        let body = self.body(size)?;
        Ok(Some((kind, body)))
    }

    /// The bytes of a blob: kept if there are few, else written to `spool`.
    pub fn read_blob(&mut self, oid: &Oid, name: &str, spool: &mut Spool) -> Result<Option<Blob>> {
        let Some((kind, size)) = self.ask(oid)? else { return Ok(None) };
        if kind != "blob" {
            bail!("{name} is not a blob");
        }
        if size <= pieces::SMALL {
            return Ok(Some(Blob::Here(self.body(size)?)));
        }
        let (file, at) = spool.place(size)?;
        let mut w = BufWriter::with_capacity(1 << 20, OffsetWriter { f: &file, at });
        let copied = std::io::copy(&mut self.output.by_ref().take(size), &mut w)
            .and_then(|n| w.flush().map(|_| n))
            .with_context(|| format!("keeping {name} ({}) in the repository's folder until it is sent", crate::repo::human(size)))?;
        if copied != size {
            bail!("git cat-file ended inside {name}");
        }
        drop(w);
        self.output.read_exact(&mut [0])?;
        Ok(Some(Blob::Kept(Content::Spool(file, at, name.to_string()), size)))
    }

    fn body(&mut self, size: u64) -> Result<Vec<u8>> {
        let mut body = vec![0u8; size as usize + 1];
        self.output.read_exact(&mut body)?;
        body.pop();
        Ok(body)
    }

    /// Ask for an object: its type and size. Its bytes come next.
    fn ask(&mut self, oid: &Oid) -> Result<Option<(String, u64)>> {
        writeln!(self.input, "contents {}", hex(oid))?;
        self.input.flush()?;
        let mut line = String::new();
        self.output.read_line(&mut line)?;
        let parts: Vec<&str> = line.trim_end().split(' ').collect();
        if parts.len() == 2 && parts[1] == "missing" {
            self.known.insert(*oid, false);
            return Ok(None);
        }
        if parts.len() != 3 {
            bail!("git cat-file: unexpected answer {line:?}");
        }
        self.known.insert(*oid, true);
        Ok(Some((parts[1].to_string(), parts[2].parse()?)))
    }

    /// Whether the answer of [`GitDb::has`] is known without asking git.
    pub fn asked(&self, oid: &Oid) -> bool {
        self.known.contains_key(oid)
    }

    /// Whether the repository has an object. Answers are remembered.
    pub fn has(&mut self, oid: &Oid) -> Result<bool> {
        if let Some(&k) = self.known.get(oid) {
            return Ok(k);
        }
        // `info` asks for type and size only, without the bytes.
        writeln!(self.input, "info {}", hex(oid))?;
        self.input.flush()?;
        let mut line = String::new();
        self.output.read_line(&mut line)?;
        let have = !line.trim_end().ends_with(" missing");
        self.known.insert(*oid, have);
        Ok(have)
    }

    /// Look up many objects in one go: requests are written a few hundred
    /// at a time (few enough to fit a pipe, so neither side waits for the
    /// other), not one round trip each. Returns the sizes of those present.
    pub fn look_up(&mut self, oids: &[Oid]) -> Result<HashMap<Oid, u64>> {
        let mut sizes = HashMap::new();
        for chunk in oids.chunks(500) {
            for o in chunk {
                writeln!(self.input, "info {}", hex(o))?;
            }
            self.input.flush()?;
            for o in chunk {
                let mut line = String::new();
                self.output.read_line(&mut line)?;
                let parts: Vec<&str> = line.trim_end().split(' ').collect();
                match parts[..] {
                    [_, "missing"] => {
                        self.known.insert(*o, false);
                    }
                    [_, _, size] => {
                        sizes.insert(*o, size.parse()?);
                        self.known.insert(*o, true);
                    }
                    _ => bail!("git cat-file: unexpected answer {line:?}"),
                }
            }
        }
        Ok(sizes)
    }

    /// Mark objects as present (written into the pack being made).
    pub fn note(&mut self, oid: Oid) {
        self.known.insert(oid, true);
    }
}

impl Drop for GitDb {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
