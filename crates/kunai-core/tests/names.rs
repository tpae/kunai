//! Names, graphs and re-keying over several branches (SPEC.md, "History as a
//! graph").

use kunai_core::build::{self, Commit, Draft, Made, Parent};
use kunai_core::cids::Cid;
use kunai_core::fetch::{self, Source, Which};
use kunai_core::keys::Seed;
use kunai_core::names::{self, Names, Ref};
use kunai_core::pinid::PinId;
use kunai_core::records::{HeadRecord, Meta, Signed, VersionRecord};
use kunai_core::tree::{self, Change, Child};
use kunai_core::verify::{self, PinState};
use kunai_core::{Error, git, rekey};
use std::cell::RefCell;
use std::collections::BTreeMap;

const NOW: u64 = 1_766_500_000;

/// A store and what a client does with it.
struct Pin {
    seed: Seed,
    blocks: RefCell<BTreeMap<Cid, Vec<u8>>>,
    ipns: Vec<u8>,
    state: Option<PinState>,
}

impl Source for Pin {
    fn ipns(&self, _: &PinId) -> kunai_core::Result<Vec<u8>> {
        Ok(self.ipns.clone())
    }
    fn block(&self, cid: &Cid) -> kunai_core::Result<Vec<u8>> {
        self.blocks.borrow().get(cid).cloned().ok_or_else(|| Error::Invalid(format!("no block {cid}")))
    }
}

fn fields(msg: &str) -> git::Fields {
    git::Fields { author: b"A <a@b> 1 +0000".to_vec(), committer: b"A <a@b> 1 +0000".to_vec(), headers: vec![], message: msg.as_bytes().to_vec() }
}

impl Pin {
    fn new() -> Pin {
        Pin { seed: Seed::generate(), blocks: Default::default(), ipns: vec![], state: None }
    }
    fn id(&self) -> PinId {
        self.seed.pin_key(0).pin_id()
    }
    fn names(&self) -> Names {
        build::names_of(&self.seed, 0, self.state.as_ref()).unwrap()
    }
    fn put(&self, b: Vec<tree::Block>) {
        self.blocks.borrow_mut().extend(b);
    }
    /// The root of version `v`, raised to what the pin asks of new versions.
    fn base(&self, v: Option<&Made>) -> Child {
        let names = self.names();
        let Some(v) = v else {
            let (r, b) = tree::build_dir("", vec![], &self.seed.root_key(0, names.epoch)).unwrap();
            self.put(b);
            return r;
        };
        let rec = verify::verify_version(&self.id(), &v.cid, &self.block(&v.cid).unwrap()).unwrap();
        let key = self.seed.root_key(0, rec.enc.epoch);
        let mut src = |c: &Cid| self.block(c);
        let node = tree::load_node(&mut src, &rec.tree.unwrap(), &key).unwrap();
        let (oid, size) = tree::node_summary(&mut src, &node).unwrap();
        let root = kunai_core::access::root_child(rec.tree.unwrap(), key, size, oid);
        let mut sink = |b| {
            self.put(vec![b]);
            Ok(())
        };
        rekey::raise(&self.seed, 0, &names, &root, &mut tree::Through { src: &mut src, sink: &mut sink }).unwrap()
    }
    fn commit(&self, n: u64, parents: &[&Made], path: &str, text: &str) -> Made {
        let base = self.base(parents.first().copied());
        let floors = tree::Floors(self.names().rekeyed.iter().map(|r| (r.path.clone(), r.epoch)).collect());
        let mut src = |c: &Cid| self.block(c);
        let key = tree::PathKeys::new(&base).starting_at(floors.clone()).key(&mut src, path).unwrap();
        let (c, b) = tree::build_file(path.rsplit('/').next().unwrap(), text.as_bytes(), false, &key).unwrap();
        self.put(b);
        let (root, b) = tree::apply_with(&mut src, &base, &floors, vec![Change::Put(path.into(), c)]).unwrap();
        self.put(b);
        let ps: Vec<Parent> = parents.iter().map(|p| Parent { cid: p.cid, id: p.id, epoch: 0, findings: &p.findings }).collect();
        let c = Commit { root, title: Some(text.into()), fields: fields(text), findings: vec![] };
        let m = build::prepare_commit(&self.seed, 0, n, &ps, &c, NOW).unwrap();
        self.put(vec![(m.cid, m.bytes.clone())]);
        m
    }
    fn publish(&mut self, names: &Names, fallback: Cid) {
        let (cid, bytes, ipns, _) = build::prepare_head(&self.seed, 0, self.state.as_ref(), names, fallback, NOW).unwrap();
        self.put(vec![(cid, bytes)]);
        self.ipns = ipns;
        self.state = Some(fetch::latest(self, &self.id(), NOW).unwrap().0);
    }
    /// Move names and publish.
    fn point(&mut self, last: u64, to: &[(&str, &Made)]) {
        let mut n = self.names();
        n.last = last;
        for (name, m) in to {
            n.refs.insert(name.to_string(), Ref::commit(m.cid, m.id));
        }
        self.publish(&n, to[0].1.cid);
    }
}

