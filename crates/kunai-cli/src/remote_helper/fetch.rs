//! Clone and fetch: a pin's versions become git commits, its tree blocks
//! git trees and its files git blobs. Everything is read through
//! kunai-core's verified reader: every record's signature, every block's
//! hash, every tree and commit against the git IDs the records store,
//! every file against its blob ID, before an object is written.
//!
//! Blocks are fetched in parallel, a level of the tree at a time; a
//! directory whose tree object git already has is skipped whole. The
//! objects go into one pack, indexed by one `git index-pack`.

use crate::Fresh;
use crate::blocks::{self, Ahead, STREAM_MAX};
use crate::car::{self, Spool, Transfer};
use crate::remote_helper::gitdb::GitDb;
use crate::remote_helper::pack::{self, Kind as ObjKind, PackWriter};
use crate::remote_helper::remote::{Blocks, Name, Src, Streamed, Url};
use anyhow::{Context, Result, anyhow, bail};
use kunai_core::access::Access;
use kunai_core::cids::Cid;
use kunai_core::fetch::{self as kfetch, Which};
use kunai_core::git::{self, GitEntry, Oid};
use kunai_core::keys::{NodeKey, Seed};
use kunai_core::pinid::PinId;
use kunai_core::records::{Meta, VersionRecord};
use kunai_core::tree::{self, Child, Kind};
use kunai_core::verify;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// Parallel block requests.
pub const CONCURRENCY: usize = 16;
/// Versions read ahead at most.
const AHEAD: usize = 64;
/// Small files are fetched in batches of at most this many bytes.
const BATCH_BYTES: u64 = 64 << 20;

/// One version as a commit.
#[derive(Clone, Debug)]
pub struct Version {
    pub cid: Cid,
    pub rec: VersionRecord,
    pub meta: Meta,
    pub commit: Oid,
}

/// What `list` found: the pin's verified state and the version
/// `refs/heads/main` names.
pub struct Listed {
    /// The pin's latest version, or the one a share link names.
    pub latest: Version,
    /// The newest version whose content is still stored: what
    /// `refs/heads/main` names. `None` if every version was removed.
    pub main: Option<Version>,
}

pub struct Session {
    /// The instance.
    pub base: String,
    pub pin: PinId,
    pub blocks: Arc<dyn Blocks>,
    pub fresh: Option<Fresh>,
    /// The key that made the pin, when this machine has it.
    pub owner: Option<(Seed, u64)>,
    /// The remote is a share link: read-only.
    pub shared: bool,
    /// What opens the pin, if anything here does, and which version.
    pub access: Option<Access>,
    pub which: Which,
    pub progress: bool,
    pub listed: Option<Listed>,
    /// The body block read last, to see whether a version is still there.
    body: Mutex<Option<(Cid, Vec<u8>)>>,
    /// Blocks read ahead of the walk back through the history. `None`: the
    /// source does not have it.
    ahead: Mutex<HashMap<Cid, Option<Vec<u8>>>>,
    /// Counters for the last fetch.
    pub stats: Stats,
}

#[derive(Default, Debug, Clone, Copy)]
pub struct Stats {
    pub blocks: usize,
    pub bytes: u64,
    pub objects: u32,
}

impl Session {
    pub fn open(url: &Url, blocks: Arc<dyn Blocks>, fresh: Option<Fresh>) -> Result<Self> {
        let new = |pin, owner, shared, access, which| Session {
            base: url.base.clone(),
            pin,
            blocks,
            fresh,
            owner,
            shared,
            access,
            which,
            progress: false,
            listed: None,
            body: Default::default(),
            ahead: Default::default(),
            stats: Stats::default(),
        };
        match &url.name {
            Name::Pin(pin) => {
                let owner = crate::remote_helper::remote::owner(pin);
                let access = owner.clone().map(|(seed, index)| Access::Owner { seed, index });
                Ok(new(*pin, owner, false, access, Which::Latest))
            }
            Name::Share(token) => {
                let r = crate::open::Reader::shared(&crate::Instance::new(&url.base), token, None)?;
                if !r.access.whole_pin() {
                    bail!("this share link covers one path, and a git commit covers a whole pin. `kunai get <link> -o <dir>` writes the folder");
                }
                Ok(new(r.pin, None, true, Some(r.access), r.which))
            }
        }
    }

