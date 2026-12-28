//! Repository rules checked natively: git object IDs against real git,
//! tampering, reserved kinds and fields, and incremental updates that touch
//! only changed paths.
#![cfg(not(target_arch = "wasm32"))]

use kunai_core::access::{Access, Shared};
use kunai_core::cids::{self, Cid};
use kunai_core::git;
use kunai_core::keys::NodeKey;
use kunai_core::keys::Seed;
use kunai_core::records::{Signed, VersionRecord};
use kunai_core::tree::{self, Change, Child, Kind};
use kunai_core::{Error, verify};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

type Blocks = BTreeMap<Cid, Vec<u8>>;

fn keep(blocks: &mut Blocks, r: (Child, Vec<tree::Block>)) -> Child {
    blocks.extend(r.1);
    r.0
}

/// A small repository as (path, bytes, kind): `x` exec file, `l` symlink.
fn files() -> Vec<(&'static str, Vec<u8>, char)> {
    let big: Vec<u8> = (0..(3 << 20) + 17).map(|i: usize| (i * 31 % 253) as u8).collect();
    vec![
        ("README.md", b"# repo\n".to_vec(), 'f'),
        ("Makefile", b"all:\n\ttrue\n".to_vec(), 'f'),
        ("empty", vec![], 'f'),
        ("src/main.rs", b"fn main() {}\n".to_vec(), 'f'),
        ("src/a/b/c.txt", b"deep\n".to_vec(), 'f'),
        ("src-x/z", b"sorts after src/ in git\n".to_vec(), 'f'),
        ("src.rs", b"// sorts before src/ in git\n".to_vec(), 'f'),
        ("bin/tool", b"#!/bin/sh\n".to_vec(), 'x'),
        ("assets/big.bin", big, 'f'),
        ("docs/link-to-readme", b"../README.md".to_vec(), 'l'),
        ("na\u{ef}ve.txt", b"nfc name\n".to_vec(), 'f'),
    ]
}

fn build(root: &NodeKey, blocks: &mut Blocks) -> Child {
    let mut out = vec![];
    for (path, data, k) in files() {
        let name = path.rsplit('/').next().unwrap();
        let key = tree::path_key(root, path).unwrap();
        let c = match k {
            'l' => keep(blocks, tree::build_symlink(name, &data, &key).unwrap()),
            _ => keep(blocks, tree::build_file(name, &data, k == 'x', &key).unwrap()),
        };
        out.push((path.to_string(), c));
    }
    tree::build_root(out, root, &mut |(c, b)| {
        blocks.insert(c, b);
    })
    .unwrap()
}

fn put(root: &Child, blocks: &mut Blocks, path: &str, data: &[u8]) -> Child {
    let b0 = blocks.clone();
    let mut src = |c: &Cid| b0.get(c).cloned().ok_or(Error::Invalid("missing".into()));
    let key = tree::PathKeys::new(root).key(&mut src, path).unwrap();
    let c = keep(blocks, tree::build_file(path.rsplit('/').next().unwrap(), data, false, &key).unwrap());
    keep(blocks, tree::apply(&mut src, root, vec![Change::Put(path.into(), c)]).unwrap())
}

fn get(blocks: &Blocks) -> impl FnMut(&Cid) -> kunai_core::Result<Vec<u8>> + '_ {
    |c| blocks.get(c).cloned().ok_or(Error::Invalid("missing".into()))
}

