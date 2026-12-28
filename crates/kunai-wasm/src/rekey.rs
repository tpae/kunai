//! Re-keying a path from the browser, and editing a file. The page fetches blocks and hands them
//! over; each piece of a file is opened, sealed again and let go of at once,
//! so a pin is never in memory whole. Everything is sealed by kunai-core, as
//! in the CLI.

use crate::outbox::Outbox;
use kunai_core::access::{self, Access};
use kunai_core::build::OnBranch;
use kunai_core::build::Prepared;
use kunai_core::car::{self, Links};
use kunai_core::cids::{self, Cid};
use kunai_core::edit::Edit;
use kunai_core::keys::{NodeKey, Seed};
use kunai_core::names::Names;
use kunai_core::records::VersionRecord;
use kunai_core::rekey::{self, Resealed};
use kunai_core::tree::{self, Block, Child, Kind, Resealing};
use kunai_core::verify::{self, PinState};
use kunai_core::{Error, Result};
use std::collections::{HashMap, VecDeque};
use wasm_bindgen::prelude::*;

const RAW: u64 = 0x55;

pub struct Job {
    seed: Seed,
    index: u64,
    state: PinState,
    /// The version that is sealed again: the latest, or that of `branch`.
    record: VersionRecord,
    /// The branch to bring up to the keys of now, instead of re-keying.
    branch: Option<(String, Names)>,
    /// A file's new text for that branch, on top of that.
    edit: Option<Commit>,
    path: String,
    root: Cid,
    /// Folders and the lists of large files' pieces.
    nodes: HashMap<Cid, Vec<u8>>,
    /// What to fetch next, in this order.
    queue: VecDeque<Cid>,
    asked: std::collections::HashSet<Cid>,
    /// Once every folder is here: the pieces, with both of their keys.
    pieces: Option<HashMap<Cid, (Kind, NodeKey, NodeKey)>>,
    done: HashMap<Cid, Cid>,
    /// The content of a pin that is one file.
    single: Option<Vec<u8>>,
    result: Option<Resealed>,
    raised: Option<Child>,
    out: Outbox,
}

/// An edit, and what the commit says of it.
struct Commit {
    edit: Edit,
    author: String,
    message: String,
    from_git: bool,
}

/// Collects the pieces that have to be sealed again.
struct Plan<'a> {
    nodes: &'a HashMap<Cid, Vec<u8>>,
    pieces: HashMap<Cid, (Kind, NodeKey, NodeKey)>,
    order: VecDeque<Cid>,
    missing: Option<Cid>,
}

fn held(nodes: &HashMap<Cid, Vec<u8>>, c: &Cid) -> Result<Vec<u8>> {
    nodes.get(c).cloned().ok_or_else(|| Error::Invalid(format!("block {c} not fetched yet")))
}

impl Resealing for Plan<'_> {
    fn block(&mut self, c: &Cid) -> Result<Vec<u8>> {
        held(self.nodes, c).inspect_err(|_| self.missing = Some(*c))
    }
    fn put(&mut self, _: Block) -> Result<()> {
        Ok(())
    }
    fn leaf(&mut self, old: &Child, key: &NodeKey, cid: &Cid) -> Result<Cid> {
        if self.pieces.insert(*cid, (old.entry.kind, old.key.clone(), key.clone())).is_none() {
            self.order.push_back(*cid);
        }
        Ok(*cid)
    }
}

/// Builds the folders above the pieces that were sealed.
struct Finish<'a> {
    nodes: &'a HashMap<Cid, Vec<u8>>,
    done: &'a HashMap<Cid, Cid>,
    out: &'a mut Outbox,
    /// The new folders, for an edit to go on from.
    made: HashMap<Cid, Vec<u8>>,
}

impl Resealing for Finish<'_> {
    fn block(&mut self, c: &Cid) -> Result<Vec<u8>> {
        held(self.nodes, c)
    }
    fn put(&mut self, b: Block) -> Result<()> {
        if !is_piece(&b.0) {
            self.made.insert(b.0, b.1.clone());
        }
        self.out.push(b);
        Ok(())
    }
    fn leaf(&mut self, _: &Child, _: &NodeKey, cid: &Cid) -> Result<Cid> {
        self.done.get(cid).copied().ok_or_else(|| Error::Invalid(format!("block {cid} not sealed yet")))
    }
}

