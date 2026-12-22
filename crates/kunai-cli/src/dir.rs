//! Repositories on disk: read a working directory into files (skipping
//! `.git`, honouring `.gitignore`), build an update that reuses every
//! unchanged subtree of the current version without reading it, write a
//! verified version back to disk, and per-path history and diff.

use crate::car::{self, CarSource, Job, Spool, Transfer};
use crate::now;
use crate::repo::{FileNode, Summary, TreeDraft};
use anyhow::{Context, Result, anyhow, bail};
use kunai_core::cids::Cid;
use kunai_core::fetch::{self, Source};
use kunai_core::git::{self, Oid};
use kunai_core::links::Target;
use kunai_core::pinid::PinId;
use kunai_core::records::{HeadRecord, VersionRecord};
use kunai_core::tree::{self, Access, Child, Kind, Node, Sealing};
use kunai_core::verify;
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------- reading a directory

/// Files of a working directory, by `/`-separated path. `.git` is always
/// skipped; `.gitignore` files are honoured unless `use_ignore` is false.
/// Names are normalized to NFC. Empty directories are left out (as git
/// does). Returns the files and notes on what was skipped.
pub fn read_dir(root: &Path, use_ignore: bool) -> Result<(BTreeMap<String, FileNode>, Vec<String>)> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;
    let mut wb = ignore::WalkBuilder::new(root);
    wb.hidden(false)
        .parents(false)
        .ignore(false)
        .git_global(false)
        .git_exclude(false)
        .require_git(false)
        .git_ignore(use_ignore)
        .follow_links(false)
        .filter_entry(|e| !e.file_name().to_str().is_some_and(|n| n.eq_ignore_ascii_case(".git")));
    let mut files = BTreeMap::new();
    let mut notes = vec![];
    for entry in wb.build() {
        let e = entry?;
        if e.depth() == 0 {
            continue;
        }
        let Some(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            continue;
        }
        let rel = e.path().strip_prefix(root)?;
        let mut names = vec![];
        for comp in rel.components() {
            let n = comp.as_os_str().to_str().ok_or_else(|| anyhow!("{}: file names must be UTF-8", rel.display()))?;
            let n = tree::nfc(n);
            tree::check_name(&n).with_context(|| format!("{}", rel.display()))?;
            names.push(n);
        }
        let path = names.join("/");
        let node = if ft.is_symlink() {
            let t = std::fs::read_link(e.path())?;
            FileNode::Symlink(t.as_os_str().as_bytes().to_vec())
        } else if ft.is_file() {
            let data = std::fs::read(e.path()).with_context(|| format!("reading {}", e.path().display()))?;
            let exec = e.metadata()?.permissions().mode() & 0o111 != 0;
            FileNode::File { data, exec }
        } else {
            notes.push(format!("skipped {path}: not a file, directory or symlink"));
            continue;
        };
        files.insert(path, node);
    }
    if files.is_empty() {
        bail!("{} has no files to publish", root.display());
    }
    Ok((files, notes))
}

/// Possible secrets in the text files: (path, line, kind). Every file of
/// valid UTF-8 without NUL bytes is scanned, whatever its size.
pub fn scan_files(files: &BTreeMap<String, FileNode>) -> Vec<(String, usize, String)> {
    let files: Vec<_> = files.iter().collect();
    let found = crate::par::map(&files, |(p, f)| {
        let FileNode::File { data, .. } = f else {
            return vec![];
        };
        scan_file(data).into_iter().map(|h| (p.to_string(), h.line, h.kind.to_string())).collect()
    });
    found.into_iter().flatten().collect()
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
        FileNode::File { data, .. } => git::blob_id(data),
        FileNode::Symlink(t) => git::blob_id(t),
    });
    let mut root = DirNode::default();
    for ((path, node), id) in list.into_iter().zip(ids) {
        let segs = tree::segments(path)?;
        let (last, dirs) = segs.split_last().ok_or_else(|| anyhow!("empty path"))?;
        let mut d = &mut root;
        for s in dirs {
            d = d.dirs.entry(s.to_string()).or_default();
        }
        d.files.insert(last.to_string(), (node, id));
    }
    Ok(root)
}

fn file_kind(n: &FileNode, private: bool) -> (Kind, bool, &[u8]) {
    match n {
        FileNode::File { data, exec } => (if data.len() > tree::chunk_size(private) { Kind::Chunked } else { Kind::File }, *exec, data),
        FileNode::Symlink(t) => (Kind::Symlink, false, t),
    }
}

