//! A folder pinned from the browser. The page reads one file at a time and
//! hands it over; this builds the file's sealed blocks,
//! packs them into signed CAR streams for `POST /api/v1/stage/car`, and
//! forgets them once the page says a stream has arrived. Only the entries
//! (name, size, hashes) of files already sent are kept, so a folder is
//! never in memory whole. Everything is built by kunai-core, as in the CLI.

use kunai_core::build;
use kunai_core::cids::Cid;
use kunai_core::keys::{NodeKey, Seed};
use kunai_core::records;
use kunai_core::tree::{self, Block, Child};
use kunai_core::{Error, Result};
use std::collections::{BTreeMap, BTreeSet};
use wasm_bindgen::prelude::*;

/// Blocks in one stream. The instance takes up to 10,000.
const STREAM_BLOCKS: usize = 2_000;

/// A stream on its way: kept until the page says it arrived.
struct Stream {
    cids: Vec<Cid>,
    blocks: Vec<Block>,
}

/// Something that looks like a secret in a file of a folder.
#[derive(serde::Serialize, Debug, PartialEq, Eq)]
pub struct Found {
    pub path: String,
    pub line: usize,
    pub kind: String,
}

pub struct Builder {
    seed: Seed,
    index: u64,
    root_key: NodeKey,
    findings: Vec<records::Finding>,
    files: BTreeMap<String, Child>,
    waiting: Vec<Block>,
    waiting_bytes: usize,
    known: BTreeSet<Cid>,
    streams: BTreeMap<u32, Stream>,
    next: u32,
    root: Option<Child>,
}

impl Builder {
    pub fn new(seed: Seed, index: u64) -> Self {
        let root_key = build::root_key(&seed, index, None);
        Builder {
            seed,
            index,
            root_key,
            findings: vec![],
            files: Default::default(),
            waiting: vec![],
            waiting_bytes: 0,
            known: Default::default(),
            streams: Default::default(),
            next: 0,
            root: None,
        }
    }

    fn push(&mut self, (c, b): Block) {
        // The same bytes twice in a folder are one block.
        if self.known.insert(c) {
            self.waiting_bytes += b.len();
            self.waiting.push((c, b));
        }
    }

    /// Build one file. The name is normalized like the CLI's. Browsers do
    /// not say whether a file is executable, so none is marked so.
    pub fn add(&mut self, path: &str, data: &[u8]) -> Result<()> {
        let path = tree::nfc(path);
        let name = tree::segments(&path)?.last().copied().ok_or_else(|| Error::Invalid("empty path".into()))?.to_string();
        if self.files.contains_key(&path) {
            return Err(Error::Invalid(format!("two files are named {path:?}")));
        }
        let (c, blocks) = tree::build_file(&name, data, false, &tree::path_key(&self.root_key, &path)?)?;
        self.findings.extend(scan(&path, data).into_iter().map(|f| records::Finding { n: 0, path: f.path, line: f.line as u64, kind: f.kind }));
        for b in blocks {
            self.push(b);
        }
        self.files.insert(path, c);
        Ok(())
    }

    /// Build the directories. No file can be added after this.
    pub fn finish(&mut self) -> Result<()> {
        let files = std::mem::take(&mut self.files).into_iter().collect();
        let mut blocks = vec![];
        self.root = Some(tree::build_root(files, &self.root_key, &mut |b| blocks.push(b))?);
        for b in blocks {
            self.push(b);
        }
        Ok(())
    }

    pub fn waiting(&self) -> (usize, usize) {
        (self.waiting.len(), self.waiting_bytes)
    }

    /// Close a stream of the blocks waiting, at most `max` bytes of them
    /// (always one block). `None` when none wait.
    pub fn pack(&mut self, max: usize) -> Option<(u32, usize)> {
        let mut size = 0;
        let mut n = 0;
        for (_, b) in self.waiting.iter().take(STREAM_BLOCKS) {
            if n > 0 && size + b.len() > max {
                break;
            }
            size += b.len();
            n += 1;
        }
        if n == 0 {
            return None;
        }
        let blocks: Vec<Block> = self.waiting.drain(..n).collect();
        self.waiting_bytes -= size;
        let id = self.next;
        self.next += 1;
        self.streams.insert(id, Stream { cids: blocks.iter().map(|b| b.0).collect(), blocks });
        Some((id, size))
    }

