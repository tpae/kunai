//! Files of any size: sent from the disk, a few pieces in memory at a time,
//! resumed where an upload was cut, and laid out so that 64 GiB opens with
//! small blocks only.

#[path = "common/front.rs"]
mod front;

use front::*;
use kunai_cli::Instance;
use kunai_cli::repo::{self, FileNode, Summary, TreeDraft};
use kunai_core::cids::{self, Cid, RAW};
use kunai_core::keys::Seed;
use kunai_core::tree::{self, ChunkList, FANOUT};
use kunai_core::MAX_BLOCK;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

const MIB: u64 = 1 << 20;
const BIG: usize = 192 << 20;
/// More than the program with its windows, and less than the file.
const MEMORY: u64 = 160 * MIB;

fn no_progress(_: usize, _: usize, _: u64, _: u64) {}

fn plans(c: &mut kunai_server::Config) {
    let p = std::path::PathBuf::from(&c.data).with_extension("plans.toml");
    std::fs::write(&p, "default = \"any\"\n[plans.any]\n").unwrap();
    c.plans = Some(p.to_str().unwrap().into());
}

/// Run a program and return the most memory it, or one it waited for, had.
#[track_caller]
fn peak(mut c: Command) -> u64 {
    let err = tempfile::tempfile().unwrap();
    let child = c.stdout(std::process::Stdio::null()).stderr(err.try_clone().unwrap()).spawn().unwrap();
    let mut status = 0;
    // SAFETY: a plain system call on a child of ours that nobody else waits for.
    let used = unsafe {
        let mut u: libc::rusage = std::mem::zeroed();
        assert_eq!(libc::wait4(child.id() as i32, &mut status, 0, &mut u), child.id() as i32);
        u.ru_maxrss as u64 * if cfg!(target_os = "macos") { 1 } else { 1024 }
    };
    let mut said = String::new();
    std::io::Seek::rewind(&mut &err).unwrap();
    std::io::Read::read_to_string(&mut &err, &mut said).unwrap();
    assert_eq!(status, 0, "{:?}: {said}", c.get_args().collect::<Vec<_>>());
    used
}

#[track_caller]
fn small(what: &str, used: u64) {
    eprintln!("{what}: {} MiB", used / MIB);
    assert!(used < MEMORY, "{what} took {} MiB for a file of {} MiB", used / MIB, BIG as u64 / MIB);
}

fn same(a: &Path, b: &Path) -> bool {
    std::fs::read(a).unwrap() == std::fs::read(b).unwrap()
}

/// `kunai publish <file>` of a file that is no text pin makes a folder with
/// that one file; publishing, updating, reading and re-keying it hold some
/// pieces of it and never all of it.
#[test]
fn a_large_file_is_never_held_whole() {
    let s = start(plans);
    let mut data = noise(BIG);
    std::fs::write(s.at("weights.bin"), &data).unwrap();
    let kunai = |args: &[&str]| s.command("owner", "kunai", args, &[]);
    small("publish", peak(kunai(&["publish", "weights.bin"])));
    let pin = format!("{}/p/{}", s.base, s.line(&["pins"]).split('\t').next().unwrap());
    assert_eq!(s.line(&["get", &pin]).split_whitespace().last(), Some("weights.bin"));
    let file = format!("{pin}/files/weights.bin");
    small("get", peak(kunai(&["get", &file, "-o", "got.bin"])));
    assert!(same(&s.at("got.bin"), &s.at("weights.bin")));
    small("verify", peak(kunai(&["verify", &pin])));

    // One piece of it changes: one piece goes up.
    data[50 * CHUNK] ^= 1;
    std::fs::write(s.at("weights.bin"), &data).unwrap();
    s.got.store(0, Ordering::SeqCst);
    small("update", peak(kunai(&["update", &pin, "weights.bin"])));
    let up = s.got.load(Ordering::SeqCst);
    assert!(up < 2 * MIB, "{up} bytes sent for one changed piece");
    s.ok(&["get", &format!("{pin}/v/2"), "-o", "folder"]);
    assert!(same(&s.at("folder/weights.bin"), &s.at("weights.bin")));

    small("rekey", peak(kunai(&["rekey", &pin])));
    s.ok(&["get", &file, "-o", "again.bin"]);
    assert!(same(&s.at("again.bin"), &s.at("weights.bin")));

    // One large file does not take the place of a folder by accident.
    std::fs::create_dir(s.at("two")).unwrap();
    std::fs::write(s.at("two/a.txt"), "a\n").unwrap();
    std::fs::write(s.at("two/b.txt"), "b\n").unwrap();
    let two = s.line(&["publish", "two"]);
    assert!(s.fails(&["update", &two, "weights.bin"]).contains("folder"));
}