fn git(dir: &Path, args: &[&str], env: &[(&str, String)]) -> String {
    let out = Command::new("git").args(args).current_dir(dir).envs(env.iter().map(|(k, v)| (*k, v.as_str()))).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// Tree and commit IDs match what real git computes for the same files.
#[test]
fn git_ids_match_real_git() {
    let dir = tempfile_dir();
    for (path, data, k) in files() {
        let p = dir.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        match k {
            'l' => std::os::unix::fs::symlink(std::str::from_utf8(&data).unwrap(), &p).unwrap(),
            _ => {
                std::fs::write(&p, &data).unwrap();
                use std::os::unix::fs::PermissionsExt;
                let mode = if k == 'x' { 0o755 } else { 0o644 };
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
            }
        }
    }
    git(&dir, &["init", "-q"], &[]);
    git(&dir, &["-c", "core.autocrlf=false", "add", "-A"], &[]);
    let real_tree = git(&dir, &["write-tree"], &[]);

    let mut blocks = Blocks::new();
    let seed = Seed::from_bytes([5; 32]);
    let rk = seed.root_key(0, 0);
    let root = build(&rk, &mut blocks);
    assert_eq!(git::hex(&root.entry.git), real_tree, "root tree ID");
    for sub in ["src", "src/a", "assets", "docs"] {
        let real = git(&dir, &["rev-parse", &format!("{real_tree}:{sub}")], &[]);
        let mut src = |c: &Cid| Ok(blocks[c].clone());
        let r = tree::resolve(&mut src, &root.cid, &root.key, sub).unwrap();
        assert_eq!(git::hex(&r.child.unwrap().entry.git), real, "{sub}");
    }
    let big = git(&dir, &["rev-parse", &format!("{real_tree}:assets/big.bin")], &[]);
    let mut src = |c: &Cid| Ok(blocks[c].clone());
    let c = tree::resolve(&mut src, &root.cid, &root.key, "assets/big.bin").unwrap().child.unwrap();
    assert_eq!(c.entry.kind, Kind::Chunked);
    assert_eq!(git::hex(&c.entry.git), big, "chunked blob ID, streamed");

    // Commits: the synthesized fields, then a child commit with a parent.
    let pin = seed.pin_key(0).pin_id().to_string();
    let created = 1_798_761_600u64;
    let env = |t: u64| -> Vec<(&str, String)> {
        vec![
            ("GIT_AUTHOR_NAME", "kunai".into()),
            ("GIT_AUTHOR_EMAIL", format!("{pin}@kunai")),
            ("GIT_AUTHOR_DATE", format!("{t} +0000")),
            ("GIT_COMMITTER_NAME", "kunai".into()),
            ("GIT_COMMITTER_EMAIL", format!("{pin}@kunai")),
            ("GIT_COMMITTER_DATE", format!("{t} +0000")),
        ]
    };
    let c1 = git(&dir, &["commit-tree", &real_tree, "-m", "first title"], &env(created));
    let p1 = kunai_core::build::prepare_publish_tree(&seed, 0, None, &root, Some("first title".into()), &[], created).unwrap();
    let v1 = verify::verify_version(&p1.pin, &p1.version_cid, &p1.body.version).unwrap();
    assert_eq!(git::hex(&verify::open_meta(&v1, &rk).unwrap().git.id), c1, "version 1 commit");
    let (s1, _, _) = verify::verify_state(&p1.pin, &p1.body.ipns, &p1.body.head, &p1.body.version, created).unwrap();
    let c2 = git(&dir, &["commit-tree", &real_tree, "-p", &c1, "-m", "kunai"], &env(created + 60));
    let p2 = kunai_core::build::prepare_publish_tree(&seed, 0, Some(&s1), &root, None, &[], created + 60).unwrap();
    let v2 = verify::verify_version(&p2.pin, &p2.version_cid, &p2.body.version).unwrap();
    assert_eq!(git::hex(&verify::open_meta(&v2, &rk).unwrap().git.id), c2, "version 2 commit, parent = version 1");

    // A single-file pin is a commit of one file, pin.<ext>.
    let one = tempfile_dir();
    std::fs::write(one.join("pin.rs"), b"fn x() {}\n").unwrap();
    git(&one, &["init", "-q"], &[]);
    git(&one, &["add", "-A"], &[]);
    let t = git(&one, &["write-tree"], &[]);
    let c = git(&one, &["commit-tree", &t, "-m", "code"], &env(created));
    let meta = kunai_core::lang::meta_for("rust", Some("code".into()));
    assert_eq!(git::hex(&git::single_file_tree(&meta, b"fn x() {}\n")), t);
    let d = kunai_core::build::Draft { text: b"fn x() {}\n", meta, findings: vec![] };
    let p = kunai_core::build::prepare_publish(&seed, 0, None, &d, created).unwrap();
    let v = verify::verify_version(&p.pin, &p.version_cid, &p.body.version).unwrap();
    assert_eq!(git::hex(&verify::open_meta(&v, &rk).unwrap().git.id), c);
}

fn tempfile_dir() -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("kunai-repo-test-{}-{}", std::process::id(), rand_suffix()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn rand_suffix() -> String {
    git::hex(&kunai_core::keys::random_bytes::<6>())
}

/// A change to one deep file writes only that file and the directories
/// above it, and reads only those directories: the cost does not grow with
/// the size of the repository. Everything that did not change keeps its
/// blocks.
#[test]
fn updates_touch_only_changed_paths() {
    let rk = Seed::from_bytes([6; 32]).root_key(0, 0);
    let mut blocks = Blocks::new();
    // Pad the repository with many unrelated files.
    let mut files = vec![];
    let mut add = |blocks: &mut Blocks, path: String, data: &[u8]| {
        let key = tree::path_key(&rk, &path).unwrap();
        files.push((path.clone(), keep(blocks, tree::build_file(path.rsplit('/').next().unwrap(), data, false, &key).unwrap())));
    };
    for d in 0..20 {
        for f in 0..50 {
            add(&mut blocks, format!("pad{d}/n{f}.txt"), format!("{d}/{f}\n").as_bytes());
        }
    }
    add(&mut blocks, "src/a/b/c.txt".into(), b"old\n");
    let root = tree::build_root(files, &rk, &mut |(c, b)| {
        blocks.insert(c, b);
    })
    .unwrap();

    let key = tree::PathKeys::new(&root).key(&mut get(&blocks), "src/a/b/c.txt").unwrap();
    let new = tree::build_file("c.txt", b"new\n", false, &key).unwrap();
    let mut fetched = vec![];
    let b1 = blocks.clone();
    let (root2, written) = tree::apply(
        &mut |c: &Cid| {
            fetched.push(*c);
            Ok(b1[c].clone())
        },
        &root,
        vec![Change::Put("src/a/b/c.txt".into(), new.0.clone())],
    )
    .unwrap();
    assert_eq!(fetched.len(), 4, "root, src, a, b");
    assert_eq!(written.iter().filter(|b| !blocks.contains_key(&b.0)).count(), 4, "four new tree blocks");
    assert_ne!(root2.entry.git, root.entry.git);
    blocks.extend(new.1);
    blocks.extend(written);
    let mut src = get(&blocks);
    let r = tree::resolve(&mut src, &root2.cid, &rk, "src/a/b/c.txt").unwrap();
    assert_eq!(tree::read_file(&mut src, &r.child.unwrap()).unwrap(), b"new\n");
    let p1 = tree::resolve(&mut src, &root.cid, &rk, "pad7").unwrap().child.unwrap();
    let p2 = tree::resolve(&mut src, &root2.cid, &rk, "pad7").unwrap().child.unwrap();
    assert_eq!(p1, p2, "the unchanged padding keeps its block");
    // Deleting the only file of a directory removes the directory.
    let (root3, _) = tree::apply(&mut src, &root2, vec![Change::Delete("src/a/b/c.txt".into())]).unwrap();
    assert_eq!(root3.entry.size, root2.entry.size - 4);
    assert!(tree::resolve(&mut src, &root3.cid, &rk, "src").is_err());
}

/// Whoever holds a directory's key opens everything below it, and nothing
/// above or beside it: no name, no content.
#[test]
fn a_subtree_key_opens_its_subtree_and_nothing_else() {
    let rk = Seed::from_bytes([9; 32]).root_key(0, 0);
    let mut blocks = Blocks::new();
    let root = build(&rk, &mut blocks);
    let mut src = get(&blocks);
    let of = |src: &mut tree::Fetch, p: &str| tree::resolve(src, &root.cid, &rk, p).unwrap().child.unwrap();
    let sub = of(&mut src, "src");
    let key = sub.key.clone();

    // Everything below, from the key alone.
    let r = tree::resolve(&mut src, &sub.cid, &key, "a/b/c.txt").unwrap();
    assert_eq!(tree::read_file(&mut src, &r.child.unwrap()).unwrap(), b"deep\n");
    assert_eq!(tree::load_node(&mut src, &sub.cid, &key).unwrap().children.len(), 2);

    // Nothing beside it or above it, whatever block is tried.
    let below: std::collections::BTreeSet<Cid> = {
        let mut todo = vec![sub.cid];
        let mut seen = std::collections::BTreeSet::new();
        while let Some(c) = todo.pop() {
            if seen.insert(c)
                && c.codec() == cids::DAG_CBOR
                && let kunai_core::car::Links::Tree(l) | kunai_core::car::Links::Chunks(l) = kunai_core::car::links(&c, &blocks[&c]).unwrap()
            {
                todo.extend(l);
            }
        }
        seen
    };
    let mut keys = vec![key.clone()];
    for p in ["a", "a/b", "a/b/c.txt", "main.rs"] {
        keys.push(tree::path_key(&key, p).unwrap());
    }
    for (c, b) in blocks.iter().filter(|(c, _)| !below.contains(c)) {
        for k in &keys {
            assert!(tree::open_node(c, b, k).is_err(), "a directory outside the subtree opened");
            assert!(tree::open_text(k, b).is_err(), "a file outside the subtree opened");
        }
    }
    // Not even by guessing names: a sibling's key does not follow from it.
    let sibling = of(&mut src, "docs").key;
    for guess in ["docs", "../docs", ""] {
        assert_ne!(key.child(guess, 0), sibling);
    }
    // One file's key opens that file only.
    let main = of(&mut src, "src/main.rs");
    assert!(tree::load_node(&mut src, &sub.cid, &main.key).is_err());
    assert_eq!(tree::open_text(&main.key, &blocks[&main.cid]).unwrap(), b"fn main() {}\n");
}

/// A holder of only a subtree's key checks, from the pin ID down, that the
/// subtree belongs to the signed version; and sees when it does not.
#[test]
fn a_subtree_is_proved_from_the_signed_version_without_other_keys() {
    let seed = Seed::from_bytes([10; 32]);
    let rk = seed.root_key(0, 0);
    let mut blocks = Blocks::new();
    let root = build(&rk, &mut blocks);
    let publish = |root: &Child, prev: Option<&verify::PinState>| {
        let p = kunai_core::build::prepare_publish_tree(&seed, 0, prev, root, Some("a title".into()), &[], 1_800_000_000).unwrap();
        verify::verify_state(&p.pin, &p.body.ipns, &p.body.head, &p.body.version, 1_800_000_000).unwrap()
    };
    let (s1, _, v1) = publish(&root, None);
    for (path, kind) in [("src/a", Kind::Dir), ("src/main.rs", Kind::File), ("docs/link-to-readme", Kind::Symlink), ("assets/big.bin", Kind::Chunked)] {
        let r = tree::resolve(&mut get(&blocks), &root.cid, &rk, path).unwrap();
        let c = r.child.unwrap();
        let access = Access::Shared(Shared {
            key: c.key.clone(),
            name: Some(c.entry.name.clone()),
            route: r.route.clone(),
            version: None,
            follow: None,
            fork: false,
            forked: None,
        });
        // Only blocks on the way are read, and the record's signature is
        // the only other thing used.
        let mut read = 0;
        let top = access
            .top(
                &mut |x: &Cid| {
                    read += 1;
                    Ok(blocks[x].clone())
                },
                &v1,
            )
            .unwrap()
            .unwrap();
        assert!(read <= 5, "{path}: {read} blocks");
        assert_eq!((top.cid, top.entry.kind, top.entry.size), (c.cid, kind, c.entry.size), "{path}");
        if kind == Kind::Chunked {
            assert_eq!(tree::read_file(&mut get(&blocks), &top).unwrap(), files().iter().find(|f| f.0 == path).unwrap().1);
        } else {
            assert_eq!(top.entry.git, c.entry.git);
        }
        // No other key: neither the title nor the root.
        assert!(access.meta(&v1).unwrap().is_none());
        assert!(access.root_key(&v1).is_err());
        let as_root = NodeKey::new(rk.pin, 0, *c.key.secret());
        assert!(verify::open_meta(&v1, &as_root).is_err());

        // The next version, with siblings added before and after it: the
        // same route finds the same path.
        let mut b2 = blocks.clone();
        let r2 = put(&root, &mut b2, "aaa/first.txt", b"1");
        let r2 = put(&r2, &mut b2, "src/0.txt", b"2");
        let (_, _, v2) = publish(&r2, Some(&s1));
        assert_eq!(access.top(&mut get(&b2), &v2).unwrap().unwrap().cid, c.cid, "{path} in version 2");
        // A version without the path.
        let (r3, more) = tree::apply(&mut get(&b2), &r2, vec![Change::Delete(path.into())]).unwrap();
        b2.extend(more);
        let (_, _, v3) = publish(&r3, Some(&s1));
        assert!(access.top(&mut get(&b2), &v3).unwrap().is_none(), "{path} deleted");
        // Another pin's version is not this one's.
        let other = VersionRecord { pin: vec![7; 32], ..v1.clone() };
        assert!(access.top(&mut get(&blocks), &other).unwrap().is_none());
        // A swapped block is caught by its hash, a wrong key by the seal.
        assert!(access.top(&mut |x: &Cid| Ok(if x == &c.cid { b"other".to_vec() } else { blocks[x].clone() }), &v1).is_err());
        let wrong = NodeKey::new(rk.pin, 0, [1; 32]);
        assert!(tree::follow(&mut get(&blocks), &root.cid, &[r.route[0], wrong.tag()], &wrong, "x").unwrap().is_none());
    }
}

/// `Access::find` reads below what it covers and nowhere else, and gives the
/// route from the pin's root, so that a folder's link can be cut from it.
#[test]
fn an_access_finds_paths_below_what_it_covers() {
    let seed = Seed::from_bytes([10; 32]);
    let rk = seed.root_key(0, 0);
    let mut blocks = Blocks::new();
    let root = build(&rk, &mut blocks);
    let p = kunai_core::build::prepare_publish_tree(&seed, 0, None, &root, None, &[], 1_800_000_000).unwrap();
    let (_, _, v) = verify::verify_state(&p.pin, &p.body.ipns, &p.body.head, &p.body.version, 1_800_000_000).unwrap();
    let owner = Access::Owner { seed: seed.clone(), index: 0 };
    let top = owner.find(&mut get(&blocks), &v, "").unwrap().unwrap();
    assert_eq!((top.top.entry.git.clone(), top.top.entry.size), (root.entry.git.clone(), root.entry.size));
    assert!(top.route.is_empty() && top.dir.is_some());
    let src = owner.find(&mut get(&blocks), &v, "src").unwrap().unwrap();
    let main = owner.find(&mut get(&blocks), &v, "src/main.rs").unwrap().unwrap();
    assert!(main.dir.is_none() && src.dir.is_some());

    let shared = |f: &kunai_core::access::Found| {
        Access::Shared(Shared {
            key: f.child.key.clone(),
            name: Some(f.child.entry.name.clone()),
            route: f.route.clone(),
            version: None,
            follow: None,
            fork: false,
            forked: None,
        })
    };
    let link = shared(&src);
    let below = link.find(&mut get(&blocks), &v, "main.rs").unwrap().unwrap();
    assert_eq!((below.child.clone(), below.route), (main.child.clone(), main.route.clone()));
    assert_eq!(link.find(&mut get(&blocks), &v, "").unwrap().unwrap().child.entry.name, "src");
    for outside in ["src/main.rs", "docs", "README.md"] {
        let e = link.find(&mut get(&blocks), &v, outside).unwrap_err().to_string();
        assert!(e.contains("no such path"), "{e}");
    }
    assert!(link.find(&mut get(&blocks), &v, "../docs").is_err());
    let file = shared(&main);
    assert_eq!(file.find(&mut get(&blocks), &v, "").unwrap().unwrap().child.entry.name, "main.rs");
    assert!(file.find(&mut get(&blocks), &v, "main.rs").unwrap_err().to_string().contains("no such path"));
}

/// Renaming a directory seals what is under it again; the rest stays.
#[test]
fn unchanged_files_at_unchanged_paths_keep_their_blocks() {
    let rk = Seed::from_bytes([11; 32]).root_key(0, 0);
    let mut blocks = Blocks::new();
    let root = build(&rk, &mut blocks);
    let root2 = put(&root, &mut blocks, "src/main.rs", b"fn main() { changed() }\n");
    let at = |b: &Blocks, r: &Child, p: &str| tree::resolve(&mut get(b), &r.cid, &r.key, p).unwrap().child.unwrap().cid;
    for (p, _, _) in files() {
        assert_eq!(at(&blocks, &root, p) == at(&blocks, &root2, p), p != "src/main.rs", "{p}");
    }
    // The same contents built from nothing give the same tree.
    let mut again = Blocks::new();
    assert_eq!(build(&rk, &mut again), root);
    // The same bytes elsewhere have another block.
    let root3 = put(&root2, &mut blocks, "moved/c.txt", b"deep\n");
    assert_ne!(at(&blocks, &root3, "moved/c.txt"), at(&blocks, &root3, "src/a/b/c.txt"));
}

/// Tampered trees are refused: wrong git IDs, wrong sizes, swapped blocks,
/// bad names and orders.
#[test]
fn tampering_is_detected() {
    let mut blocks = Blocks::new();
    let rk = Seed::from_bytes([8; 32]).root_key(0, 0);
    let root = build(&rk, &mut blocks);
    let mut src = |c: &Cid| Ok(blocks[c].clone());
    let src_dir = tree::resolve(&mut src, &root.cid, &root.key, "src").unwrap().child.unwrap();
    let main = tree::resolve(&mut src, &root.cid, &root.key, "src/main.rs").unwrap().child.unwrap();

    // A file entry whose git ID lies.
    let mut liar = main.clone();
    liar.entry.git = vec![1; 20];
    assert!(matches!(tree::read_file(&mut src, &liar), Err(Error::Hash(_))));
    // A file entry whose size lies.
    let mut liar = main.clone();
    liar.entry.size += 1;
    assert!(tree::read_file(&mut src, &liar).is_err());
    // A block swapped for another.
    let readme = tree::resolve(&mut src, &root.cid, &root.key, "README.md").unwrap().child.unwrap();
    let mut swapped = main.clone();
    swapped.cid = readme.cid;
    assert!(tree::read_file(&mut src, &swapped).is_err());

    // A directory entry with the wrong git ID: the path check fails.
    let mut bad_dir = src_dir.clone();
    bad_dir.entry.git = vec![3; 20];
    let mut top = tree::load_node(&mut src, &root.cid, &rk).unwrap().children;
    for c in top.iter_mut() {
        if c.entry.name == "src" {
            *c = bad_dir.clone();
        }
    }
    let (bad_root, bb) = tree::build_dir("", top, &rk).unwrap();
    let mut all = blocks.clone();
    all.extend(bb);
    let mut src2 = |c: &Cid| Ok(all[c].clone());
    assert!(matches!(tree::resolve(&mut src2, &bad_root.cid, &rk, "src/main.rs"), Err(Error::Hash(_))));
    assert!(tree::resolve(&mut src2, &bad_root.cid, &rk, "README.md").is_ok(), "other paths still verify");

    // Hand-made blocks: out of order, bad name, mismatched counts.
    let sealed = |links: Vec<Cid>, tags: Option<Vec<u8>>, entries: Vec<tree::Entry>| {
        use kunai_core::crypto::{ad_tree, seal_det};
        let tags = tags.unwrap_or_else(|| entries.iter().flat_map(|e| rk.child(&e.name, e.epoch).tag()).collect());
        let sealed = seal_det(&rk.seal_key(), &ad_tree(&rk.pin), &kunai_core::records::to_cbor(&entries));
        let b = kunai_core::records::to_cbor(&tree::TreeBlock { links, tags, sealed });
        (cids::cbor_cid(&b), b)
    };
    let e = |n: &str| tree::Entry { name: n.into(), ..main.entry.clone() };
    for (links, tags, entries) in [
        (vec![main.cid, main.cid], None, vec![e("b"), e("a")]),
        (vec![main.cid, main.cid], None, vec![e("a"), e("A")]),
        (vec![main.cid], None, vec![e("..")]),
        (vec![main.cid], None, vec![e("cafe\u{301}")]),
        (vec![main.cid, main.cid], None, vec![e("a")]),
        (vec![src_dir.cid], None, vec![e("a")]),
        (vec![main.cid], Some(vec![1; 8]), vec![e("a")]),
        (vec![main.cid], Some(vec![]), vec![e("a")]),
        (vec![main.cid], None, vec![tree::Entry { git: vec![0; 20], ..e("a") }]),
    ] {
        let (cid, b) = sealed(links, tags, entries);
        assert!(tree::open_node(&cid, &b, &rk).is_err());
    }
    let (cid, b) = sealed(vec![main.cid], None, vec![e("a")]);
    assert!(tree::open_node(&cid, &b, &rk).is_ok());
    assert!(tree::open_node(&cid, &b, &rk.child("a", 0)).is_err());
    // A child sealed for one path cannot be put at another.
    assert!(tree::build_dir("", vec![main.clone()], &rk).is_err());
}

/// Reserved: gitlink entries and the origin and parents fields are accepted
/// and ignored by verifiers.
#[test]
fn reserved_kinds_and_fields_are_accepted() {
    let mut blocks = Blocks::new();
    let seed = Seed::from_bytes([8; 32]);
    let rk = seed.root_key(0, 0);
    let readme = keep(&mut blocks, tree::build_file("README", b"x\n", false, &rk.child("README", 0)).unwrap());
    let commit = [0xab; 20];
    let mh = ipld_core::cid::multihash::Multihash::<64>::wrap(0x00, &commit).unwrap();
    let sub = Child {
        entry: tree::Entry { name: "vendor".into(), kind: Kind::Gitlink, size: 0, exec: false, git: commit.to_vec(), epoch: 0, mode: None },
        cid: Cid::new_v1(cids::RAW, mh),
        key: rk.child("vendor", 0),
    };
    let root = keep(&mut blocks, tree::build_dir("", vec![readme, sub], &rk).unwrap());
    let mut src = |c: &Cid| blocks.get(c).cloned().ok_or(Error::Invalid("missing".into()));
    let r = tree::resolve(&mut src, &root.cid, &root.key, "vendor").unwrap();
    assert_eq!(r.child.as_ref().unwrap().entry.kind, Kind::Gitlink);
    assert!(tree::read_file(&mut src, r.child.as_ref().unwrap()).is_err());
    let real = git::tree_id(&[
        git::GitEntry { mode: "100644", name: b"README", id: git::blob_id(b"x\n") },
        git::GitEntry { mode: "160000", name: b"vendor", id: commit },
    ]);
    assert_eq!(root.entry.oid(), real);

    let p = kunai_core::build::prepare_publish_tree(&seed, 0, None, &root, None, &[], 1).unwrap();
    let mut v = verify::verify_version(&p.pin, &p.version_cid, &p.body.version).unwrap();
    // What schema 2 reserved stays accepted in the records that were signed under it.
    v.schema = 2;
    let mut r = v.clone();
    r.origin = Some(p.version_cid);
    r.parents = Some(vec![p.version_cid]);
    let r = r.sign_with(&seed.pin_key(0));
    let (cid, b) = r.to_block();
    let back = verify::verify_version(&p.pin, &cid, &b).unwrap();
    assert!(back.uses_reserved());
    // Shape rules still apply around them.
    let bad = |f: &dyn Fn(&mut VersionRecord)| {
        let mut x = v.clone();
        f(&mut x);
        let x = x.sign_with(&seed.pin_key(0));
        let (c, b) = x.to_block();
        verify::verify_version(&p.pin, &c, &b).is_err()
    };
    assert!(bad(&|x| x.content = Some(cids::raw_cid(b"x"))), "content and tree both set");
    assert!(bad(&|x| x.tree = None), "neither set");
    assert!(bad(&|x| x.parents = Some(vec![])), "empty parents");
    assert!(
        bad(&|x| {
            x.n = 2;
            x.prev = Some(p.version_cid);
            x.origin = Some(p.version_cid);
        }),
        "origin after version 1"
    );
    assert!(bad(&|x| x.enc.alg = "none".into()), "unknown algorithm");
}

/// A pin with the test files, as versions are published on it.
struct Pin {
    seed: Seed,
    blocks: Blocks,
    root: Child,
    state: verify::PinState,
    v: VersionRecord,
}

const T: u64 = 1_800_000_000;

impl Pin {
    fn new() -> Pin {
        let seed = Seed::from_bytes([12; 32]);
        let mut blocks = Blocks::new();
        let root = build(&seed.root_key(0, 0), &mut blocks);
        let p = kunai_core::build::prepare_publish_tree(&seed, 0, None, &root, Some("a title".into()), &[], T).unwrap();
        let (state, _, v) = verify::verify_state(&p.pin, &p.body.ipns, &p.body.head, &p.body.version, T).unwrap();
        Pin { seed, blocks, root, state, v }
    }
    fn next(&mut self, p: kunai_core::build::Prepared, root: Child) {
        (self.state, _, self.v) = verify::verify_state(&p.pin, &p.body.ipns, &p.body.head, &p.body.version, T).unwrap();
        self.root = root;
    }
    /// Re-key a path; returns the CIDs of the blocks written.
    fn rekey(&mut self, path: &str) -> std::collections::BTreeSet<Cid> {
        let mut new = vec![];
        let r = kunai_core::rekey::reseal(&self.seed, 0, &self.state, &self.root, path, &mut get(&self.blocks), &mut |b| {
            new.push(b);
            Ok(())
        })
        .unwrap();
        let p = kunai_core::rekey::prepare(&self.seed, 0, &self.state, &r, &Default::default(), T).unwrap();
        let cids = new.iter().map(|b| b.0).collect();
        self.blocks.extend(new);
        self.next(p, r.root);
        cids
    }
    fn apply(&mut self, changes: Vec<(&str, Option<&[u8]>)>) {
        let floors = kunai_core::rekey::floors(&self.seed, 0, Some(&self.state));
        let mut keys = tree::PathKeys::new(&self.root).starting_at(floors.clone());
        let mut list = vec![];
        for (path, data) in changes {
            let Some(data) = data else {
                list.push(Change::Delete(path.into()));
                continue;
            };
            let key = keys.key(&mut get(&self.blocks), path).unwrap();
            let c = keep(&mut self.blocks, tree::build_file(path.rsplit('/').next().unwrap(), data, false, &key).unwrap());
            list.push(Change::Put(path.into(), c));
        }
        let r = tree::apply_with(&mut get(&self.blocks), &self.root, &floors, list).unwrap();
        let root = keep(&mut self.blocks, r);
        let p = kunai_core::build::prepare_publish_tree(&self.seed, 0, Some(&self.state), &root, None, &[], T).unwrap();
        self.next(p, root);
    }
    /// What a reader of `path` has: its key and the way to it.
    fn reader(&self, path: &str) -> Access {
        let owner = Access::Owner { seed: self.seed.clone(), index: 0 };
        if path.is_empty() {
            return Access::Shared(Shared {
                key: owner.root_key(&self.v).unwrap(),
                name: None,
                route: vec![],
                version: None,
                follow: None,
                fork: false,
                forked: None,
            });
        }
        let f = owner.find(&mut get(&self.blocks), &self.v, path).unwrap().unwrap();
        Access::Shared(Shared {
            name: Some(f.child.entry.name.clone()),
            key: f.child.key,
            route: f.route,
            version: None,
            follow: None,
            fork: false,
            forked: None,
        })
    }
    fn opens(&self, a: &Access, v: &VersionRecord) -> bool {
        matches!(a.top(&mut get(&self.blocks), v), Ok(Some(_)))
    }
    /// No key below `k` opens any block of the newest version.
    fn shut_out(&self, k: &NodeKey, paths: &[&str]) {
        let mut todo = vec![self.root.cid];
        while let Some(c) = todo.pop() {
            for key in paths.iter().map(|p| tree::path_key(k, p).unwrap()) {
                assert!(tree::open_node(&c, &self.blocks[&c], &key).is_err() && tree::open_text(&key, &self.blocks[&c]).is_err());
            }
            if let Ok(kunai_core::car::Links::Tree(l) | kunai_core::car::Links::Chunks(l)) = kunai_core::car::links(&c, &self.blocks[&c]) {
                todo.extend(l);
            }
        }
    }
}

/// The blocks a path is made of, itself included.
fn under(p: &Pin, path: &str) -> std::collections::BTreeSet<Cid> {
    let mut todo = vec![tree::resolve(&mut get(&p.blocks), &p.root.cid, &p.root.key, path).unwrap().child.unwrap().cid];
    let mut seen = std::collections::BTreeSet::new();
    while let Some(c) = todo.pop() {
        if seen.insert(c)
            && let Ok(kunai_core::car::Links::Tree(l) | kunai_core::car::Links::Chunks(l)) = kunai_core::car::links(&c, &p.blocks[&c])
        {
            todo.extend(l);
        }
    }
    seen
}

/// A key taken before a re-key opens nothing after it, still opens what was
/// published before it, and nothing beside the path is sealed again.
#[test]
fn a_rekey_locks_out_keys_taken_before_it() {
    let mut p = Pin::new();
    let (all, src, file, up) = (p.reader(""), p.reader("src"), p.reader("src/a/b/c.txt"), p.reader("assets"));
    let v1 = p.v.clone();
    let before = p.root.clone();
    let beside: Vec<_> = ["assets", "docs", "README.md", "src.rs"].map(|x| under(&p, x)).into();
    let old_src = under(&p, "src");

    let written = p.rekey("src");
    assert_eq!(p.v.n, 2);
    assert_eq!(p.v.enc.epoch, 0);
    assert_eq!(p.root.entry.git, before.entry.git, "the same files");
    for (x, was) in ["assets", "docs", "README.md", "src.rs"].iter().zip(&beside) {
        assert_eq!(&under(&p, x), was, "{x} keeps its blocks");
        assert!(written.is_disjoint(was));
    }
    assert!(under(&p, "src").is_disjoint(&old_src), "everything under the path is new");
    for (a, name) in [(&src, "src"), (&file, "a file below")] {
        assert!(!p.opens(a, &p.v), "{name}: the old key opens the version after");
        assert!(p.opens(a, &v1), "{name}: the old key still opens the version before");
    }
    let Access::Shared(k) = &src else { unreachable!() };
    p.shut_out(&k.key, &["", "main.rs", "a", "a/b", "a/b/c.txt"]);
    // A folder above and one beside go on as they were.
    assert!(p.opens(&all, &p.v) && p.opens(&up, &p.v));
    let now = p.reader("src/a/b/c.txt");
    assert!(p.opens(&now, &p.v) && !p.opens(&now, &v1));

    // One file, in the folder that was re-keyed already.
    let v2 = p.v.clone();
    let dir = p.reader("src");
    p.rekey("src/a/b/c.txt");
    assert!(!p.opens(&now, &p.v) && p.opens(&now, &v2) && p.opens(&dir, &p.v));

    // The whole pin, chunked file included.
    let v3 = p.v.clone();
    let had = under(&p, "assets");
    p.rekey("");
    assert_eq!(p.v.enc.epoch, 1);
    assert!(under(&p, "assets").is_disjoint(&had));
    for a in [&all, &up, &dir] {
        assert!(!p.opens(a, &p.v) && p.opens(a, &v3));
    }
    let r = tree::resolve(&mut get(&p.blocks), &p.root.cid, &p.root.key, "assets/big.bin").unwrap();
    assert_eq!(tree::read_file(&mut get(&p.blocks), &r.child.unwrap()).unwrap(), files()[8].1);
    let m = verify::open_meta(&p.v, &p.seed.root_key(0, 1)).unwrap();
    assert_eq!(m.title.as_deref(), Some("a title"), "a re-key keeps the title");
    verify::check_tree_git(&p.v, &m, &p.root.entry.oid(), &[verify::open_meta(&v3, &p.seed.root_key(0, 0)).unwrap().git.id20().unwrap()]).unwrap();
}

/// A path that was re-keyed, deleted and made again does not go back to a
/// key that was locked out.
#[test]
fn a_rekeyed_path_made_again_keeps_out_the_old_key() {
    let mut p = Pin::new();
    let (old, inner) = (p.reader("src"), p.reader("src/a/b/c.txt"));
    p.rekey("src/a/b/c.txt");
    p.apply(vec![("src/a/b/c.txt", None)]);
    p.apply(vec![("src/a/b/c.txt", Some(b"again\n"))]);
    assert!(!p.opens(&inner, &p.v), "the file's old key opens it again");
    assert!(p.opens(&old, &p.v), "a folder above goes on");
    p.rekey("src");
    p.apply(vec![("src/main.rs", None), ("src/a/b/c.txt", None)]);
    assert!(tree::resolve(&mut get(&p.blocks), &p.root.cid, &p.root.key, "src").is_err());
    p.apply(vec![("src/main.rs", Some(b"new\n")), ("src/a/b/c.txt", Some(b"new\n"))]);
    assert!(!p.opens(&old, &p.v) && !p.opens(&inner, &p.v));
    let Access::Shared(k) = &old else { unreachable!() };
    p.shut_out(&k.key, &["", "main.rs", "a", "a/b", "a/b/c.txt"]);
}

#[test]
fn a_single_file_pin_is_rekeyed_whole() {
    let seed = Seed::from_bytes([13; 32]);
    let d = kunai_core::build::Draft { text: b"secret plans\n", meta: kunai_core::lang::meta_for("markdown", Some("plans.md".into())), findings: vec![] };
    let p = kunai_core::build::prepare_publish(&seed, 0, None, &d, T).unwrap();
    let (s1, _, v1) = verify::verify_state(&p.pin, &p.body.ipns, &p.body.head, &p.body.version, T).unwrap();
    let old = p.body.content.clone().unwrap();
    assert!(kunai_core::rekey::prepare_text(&seed, 0, &s1, &old, &Default::default(), T).is_ok());
    let p2 = kunai_core::rekey::prepare_text(&seed, 0, &s1, &old, &Default::default(), T).unwrap();
    let (s2, _, v2) = verify::verify_state(&p2.pin, &p2.body.ipns, &p2.body.head, &p2.body.version, T).unwrap();
    let new = p2.body.content.unwrap();
    assert_eq!((v2.n, v2.enc.epoch), (2, 1));
    assert!(verify::open_version(&v2, &seed.root_key(0, 0), &new).is_err());
    let o = verify::open_version(&v2, &seed.root_key(0, 1), &new).unwrap();
    assert_eq!((o.text.as_slice(), o.meta.title.as_deref()), (&b"secret plans\n"[..], Some("plans.md")));
    assert!(verify::open_version(&v1, &seed.root_key(0, 0), &old).is_ok());
    // The next version stays in the new epoch.
    let p3 = kunai_core::build::prepare_publish(&seed, 0, Some(&s2), &d, T).unwrap();
    let (_, _, v3) = verify::verify_state(&p3.pin, &p3.body.ipns, &p3.body.head, &p3.body.version, T).unwrap();
    assert_eq!(v3.enc.epoch, 1);
}