impl Job {
    pub fn new(seed: Seed, index: u64, state: PinState, path: &str) -> Result<Job> {
        let path = tree::segments(path)?.join("/");
        if state.record.tree.is_none() && !path.is_empty() {
            return Err(Error::Invalid("this pin is a single file: re-key it whole".into()));
        }
        let root = state.record.body_cid();
        Ok(Job {
            record: state.record.clone(),
            branch: None,
            edit: None,
            raised: None,
            out: Outbox::new(&seed, index),
            seed,
            index,
            state,
            path,
            root,
            nodes: Default::default(),
            queue: [root].into(),
            asked: [root].into(),
            pieces: None,
            done: Default::default(),
            single: None,
            result: None,
        })
    }

    /// Bring the branch or tag `name`, which is at `record`, up to the keys
    /// the pin has now, as a link that follows it needs.
    pub fn catch_up(seed: Seed, index: u64, state: PinState, name: &str, cid: &Cid, record: VersionRecord) -> Result<Job> {
        let names = Names::of_owner(&seed, index, &state)?;
        if names.refs.get(name).map(|r| r.at) != Some(*cid) || record.tree.is_none() {
            return Err(Error::Invalid("the branch has moved".into()));
        }
        let mut job = Job::new(seed, index, state, "")?;
        job.root = record.body_cid();
        job.queue = [job.root].into();
        job.asked = [job.root].into();
        job.record = record;
        job.branch = Some((name.into(), names));
        Ok(job)
    }

    /// One file's new text on the branch `name`, which is at `record`, in one
    /// version: also when that has to bring the branch up to the keys of now.
    fn edit(seed: Seed, index: u64, state: PinState, name: &str, cid: &Cid, record: VersionRecord, commit: Commit) -> Result<Job> {
        if !name.starts_with(kunai_core::names::BRANCHES) {
            return Err(Error::Invalid("a tag stays as it is".into()));
        }
        let mut job = Job::catch_up(seed, index, state, name, cid, record)?;
        job.edit = Some(commit);
        Ok(job)
    }

    /// The paths that are sealed again, whole.
    fn paths(&self) -> Vec<&str> {
        match &self.branch {
            Some((_, n)) if self.record.enc.epoch == n.epoch => n.rekeyed.iter().map(|r| r.path.as_str()).collect(),
            Some(_) => vec![""],
            None => vec![&self.path],
        }
    }

    /// Seal the tree again, or as much of that as `io` does.
    fn run(&self, top: &Child, io: &mut dyn Resealing) -> Result<(Option<Resealed>, Option<Child>)> {
        Ok(match &self.branch {
            Some((_, names)) => (None, Some(rekey::raise(&self.seed, self.index, names, top, io)?)),
            None => (Some(rekey::reseal_with(&self.seed, self.index, &self.state, top, &self.path, io)?), None),
        })
    }

    /// The blocks to fetch next, at most `max`; none when all are here.
    pub fn want(&mut self, max: usize) -> Result<Vec<Cid>> {
        if self.record.tree.is_none() {
            return Ok(if self.single.is_some() { vec![] } else { vec![self.root] });
        }
        if self.pieces.is_none() && self.queue.iter().all(|c| self.nodes.contains_key(c)) {
            self.queue.clear();
            self.descend()?;
        }
        Ok(self.queue.iter().filter(|c| !self.nodes.contains_key(c) && !self.done.contains_key(c)).take(max).copied().collect())
    }

    fn top(&self) -> Result<Child> {
        let key = self.seed.root_key(self.index, self.record.enc.epoch);
        let mut src = |c: &Cid| held(&self.nodes, c);
        let node = tree::load_node(&mut src, &self.root, &key)?;
        let (oid, size) = tree::node_summary(&mut src, &node)?;
        Ok(access::root_child(self.root, key, size, oid))
    }