#[test]
fn a_merge_is_a_version_with_the_commit_id_git_gives_it() {
    let mut p = Pin::new();
    let a = p.commit(1, &[], "f", "a");
    let b = p.commit(2, &[&a], "f", "b");
    let c = p.commit(3, &[&a], "g", "c");
    let d = p.commit(4, &[&a], "h", "d");
    let m = p.commit(5, &[&b, &c, &d], "m", "octopus");
    p.point(5, &[("refs/heads/main", &m), ("refs/heads/dev", &c)]);
    let rec = verify::verify_version(&p.id(), &m.cid, &m.bytes).unwrap();
    assert_eq!((rec.schema, rec.n, rec.prev), (3, 5, Some(b.cid)));
    assert_eq!(rec.parents, Some(vec![c.cid, d.cid]));
    // Recomputed by git's own rule from the parents' commit IDs.
    let access = kunai_core::access::Access::Owner { seed: p.seed.clone(), index: 0 };
    let parents = fetch::parent_commits(&p, &p.id(), &rec, &access).unwrap().unwrap();
    assert_eq!(parents, [b.id, c.id, d.id]);
    let root = p.base(Some(&m));
    let f = fields("octopus");
    assert_eq!(m.id, git::commit_id(&root.entry.oid(), &parents, &f.author, &f.committer, &f.headers, &f.message));
    let meta = verify::open_meta(&rec, &p.seed.root_key(0, 0)).unwrap();
    verify::check_tree_git(&rec, &meta, &root.entry.oid(), &parents).unwrap();
    assert!(verify::check_tree_git(&rec, &meta, &root.entry.oid(), &[b.id, d.id, c.id]).is_err(), "the order of parents counts");
    // The walk finds every version once, the newest number first.
    let all = fetch::walk(&p, &p.id(), (m.cid, rec), None).unwrap();
    assert_eq!(all.iter().map(|v| v.1.n).collect::<Vec<_>>(), [5, 4, 3, 2, 1]);
    for n in 1..=5 {
        assert_eq!(fetch::at(&p, &p.id(), Which::Number(n), NOW).unwrap().version.n, n);
    }
}

