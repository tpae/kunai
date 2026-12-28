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
use crate::history::{Remembered, Walk, read_all};
use crate::remote_helper::gitdb::GitDb;
use crate::remote_helper::pack::{self, FilePacks, Kind as ObjKind, PackWriter};
use crate::remote_helper::remote::{Blocks, Name, Once, Src, Streamed, Url};
use anyhow::{Context, Result, anyhow, bail};
use kunai_core::access::Access;
use kunai_core::cids::Cid;
use kunai_core::fetch::{self as kfetch, Which};
use kunai_core::git::{self, GitEntry, Oid};
use kunai_core::keys::{NodeKey, Seed};
use kunai_core::names::{self, MAIN, Names, Ref, TAGS};
use kunai_core::pinid::PinId;
use kunai_core::records::{Meta, VersionRecord};
use kunai_core::tree::{self, Child, Kind};
use kunai_core::verify::{self, PinState};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

/// Parallel block requests.
pub const CONCURRENCY: usize = 16;
/// Small files are fetched in batches of at most this many bytes.
const BATCH_BYTES: u64 = 64 << 20;

/// Versions whose trees and files are written together.
const TOGETHER: usize = 256;

/// One version as a commit.
#[derive(Clone, Debug)]
pub struct Version {
    pub cid: Cid,
    pub rec: VersionRecord,
    pub meta: Meta,
    pub commit: Oid,
}

/// Versions on their way to be written, with the parents of each commit, and
/// where their blocks are read.
type Part = (Arc<dyn Blocks>, Vec<(Version, Vec<Oid>)>);

/// What a walk found besides the versions it sent on.
struct Walked<'a> {
    known: Vec<(Oid, Cid)>,
    /// Names that lead to a tree or a blob.
    others: Vec<(&'a Line, VersionRecord)>,
    shallow: Vec<Oid>,
    deeper: Vec<Oid>,
    streamed: Streams,
}

/// Streams that are told no more versions once a walk ends, however it does:
/// who waits for a block of theirs waits until then.
struct Streams(Option<Arc<Streamed>>);

impl Streams {
    fn close(&self) {
        if let Some(s) = &self.0 {
            s.spool.close();
        }
    }
}

impl Drop for Streams {
    fn drop(&mut self) {
        self.close();
    }
}

/// One name as git is told of it.
#[derive(Clone, Debug)]
pub struct Line {
    pub name: String,
    /// The object git has for it, and the tag objects from there.
    pub to: Ref,
}

/// What `list` found: the pin's verified state and what it calls what.
pub struct Listed {
    pub state: PinState,
    /// Every name, for whoever has the pin's key; for a share link the one it shows.
    pub names: Vec<Line>,
    /// The name HEAD stands for.
    pub head: Option<String>,
}

impl Listed {
    pub fn line(&self, name: &str) -> Option<&Line> {
        self.names.iter().find(|l| l.name == name)
    }
}

/// What a fetch asks for beside names.
#[derive(Clone, Copy, Debug, Default)]
pub struct Depth {
    /// Commits from each name on, itself included.
    pub depth: Option<u64>,
    /// Counted from where the clone ends now.
    pub relative: bool,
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
    /// What a new pin is a fork of, for the first push to it.
    pub forked: Option<kunai_core::records::Origin>,
    /// Whether a first push links the pin. `None`: the caller sees to that,
    /// and says whether the pin is kept.
    pub linking: Option<crate::Linking>,
    /// Root keys by epoch.
    keys: Mutex<HashMap<u64, NodeKey>>,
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
        let blocks: Arc<dyn Blocks> = Arc::new(Once::new(blocks));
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
            forked: None,
            linking: Some(crate::Linking::of(None)),
            keys: Default::default(),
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

    pub(super) fn note(&self, msg: &str) {
        if self.progress {
            eprintln!("kunai: {msg}");
        }
    }

    fn access(&self) -> Result<&Access> {
        self.access.as_ref().ok_or_else(|| {
            anyhow!("{} If you made it, set KUNAI_SEED or keep its key file here; with a share link, clone kunai://<host>/s/<token>", crate::open::PRIVATE)
        })
    }

    /// The root key of a version's epoch. Making one from a seed takes longer
    /// than opening what it opens, so it is made once.
    fn key(&self, rec: &VersionRecord) -> Result<NodeKey> {
        let mut keys = self.keys.lock().unwrap();
        if let Some(k) = keys.get(&rec.enc.epoch).filter(|k| rec.pin == k.pin) {
            return Ok(k.clone());
        }
        let k = self.access()?.root_key(rec)?;
        keys.insert(rec.enc.epoch, k.clone());
        Ok(k)
    }

