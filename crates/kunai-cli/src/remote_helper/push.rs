//! Push: every commit the pin does not have becomes a version, parents
//! first, and the names move with the last of them (docs/cli.md, "How it works").
//!
//! The commits go in pieces: some are checked, built, uploaded and
//! published, then the next. Until the last piece no name moves; what is
//! there so far is kept by the head record, so a push that was cut goes on
//! after it. Of a piece only the changed files and the directories above
//! them are built and sent. A commit's author, committer, extra headers and
//! message are stored as raw bytes, so its version has the commit's ID.
//!
//! When another push came first, the new names are read, this push's own
//! moves are made on them, and the versions are signed again with the next
//! numbers. A name that somebody else moved is refused, as git would.

use crate::blocks::Ahead;
use crate::history::{Remembered, Walk, read_all};
use crate::pace::{self, Body, Patience};
use crate::pieces::{self, Both, Pieces};
use crate::remote_helper::Options;
use crate::remote_helper::fetch::Session;
use crate::remote_helper::gitdb::{Blob, GitDb, Spool};
use crate::remote_helper::remote::{Blocks, InstanceBlocks, Once, Src};
use crate::repo::{Least, Summary};
use anyhow::{Context, Result, anyhow, bail};
use kunai_core::build::{self, Made, Parent};
use kunai_core::cids::Cid;
use kunai_core::fetch::Source;
use kunai_core::git::{self, Oid, hex, parse_oid};
use kunai_core::keys::Seed;
use kunai_core::names::{BRANCHES, Names, Ref, TAGS, check_ref, tag_target};
use kunai_core::records::{Finding, Meta};
use kunai_core::tree::{self, Block, Change, Child, Fetch, PathKeys};
use kunai_core::verify::PinState;
use kunai_core::wire::{BatchBody, BatchVersion, MAX_HAVE};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Write as _;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;

mod difference;
mod plan;
mod secrets;
mod send;

pub use difference::*;
pub use plan::*;
use secrets::*;
use send::*;

/// What became of one name.
pub type Pushed = std::result::Result<(), String>;

/// Commits built and published together, at most.
const PIECE_COMMITS: usize = 1000;
/// A piece closes at this many bytes of blocks in memory.
const PIECE_BYTES: usize = 64 << 20;
/// How often a push that others get ahead of is made again.
const TRIES: usize = 60;

fn short(o: &Oid) -> String {
    hex(o)[..12].to_string()
}

fn shown(name: &str) -> String {
    kunai_core::util::shown(name)
}

/// A commit checked and built, or a tree that a name leads to.
struct Built {
    /// The commit's ID. For a name of a tree or a blob: that object's.
    id: Oid,
    parents: Vec<Oid>,
    data: Data,
    summary: Summary,
    least: Least,
}

enum Data {
    Tree(build::Commit),
    /// The one file of a single-file pin.
    Text(Vec<u8>, Meta, Vec<Finding>),
}

/// A version the pin has or is about to have.
#[derive(Clone)]
struct Place {
    cid: Cid,
    epoch: u64,
    findings: Rc<Vec<Finding>>,
}

