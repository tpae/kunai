//! A commit's tree as git prints it, and what differs from the version before.

use super::*;

/// One entry of a git tree object.
pub struct TreeEntry {
    pub mode: String,
    pub name: Vec<u8>,
    pub oid: Oid,
}

pub(super) fn read_tree(db: &mut GitDb, oid: &Oid) -> Result<Vec<TreeEntry>> {
    let (kind, body) = db.read(oid)?.ok_or_else(|| anyhow!("tree {} is missing", short(oid)))?;
    if kind != "tree" {
        bail!("{} is a {kind}, not a tree", short(oid));
    }
    parse_tree(&body).with_context(|| format!("tree {}", short(oid)))
}

/// The entries of a git tree object. The repository it is from may be a
/// stranger's.
pub fn parse_tree(body: &[u8]) -> Result<Vec<TreeEntry>> {
    let bad = || anyhow!("it is malformed");
    let mut out = vec![];
    let mut rest = body;
    while !rest.is_empty() {
        let sp = rest.iter().position(|&b| b == b' ').ok_or_else(bad)?;
        let nul = rest.iter().position(|&b| b == 0).ok_or_else(bad)?;
        if nul < sp || rest.len() < nul + 21 {
            return Err(bad());
        }
        let mode = String::from_utf8_lossy(&rest[..sp]).into_owned();
        let name = rest[sp + 1..nul].to_vec();
        let mut id = [0u8; 20];
        id.copy_from_slice(&rest[nul + 1..nul + 21]);
        out.push(TreeEntry { mode, name, oid: id });
        rest = &rest[nul + 21..];
    }
    Ok(out)
}

/// What `diff` finds, and what it needs to seal it.
pub(super) struct Found<'a, 'b> {
    pub(super) src: &'a mut Fetch<'b>,
    /// Keys of the paths, from the version built on.
    pub(super) keys: &'a mut PathKeys,
    pub(super) changes: &'a mut Vec<Change>,
    pub(super) blocks: &'a mut HashMap<Cid, Vec<u8>>,
    /// Blocks of large files, which wait in `spool`.
    pub(super) pieces: &'a mut Pieces,
    pub(super) least: Least,
    pub(super) spool: &'a mut Spool,
    pub(super) secrets: &'a mut Secrets,
    pub(super) ready: &'a Ready,
}

/// The changes that turn git tree `old` into `new`, with the blocks of
/// every changed file. Directories with equal tree IDs are skipped unread.
pub(super) fn diff(db: &mut GitDb, old: Option<Oid>, new: Oid, prefix: &str, out: &mut Found) -> Result<()> {
    if old == Some(new) {
        return Ok(());
    }
    let old_entries: HashMap<Vec<u8>, (String, Oid)> = match old {
        Some(o) => read_tree(db, &o)?.into_iter().map(|e| (e.name, (e.mode, e.oid))).collect(),
        None => HashMap::new(),
    };
    let new_entries = read_tree(db, &new)?;
    let new_names: HashSet<&[u8]> = new_entries.iter().map(|e| e.name.as_slice()).collect();
    for name in old_entries.keys() {
        if !new_names.contains(name.as_slice()) {
            // Old names were stored by kunai, so they are UTF-8.
            out.changes.push(Change::Delete(format!("{prefix}{}", String::from_utf8_lossy(name))));
        }
    }
    for e in &new_entries {
        let n = String::from_utf8(e.name.clone())
            .map_err(|_| anyhow!("the name {:?} in {prefix:?} is not UTF-8 (kunai rule: file names are UTF-8 in NFC)", String::from_utf8_lossy(&e.name)))?;
        let path = format!("{prefix}{n}");
        let before = old_entries.get(&e.name);
        if before.is_some_and(|(m, o)| *m == e.mode && *o == e.oid) {
            continue;
        }
        match git::plain_mode(&e.mode) {
            "40000" => {
                let old_dir = match before {
                    Some((m, o)) if git::plain_mode(m) == "40000" => Some(*o),
                    Some(_) => {
                        out.changes.push(Change::Delete(path.clone()));
                        None
                    }
                    None => None,
                };
                diff(db, old_dir, e.oid, &format!("{path}/"), out)?;
                // One that is new has the plain mode unless told.
                if before.map_or(e.mode != "40000", |(m, _)| *m != e.mode) {
                    out.changes.push(Change::Mode(path, e.mode.clone()));
                }
            }
            "100644" | "100755" | "120000" => {
                let key = out.keys.key(out.src, &path).map_err(|err| anyhow!("{path}: {err}"))?;
                // Not a mode change of text that is published already.
                let known = before.is_some_and(|(m, o)| m.starts_with("100") && *o == e.oid);
                let made = (path.clone(), e.oid, e.mode.clone());
                if let Some(s) = out.ready.get(&made).filter(|s| s.child.key == key && s.child.key.squeezes() == key.squeezes()) {
                    out.least.add(&s.blocks, &Pieces::new());
                    out.blocks.extend(s.blocks.iter().cloned());
                    if !known {
                        out.secrets.scanned(&s.found);
                    }
                    let mut c = s.child.clone();
                    c.entry.set_mode(&e.mode);
                    out.changes.push(Change::Put(path, c));
                    continue;
                }
                let blob = db.read_blob(&e.oid, &path, out.spool)?.ok_or_else(|| anyhow!("blob {} of {path} is missing", short(&e.oid)))?;
                let mut c = match blob {
                    Blob::Here(data) => {
                        let (c, b) =
                            if e.mode == "120000" { tree::build_symlink(&n, &data, &key) } else { tree::build_file(&n, &data, e.mode == "100755", &key) }
                                .map_err(|err| anyhow!("{path}: {err}"))?;
                        out.least.add(&b, &Pieces::new());
                        out.blocks.extend(b);
                        if e.mode.starts_with("100") && !known {
                            out.secrets.file(&path, data);
                        }
                        c
                    }
                    Blob::Kept(..) if e.mode == "120000" => bail!("{path}: a symbolic link this long cannot be stored"),
                    Blob::Kept(data, size) => {
                        if !known {
                            out.secrets.large(&path, &data, size)?;
                        }
                        let (c, p) = pieces::file(&n, data, size, e.mode == "100755", &key, out.blocks)?;
                        out.least.add(&[], &p);
                        out.pieces.extend(p);
                        c
                    }
                };
                c.entry.set_mode(&e.mode);
                out.changes.push(Change::Put(path, c));
            }
            // A submodule: the commit's ID, and nothing of the other repository.
            "160000" => {
                let key = out.keys.key(out.src, &path).map_err(|err| anyhow!("{path}: {err}"))?;
                let (c, b) = tree::build_gitlink(&n, e.oid, &key).map_err(|err| anyhow!("{path}: {err}"))?;
                out.blocks.extend(b);
                out.changes.push(Change::Put(path, c));
            }
            m => bail!(
                "{path} has mode {m}, which kunai cannot store (kunai rule: modes 100644, 100755, 120000, 160000 and 40000, and 100664 and 040000 of old tools)"
            ),
        }
    }
    Ok(())
}