    fn version(&self, cid: Cid, rec: VersionRecord) -> Result<Version> {
        let key = match self.key(&rec) {
            Err(_) if self.shared => {
                bail!("the pin was locked with a new key after version {}, and this link opens only what came later: git needs the whole history", rec.n)
            }
            k => k?,
        };
        let meta = verify::open_meta(&rec, &key)?;
        let commit = meta.git.id20()?;
        Ok(Version { cid, rec, meta, commit })
    }

    /// The pin's verified names, or `None` if the source has no such pin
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
            self.listed = Some(self.look()?);
        }
        Ok(self.listed.as_ref())
    }

    fn look(&self) -> Result<Listed> {
        let src = self.src();
        let access = self.access()?;
        let at = kfetch::at(&src, &self.pin, self.which, crate::now()).map_err(|e| anyhow!("{e}"))?;
        let names = match access {
            Access::Owner { seed, index } => Names::of_owner(seed, *index, &at.state)?,
            Access::Shared(_) if matches!(self.which, Which::Version(_) | Which::Number(_)) => {
                let v = self.version(at.cid, at.version)?;
                Names { default: Some(MAIN.into()), refs: [(MAIN.to_string(), Ref::commit(v.cid, v.commit))].into(), ..Default::default() }
            }
            Access::Shared(s) => {
                let mut all = Names::open(&at.state, &s.key)?;
                let name = match &s.follow {
                    Some((_, name)) => Some(name.clone()),
                    None => all.default.clone(),
                };
                all.refs.retain(|n, _| Some(n) == name.as_ref());
                if all.refs.is_empty() {
                    bail!("{}", crate::open::DEAD_LINK);
                }
                all.default = name;
                all
            }
        };
        let gone = self.gone(&names)?;
        let mut out = vec![];
        for (name, to) in names.refs {
            if !gone.contains(&to.at) {
                out.push(Line { name, to });
                continue;
            }
            // A branch goes back to the newest version that is still stored.
            // Another name means the object it names, or nothing.
            if to.tags.is_empty() && to.what.is_none() && !name.starts_with(TAGS) {
                let mut walk = Walk::new(&*self.blocks, self.pin, true);
                let mut cur = walk.record(&to.at)?;
                while let Some((cid, rec)) = walk.parents(&cur)?.into_iter().next() {
                    self.note(&format!("version {} was removed by the author or the instance; skipping it", cur.n));
                    if walk.body(&rec)? {
                        let commit = self.version(cid, rec)?.commit;
                        out.push(Line { name, to: Ref::commit(cid, commit) });
                        break;
                    }
                    cur = rec;
                }
            } else {
                self.note(&format!("what {} names was removed by the author or the instance", kunai_core::util::shown(&name)));
            }
        }
        let head = names.default.filter(|d| out.iter().any(|l| l.name == *d));
        Ok(Listed { state: at.state, names: out, head })
    }

    /// The versions that names point at and whose content is gone. With more
    /// than a few names the instance is asked which to look at.
    fn gone(&self, names: &Names) -> Result<HashSet<Cid>> {
        let mut tips: HashSet<Cid> = names.refs.values().map(|r| r.at).collect();
        if tips.len() > 4
            && let Some(says) = self.blocks.gone(&self.pin)
        {
            tips.retain(|t| says.contains(t));
        }
        let tips: Vec<Cid> = tips.into_iter().collect();
        let records = read_all(&*self.blocks, &tips);
        let mut bodies: HashMap<Cid, Vec<Cid>> = HashMap::new();
        for t in &tips {
            let bytes = records.get(t).cloned().flatten().ok_or_else(|| anyhow!("version {t} is missing on {}", self.blocks.describe()))?;
            bodies.entry(verify::verify_version(&self.pin, t, &bytes)?.body_cid()).or_default().push(*t);
        }
        let there = read_all(&*self.blocks, &bodies.keys().copied().collect::<Vec<_>>());
        let mut out = HashSet::new();
        for (body, of) in bodies {
            // One that could not be read is not one that is gone.
            let b = match there.get(&body) {
                Some(b) => b.is_some(),
                None => self.blocks.block(&body)?.is_some(),
            };
            if !b {
                out.extend(of);
            }
        }
        Ok(out)
    }

    /// Fetch everything the names in `wants` need that git lacks. Returns the
    /// `.keep` file of the new pack, if one was written.
    pub fn fetch(&mut self, wants: &[(Oid, String)], depth: Depth) -> Result<Option<std::path::PathBuf>> {
        self.list()?;
        let listed = self.listed.take().ok_or_else(|| anyhow!("the pin {} does not exist", self.pin))?;
        let r = self.fetch_listed(&listed, wants, depth);
        self.listed = Some(listed);
        r
    }

    /// Streams to bring versions, `newest` the first of them, if that is how
    /// they are to come.
    fn streams(&self, newest: &Version) -> Result<Option<Arc<Streamed>>> {
        let mode = car::transfer()?;
        if mode == Transfer::PerBlock || (mode == Transfer::Auto && self.blocks.elsewhere()) {
            return Ok(None);
        }
        if mode == Transfer::Auto {
            // Streams of a very large version would keep it on disk twice.
            let cid = newest.rec.body_cid();
            let node = tree::open_node(&cid, &kunai_core::fetch::Source::block(&self.src(), &cid)?, &self.key(&newest.rec)?)?;
            if node.children.iter().map(|c| c.entry.size).fold(0, u64::saturating_add) > STREAM_MAX {
                return Ok(None);
            }
        }
        let spool = Spool::open(&self.blocks.car(), &pack::git_dir().join("objects"), mode == Transfer::Stream)?;
        Ok(Some(Arc::new(Streamed { spool, rest: self.blocks.clone() })))
    }

    fn fetch_listed(&mut self, listed: &Listed, wants: &[(Oid, String)], depth: Depth) -> Result<Option<std::path::PathBuf>> {
        self.access()?;
        let mut db = GitDb::open()?;
        let mut lines: Vec<&Line> = vec![];
        for (id, name) in wants {
            let l = listed.names.iter().find(|l| l.to.id == *id && (l.name == *name || name.is_empty()));
            let l = l.or_else(|| listed.names.iter().find(|l| l.to.id == *id));
            let l = l.ok_or_else(|| anyhow!("{} is not what {} names any more: fetch again", git::hex(id), kunai_core::util::shown(name)))?;
            if (depth.depth.is_some() || !db.has(&l.to.id)?) && !lines.iter().any(|o| o.name == l.name) {
                lines.push(l);
            }
        }
        if lines.is_empty() {
            return Ok(None);
        }
        let limit = depth.depth.map(|d| if depth.relative { d + 1 } else { d });
        let was_shallow: HashSet<Oid> = pack::shallow().into_iter().collect();

        // The objects are written while the walk goes on, some versions at a
        // time: what a version holds does not depend on those before it.
        std::thread::scope(|sc| {
            let (to, from) = mpsc::channel();
            let (to_files, some_files) = mpsc::sync_channel(8);
            let files = sc.spawn(|| write_files(some_files));
            let writer = sc.spawn(|| self.write(from, to_files));
            let walked = self.walk(&lines, limit, depth.relative, &was_shallow, db, to);
            // Who sends stops when who receives has: the last one's reason counts.
            let done = match (walked, writer.join().unwrap_or_else(|p| std::panic::resume_unwind(p))) {
                (Ok(walked), Ok(mut w)) => self.write_names(&lines, &walked, &mut w).map(|()| (walked, w.pack, w.stats)),
                (Err(e), Ok(_)) | (_, Err(e)) => Err(e),
            };
            let files = files.join().unwrap_or_else(|p| std::panic::resume_unwind(p))?;
            done.map(|(walked, main, stats)| (walked, main, stats, files))
        })
        .and_then(|(walked, main, stats, files)| self.finish(walked, main, stats, files))
    }

    /// Write the versions that come, until no more do.
    fn write(&self, from: mpsc::Receiver<Part>, files: mpsc::SyncSender<Files>) -> Result<Writer> {
        let mut w = Writer {
            blocks: self.blocks.clone(),
            db: GitDb::open()?,
            pack: PackWriter::create()?,
            seen: HashSet::new(),
            files: vec![],
            to_files: files,
            stats: Stats::default(),
        };
        for (blocks, some) in from {
            w.blocks = blocks;
            w.versions(&|r| self.key(r), &self.pin.to_string(), &some)?;
        }
        Ok(w)
    }

    /// Walk back over all parents to commits git has, to the depth asked
    /// for, or to a removed version. The last two make shallow commits.
    fn walk<'l>(
        &self,
        lines: &[&'l Line],
        limit: Option<u64>,
        relative: bool,
        was_shallow: &HashSet<Oid>,
        mut db: GitDb,
        to: mpsc::Sender<Part>,
    ) -> Result<Walked<'l>> {
        let mut versions: Vec<(Version, Vec<Oid>)> = vec![];
        let mut known: Vec<(Oid, Cid)> = vec![];
        let mut others: Vec<(&Line, VersionRecord)> = vec![];
        let (mut shallow, mut deeper) = (vec![], vec![]);
        // How deep each version is, by the shortest way; 0 while not counted.
        let mut deep: HashMap<Cid, u64> = HashMap::new();
        let blocks = self.blocks.clone();
        let clone = pack::nothing_here();
        let mut walk = Walk::new(&*blocks, self.pin, true);
        if clone && limit.is_none() {
            walk.far_ahead();
        }
        walk.bring(&lines.iter().map(|l| l.to.at).collect::<Vec<_>>());
        for l in lines {
            let peeled = l.to.peeled()?;
            if l.to.what.is_some() {
                others.push((*l, walk.record(&l.to.at)?));
                continue;
            }
            let v = self.version(l.to.at, walk.record(&l.to.at)?)?;
            if v.commit != peeled {
                bail!("{}: its version is another commit than the name says", kunai_core::util::shown(&l.name));
            }
            deep.insert(l.to.at, if limit.is_some() && !relative { 1 } else { 0 });
            walk.from(l.to.at)?;
        }
        // Blocks come while the walk goes on (D284).
        let (mut streamed, mut begun) = (Streams(None), false);
        // Into an empty repository: versions after each, and the first of all.
        let (mut after, mut first): (HashMap<Cid, Vec<Cid>>, Option<Cid>) = Default::default();
        let blocks_of = |s: &Streams| -> Arc<dyn Blocks> {
            match &s.0 {
                Some(s) => s.clone(),
                None => blocks.clone(),
            }
        };
        // Versions read ahead: opened, and their commits looked up, together.
        let mut opened: HashMap<Cid, Version> = HashMap::new();
        while let Some((cid, rec)) = walk.step()? {
            let news = walk.news();
            if !news.is_empty() {
                opened.retain(|_, v| v.rec.n <= rec.n);
                let some = crate::par::map(&news, |(c, r)| self.version(*c, r.clone()).ok());
                opened.extend(some.into_iter().flatten().map(|v| (v.cid, v)));
                let ask: Vec<Oid> = opened.values().map(|v| v.commit).filter(|c| !db.asked(c)).collect();
                db.look_up(&ask)?;
            }
            let v = match opened.remove(&cid) {
                Some(v) => v,
                None => self.version(cid, rec)?,
            };
            let mut at = deep.remove(&cid).unwrap_or(0);
            let have = db.has(&v.commit)?;
            if have && limit.is_none() {
                continue;
            }
            if at == 0 && limit.is_some() && was_shallow.contains(&v.commit) {
                at = 1;
            }
            // A share link made after a re-key opens no version before it:
            // the history starts there, and the version says what the commits
            // before it are.
            let before = v.meta.git.parent_ids()?.filter(|_| self.shared);
            let parents = match &before {
                Some(_) => vec![],
                None => {
                    let all = walk.parents(&v.rec)?;
                    for (c, r) in &all {
                        if !opened.contains_key(c) {
                            opened.insert(*c, self.version(*c, r.clone())?);
                        }
                    }
                    all.into_iter().map(|(c, r)| (c, r, opened[&c].commit)).collect()
                }
            };
            if before.is_some() {
                self.note(&format!("the pin was locked with a new key at version {}; history starts there (shallow)", v.rec.n));
            }
            let edge = !parents.is_empty() && at > 0 && Some(at) == limit;
            let mut cut = edge || before.is_some();
            let ids: Vec<Oid> = before.unwrap_or_else(|| parents.iter().map(|p| p.2).collect());
            if !cut {
                for (_, p, commit) in &parents {
                    if !db.has(commit)? && !walk.body(p)? {
                        self.note(&format!("version {} was removed by the author or the instance; history starts after it (shallow)", p.n));
                        cut = true;
                    }
                }
            }
            if cut {
                shallow.push(v.commit);
            } else {
                deeper.push(v.commit);
                let next = if at == 0 { 0 } else { at + 1 };
                for (p, ..) in &parents {
                    deep.entry(*p).and_modify(|d| *d = (*d).min(next)).or_insert(next);
                    walk.from(*p)?;
                }
            }
            if !have {
                if v.rec.is_tree() {
                    if !std::mem::replace(&mut begun, true) {
                        streamed.0 = self.streams(&v)?;
                    }
                    if let Some(s) = &streamed.0 {
                        let mut have = vec![];
                        if clone {
                            // Without what comes with a version after it, all
                            // of which were asked for before: so the newest
                            // are whole first, and can be written.
                            have = after.remove(&v.cid).unwrap_or_default();
                            have.extend(first.filter(|_| have.is_empty()));
                            first.get_or_insert(v.cid);
                            for (p, ..) in parents.iter().filter(|_| !cut) {
                                let of: &mut Vec<Cid> = after.entry(*p).or_default();
                                if of.len() < 4 {
                                    of.push(v.cid);
                                }
                            }
                        } else {
                            // Without what a version before it holds, when
                            // git has that one or it comes too.
                            for (c, id) in v.rec.all_parents().zip(&ids) {
                                if !cut || db.has(id)? {
                                    have.push(*c);
                                }
                            }
                        }
                        s.spool.push(car::Job { version: v.cid, body: v.rec.body_cid(), have });
                    }
                }
                known.push((v.commit, v.cid));
                versions.push((v, ids));
                if versions.len() >= TOGETHER && to.send((blocks_of(&streamed), std::mem::take(&mut versions))).is_err() {
                    bail!("the objects cannot be written");
                }
            }
        }
        self.note(&format!("fetching {} version(s)", known.len() + others.len()));
        streamed.close();
        let _ = to.send((blocks_of(&streamed), versions));
        Ok(Walked { known, others, shallow, deeper, streamed })
    }

    /// Write what names hold and no version does.
    fn write_names(&self, lines: &[&Line], walked: &Walked, w: &mut Writer) -> Result<()> {
        let access = self.access()?.clone();
        for (l, rec) in &walked.others {
            // A name for a tree or a blob: no commit is written.
            let (cid, key, id) = (rec.body_cid(), access.root_key(rec)?, l.to.peeled()?);
            let root = if l.to.what.as_deref() == Some("tree") {
                w.trees(&[(cid, key)])?[0]
            } else {
                // Only the file: the directory around it is kunai's.
                let bytes = w.blocks.block(&cid)?.ok_or_else(|| anyhow!("block {cid} is missing"))?;
                let node = tree::open_node(&cid, &bytes, &key)?;
                w.files.extend(node.children.into_iter().filter(|c| c.entry.git == id && matches!(c.entry.kind, Kind::File | Kind::Chunked)));
                id
            };
            w.files()?;
            if root != id || !w.db.has(&id)? {
                bail!("{}: its version holds another object than the name says", kunai_core::util::shown(&l.name));
            }
        }
        for l in lines {
            let mut id = l.to.id;
            for t in &l.to.tags {
                if !w.db.has(&id)? {
                    w.pack.add(ObjKind::Tag, t)?;
                    w.db.note(id);
                }
                id = names::tag_target(t)?.0;
            }
        }
        Ok(())
    }

    /// Give git everything.
    fn finish(&mut self, walked: Walked, main: PackWriter, stats: Stats, (files, more): (FilePacks, Stats)) -> Result<Option<std::path::PathBuf>> {
        self.stats = Stats { blocks: stats.blocks + more.blocks, bytes: stats.bytes + more.bytes, objects: main.count() + files.count() };
        let keep = files.finish(main)?;
        pack::set_shallow(&walked.shallow, &walked.deeper)?;
        if self.owner.is_some() {
            let mut known = Remembered::open(&self.pin);
            walked.known.iter().for_each(|(commit, cid)| known.add(*commit, *cid));
            known.save();
        }
        if let Some(r) = walked.streamed.0.as_ref().map(|s| s.spool.received()).filter(|r| r.blocks > 0) {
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

/// Files to write, and where their blocks are read.
type Files = (Arc<dyn Blocks>, Vec<Child>);

/// Writes trees, commits and tags, and sends the files on.
struct Writer {
    blocks: Arc<dyn Blocks>,
    db: GitDb,
    pack: PackWriter,
    /// Git IDs of directories and files already handled in this fetch.
    seen: HashSet<Oid>,
    /// Files git lacks, collected while walking the trees.
    files: Vec<Child>,
    to_files: mpsc::SyncSender<Files>,
    stats: Stats,
}

/// Writes the files that come, until no more do.
fn write_files(from: mpsc::Receiver<Files>) -> Result<(FilePacks, Stats)> {
    let mut w = FileWriter { blocks: None, pack: FilePacks::default(), stats: Stats::default() };
    for (blocks, files) in from {
        w.blocks = Some(blocks);
        w.files(files)?;
    }
    Ok((w.pack, w.stats))
}

struct FileWriter {
    blocks: Option<Arc<dyn Blocks>>,
    pack: FilePacks,
    stats: Stats,
}

struct Job {
    cid: Cid,
    key: NodeKey,
    /// The git ID and size the parent's entry claims (none for a root).
    expect: Option<(Oid, u64)>,
}

impl Stats {
    fn count(&mut self, m: &HashMap<Cid, Vec<u8>>) {
        self.blocks += m.len();
        self.bytes += m.values().map(|b| b.len() as u64).sum::<u64>();
    }
}

impl Writer {
    /// Write these versions: their trees, their commits and their files.
    fn versions(&mut self, key: &dyn Fn(&VersionRecord) -> Result<NodeKey>, pin: &str, versions: &[(Version, Vec<Oid>)]) -> Result<()> {
        // Trees of every repository version first, a level at a time across
        // versions; then their files.
        let roots: Vec<(Cid, NodeKey)> =
            versions.iter().filter(|(v, _)| v.rec.is_tree()).map(|(v, _)| Ok((v.rec.body_cid(), key(&v.rec)?))).collect::<Result<_>>()?;
        let mut trees = self.trees(&roots)?.into_iter();
        let mut commits: Vec<(Oid, Vec<u8>)> = vec![];
        for (v, parents) in versions {
            let tree = if v.rec.is_tree() { trees.next().expect("one root per repository version") } else { self.single_file(&key(&v.rec)?, v, parents)? };
            let f = git::fields(&v.meta, pin, v.rec.created);
            let body = git::commit_body(&tree, parents, &f.author, &f.committer, &f.headers, &f.message);
            if git::oid_of("commit", &body) != v.commit {
                bail!(
                    "version {}: its git commit ID {} does not match the commit built from its files ({}):\n{}",
                    v.rec.n,
                    git::hex(&v.commit),
                    git::hex(&git::oid_of("commit", &body)),
                    String::from_utf8_lossy(&body)
                );
            }
            commits.push((v.commit, body));
        }
        self.add(ObjKind::Commit, &commits)?;
        self.files()
    }

    /// Write those of these objects that git lacks: looked up in one go,
    /// compressed on all threads, written in order.
    fn add(&mut self, kind: ObjKind, objects: &[(Oid, Vec<u8>)]) -> Result<()> {
        let ask: Vec<Oid> = objects.iter().map(|(o, _)| *o).filter(|o| !self.db.asked(o)).collect();
        self.db.look_up(&ask)?;
        let mut new = vec![];
        for (id, body) in objects {
            // git says that it has the empty tree when it is not stored, and
            // `git fsck` then misses it: it is written, once.
            let empty = matches!(kind, ObjKind::Tree) && body.is_empty() && self.seen.insert(*id);
            if empty || !self.db.has(id)? {
                self.db.note(*id);
                new.push(body);
            }
        }
        for o in crate::par::map(&new, |b| pack::packed(kind, b)) {
            self.pack.add_packed(&o?)?;
        }
        Ok(())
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
            self.stats.count(&got);
            let mut next = vec![];
            let opened = crate::par::map(&level, |(_, job)| -> Result<(Vec<Child>, usize)> {
                let bytes = got.get(&job.cid).ok_or_else(|| anyhow!("block {} not fetched", job.cid))?;
                let node = tree::open_node(&job.cid, bytes, &job.key)?;
                let mut fetched = 0usize;
                let children = if node.is_index() {
                    let blocks = self.blocks.clone();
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
                    tree::list_dir(&mut src, &node)?
                } else {
                    node.children
                };
                Ok((children, fetched))
            });
            let opened = opened.into_iter().collect::<Result<Vec<_>>>()?;
            self.stats.bytes += opened.iter().map(|(_, n)| *n as u64).sum::<u64>();
            // Which of the objects this level names git has, asked in one go.
            let mut ask: Vec<Oid> = opened.iter().flat_map(|(cs, _)| cs).map(|c| c.entry.oid()).filter(|o| !self.db.asked(o)).collect();
            ask.sort_unstable();
            ask.dedup();
            self.db.look_up(&ask)?;
            let bodies = crate::par::map(&opened, |(children, _)| -> Result<(Oid, Vec<u8>)> {
                let entries: Vec<GitEntry> = children
                    .iter()
                    .map(|c| {
                        let mode = c.entry.git_mode().ok_or_else(|| anyhow!("a part inside a directory listing"))?;
                        Ok(GitEntry { mode, name: c.entry.name.as_bytes(), id: c.entry.oid() })
                    })
                    .collect::<Result<_>>()?;
                let body = git::tree_body(&entries);
                Ok((git::oid_of("tree", &body), body))
            });
            let bodies = bodies.into_iter().collect::<Result<Vec<_>>>()?;
            for (((root, job), (children, _)), (oid, _)) in level.iter().zip(&opened).zip(&bodies) {
                let size = children.iter().map(|c| c.entry.size).fold(0u64, u64::saturating_add);
                if let Some((want_oid, want_size)) = job.expect
                    && (want_oid != *oid || want_size != size)
                {
                    bail!("tree block {}: does not match the git tree ID or size its parent names", job.cid);
                }
                if let Some(i) = root {
                    root_oids[*i] = *oid;
                }
            }
            self.add(ObjKind::Tree, &bodies)?;
            for (children, _) in opened {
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

    /// Send on the collected files. What the other thread cannot write ends
    /// the fetch, so they count as written.
    fn files(&mut self) -> Result<()> {
        let files = std::mem::take(&mut self.files);
        files.iter().for_each(|c| self.db.note(c.entry.oid()));
        if !files.is_empty() {
            self.to_files.send((self.blocks.clone(), files)).map_err(|_| anyhow!("the files cannot be written"))?;
        }
        Ok(())
    }

    /// The blob and tree of a single-file version; returns the tree ID.
    fn single_file(&mut self, root: &NodeKey, v: &Version, parents: &[Oid]) -> Result<Oid> {
        let content = self.blocks.block(&v.rec.content_cid()?)?.ok_or_else(|| anyhow!("version {}: content is missing", v.rec.n))?;
        self.stats.blocks += 1;
        self.stats.bytes += content.len() as u64;
        let opened = verify::open_version(&v.rec, root, &content)?;
        verify::check_single_file_git(&v.rec, &opened.meta, &opened.text, parents)?;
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

impl FileWriter {
    /// Fetch and write every collected file: small ones in parallel
    /// batches, large ones streamed chunk by chunk.
    fn files(&mut self, files: Vec<Child>) -> Result<()> {
        let blocks = self.blocks.clone().expect("set before");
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
            let got = fetch_many(&*blocks, &cids)?;
            self.stats.count(&got);
            // Verified, opened and compressed in parallel; written in order.
            let objects = crate::par::map(&small[i..j], |c| -> Result<Vec<u8>> {
                let mut src = |cid: &Cid| got.get(cid).cloned().ok_or_else(|| kunai_core::Error::Invalid(format!("block {cid} not fetched")));
                pack::packed(ObjKind::Blob, &tree::read_file(&mut src, c)?)
            });
            for o in objects {
                self.pack.open()?.add_packed(&o?)?;
            }
            i = j;
        }
        for c in &large {
            self.large_file(&blocks, c)?;
        }
        Ok(())
    }

    fn large_file(&mut self, blocks: &Arc<dyn Blocks>, c: &Child) -> Result<()> {
        // The lists, read once and kept for `read_file_with`.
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
        let leaves: Vec<Cid> = tree::spans(&mut |c: &Cid| fetch_list(c), c, 0, c.entry.size)?.iter().map(|s| s.cid).collect();
        let ahead = Ahead::these(&leaves, super::remote::getter(blocks.clone()));
        let mut src = |cid: &Cid| -> kunai_core::Result<Vec<u8>> {
            if let Some(b) = lists.lock().unwrap().get(cid) {
                return Ok(b.clone());
            }
            ahead.block(cid).map_err(blocks::core)
        };
        let mut obj = self.pack.open()?.object(ObjKind::Blob, c.entry.size)?;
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
}
