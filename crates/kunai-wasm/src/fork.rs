//! A fork made in the browser: what a share link shows, sealed again under a
//! key of the reader's own and published as a new pin that says where it is
//! from. Block by block, as for a re-key; everything is built by kunai-core.

use crate::outbox::Outbox;
use kunai_core::access::Access;
use kunai_core::build::{self, Draft, Prepared, With};
use kunai_core::car::{self, Links};
use kunai_core::cids::{self, Cid};
use kunai_core::keys::{NodeKey, Seed};
use kunai_core::pinid::PinId;
use kunai_core::records::{Finding, Meta, Origin, VersionRecord};
use kunai_core::tree::{self, Block, Child, Entry, Kind, Resealing};
use kunai_core::{Error, Result, lang, scan, verify};
use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use wasm_bindgen::prelude::*;

pub struct Job {
    seed: Seed,
    index: u64,
    access: Access,
    record: VersionRecord,
    origin: Origin,
    title: Option<String>,
    /// What the link covers, once the way to it is here.
    top: Option<Child>,
    nodes: HashMap<Cid, Vec<u8>>,
    queue: VecDeque<Cid>,
    asked: HashSet<Cid>,
    /// Of a folder: its pieces, with both of their keys.
    pieces: Option<HashMap<Cid, (Kind, NodeKey, NodeKey)>>,
    /// Its files of one block, which are looked through for secrets.
    whole: HashMap<Cid, Vec<(String, Child)>>,
    done: HashMap<Cid, Cid>,
    findings: Vec<Finding>,
    made: Option<Made>,
    out: Outbox,
}

enum Made {
    Tree(Child),
    Text(Vec<u8>, Meta),
}

/// Walks the tree: with every piece in `done` it builds the new folders, and
/// without it says which pieces there are.
struct Walk<'a> {
    nodes: &'a HashMap<Cid, Vec<u8>>,
    done: Option<&'a HashMap<Cid, Cid>>,
    out: Vec<Block>,
    pieces: HashMap<Cid, (Kind, NodeKey, NodeKey)>,
    order: VecDeque<Cid>,
}

fn held(nodes: &HashMap<Cid, Vec<u8>>, c: &Cid) -> Result<Vec<u8>> {
    nodes.get(c).cloned().ok_or_else(|| Error::Invalid(format!("block {c} not fetched yet")))
}

impl Resealing for Walk<'_> {
    fn block(&mut self, c: &Cid) -> Result<Vec<u8>> {
        held(self.nodes, c)
    }
    fn put(&mut self, b: Block) -> Result<()> {
        if self.done.is_some() {
            self.out.push(b);
        }
        Ok(())
    }
    fn leaf(&mut self, old: &Child, key: &NodeKey, cid: &Cid) -> Result<Cid> {
        if let Some(done) = self.done {
            return done.get(cid).copied().ok_or_else(|| Error::Invalid(format!("block {cid} not sealed yet")));
        }
        if self.pieces.insert(*cid, (old.entry.kind, old.key.clone(), key.clone())).is_none() {
            self.order.push_back(*cid);
        }
        Ok(*cid)
    }
}

/// The top of a pin has no name.
fn nameless(top: &Child) -> Child {
    Child { entry: Entry { name: String::new(), ..top.entry.clone() }, ..top.clone() }
}

impl Job {
    /// Of the version `cid`, which `access` opens, for pin `index`.
    pub fn new(seed: Seed, index: u64, access: Access, cid: Cid, record: VersionRecord) -> Result<Job> {
        if !matches!(&access, Access::Shared(s) if s.fork) {
            return Err(Error::Invalid("this link does not allow a fork".into()));
        }
        let origin = Origin::new(&PinId::from_slice(&record.pin)?, cid);
        let title = access.meta(&record)?.and_then(|m| m.title);
        Ok(Job {
            out: Outbox::new(&seed, index),
            seed,
            index,
            access,
            record,
            origin,
            title,
            top: None,
            nodes: Default::default(),
            queue: Default::default(),
            asked: Default::default(),
            pieces: None,
            whole: Default::default(),
            done: Default::default(),
            findings: vec![],
            made: None,
        })
    }

    /// The blocks to fetch next, at most `max`; none when all are here.
    pub fn want(&mut self, max: usize) -> Result<Vec<Cid>> {
        if self.queue.iter().all(|c| self.here(c)) {
            self.queue.clear();
            self.plan()?;
        }
        Ok(self.queue.iter().filter(|c| !self.here(c)).take(max).copied().collect())
    }

    fn here(&self, c: &Cid) -> bool {
        self.nodes.contains_key(c) || self.done.contains_key(c)
    }

    fn ask(&mut self, c: Cid) {
        self.asked.insert(c);
        self.queue.push_back(c);
    }