    /// Ask for the next level of folders; when all are here, make the plan.
    fn descend(&mut self) -> Result<()> {
        // The way to the path, one folder at a time.
        let access = Access::Owner { seed: self.seed.clone(), index: self.index };
        let mut todo = vec![];
        for path in self.paths().into_iter().map(String::from).collect::<Vec<_>>() {
            let missing = std::cell::Cell::new(None);
            let mut src = |c: &Cid| held(&self.nodes, c).inspect_err(|_| missing.set(Some(*c)));
            let found = access.find(&mut src, &self.record, &path);
            match (found, missing.get()) {
                (_, Some(c)) if !is_piece(&c) => {
                    self.ask(c);
                    return Ok(());
                }
                // A branch need not have what was re-keyed on another.
                (Err(Error::Invalid(_)), _) if self.branch.is_some() => {}
                (r, _) => {
                    let c = r?.ok_or_else(|| Error::Invalid("no such path".into()))?.child;
                    // On the branch it can be under that key already.
                    if !self.branch.as_ref().is_some_and(|(_, n)| n.rekeyed.iter().any(|r| r.path == path && r.epoch <= c.key.epoch)) {
                        todo.push(c.cid);
                    }
                }
            }
        }
        // Everything below it: which blocks are folders is in the clear.
        let mut seen = std::collections::HashSet::new();
        while let Some(c) = todo.pop() {
            if is_piece(&c) || !seen.insert(c) {
                continue;
            }
            match self.nodes.get(&c) {
                None => self.ask(c),
                Some(b) => {
                    if let Links::Tree(l) | Links::Chunks(l) = car::links(&c, b)? {
                        todo.extend(l);
                    }
                }
            }
        }
        if !self.queue.is_empty() {
            return Ok(());
        }
        // Last, the rest of the folders above: a large one is several blocks.
        let Some(root) = self.nodes.get(&self.root) else { return Ok(()) };
        if let Links::Tree(l) = car::links(&self.root, root)?
            && (!self.path.is_empty() || self.branch.is_some())
            && let Err(e) = self.top()
        {
            let parts: Vec<Cid> = l.into_iter().filter(|c| !is_piece(c) && !self.nodes.contains_key(c)).collect();
            if parts.is_empty() {
                return Err(e);
            }
            parts.into_iter().for_each(|c| self.ask(c));
            return Ok(());
        }
        let top = self.top()?;
        let mut plan = Plan { nodes: &self.nodes, pieces: Default::default(), order: Default::default(), missing: None };
        let r = self.run(&top, &mut plan);
        if let Some(c) = plan.missing {
            self.ask(c);
            return Ok(());
        }
        r?;
        // The folders on the way to an edited file: those of the old tree
        // say where the others are.
        if let (Some(e), Some((_, names))) = (&self.edit, &self.branch) {
            let missing = std::cell::Cell::new(None);
            let done = e.edit.apply(&mut |c: &Cid| held(&self.nodes, c).inspect_err(|_| missing.set(Some(*c))), &top, rekey::floors_of(names));
            if let Some(c) = missing.get() {
                self.ask(c);
                return Ok(());
            }
            done?;
        }
        self.queue = plan.order;
        self.asked.extend(self.queue.iter());
        self.pieces = Some(plan.pieces);
        Ok(())
    }

    fn ask(&mut self, c: Cid) {
        if self.asked.insert(c) || !self.queue.contains(&c) {
            self.queue.push_back(c);
        }
    }

    /// Take a fetched block; its hash is checked.
    pub fn put(&mut self, c: Cid, bytes: Vec<u8>) -> Result<()> {
        cids::check(&c, &bytes)?;
        if !self.asked.contains(&c) {
            return Err(Error::Invalid(format!("block {c} was not asked for")));
        }
        if self.record.tree.is_none() {
            self.single = Some(bytes);
        } else if let Some((kind, old, new)) = self.pieces.as_ref().and_then(|p| p.get(&c)) {
            let b = tree::reseal_leaf(*kind, old, new, &c, &bytes)?;
            self.done.insert(c, b.0);
            self.out.push(b);
            // In the order asked, mostly: drop what is done at the front.
            while self.queue.front().is_some_and(|c| self.done.contains_key(c)) {
                self.queue.pop_front();
            }
        } else {
            self.nodes.insert(c, bytes);
        }
        Ok(())
    }

    /// `(sealed, all)` pieces; all is 0 until it is known.
    pub fn progress(&self) -> (usize, usize) {
        (self.done.len(), self.pieces.as_ref().map_or(0, |p| p.len()))
    }

    /// Build the folders once every piece is sealed.
    pub fn finish(&mut self) -> Result<()> {
        if self.record.tree.is_some() {
            let top = self.top()?;
            let mut out = std::mem::replace(&mut self.out, Outbox::new(&self.seed, self.index));
            let mut io = Finish { nodes: &self.nodes, done: &self.done, out: &mut out, made: Default::default() };
            let r = self.run(&top, &mut io);
            let made = io.made;
            self.out = out;
            (self.result, self.raised) = r?;
            if let (Some(e), Some((_, names)), Some(root)) = (&self.edit, &self.branch, &self.raised) {
                let (root, blocks) =
                    e.edit.apply(&mut |c: &Cid| made.get(c).cloned().map_or_else(|| held(&self.nodes, c), Ok), root, rekey::floors_of(names))?;
                blocks.into_iter().for_each(|b| self.out.push(b));
                self.raised = Some(root);
            }
        }
        Ok(())
    }

