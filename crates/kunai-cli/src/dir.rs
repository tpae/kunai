//! Repositories on disk: read a working directory into files (without what
//! the browser's folder chooser leaves out), build an update that reuses every
//! unchanged subtree of the current version without reading it, write a
//! verified version back to disk, and per-path history and diff.

use crate::blocks::{self, Ahead, Whole};
use crate::car::Job;
use crate::open::Reader;
use crate::pieces::{self, Content, Pieces};
use crate::repo::{FileNode, Summary, TreeDraft};
use crate::{Instance, now};
use anyhow::{Context, Result, anyhow, bail};
use kunai_core::access::Access;
use kunai_core::cids::Cid;
use kunai_core::fetch::{self, Source};
use kunai_core::git::{self, Oid};
use kunai_core::keys::NodeKey;
use kunai_core::pick::{self, Picker};
use kunai_core::pinid::PinId;
use kunai_core::records::VersionRecord;
use kunai_core::tree::{self, Child, Kind, Node};
use kunai_core::verify;
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------- reading a directory

/// Which files of a folder to take. `.git` is never one of them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Keep {
    /// What the browser's folder chooser ticks (`kunai_core::pick`).
    Source,
    /// That, and what `.gitignore` files name.
    Ignored,
    /// All of them.
    All,
}

/// Files of a working directory, by `/`-separated path, but for what `keep`
/// leaves out. Names are normalized to NFC. Empty directories are left out
/// (as git does). Returns the files and notes on what was skipped.
pub fn read_dir(root: &Path, keep: Keep) -> Result<(BTreeMap<String, FileNode>, Vec<String>)> {
    let mut w = Walk { keep, picker: Picker::default(), files: BTreeMap::new(), notes: vec![], left_out: BTreeMap::new() };
    w.dir(root, "")?;
    if !w.left_out.is_empty() {
        let n: usize = w.left_out.values().map(Vec::len).sum();
        let list: Vec<String> = w
            .left_out
            .iter()
            .map(|(why, at)| {
                let more = if at.len() > 5 { format!(" and {} more", at.len() - 5) } else { String::new() };
                format!("{} ({why}){more}", at.iter().take(5).cloned().collect::<Vec<_>>().join(", "))
            })
            .collect();
        w.notes.push(format!("left out {n}: {}. --include-all takes them too", list.join("; ")));
    }
    if w.files.is_empty() {
        bail!("{} has no files to publish{}", root.display(), w.notes.iter().map(|n| format!("; {n}")).collect::<String>());
    }
    Ok((w.files, w.notes))
}

struct Walk {
    keep: Keep,
    picker: Picker,
    files: BTreeMap<String, FileNode>,
    notes: Vec<String>,
    /// Paths by the reason they were left out, in lower case.
    left_out: BTreeMap<String, Vec<String>>,
}

impl Walk {
    fn dir(&mut self, dir: &Path, at: &str) -> Result<()> {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::PermissionsExt;
        let reading = || format!("reading {}", dir.display());
        if self.keep == Keep::Source {
            let f = dir.join(".gitignore");
            if f.symlink_metadata().is_ok_and(|m| m.is_file()) {
                self.picker.add(at, &String::from_utf8_lossy(&std::fs::read(&f).with_context(reading)?));
            }
        }
        let mut entries = std::fs::read_dir(dir).with_context(reading)?.collect::<std::io::Result<Vec<_>>>().with_context(reading)?;
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let (p, ft, name) = (e.path(), e.file_type()?, e.file_name());
            let utf8 = name.to_str().map(tree::nfc);
            if utf8.as_deref().is_some_and(pick::is_git) {
                continue;
            }
            let path = utf8.as_deref().map(|n| if at.is_empty() { n.to_string() } else { format!("{at}/{n}") });
            if let (Some(path), true) = (&path, self.keep != Keep::All)
                && let Some(why) = self.picker.why(path, ft.is_dir())
            {
                self.left_out.entry(why.to_lowercase().replace(".gitignore", "a .gitignore")).or_default().push(path.clone());
                continue;
            }
            let path = path.ok_or_else(|| anyhow!("{}: file names must be UTF-8", p.display()))?;
            tree::check_name(utf8.as_deref().unwrap_or_default()).with_context(|| p.display().to_string())?;
            let node = if ft.is_dir() {
                self.dir(&p, &path)?;
                continue;
            } else if ft.is_symlink() {
                FileNode::Symlink(std::fs::read_link(&p)?.as_os_str().as_bytes().to_vec())
            } else if ft.is_file() {
                let m = e.metadata()?;
                node_of(&p, m.len(), m.permissions().mode() & 0o111 != 0)?
            } else {
                self.notes.push(format!("skipped {path}: not a file, directory or symlink"));
                continue;
            };
            self.files.insert(path, node);
        }
        Ok(())
    }
}