    fn stream(&self, id: u32) -> Result<&Stream> {
        self.streams.get(&id).ok_or_else(|| Error::Invalid(format!("no stream {id}")))
    }

    /// The signed command that goes in the stream's header.
    pub fn command(&self, id: u32, instance: &str, now: u64) -> Result<String> {
        let target = kunai_core::wire::batch_target(&self.stream(id)?.cids);
        let cmd = build::sign_command(&self.seed.pin_key(self.index), instance, "stage", Some(target), now)?;
        Ok(kunai_core::util::b64url(&kunai_core::records::to_cbor(&cmd)))
    }

    /// The stream itself.
    pub fn body(&self, id: u32) -> Result<Vec<u8>> {
        let s = self.stream(id)?;
        let mut out = kunai_core::car::header(&s.cids);
        out.reserve(s.blocks.iter().map(|b| b.1.len() + 48).sum());
        for (c, b) in &s.blocks {
            kunai_core::car::put_block(&mut out, c, b);
        }
        Ok(out)
    }

    /// The stream arrived: forget its blocks.
    pub fn arrived(&mut self, id: u32) {
        self.streams.remove(&id);
    }

    pub fn root(&self) -> Option<&Child> {
        self.root.as_ref()
    }

    pub fn publish(&self, title: Option<String>, now: u64) -> Result<build::Prepared> {
        let root = self.root.as_ref().ok_or_else(|| Error::Invalid("the folder is not finished".into()))?;
        build::prepare_publish_tree(&self.seed, self.index, None, root, title, &self.findings, now)
    }
}

/// Possible secrets in one file: none if it is not text.
pub fn scan(path: &str, data: &[u8]) -> Vec<Found> {
    if data.contains(&0) {
        return vec![];
    }
    let hits = std::str::from_utf8(data).map(kunai_core::scan::scan).unwrap_or_default();
    hits.into_iter().map(|h| Found { path: path.into(), line: h.line, kind: h.kind.to_string() }).collect()
}

// --- For the page ---------------------------------------------------------------

/// Possible secrets in one file of a folder.
#[wasm_bindgen]
pub fn scan_file(path: &str, data: &[u8]) -> crate::R<JsValue> {
    crate::js(&scan(path, data))
}

#[wasm_bindgen]
pub struct Folder(Builder);

#[wasm_bindgen]
impl Folder {
    #[wasm_bindgen(constructor)]
    pub fn new(seed: &[u8], index: u32) -> crate::R<Folder> {
        Ok(Folder(Builder::new(crate::seed(seed)?, index as u64)))
    }

    pub fn add(&mut self, path: &str, data: &[u8]) -> crate::R<()> {
        self.0.add(path, data).map_err(crate::err)
    }

    pub fn finish(&mut self) -> crate::R<()> {
        self.0.finish().map_err(crate::err)
    }

    /// Bytes built and not yet in a stream.
    pub fn waiting(&self) -> f64 {
        self.0.waiting().1 as f64
    }

    pub fn waiting_blocks(&self) -> usize {
        self.0.waiting().0
    }

    /// Close a stream: `[id, bytes]`, or nothing when no block waits.
    pub fn pack(&mut self, max: usize) -> Vec<u32> {
        self.0.pack(max).map(|(id, n)| vec![id, n as u32]).unwrap_or_default()
    }

    pub fn command(&self, id: u32, instance: &str, now: f64) -> crate::R<String> {
        self.0.command(id, instance, now as u64).map_err(crate::err)
    }

    pub fn body(&self, id: u32) -> crate::R<Vec<u8>> {
        self.0.body(id).map_err(crate::err)
    }

    pub fn arrived(&mut self, id: u32) {
        self.0.arrived(id)
    }

    /// The root tree's CID, once finished.
    pub fn root(&self) -> Option<String> {
        self.0.root().map(|c| c.cid.to_string())
    }