    /// The branch's next version; nothing when its tree is under those keys
    /// already.
    pub fn next(&self, now: u64) -> Result<Option<OnBranch>> {
        let (Some((name, names)), Some(root)) = (&self.branch, &self.raised) else { return Err(Error::Invalid("not sealed yet".into())) };
        if root.cid == self.root {
            return Ok(None);
        }
        if let Some(e) = &self.edit {
            let fields = e.edit.fields(&self.state.pin.to_string(), &e.author, &e.message, e.from_git, now);
            let found = e.edit.findings();
            return kunai_core::build::prepare_on_branch(
                &self.seed,
                self.index,
                &self.state,
                names.clone(),
                name,
                &self.record,
                root.clone(),
                fields,
                found,
                now,
            )
            .map(Some);
        }
        rekey::catch_up(&self.seed, self.index, &self.state, names.clone(), name, &self.record, root.clone(), now).map(Some)
    }

    pub fn publish(&self, now: u64) -> Result<Prepared> {
        match (&self.single, &self.result) {
            (Some(c), _) => rekey::prepare_text(&self.seed, self.index, &self.state, c, &Default::default(), now),
            (_, Some(r)) => rekey::prepare(&self.seed, self.index, &self.state, r, &Default::default(), now),
            _ => Err(Error::Invalid("not sealed yet".into())),
        }
    }
}

fn is_piece(c: &Cid) -> bool {
    c.codec() == RAW
}

// --- For the page ---------------------------------------------------------------

#[derive(serde::Serialize)]
struct NextOut {
    #[serde(with = "serde_bytes")]
    body: Vec<u8>,
    seq: u64,
    version: String,
    n: u64,
}

#[wasm_bindgen]
pub struct Rekey(Job);

#[wasm_bindgen]
impl Rekey {
    /// Of the version these three records name as the latest.
    #[wasm_bindgen(constructor)]
    pub fn new(seed: &[u8], index: u32, ipns: &[u8], head: &[u8], version: &[u8], path: &str, now: f64) -> crate::R<Rekey> {
        let sd = crate::seed(seed)?;
        let p = sd.pin_key(index as u64).pin_id();
        let state = verify::verify_state(&p, ipns, head, version, now as u64).map_err(crate::err)?.0;
        Ok(Rekey(Job::new(sd, index as u64, state, path).map_err(crate::err)?))
    }

    /// To bring the branch or tag `name` up to the keys the pin has now.
    /// `at` is the version it is at, and `record` that version's record.
    #[expect(clippy::too_many_arguments, reason = "JavaScript passes them one by one")]
    pub fn catch_up(seed: &[u8], index: u32, ipns: &[u8], head: &[u8], version: &[u8], name: &str, at: &str, record: &[u8], now: f64) -> crate::R<Rekey> {
        let sd = crate::seed(seed)?;
        let p = sd.pin_key(index as u64).pin_id();
        let state = verify::verify_state(&p, ipns, head, version, now as u64).map_err(crate::err)?.0;
        let at = crate::cid(at)?;
        let rec = verify::verify_version(&p, &at, record).map_err(crate::err)?;
        Ok(Rekey(Job::catch_up(sd, index as u64, state, name, &at, rec).map_err(crate::err)?))
    }

    /// To put `text` in the file at `path` of the branch `name`, or with no
    /// `text` to take the file out. The branch is at the version `at`, whose record is `record`. `author` and `message` go
    /// into the commit; an empty message says which file changed.
    #[expect(clippy::too_many_arguments, reason = "JavaScript passes them one by one")]
    pub fn edit(
        seed: &[u8],
        index: u32,
        ipns: &[u8],
        head: &[u8],
        version: &[u8],
        name: &str,
        at: &str,
        record: &[u8],
        path: &str,
        text: Option<String>,
        author: &str,
        message: &str,
        from_git: bool,
        now: f64,
    ) -> crate::R<Rekey> {
        let sd = crate::seed(seed)?;
        let p = sd.pin_key(index as u64).pin_id();
        let state = verify::verify_state(&p, ipns, head, version, now as u64).map_err(crate::err)?.0;
        let at = crate::cid(at)?;
        let rec = verify::verify_version(&p, &at, record).map_err(crate::err)?;
        let commit = Commit { edit: Edit::new(path, text.as_deref()).map_err(crate::err)?, author: author.into(), message: message.into(), from_git };
        Ok(Rekey(Job::edit(sd, index as u64, state, name, &at, rec, commit).map_err(crate::err)?))
    }

    /// `{body, seq, version, n}` for `POST /api/v1/publish/batch`, or nothing
    /// when the branch needs no new version.
    pub fn next(&self, now: f64) -> crate::R<JsValue> {
        let next = self.0.next(now as u64).map_err(crate::err)?;
        crate::js(&next.map(|n| NextOut { body: n.body, seq: n.seq, version: n.version.to_string(), n: n.n }))
    }