    pub fn src(&self) -> Src<'_> {
        Src { blocks: &*self.blocks, fresh: self.fresh.clone() }
    }

    fn note(&self, msg: &str) {
        if self.progress {
            eprintln!("kunai: {msg}");
        }
    }

    fn access(&self) -> Result<&Access> {
        self.access.as_ref().ok_or_else(|| {
            anyhow!("{} If you made it, set KUNAI_SEED or keep its key file here; with a share link, clone kunai://<host>/s/<token>", crate::open::PRIVATE)
        })
    }

    fn version(&self, cid: Cid, rec: VersionRecord) -> Result<Version> {
        let meta = self.access()?.meta(&rec)?.expect("the whole pin is covered");
        let commit = meta.git.id20()?;
        Ok(Version { cid, rec, meta, commit })
    }

    /// The record `v.prev` names, verified, and linked to `v`.
    fn prev_of(&self, v: &Version) -> Result<Option<Version>> {
        let Some(pc) = v.rec.prev else { return Ok(None) };
        let ahead = self.ahead.lock().unwrap().remove(&pc).flatten();
        let bytes = match ahead {
            Some(b) => b,
            None => kunai_core::fetch::Source::block(&self.src(), &pc)?,
        };
        let prev = verify::verify_version(&self.pin, &pc, &bytes)?;
        verify::verify_link(&v.rec, &pc, &prev)?;
        Ok(Some(self.version(pc, prev)?))
    }

    fn body_present(&self, v: &Version) -> Result<bool> {
        let cid = v.rec.body_cid();
        let ahead = self.ahead.lock().unwrap().remove(&cid);
        let b = match ahead {
            Some(b) => b,
            None => self.blocks.block(&cid)?,
        };
        let there = b.is_some();
        *self.body.lock().unwrap() = b.map(|b| (cid, b));
        Ok(there)
    }

    /// Read the records and bodies of the `limit` versions before `v` side by
    /// side. Each names the one before it, so alone the walk back waits two
    /// round trips for every version (D259). Returns whether anything came.
    /// What fails here is asked for again by the walk, which says why.
    fn read_ahead(&self, v: &Version, limit: usize) -> bool {
        let Some(list) = self.blocks.versions(&self.pin, v.rec.n, limit) else { return false };
        let cids: Vec<Cid> = list.into_iter().flatten().collect::<HashSet<_>>().into_iter().collect();
        let next = AtomicUsize::new(0);
        std::thread::scope(|sc| {
            for _ in 0..CONCURRENCY.min(cids.len()) {
                sc.spawn(|| {
                    while let Some(c) = cids.get(next.fetch_add(1, Ordering::Relaxed)) {
                        if let Ok(b) = self.blocks.block(c) {
                            self.ahead.lock().unwrap().insert(*c, b);
                        }
                    }
                });
            }
        });
        !cids.is_empty()
    }

    /// The pin's verified state, or `None` if the source has no such pin
    /// (a new pin, which a push may create).
    pub fn list(&mut self) -> Result<Option<&Listed>> {
        if self.listed.is_none() {
            if self.owner.is_none() {
                // Whether or not there is such a pin: the same answer.
                self.access()?;
            }
            if self.blocks.ipns(&self.pin)?.is_none() {
                return Ok(None);
            }
            let src = self.src();
            let at = kfetch::at(&src, &self.pin, self.which, crate::now()).map_err(|e| anyhow!("{e}"))?;
            let latest = self.version(at.cid, at.version)?;
            // `main` is the newest version whose content is still stored.
            let mut cur = Some(latest.clone());
            let mut main = None;
            while let Some(v) = cur {
                if self.body_present(&v)? {
                    main = Some(v);
                    break;
                }
                self.note(&format!("version {} was removed by the author or the instance; skipping it", v.rec.n));
                cur = self.prev_of(&v)?;
            }
            self.listed = Some(Listed { latest, main });
        }
        Ok(self.listed.as_ref())
    }

    /// The newest version whose content the instance still stores, read
    /// from the instance even when this session reads from a gateway.
    pub fn newest_on_instance(&self) -> Result<Option<Version>> {
        let mut s = Session {
            base: self.base.clone(),
            pin: self.pin,
            blocks: Arc::new(crate::remote_helper::remote::InstanceBlocks::new(&self.base)),
            fresh: self.fresh.clone(),
            owner: self.owner.clone(),
            shared: self.shared,
            access: self.access.clone(),
            which: self.which,
            progress: false,
            listed: None,
            body: Default::default(),
            ahead: Default::default(),
            stats: Stats::default(),
        };
        Ok(s.list()?.and_then(|l| l.main.clone()))
    }

    /// Fetch everything `refs/heads/main` needs that git lacks. Returns the
    /// `.keep` file of the new pack, if one was written.
    pub fn fetch(&mut self) -> Result<Option<std::path::PathBuf>> {
        self.list()?;
        let listed = self.listed.take().ok_or_else(|| anyhow!("the pin {} does not exist", self.pin))?;
        let r = self.fetch_listed(&listed);
        self.listed = Some(listed);
        r
    }

    fn fetch_listed(&mut self, listed: &Listed) -> Result<Option<std::path::PathBuf>> {
        let Some(main) = listed.main.clone() else { bail!("every version of the pin {} was removed by its author or the instance", self.pin) };
        let access = self.access()?.clone();
        let mut db = GitDb::open()?;
        if db.has(&main.commit)? {
            return Ok(None);
        }
        // Walk back to a commit git has, version 1, or a removed version
        // (whose child becomes a shallow commit).
        let mut versions: Vec<(Version, Option<Oid>)> = vec![];
        let mut shallow = vec![];
        let mut cur = main;
        // A fetch of a few versions reads none too many; then more and more.
        let (mut left, mut window) = (2, 8);
        loop {
            if left == 0 && window > 0 {
                (left, window) = if self.read_ahead(&cur, window) { (window, (window * 2).min(AHEAD)) } else { (0, 0) };
            }
            left = left.saturating_sub(1);
            let prev = self.prev_of(&cur)?;
            let parent = prev.as_ref().map(|p| p.commit);
            let stop = match &prev {
                None => true,
                Some(p) if db.has(&p.commit)? => true,
                Some(p) if !self.body_present(p)? => {
                    self.note(&format!("version {} was removed by the author or the instance; history starts after it (shallow)", p.rec.n));
                    shallow.push(cur.commit);
                    true
                }
                Some(_) => false,
            };
            versions.push((cur, parent));
            match prev {
                Some(p) if !stop => cur = p,
                _ => break,
            }
        }
        self.ahead.lock().unwrap().clear();
        self.note(&format!("fetching {} version(s)", versions.len()));

        // Streams of a very large version would keep it on disk twice.
        let root = versions[0].0.clone();
        let large = root.rec.is_tree() && {
            let cid = root.rec.body_cid();
            let bytes = match self.body.lock().unwrap().take_if(|(c, _)| *c == cid) {
                Some((_, b)) => b,
                None => kunai_core::fetch::Source::block(&self.src(), &cid)?,
            };
            let node = tree::open_node(&cid, &bytes, &access.root_key(&root.rec)?)?;
            node.children.iter().map(|c| c.entry.size).fold(0, u64::saturating_add) > STREAM_MAX
        };
        // One stream per version, each leaving out what the version before
        // it holds when git has that one or gets it from the next stream.
        let mode = car::transfer()?;
        let jobs: Vec<car::Job> = versions
            .iter()
            .enumerate()
            .filter(|(_, (v, _))| v.rec.is_tree())
            .map(|(i, (v, parent))| {
                let have = match parent {
                    Some(p) if i + 1 < versions.len() || db.has(p)? => v.rec.prev,
                    _ => None,
                };
                Ok(car::Job { version: v.cid, body: v.rec.body_cid(), have })
            })
            .collect::<Result<_>>()?;
        let streamed = match mode {
            Transfer::PerBlock => None,
            Transfer::Auto if large || self.blocks.elsewhere() => None,
            _ if jobs.is_empty() => None,
            _ => Some(Arc::new(Streamed {
                spool: Spool::start(&self.blocks.car(), jobs, &pack::git_dir().join("objects"), mode == Transfer::Stream)?,
                rest: self.blocks.clone(),
            })),
        };
        let blocks: Arc<dyn Blocks> = match &streamed {
            Some(s) => s.clone(),
            None => self.blocks.clone(),
        };

        let pin_s = self.pin.to_string();
        let tmp = pack::git_dir().join("objects/pack").join(format!("tmp-kunai-{}.pack", std::process::id()));
        let mut pack = PackWriter::create(&tmp)?;
        let result = (|| -> Result<()> {
            let mut w = Writer { blocks, db: &mut db, pack: &mut pack, seen: HashSet::new(), files: vec![], stats: Stats::default() };
            // Trees of every repository version first, a level at a time
            // across versions; then their files.
            let roots: Vec<(Cid, NodeKey)> =
                versions.iter().filter(|(v, _)| v.rec.is_tree()).map(|(v, _)| Ok((v.rec.body_cid(), access.root_key(&v.rec)?))).collect::<Result<_>>()?;
            // `versions` is newest first; commits are written oldest first.
            let mut root_oids = w.trees(&roots)?;
            for (v, parent) in versions.iter().rev() {
                let tree = if v.rec.is_tree() {
                    root_oids.pop().expect("one root per repository version")
                } else {
                    w.single_file(&access.root_key(&v.rec)?, v, parent.as_ref())?
                };
                let f = git::fields(&v.meta, &pin_s, v.rec.created);
                let parents: Vec<Oid> = parent.iter().copied().collect();
                let body = git::commit_body(&tree, &parents, &f.author, &f.committer, &f.headers, &f.message);
                if git::oid_of("commit", &body) != v.commit {
                    bail!(
                        "version {}: its git commit ID {} does not match the commit built from its files ({}):\n{}",
                        v.rec.n,
                        git::hex(&v.commit),
                        git::hex(&git::oid_of("commit", &body)),
                        String::from_utf8_lossy(&body)
                    );
                }
                if !w.db.has(&v.commit)? {
                    w.pack.add(ObjKind::Commit, &body)?;
                    w.db.note(v.commit);
                }
            }
            w.files()?;
            self.stats = w.stats;
            Ok(())
        })();
        if let Err(e) = result {
            drop(pack);
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        self.stats.objects = pack.count();
        drop(db);
        let keep = if pack.count() == 0 {
            drop(pack);
            let _ = std::fs::remove_file(&tmp);
            None
        } else {
            let path = pack.finish()?;
            pack::index(&path)?
        };
        pack::add_shallow(&shallow)?;
        if let Some(r) = streamed.as_ref().map(|s| s.spool.received()).filter(|r| r.blocks > 0) {
            self.note(&format!("{} blocks came on {} stream(s), {:.1} MiB on the wire", r.blocks, r.streams, r.wire as f64 / (1 << 20) as f64));
        }
        self.note(&format!(
            "{} objects from {} blocks ({:.1} MiB), every one verified",
            self.stats.objects,
            self.stats.blocks,
            self.stats.bytes as f64 / (1 << 20) as f64
        ));
        Ok(keep)
    }
}