/// A file of `size` bytes, read now if it is small.
fn node_of(path: &Path, size: u64, exec: bool) -> Result<FileNode> {
    if size > pieces::SMALL {
        return Ok(FileNode::Disk { path: path.to_path_buf(), size, exec });
    }
    Ok(FileNode::File { data: std::fs::read(path).with_context(|| format!("reading {}", path.display()))?, exec })
}

/// A file on its own as a folder that holds it, under its name; `None` if it
/// can be a pin of one text: UTF-8 with no NUL byte, and no more than one
/// block holds.
pub fn lone_file(path: &Path) -> Result<Option<BTreeMap<String, FileNode>>> {
    use std::os::unix::fs::PermissionsExt;
    let Ok(m) = std::fs::metadata(path) else { return Ok(None) };
    if !m.is_file() || (m.len() <= kunai_core::MAX_TEXT as u64 && kunai_core::verify::check_text(&std::fs::read(path)?).is_ok()) {
        return Ok(None);
    }
    let name = path.file_name().and_then(|n| n.to_str()).map(tree::nfc).ok_or_else(|| anyhow!("{}: file names must be UTF-8", path.display()))?;
    tree::check_name(&name).with_context(|| path.display().to_string())?;
    Ok(Some([(name, node_of(path, m.len(), m.permissions().mode() & 0o111 != 0)?)].into()))
}

/// Possible secrets in the text files: (path, line, kind). Every file of
/// valid UTF-8 without NUL bytes is scanned, whatever its size.
pub fn scan_files(files: &BTreeMap<String, FileNode>) -> Result<Vec<(String, usize, String)>> {
    let files: Vec<_> = files.iter().collect();
    let found = crate::par::map(&files, |(p, f)| Ok(scan_node(f)?.into_iter().map(|h| (p.to_string(), h.line, h.kind.to_string())).collect()));
    Ok(found.into_iter().collect::<Result<Vec<Vec<_>>>>()?.into_iter().flatten().collect())
}

/// [`scan_file`] of a file, wherever its bytes are.
pub fn scan_node(f: &FileNode) -> Result<Vec<kunai_core::scan::Finding>> {
    match f {
        FileNode::File { data, .. } => Ok(scan_file(data)),
        FileNode::Disk { path, .. } => std::fs::File::open(path).and_then(pieces::scan).with_context(|| format!("reading {}", path.display())),
        FileNode::Symlink(_) => Ok(vec![]),
    }
}

/// Possible secrets in one file of a repository: none if it is not text.
pub fn scan_file(data: &[u8]) -> Vec<kunai_core::scan::Finding> {
    if data.contains(&0) {
        return vec![];
    }
    std::str::from_utf8(data).map(kunai_core::scan::scan).unwrap_or_default()
}

// ---------------------------------------------------------------- building an update

#[derive(Default)]
struct DirNode<'a> {
    /// Files with their git blob IDs.
    files: BTreeMap<String, (&'a FileNode, Oid)>,
    dirs: BTreeMap<String, DirNode<'a>>,
    /// Git tree ID and size, computed locally.
    sum: Option<(Oid, u64)>,
}

fn tree_of(files: &BTreeMap<String, FileNode>) -> Result<DirNode<'_>> {
    let list: Vec<_> = files.iter().collect();
    let ids = crate::par::map(&list, |(_, f)| match f {
        FileNode::File { data, .. } => Ok(git::blob_id(data)),
        FileNode::Symlink(t) => Ok(git::blob_id(t)),
        FileNode::Disk { path, size, .. } => pieces::blob_id(&Content::Disk(path.clone()), *size),
    });
    let mut root = DirNode::default();
    for ((path, node), id) in list.into_iter().zip(ids) {
        let segs = tree::segments(path)?;
        let (last, dirs) = segs.split_last().ok_or_else(|| anyhow!("empty path"))?;
        let mut d = &mut root;
        for s in dirs {
            d = d.dirs.entry(s.to_string()).or_default();
        }
        d.files.insert(last.to_string(), (node, id?));
    }
    Ok(root)
}