/// The pin changed while a push was built in a way that changes what has to
/// be built.
#[derive(Debug)]
struct Again(&'static str);
impl std::fmt::Display for Again {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Again {}

struct Pusher<'a> {
    s: &'a Session,
    dry_run: bool,
    atomic: bool,
    seed: Seed,
    index: u64,
    blocks: Arc<Once>,
    poster: Poster,
    usage: Value,
    db: GitDb,
    state: Option<PinState>,
    names: Names,
    /// Proofs that this push's heads name, and whether they were asked for.
    proofs: Vec<(Cid, Cid)>,
    proofs_named: bool,
    /// What the names were when git was told of them.
    then: Rc<HashMap<String, Oid>>,
    moves: Vec<Move>,
    refused: HashMap<String, String>,
    /// Commits whose version is known, by commit ID.
    places: HashMap<Oid, Place>,
    remembered: Remembered,
    /// Roots of the versions of this push, to build the next on.
    roots: HashMap<Oid, Child>,
    /// Directories of the piece before, which the next one starts from.
    dirs: Arc<HashMap<Cid, Vec<u8>>>,
    /// Files of the next commits, sealed ahead.
    ready: Ready,
    /// What this push published that nothing it published follows from.
    frontier: Vec<Cid>,
    /// Versions that got a child in this push.
    parents: HashSet<Cid>,
    published: usize,
    answer: Value,
}

/// Push these moves. Returns the names that were refused, and why.
fn send(s: &mut Session, opts: &Options, moves: Vec<Move>, db: GitDb) -> Result<HashMap<String, String>> {
    let (seed, index) = s.owner.clone().expect("checked before");
    let then: Rc<HashMap<String, Oid>> = Rc::new(match &s.listed {
        Some(l) => Names::of_owner(&seed, index, &l.state)?.refs.into_iter().map(|(n, r)| (n, r.id)).collect(),
        None => HashMap::new(),
    });
    let mut db = Some(db);
    for _ in 0..5 {
        let db = db.take().map_or_else(GitDb::open, Ok)?;
        let mut p = Pusher::open(s, opts, (&seed, index), moves.clone(), then.clone(), db)?;
        match p.run() {
            Ok(()) => {
                let refused = std::mem::take(&mut p.refused);
                p.remembered.save();
                if p.published > 0 || !p.answer.is_null() {
                    crate::account::changed(&p.s.base, &seed, index);
                }
                s.listed = None;
                return Ok(refused);
            }
            Err(e) if e.is::<Again>() => {
                p.remembered.save();
                p.s.note(&format!("{e} while this push was made: building again"));
            }
            Err(e) => {
                p.remembered.save();
                return Err(e);
            }
        }
    }
    bail!("the pin kept changing; push again")
}

impl<'a> Pusher<'a> {
    fn open(s: &'a Session, opts: &Options, (seed, index): (&Seed, u64), moves: Vec<Move>, then: Rc<HashMap<String, Oid>>, db: GitDb) -> Result<Self> {
        // Pushes go to the instance even when reads come from a gateway.
        let blocks = Arc::new(Once::new(Arc::new(InstanceBlocks::new(&s.base))));
        let poster = Poster::new(&s.base);
        let usage = usage(&poster, seed, index, &s.base)?;
        let mut p = Pusher {
            s,
            dry_run: opts.dry_run,
            atomic: opts.atomic,
            seed: seed.clone(),
            index,
            blocks,
            poster,
            usage,
            db,
            state: None,
            names: Names { plain: crate::plain_wanted(), forked: s.forked.clone(), ..Names::default() },
            proofs: vec![],
            proofs_named: false,
            then,
            moves,
            refused: HashMap::new(),
            places: HashMap::new(),
            remembered: Remembered::open(&s.pin),
            roots: HashMap::new(),
            dirs: Default::default(),
            ready: Ready::new(),
            frontier: vec![],
            parents: HashSet::new(),
            published: 0,
            answer: Value::Null,
        };
        p.read_head()?;
        Ok(p)
    }

    fn src(&self) -> Src<'_> {
        Src { blocks: &*self.blocks, fresh: self.s.fresh.clone() }
    }

    fn read_head(&mut self) -> Result<()> {
        if self.blocks.ipns(&self.s.pin)?.is_none() {
            return Ok(());
        }
        let state = kunai_core::fetch::latest(&self.src(), &self.s.pin, crate::now()).map_err(|e| anyhow!("{e}"))?.0;
        self.names = Names::of_owner(&self.seed, self.index, &state)?;
        self.state = Some(state);
        if !self.dry_run && !self.proofs_named {
            self.proofs_named = true;
            let new = crate::stamp::gather(&crate::Instance::new(&self.s.base), &self.seed, self.index, &self.names);
            self.proofs = new;
        }
        self.names.add_proofs(&self.proofs);
        Ok(())
    }

    /// Refuse the moves that git's rules do not allow on the names there are
    /// now. (Git may have been told an older version for a name, when the one
    /// there was removed: a move is from that one then.)
    fn check_moves(&mut self) -> Result<()> {
        let mut left = vec![];
        for m in std::mem::take(&mut self.moves) {
            let at = self.names.refs.get(&m.name).map(|r| r.id);
            let same = at.as_ref() == self.then.get(&m.name);
            let default = self.names.default.as_deref() == Some(&*m.name);
            let why = if same { refuse(&mut self.db, &m, default)? } else { Some("fetch first: somebody else pushed to it since".to_string()) };
            match why {
                Some(w) => {
                    self.refused.insert(m.name.clone(), w);
                }
                None => left.push(m),
            }
        }
        self.moves = left;
        if self.atomic && !self.refused.is_empty() {
            self.moves.clear();
        }
        Ok(())
    }

    fn run(&mut self) -> Result<()> {
        self.check_moves()?;
        if self.moves.is_empty() {
            return Ok(());
        }
        let single = self.state.as_ref().is_some_and(|s| !s.record.is_tree());
        if single && let Some(m) = self.moves.iter().find(|m| self.names.default.as_ref() != Some(&m.name)) {
            bail!(
                "the pin {} holds a single file: it has one branch, {}, and takes no other name than that (refused: {})",
                self.s.pin,
                self.names.default.as_deref().map(|d| d.trim_start_matches(BRANCHES)).unwrap_or("main"),
                shown(&m.name)
            );
        }
        let new = self.new_commits()?;
        let mut linked = false;
        if self.state.is_none() {
            if let Some(l) = self.s.linking.filter(|l| l.yes() && !self.dry_run) {
                linked = l.link(&crate::Instance::new(&self.s.base), &self.seed, self.index)?;
                // The account's plan is the one that counts from here on.
                self.usage = usage(&self.poster, &self.seed, self.index, &self.s.base)?;
            }
            self.s.note(&format!("new pin {}: nobody else can open it until `kunai share {}/p/{}` makes a link", self.s.pin, self.s.base, self.s.pin));
        }
        let extra: Vec<(Oid, String)> =
            self.moves.iter().filter_map(|m| m.to.as_ref()).filter_map(|t| Some((t.end, t.what.clone()?))).collect::<BTreeMap<_, _>>().into_iter().collect();
        let count = new.len() + extra.len();
        if count > 0 {
            self.check_counts(count as u64)?;
        }
        if new.len() > PIECE_COMMITS {
            self.s.note(&format!("{} commits to publish, some at a time; a push that is cut goes on where it stopped", new.len()));
        }
        let mut stats = TreeStats::default();
        let (mut at, mut seen) = (0, 0);
        loop {
            let (mut piece, mut store) = (vec![], Store::default());
            while at < new.len() && piece.len() < PIECE_COMMITS && store.bytes < PIECE_BYTES {
                if !single && at == seen {
                    seen = (at + AHEAD).min(new.len());
                    self.seal_ahead(&new[at..seen])?;
                }
                let b = if single { self.build_text(&new[at])? } else { self.build_commit(&new[at], &mut store, &mut stats)? };
                piece.push(b);
                at += 1;
            }
            // Read again for the next piece: this is not kept for a history.
            stats = TreeStats::default();
            // Catch what the builder refuses (a version record over the
            // record cap) before anything of this piece is sent.
            let (seed, index, names, now) = (&self.seed, self.index, &self.names, crate::now());
            for refused in crate::par::map(&piece, |b| match &b.data {
                Data::Tree(c) => build::prepare_commit(seed, index, names, 1, &[], c, now).err().map(|e| anyhow!("commit {}: {e:#}", short(&b.id))),
                Data::Text(..) => None,
            }) {
                refused.map_or(Ok(()), Err)?;
            }
            let last = at == new.len();
            if last {
                for (id, what) in &extra {
                    piece.push(self.build_object(id, what, &mut store)?);
                }
            }
            self.upload(&piece, &store, last && self.published == 0)?;
            if self.dry_run {
                self.s.note(&format!("dry run: {count} version(s) to publish"));
                return Ok(());
            }
            self.publish(&piece, last)?;
            self.dirs = Arc::new(store.blocks.into_iter().filter(|(c, _)| c.codec() == kunai_core::cids::DAG_CBOR).collect());
            if last {
                break;
            }
            self.s.note(&format!("{at} of {} commits published", new.len()));
        }
        if self.s.linking.is_some() {
            crate::say_kept(self.answer["unclaimed"]["removed_after"].as_u64(), linked, &format!("{}/p/{}", self.s.base, self.s.pin));
        }
        Ok(())
    }

    /// The commits of this push that the pin does not have, parents first.
    fn new_commits(&mut self) -> Result<Vec<Oid>> {
        let wants: Vec<Oid> = self.moves.iter().filter_map(|m| m.to.as_ref()).filter(|t| t.what.is_none()).map(|t| t.end).collect();
        if wants.is_empty() {
            return Ok(vec![]);
        }
        let mut have: Vec<Oid> = vec![];
        let mut away: Vec<Cid> = vec![];
        for r in self.names.refs.values().filter(|r| r.what.is_none()) {
            let c = r.peeled()?;
            self.remembered.add(c, r.at);
            if self.db.has(&c)? { have.push(c) } else { away.push(r.at) }
        }
        // What unfinished pushes and force pushes left.
        let kept = self.names.kept.clone();
        let records = read_all(&*self.blocks, &kept);
        for k in kept {
            let Some(Some(bytes)) = records.get(&k) else { continue };
            let rec = kunai_core::verify::verify_version(&self.s.pin, &k, bytes)?;
            let c = self.commit_of(&rec)?;
            if self.db.has(&c)? {
                self.remembered.add(c, k);
                have.push(c);
            }
        }
        for w in &wants {
            // Kept from being taken for new when nothing names it any more.
            if let Some(c) = self.remembered.get(w)
                && !have.contains(w)
                && self.place_at(w, &c).is_ok()
            {
                have.push(*w);
            }
        }
        let mut new = rev_list(&mut self.db, &wants, &have)?;
        // Names whose commits this repository lacks: walk back from those
        // to what both have.
        if !new.is_empty() && !away.is_empty() {
            let blocks = self.blocks.clone();
            let mut walk = Walk::new(&*blocks, self.s.pin, false);
            walk.bring(&away);
            away.iter().try_for_each(|c| walk.from(*c))?;
            let mut more = false;
            while let Some((cid, rec)) = walk.step()? {
                let c = self.commit_of(&rec)?;
                self.remembered.add(c, cid);
                if self.db.has(&c)? {
                    have.push(c);
                    more = true;
                    continue;
                }
                for (p, _) in walk.parents(&rec)? {
                    walk.from(p)?;
                }
            }
            if more {
                new = rev_list(&mut self.db, &wants, &have)?;
            }
        }
        // Each parent is one of them, or a version the pin has.
        let all: HashSet<Oid> = new.iter().copied().collect();
        for c in &new {
            for p in self.read_commit(c)?.parents {
                if !all.contains(&p) && !self.places.contains_key(&p) {
                    self.find(&p, c)?;
                }
            }
        }
        for w in wants.iter().filter(|w| !all.contains(*w)) {
            if !self.places.contains_key(w) {
                self.find(w, w)?;
            }
        }
        Ok(new)
    }

    fn commit_of(&self, rec: &kunai_core::records::VersionRecord) -> Result<Oid> {
        Ok(kunai_core::verify::open_meta(rec, &self.seed.root_key(self.index, rec.enc.epoch))?.git.id20()?)
    }

    /// Read version `cid` and check that it is `commit`.
    fn place_at(&mut self, commit: &Oid, cid: &Cid) -> Result<()> {
        let rec = kunai_core::verify::verify_version(&self.s.pin, cid, &self.src().block(cid)?)?;
        if self.commit_of(&rec)? != *commit {
            bail!("version {cid} is another commit");
        }
        let findings = Rc::new(build::found_before(&self.seed, self.index, &rec));
        self.places.insert(*commit, Place { cid: *cid, epoch: rec.enc.epoch, findings });
        Ok(())
    }

    /// The version that `commit` is on the pin, for `child` to name.
    fn find(&mut self, commit: &Oid, child: &Oid) -> Result<()> {
        if let Some(cid) = self.remembered.get(commit) {
            if self.place_at(commit, &cid).is_ok() {
                return Ok(());
            }
            self.remembered.forget(commit);
        }
        // Nothing remembered: read the history once and remember all of it.
        let blocks = self.blocks.clone();
        let mut walk = Walk::new(&*blocks, self.s.pin, false);
        let starts: Vec<Cid> = self.names.refs.values().filter(|r| r.what.is_none()).map(|r| r.at).chain(self.names.kept.iter().copied()).collect();
        walk.bring(&starts);
        starts.into_iter().try_for_each(|c| walk.from(c))?;
        while let Some((cid, rec)) = walk.step()? {
            self.remembered.add(self.commit_of(&rec)?, cid);
            for (p, _) in walk.parents(&rec)? {
                walk.from(p)?;
            }
        }
        match self.remembered.get(commit) {
            Some(cid) => self.place_at(commit, &cid),
            None => bail!(
                "commit {} is missing from this repository, and the pin does not have it: {} builds on it (a shallow clone cannot push past its boundary)",
                short(commit),
                short(child)
            ),
        }
    }

    fn read_commit(&mut self, id: &Oid) -> Result<git::Commit> {
        let (_, body) = self.db.read(id)?.ok_or_else(|| anyhow!("commit {} is missing from this repository", short(id)))?;
        git::parse_commit(&body).map_err(|e| anyhow!("commit {}: {e}", short(id)))
    }

    /// Say at once what the plan would refuse at the end.
    fn check_counts(&self, more: u64) -> Result<()> {
        if let (Some(max), Some(had)) = (self.usage["limits"]["versions_per_pin"].as_u64(), self.usage["usage"]["versions"].as_u64())
            && had + more > max
        {
            bail!(
                "this pin has {had} versions and the push adds {more}; the {} plan allows {max} per pin (kunai rule: the instance's plan limits)",
                self.usage["plan"].as_str().unwrap_or("?")
            );
        }
        Ok(())
    }

    /// The root to build a commit on whose first parent is `parent`, under
    /// the keys the pin has now, and the git tree it stands for.
    fn base(&mut self, parent: Option<&Oid>, store: &mut Store) -> Result<(Child, Option<Oid>)> {
        if let Some(p) = parent {
            if let Some(r) = self.roots.get(p).or_else(|| store.raised.get(p)) {
                return Ok((r.clone(), Some(r.entry.oid())));
            }
            let at = self.places.get(p).expect("found before").cid;
            let rec = kunai_core::verify::verify_version(&self.s.pin, &at, &self.src().block(&at)?)?;
            let tree = rec.tree.ok_or_else(|| anyhow!("version {} is not a repository", rec.n))?;
            // The content of a removed version is gone; then all is built.
            if self.blocks.block(&tree)?.is_some() && self.db.has(p)? {
                let mut src = |c: &Cid| self.src().block(c);
                let root = crate::repo::root_child(&mut src, &tree, &self.seed.root_key(self.index, rec.enc.epoch))?;
                if root.entry.oid() != self.read_commit(p)?.tree {
                    bail!("version {} does not match its commit {} (its tree differs)", rec.n, short(p));
                }
                let get = super::remote::getter(self.blocks.clone());
                let ahead = if rec.enc.epoch < self.names.epoch { Ahead::below(&[tree], get.clone()) } else { Ahead::these(&[], get.clone()) };
                let mut io = crate::rekey::Again::new(ahead, get);
                let raised = kunai_core::rekey::raise(&self.seed, self.index, &self.names, &root, &mut io)?;
                let (blocks, pieces) = io.done();
                store.add(blocks);
                store.large.extend(pieces);
                let oid = raised.entry.oid();
                store.raised.insert(*p, raised.clone());
                return Ok((raised, Some(oid)));
            }
        }
        let (c, b) = tree::build_dir("", vec![], &self.root_key())?;
        store.add(b);
        Ok((c, None))
    }

    fn root_key(&self) -> kunai_core::keys::NodeKey {
        self.seed.root_key(self.index, self.names.epoch).squeezing(!self.names.plain)
    }

    fn floors(&self) -> tree::Floors {
        tree::Floors(self.names.rekeyed.iter().map(|r| (r.path.clone(), r.epoch)).collect())
    }

    /// Build the tree of git tree `want` on `base`.
    fn build_tree(&mut self, base: (Child, Option<Oid>), want: Oid, store: &mut Store, secrets: &mut Secrets) -> Result<(Child, Least)> {
        let (base, base_tree) = base;
        let floors = self.floors();
        let (mut changes, mut fresh) = (vec![], HashMap::new());
        let (from, dirs) = (self.blocks.clone(), self.dirs.clone());
        let mut src = |cid: &Cid| match store.blocks.get(cid) {
            Some(b) => Ok(b.clone()),
            None => match dirs.get(cid) {
                Some(b) => Ok(b.clone()),
                None => Src { blocks: &*from, fresh: None }.block(cid),
            },
        };
        let mut keys = PathKeys::new(&base).starting_at(floors.clone());
        let mut found = Found {
            src: &mut src,
            keys: &mut keys,
            changes: &mut changes,
            blocks: &mut fresh,
            pieces: &mut store.large,
            least: Least::default(),
            spool: &mut store.spool,
            secrets,
            ready: &self.ready,
        };
        diff(&mut self.db, base_tree, want, "", &mut found)?;
        let least = found.least;
        let (root, new) = tree::apply_with(&mut src, &base, &floors, changes)?;
        store.add(fresh);
        store.add(new);
        if root.entry.oid() != want {
            bail!(
                "kunai cannot store its tree exactly (git tree {}, kunai would make {}). kunai stores files \
                 (100644, 100755), symlinks, submodules and non-empty directories, with names in Unicode NFC that differ in more than case \
                 (kunai rule: trees must round-trip)",
                short(&want),
                short(&root.entry.oid())
            );
        }
        Ok((root, least))
    }

    /// Read what these commits change, and seal the files on all threads: a
    /// history has a few files in each commit, and one commit is built on the
    /// other. A guess, from git's trees alone: [`diff`] uses a file only for
    /// the path, bytes, mode and key it was sealed for, and makes the rest.
    fn seal_ahead(&mut self, commits: &[Oid]) -> Result<()> {
        self.ready.clear();
        let mut kept = self.db.read_many(commits)?;
        let mut pairs = vec![];
        let read: Vec<(Oid, Option<Oid>)> =
            commits.iter().filter_map(|c| git::parse_commit(&kept.get(c)?.1).ok()).map(|c| (c.tree, c.parents.first().copied())).collect();
        let before: Vec<Oid> = read.iter().filter_map(|(_, p)| *p).filter(|p| !kept.contains_key(p)).collect::<BTreeSet<_>>().into_iter().collect();
        kept.extend(self.db.read_many(&before)?);
        for (tree, parent) in read {
            let old = parent.and_then(|p| git::parse_commit(&kept.get(&p)?.1).ok()).map(|c| c.tree);
            pairs.push((old, tree, String::new()));
        }
        let (mut done, mut files) = (HashSet::new(), vec![]);
        while !pairs.is_empty() {
            let ask: BTreeSet<Oid> = pairs.iter().flat_map(|(a, b, _)| a.iter().chain([b])).filter(|o| !kept.contains_key(*o)).copied().collect();
            kept.extend(self.db.read_many(&ask.into_iter().collect::<Vec<_>>())?);
            let mut below = vec![];
            for (old, new, prefix) in pairs {
                if old == Some(new) || !done.insert((old, new, prefix.clone())) {
                    continue;
                }
                let entries = |o: Oid| kept.get(&o).filter(|t| t.0 == "tree").and_then(|t| parse_tree(&t.1).ok()).unwrap_or_default();
                let was: HashMap<Vec<u8>, (String, Oid)> = old.map(entries).unwrap_or_default().into_iter().map(|e| (e.name, (e.mode, e.oid))).collect();
                for e in entries(new) {
                    let before = was.get(&e.name);
                    let Ok(name) = String::from_utf8(e.name) else { continue };
                    if before.is_some_and(|(m, o)| *m == e.mode && *o == e.oid) {
                        continue;
                    }
                    match git::plain_mode(&e.mode) {
                        "40000" => {
                            let old = before.filter(|(m, _)| git::plain_mode(m) == "40000").map(|(_, o)| *o);
                            below.push((old, e.oid, format!("{prefix}{name}/")));
                        }
                        "100644" | "100755" => files.push((format!("{prefix}{name}"), e.oid, e.mode)),
                        _ => {}
                    }
                }
            }
            pairs = below;
        }
        self.db.keep(kept);
        // Each once, as many as may be in memory. The others are made in turn.
        let mut once = HashSet::new();
        files.retain(|f| once.insert(f.clone()));
        let sizes = self.db.look_up(&files.iter().map(|f| f.1).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>())?;
        let mut bytes = 0;
        files.retain(|f| {
            let n = sizes.get(&f.1).copied().unwrap_or(u64::MAX);
            let fits = n <= pieces::SMALL && bytes + n <= AHEAD_BYTES;
            bytes += if fits { n } else { 0 };
            fits
        });
        let blobs = self.db.read_many(&files.iter().map(|f| f.1).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>())?;
        let (root, floors) = (self.root_key(), self.floors());
        let sealed = crate::par::map(&files, |(path, id, mode)| {
            let data = &blobs.get(id).filter(|b| b.0 == "blob")?.1;
            let (mut key, mut at) = (root.clone(), String::new());
            for part in path.split('/') {
                at = tree::join(&at, part);
                key = key.child(part, floors.at(&at));
            }
            let (child, blocks) = tree::build_file(path.rsplit('/').next()?, data, mode == "100755", &key).ok()?;
            Some(Sealed { child, blocks, found: build::findings(path, &kunai_core::scan::scan_bytes(data)) })
        });
        self.ready = files.into_iter().zip(sealed).filter_map(|(f, s)| Some((f, s?))).collect();
        Ok(())
    }

    fn build_commit(&mut self, id: &Oid, store: &mut Store, stats: &mut TreeStats) -> Result<Built> {
        let c = self.read_commit(id)?;
        let r = (|| {
            let mut secrets = Secrets::default();
            let base = self.base(c.parents.first(), store)?;
            let (root, least) = self.build_tree(base, c.tree, store, &mut secrets)?;
            self.roots.insert(*id, root.clone());
            let commit = build::Commit { root, title: title_of(&c.fields.message), fields: c.fields.clone(), findings: secrets.report(id) };
            Ok(Built { id: *id, parents: c.parents.clone(), data: Data::Tree(commit), summary: stats.of(&mut self.db, &c.tree)?, least })
        })();
        r.map_err(|e: anyhow::Error| anyhow!("commit {}: {e:#}", short(id)))
    }

    /// The version for a name that leads to a tree or a blob: it holds that
    /// tree, or the one file `blob`.
    fn build_object(&mut self, id: &Oid, what: &str, store: &mut Store) -> Result<Built> {
        let want = match what {
            "tree" => *id,
            _ => {
                let entry = git::GitEntry { mode: git::MODE_FILE, name: b"blob", id: *id };
                let body = git::tree_body(&[entry]);
                let tree = git::oid_of("tree", &body);
                self.db.lend(tree, body);
                tree
            }
        };
        let mut secrets = Secrets::default();
        let (base, _) = self.base(None, store)?;
        let (root, least) = self.build_tree((base, None), want, store, &mut secrets)?;
        let mut stats = TreeStats::default();
        let summary = stats.of(&mut self.db, &want)?;
        let fields = git::Fields { author: b"kunai <kunai> 0 +0000".to_vec(), committer: b"kunai <kunai> 0 +0000".to_vec(), headers: vec![], message: vec![] };
        let commit = build::Commit { root, title: None, fields, findings: secrets.report(id) };
        Ok(Built { id: *id, parents: vec![], data: Data::Tree(commit), summary, least })
    }

    /// A commit for a single-file pin: it must hold exactly the pin's one
    /// file, `pin.<ext>`, mode 100644, whose bytes become the version's text.
    /// Title, media type and language stay as they are.
    fn build_text(&mut self, id: &Oid) -> Result<Built> {
        let state = self.state.as_ref().expect("a pin that exists");
        let mut meta = kunai_core::verify::open_meta(&state.record, &self.seed.root_key(self.index, state.record.enc.epoch))?;
        let name = git::single_file_name(&meta);
        let c = self.read_commit(id)?;
        let entries = read_tree(&mut self.db, &c.tree)?;
        let one = match entries.as_slice() {
            [e] if e.mode == "100644" && e.name == name.as_bytes() => e.oid,
            _ => bail!(
                "commit {}: the pin {} holds a single file, so each pushed commit must hold exactly one file, {name}, \
                 mode 100644 (kunai rule: a single-file pin stays one file; publish a repository pin for more)",
                short(id),
                self.s.pin
            ),
        };
        let (_, text) = self.db.read(&one)?.ok_or_else(|| anyhow!("blob {} is missing", short(&one)))?;
        meta.git = git::unstamped();
        meta.git.author = Some(c.fields.author.clone());
        meta.git.committer = Some(c.fields.committer.clone());
        meta.git.headers = Some(c.fields.headers.clone());
        meta.git.message = Some(c.fields.message.clone());
        if git::single_file_tree(&meta, &text) != c.tree {
            bail!("commit {}: its tree is not the pin's single-file tree", short(id));
        }
        let found = build::findings("", &kunai_core::scan::scan(&String::from_utf8_lossy(&text)));
        warn(&found, &name, id);
        let (_, content) = build::prepare_commit_text(&self.seed, self.index, &self.root_key(), &self.names, 1, &[], &text, &meta, &found, crate::now())
            .map_err(|e| anyhow!("commit {}: {e}", short(id)))?;
        let n = text.len() as u64;
        let mut least = Least::default();
        least.add(&[(kunai_core::cids::raw_cid(&content), content)], &Pieces::new());
        Ok(Built { id: *id, parents: c.parents, data: Data::Text(text, meta, found), summary: Summary { files: 1, bytes: n, largest: n }, least })
    }

    /// Send what the pin lacks of a piece, once its plan was checked.
    fn upload(&mut self, piece: &[Built], store: &Store, whole: bool) -> Result<()> {
        if piece.is_empty() {
            return Ok(());
        }
        let stock = Both(&store.blocks, &store.large);
        // Pieces in the order they lie on the disk.
        let mut later: Vec<(&Cid, u64)> = store.large.iter().filter(|(c, _)| !store.blocks.contains_key(c)).map(|(c, p)| (c, p.at())).collect();
        later.sort_by_key(|(_, at)| *at);
        let candidates: Vec<Cid> = store.blocks.keys().chain(later.into_iter().map(|(c, _)| c)).copied().collect();
        let mut need = vec![];
        for chunk in candidates.chunks(MAX_HAVE) {
            let v = self.poster.ask("/api/v1/have", &mut || Ok(build::prepare_have(&self.seed, self.index, &self.s.base, chunk, crate::now())?.encode()))?;
            let set: HashSet<&str> = ["held", "staged"].iter().flat_map(|k| v[*k].as_array().into_iter().flatten()).filter_map(Value::as_str).collect();
            need.extend(chunk.iter().filter(|c| !set.contains(&*c.to_string())).copied());
        }
        let texts: u64 = piece.iter().map(|b| if let Data::Text(..) = &b.data { b.least.bytes } else { 0 }).sum();
        let adding = crate::repo::total(&need, &stock) + texts;
        for b in piece {
            crate::repo::precheck(&self.usage, b.summary.files, &b.least, adding)
                .map_err(|e| anyhow!("commit {}: {e} (kunai rule: the instance's plan limits)", short(&b.id)))?;
        }
        if self.dry_run {
            return Ok(());
        }
        if whole {
            self.s.note(&format!("{} version(s): sending {} block(s), {}", piece.len(), need.len(), crate::repo::human(adding)));
        }
        let show: crate::repo::Progress = if self.s.progress { &crate::repo::show_progress } else { &|_, _, _, _| {} };
        let files = piece.iter().map(|b| b.summary.files).max().unwrap_or(0);
        let least = piece.iter().fold(Least::default(), |a, d| Least { bytes: a.bytes.max(d.least.bytes), largest: a.largest.max(d.least.largest) });
        crate::repo::stage_all(&crate::repo::Declaring { to: &self.poster, files, least }, &self.seed, self.index, &need, &stock, &self.usage, show)?;
        if let Some(b) = self.usage["usage"]["bytes"].as_u64() {
            self.usage["usage"]["bytes"] = (b + adding).into();
        }
        Ok(())
    }

    /// Publish a piece, in as many requests as the instance wants; the names
    /// move with the last one of the last piece.
    fn publish(&mut self, piece: &[Built], last: bool) -> Result<()> {
        let at_once = self.usage["transfer"]["batch_versions"].as_u64().unwrap_or(1).max(1) as usize;
        let mut rest = piece;
        loop {
            let mut count = rest.len().min(at_once);
            // Records and single-file contents have a size; stay under the cap.
            let size = |b: &Built| match &b.data {
                Data::Tree(c) => c.fields.message.len() + c.fields.headers.len() + 6 * 1024,
                Data::Text(t, ..) => t.len() + 8 * 1024,
            };
            let mut bytes = 0;
            for (i, b) in rest.iter().enumerate().take(count) {
                bytes += size(b);
                if i > 0 && bytes > kunai_core::wire::MAX_BATCH_BODY - 2 * kunai_core::MAX_HEAD {
                    count = i;
                    break;
                }
            }
            let (some, more) = rest.split_at(count);
            self.request(some, last && more.is_empty())?;
            rest = more;
            if rest.is_empty() {
                return Ok(());
            }
        }
    }

    /// One publish, made again on a newer head as often as others come first.
    fn request(&mut self, some: &[Built], last: bool) -> Result<()> {
        for t in 0..TRIES {
            let mut names = self.names.clone();
            let now = crate::now();
            let mut made: Vec<Made> = vec![];
            let mut here: HashMap<Oid, Place> = HashMap::new();
            let mut frontier = self.frontier.clone();
            let mut parents_now = vec![];
            let mut body = vec![];
            for b in some {
                let ps: Vec<(Oid, Place)> = b
                    .parents
                    .iter()
                    .map(|p| Ok((*p, here.get(p).or_else(|| self.places.get(p)).cloned().ok_or_else(|| anyhow!("commit {} was not published", short(p)))?)))
                    .collect::<Result<_>>()?;
                let parents: Vec<Parent> = ps.iter().map(|(id, p)| Parent { cid: p.cid, id: *id, epoch: p.epoch, findings: &p.findings }).collect();
                names.last += 1;
                let (m, content) = match &b.data {
                    Data::Tree(c) => (build::prepare_commit(&self.seed, self.index, &names, names.last, &parents, c, now)?, None),
                    Data::Text(text, meta, found) => {
                        let (m, content) = build::prepare_commit_text(
                            &self.seed,
                            self.index,
                            &self.seed.root_key(self.index, names.epoch).squeezing(!names.plain),
                            &names,
                            names.last,
                            &parents,
                            text,
                            meta,
                            found,
                            now,
                        )?;
                        (m, Some(content))
                    }
                };
                frontier.retain(|f| !parents.iter().any(|p| p.cid == *f));
                frontier.push(m.cid);
                parents_now.extend(parents.iter().map(|p| p.cid));
                body.push(BatchVersion { content, version: m.bytes.clone() });
                here.insert(b.id, Place { cid: m.cid, epoch: names.epoch, findings: Rc::new(m.findings.clone()) });
                made.push(m);
            }
            let followed = |k: &Cid| parents_now.contains(k) || self.parents.contains(k);
            names.kept.retain(|k| !followed(k) && !self.frontier.contains(k));
            if last {
                self.apply(&mut names, &here)?;
                if self.moves.is_empty() && some.is_empty() {
                    return Ok(());
                }
            } else {
                frontier.iter().for_each(|f| names.keep(*f));
            }
            let fallback = match (made.last(), &self.state) {
                (Some(m), _) => m.cid,
                (None, Some(s)) => s.version,
                (None, None) => bail!("nothing to push"),
            };
            let (hcid, head, ipns, seq) = build::prepare_head(&self.seed, self.index, self.state.as_ref(), &names, fallback, now)?;
            let bytes = BatchBody { schema: kunai_core::SCHEMA, versions: body, head: head.clone(), ipns }.encode();
            match self.poster.send("/api/v1/publish/batch", &mut || Ok(bytes.clone().into()))? {
                Ok(v) => {
                    if let Some(f) = &self.s.fresh {
                        f.seen.record(&self.s.pin, seq);
                    }
                    let hd = kunai_core::verify::verify_head(&self.s.pin, &hcid, &head)?;
                    for (b, m) in some.iter().zip(&made) {
                        if self.s.progress && some.len() <= 20 {
                            eprintln!("kunai: version {} published: commit {}", m.n, short(&b.id));
                        }
                        self.remembered.add(b.id, m.cid);
                    }
                    self.places.extend(here);
                    self.parents.extend(parents_now);
                    self.frontier = frontier;
                    self.published += some.len();
                    self.names = names;
                    // Enough of a state for the next head.
                    let (version, record) = match made.iter().find(|m| m.cid == hd.head) {
                        Some(m) => (m.cid, kunai_core::verify::verify_version(&self.s.pin, &m.cid, &m.bytes)?),
                        None => (hd.head, kunai_core::verify::verify_version(&self.s.pin, &hd.head, &self.src().block(&hd.head)?)?),
                    };
                    self.state =
                        Some(PinState { pin: self.s.pin, seq, head_record: hcid, version, latest_n: record.n, record, schema: hd.schema, names: hd.names });
                    self.answer = v;
                    return Ok(());
                }
                Err(_) => {
                    // Somebody else came first. Their names, our moves.
                    if t > 2 {
                        std::thread::sleep(std::time::Duration::from_millis(
                            u64::from(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.subsec_micros() % 256) * (t as u64).min(8),
                        ));
                    }
                    let (epoch, rekeyed) = (self.names.epoch, self.names.rekeyed.clone());
                    self.read_head()?;
                    if (epoch, rekeyed) != (self.names.epoch, self.names.rekeyed.clone()) {
                        return Err(Again("the pin was re-keyed").into());
                    }
                    let left = self.moves.len();
                    self.check_moves()?;
                    if self.moves.len() < left {
                        // The versions of a name that is refused now are not
                        // sent for it, unless another name needs them too.
                        if self.moves.is_empty() {
                            return Ok(());
                        }
                        return Err(Again("another name was moved").into());
                    }
                }
            }
        }
        bail!("others kept pushing to this pin first; push again")
    }

    /// Make this push's moves on `names`.
    fn apply(&mut self, names: &mut Names, here: &HashMap<Oid, Place>) -> Result<()> {
        let mut left = vec![];
        for m in &self.moves {
            match &m.to {
                None => left.extend(names.refs.remove(&m.name)),
                Some(t) => {
                    let at = here.get(&t.end).or_else(|| self.places.get(&t.end)).ok_or_else(|| anyhow!("commit {} was not published", short(&t.end)))?;
                    let r = Ref { at: at.cid, id: t.id, tags: t.tags.clone(), what: t.what.clone() };
                    left.extend(names.refs.insert(m.name.clone(), r));
                }
            }
        }
        if names.default.is_none() {
            names.default = self.first_default(names)?;
        }
        // What a name has left stays, as a tip when nothing leads to it.
        for r in left {
            if !names.refs.values().any(|n| n.at == r.at) && !self.leads_to(names, &r)? {
                names.keep(r.at);
            }
        }
        let named: HashSet<Cid> = names.refs.values().map(|r| r.at).collect();
        names.kept.retain(|k| !named.contains(k));
        Ok(())
    }

    /// Whether a name still reaches what `r` pointed at, as far as this
    /// repository can tell. When it cannot, the answer is no, and the head
    /// keeps a tip it need not.
    fn leads_to(&mut self, names: &Names, r: &Ref) -> Result<bool> {
        let id = r.peeled()?;
        if r.what.is_some() || !self.db.has(&id)? {
            return Ok(false);
        }
        let mut tips = vec![];
        for n in names.refs.values().filter(|n| n.what.is_none()) {
            let c = n.peeled()?;
            if self.db.has(&c)? {
                tips.push(c);
            }
        }
        for t in &tips {
            if above(&mut self.db, &[*t], &id)?.is_some() {
                return Ok(true);
            }
        }
        Ok(rev_list(&mut self.db, &[id], &tips)?.is_empty())
    }

    /// The default branch of a pin that has none: `main` or `master` if it is
    /// there, else what HEAD names here, else the first branch.
    fn first_default(&self, names: &Names) -> Result<Option<String>> {
        let out = Command::new("git").args(["symbolic-ref", "--quiet", "HEAD"]).output().context("running git symbolic-ref")?;
        let head = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let mut tries = vec![format!("{BRANCHES}main"), format!("{BRANCHES}master"), head];
        tries.extend(names.branches().take(1).map(|(n, _)| format!("{BRANCHES}{n}")));
        Ok(tries.into_iter().find(|t| t.starts_with(BRANCHES) && names.refs.contains_key(t)))
    }
}