#[test]
fn names_are_sealed_and_bound_to_the_record() {
    let mut p = Pin::new();
    let a = p.commit(1, &[], "f", "a");
    let b = p.commit(2, &[&a], "f", "b");
    p.point(2, &[("refs/heads/main", &a), ("refs/heads/very-secret-name", &b), ("refs/tags/hidden", &a)]);
    let head = p.block(&p.state.as_ref().unwrap().head_record).unwrap();
    for word in ["very-secret-name", "hidden", "refs/", "heads"] {
        assert!(!head.windows(word.len()).any(|w| w == word.as_bytes()), "{word} is in the clear");
    }
    for id in [a.id, b.id] {
        assert!(!head.windows(20).any(|w| w == id), "a commit ID is in the clear");
    }
    // A holder of one folder's key gets a version by handle and nothing else.
    let root = p.seed.root_key(0, 0);
    let h = names::handle(&root, "refs/heads/very-secret-name");
    assert_eq!(fetch::at(&p, &p.id(), Which::Name(h), NOW).unwrap().version.n, 2);
    let gone = fetch::at(&p, &p.id(), Which::Name([7; 16]), NOW).unwrap_err();
    assert!(gone.to_string().contains("turned off"), "as an ended link: {gone}");
    let folder = root.child("src", 0);
    assert_ne!(names::handle(&folder, "refs/heads/very-secret-name"), h);
    assert!(Names::open(p.state.as_ref().unwrap(), &folder).is_err());
    assert_ne!(names::handle(&p.seed.root_key(0, 1), "refs/heads/very-secret-name"), h, "a re-keyed pin has other handles");
    // What a wrong record looks like, signed by the owner all the same.
    let good = HeadRecord::decode_verified(&p.state.as_ref().unwrap().head_record, &head).unwrap();
    let state = |f: &dyn Fn(&mut HeadRecord)| {
        let mut h = good.clone();
        f(&mut h);
        let h = h.sign_with(&p.seed.pin_key(0));
        verify::verify_head(&p.id(), &h.to_block().0, &h.encode())
            .and_then(|h| Names::open(&PinState { names: h.names, version: h.head, ..p.state.clone().unwrap() }, &root))
    };
    state(&|_| {}).unwrap();
    assert!(state(&|h| h.names.as_mut().unwrap().refs.swap(0, 1)).is_err(), "out of order");
    assert!(state(&|h| h.names.as_mut().unwrap().refs.truncate(2)).is_err(), "a name without a version");
    assert!(state(&|h| h.names.as_mut().unwrap().refs[0].0[0] ^= 1).is_err(), "another handle");
    assert!(state(&|h| h.head = b.cid).is_err(), "the default branch points elsewhere");
    assert!(state(&|h| h.schema = 2).is_err(), "schema 2 has no names");
    assert!(state(&|h| h.names = None).is_err(), "schema 3 has them");
}

/// The records of before are read as they were signed, and the first change
/// puts names on top of them.
#[test]
fn a_pin_from_before_has_one_branch() {
    let mut p = Pin::new();
    let key = p.seed.pin_key(0);
    let draft = |t: &'static str| Draft {
        text: t.as_bytes(),
        meta: Meta { title: None, mime: "text/plain".into(), lang: None, git: git::unstamped() },
        findings: vec![],
    };
    // Version 1 as an older kunai signed it.
    let one = build::prepare_publish(&p.seed, 0, None, &draft("one"), NOW).unwrap();
    let mut v: VersionRecord = VersionRecord::decode_verified(&one.version_cid, &one.body.version).unwrap();
    v.schema = 2;
    let v = v.sign_with(&key);
    let h = HeadRecord { schema: 2, pin: key.public().to_vec(), seq: 1, head: v.to_block().0, names: None, sig: vec![] }.sign_with(&key);
    p.put(vec![v.to_block(), h.to_block(), (one.content_cid, one.body.content.clone().unwrap())]);
    p.ipns = kunai_core::ipns::IpnsRecord::sign(&key, &h.to_block().0, 1, NOW + 1000, 1).encode();
    let st = fetch::latest(&p, &p.id(), NOW).unwrap().0;
    p.state = Some(st.clone());
    let n = p.names();
    assert_eq!((n.default.as_deref(), n.refs.len(), n.last), (Some(names::MAIN), 1, 1));
    let two = build::prepare_publish(&p.seed, 0, Some(&st), &draft("two"), NOW + 1).unwrap();
    p.put(vec![(two.version_cid, two.body.version.clone()), (two.head_cid, two.body.head.clone()), (two.content_cid, two.body.content.clone().unwrap())]);
    p.ipns = two.body.ipns.clone();
    let st = fetch::latest(&p, &p.id(), NOW).unwrap().0;
    assert_eq!((st.latest_n, st.last_n(), st.names.as_ref().unwrap().replaces), (2, 2, Some(h.to_block().0)));
    let access = kunai_core::access::Access::Owner { seed: p.seed.clone(), index: 0 };
    for (n, text) in [(1, "one"), (2, "two")] {
        assert_eq!(fetch::read(&p, &p.id(), Which::Number(n), &access, NOW).unwrap().text, text.as_bytes());
    }
}

