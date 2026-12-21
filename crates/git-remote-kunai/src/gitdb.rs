//! The local repository's objects, through one long-running
//! `git cat-file --batch-command` process (git 2.36 or later): whether objects exist, and their bytes.
//! Never one git process per object.

use anyhow::{Context, Result, bail};
use kunai_core::git::{Oid, hex};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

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
        let size: usize = parts[2].parse()?;
        let mut body = vec![0u8; size + 1];
        self.output.read_exact(&mut body)?;
        body.pop();
        self.known.insert(*oid, true);
        Ok(Some((parts[1].to_string(), body)))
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

    /// The type and size of an object, or `None` if the repository lacks it.
    pub fn info(&mut self, oid: &Oid) -> Result<Option<(String, u64)>> {
        writeln!(self.input, "info {}", hex(oid))?;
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