/// Git IDs of every local directory, bottom-up, with no blocks built.
fn summarize(d: &mut DirNode, private: bool) -> Result<(Oid, u64)> {
    let dummy = kunai_core::cids::raw_cid(b"");
    let mut children = vec![];
    for (n, (f, id)) in &d.files {
        let (kind, exec, bytes) = file_kind(f, private);
        let git = id.to_vec();
        children.push(Child { entry: tree::Entry { name: n.clone(), kind, size: bytes.len() as u64, exec, git, epoch: None }, cid: dummy });
    }
    for (n, sub) in d.dirs.iter_mut() {
        let (oid, size) = summarize(sub, private)?;
        children.push(Child { entry: tree::Entry { name: n.clone(), kind: Kind::Dir, size, exec: false, git: oid.to_vec(), epoch: None }, cid: dummy });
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
/// reads, builds and uploads in proportion to what changed, and unchanged
/// blocks of a private pin keep the epoch they were sealed under.
pub fn build_update(
    access: &Access,
    src: &mut tree::Fetch,
    old_root: Option<(Cid, Option<u64>)>,
    files: &BTreeMap<String, FileNode>,
    seal: Option<&Sealing>,
) -> Result<TreeDraft> {
    let private = seal.is_some();
    let mut local = tree_of(files)?;
    summarize(&mut local, private)?;
    let old = match old_root {
        Some((cid, epoch)) => Some(tree::load_node(access, src, &cid, epoch)?),
        None => None,
    };
    let mut blocks = HashMap::new();
    let mut summary = Summary::default();
    for f in files.values() {
        let (_, _, b) = file_kind(f, private);
        summary.files += 1;
        summary.bytes += b.len() as u64;
        if matches!(f, FileNode::File { .. }) {
            summary.largest = summary.largest.max(b.len() as u64);
        }
    }
    let root = build_against("", &local, old.as_ref(), access, src, seal, &mut blocks)?;
    Ok(TreeDraft { root, blocks, summary })
}

fn build_against(
    name: &str,
    d: &DirNode,
    old: Option<&Node>,
    access: &Access,
    src: &mut tree::Fetch,
    seal: Option<&Sealing>,
    out: &mut HashMap<Cid, Vec<u8>>,
) -> Result<Child> {
    let private = seal.is_some();
    let old_children: HashMap<String, Child> = match old {
        Some(n) => tree::list_dir(access, src, n)?.into_iter().map(|c| (c.entry.name.clone(), c)).collect(),
        None => HashMap::new(),
    };
    let mut children = vec![];
    for (n, (f, id)) in &d.files {
        let (kind, exec, bytes) = file_kind(f, private);
        if let Some(o) = old_children.get(n)
            && o.entry.kind == kind
            && o.entry.exec == exec
            && o.entry.size == bytes.len() as u64
            && o.entry.git == id
        {
            children.push(o.clone());
            continue;
        }
        let (c, b) = match f {
            FileNode::File { data, exec } => tree::build_file(n, data, *exec, seal)?,
            FileNode::Symlink(t) => tree::build_symlink(n, t, seal)?,
        };
        out.extend(b);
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
            Some(o) => Some(tree::load_node(access, src, &o.cid, o.entry.epoch)?),
            None => None,
        };
        children.push(build_against(n, sub, sub_old.as_ref(), access, src, seal, out)?);
    }
    // An old root that is unchanged keeps its own block and epoch, except
    // that a private root is always sealed under the version's epoch.
    let (c, b) = tree::build_dir(name, children, seal)?;
    out.extend(b);
    Ok(c)
}

// ---------------------------------------------------------------- reading a version

/// One verified repository version (record and head checked, chain walked
/// to it), ready to read with the link's key.
pub struct RepoVersion {
    pub pin: PinId,
    pub cid: Cid,
    pub record: VersionRecord,
    pub head: HeadRecord,
    pub latest_n: u64,
    pub key: Option<[u8; 32]>,
}

impl RepoVersion {
    pub fn root(&self) -> Result<Cid> {
        self.record.tree.ok_or_else(|| anyhow!("version {} is a single file, not a repository", self.record.n))
    }
    pub fn epoch(&self) -> Option<u64> {
        self.record.enc.as_ref().map(|e| e.epoch)
    }
}

/// Run `f` with the access to read this version's blocks.
pub fn with_access<T>(rv: &RepoVersion, f: impl FnOnce(&Access) -> Result<T>) -> Result<T> {
    let (head, key) = (&rv.head, rv.key);
    let keys = move |e: u64| -> kunai_core::Result<[u8; 32]> {
        match key {
            Some(k) => verify::unwrap_content_key(head, &k, e),
            None => Err(kunai_core::Error::Decrypt("this pin is private and the link has no key")),
        }
    };
    if rv.record.is_private() && key.is_none() {
        bail!("this pin is private and the link has no key");
    }
    let access = if rv.record.is_private() { Access::Private { pin: *rv.pin.public(), keys: &keys } } else { Access::Public };
    f(&access)
}

/// Verify the chain to the version a link names.
pub fn open_version(src: &dyn Source, pin: &PinId, target: &Target, key: Option<[u8; 32]>) -> Result<RepoVersion> {
    let (state, head, latest) = fetch::latest(src, pin, now())?;
    let (cid, record) = match target {
        Target::Version(c) => {
            let bytes = src.block(c)?;
            (*c, verify::verify_version(pin, c, &bytes)?)
        }
        Target::Number(_, n) => {
            if *n == 0 || *n > state.latest_n {
                bail!("version {n} does not exist");
            }
            fetch::walk(src, pin, (state.version, latest), Some(*n))?.pop().unwrap()
        }
        _ => (state.version, latest),
    };
    Ok(RepoVersion { pin: *pin, cid, record, head, latest_n: state.latest_n, key })
}

/// Check the version's commit ID against its root tree's git ID (and the
/// previous version's commit, when that record is available).
pub fn check_commit(src: &dyn Source, rv: &RepoVersion, root_oid: &Oid) -> Result<()> {
    let parent = fetch::parent_commit(src, &rv.pin, &rv.record, &rv.head, rv.key.as_ref())?;
    let (head, key) = (&rv.head, rv.key);
    let meta = verify::version_meta(&rv.record, &|e| match key {
        Some(k) => verify::unwrap_content_key(head, &k, e),
        None => Err(kunai_core::Error::Decrypt("this pin is private and the link has no key")),
    })?;
    if let Some(parent) = parent {
        verify::check_tree_git(&rv.record, &meta, root_oid, parent.as_ref())?;
    }
    Ok(())
}

/// What a verified path names.
pub enum At {
    Dir(Node),
    File(Child),
}

/// Resolve a path from the signed root, checking every directory on it
/// and the version's commit.
pub fn resolve(src: &dyn Source, rv: &RepoVersion, path: &str) -> Result<At> {
    let root = rv.root()?;
    let r = with_access(rv, |access| {
        let mut fetch = |c: &Cid| src.block(c);
        Ok(tree::resolve(access, &mut fetch, &root, rv.epoch(), path)?)
    })?;
    check_commit(src, rv, &r.root_oid)?;
    Ok(match (r.dir, r.child) {
        (Some(d), _) => At::Dir(d),
        (None, Some(c)) => At::File(c),
        (None, None) => unreachable!("resolve names the root as a directory"),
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
/// With `car`, the blocks of a whole version come on one stream where the
/// source offers it (a directory inside it is fetched block by block:
/// a stream would bring the rest too).
pub fn write_tree(src: &dyn Source, car: Option<&CarSource>, rv: &RepoVersion, path: &str, dest: &Path) -> Result<Written> {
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
    let mode = car::transfer()?;
    let spool = match car {
        Some(c) if mode != Transfer::PerBlock && tree::segments(path)?.is_empty() => {
            let near = tmp.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
            Some(Spool::start(c, vec![Job { version: rv.cid, body: rv.root()?, have: None }], near, mode == Transfer::Stream)?)
        }
        _ => None,
    };
    let res = with_access(rv, |access| {
        let mut fetch = |c: &Cid| {
            if let Some(s) = &spool
                && let Some(b) = s.block(c).map_err(|e| kunai_core::Error::Invalid(format!("{e:#}")))?
            {
                return Ok(b);
            }
            src.block(c)
        };
        write_node(access, &mut fetch, &node, &tmp, &mut w)
    });
    if let Err(e) = res {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, dest)?;
    Ok(w)
}

fn write_node(access: &Access, src: &mut tree::Fetch, node: &Node, dir: &Path, w: &mut Written) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;
    for c in tree::list_dir(access, src, node)? {
        let p = dir.join(&c.entry.name);
        match c.entry.kind {
            Kind::Dir => {
                let sub = tree::load_node(access, src, &c.cid, c.entry.epoch)?;
                let (oid, size) = tree::node_summary(access, src, &sub)?;
                if oid != c.entry.oid() || size != c.entry.size {
                    bail!("directory {} does not match its entry's git ID or size", p.display());
                }
                std::fs::create_dir(&p)?;
                w.dirs += 1;
                write_node(access, src, &sub, &p, w)?;
            }
            Kind::File | Kind::Chunked => {
                let mut f = std::fs::File::create_new(&p)?;
                tree::read_file_with(access, src, &c, &mut |b| {
                    f.write_all(b).map_err(|e| kunai_core::Error::Invalid(format!("writing {}: {e}", p.display())))
                })?;
                if c.entry.exec {
                    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))?;
                }
                w.files += 1;
                w.bytes += c.entry.size;
            }
            Kind::Symlink => {
                let t = tree::read_file(access, src, &c)?;
                std::os::unix::fs::symlink(std::ffi::OsStr::from_bytes(&t), &p)?;
                w.symlinks += 1;
            }
            Kind::Gitlink | Kind::Part => {}
        }
    }
    Ok(())
}

/// The bytes of one file, verified.
pub fn read_file(src: &dyn Source, rv: &RepoVersion, c: &Child) -> Result<Vec<u8>> {
    with_access(rv, |access| {
        let mut fetch = |x: &Cid| src.block(x);
        Ok(tree::read_file(access, &mut fetch, c)?)
    })
}

/// The entries of a directory, verified.
pub fn list(src: &dyn Source, rv: &RepoVersion, node: &Node) -> Result<Vec<Child>> {
    with_access(rv, |access| {
        let mut fetch = |x: &Cid| src.block(x);
        Ok(tree::list_dir(access, &mut fetch, node)?)
    })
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

/// What one path was in every version, oldest first. Each version costs
/// the blocks on that path, whatever the size of the repository.
pub fn path_history(src: &dyn Source, pin: &PinId, key: Option<[u8; 32]>, path: &str) -> Result<Vec<PathEntry>> {
    let (state, head, latest) = fetch::latest(src, pin, now())?;
    let mut chain = fetch::walk(src, pin, (state.version, latest), None)?;
    chain.reverse();
    let mut out = vec![];
    let mut prev: Option<(Kind, Vec<u8>, bool)> = None;
    for (cid, record) in chain {
        let rv = RepoVersion { pin: *pin, cid, record, head: head.clone(), latest_n: state.latest_n, key };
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
        if src.block(&root).is_err() {
            out.push(base("removed", None));
            continue;
        }
        let found = with_access(&rv, |access| {
            let mut fetch = |c: &Cid| src.block(c);
            match tree::resolve(access, &mut fetch, &root, rv.epoch(), path) {
                Ok(r) => Ok(Some(r.child.unwrap_or_else(|| Child {
                    entry: tree::Entry { name: String::new(), kind: Kind::Dir, size: 0, exec: false, git: r.root_oid.to_vec(), epoch: None },
                    cid: root,
                }))),
                Err(kunai_core::Error::Invalid(m)) if m.starts_with("no such path") => Ok(None),
                Err(e) => Err(e.into()),
            }
        })?;
        let now_key = found.as_ref().map(|c| (c.entry.kind, c.entry.git.clone(), c.entry.exec));
        let change = match (&prev, &now_key) {
            (None, None) => "absent",
            (None, Some(_)) => "added",
            (Some(_), None) => "deleted",
            (Some(a), Some(b)) if a == b => "unchanged",
            _ => "modified",
        };
        out.push(base(change, found.as_ref()));
        prev = now_key;
    }
    Ok(out)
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
pub fn diff_dirs(access: &Access, src: &mut tree::Fetch, old: &Node, new: &Node, prefix: &str, out: &mut Vec<Change>) -> Result<()> {
    if old.cid == new.cid {
        return Ok(());
    }
    let a: BTreeMap<String, Child> = tree::list_dir(access, src, old)?.into_iter().map(|c| (c.entry.name.clone(), c)).collect();
    let b: BTreeMap<String, Child> = tree::list_dir(access, src, new)?.into_iter().map(|c| (c.entry.name.clone(), c)).collect();
    let names: std::collections::BTreeSet<&String> = a.keys().chain(b.keys()).collect();
    for n in names {
        let p = join(prefix, n);
        match (a.get(n), b.get(n)) {
            (Some(x), Some(y)) if x.cid == y.cid && x.entry.exec == y.entry.exec => {}
            (Some(x), Some(y)) if x.entry.kind == Kind::Dir && y.entry.kind == Kind::Dir => {
                let nx = tree::load_node(access, src, &x.cid, x.entry.epoch)?;
                let ny = tree::load_node(access, src, &y.cid, y.entry.epoch)?;
                diff_dirs(access, src, &nx, &ny, &p, out)?;
            }
            (Some(x), Some(y)) if x.entry.kind != Kind::Dir && y.entry.kind != Kind::Dir => {
                if x.entry.git != y.entry.git || x.entry.exec != y.entry.exec || x.entry.kind != y.entry.kind {
                    out.push(Change::Modified(p, x.clone(), y.clone()));
                }
            }
            (x, y) => {
                if let Some(x) = x {
                    side(access, src, x, &p, out, true)?;
                }
                if let Some(y) = y {
                    side(access, src, y, &p, out, false)?;
                }
            }
        }
    }
    Ok(())
}

/// Every file under an added or deleted entry.
fn side(access: &Access, src: &mut tree::Fetch, c: &Child, p: &str, out: &mut Vec<Change>, deleted: bool) -> Result<()> {
    if c.entry.kind == Kind::Dir {
        let n = tree::load_node(access, src, &c.cid, c.entry.epoch)?;
        for ch in tree::list_dir(access, src, &n)? {
            side(access, src, &ch, &join(p, &ch.entry.name), out, deleted)?;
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