/// The same through git.
#[test]
fn git_moves_a_large_file_in_pieces() {
    let s = start(plans);
    std::fs::create_dir(s.at("first")).unwrap();
    std::fs::write(s.at("first/README.md"), "# weights\n").unwrap();
    let pin = s.line(&["publish", "first"]);
    let id = pin.rsplit('/').next().unwrap().to_string();
    let url = format!("kunai://{}/{id}", s.base.trim_start_matches("http://"));
    // git itself streams a file above the first size, and maps no more of
    // its pack into memory than the others say.
    let set = [("core.bigFileThreshold", "1m"), ("core.packedGitWindowSize", "1m"), ("core.packedGitLimit", "8m")];
    let names: Vec<(String, String)> = (0..set.len()).map(|i| (format!("GIT_CONFIG_KEY_{i}"), format!("GIT_CONFIG_VALUE_{i}"))).collect();
    let mut cfg = vec![("GIT_CONFIG_COUNT", "3")];
    for ((k, v), (name, value)) in names.iter().zip(set) {
        cfg.extend([(k.as_str(), name), (v.as_str(), value)]);
    }
    let git = |args: &[&str]| s.command("owner", "git", args, &cfg);
    let run = |args: &[&str]| {
        let o = git(args).output().unwrap();
        assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
    };
    run(&["clone", "-q", &url, "work"]);
    std::fs::write(s.at("work/weights.bin"), noise(BIG)).unwrap();
    run(&["-C", "work", "add", "."]);
    run(&["-C", "work", "-c", "user.name=a", "-c", "user.email=a@b.c", "commit", "-qm", "weights"]);
    small("git push", peak(git(&["-C", "work", "push", "-q", "origin", "main"])));
    small("git clone", peak(git(&["clone", "-q", &url, "clone"])));
    assert!(same(&s.at("work/weights.bin"), &s.at("clone/weights.bin")));
}

/// Killed in the middle, the same command sends what was not stored yet and
/// nothing twice.
#[test]
fn an_upload_goes_on_where_it_was_cut() {
    let s = start(plans);
    std::fs::write(s.at("weights.bin"), noise(BIG)).unwrap();
    let mut c = s.command("owner", "kunai", &["publish", "weights.bin"], &[]).stderr(std::process::Stdio::null()).spawn().unwrap();
    let start = Instant::now();
    while s.got.load(Ordering::SeqCst) < 100 * MIB {
        assert!(start.elapsed() < Duration::from_secs(60) && c.try_wait().unwrap().is_none(), "it was not cut");
        std::thread::sleep(Duration::from_millis(2));
    }
    c.kill().unwrap();
    c.wait().unwrap();
    // What the server has read by now is stored; ask until that stands still.
    let seed = Seed::from_text(std::fs::read_to_string(s.at("owner/seed")).unwrap().trim()).unwrap();
    let inst = Instance::new(&s.base);
    let stored = || inst.usage(&seed, Some(0)).unwrap()["usage"]["staged_bytes"].as_u64().unwrap();
    let mut have = stored();
    loop {
        std::thread::sleep(Duration::from_millis(500));
        let now = stored();
        if now == have {
            break;
        }
        have = now;
    }
    assert!(have > 30 * MIB && have < BIG as u64, "{have} bytes were stored");
    s.got.store(0, Ordering::SeqCst);
    let pin = s.line(&["publish", "weights.bin"]);
    let up = s.got.load(Ordering::SeqCst);
    let left = BIG as u64 - have;
    eprintln!("stored {have}, left {left}, sent {up}");
    assert!(up < left + have / 100, "{up} bytes sent, {left} were missing");
    s.ok(&["get", &format!("{pin}/files/weights.bin"), "-o", "got.bin"]);
    assert!(same(&s.at("got.bin"), &s.at("weights.bin")));
}

