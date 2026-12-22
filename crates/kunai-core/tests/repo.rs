//! Repository rules checked natively: git object IDs against real git,
//! tampering, reserved kinds and fields, and incremental updates that touch
//! only changed paths.
#![cfg(not(target_arch = "wasm32"))]

use kunai_core::cids::{self, Cid};
use kunai_core::git;
use kunai_core::keys::Seed;
use kunai_core::records::{Signed, VersionRecord};
use kunai_core::tree::{self, Access, Change, Child, Kind, Sealing};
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

fn build(seal: Option<&Sealing>, blocks: &mut Blocks) -> Child {
    let mut changes = vec![];
    for (path, data, k) in files() {
        let name = path.rsplit('/').next().unwrap();
        let c = match k {
            'l' => keep(blocks, tree::build_symlink(name, &data, seal).unwrap()),
            _ => keep(blocks, tree::build_file(name, &data, k == 'x', seal).unwrap()),
        };
        changes.push(Change::Put(path.to_string(), c));
    }
    let empty = keep(blocks, tree::build_dir("", vec![], seal).unwrap());
    let b2 = blocks.clone();
    let mut src = |c: &Cid| b2.get(c).cloned().ok_or(Error::Invalid("missing".into()));
    let access = Access::Public;
    let r = tree::apply(&access, seal, &mut src, &empty, changes);
    keep(blocks, r.unwrap())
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
    let root = build(None, &mut blocks);
    assert_eq!(git::hex(&root.entry.git), real_tree, "root tree ID");
    for sub in ["src", "src/a", "assets", "docs"] {
        let real = git(&dir, &["rev-parse", &format!("{real_tree}:{sub}")], &[]);
        let mut src = |c: &Cid| Ok(blocks[c].clone());
        let r = tree::resolve(&Access::Public, &mut src, &root.cid, None, sub).unwrap();
        assert_eq!(git::hex(&r.child.unwrap().entry.git), real, "{sub}");
    }
    let big = git(&dir, &["rev-parse", &format!("{real_tree}:assets/big.bin")], &[]);
    let mut src = |c: &Cid| Ok(blocks[c].clone());
    let c = tree::resolve(&Access::Public, &mut src, &root.cid, None, "assets/big.bin").unwrap().child.unwrap();
    assert_eq!(c.entry.kind, Kind::Chunked);
    assert_eq!(git::hex(&c.entry.git), big, "chunked blob ID, streamed");

    // Commits: the synthesized fields, then a child commit with a parent.
    let seed = Seed::from_bytes([5; 32]);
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
    let p1 = kunai_core::build::prepare_publish_tree(&seed, 0, None, &root, Some("first title".into()), false, created).unwrap();
    let v1 = verify::verify_version(&p1.pin, &p1.version_cid, p1.body.version.as_ref().unwrap()).unwrap();
    assert_eq!(git::hex(&v1.meta.as_ref().unwrap().git.id), c1, "version 1 commit");
    let (s1, _, _) = verify::verify_state(&p1.pin, &p1.body.ipns, &p1.body.head, p1.body.version.as_ref().unwrap(), created).unwrap();
    let c2 = git(&dir, &["commit-tree", &real_tree, "-p", &c1, "-m", "kunai"], &env(created + 60));
    let p2 = kunai_core::build::prepare_publish_tree(&seed, 0, Some(&s1), &root, None, false, created + 60).unwrap();
    let v2 = verify::verify_version(&p2.pin, &p2.version_cid, p2.body.version.as_ref().unwrap()).unwrap();
    assert_eq!(git::hex(&v2.meta.as_ref().unwrap().git.id), c2, "version 2 commit, parent = version 1");

    // A single-file pin is a commit of one file, pin.<ext>.
    let one = tempfile_dir();
    std::fs::write(one.join("pin.rs"), b"fn x() {}\n").unwrap();
    git(&one, &["init", "-q"], &[]);
    git(&one, &["add", "-A"], &[]);
    let t = git(&one, &["write-tree"], &[]);
    let c = git(&one, &["commit-tree", &t, "-m", "code"], &env(created));
    let meta = kunai_core::lang::meta_for("rust", Some("code".into()));
    assert_eq!(git::hex(&git::single_file_tree(&meta, b"fn x() {}\n")), t);
    let d = kunai_core::build::Draft { text: b"fn x() {}\n", meta, private: false };
    let p = kunai_core::build::prepare_publish(&seed, 0, None, &d, created).unwrap();
    let v = verify::verify_version(&p.pin, &p.version_cid, p.body.version.as_ref().unwrap()).unwrap();
    assert_eq!(git::hex(&v.meta.unwrap().git.id), c);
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
/// the size of the repository.
#[test]
fn updates_touch_only_changed_paths() {
    for private in [false, true] {
        let seed = Seed::from_bytes([6; 32]);
        let seal = private.then(|| kunai_core::build::sealing(&seed, 0, 0));
        let pk = seed.pin_key(0).public();
        let ck = seed.content_key(0, 0);
        let keys = move |e: u64| if e == 0 { Ok(ck) } else { Err(Error::Decrypt("epoch")) };
        let access = if private { Access::Private { pin: pk, keys: &keys } } else { Access::Public };
        let mut blocks = Blocks::new();
        // Pad the repository with many unrelated files.
        let mut changes = vec![];
        for d in 0..20 {
            for f in 0..50 {
                let c = keep(&mut blocks, tree::build_file("f.txt", format!("{d}/{f}\n").as_bytes(), false, seal.as_ref()).unwrap());
                changes.push(Change::Put(format!("pad{d}/n{f}.txt"), c));
            }
        }
        let c = keep(&mut blocks, tree::build_file("c.txt", b"old\n", false, seal.as_ref()).unwrap());
        changes.push(Change::Put("src/a/b/c.txt".into(), c));
        let empty = keep(&mut blocks, tree::build_dir("", vec![], seal.as_ref()).unwrap());
        let b0 = blocks.clone();
        let root = keep(&mut blocks, tree::apply(&access, seal.as_ref(), &mut |c: &Cid| Ok(b0[c].clone()), &empty, changes).unwrap());

        let new = tree::build_file("c.txt", b"new\n", false, seal.as_ref()).unwrap();
        let mut fetched = vec![];
        let b1 = blocks.clone();
        let (root2, written) = tree::apply(&access, seal.as_ref(), &mut |c: &Cid| {
            fetched.push(*c);
            Ok(b1[c].clone())
        }, &root, vec![Change::Put("src/a/b/c.txt".into(), new.0.clone())])
        .unwrap();
        assert_eq!(fetched.len(), 4, "root, src, a, b");
        let new_dirs: Vec<_> = written.iter().filter(|b| !blocks.contains_key(&b.0)).collect();
        assert_eq!(new_dirs.len(), 4, "four new tree blocks");
        assert_ne!(root2.entry.git, root.entry.git);
        blocks.extend(new.1);
        blocks.extend(written);
        let mut src = |c: &Cid| Ok(blocks[c].clone());
        let r = tree::resolve(&access, &mut src, &root2.cid, root2.entry.epoch, "src/a/b/c.txt").unwrap();
        assert_eq!(tree::read_file(&access, &mut src, &r.child.unwrap()).unwrap(), b"new\n");
        // The unchanged padding keeps its CID.
        let p1 = tree::resolve(&access, &mut src, &root.cid, root.entry.epoch, "pad7").unwrap().child.unwrap();
        let p2 = tree::resolve(&access, &mut src, &root2.cid, root2.entry.epoch, "pad7").unwrap().child.unwrap();
        assert_eq!(p1, p2);
        // Deleting the only file of a directory removes the directory.
        let (root3, _) = tree::apply(&access, seal.as_ref(), &mut src, &root2, vec![Change::Delete("src/a/b/c.txt".into())]).unwrap();
        assert_eq!(root3.entry.size, root2.entry.size - 4);
    }
}

/// After a revocation, new blocks use the new epoch, unchanged blocks keep
/// theirs, and the root is resealed under the version's epoch.
#[test]
fn epochs_after_revocation() {
    let seed = Seed::from_bytes([7; 32]);
    let s0 = kunai_core::build::sealing(&seed, 0, 0);
    let s1 = kunai_core::build::sealing(&seed, 0, 1);
    let (ck0, ck1) = (s0.key, s1.key);
    let keys = move |e: u64| Ok(if e == 0 { ck0 } else { ck1 });
    let access = Access::Private { pin: s0.pin, keys: &keys };
    let mut blocks = Blocks::new();
    let a = keep(&mut blocks, tree::build_file("a", b"a\n", false, Some(&s0)).unwrap());
    let root = keep(&mut blocks, tree::build_dir("", vec![a.clone()], Some(&s0)).unwrap());
    // No change at all, but a new epoch: only the root is resealed.
    let b0 = blocks.clone();
    let (r1, w1) = tree::apply(&access, Some(&s1), &mut |c: &Cid| Ok(b0[c].clone()), &root, vec![]).unwrap();
    assert_eq!(w1.len(), 1);
    assert_eq!(r1.entry.epoch, Some(1));
    assert_eq!(r1.entry.git, root.entry.git);
    blocks.extend(w1);
    let b = keep(&mut blocks, tree::build_file("b", b"b\n", false, Some(&s1)).unwrap());
    let b1 = blocks.clone();
    let (r2, w2) = tree::apply(&access, Some(&s1), &mut |c: &Cid| Ok(b1[c].clone()), &r1, vec![Change::Put("b".into(), b)]).unwrap();
    blocks.extend(w2);
    let mut src = |c: &Cid| Ok(blocks[c].clone());
    let n = tree::load_node(&access, &mut src, &r2.cid, Some(1)).unwrap();
    let epochs: Vec<_> = n.children.iter().map(|c| (c.entry.name.as_str(), c.entry.epoch)).collect();
    assert_eq!(epochs, [("a", Some(0)), ("b", Some(1))]);
    assert_eq!(n.children[0].cid, a.cid, "unchanged file keeps its CID");
    // Opening the root under the wrong epoch fails.
    assert!(tree::load_node(&access, &mut src, &r2.cid, Some(0)).is_err());
}

/// Tampered trees are refused: wrong git IDs, wrong sizes, swapped blocks,
/// bad names and orders.
#[test]
fn tampering_is_detected() {
    let mut blocks = Blocks::new();
    let root = build(None, &mut blocks);
    let mut src = |c: &Cid| Ok(blocks[c].clone());
    let src_dir = tree::resolve(&Access::Public, &mut src, &root.cid, None, "src").unwrap().child.unwrap();
    let main = tree::resolve(&Access::Public, &mut src, &root.cid, None, "src/main.rs").unwrap().child.unwrap();

    // A file entry whose git ID lies.
    let mut liar = main.clone();
    liar.entry.git = vec![1; 20];
    assert!(matches!(tree::read_file(&Access::Public, &mut src, &liar), Err(Error::Hash(_))));
    // A file entry whose size lies.
    let mut liar = main.clone();
    liar.entry.size += 1;
    assert!(tree::read_file(&Access::Public, &mut src, &liar).is_err());
    // A block swapped for another.
    let readme = tree::resolve(&Access::Public, &mut src, &root.cid, None, "README.md").unwrap().child.unwrap();
    let mut swapped = main.clone();
    swapped.cid = readme.cid;
    assert!(tree::read_file(&Access::Public, &mut src, &swapped).is_err());

    // A directory entry with the wrong git ID: the path check fails.
    let mut bad_dir = src_dir.clone();
    bad_dir.entry.git = vec![3; 20];
    let mut top = tree::load_node(&Access::Public, &mut src, &root.cid, None).unwrap().children;
    for c in top.iter_mut() {
        if c.entry.name == "src" {
            *c = bad_dir.clone();
        }
    }
    let (bad_root, bb) = tree::build_dir("", top, None).unwrap();
    let mut all = blocks.clone();
    all.extend(bb);
    let mut src2 = |c: &Cid| Ok(all[c].clone());
    assert!(matches!(tree::resolve(&Access::Public, &mut src2, &bad_root.cid, None, "src/main.rs"), Err(Error::Hash(_))));
    assert!(tree::resolve(&Access::Public, &mut src2, &bad_root.cid, None, "README.md").is_ok(), "other paths still verify");

    // Hand-made blocks: out of order, bad name, mismatched counts.
    let enc = |links: Vec<Cid>, entries: Vec<tree::Entry>| {
        let b = kunai_core::records::to_cbor(&tree::TreeBlock { links, entries: Some(entries), sealed: None });
        (cids::cbor_cid(&b), b)
    };
    let e = |n: &str| tree::Entry { name: n.into(), ..main.entry.clone() };
    for (links, entries) in [
        (vec![main.cid, main.cid], vec![e("b"), e("a")]),
        (vec![main.cid, main.cid], vec![e("a"), e("A")]),
        (vec![main.cid], vec![e("..")]),
        (vec![main.cid], vec![e("cafe\u{301}")]),
        (vec![main.cid, main.cid], vec![e("a")]),
        (vec![src_dir.cid], vec![e("a")]),
    ] {
        let (cid, b) = enc(links, entries);
        assert!(tree::open_node(&Access::Public, &cid, &b, None).is_err());
    }
    let (cid, b) = enc(vec![main.cid], vec![e("a")]);
    assert!(tree::open_node(&Access::Public, &cid, &b, None).is_ok());
    assert!(tree::open_node(&Access::Public, &cid, &b, Some(0)).is_err(), "epoch on a public pin");
}

/// Reserved: gitlink entries and the origin and parents fields are accepted
/// and ignored by verifiers.
#[test]
fn reserved_kinds_and_fields_are_accepted() {
    let mut blocks = Blocks::new();
    let readme = keep(&mut blocks, tree::build_file("README", b"x\n", false, None).unwrap());
    let commit = [0xab; 20];
    let mh = ipld_core::cid::multihash::Multihash::<64>::wrap(0x00, &commit).unwrap();
    let sub = Child {
        entry: tree::Entry { name: "vendor".into(), kind: Kind::Gitlink, size: 0, exec: false, git: commit.to_vec(), epoch: None },
        cid: Cid::new_v1(cids::RAW, mh),
    };
    let root = keep(&mut blocks, tree::build_dir("", vec![readme, sub], None).unwrap());
    let mut src = |c: &Cid| blocks.get(c).cloned().ok_or(Error::Invalid("missing".into()));
    let r = tree::resolve(&Access::Public, &mut src, &root.cid, None, "vendor").unwrap();
    assert_eq!(r.child.as_ref().unwrap().entry.kind, Kind::Gitlink);
    assert!(tree::read_file(&Access::Public, &mut src, r.child.as_ref().unwrap()).is_err());
    let real = git::tree_id(&[
        git::GitEntry { mode: "100644", name: b"README", id: git::blob_id(b"x\n") },
        git::GitEntry { mode: "160000", name: b"vendor", id: commit },
    ]);
    assert_eq!(root.entry.oid(), real);

    let seed = Seed::from_bytes([8; 32]);
    let p = kunai_core::build::prepare_publish_tree(&seed, 0, None, &root, None, false, 1).unwrap();
    let v = verify::verify_version(&p.pin, &p.version_cid, p.body.version.as_ref().unwrap()).unwrap();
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
    assert!(bad(&|x| {
        x.n = 2;
        x.prev = Some(p.version_cid);
        x.origin = Some(p.version_cid);
    }), "origin after version 1");
    assert!(bad(&|x| x.meta.as_mut().unwrap().mime = "text/plain".into()), "tree with a file media type");
    assert!(bad(&|x| x.meta.as_mut().unwrap().git.id = vec![1; 19]), "short git ID");
}