    pub fn want(&mut self, max: usize) -> crate::R<Vec<String>> {
        Ok(self.0.want(max).map_err(crate::err)?.iter().map(|c| c.to_string()).collect())
    }

    pub fn put(&mut self, cid: &str, bytes: Vec<u8>) -> crate::R<()> {
        self.0.put(crate::cid(cid)?, bytes).map_err(crate::err)
    }

    /// `[sealed, all]`.
    pub fn progress(&self) -> Vec<u32> {
        let (a, b) = self.0.progress();
        vec![a as u32, b as u32]
    }

    pub fn finish(&mut self) -> crate::R<()> {
        self.0.finish().map_err(crate::err)
    }

    /// Bytes sealed and not yet in a stream.
    pub fn waiting(&self) -> f64 {
        self.0.out.waiting().1 as f64
    }

    pub fn pack(&mut self, max: usize) -> Vec<u32> {
        self.0.out.pack(max).map(|(id, n)| vec![id, n as u32]).unwrap_or_default()
    }

    pub fn command(&self, id: u32, instance: &str, now: f64) -> crate::R<String> {
        self.0.out.command(id, instance, now as u64).map_err(crate::err)
    }

    pub fn body(&self, id: u32) -> crate::R<Vec<u8>> {
        self.0.out.body(id).map_err(crate::err)
    }

    pub fn arrived(&mut self, id: u32) {
        self.0.out.arrived(id)
    }

    pub fn publish(&self, now: f64) -> crate::R<JsValue> {
        crate::prepared(self.0.publish(now as u64).map_err(crate::err)?)
    }
}