/// Fetch blocks in parallel, `CONCURRENCY` at a time. Every block is
/// hash-checked by the source; a missing one is an error.
pub fn fetch_many(blocks: &dyn Blocks, cids: &[Cid]) -> Result<HashMap<Cid, Vec<u8>>> {
    let next = AtomicUsize::new(0);
    let out = Mutex::new(HashMap::with_capacity(cids.len()));
    let failed: Mutex<Option<anyhow::Error>> = Mutex::new(None);
    std::thread::scope(|sc| {
        for _ in 0..CONCURRENCY.min(cids.len()) {
            sc.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    if i >= cids.len() || failed.lock().unwrap().is_some() {
                        return;
                    }
                    let c = &cids[i];
                    match blocks.block(c) {
                        Ok(Some(b)) => {
                            out.lock().unwrap().insert(*c, b);
                        }
                        Ok(None) => {
                            failed.lock().unwrap().get_or_insert(anyhow!("block {c} is missing on {}", blocks.describe()));
                        }
                        Err(e) => {
                            failed.lock().unwrap().get_or_insert(e);
                        }
                    }
                }
            });
        }
    });
    if let Some(e) = failed.into_inner().unwrap() {
        return Err(e);
    }
    Ok(out.into_inner().unwrap())
}

struct Writer<'a> {
    blocks: Arc<dyn Blocks>,
    db: &'a mut GitDb,
    pack: &'a mut PackWriter,
    /// Git IDs of directories and files already handled in this fetch.
    seen: HashSet<Oid>,
    /// Files git lacks, collected while walking the trees.
    files: Vec<Child>,
    stats: Stats,
}