    fn plan(&mut self) -> Result<()> {
        if self.top.is_none() {
            let missing = Cell::new(None);
            let mut src = |c: &Cid| held(&self.nodes, c).inspect_err(|_| missing.set(Some(*c)));
            let found = self.access.find(&mut src, &self.record, "");
            if let Some(c) = missing.get() {
                self.ask(c);
                return Ok(());
            }
            self.top = Some(found?.ok_or_else(|| Error::Invalid("this version does not have what the link covers".into()))?.child);
        }
        let Some(top) = self.top.clone() else { return Ok(()) };
        match top.entry.kind {
            Kind::File | Kind::Chunked => {
                // It fits in memory: the page does not take a larger one.
                let missing = Cell::new(None);
                let spans = tree::spans(&mut |c| held(&self.nodes, c).inspect_err(|_| missing.set(Some(*c))), &top, 0, top.entry.size);
                if let Some(c) = missing.get() {
                    self.ask(c);
                    return Ok(());
                }
                spans?.into_iter().map(|s| s.cid).filter(|c| !self.nodes.contains_key(c)).collect::<Vec<_>>().into_iter().for_each(|c| self.ask(c));
                Ok(())
            }
            Kind::Dir if self.pieces.is_some() => Ok(()),
            Kind::Dir => self.folders(&top),
            _ => Err(Error::Invalid("this link covers a symbolic link or a submodule, and there is nothing in it to fork".into())),
        }
    }