/// Whether a share link to `path` ends when `rekeyed` is re-keyed.
#[wasm_bindgen]
pub fn rekey_ends(path: &str, rekeyed: &str) -> bool {
    rekey::ends(path, rekeyed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kunai_core::build;

    /// The page's way of re-keying, piece by piece, gives what
    /// kunai-core's does in one go, and asks for nothing beside the path.
    #[test]
    fn same_as_the_cli() {
        let big: Vec<u8> = (0..3_500_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        let seed = Seed::generate();
        let mut files: Vec<(String, Vec<u8>)> = (0..400).map(|i| (format!("many/f{i:03}.txt"), format!("file {i}\n").into_bytes())).collect();
        files.extend([
            ("a/b/c.txt".to_string(), b"deep\n".to_vec()),
            ("a/big.bin".into(), big),
            ("a/same.bin".into(), vec![7; 2_500_000]),
            ("top.md".into(), b"# top\n".to_vec()),
        ]);
        let mut blocks: HashMap<Cid, Vec<u8>> = HashMap::new();
        let key = seed.root_key(0, 0);
        let kids = files
            .iter()
            .map(|(p, d)| {
                let (c, b) = tree::build_file(p.rsplit('/').next().unwrap(), d, false, &tree::path_key(&key, p).unwrap()).unwrap();
                blocks.extend(b);
                (p.clone(), c)
            })
            .collect();
        let mut sink = vec![];
        let root = tree::build_root(kids, &key, &mut |b| sink.push(b)).unwrap();
        blocks.extend(sink);
        let p = build::prepare_publish_tree(&seed, 0, None, &root, Some("t".into()), &[], 5).unwrap();
        let state = verify::verify_state(&p.pin, &p.body.ipns, &p.body.head, &p.body.version, 5).unwrap().0;
        for path in ["", "a", "a/b/c.txt", "a/big.bin", "many", "top.md"] {
            let mut want = HashMap::new();
            let r = rekey::reseal(&seed, 0, &state, &root, path, &mut |c| Ok(blocks[c].clone()), &mut |(c, b)| {
                want.insert(c, b);
                Ok(())
            })
            .unwrap();
            let mut job = Job::new(seed.clone(), 0, state.clone(), path).unwrap();
            let (mut got, mut fetched, mut most) = (HashMap::new(), 0, 0);
            let mut take = |job: &mut Job, all: bool| {
                while job.out.waiting().1 > if all { 0 } else { 1 << 20 } {
                    let (id, _) = job.out.pack(1 << 20).unwrap();
                    let mut d = car::Decoder::new(1 << 21);
                    d.feed(&job.out.body(id).unwrap());
                    while let Some((c, b)) = d.next_block().unwrap() {
                        got.insert(c, b);
                    }
                    job.out.arrived(id);
                }
            };
            loop {
                let w = job.want(8).unwrap();
                if w.is_empty() {
                    break;
                }
                assert!(w.len() <= 8);
                // In any order.
                for c in w.into_iter().rev() {
                    job.put(c, blocks[&c].clone()).unwrap();
                    fetched += 1;
                }
                most = most.max(job.out.waiting().1);
                take(&mut job, false);
            }
            job.finish().unwrap();
            take(&mut job, true);
            assert_eq!(got.len(), want.len(), "{path}");
            assert!(got == want, "{path}");
            assert_eq!(job.publish(9).unwrap().content_cid, r.root.cid);
            assert!(most <= 10 << 20, "{most} bytes waited");
            if path == "top.md" {
                assert_eq!(fetched, 2, "the root and the file");
            }
        }
        assert!(Job::new(seed.clone(), 0, state.clone(), "nope").unwrap().want(8).is_ok());
        let mut j = Job::new(seed, 0, state, "nope").unwrap();
        j.put(root.cid, blocks[&root.cid].clone()).unwrap();
        assert!(j.want(8).is_err());
    }

    /// An edit in the page is one commit with one changed file, on a branch
    /// that is up to the keys of now and on one that is not.
    #[test]
    fn an_edit_is_a_commit() {
        let seed = Seed::generate();
        let key = seed.root_key(0, 0);
        let mut blocks: HashMap<Cid, Vec<u8>> = HashMap::new();
        let mut kids = vec![];
        let files = |edited: &str| -> Vec<(String, Vec<u8>)> {
            let mut f: Vec<(String, Vec<u8>)> = ["a/b/c.txt", "a/d.txt", "e/f.txt", "top.md"]
                .iter()
                .map(|p| (p.to_string(), if *p == edited { b"new\n".to_vec() } else { p.as_bytes().to_vec() }))
                .collect();
            f.push(("e/big.bin".into(), vec![0; 2_500_000]));
            f
        };
        // What git would make of the same files.
        let git_tree = |edited: &str| {
            let k = seed.root_key(0, 0);
            let kids = files(edited)
                .iter()
                .map(|(p, d)| (p.clone(), tree::build_file(p.rsplit('/').next().unwrap(), d, p == "a/b/c.txt", &tree::path_key(&k, p).unwrap()).unwrap().0))
                .collect();
            tree::build_root(kids, &k, &mut |_| {}).unwrap().entry.oid()
        };
        for (p, d) in files("") {
            let (c, b) = tree::build_file(p.rsplit('/').next().unwrap(), &d, p == "a/b/c.txt", &tree::path_key(&key, &p).unwrap()).unwrap();
            blocks.extend(b);
            kids.push((p, c));
        }
        let mut sink = vec![];
        let root = tree::build_root(kids, &key, &mut |b| sink.push(b)).unwrap();
        blocks.extend(sink);
        let p = build::prepare_publish_tree(&seed, 0, None, &root, Some("t".into()), &[], 5).unwrap();
        let first = verify::verify_state(&p.pin, &p.body.ipns, &p.body.head, &p.body.version, 5).unwrap().0;
        // Another branch at the same version; then `a`, or all, is re-keyed on main.
        let mut names = Names::of_owner(&seed, 0, &first).unwrap();
        names.refs.insert("refs/heads/old".into(), names.head().unwrap().clone());
        let (_, head, ipns, _) = build::prepare_head(&seed, 0, Some(&first), &names, first.version, 6).unwrap();
        let state = verify::verify_state(&p.pin, &ipns, &head, &p.body.version, 6).unwrap().0;
        let mut states = vec![state.clone()];
        for path in ["a", ""] {
            let r = rekey::reseal(&seed, 0, &state, &root, path, &mut |c| Ok(blocks[c].clone()), &mut |_| Ok(())).unwrap();
            let re = rekey::prepare(&seed, 0, &state, &r, &Default::default(), 7).unwrap();
            states.push(verify::verify_state(&p.pin, &re.body.ipns, &re.body.head, &re.body.version, 7).unwrap().0);
        }
        let commit = |path: &str, text: &str, from_git| Commit {
            edit: Edit::new(path, Some(text)).unwrap(),
            author: "Ada <L>\n".into(),
            message: String::new(),
            from_git,
        };
        for (i, now) in states.iter().enumerate() {
            for path in ["a/b/c.txt", "top.md", "e/f.txt"] {
                let mut job =
                    Job::edit(seed.clone(), 0, now.clone(), "refs/heads/old", &first.version, first.record.clone(), commit(path, "new\n", true)).unwrap();
                let mut fetched = 0;
                loop {
                    let w = job.want(4).unwrap();
                    if w.is_empty() {
                        break;
                    }
                    for c in w {
                        job.put(c, blocks[&c].clone()).unwrap();
                        fetched += 1;
                    }
                }
                if i == 0 {
                    assert!(fetched <= 3, "only the folders on the way: {fetched} for {path}");
                }
                job.finish().unwrap();
                let mut all = blocks.clone();
                while let Some((id, _)) = job.out.pack(1 << 20) {
                    let mut d = car::Decoder::new(1 << 21);
                    d.feed(&job.out.body(id).unwrap());
                    while let Some((c, b)) = d.next_block().unwrap() {
                        all.insert(c, b);
                    }
                    job.out.arrived(id);
                }
                let next = job.next(9).unwrap().unwrap();
                let body: kunai_core::wire::BatchBody = kunai_core::records::from_cbor_strict(&next.body).unwrap();
                assert_eq!(body.versions.len(), 1);
                let v = verify::verify_version(&p.pin, &next.version, &body.versions[0].version).unwrap();
                assert_eq!((v.prev, v.parents.clone()), (Some(first.version), None));
                let meta = verify::open_meta(&v, &seed.root_key(0, v.enc.epoch)).unwrap();
                assert_eq!(meta.title.as_deref(), Some("t"));
                assert_eq!(meta.git.message.as_deref(), Some(format!("Update {path}\n").as_bytes()));
                assert_eq!(meta.git.author, Some(format!("Ada L <{}@kunai> 9 +0000", p.pin).into_bytes()));
                let tree = git_tree(path);
                verify::check_tree_git(&v, &meta, &tree, &[verify::open_meta(&first.record, &key).unwrap().git.id20().unwrap()]).unwrap();
                // The owner reads every file back, from old blocks and new ones.
                let owner = Access::Owner { seed: seed.clone(), index: 0 };
                for (f, d) in files(path) {
                    let got = owner.find(&mut |c| Ok(all[c].clone()), &v, &f).unwrap().unwrap();
                    assert_eq!(tree::read_file(&mut |c| Ok(all[c].clone()), &got.child).unwrap(), d, "{f}");
                    assert_eq!(got.child.entry.exec, f == "a/b/c.txt");
                }
                // The other branch did not move.
                let head = verify::verify_head(&p.pin, &cids::cbor_cid(&body.head), &body.head).unwrap();
                assert_eq!(head.head, now.version);
            }
        }
        let new = |at: &Cid, name: &str| Job::edit(seed.clone(), 0, state.clone(), name, at, first.record.clone(), commit("top.md", "x", true));
        assert!(new(&p.content_cid, "refs/heads/old").is_err(), "it has moved");
        assert!(new(&first.version, "refs/tags/v1").is_err(), "a tag");
        for (path, text) in [("top.md", "top.md"), ("e/big.bin", "x"), ("a", "x"), ("no.txt", "x")] {
            let mut job = Job::edit(seed.clone(), 0, state.clone(), "refs/heads/old", &first.version, first.record.clone(), commit(path, text, false)).unwrap();
            let e = loop {
                match job.want(4) {
                    Ok(w) if w.is_empty() => panic!("{path} was edited"),
                    Ok(w) => w.into_iter().for_each(|c| job.put(c, blocks[&c].clone()).unwrap()),
                    Err(e) => break e.to_string(),
                }
            };
            assert!(!e.contains("fetched"), "{e}");
        }
    }

    /// A file is taken out as git would: the folder it leaves empty goes too.
    #[test]
    fn a_deletion_is_a_commit() {
        let seed = Seed::generate();
        let key = seed.root_key(0, 0);
        let mut blocks: HashMap<Cid, Vec<u8>> = HashMap::new();
        let mut build = |paths: &[&str]| {
            let kids = paths
                .iter()
                .map(|p| {
                    let data = if *p == "big.bin" { vec![0; 2_500_000] } else { p.as_bytes().to_vec() };
                    let (c, b) = tree::build_file(p.rsplit('/').next().unwrap(), &data, false, &tree::path_key(&key, p).unwrap()).unwrap();
                    blocks.extend(b);
                    (p.to_string(), c)
                })
                .collect();
            tree::build_root(kids, &key, &mut |(c, b)| _ = blocks.insert(c, b)).unwrap()
        };
        let all = ["a/b/c.txt", "a/d.txt", "big.bin", "top.md"];
        let wants = [("a/b/c.txt", build(&all[1..])), ("top.md", build(&all[..3])), ("big.bin", build(&[all[0], all[1], all[3]]))];
        let (one, none) = (build(&["x/only.txt"]), build(&[]));
        let root = build(&all);
        let run = |root: &tree::Child, path: &str| {
            let p = build::prepare_publish_tree(&seed, 0, None, root, None, &[], 5).unwrap();
            let now = verify::verify_state(&p.pin, &p.body.ipns, &p.body.head, &p.body.version, 5).unwrap().0;
            let commit = Commit { edit: Edit::new(path, None).unwrap(), author: "Ada".into(), message: String::new(), from_git: true };
            let mut job = Job::edit(seed.clone(), 0, now.clone(), "refs/heads/main", &now.version, now.record.clone(), commit)?;
            loop {
                let w = job.want(4)?;
                if w.is_empty() {
                    break;
                }
                for c in w {
                    job.put(c, blocks[&c].clone())?;
                }
            }
            job.finish()?;
            let next = job.next(9)?.unwrap();
            let body: kunai_core::wire::BatchBody = kunai_core::records::from_cbor_strict(&next.body).unwrap();
            let v = verify::verify_version(&p.pin, &next.version, &body.versions[0].version)?;
            assert_eq!((body.versions.len(), v.prev), (1, Some(now.version)));
            let meta = verify::open_meta(&v, &key)?;
            assert_eq!(meta.git.message.as_deref(), Some(format!("Delete {path}\n").as_bytes()));
            Ok::<_, Error>((v, meta, verify::open_meta(&now.record, &key)?.git.id20()?))
        };
        for (root, path, want) in wants.iter().map(|(p, w)| (&root, *p, w)).chain([(&one, "x/only.txt", &none)]) {
            let (v, meta, before) = run(root, path).unwrap();
            verify::check_tree_git(&v, &meta, &want.entry.oid(), &[before]).unwrap();
            assert_eq!(v.tree, Some(want.cid), "{path}");
        }
        for path in ["a", "a/b", "no.txt", "top.md/x"] {
            assert!(run(&root, path).is_err(), "{path}");
        }
        assert!(Edit::new("", None).is_err());
    }

    /// A branch that did not move when a path, or the whole pin, was re-keyed.
    #[test]
    fn a_branch_is_caught_up() {
        let seed = Seed::generate();
        let key = seed.root_key(0, 0);
        let mut blocks: HashMap<Cid, Vec<u8>> = HashMap::new();
        let mut kids = vec![];
        for p in ["a/b/c.txt", "a/d.txt", "e/f.txt", "top.md"] {
            let (c, b) = tree::build_file(p.rsplit('/').next().unwrap(), p.as_bytes(), false, &tree::path_key(&key, p).unwrap()).unwrap();
            blocks.extend(b);
            kids.push((p.to_string(), c));
        }
        let mut sink = vec![];
        let root = tree::build_root(kids, &key, &mut |b| sink.push(b)).unwrap();
        blocks.extend(sink);
        let p = build::prepare_publish_tree(&seed, 0, None, &root, None, &[], 5).unwrap();
        let first = verify::verify_state(&p.pin, &p.body.ipns, &p.body.head, &p.body.version, 5).unwrap().0;
        for path in ["a", ""] {
            let mut names = Names::of_owner(&seed, 0, &first).unwrap();
            let at = names.head().unwrap().clone();
            names.refs.insert("refs/heads/old".into(), at.clone());
            let (_, head, ipns, _) = build::prepare_head(&seed, 0, Some(&first), &names, first.version, 6).unwrap();
            let state = verify::verify_state(&p.pin, &ipns, &head, &p.body.version, 6).unwrap().0;
            let r = rekey::reseal(&seed, 0, &state, &root, path, &mut |c| Ok(blocks[c].clone()), &mut |_| Ok(())).unwrap();
            let re = rekey::prepare(&seed, 0, &state, &r, &Default::default(), 7).unwrap();
            let now = verify::verify_state(&p.pin, &re.body.ipns, &re.body.head, &re.body.version, 7).unwrap().0;
            let mut job = Job::catch_up(seed.clone(), 0, now.clone(), "refs/heads/old", &first.version, first.record.clone()).unwrap();
            let mut fetched = 0;
            loop {
                let w = job.want(4).unwrap();
                if w.is_empty() {
                    break;
                }
                for c in w {
                    job.put(c, blocks[&c].clone()).unwrap();
                    fetched += 1;
                }
            }
            job.finish().unwrap();
            let next = job.next(8).unwrap().unwrap();
            assert_eq!(next.n, 3);
            // The same keys as the re-key gave the same files.
            assert_eq!(job.raised.as_ref().unwrap().cid, r.root.cid, "{path:?}");
            assert_eq!(fetched, if path.is_empty() { blocks.len() } else { 5 }, "nothing of e/ or top.md for a path");
            let old = Job::catch_up(seed.clone(), 0, state, "refs/heads/old", &now.version, first.record.clone());
            assert!(old.is_err(), "it is not there any more");
        }
    }
}