struct Job {
    cid: Cid,
    key: NodeKey,
    /// The git ID and size the parent's entry claims (none for a root).
    expect: Option<(Oid, u64)>,
}

impl Writer<'_> {
    fn count(&mut self, m: &HashMap<Cid, Vec<u8>>) {
        self.stats.blocks += m.len();
        self.stats.bytes += m.values().map(|b| b.len() as u64).sum::<u64>();
    }

    /// Write the tree objects of the given roots that git lacks, a level
    /// at a time, and collect the files git lacks. Returns each root's
    /// tree ID, in order.
    fn trees(&mut self, roots: &[(Cid, NodeKey)]) -> Result<Vec<Oid>> {
        let mut root_oids = vec![Oid::default(); roots.len()];
        let mut level: Vec<(Option<usize>, Job)> =
            roots.iter().enumerate().map(|(i, (cid, key))| (Some(i), Job { cid: *cid, key: key.clone(), expect: None })).collect();
        while !level.is_empty() {
            let want: Vec<Cid> = {
                let mut s = HashSet::new();
                level.iter().map(|(_, j)| j.cid).filter(|c| s.insert(*c)).collect()
            };
            let mut got = fetch_many(&*self.blocks, &want)?;
            self.count(&got);
            let mut next = vec![];
            let mut opened = Vec::with_capacity(level.len());
            for (root, job) in level {
                let bytes = got.get(&job.cid).cloned().ok_or_else(|| anyhow!("block {} not fetched", job.cid))?;
                let node = tree::open_node(&job.cid, &bytes, &job.key)?;
                let children = if node.is_index() {
                    let blocks = self.blocks.clone();
                    let mut fetched = 0usize;
                    let mut src = |c: &Cid| -> kunai_core::Result<Vec<u8>> {
                        if let Some(b) = got.get(c) {
                            return Ok(b.clone());
                        }
                        let b = blocks
                            .block(c)
                            .map_err(|e| kunai_core::Error::Invalid(format!("{e:#}")))?
                            .ok_or_else(|| kunai_core::Error::Invalid(format!("block {c} is missing")))?;
                        fetched += b.len();
                        Ok(b)
                    };
                    let all = tree::list_dir(&mut src, &node)?;
                    self.stats.bytes += fetched as u64;
                    all
                } else {
                    node.children
                };
                opened.push((root, job, children));
            }
            // Which of the objects this level names git has, asked in one go.
            let mut ask: Vec<Oid> = opened.iter().flat_map(|(_, _, cs)| cs).map(|c| c.entry.oid()).filter(|o| !self.db.asked(o)).collect();
            ask.sort_unstable();
            ask.dedup();
            self.db.look_up(&ask)?;
            for (root, job, children) in opened {
                let entries: Vec<GitEntry> = children
                    .iter()
                    .map(|c| {
                        let mode = c.entry.kind.git_mode(c.entry.exec).ok_or_else(|| anyhow!("a part inside a directory listing"))?;
                        Ok(GitEntry { mode, name: c.entry.name.as_bytes(), id: c.entry.oid() })
                    })
                    .collect::<Result<_>>()?;
                let body = git::tree_body(&entries);
                let oid = git::oid_of("tree", &body);
                let size = children.iter().map(|c| c.entry.size).fold(0u64, u64::saturating_add);
                if let Some((want_oid, want_size)) = job.expect
                    && (want_oid != oid || want_size != size)
                {
                    bail!("tree block {}: does not match the git tree ID or size its parent names", job.cid);
                }
                if let Some(i) = root {
                    root_oids[i] = oid;
                }
                if !self.db.has(&oid)? {
                    self.pack.add(ObjKind::Tree, &body)?;
                    self.db.note(oid);
                }
                for c in children {
                    let coid = c.entry.oid();
                    match c.entry.kind {
                        Kind::Dir => {
                            if self.seen.insert(coid) && !self.db.has(&coid)? {
                                next.push((None, Job { cid: c.cid, key: c.key, expect: Some((coid, c.entry.size)) }));
                            }
                        }
                        Kind::File | Kind::Chunked | Kind::Symlink => {
                            if self.seen.insert(coid) && !self.db.has(&coid)? {
                                self.files.push(c);
                            }
                        }
                        // A submodule: git keeps the commit ID only.
                        Kind::Gitlink | Kind::Part => {}
                    }
                }
            }
            got.clear();
            level = next;
        }
        Ok(root_oids)
    }

    /// Fetch and write every collected file: small ones in parallel
    /// batches, large ones streamed chunk by chunk.
    fn files(&mut self) -> Result<()> {
        let files = std::mem::take(&mut self.files);
        let chunk = tree::CHUNK as u64;
        let (small, large): (Vec<Child>, Vec<Child>) = files.into_iter().partition(|c| c.entry.kind != Kind::Chunked && c.entry.size <= chunk);
        let mut i = 0;
        while i < small.len() {
            let mut j = i;
            let mut bytes = 0u64;
            while j < small.len() && (j == i || bytes + small[j].entry.size <= BATCH_BYTES) && j - i < 4096 {
                bytes += small[j].entry.size;
                j += 1;
            }
            let cids: Vec<Cid> = small[i..j].iter().map(|c| c.cid).collect();
            let got = fetch_many(&*self.blocks, &cids)?;
            self.count(&got);
            // Verified, opened and compressed in parallel; written in order.
            let objects = crate::par::map(&small[i..j], |c| -> Result<Vec<u8>> {
                let mut src = |cid: &Cid| got.get(cid).cloned().ok_or_else(|| kunai_core::Error::Invalid(format!("block {cid} not fetched")));
                pack::packed(ObjKind::Blob, &tree::read_file(&mut src, c)?)
            });
            for o in objects {
                self.pack.add_packed(&o?)?;
            }
            i = j;
        }
        for c in &large {
            self.large_file(c)?;
        }
        Ok(())
    }

    fn large_file(&mut self, c: &Child) -> Result<()> {
        let blocks = self.blocks.clone();
        let chunk = tree::CHUNK as u64;
        let n = c.entry.size.div_ceil(chunk) as usize;
        // The chunk lists, read once and kept for `read_file_with`.
        let lists: Mutex<HashMap<Cid, Vec<u8>>> = Mutex::new(HashMap::new());
        let fetch_list = |cid: &Cid| -> kunai_core::Result<Vec<u8>> {
            if let Some(b) = lists.lock().unwrap().get(cid) {
                return Ok(b.clone());
            }
            let b = blocks
                .block(cid)
                .map_err(|e| kunai_core::Error::Invalid(format!("{e:#}")))?
                .ok_or_else(|| kunai_core::Error::Invalid(format!("block {cid} is missing")))?;
            lists.lock().unwrap().insert(*cid, b.clone());
            Ok(b)
        };
        let leaves = tree::chunk_leaves(&mut |c: &Cid| fetch_list(c), &c.cid, c.entry.size, 0, n, tree::CHUNK, tree::FANOUT)?;
        let from = self.blocks.clone();
        let ahead = Ahead::these(&leaves, Arc::new(move |cid| from.block(cid)?.ok_or_else(|| anyhow!("block {cid} is missing on {}", from.describe()))));
        let mut src = |cid: &Cid| -> kunai_core::Result<Vec<u8>> {
            if let Some(b) = lists.lock().unwrap().get(cid) {
                return Ok(b.clone());
            }
            ahead.block(cid).map_err(blocks::core)
        };
        let mut obj = self.pack.object(ObjKind::Blob, c.entry.size)?;
        let mut werr = None;
        let r = tree::read_file_with(&mut src, c, &mut |bytes| {
            obj.write(bytes).map_err(|e| {
                werr = Some(e);
                kunai_core::Error::Invalid("writing the pack".into())
            })
        });
        if let Some(e) = werr {
            return Err(e);
        }
        r.with_context(|| format!("file {:?}", c.entry.name))?;
        obj.finish()?;
        let (n, bytes) = ahead.fetched();
        self.stats.blocks += n + lists.lock().unwrap().len();
        self.stats.bytes += bytes;
        Ok(())
    }

    /// The blob and tree of a single-file version; returns the tree ID.
    fn single_file(&mut self, root: &NodeKey, v: &Version, parent: Option<&Oid>) -> Result<Oid> {
        let content = self.blocks.block(&v.rec.content_cid()?)?.ok_or_else(|| anyhow!("version {}: content is missing", v.rec.n))?;
        self.stats.blocks += 1;
        self.stats.bytes += content.len() as u64;
        let opened = verify::open_version(&v.rec, root, &content)?;
        verify::check_single_file_git(&v.rec, &opened.meta, &opened.text, parent.map(std::slice::from_ref).unwrap_or_default())?;
        let blob = git::blob_id(&opened.text);
        if !self.db.has(&blob)? {
            self.pack.add(ObjKind::Blob, &opened.text)?;
            self.db.note(blob);
        }
        let name = git::single_file_name(&opened.meta);
        let body = git::tree_body(&[GitEntry { mode: git::MODE_FILE, name: name.as_bytes(), id: blob }]);
        let oid = git::oid_of("tree", &body);
        if !self.db.has(&oid)? {
            self.pack.add(ObjKind::Tree, &body)?;
            self.db.note(oid);
        }
        Ok(oid)
    }
}