fn file_kind(n: &FileNode) -> (Kind, bool, u64) {
    match n {
        FileNode::File { exec, .. } | FileNode::Disk { exec, .. } => (if n.size() > tree::CHUNK as u64 { Kind::Chunked } else { Kind::File }, *exec, n.size()),
        FileNode::Symlink(_) => (Kind::Symlink, false, n.size()),
    }
}

/// Git IDs of every local directory, bottom-up, with no blocks built.
fn summarize(d: &mut DirNode) -> Result<(Oid, u64)> {
    // Only names, kinds, sizes and git IDs count here.
    let dummy = kunai_core::cids::raw_cid(b"");
    let key = NodeKey::new([0; 32], 0, [0; 32]);
    let mut children = vec![];
    for (n, (f, id)) in &d.files {
        let (kind, exec, size) = file_kind(f);
        let git = id.to_vec();
        children.push(Child { entry: tree::Entry { name: n.clone(), kind, size, exec, git, epoch: 0, mode: None }, cid: dummy, key: key.clone() });
    }
    for (n, sub) in d.dirs.iter_mut() {
        let (oid, size) = summarize(sub)?;
        children.push(Child {
            entry: tree::Entry { name: n.clone(), kind: Kind::Dir, size, exec: false, git: oid.to_vec(), epoch: 0, mode: None },
            cid: dummy,
            key: key.clone(),
        });
    }
    children.sort_by(|a, b| a.entry.name.as_bytes().cmp(b.entry.name.as_bytes()));
    let s = tree::dir_summary(&children)?;
    d.sum = Some(s);
    Ok(s)
}

/// Build a version from local files against the current version: a file
/// or directory whose git ID, size (and mode) match the current entry of
/// the same name keeps that entry and its blocks, unread; only directories
/// that differ are opened, one block each (and their parts). So an update
/// reads, builds and uploads in proportion to what changed.
/// Paths that are new start at the epoch `floors` gives.
pub fn build_update(
    src: &mut tree::Fetch,
    old_root: Option<Cid>,
    floors: &tree::Floors,
    files: &BTreeMap<String, FileNode>,
    root_key: &NodeKey,
) -> Result<TreeDraft> {
    let mut local = tree_of(files)?;
    summarize(&mut local)?;
    let old = old_root.map(|cid| tree::load_node(src, &cid, root_key)).transpose()?;
    let mut out = (HashMap::new(), Pieces::new());
    let mut summary = Summary::default();
    files.values().for_each(|f| summary.add(f));
    let root = build_against("", "", &local, old.as_ref(), floors, src, root_key, &mut out)?;
    Ok(TreeDraft { root, blocks: out.0, pieces: out.1, summary, findings: vec![] })
}

#[allow(clippy::too_many_arguments)]
fn build_against(
    path: &str,
    name: &str,
    d: &DirNode,
    old: Option<&Node>,
    floors: &tree::Floors,
    src: &mut tree::Fetch,
    key: &NodeKey,
    out: &mut (HashMap<Cid, Vec<u8>>, Pieces),
) -> Result<Child> {
    let old_children: HashMap<String, Child> = match old {
        Some(n) => tree::list_dir(src, n)?.into_iter().map(|c| (c.entry.name.clone(), c)).collect(),
        None => HashMap::new(),
    };
    // A name keeps the epoch it has.
    let key_of = |n: &str| key.child(n, old_children.get(n).map_or_else(|| floors.at(&tree::join(path, n)), |o| o.entry.epoch));
    let mut children = vec![];
    for (n, (f, id)) in &d.files {
        let (kind, exec, size) = file_kind(f);
        if let Some(o) = old_children.get(n)
            && o.entry.kind == kind
            && o.entry.exec == exec
            && o.entry.size == size
            && o.entry.git == id
        {
            children.push(o.clone());
            continue;
        }
        let (c, b, p) = f.build(n, &key_of(n))?;
        out.0.extend(b);
        out.1.extend(p);
        children.push(c);
    }
    for (n, sub) in &d.dirs {
        let (oid, size) = sub.sum.expect("summarized");
        let o = old_children.get(n).filter(|o| o.entry.kind == Kind::Dir);
        if let Some(o) = o
            && o.entry.git == oid
            && o.entry.size == size
        {
            children.push(o.clone());
            continue;
        }
        let sub_old = match o {
            Some(o) => Some(tree::load_node(src, &o.cid, &o.key)?),
            None => None,
        };
        children.push(build_against(&tree::join(path, n), n, sub, sub_old.as_ref(), floors, src, &key_of(n), out)?);
    }
    let (c, b) = tree::build_dir(name, children, key)?;
    out.0.extend(b);
    Ok(c)
}