/// After a re-key made on one branch the old key opens no version made
/// afterwards on another.
#[test]
fn a_rekey_holds_on_every_branch() {
    for path in ["src", ""] {
        let mut p = Pin::new();
        let a = p.commit(1, &[], "src/lib/a", "one");
        let dev = p.commit(2, &[&a], "other", "dev");
        p.point(2, &[("refs/heads/main", &a), ("refs/heads/dev", &dev)]);
        let old_root = p.seed.root_key(0, 0);
        let old = if path.is_empty() { old_root.clone() } else { old_root.child("src", 0) };
        let opens = |p: &Pin, v: &Made| {
            let rec = verify::verify_version(&p.id(), &v.cid, &p.block(&v.cid).unwrap()).unwrap();
            // Every block of the version, tried with every key the old one gives.
            let mut keys = vec![old.clone()];
            for n in ["src", "lib", "a", "other", "new"] {
                keys.extend(keys.clone().iter().map(|k| k.child(n, 0)));
            }
            let mut queue = vec![rec.tree.unwrap()];
            while let Some(c) = queue.pop() {
                let b = p.block(&c).unwrap();
                if c.codec() == kunai_core::cids::DAG_CBOR {
                    if keys.iter().any(|k| tree::open_node(&c, &b, k).is_ok()) {
                        return true;
                    }
                    queue.extend(tree::tree_block(&c, &b).unwrap().links);
                } else if keys.iter().any(|k| tree::open_text(k, &b).is_ok()) {
                    return true;
                }
            }
            false
        };
        assert!(opens(&p, &dev));
        // Re-key on main.
        let st = p.state.clone().unwrap();
        let root = p.base(Some(&a));
        let (mut src, mut sink) = (
            |c: &Cid| p.block(c),
            |b| {
                p.put(vec![b]);
                Ok(())
            },
        );
        let r = rekey::reseal(&p.seed, 0, &st, &root, path, &mut src, &mut sink).unwrap();
        let k = rekey::prepare(&p.seed, 0, &st, &r, NOW).unwrap();
        p.put(vec![(k.version_cid, k.body.version.clone()), (k.head_cid, k.body.head.clone())]);
        p.ipns = k.body.ipns.clone();
        p.state = Some(fetch::latest(&p, &p.id(), NOW).unwrap().0);
        assert_eq!(p.names().refs["refs/heads/dev"].at, dev.cid);
        // A commit on dev that does not touch the path.
        let next = p.commit(4, &[&dev], "new", "after");
        assert!(!opens(&p, &next), "{path:?}: the old key opens a later version of another branch");
        // And one on an old version, by a branch that starts there.
        let late = p.commit(5, &[&a], "new", "late");
        assert!(!opens(&p, &late));
        // One path has one key: main and dev have the same blocks under src.
        p.point(5, &[("refs/heads/dev", &next)]);
        let at = |v: &Cid| {
            let rec = verify::verify_version(&p.id(), v, &p.block(v).unwrap()).unwrap();
            let key = p.seed.root_key(0, rec.enc.epoch);
            tree::resolve(&mut |c| p.block(c), &rec.tree.unwrap(), &key, "src").unwrap().child.unwrap().cid
        };
        assert_eq!(at(&k.version_cid), at(&next.cid));
    }
}

#[test]
fn a_submodule_is_a_sealed_pointer() {
    let seed = Seed::generate();
    let key = seed.root_key(0, 0);
    let commit = [0xab; 20];
    let (c, b) = tree::build_gitlink("dep", commit, &key.child("dep", 0)).unwrap();
    assert_eq!(c.entry.git, commit);
    let (root, blocks) = tree::build_dir("", vec![c.clone()], &key).unwrap();
    for (_, bytes) in b.iter().chain(&blocks) {
        assert!(!bytes.windows(20).any(|w| w == commit), "the commit ID is in the clear");
    }
    let node = tree::open_node(&root.cid, &blocks[0].1, &key).unwrap();
    assert_eq!(node.children[0].entry, c.entry);
    let want = git::tree_id(&[git::GitEntry { mode: "160000", name: b"dep", id: commit }]);
    assert_eq!(root.entry.oid(), want);
}

#[test]
fn too_many_names_are_refused_by_name() {
    let mut p = Pin::new();
    let a = p.commit(1, &[], "f", "a");
    p.point(1, &[("refs/heads/main", &a)]);
    let mut n = p.names();
    for i in 0..20_000 {
        n.refs.insert(format!("refs/tags/{i}"), Ref::commit(a.cid, a.id));
    }
    let e = build::prepare_head(&p.seed, 0, p.state.as_ref(), &n, a.cid, NOW).unwrap_err().to_string();
    assert!(e.contains("too many names"), "{e}");
    for bad in ["refs/heads/a b", "refs/heads/..", "main", "refs/heads/x.lock", "refs/heads//x", "refs/heads/"] {
        assert!(names::check_ref(bad).is_err(), "{bad}");
    }
}

