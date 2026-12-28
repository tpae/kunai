//! What two versions have different, worked out in the page: it fetches the
//! folders that differ, level by level, and every one is checked and opened
//! here. Folders that are the same block are not read.

use crate::{EntryOut, R, Step, Version, answer, cid, entry_out, err};
use kunai_core::cids::{self, Cid};
use kunai_core::tree::{self, Child, Kind};
use serde::Serialize;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use wasm_bindgen::prelude::*;

type Kids = BTreeMap<String, Child>;

#[derive(Serialize, Clone)]
pub struct ChangeOut {
    path: String,
    /// `added`, `deleted`, or `modified`.
    change: &'static str,
    old: Option<EntryOut>,
    new: Option<EntryOut>,
    /// Only the mode or the kind of file differs.
    same_bytes: bool,
}

#[derive(Serialize)]
struct Changes {
    changes: Vec<ChangeOut>,
}

/// The files that differ between an old version and a new one.
#[wasm_bindgen]
pub struct Compare {
    /// Pairs of folders still to be read.
    todo: Vec<(String, Option<Child>, Option<Child>)>,
    out: Vec<ChangeOut>,
    blocks: HashMap<Cid, Vec<u8>>,
    /// Both versions, until their roots are here.
    tops: Option<Box<(Version, Version)>>,
}

#[wasm_bindgen]
impl Compare {
    #[wasm_bindgen(constructor)]
    pub fn new(old: &Version, new: &Version) -> Compare {
        Compare { todo: vec![], out: vec![], blocks: HashMap::new(), tops: Some(Box::new((old.again(), new.again()))) }
    }

    pub fn put(&mut self, cid_s: &str, bytes: Vec<u8>) -> R<()> {
        let c = cid(cid_s)?;
        cids::check(&c, &bytes).map_err(err)?;
        self.blocks.insert(c, bytes);
        Ok(())
    }

    /// `{need: [cid, ...]}` until it is done, then `{changes}`, by path.
    pub fn step(&mut self) -> R<JsValue> {
        answer(match self.run().map_err(err)? {
            Some(need) => Step::Need(need),
            None => {
                self.out.sort_by(|a, b| a.path.cmp(&b.path));
                Step::Done(Changes { changes: self.out.clone() })
            }
        })
    }
}

impl Compare {
    fn run(&mut self) -> kunai_core::Result<Option<Vec<Cid>>> {
        if let Some(t) = &self.tops {
            let top = |v: &Version| look(&self.blocks, |src| v.access.top(src, &v.record));
            match (top(&t.0)?, top(&t.1)?) {
                (Ok(a), Ok(b)) => {
                    self.tops = None;
                    self.entry(String::new(), a, b);
                }
                (a, b) => return Ok(Some([a.err(), b.err()].into_iter().flatten().collect())),
            }
        }
        let (mut need, mut waiting) = (std::collections::BTreeSet::new(), vec![]);
        while let Some((path, old, new)) = self.todo.pop() {
            if matches!((&old, &new), (Some(a), Some(b)) if a.cid == b.cid) {
                continue;
            }
            let list = |c: &Option<Child>| match c {
                Some(c) => look(&self.blocks, |src| {
                    let node = tree::load_node(src, &c.cid, &c.key)?;
                    Ok(tree::list_dir(src, &node)?.into_iter().map(|c| (c.entry.name.clone(), c)).collect::<Kids>())
                }),
                None => Ok(Ok(Kids::new())),
            };
            match (list(&old)?, list(&new)?) {
                (Ok(a), Ok(b)) => self.pair(&path, a, b),
                (a, b) => {
                    need.extend([a.err(), b.err()].into_iter().flatten());
                    waiting.push((path, old, new));
                }
            }
        }
        self.todo = waiting;
        Ok((!need.is_empty()).then(|| need.into_iter().collect()))
    }

    /// Compare two folders of which every entry is known.
    fn pair(&mut self, path: &str, mut a: Kids, b: Kids) {
        let at = |n: &str| if path.is_empty() { n.to_string() } else { format!("{path}/{n}") };
        for (n, new) in b {
            let old = a.remove(&n);
            self.entry(at(&n), old, Some(new));
        }
        for (n, old) in a {
            self.entry(at(&n), Some(old), None);
        }
    }