// ---------------------------------------------------------------- reading a version

/// One verified version (record and head checked, chain walked to it),
/// ready to read with what opens it.
pub struct RepoVersion {
    pub pin: PinId,
    pub cid: Cid,
    pub record: VersionRecord,
    pub latest_n: u64,
    pub access: Access,
}

impl RepoVersion {
    /// Whether this reads a repository from its root, where the version's
    /// commit can be checked and a whole-version stream is worth having.
    pub fn whole(&self) -> bool {
        self.record.is_tree() && self.access.whole_pin()
    }
}

/// Verify the chain to the version a reader names.
pub fn open_version(src: &dyn Source, r: &Reader) -> Result<RepoVersion> {
    let at = fetch::at(src, &r.pin, r.which, now())?;
    Ok(RepoVersion { pin: r.pin, cid: at.cid, record: at.version, latest_n: at.state.latest_n, access: r.access.clone() })
}

/// Check the version's commit ID against its root tree's git ID (and the
/// previous version's commit, when that record is available).
pub fn check_commit(src: &dyn Source, rv: &RepoVersion, root_oid: &Oid) -> Result<()> {
    let meta = rv.access.meta(&rv.record)?.expect("the whole pin is covered");
    if let Some(parents) = fetch::parent_commits(src, &rv.pin, &rv.record, &rv.access)? {
        verify::check_tree_git(&rv.record, &meta, root_oid, &parents)?;
    }
    Ok(())
}

/// What a verified path names.
pub enum At {
    Dir(Node),
    File(Child),
}

/// Resolve a path from the top of what the reader covers. For a whole
/// repository every directory from the signed root and the version's commit
/// are checked; for a link to one path, that the path is in the signed
/// version, and everything below it.
pub fn resolve(src: &dyn Source, rv: &RepoVersion, path: &str) -> Result<At> {
    let mut fetch = |c: &Cid| src.block(c);
    let f = rv.access.find(&mut fetch, &rv.record, path)?.ok_or_else(|| anyhow!("version {} does not have what this link covers", rv.record.n))?;
    if rv.whole() {
        check_commit(src, rv, &f.top.entry.oid())?;
    }
    Ok(match f.dir {
        Some(d) => At::Dir(d),
        None => At::File(f.child),
    })
}

/// Files, directories and bytes written by [`write_tree`].
#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
pub struct Written {
    pub files: u64,
    pub dirs: u64,
    pub symlinks: u64,
    pub bytes: u64,
}

/// Write the directory a path names to `dest`, which must not exist. Every
/// block is checked from the signed root: hashes, each directory's git tree
/// ID and size, each file's git blob ID. The tree is written next to
/// `dest` and moved into place only once all of it has been verified.
///
/// With `inst`, blocks are fetched ahead, many at once or as one stream of a
/// whole version, and only checked records come through `src`.
pub fn write_tree(src: &dyn Source, inst: Option<&Instance>, rv: &RepoVersion, path: &str, dest: &Path) -> Result<Written> {
    if dest.exists() {
        bail!("{} already exists; choose a new directory", dest.display());
    }
    let At::Dir(node) = resolve(src, rv, path)? else { bail!("{path} is a file; leave out -o to print it, or name its directory") };
    let tmp = PathBuf::from(format!("{}.kunai-partial-{}", dest.display(), std::process::id()));
    if tmp.exists() {
        std::fs::remove_dir_all(&tmp)?;
    }
    std::fs::create_dir_all(&tmp)?;
    let mut w = Written::default();
    let below: Vec<Cid> = node.children.iter().map(|c| c.cid).collect();
    let whole = match inst {
        // A stream of the version would bring more than one directory of it.
        Some(i) if rv.whole() && tree::segments(path)?.is_empty() => {
            let near = tmp.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
            let size = node.children.iter().map(|c| c.entry.size).fold(0, u64::saturating_add);
            Some(Whole::start(&i.blocks, &i.car(), Job { version: rv.cid, body: rv.record.body_cid(), have: None }, &below, size, near, i.getter())?)
        }
        Some(i) => Some(Whole::Ahead(Ahead::below(&below, i.getter()))),
        None => None,
    };
    let mut fetch = |c: &Cid| match &whole {
        Some(w) => w.block(c).map_err(blocks::core),
        None => src.block(c),
    };
    let res = write_node(&mut fetch, &node, &tmp, &mut w);
    if let Err(e) = res {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, dest)?;
    Ok(w)
}

