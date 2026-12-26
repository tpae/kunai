//! The local repository's objects, through one long-running
//! `git cat-file --batch-command` process (git 2.36 or later): whether objects exist, and their bytes.
//! Never one git process per object.

use crate::pieces::{self, Content};
use anyhow::{Context, Result, bail};
use kunai_core::git::{Oid, hex, parse_oid};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::os::unix::fs::FileExt;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Arc;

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
    /// Trees that are not in the repository.
    lent: HashMap<Oid, Vec<u8>>,
    /// Objects read ahead, with their type (see [`GitDb::keep`]).
    kept: HashMap<Oid, (String, Vec<u8>)>,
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
        Ok(GitDb { child, input, output, known: HashMap::new(), lent: HashMap::new(), kept: HashMap::new() })
    }

    /// The type and bytes of an object, or `None` if the repository lacks it.
    pub fn read(&mut self, oid: &Oid) -> Result<Option<(String, Vec<u8>)>> {
        if let Some(b) = self.lent.get(oid) {
            return Ok(Some(("tree".into(), b.clone())));
        }
        if let Some(k) = self.kept.get(oid) {
            return Ok(Some(k.clone()));
        }
        let Some((kind, size)) = self.ask(oid)? else { return Ok(None) };
        let body = self.body(size)?;
        Ok(Some((kind, body)))
    }

    /// Read many objects without waiting for git once for each. Requests are
    /// written a few hundred at a time: they fit a pipe, so git can wait for
    /// us to read while we never wait for it to. What is missing is left out.
    pub fn read_many(&mut self, oids: &[Oid]) -> Result<HashMap<Oid, (String, Vec<u8>)>> {
        let mut out = HashMap::with_capacity(oids.len());
        for chunk in oids.chunks(500) {
            for o in chunk {
                writeln!(self.input, "contents {}", hex(o))?;
            }
            self.input.flush()?;
            for o in chunk {
                if let Some((kind, size)) = self.answer(o)? {
                    out.insert(*o, (kind, self.body(size)?));
                }
            }
        }
        Ok(out)
    }

    /// Have these commits and trees at hand until the next call.
    pub fn keep(&mut self, objects: HashMap<Oid, (String, Vec<u8>)>) {
        self.kept = objects;
    }

    /// Let [`GitDb::read`] find a tree the repository does not have.
    pub fn lend(&mut self, oid: Oid, tree: Vec<u8>) {
        self.lent.insert(oid, tree);
    }

    /// The type of an object, or `None` if the repository lacks it.
    pub fn kind(&mut self, oid: &Oid) -> Result<Option<String>> {
        writeln!(self.input, "info {}", hex(oid))?;
        self.input.flush()?;
        let mut line = String::new();
        self.output.read_line(&mut line)?;
        let parts: Vec<&str> = line.trim_end().split(' ').collect();
        self.known.insert(*oid, parts.len() == 3);
        match parts[..] {
            [_, "missing"] => Ok(None),
            [_, kind, _] => Ok(Some(kind.to_string())),
            _ => bail!("git cat-file: unexpected answer {line:?}"),
        }
    }

    /// The object that a ref or an ID names here.
    pub fn resolve(&mut self, name: &str) -> Result<Option<Oid>> {
        if name.contains('\n') {
            return Ok(None);
        }
        writeln!(self.input, "info {name}")?;
        self.input.flush()?;
        let mut line = String::new();
        self.output.read_line(&mut line)?;
        // "<name> missing" has no ID in front, whatever the name is.
        let mut parts = line.trim_end().split(' ');
        let (id, kind, size) = (parts.next().and_then(parse_oid), parts.next(), parts.next());
        Ok(id.filter(|_| kind.is_some() && size.is_some_and(|s| s.parse::<u64>().is_ok())))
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
        self.answer(oid)
    }

    fn answer(&mut self, oid: &Oid) -> Result<Option<(String, u64)>> {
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
