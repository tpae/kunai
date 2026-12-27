//! One file of a folder pin with a new text, or taken out, as one commit on
//! a branch (SPEC.md, "Editing a file in the browser"). What does the fetching is the
//! caller's; nothing beside the folders on the way to the file is read.

use crate::git::{self, Fields};
use crate::records::Finding;
use crate::tree::{self, Block, Change, Child, Fetch, Floors, Kind, PathKeys};
use crate::{Error, MAX_TEXT, Result};

/// A new text for the file at `path`, or with none that it goes.
#[derive(Clone, Debug)]
pub struct Edit {
    path: String,
    text: Option<Vec<u8>>,
}

impl Edit {
    pub fn new(path: &str, text: Option<&str>) -> Result<Edit> {
        let path = tree::segments(path)?.join("/");
        if path.is_empty() {
            return Err(Error::Invalid("this pin is a single text: it gets a new version whole".into()));
        }
        let Some(text) = text else { return Ok(Edit { path, text: None }) };
        if text.len() > MAX_TEXT {
            return Err(Error::TooLarge(format!("text is over {MAX_TEXT} bytes")));
        }
        Ok(Edit { path, text: Some(text.as_bytes().to_vec()) })
    }

    /// What the secret scan finds in the new text.
    pub fn findings(&self) -> Vec<Finding> {
        let text = self.text.as_deref().and_then(|t| std::str::from_utf8(t).ok()).unwrap_or("");
        crate::build::findings(&self.path, &crate::scan::scan(text))
    }

    /// `root` with the new text in place of the old one, or without the file
    /// and any folder that leaves empty, and the blocks that are new. The file has to be there, and to get
    /// a new text be one; its mode stays, and so does the key of its path. `root` is at the epochs the pin has now
    /// ([`crate::rekey::raise`]).
    pub fn apply(&self, src: &mut Fetch, root: &Child, floors: Floors) -> Result<(Child, Vec<Block>)> {
        let old = tree::resolve(src, &root.cid, &root.key, &self.path)?.child;
        let Some(text) = &self.text else {
            if old.is_none_or(|c| c.entry.kind == Kind::Dir) {
                return Err(Error::Invalid("only a file can be deleted".into()));
            }
            return tree::apply_with(src, root, &floors, vec![Change::Delete(self.path.clone())]);
        };
        let old = old.filter(|c| c.entry.kind == Kind::File).ok_or_else(|| Error::Invalid("only a text file can be edited".into()))?;
        if old.entry.oid() == git::blob_id(text) {
            return Err(Error::Invalid("nothing has changed".into()));
        }
        let key = PathKeys::new(root).starting_at(floors.clone()).key(src, &self.path)?;
        let (mut new, mut blocks) = tree::build_file(&old.entry.name, text, old.entry.exec, &key)?;
        new.entry.mode = old.entry.mode;
        let (root, more) = tree::apply_with(src, root, &floors, vec![Change::Put(self.path.clone(), new)])?;
        blocks.extend(more);
        Ok((root, blocks))
    }

    /// The commit's fields. `author` is what people see; `message` is empty
    /// for `Update <path>` or `Delete <path>`. In a history that did not come from git kunai
    /// stays the committer, by which it is known not to have (D342).
    pub fn fields(&self, pin_id: &str, author: &str, message: &str, from_git: bool, now: u64) -> Fields {
        // As git cleans an ident: no brackets and no lines in it.
        let name: String = author.chars().filter(|c| !c.is_control() && !"<>".contains(*c)).collect();
        let name = name.trim_matches(|c: char| c.is_whitespace() || ".,:;\"\\'".contains(c));
        let name = if name.is_empty() { "kunai" } else { name };
        let author = format!("{name} <{pin_id}@kunai> {now} +0000").into_bytes();
        let committer = if from_git { author.clone() } else { git::synthesize(pin_id, now, None).committer };
        let message = message.trim();
        let message =
            if message.is_empty() { format!("{} {}\n", if self.text.is_some() { "Update" } else { "Delete" }, self.path) } else { format!("{message}\n") };
        Fields { author, committer, headers: vec![], message: message.into_bytes() }
    }
}

/// Who made the commit of a version with this metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Maker {
    Git,
    /// `kunai publish`, `kunai update` or the web app.
    Kunai,
    /// kunai of its own accord, after a re-key.
    Automatic,
}

pub fn maker(meta: &crate::records::Meta) -> Maker {
    match &meta.git.committer {
        Some(c) if c.starts_with(b"kunai (automatic) <") => Maker::Automatic,
        Some(c) if !(c.starts_with(b"kunai <") && c.windows(7).any(|w| w == b"@kunai>")) => Maker::Git,
        _ => Maker::Kunai,
    }
}