/// Commits that `wants` reach and `have` do not, parents first.
fn rev_list(db: &mut GitDb, wants: &[Oid], have: &[Oid]) -> Result<Vec<Oid>> {
    if let Some(base) = have.first()
        && have.iter().all(|h| h == base)
        && let Some(new) = above(db, wants, base)?
    {
        return Ok(new);
    }
    let mut child = Command::new("git")
        .args(["rev-list", "--topo-order", "--reverse", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .context("running git rev-list")?;
    let mut text: String = wants.iter().map(|o| hex(o) + "\n").collect();
    have.iter().for_each(|o| text.push_str(&format!("^{}\n", hex(o))));
    let mut stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || stdin.write_all(text.as_bytes()));
    let out = child.wait_with_output()?;
    let _ = writer.join();
    if !out.status.success() {
        bail!("git rev-list could not walk the commits to push");
    }
    Ok(String::from_utf8_lossy(&out.stdout).lines().filter_map(parse_oid).collect())
}

/// Commits whose files are sealed at once, and how many bytes of files.
const AHEAD: usize = 64;
const AHEAD_BYTES: u64 = 64 << 20;

/// The subject line of a commit message, as the version's title.
fn title_of(message: &[u8]) -> Option<String> {
    let line = message.split(|&b| b == b'\n').next().unwrap_or_default();
    let t: String = String::from_utf8_lossy(line).trim().chars().take(200).collect();
    (!t.is_empty()).then_some(t)
}