/// Files, bytes and the largest file of git trees, for the plan check.
/// A subtree or blob several commits share is read or looked up once.
#[derive(Default)]
pub(super) struct TreeStats {
    pub(super) done: HashMap<Oid, Summary>,
    pub(super) sizes: HashMap<Oid, u64>,
}

impl TreeStats {
    pub(super) fn of(&mut self, db: &mut GitDb, root: &Oid) -> Result<Summary> {
        // The trees not seen before, parents first, then the sizes of
        // their blobs in one go.
        let mut trees: Vec<(Oid, Vec<TreeEntry>)> = vec![];
        let mut queued = HashSet::from([*root]);
        let mut stack = vec![*root];
        let mut blobs = vec![];
        while let Some(oid) = stack.pop() {
            if self.done.contains_key(&oid) {
                continue;
            }
            let entries = read_tree(db, &oid)?;
            for e in &entries {
                match git::plain_mode(&e.mode) {
                    "40000" => {
                        if queued.insert(e.oid) {
                            stack.push(e.oid);
                        }
                    }
                    "160000" => {}
                    _ => {
                        if !self.sizes.contains_key(&e.oid) && queued.insert(e.oid) {
                            blobs.push(e.oid);
                        }
                    }
                }
            }
            trees.push((oid, entries));
        }
        self.sizes.extend(db.look_up(&blobs)?);
        let trees: HashMap<Oid, Vec<TreeEntry>> = trees.into_iter().collect();
        self.sum(&trees, root)
    }

    pub(super) fn sum(&mut self, trees: &HashMap<Oid, Vec<TreeEntry>>, oid: &Oid) -> Result<Summary> {
        if let Some(s) = self.done.get(oid) {
            return Ok(*s);
        }
        let mut s = Summary::default();
        for e in trees.get(oid).ok_or_else(|| anyhow!("tree {} was not read", short(oid)))? {
            match git::plain_mode(&e.mode) {
                "40000" => {
                    let sub = self.sum(trees, &e.oid)?;
                    s.files += sub.files;
                    s.bytes += sub.bytes;
                    s.largest = s.largest.max(sub.largest);
                }
                "160000" => {}
                m => {
                    let size = *self.sizes.get(&e.oid).ok_or_else(|| anyhow!("blob {} is missing", short(&e.oid)))?;
                    s.files += 1;
                    s.bytes += size;
                    if m != "120000" {
                        s.largest = s.largest.max(size);
                    }
                }
            }
        }
        self.done.insert(*oid, s);
        Ok(s)
    }
}
