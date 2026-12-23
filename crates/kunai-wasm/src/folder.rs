//! A folder pinned from the browser. The page reads one file at a time and
//! hands it over; this builds the file's sealed blocks,
//! packs them into signed CAR streams for `POST /api/v1/stage/car`, and
//! forgets them once the page says a stream has arrived. Only the entries
//! (name, size, hashes) of files already sent are kept, so a folder is
//! never in memory whole. Everything is built by kunai-core, as in the CLI.

use kunai_core::build;
use crate::outbox::Outbox;
#[cfg(test)]
use kunai_core::cids::Cid;
use kunai_core::keys::{NodeKey, Seed};
use kunai_core::records;
use kunai_core::tree::{self, Child};
use kunai_core::{Error, Result};
use std::collections::BTreeMap;
use wasm_bindgen::prelude::*;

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
    out: Outbox,
    root: Option<Child>,
}

impl Builder {
    pub fn new(seed: Seed, index: u64) -> Self {
        let root_key = build::root_key(&seed, index, None);
        Builder {
            out: Outbox::new(&seed, index),
            seed,
            index,
            root_key,
            findings: vec![],
            files: Default::default(),
            root: None,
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
            self.out.push(b);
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
            self.out.push(b);
        }
        Ok(())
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
        self.0.out.waiting().1 as f64
    }

    pub fn waiting_blocks(&self) -> usize {
        self.0.out.waiting().0
    }

    /// Close a stream: `[id, bytes]`, or nothing when no block waits.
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
            // The CLI leaves the large one on the disk.
            let data = match n {
                FileNode::File { data, .. } => data.clone(),
                FileNode::Disk { path, .. } => std::fs::read(path).unwrap(),
                FileNode::Symlink(_) => panic!(),
            };
            b.add(p, &data).unwrap();
            while b.out.waiting().1 > 1 << 20 {
                take(&mut b, &mut sent, &mut biggest);
            }
        }
        b.finish().unwrap();
        while b.out.waiting().0 > 0 {
            take(&mut b, &mut sent, &mut biggest);
        }
        assert_eq!(b.root().unwrap(), &cli.root);
        assert!(cli.pieces.len() > 2, "the large file's chunks are made when they are sent");
        use kunai_cli::pieces::Stock;
        let stock = cli.stock();
        let all: BTreeMap<Cid, Vec<u8>> = cli.blocks.keys().chain(cli.pieces.keys()).map(|c| (*c, stock.block(c).unwrap().into_owned())).collect();
        assert!(sent == all, "other blocks than the CLI's");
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
        let (id, n) = b.out.pack(1 << 20).unwrap();
        *biggest = (*biggest).max(n);
        let mut d = kunai_core::car::Decoder::new(1 << 20);
        d.feed(&b.out.body(id).unwrap());
        while let Some((c, x)) = d.next_block().unwrap() {
            kunai_core::cids::check(&c, &x).unwrap();
            assert!(sent.insert(c, x).is_none());
        }
        b.out.arrived(id);
        assert!(b.out.body(id).is_err());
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