fn write_node(src: &mut tree::Fetch, node: &Node, dir: &Path, w: &mut Written) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;
    for c in tree::list_dir(src, node)? {
        let p = dir.join(&c.entry.name);
        match c.entry.kind {
            Kind::Dir => {
                let sub = tree::load_node(src, &c.cid, &c.key)?;
                let (oid, size) = tree::node_summary(src, &sub)?;
                if oid != c.entry.oid() || size != c.entry.size {
                    bail!("directory {} does not match its entry's git ID or size", p.display());
                }
                std::fs::create_dir(&p)?;
                w.dirs += 1;
                write_node(src, &sub, &p, w)?;
            }
            Kind::File | Kind::Chunked => {
                let mut f = std::fs::File::create_new(&p)?;
                tree::read_file_with(src, &c, &mut |b| f.write_all(b).map_err(|e| kunai_core::Error::Invalid(format!("writing {}: {e}", p.display()))))?;
                if c.entry.exec {
                    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))?;
                }
                w.files += 1;
                w.bytes += c.entry.size;
            }
            Kind::Symlink => {
                let t = tree::read_file(src, &c)?;
                std::os::unix::fs::symlink(std::ffi::OsStr::from_bytes(&t), &p)?;
                w.symlinks += 1;
            }
            Kind::Gitlink | Kind::Part => {}
        }
    }
    Ok(())
}

/// The bytes of one file, verified.
pub fn read_file(src: &dyn Source, c: &Child) -> Result<Vec<u8>> {
    Ok(tree::read_file(&mut |x: &Cid| src.block(x), c)?)
}

/// The bytes of a file of any size, or a range of them, written to `out` as
/// they arrive. Each block is checked before a byte of it is written; the
/// file's git ID only at the end.
pub fn read_file_to(inst: &Instance, c: &Child, range: Option<std::ops::Range<u64>>, out: &mut dyn Write) -> Result<()> {
    let mut lists: HashMap<Cid, Vec<u8>> = HashMap::new();
    let r = range.clone().unwrap_or(0..c.entry.size);
    let leaves = tree::range_leaves(
        &mut |x: &Cid| {
            let b = inst.block(x)?;
            lists.insert(*x, b.clone());
            Ok(b)
        },
        c,
        r.start,
        r.end,
    )?;
    let ahead = Ahead::these(&leaves, inst.getter());
    let mut src = |x: &Cid| match lists.get(x) {
        Some(b) => Ok(b.clone()),
        // An empty file has a block all the same.
        None => ahead.block(x).map_err(blocks::core),
    };
    let mut sink = |b: &[u8]| out.write_all(b).map_err(|e| kunai_core::Error::Invalid(format!("writing: {e}")));
    match range {
        Some(r) => tree::read_range_with(&mut src, c, r.start, r.end, &mut sink)?,
        None => tree::read_file_with(&mut src, c, &mut sink)?,
    }
    out.flush()?;
    Ok(())
}