/// One file replaced on a branch is one commit there: its parent is the tip,
/// the other files keep their blocks, and git computes the same ID.
#[test]
fn an_edit_is_one_commit_on_the_tip_with_one_file_changed() {
    use kunai_core::edit::{self, Edit};
    let mut p = Pin::new();
    let a = p.commit(1, &[], "src/a.rs", "a");
    let b = p.commit(2, &[&a], "src/b.rs", "b");
    let c = p.commit(3, &[&b], "docs/c.md", "c");
    let dev = p.commit(4, &[&b], "d", "d");
    p.point(4, &[("refs/heads/main", &c), ("refs/heads/dev", &dev)]);
    let (names, state) = (p.names(), p.state.clone().unwrap());
    let rec = verify::verify_version(&p.id(), &c.cid, &c.bytes).unwrap();
    let before = p.base(Some(&c));
    let with = |path: &str, data: &[u8], message: &str| Edit { path: path.into(), data: data.into(), author: "A <b>\n".into(), message: message.into() };
    let run = |e: &Edit| {
        let mut new = vec![];
        let mut src = |x: &Cid| p.block(x);
        let mut sink = |x| {
            new.push(x);
            Ok(())
        };
        let r = edit::apply(&p.seed, 0, &names, &before, e, &mut tree::Through { src: &mut src, sink: &mut sink });
        r.map(|r| (r, new))
    };
    for (path, data) in [("src/a.rs", "a"), ("src/none.rs", "x"), ("src", "x"), ("src/a.rs/x", "x")] {
        assert!(run(&with(path, data.as_bytes(), "")).is_err(), "{path}: unchanged, missing or no file");
    }

    let e = with("src/a.rs", b"other\n", " ");
    let (root, new) = run(&e).unwrap();
    assert_eq!(new.len(), 3, "the file and the two folders over it");
    let made = edit::prepare(&p.seed, 0, &state, names.clone(), "refs/heads/main", &rec, root.clone(), &e, NOW).unwrap();
    assert!(edit::prepare(&p.seed, 0, &state, names.clone(), "refs/tags/t", &rec, root.clone(), &e, NOW).is_err(), "not on a tag");
    p.put(new);
    let body = kunai_core::wire::BatchBody::decode(&made.body).unwrap();
    assert_eq!(body.versions.len(), 1, "one save, one version");
    let v = verify::verify_version(&p.id(), &made.version, &body.versions[0].version).unwrap();
    assert_eq!((v.n, v.prev, v.parents.clone()), (5, Some(c.cid), None));

    let key = p.seed.root_key(0, 0);
    let meta = verify::open_meta(&v, &key).unwrap();
    verify::check_tree_git(&v, &meta, &root.entry.oid(), &[c.id]).unwrap();
    assert!(verify::check_tree_git(&v, &meta, &root.entry.oid(), &[b.id]).is_err(), "its parent is the tip");
    let who = format!("A b <{}@kunai> {NOW} +0000", p.id());
    let id = git::commit_id(&root.entry.oid(), &[c.id], who.as_bytes(), who.as_bytes(), &[], b"Update src/a.rs\n");
    assert_eq!(meta.git.id20().unwrap(), id);

    let mut src = |x: &Cid| p.block(x);
    let mut at = |r: &tree::Child, path: &str| tree::resolve(&mut src, &r.cid, &r.key, path).unwrap().child.unwrap();
    for path in ["src/b.rs", "docs"] {
        assert_eq!(at(&root, path).cid, at(&before, path).cid, "{path} keeps its block");
    }
    let file = at(&root, "src/a.rs");
    assert_eq!(tree::read_file(&mut |x: &Cid| p.block(x), &file).unwrap(), b"other\n");

    // Only the branch it is made on has moved.
    let (after, _, _) = verify::verify_state(&p.id(), &body.ipns, &body.head, &body.versions[0].version, NOW).unwrap();
    let after = Names::of_owner(&p.seed, 0, &after).unwrap();
    assert_eq!((after.refs["refs/heads/main"].at, after.refs["refs/heads/dev"].at, after.last), (made.version, dev.cid, 5));
}