    /// Every folder below the top; then the pieces of the files.
    fn folders(&mut self, top: &Child) -> Result<()> {
        let (mut todo, mut seen) = (vec![top.cid], HashSet::new());
        while let Some(c) = todo.pop() {
            if c.codec() == cids::RAW || cids::is_identity(&c) || !seen.insert(c) {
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
        let mut walk = Walk { nodes: &self.nodes, done: None, out: vec![], pieces: Default::default(), order: Default::default() };
        tree::reseal(&mut walk, &nameless(top), &build::root_key(&self.seed, self.index, None))?;
        let (pieces, order) = (walk.pieces, walk.order);
        let mut dirs = vec![(String::new(), top.clone())];
        while let Some((at, d)) = dirs.pop() {
            let mut src = |c: &Cid| held(&self.nodes, c);
            let node = tree::load_node(&mut src, &d.cid, &d.key)?;
            for c in tree::list_dir(&mut src, &node)? {
                let path = if at.is_empty() { c.entry.name.clone() } else { format!("{at}/{}", c.entry.name) };
                match c.entry.kind {
                    Kind::Dir => dirs.push((path, c)),
                    Kind::File => self.whole.entry(c.cid).or_default().push((path, c)),
                    _ => {}
                }
            }
        }
        self.asked.extend(order.iter());
        (self.queue, self.pieces) = (order, Some(pieces));
        Ok(())
    }

    /// Take a fetched block; its hash is checked.
    pub fn put(&mut self, c: Cid, bytes: Vec<u8>) -> Result<()> {
        cids::check(&c, &bytes)?;
        if !self.asked.contains(&c) {
            return Err(Error::Invalid(format!("block {c} was not asked for")));
        }
        let Some((kind, old, new)) = self.pieces.as_ref().and_then(|p| p.get(&c)) else {
            self.nodes.insert(c, bytes);
            return Ok(());
        };
        for (path, child) in self.whole.remove(&c).unwrap_or_default() {
            let data = tree::read_file(&mut |_| Ok(bytes.clone()), &child)?;
            self.findings.extend(secrets(&path, &data));
        }
        let b = tree::reseal_leaf(*kind, old, new, &c, &bytes)?;
        self.done.insert(c, b.0);
        self.out.push(b);
        while self.queue.front().is_some_and(|c| self.done.contains_key(c)) {
            self.queue.pop_front();
        }
        Ok(())
    }

    /// `(sealed, all)` pieces; all is 0 until it is known.
    pub fn progress(&self) -> (usize, usize) {
        (self.done.len(), self.pieces.as_ref().map_or(0, |p| p.len()))
    }

    /// The bytes in it, once they are known.
    pub fn size(&self) -> Option<u64> {
        self.top.as_ref().map(|t| t.entry.size)
    }

    /// Build what is above the pieces.
    pub fn finish(&mut self) -> Result<()> {
        let top = self.top.clone().ok_or_else(|| Error::Invalid("not read yet".into()))?;
        let root = build::root_key(&self.seed, self.index, None);
        if top.entry.kind == Kind::Dir {
            let mut walk = Walk { nodes: &self.nodes, done: Some(&self.done), out: vec![], pieces: Default::default(), order: Default::default() };
            let new = tree::reseal(&mut walk, &nameless(&top), &root)?;
            walk.out.into_iter().for_each(|b| self.out.push(b));
            // A link to a folder tells its name, and no title.
            self.title = self.title.take().or(Some(top.entry.name).filter(|n| !n.is_empty()));
            self.made = Some(Made::Tree(new));
            return Ok(());
        }
        let data = tree::read_file(&mut |c| held(&self.nodes, c), &top)?;
        if !self.record.is_tree() {
            let old = self.access.meta(&self.record)?.ok_or_else(|| Error::Invalid("the link does not open the text's title".into()))?;
            self.findings = secrets("", &data);
            self.made = Some(Made::Text(data, Meta { git: kunai_core::git::unstamped(), sources: vec![], forked: None, ..old }));
            return Ok(());
        }
        let name = top.entry.name.clone();
        if data.len() <= kunai_core::MAX_TEXT && verify::check_text(&data).is_ok() {
            let text = String::from_utf8_lossy(&data).into_owned();
            self.findings = secrets("", &data);
            self.made = Some(Made::Text(data, lang::meta_for(lang::guess(&text), Some(name))));
            return Ok(());
        }
        self.findings = secrets(&name, &data);
        let (file, blocks) = tree::build_file(&name, &data, top.entry.exec, &tree::path_key(&root, &name)?)?;
        blocks.into_iter().for_each(|b| self.out.push(b));
        let out = &mut self.out;
        let dir = tree::build_root(vec![(name.clone(), file)], &root, &mut |b| out.push(b))?;
        (self.title, self.made) = (Some(name), Some(Made::Tree(dir)));
        Ok(())
    }

    pub fn publish(&self, now: u64) -> Result<Prepared> {
        let with = With { forked: Some(self.origin.clone()), ..With::default() };
        match &self.made {
            Some(Made::Tree(root)) => build::prepare_publish_commit(&self.seed, self.index, None, root, self.title.clone(), &self.findings, None, &with, now),
            Some(Made::Text(text, meta)) => {
                let d = Draft { text, meta: meta.clone(), findings: self.findings.clone() };
                build::prepare_publish_with(&self.seed, self.index, None, &d, &build::root_key(&self.seed, self.index, None), &with, now)
            }
            None => Err(Error::Invalid("not sealed yet".into())),
        }
    }
}

fn secrets(path: &str, data: &[u8]) -> Vec<Finding> {
    let hits = if data.contains(&0) { vec![] } else { std::str::from_utf8(data).map(scan::scan).unwrap_or_default() };
    build::findings(path, &hits)
}

// --- For the page ---------------------------------------------------------------

#[wasm_bindgen]
pub struct Fork(Job);

#[wasm_bindgen]
impl Fork {
    /// Of a version that a share link opens, for the unused pin `index`.
    #[wasm_bindgen(constructor)]
    pub fn new(seed: &[u8], index: u32, version: &crate::Version) -> crate::R<Fork> {
        let (access, cid, record) = version.parts();
        Ok(Fork(Job::new(crate::seed(seed)?, index as u64, access, cid, record).map_err(crate::err)?))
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

    /// `text`, or `folder`, and the title it gets; after `finish`.
    pub fn folder(&self) -> bool {
        matches!(self.0.made, Some(Made::Tree(_)))
    }

    pub fn title(&self) -> Option<String> {
        match &self.0.made {
            Some(Made::Text(_, m)) => m.title.clone(),
            _ => self.0.title.clone(),
        }
    }

    pub fn lang(&self) -> String {
        match &self.0.made {
            Some(Made::Text(_, m)) => lang::lang_of(m).to_string(),
            _ => String::new(),
        }
    }

    pub fn size(&self) -> Option<f64> {
        self.0.size().map(|n| n as f64)
    }

    /// How many possible secrets the scan found.
    pub fn found(&self) -> usize {
        self.0.findings.len()
    }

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

#[cfg(test)]
mod tests {
    use super::*;
    use kunai_core::grant::{Terms, Token, prepare_grant};
    use kunai_core::keys::Tag;

    /// Open a link of `seed`'s pin 0 as its holder does.
    fn shared(seed: &Seed, key: &NodeKey, path: &str, route: &[Tag], fork: bool) -> Access {
        let token = Token::generate();
        let t = Terms { key, path, route, version: None, follow: None, label: None, expires: None, window: None, fork, forked: None };
        prepare_grant(seed, 0, "https://kunai.example", &token, &t, 5).unwrap().open(&token.wrap()).unwrap()
    }

    fn run(job: &mut Job, blocks: &HashMap<Cid, Vec<u8>>) -> HashMap<Cid, Vec<u8>> {
        loop {
            let w = job.want(4).unwrap();
            if w.is_empty() {
                break;
            }
            w.into_iter().rev().for_each(|c| job.put(c, blocks[&c].clone()).unwrap());
        }
        job.finish().unwrap();
        let mut got = HashMap::new();
        while let Some((id, _)) = job.out.pack(1 << 20) {
            let mut d = car::Decoder::new(1 << 21);
            d.feed(&job.out.body(id).unwrap());
            while let Some((c, b)) = d.next_block().unwrap() {
                got.insert(c, b);
            }
            job.out.arrived(id);
        }
        got
    }

    #[test]
    fn a_folder_or_a_part_of_it_is_forked() {
        let (seed, mine) = (Seed::generate(), Seed::generate());
        let key = seed.root_key(0, 0);
        let secret = format!("key = AKIA{}\n", "Q".repeat(16));
        let files: Vec<(&str, Vec<u8>)> =
            vec![("docs/a.md", b"a\n".to_vec()), ("docs/key.txt", secret.into_bytes()), ("docs/big.bin", vec![7; 2_500_000]), ("top.md", b"# top\n".to_vec())];
        let (mut blocks, mut kids) = (HashMap::new(), vec![]);
        for (p, d) in &files {
            let (c, b) = tree::build_file(p.rsplit('/').next().unwrap(), d, *p == "docs/a.md", &tree::path_key(&key, p).unwrap()).unwrap();
            blocks.extend(b);
            kids.push((p.to_string(), c));
        }
        let root = tree::build_root(kids, &key, &mut |(c, b)| drop(blocks.insert(c, b))).unwrap();
        let p = build::prepare_publish_tree(&seed, 0, None, &root, Some("T".into()), &[], 5).unwrap();
        let record = verify::verify_version(&p.pin, &p.version_cid, &p.body.version).unwrap();
        let owner = Access::Owner { seed: seed.clone(), index: 0 };
        for (path, title) in [("", "T"), ("docs", "docs"), ("docs/a.md", "a.md"), ("docs/big.bin", "big.bin")] {
            let f = owner.find(&mut |c| Ok(blocks[c].clone()), &record, path).unwrap().unwrap();
            let link = |fork| shared(&seed, &f.child.key, path, &f.route, fork);
            assert!(Job::new(mine.clone(), 3, link(false), p.version_cid, record.clone()).is_err(), "{path}");
            let mut job = Job::new(mine.clone(), 3, link(true), p.version_cid, record.clone()).unwrap();
            let mut got = run(&mut job, &blocks);
            assert_eq!(job.findings.len(), usize::from(path.is_empty() || path == "docs"), "{path}");
            let new = job.publish(9).unwrap();
            if let Some(c) = &new.body.content {
                got.insert(new.content_cid, c.to_vec());
            }
            assert!(got.keys().all(|c| !blocks.contains_key(c)), "no block is the same");
            let state = verify::verify_state(&new.pin, &new.body.ipns, &new.body.head, &new.body.version, 9).unwrap().0;
            let me = Access::Owner { seed: mine.clone(), index: 3 };
            let meta = me.meta(&state.record).unwrap().unwrap();
            assert_eq!(meta.title.as_deref(), Some(title));
            let from = me.forked(&state.record).unwrap().unwrap();
            assert_eq!((from.pin_id().unwrap(), from.version), (p.pin, p.version_cid));
            for (name, data) in &files {
                let under = if path.is_empty() {
                    Some(*name)
                } else if path == "docs" {
                    name.strip_prefix("docs/")
                } else {
                    None
                };
                let Some(under) = under else { continue };
                let c = me.find(&mut |c| Ok(got[c].clone()), &state.record, under).unwrap().unwrap().child;
                assert_eq!(&tree::read_file(&mut |c| Ok(got[c].clone()), &c).unwrap(), data, "{name}");
                assert_eq!(c.entry.exec, *name == "docs/a.md");
            }
        }
    }

    #[test]
    fn a_text_is_forked() {
        let (seed, mine) = (Seed::generate(), Seed::generate());
        let d = Draft { text: b"# hi\n", meta: lang::meta_for("markdown", Some("Plan".into())), findings: vec![] };
        let p = build::prepare_publish(&seed, 0, None, &d, 5).unwrap();
        let record = verify::verify_version(&p.pin, &p.version_cid, &p.body.version).unwrap();
        let blocks = [(p.content_cid, p.body.content.as_ref().unwrap().to_vec())].into();
        let mut job = Job::new(mine.clone(), 0, shared(&seed, &seed.root_key(0, 0), "", &[], true), p.version_cid, record).unwrap();
        run(&mut job, &blocks);
        let new = job.publish(9).unwrap();
        assert!(new.content_cid != p.content_cid);
        let r = verify::verify_version(&new.pin, &new.version_cid, &new.body.version).unwrap();
        let meta = verify::open_meta(&r, &mine.root_key(0, 0)).unwrap();
        assert_eq!((meta.title.as_deref(), lang::lang_of(&meta), meta.forked.clone()), (Some("Plan"), "markdown", Some(Origin::new(&p.pin, p.version_cid))));
    }
}