/// Write `path` through a file next to it, which takes its place only when
/// `write` has succeeded.
pub fn replace_file(path: &Path, write: impl FnOnce(&mut dyn Write) -> Result<()>) -> Result<()> {
    if path.metadata().is_ok_and(|m| !m.is_file()) {
        // A pipe or a device.
        return write(&mut std::fs::OpenOptions::new().write(true).open(path)?);
    }
    let tmp = PathBuf::from(format!("{}.kunai-partial-{}", path.display(), std::process::id()));
    let mut f = std::fs::File::create(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
    let r = write(&mut f).and_then(|_| Ok(std::fs::rename(&tmp, path)?));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// The entries of a directory, verified.
pub fn list(src: &dyn Source, node: &Node) -> Result<Vec<Child>> {
    Ok(tree::list_dir(&mut |x: &Cid| src.block(x), node)?)
}

pub fn kind_name(c: &Child) -> &'static str {
    match c.entry.kind {
        Kind::File | Kind::Chunked if c.entry.exec => "exec",
        Kind::File | Kind::Chunked => "file",
        Kind::Dir => "dir",
        Kind::Symlink => "symlink",
        Kind::Gitlink => "gitlink",
        Kind::Part => "part",
    }
}

// ---------------------------------------------------------------- history of a path

#[derive(Debug, Clone, serde::Serialize)]
pub struct PathEntry {
    pub n: u64,
    pub version: String,
    pub created: u64,
    /// added, modified, deleted, unchanged, absent or removed (the version
    /// was unpinned by its author).
    pub change: &'static str,
    pub kind: Option<&'static str>,
    pub size: Option<u64>,
    /// The git object ID of what the path names.
    pub git: Option<String>,
}

/// What one path was in every version, oldest first, and what each version
/// did to it. A merge changed it only if it is as in none of its parents;
/// what it was in the parents is told by them. Each version costs
/// the blocks on that path, whatever the size of the repository. For a link
/// to one path, `path` is below what it covers.
pub fn path_history(src: &dyn Source, r: &Reader, path: &str) -> Result<Vec<PathEntry>> {
    let last = open_version(src, r)?;
    let mut chain = fetch::walk(src, &r.pin, (last.cid, last.record), None)?;
    chain.reverse();
    let mut out = vec![];
    // What it was in each version; of a removed one, in its first parent.
    let mut was: std::collections::HashMap<Cid, Option<(Kind, Vec<u8>, bool)>> = Default::default();
    for (cid, record) in chain {
        let rv = RepoVersion { pin: r.pin, cid, record, latest_n: last.latest_n, access: r.access.clone() };
        let base = |change, c: Option<&Child>| PathEntry {
            n: rv.record.n,
            version: cid.to_string(),
            created: rv.record.created,
            change,
            kind: c.map(kind_name),
            size: c.map(|c| c.entry.size),
            git: c.map(|c| git::hex(&c.entry.git)),
        };
        let Some(root) = rv.record.tree else {
            bail!("version {} is a single file; paths exist only in repository versions", rv.record.n);
        };
        let parents: Vec<_> = rv.record.all_parents().map(|p| was.get(p).cloned().flatten()).collect();
        let prev = parents.first().cloned().flatten();
        if src.block(&root).is_err() {
            was.insert(cid, prev);
            out.push(base("removed", None));
            continue;
        }
        let found = find(src, &rv, path)?;
        let now_key = found.as_ref().map(|c| (c.entry.kind, c.entry.git.clone(), c.entry.exec));
        let change = match (&prev, &now_key) {
            (_, Some(k)) if parents.iter().flatten().any(|p| p == k) => "unchanged",
            (None, None) => "absent",
            (None, Some(_)) => "added",
            (Some(_), None) => "deleted",
            _ => "modified",
        };
        out.push(base(change, found.as_ref()));
        was.insert(cid, now_key);
    }
    Ok(out)
}

/// What `path` is in one version, or `None`.
fn find(src: &dyn Source, rv: &RepoVersion, path: &str) -> Result<Option<Child>> {
    let mut fetch = |c: &Cid| src.block(c);
    let Some(top) = rv.access.top(&mut fetch, &rv.record)? else { return Ok(None) };
    if tree::segments(path)?.is_empty() {
        return Ok(Some(top));
    }
    if top.entry.kind != Kind::Dir {
        return Ok(None);
    }
    match tree::resolve(&mut fetch, &top.cid, &top.key, path) {
        Ok(r) => Ok(r.child),
        Err(kunai_core::Error::Invalid(m)) if m.starts_with("no such path") => Ok(None),
        Err(e) => Err(e.into()),
    }
}

// ---------------------------------------------------------------- diff

#[derive(Debug, Clone)]
pub enum Change {
    Added(String, Child),
    Deleted(String, Child),
    Modified(String, Child, Child),
}

impl Change {
    pub fn path(&self) -> &str {
        match self {
            Change::Added(p, _) | Change::Deleted(p, _) | Change::Modified(p, _, _) => p,
        }
    }
    pub fn letter(&self) -> char {
        match self {
            Change::Added(..) => 'A',
            Change::Deleted(..) => 'D',
            Change::Modified(..) => 'M',
        }
    }
}

fn join(prefix: &str, name: &str) -> String {
    if prefix.is_empty() { name.to_string() } else { format!("{prefix}/{name}") }
}

/// Files that differ between two directories of one pin, by path. Subtrees
/// with the same block are skipped unread, so the cost follows the change.
pub fn diff_dirs(src: &mut tree::Fetch, old: &Node, new: &Node, prefix: &str, out: &mut Vec<Change>) -> Result<()> {
    if old.cid == new.cid {
        return Ok(());
    }
    let a: BTreeMap<String, Child> = tree::list_dir(src, old)?.into_iter().map(|c| (c.entry.name.clone(), c)).collect();
    let b: BTreeMap<String, Child> = tree::list_dir(src, new)?.into_iter().map(|c| (c.entry.name.clone(), c)).collect();
    let names: std::collections::BTreeSet<&String> = a.keys().chain(b.keys()).collect();
    for n in names {
        let p = join(prefix, n);
        match (a.get(n), b.get(n)) {
            (Some(x), Some(y)) if x.cid == y.cid && x.entry.exec == y.entry.exec => {}
            (Some(x), Some(y)) if x.entry.kind == Kind::Dir && y.entry.kind == Kind::Dir => {
                let nx = tree::load_node(src, &x.cid, &x.key)?;
                let ny = tree::load_node(src, &y.cid, &y.key)?;
                diff_dirs(src, &nx, &ny, &p, out)?;
            }
            (Some(x), Some(y)) if x.entry.kind != Kind::Dir && y.entry.kind != Kind::Dir => {
                if x.entry.git != y.entry.git || x.entry.exec != y.entry.exec || x.entry.kind != y.entry.kind {
                    out.push(Change::Modified(p, x.clone(), y.clone()));
                }
            }
            (x, y) => {
                if let Some(x) = x {
                    side(src, x, &p, out, true)?;
                }
                if let Some(y) = y {
                    side(src, y, &p, out, false)?;
                }
            }
        }
    }
    Ok(())
}

/// Every file under an added or deleted entry.
fn side(src: &mut tree::Fetch, c: &Child, p: &str, out: &mut Vec<Change>, deleted: bool) -> Result<()> {
    if c.entry.kind == Kind::Dir {
        let n = tree::load_node(src, &c.cid, &c.key)?;
        for ch in tree::list_dir(src, &n)? {
            side(src, &ch, &join(p, &ch.entry.name), out, deleted)?;
        }
    } else if deleted {
        out.push(Change::Deleted(p.to_string(), c.clone()));
    } else {
        out.push(Change::Added(p.to_string(), c.clone()));
    }
    Ok(())
}

/// Unified-diff hunks (three lines of context) between two texts.
pub fn hunks(old: &str, new: &str) -> Vec<String> {
    let lines = kunai_core::diff::line_diff(old, new);
    let changed: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.op != ' ').map(|(i, _)| i).collect();
    let mut out = vec![];
    let mut i = 0;
    while i < changed.len() {
        let start = changed[i].saturating_sub(3);
        let mut end = (changed[i] + 4).min(lines.len());
        while i + 1 < changed.len() && changed[i + 1] <= end + 2 {
            i += 1;
            end = (changed[i] + 4).min(lines.len());
        }
        let (mut o0, mut n0) = (1, 1);
        for l in &lines[..start] {
            if l.op != '+' {
                o0 += 1;
            }
            if l.op != '-' {
                n0 += 1;
            }
        }
        let on = lines[start..end].iter().filter(|l| l.op != '+').count();
        let nn = lines[start..end].iter().filter(|l| l.op != '-').count();
        out.push(format!("@@ -{o0},{on} +{n0},{nn} @@"));
        for l in &lines[start..end] {
            out.push(format!("{}{}", l.op, l.text));
        }
        i += 1;
    }
    out
}
