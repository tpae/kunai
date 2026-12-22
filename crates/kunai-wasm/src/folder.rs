//! A folder pinned from the browser. The page reads one file at a time and
//! hands it over; this builds the file's blocks (sealed, for a private pin),
//! packs them into signed CAR streams for `POST /api/v1/stage/car`, and
//! forgets them once the page says a stream has arrived. Only the entries
//! (name, size, hashes) of files already sent are kept, so a folder is
//! never in memory whole. Everything is built by kunai-core, as in the CLI.

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use kunai_core::build;
use kunai_core::cids::Cid;
use kunai_core::keys::Seed;
use kunai_core::tree::{self, Block, Child, Sealing};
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

/// Something that looks like a secret in a file of a public folder.
#[derive(serde::Serialize, Debug, PartialEq, Eq)]
pub struct Found {
    pub path: String,
    pub line: usize,
    pub kind: String,
}

pub struct Builder {
    seed: Seed,
    index: u64,
    seal: Option<Sealing>,
    files: BTreeMap<String, Child>,
    waiting: Vec<Block>,
    waiting_bytes: usize,
    known: BTreeSet<Cid>,
    streams: BTreeMap<u32, Stream>,
    next: u32,
    root: Option<Child>,
}

impl Builder {
    pub fn new(seed: Seed, index: u64, private: bool) -> Self {
        let seal = private.then(|| build::sealing(&seed, index, 0));
        Builder {
            seed,
            index,
            seal,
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
        let (c, blocks) = tree::build_file(&name, data, false, self.seal.as_ref())?;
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
        self.root = Some(tree::build_root(files, self.seal.as_ref(), &mut |b| blocks.push(b))?);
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
        build::prepare_publish_tree(&self.seed, self.index, None, root, title, self.seal.is_some(), now)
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

// --- What is left out ---------------------------------------------------------

/// Why a file is left out unless it is ticked, and the path (a folder or
/// the file itself) that is left out as one.
#[derive(serde::Serialize, Debug, PartialEq, Eq, PartialOrd, Ord, Clone)]
pub struct Skip {
    pub at: String,
    pub why: &'static str,
}

const BUILD_DIRS: &[&str] = &["target", "node_modules", "__pycache__", ".venv", "venv", ".next", ".gradle", ".tox", ".parcel-cache"];
const SYSTEM: &[&str] = &[".ds_store", "thumbs.db", "desktop.ini"];

fn secret_name(n: &str) -> bool {
    let n = n.to_ascii_lowercase();
    if n == ".env" || n.starts_with(".env.") {
        return !["example", "sample", "template", "dist"].iter().any(|s| n.ends_with(s));
    }
    ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", ".netrc", ".npmrc", ".pypirc"].contains(&n.as_str())
        || [".pem", ".key", ".p12", ".pfx", ".keystore"].iter().any(|s| n.ends_with(s))
}

/// Decides which files of a folder are left out by default. Git's own
/// folder always is. Then what its `.gitignore` files name, as in the CLI,
/// and build output, system files and files whose names say they hold
/// secrets.
pub struct Picker {
    /// `.gitignore` files by the directory they are in (`""` for the root).
    rules: BTreeMap<String, Gitignore>,
}

impl Picker {
    pub fn new(ignores: &[(String, String)]) -> Self {
        let mut rules = BTreeMap::new();
        for (path, text) in ignores {
            let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
            let mut b = GitignoreBuilder::new("");
            for line in text.strip_prefix('\u{feff}').unwrap_or(text).lines() {
                let _ = b.add_line(None, line);
            }
            if let Ok(g) = b.build() {
                rules.insert(dir.to_string(), g);
            }
        }
        Picker { rules }
    }

    /// Whether the nearest `.gitignore` with something to say about `path`
    /// excludes it.
    fn ignored(&self, path: &str, is_dir: bool) -> bool {
        let mut dir = path;
        loop {
            dir = dir.rsplit_once('/').map_or("", |(d, _)| d);
            if let Some(g) = self.rules.get(dir) {
                let rel = if dir.is_empty() { path } else { &path[dir.len() + 1..] };
                match g.matched(rel, is_dir) {
                    ignore::Match::Ignore(_) => return true,
                    ignore::Match::Whitelist(_) => return false,
                    ignore::Match::None => {}
                }
            }
            if dir.is_empty() {
                return false;
            }
        }
    }

    pub fn skip(&self, path: &str) -> Option<Skip> {
        let mut end = 0;
        loop {
            let next = path[end..].find('/').map(|i| end + i);
            let (at, is_dir) = (&path[..next.unwrap_or(path.len())], next.is_some());
            let name = at.rsplit('/').next().unwrap_or(at);
            let why = if name.eq_ignore_ascii_case(".git") {
                Some("Git history")
            } else if is_dir && BUILD_DIRS.contains(&name) {
                Some("Build output")
            } else if SYSTEM.contains(&name.to_ascii_lowercase().as_str()) {
                Some("System file")
            } else if !is_dir && secret_name(name) {
                Some("May hold secrets")
            } else if self.ignored(at, is_dir) {
                Some("In .gitignore")
            } else {
                None
            };
            if let Some(why) = why {
                return Some(Skip { at: at.into(), why });
            }
            end = next? + 1;
        }
    }
}

// --- For the page ---------------------------------------------------------------

/// `[at, why]` for each path left out, null for the others. `ignores` is
/// `[path, text]` of every `.gitignore` in the folder.
#[wasm_bindgen]
pub fn left_out(paths: Vec<String>, ignore_paths: Vec<String>, ignore_texts: Vec<String>) -> crate::R<JsValue> {
    let p = Picker::new(&ignore_paths.into_iter().zip(ignore_texts).collect::<Vec<_>>());
    crate::js(&paths.iter().map(|x| p.skip(x)).collect::<Vec<_>>())
}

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
    pub fn new(seed: &[u8], index: u32, private: bool) -> crate::R<Folder> {
        Ok(Folder(Builder::new(crate::seed(seed)?, index as u64, private)))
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

    /// The browser's builder and the CLI's give the same root, public and
    /// private, and the streams hold every block of the version.
    #[test]
    fn same_root_as_the_cli() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), &sample());
        let (files, _) = kunai_cli::dir::read_dir(d.path(), true).unwrap();
        for private in [false, true] {
            let seed = Seed::generate();
            let seal = private.then(|| build::sealing(&seed, 7, 0));
            let cli = kunai_cli::repo::build_files(&files, seal.as_ref()).unwrap();
            let mut b = Builder::new(Seed::from_slice(seed.as_bytes()).unwrap(), 7, private);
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
            assert_eq!(b.root().unwrap(), &cli.root, "private: {private}");
            assert_eq!(sent, cli.blocks.into_iter().collect::<BTreeMap<_, _>>());
            assert!(biggest <= 2 << 20, "{biggest}");
            assert_eq!(b.publish(Some("t".into()), 1).unwrap().content_cid, b.root().unwrap().cid);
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

    /// With the same ignore files, the files ticked by default are the ones
    /// the CLI reads, but for those the canvas leaves out by name.
    #[test]
    fn leaves_out_what_the_cli_does() {
        let d = tempfile::tempdir().unwrap();
        let all: &[(&str, &[u8])] = &[
            (".gitignore", b"*.log\n/dist\nsub/only-here\n!keep.log\n# note\nweird\\ name\n"),
            ("sub/.gitignore", b"!wanted.log\nlocal/\n"),
            ("a.log", b"x"),
            ("keep.log", b"x"),
            ("dist/x.js", b"x"),
            ("sub/dist/x.js", b"x"),
            ("sub/wanted.log", b"x"),
            ("sub/other.log", b"x"),
            ("sub/only-here", b"x"),
            ("sub/local/deep/f", b"x"),
            ("local/f", b"x"),
            ("weird name", b"x"),
            ("src/main.rs", b"x"),
            (".hidden", b"x"),
            (".github/workflows/ci.yml", b"x"),
            (".git/config", b"x"),
        ];
        write(d.path(), all);
        let cli: Vec<String> = kunai_cli::dir::read_dir(d.path(), true).unwrap().0.into_keys().collect();
        let ignores: Vec<_> = all.iter().filter(|(p, _)| p.ends_with(".gitignore")).map(|(p, t)| (p.to_string(), String::from_utf8(t.to_vec()).unwrap())).collect();
        let p = Picker::new(&ignores);
        let mut ours: Vec<String> = all.iter().filter(|(x, _)| p.skip(x).is_none()).map(|(x, _)| x.to_string()).collect();
        ours.sort();
        assert_eq!(ours, cli);
        assert_eq!(p.skip("dist/x.js"), Some(Skip { at: "dist".into(), why: "In .gitignore" }));
    }

    #[test]
    fn leaves_out_by_name() {
        let p = Picker::new(&[]);
        let why = |x: &str| p.skip(x).map(|s| (s.at, s.why));
        assert_eq!(why(".git/objects/ab/cd"), Some((".git".into(), "Git history")));
        assert_eq!(why("web/node_modules/x/y.js"), Some(("web/node_modules".into(), "Build output")));
        assert_eq!(why("target/debug/app"), Some(("target".into(), "Build output")));
        assert_eq!(why("sub/.env"), Some(("sub/.env".into(), "May hold secrets")));
        assert_eq!(why("sub/.DS_Store"), Some(("sub/.DS_Store".into(), "System file")));
        for x in [".env.example", "target", "src/env.rs", "keys.rs"] {
            assert_eq!(why(x), None, "{x}");
        }
    }

    #[test]
    fn names_the_cli_would_refuse_are_refused() {
        let mut b = Builder::new(Seed::generate(), 0, false);
        b.add("cafe\u{301}.txt", b"x").unwrap();
        assert!(b.add("caf\u{e9}.txt", b"y").is_err());
        assert!(b.add("a/.git/x", b"y").is_err());
        assert!(b.add("../x", b"y").is_err());
        assert_eq!(scan("a/b", b"x\nAWS_KEY=AKIAIOSFODNN7EXAMPLQ\n").len(), kunai_core::scan::scan("x\nAWS_KEY=AKIAIOSFODNN7EXAMPLQ\n").len());
    }
}