/// The second pass over a file must find what the first one found.
#[test]
fn a_file_that_changes_under_an_upload_is_an_error() {
    let s = start(plans);
    let path = s.at("weights.bin");
    let data = noise(20 * CHUNK);
    std::fs::write(&path, &data).unwrap();
    let (inst, seed) = (Instance::new(&s.base), Seed::generate());
    let files: BTreeMap<String, FileNode> = [("weights.bin".to_string(), FileNode::Disk { path: path.clone(), size: data.len() as u64, exec: false })].into();
    let e = repo::publish_tree_new(
        &inst,
        &seed,
        None,
        false,
        &|k| {
            let d = repo::build_files(&files, k)?;
            let mut other = data.clone();
            other[7 * CHUNK] ^= 1;
            std::fs::write(&path, &other)?;
            Ok(d)
        },
        &no_progress,
    )
    .unwrap_err();
    let e = format!("{e:#}");
    assert!(e.contains("weights.bin") && e.contains("changed"), "{e}");
    assert!(!inst.pin_exists(&seed.pin_key(0).pin_id()).unwrap());
}

/// 64 GiB: 65,539 pieces in five lists under one. No block is over 1 MiB,
/// a range opens three lists at most, and the server takes the version. The
/// file is one piece over and over, so its lists are real and its bytes few.
#[test]
fn a_file_of_64_gib_has_small_blocks_only() {
    let s = start(|c| {
        plans(c);
        c.link_max_bytes = MIB;
    });
    let (inst, seed) = (Instance::new(&s.base), Seed::generate());
    let size = 64u64 << 30;
    let n = size.div_ceil(CHUNK as u64) as usize;
    assert_eq!(n, 65_539);
    let last = (size - (n as u64 - 1) * CHUNK as u64) as usize;
    let make = |root: &kunai_core::keys::NodeKey, wrong: &str| {
        let key = tree::path_key(root, "model.bin").unwrap();
        let (full, end) = (tree::seal_piece(&key, &vec![7u8; CHUNK]), tree::seal_piece(&key, &vec![7u8; last]));
        let mut leaves = vec![full.0; n - 1];
        leaves.push(end.0);
        if wrong == "piece" {
            // The short piece where a whole one belongs, in the second list.
            leaves.swap(FANOUT + 5, n - 1);
        }
        let mut lists = vec![];
        let mut c = tree::file_of_pieces("model.bin", &leaves, size, false, [1; 20], &key, &mut lists).unwrap();
        assert!(lists.len() >= 3 && lists.iter().all(|b| b.1.len() <= MAX_BLOCK), "{:?}", lists.iter().map(|b| b.1.len()).collect::<Vec<_>>());
        let top = lists.last().unwrap().1.clone();
        let mut top: ChunkList = tree::decode_block(&top).unwrap();
        match wrong {
            "order" => top.chunks.swap(0, 4),
            "short" => drop(top.chunks.pop()),
            "size" => top.size -= 1,
            // The chunks of a list where the list belongs.
            "flat" => top.chunks[4] = leaves[n - 1],
            _ => {}
        }
        if wrong != "" {
            let b = kunai_core::records::to_cbor(&top);
            c.cid = cids::cbor_cid(&b);
            lists.push((c.cid, b));
        }
        let (root, dirs) = tree::build_dir("", vec![c], root).unwrap();
        let blocks: HashMap<Cid, Vec<u8>> = [full, end].into_iter().chain(lists).chain(dirs).collect();
        let summary = Summary { files: 1, bytes: size, largest: size };
        TreeDraft { root, blocks, summary, findings: vec![], pieces: Default::default() }
    };
    for wrong in ["piece", "order", "short", "size", "flat"] {
        let e = repo::publish_tree_new(&inst, &seed, None, false, &|k| Ok(make(k, wrong)), &no_progress).unwrap_err();
        assert!(format!("{e:#}").contains("chunk list"), "{wrong}: {e:#}");
    }
    let p = repo::publish_tree_new(&inst, &seed, None, false, &|k| Ok(make(k, "")), &no_progress).unwrap();
    std::fs::create_dir_all(s.at("owner")).unwrap();
    std::fs::write(s.at("owner/seed"), format!("{}\n", seed.to_text())).unwrap();
    let file = format!("{}/files/model.bin", p.published.address);
    s.counts();
    for at in [0, 16 * (1u64 << 30) - 3, 40 * (1 << 30) + 12345, size - 6] {
        assert_eq!(s.ok(&["get", &file, "--range", &format!("{at}-{}", at + 5)]), [7; 6]);
        let (sent, asked) = s.counts();
        let pieces = asked.iter().filter(|c| cids::parse(c).unwrap().codec() == RAW).count();
        assert!(asked.len() <= 9 && pieces <= 2 && sent < 32 << 10, "{at}: {sent} bytes from the server, blocks {asked:?}");
    }
    let link = s.line(&["share", &p.published.address]);
    let r = reqwest::blocking::get(format!("{link}/raw/model.bin")).unwrap();
    assert_eq!(r.status(), 413);
}
