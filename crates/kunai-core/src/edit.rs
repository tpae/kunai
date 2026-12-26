//! One file of a folder pin replaced, as a commit on a branch: what the
//! page's editor publishes (SPEC.md, "Editing a file").

use crate::cids::Cid;
use crate::git::Fields;
use crate::keys::{NodeKey, Seed};
use crate::names::Names;
use crate::records::VersionRecord;
use crate::rekey::{self, CaughtUp};
use crate::tree::{self, Block, Child, Kind, Resealing};
use crate::verify::PinState;
use crate::{Error, Result};
use std::collections::HashMap;

/// The new content of one file, and what the commit says.
#[derive(Clone, Debug)]
pub struct Edit {
    /// In its plain form.
    pub path: String,
    pub data: Vec<u8>,
    /// Who made it, as git shows it.
    pub author: String,
    /// Empty for `Update <path>`.
    pub message: String,
}

/// A name as git takes it: no brackets, no line ends, nothing at its ends
/// that git would cut off.
fn ident(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_control() || matches!(c, '<' | '>') { ' ' } else { c }).collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = s.trim_matches(|c: char| ".,:;\"'\\ ".contains(c));
    if s.is_empty() { "kunai".into() } else { s.into() }
}

impl Edit {
    fn fields(&self, pin: &str, now: u64) -> Fields {
        let who = format!("{} <{pin}@kunai> {now} +0000", ident(&self.author)).into_bytes();
        let text = self.message.replace("\r\n", "\n").replace(['\r', '\0'], " ");
        let message = if text.trim().is_empty() { format!("Update {}\n", self.path) } else { format!("{}\n", text.trim()) };
        Fields { author: who.clone(), committer: who, headers: vec![], message: message.into_bytes() }
    }
}

/// Holds back what is written until it is known which of it stays.
struct Over<'a> {
    io: &'a mut dyn Resealing,
    fresh: HashMap<Cid, Vec<u8>>,
    order: Vec<Cid>,
}

impl Resealing for Over<'_> {
    fn block(&mut self, c: &Cid) -> Result<Vec<u8>> {
        match self.fresh.get(c) {
            Some(b) => Ok(b.clone()),
            None => self.io.block(c),
        }
    }
    fn put(&mut self, (c, b): Block) -> Result<()> {
        if self.fresh.insert(c, b).is_none() {
            self.order.push(c);
        }
        Ok(())
    }
    fn leaf(&mut self, old: &Child, key: &NodeKey, cid: &Cid) -> Result<Cid> {
        self.io.leaf(old, key, cid)
    }
}

/// The tree of a branch with the edit in it, under the keys the pin has now.
/// Every block of another file is kept, unless its path was re-keyed and the
/// branch has not moved since.
pub fn apply(seed: &Seed, index: u64, names: &Names, root: &Child, e: &Edit, io: &mut dyn Resealing) -> Result<Child> {
    let mut over = Over { io, fresh: HashMap::new(), order: vec![] };
    let up = rekey::raise(seed, index, names, root, &mut over)?;
    let segs = tree::segments(&e.path)?;
    let mut gone = vec![];
    let new = replace(&mut over, &up, &segs, e, &mut gone)?;
    let Over { io, mut fresh, order } = over;
    for c in order {
        if gone.contains(&c) {
            continue;
        }
        if let Some(b) = fresh.remove(&c) {
            io.put((c, b))?;
        }
    }
    Ok(new)
}

fn replace(io: &mut dyn Resealing, dir: &Child, segs: &[&str], e: &Edit, gone: &mut Vec<Cid>) -> Result<Child> {
    let missing = || Error::Invalid(format!("no such file: {}", e.path));
    let (name, rest) = segs.split_first().ok_or_else(missing)?;
    if dir.entry.kind != Kind::Dir {
        return Err(missing());
    }
    let mut kids = {
        let mut src = |c: &Cid| io.block(c);
        let node = tree::load_node(&mut src, &dir.cid, &dir.key)?;
        tree::list_dir(&mut src, &node)?
    };
    let c = kids.iter_mut().find(|c| c.entry.name == *name).ok_or_else(missing)?;
    *c = if !rest.is_empty() {
        replace(io, c, rest, e, gone)?
    } else if matches!(c.entry.kind, Kind::File | Kind::Chunked) {
        let (mut f, blocks) = tree::build_file(name, &e.data, c.entry.exec, &c.key)?;
        if f.entry.git == c.entry.git {
            return Err(Error::Invalid("the file is the same as before".into()));
        }
        f.entry.mode = c.entry.mode.clone();
        blocks.into_iter().try_for_each(|b| io.put(b))?;
        f
    } else {
        return Err(Error::Invalid(format!("{} is not a file that can be edited", e.path)));
    };
    let (d, blocks) = tree::build_dir(&dir.entry.name, kids, &dir.key)?;
    gone.push(dir.cid);
    blocks.into_iter().try_for_each(|b| io.put(b))?;
    Ok(d)
}

/// The version that puts the edit on the branch `name`, whose tip `rec` is.
/// `root` is what [`apply`] made of its tree. All of it is one new version,
/// whose only parent is that tip.
#[allow(clippy::too_many_arguments)]
pub fn prepare(seed: &Seed, index: u64, prev: &PinState, names: Names, name: &str, rec: &VersionRecord, root: Child, e: &Edit, now: u64) -> Result<CaughtUp> {
    if !name.starts_with(crate::names::BRANCHES) {
        return Err(Error::Invalid("only a branch can be edited".into()));
    }
    let found = std::str::from_utf8(&e.data).map(crate::scan::scan).unwrap_or_default();
    let findings = crate::build::findings(&e.path, &found);
    rekey::advance(seed, index, prev, names, name, rec, root, e.fields(&prev.pin.to_string(), now), findings, now)
}