    /// The signed publish of the finished folder.
    pub fn publish(&self, title: Option<String>, now: f64) -> crate::R<JsValue> {
        crate::prepared(self.0.publish(title, now as u64).map_err(crate::err)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kunai_cli::repo::FileNode;

    fn write(root: &std::path::Path, files: &[(&str, &[u8])]) {
        for (p, b) in files {
            let f = root.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, b).unwrap();
        }
    }

    fn sample() -> Vec<(&'static str, &'static [u8])> {
        let big: &'static [u8] = Box::leak((0..3_000_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect::<Vec<_>>().into_boxed_slice());
        vec![
            ("README.md", b"# hi\n"),
            ("src/main.rs", b"fn main() {}\n"),
            ("src/deep/er/x.txt", b"x"),
            ("src/copy.rs", b"fn main() {}\n"),
            ("caf\u{e9}.txt", b"nfc"),
            ("empty", b""),
            ("assets/big.bin", big),
        ]
    }

    /// The browser's builder and the CLI's give the same tree, block for
    /// block, and the streams hold every block of the version.
    #[test]
    fn same_tree_as_the_cli() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), &sample());
        let (files, _) = kunai_cli::dir::read_dir(d.path(), kunai_cli::dir::Keep::Source).unwrap();
        let seed = Seed::generate();
        let cli = kunai_cli::repo::build_files(&files, &build::root_key(&seed, 7, None)).unwrap();
        let mut b = Builder::new(seed, 7);
        let mut sent = BTreeMap::new();
        let mut biggest = 0;
        for (p, n) in files.iter().rev() {
            let FileNode::File { data, .. } = n else { panic!() };
            b.add(p, data).unwrap();
            while b.waiting().1 > 1 << 20 {
                take(&mut b, &mut sent, &mut biggest);
            }
        }
        b.finish().unwrap();
        while b.waiting().0 > 0 {
            take(&mut b, &mut sent, &mut biggest);
        }
        assert_eq!(b.root().unwrap(), &cli.root);
        assert_eq!(sent, cli.blocks.into_iter().collect::<BTreeMap<_, _>>());
        assert!(biggest <= 2 << 20, "{biggest}");
        assert_eq!(b.publish(Some("t".into()), 1).unwrap().content_cid, b.root().unwrap().cid);
        // Two files with the same bytes are two blocks: each has its own key.
        assert_eq!(sample().iter().filter(|f| f.1 == b"fn main() {}\n").count(), 2);
        assert_ne!(b.files_cid("src/main.rs"), b.files_cid("src/copy.rs"));
    }

    impl Builder {
        fn files_cid(&self, path: &str) -> Cid {
            let (name, data) = sample().into_iter().find(|f| f.0 == path).unwrap();
            tree::build_file(path.rsplit('/').next().unwrap(), data, false, &tree::path_key(&self.root_key, name).unwrap()).unwrap().0.cid
        }
    }

    fn take(b: &mut Builder, sent: &mut BTreeMap<Cid, Vec<u8>>, biggest: &mut usize) {
        let (id, n) = b.pack(1 << 20).unwrap();
        *biggest = (*biggest).max(n);
        let mut d = kunai_core::car::Decoder::new(1 << 20);
        d.feed(&b.body(id).unwrap());
        while let Some((c, x)) = d.next_block().unwrap() {
            kunai_core::cids::check(&c, &x).unwrap();
            assert!(sent.insert(c, x).is_none());
        }
        b.arrived(id);
        assert!(b.body(id).is_err());
    }

    #[test]
    fn names_the_cli_would_refuse_are_refused() {
        let mut b = Builder::new(Seed::generate(), 0);
        b.add("cafe\u{301}.txt", b"x").unwrap();
        assert!(b.add("caf\u{e9}.txt", b"y").is_err());
        assert!(b.add("a/.git/x", b"y").is_err());
        assert!(b.add("../x", b"y").is_err());
        assert_eq!(scan("a/b", b"x\nAWS_KEY=AKIAIOSFODNN7EXAMPLQ\n").len(), kunai_core::scan::scan("x\nAWS_KEY=AKIAIOSFODNN7EXAMPLQ\n").len());
    }
}