    fn entry(&mut self, path: String, old: Option<Child>, new: Option<Child>) {
        let dir = |c: &Option<Child>| c.as_ref().is_some_and(|c| c.entry.kind == Kind::Dir);
        if dir(&old) || dir(&new) {
            let (od, of) = if dir(&old) { (old, None) } else { (None, old) };
            let (nd, nf) = if dir(&new) { (new, None) } else { (None, new) };
            self.todo.push((path.clone(), od, nd));
            if of.is_some() || nf.is_some() {
                self.entry(path, of, nf);
            }
            return;
        }
        let same_bytes = matches!((&old, &new), (Some(a), Some(b)) if a.entry.git == b.entry.git);
        let same = same_bytes && matches!((&old, &new), (Some(a), Some(b)) if tree::kind_name(a) == tree::kind_name(b));
        if same {
            return;
        }
        let change = match (&old, &new) {
            (None, _) => "added",
            (_, None) => "deleted",
            _ => "modified",
        };
        self.out.push(ChangeOut { path, change, old: old.as_ref().map(entry_out), new: new.as_ref().map(entry_out), same_bytes });
    }
}

/// Run `f` over the blocks that are here, or name the one it lacks.
fn look<T>(blocks: &HashMap<Cid, Vec<u8>>, f: impl FnOnce(&mut tree::Fetch) -> kunai_core::Result<T>) -> kunai_core::Result<Result<T, Cid>> {
    let lacks = RefCell::new(None);
    let mut src = |c: &Cid| {
        blocks.get(c).cloned().ok_or_else(|| {
            *lacks.borrow_mut() = Some(*c);
            kunai_core::Error::Invalid(format!("block {c} not fetched yet"))
        })
    };
    let r = f(&mut src);
    match (r, lacks.into_inner()) {
        (Ok(v), _) => Ok(Ok(v)),
        (Err(_), Some(c)) => Ok(Err(c)),
        (Err(e), None) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Access;
    use kunai_core::build;
    use kunai_core::keys::Seed;

    #[test]
    fn what_differs_and_nothing_else_is_read() {
        let seed = Seed::generate();
        let key = seed.root_key(0, 0);
        let mut blocks: HashMap<Cid, Vec<u8>> = HashMap::new();
        let mut version = |files: &[(&str, &str, bool)]| {
            let kids = files.iter().map(|(p, text, exec)| {
                let (c, b) = tree::build_file(p.rsplit('/').next().unwrap(), text.as_bytes(), *exec, &tree::path_key(&key, p).unwrap()).unwrap();
                blocks.extend(b);
                (p.to_string(), c)
            });
            let kids = kids.collect();
            let mut sink = vec![];
            let root = tree::build_root(kids, &key, &mut |b| sink.push(b)).unwrap();
            blocks.extend(sink);
            let p = build::prepare_publish_tree(&seed, 0, None, &root, None, &[], 5).unwrap();
            Version::new(&Access::owner(seed.as_bytes(), 0).unwrap(), &p.version_cid.to_string(), &p.body.version).unwrap()
        };
        let old = version(&[
            ("same/x/y", "1", false),
            ("d/a", "1", false),
            ("d/b", "1", false),
            ("gone/deep/f", "1", false),
            ("file", "1", false),
            ("run", "1", false),
        ]);
        let new = version(&[
            ("same/x/y", "1", false),
            ("d/a", "2", false),
            ("d/b", "1", false),
            ("new/f", "1", false),
            ("file/now/dir", "1", false),
            ("run", "1", true),
        ]);
        let mut c = Compare::new(&old, &new);
        let (mut fetched, mut rounds) = (0, 0);
        while let Some(need) = c.run().unwrap() {
            rounds += 1;
            for n in need {
                c.blocks.insert(n, blocks[&n].clone());
                fetched += 1;
            }
        }
        c.out.sort_by(|a, b| a.path.cmp(&b.path));
        let got: Vec<_> = c.out.iter().map(|x| (x.path.as_str(), x.change, x.same_bytes)).collect();
        assert_eq!(
            got,
            [
                ("d/a", "modified", false),
                ("file", "deleted", false),
                ("file/now/dir", "added", false),
                ("gone/deep/f", "deleted", false),
                ("new/f", "added", false),
                ("run", "modified", true)
            ]
        );
        // Both roots, d twice, gone and gone/deep, new, file and file/now.
        assert_eq!((fetched, rounds), (9, 3));
        assert!(Compare::new(&old, &old).run().is_ok());
    }
}
