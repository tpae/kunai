//! Files of any size: sent from the disk, a few pieces in memory at a time,
//! resumed where an upload was cut, and laid out so that 64 GiB opens with
//! small blocks only.

#[path = "common/front.rs"]
mod front;

use front::*;
use kunai_cli::Instance;
use kunai_cli::repo::{self, FileNode, Summary, TreeDraft};
use kunai_core::MAX_BLOCK;
use kunai_core::cids::{self, Cid, RAW};
use kunai_core::keys::Seed;
use kunai_core::tree::{self, ChunkList, FANOUT, PieceList};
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
    std::fs::write(&p, "default = \"any\"\n[plans.any]\n[unclaimed]\nbytes_per_address_per_day = \"unlimited\"\n").unwrap();
    c.plans = Some(p.to_str().unwrap().into());
}

/// Run a program and return the most memory it, or one it waited for, had.
///
/// On Linux a child's peak starts at the peak of the process that started
/// it: the kernel notes the memory of the image that `exec` replaces, and
/// until then that is a copy of this test with every file it has read. So
/// the program is started, and measured, by a process that has read none:
/// this test binary again, running `a_measured_child` alone.
#[track_caller]
fn peak(c: Command) -> u64 {
    let out = tempfile::NamedTempFile::new().unwrap();
    let mut m = Command::new(std::env::current_exe().unwrap());
    m.args(["--exact", "a_measured_child", "--nocapture"]);
    if let Some(d) = c.get_current_dir() {
        m.current_dir(d);
    }
    for (k, v) in c.get_envs() {
        match v {
            Some(v) => m.env(k, v),
            None => m.env_remove(k),
        };
    }
    m.env(MEASURE, out.path()).env(format!("{MEASURE}_N"), (c.get_args().count() + 1).to_string());
    for (i, a) in std::iter::once(c.get_program()).chain(c.get_args()).enumerate() {
        m.env(format!("{MEASURE}_{i}"), a);
    }
    let o = m.output().unwrap();
    let said = std::fs::read_to_string(out.path()).unwrap();
    assert!(o.status.success() && !said.is_empty(), "{:?}: {}", c.get_args().collect::<Vec<_>>(), String::from_utf8_lossy(&o.stderr));
    said.parse().unwrap()
}

/// Names the file for the result; `_N` and `_0`, `_1`… hold the command.
const MEASURE: &str = "KUNAI_TEST_MEASURE";

/// Set for a command that is measured as on a machine with two cores.
const TWO_CORES: &str = "KUNAI_TEST_TWO_CORES";

/// Keep this process and its children on two of the cores it may use.
#[cfg(target_os = "linux")]
fn two_cores() {
    // SAFETY: plain system calls on a set of this function's own.
    unsafe {
        let mut may: libc::cpu_set_t = std::mem::zeroed();
        let size = std::mem::size_of::<libc::cpu_set_t>();
        assert_eq!(libc::sched_getaffinity(0, size, &mut may), 0);
        let mut two: libc::cpu_set_t = std::mem::zeroed();
        (0..libc::CPU_SETSIZE as usize).filter(|i| libc::CPU_ISSET(*i, &may)).take(2).for_each(|i| libc::CPU_SET(i, &mut two));
        assert_eq!(libc::sched_setaffinity(0, size, &two), 0);
    }
}

/// No test of its own: `peak` runs it in a process of its own.
#[test]
fn a_measured_child() {
    let Some(out) = std::env::var_os(MEASURE) else { return };
    let arg = |i: usize| std::env::var_os(format!("{MEASURE}_{i}")).unwrap();
    let n: usize = std::env::var(format!("{MEASURE}_N")).unwrap().parse().unwrap();
    let mut c = Command::new(arg(0));
    c.args((1..n).map(arg)).env_remove(MEASURE).stdout(std::process::Stdio::null());
    #[cfg(target_os = "linux")]
    if std::env::var_os(TWO_CORES).is_some() {
        two_cores();
    }
    #[expect(clippy::zombie_processes, reason = "wait4 below waits for it")]
    let child = c.spawn().unwrap();
    let mut status = 0;
    // SAFETY: a plain system call on a child of ours that nobody else waits for.
    let used = unsafe {
        let mut u: libc::rusage = std::mem::zeroed();
        assert_eq!(libc::wait4(child.id() as i32, &mut status, 0, &mut u), child.id() as i32);
        u.ru_maxrss as u64 * if cfg!(target_os = "macos") { 1 } else { 1024 }
    };
    assert_eq!(status, 0, "the command failed");
    std::fs::write(out, used.to_string()).unwrap();
}

/// The measurement itself: what this process holds is not counted, and what
/// the child holds is, also when only a child of the child does.
#[test]
fn the_measurement_sees_the_child_and_not_the_test() {
    let held = std::hint::black_box(noise(BIG));
    let dd = |mib: u32| format!("dd if=/dev/zero of=/dev/null bs={mib}M count=1 2>/dev/null");
    let sh = |script: String| {
        let mut c = Command::new("sh");
        c.args(["-c", &script]);
        c
    };
    let little = peak(sh(dd(1)));
    assert!(little < 32 * MIB, "{} MiB for a command that needs almost none", little / MIB);
    // Not the last command, so that the shell cannot become it.
    let much = peak(sh(format!("{}; true", dd(192))));
    assert!(much >= BIG as u64, "{} MiB for a command that holds {} MiB", much / MIB, BIG as u64 / MIB);
    drop(held);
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

    s.ok(&["rekey", &pin]);
    s.ok(&["get", &file, "-o", "again.bin"]);
    assert!(same(&s.at("again.bin"), &s.at("weights.bin")));

    // One large file does not take the place of a folder by accident.
    std::fs::create_dir(s.at("two")).unwrap();
    std::fs::write(s.at("two/a.txt"), "a\n").unwrap();
    std::fs::write(s.at("two/b.txt"), "b\n").unwrap();
    let two = s.line(&["publish", "two"]);
    assert!(s.fails(&["update", &two, "weights.bin"]).contains("folder"));
}

/// Re-keying holds a window of blocks and a few that are being sealed, however
/// large the file is: one three times as large takes no more. Measured on two
/// cores, where it used to take the most (D287): there, freed blocks stayed
/// with the allocator of each thread, and the peak grew with the file.
#[test]
fn rekeying_a_larger_file_takes_no_more_memory() {
    let s = start(plans);
    let rekey = |name: &str, size: usize| {
        std::fs::write(s.at(name), noise(size)).unwrap();
        let pin = s.line(&["publish", name]);
        let used = peak(s.command("owner", "kunai", &["rekey", &pin], &[(TWO_CORES, "1")]));
        eprintln!("rekey of {} MiB: {} MiB", size as u64 / MIB, used / MIB);
        s.ok(&["get", &format!("{pin}/files/{name}"), "-o", "got.bin"]);
        assert!(same(&s.at("got.bin"), &s.at(name)));
        std::fs::remove_file(s.at("got.bin")).unwrap();
        used
    };
    let one = rekey("one.bin", BIG);
    let three = rekey("three.bin", 3 * BIG);
    assert!(three < one + 24 * MIB, "{} MiB for one file and {} MiB for one three times as large", one / MIB, three / MIB);
    for used in [one, three] {
        assert!(used < 124 * MIB, "{} MiB, where the window and what is being sealed take about 90", used / MIB);
    }
}

/// What makes git itself stream a file above the first size, and map no more
/// of its pack into memory than the others say.
const GIT: [(&str, &str); 7] = [
    ("GIT_CONFIG_COUNT", "3"),
    ("GIT_CONFIG_KEY_0", "core.bigFileThreshold"),
    ("GIT_CONFIG_VALUE_0", "1m"),
    ("GIT_CONFIG_KEY_1", "core.packedGitWindowSize"),
    ("GIT_CONFIG_VALUE_1", "1m"),
    ("GIT_CONFIG_KEY_2", "core.packedGitLimit"),
    ("GIT_CONFIG_VALUE_2", "8m"),
];

#[track_caller]
fn run(s: &Srv, args: &[&str]) {
    let o = s.command("owner", "git", args, &GIT).output().unwrap();
    assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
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
    let git = |args: &[&str]| s.command("owner", "git", args, &GIT);
    let run = |args: &[&str]| run(&s, args);
    run(&["clone", "-q", &url, "work"]);
    std::fs::write(s.at("work/weights.bin"), noise(BIG)).unwrap();
    run(&["-C", "work", "add", "."]);
    run(&["-C", "work", "-c", "user.name=a", "-c", "user.email=a@b.c", "commit", "-qm", "weights"]);
    small("git push", peak(git(&["-C", "work", "push", "-q", "origin", "main"])));
    small("git clone", peak(git(&["clone", "-q", &url, "clone"])));
    assert!(same(&s.at("work/weights.bin"), &s.at("clone/weights.bin")));
}

/// A large file changed in three commits on two branches. Pushing and
/// cloning hold some pieces of it, a piece that did not change is stored once,
/// and a shallow clone takes one version of the file.
/// `KUNAI_TEST_BIG_MIB` is its size.
#[test]
fn a_large_file_with_a_history() {
    let mib: usize = std::env::var("KUNAI_TEST_BIG_MIB").map_or(BIG >> 20, |v| v.parse().unwrap());
    let size = mib << 20;
    let s = start(plans);
    let url = s.line(&["new"]);
    run(&s, &["init", "-q", "-b", "main", "work"]);
    let timed = |what: &str, args: &[&str]| {
        s.counts();
        let t = Instant::now();
        let used = peak(s.command("owner", "git", args, &GIT));
        let asked = s.front.take().len();
        eprintln!("{what}: {} MiB of memory, {:.1} s, {asked} blocks read", used / MIB, t.elapsed().as_secs_f64());
        assert!(used < MEMORY, "{what} took {} MiB for a file of {mib} MiB", used / MIB);
        asked
    };
    let commit = |at: usize, name: &str| {
        // In place: the test does not hold the file either.
        let f = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(s.at("work/weights.bin")).unwrap();
        if f.metadata().unwrap().len() == 0 {
            let mut f = &f;
            for i in 0..mib {
                std::io::Write::write_all(&mut f, &piece(i)).unwrap();
            }
        }
        std::os::unix::fs::FileExt::write_all_at(&f, name.as_bytes(), (at * CHUNK) as u64).unwrap();
        run(&s, &["-C", "work", "add", "."]);
        run(&s, &["-C", "work", "-c", "user.name=a", "-c", "user.email=a@b.c", "commit", "-qm", name]);
    };
    commit(3, "one");
    commit(50, "two");
    run(&s, &["-C", "work", "checkout", "-q", "-b", "dev", "HEAD~1"]);
    commit(100, "three");
    timed("git push", &["-C", "work", "push", "-q", &url, "main", "dev"]);
    let stored = du(Path::new(&s.cfg.data));
    eprintln!("stored: {} MiB", stored / MIB);
    // The file once and one piece for each change, sealed, with their lists.
    assert!(stored < (size + size / 50 + (8 << 20)) as u64, "{stored} bytes for {size}");
    let pieces = size.div_ceil(CHUNK);
    let shallow = timed("shallow clone", &["clone", "-q", "--depth", "1", &url, "shallow"]);
    // Three quarters of a MiB each, more or less.
    assert!(shallow < pieces * 3 / 2 + 40, "{shallow} blocks for a file of {pieces} MiB");
    assert!(same_file(&s.at("work/.git"), "main", &s.at("shallow/weights.bin")));
    std::fs::remove_dir_all(s.at("shallow")).unwrap();
    let full = timed("full clone", &["clone", "-q", &url, "clone"]);
    eprintln!("full clone: {} MiB on disk, {full} blocks", du(&s.at("clone")) / MIB);
    assert!(same_file(&s.at("work/.git"), "main", &s.at("clone/weights.bin")));
    run(&s, &["-C", "clone", "checkout", "-q", "dev"]);
    assert!(same_file(&s.at("work/.git"), "dev", &s.at("clone/weights.bin")));
}

/// A mebibyte that no other `i` has.
fn piece(i: usize) -> Vec<u8> {
    let mut x = (i as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let mut out = Vec::with_capacity(1 << 20);
    while out.len() < 1 << 20 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.extend_from_slice(&x.to_le_bytes());
    }
    out
}

fn du(p: &Path) -> u64 {
    let m = std::fs::symlink_metadata(p).unwrap();
    if m.is_dir() { std::fs::read_dir(p).unwrap().map(|e| du(&e.unwrap().path())).sum() } else { m.len() }
}

/// Whether `file` has the blob ID that `branch` has for it.
fn same_file(git: &Path, branch: &str, file: &Path) -> bool {
    let id = |args: &[&str]| {
        let o = Command::new("git").arg("--git-dir").arg(git).args(["-c", "core.bigFileThreshold=1m"]).args(args).output().unwrap();
        assert!(o.status.success());
        o.stdout
    };
    id(&["rev-parse", &format!("{branch}:weights.bin")]) == id(&["hash-object", "--no-filters", file.to_str().unwrap()])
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
    // What it had sent may still be on its way, for longer than the wait below
    // when the disk is slow, and would count as sent by the next one.
    let start = Instant::now();
    while s.open.load(Ordering::SeqCst) > 0 {
        assert!(start.elapsed() < Duration::from_secs(60), "the server still reads what the killed command sent");
        std::thread::sleep(Duration::from_millis(2));
    }
    // What the server has read is stored; ask until that stands still.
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
    // As it is stored now, and as it was before layout 4 (`old`), when the
    // lists said in the clear how much they hold.
    let make = |root: &kunai_core::keys::NodeKey, wrong: &str, old: bool| {
        let key = tree::path_key(root, "model.bin").unwrap().squeezing(false);
        let (full, end) = (tree::seal_piece(&key, &vec![7u8; CHUNK]), tree::seal_piece(&key, &vec![7u8; last]));
        let mut leaves = vec![full.0; n - 1];
        leaves.push(end.0);
        if wrong == "piece" {
            // The short piece where a whole one belongs, in the second list.
            leaves.swap(FANOUT + 5, n - 1);
        }
        let mut lists = vec![];
        let pieces: Vec<(Cid, u64)> = leaves.iter().map(|l| (*l, if *l == end.0 { last as u64 } else { CHUNK as u64 })).collect();
        let mut c = tree::file_of_pieces("model.bin", &pieces, tree::Cut::Fixed, false, [1; 20], &key, &mut lists).unwrap();
        if old {
            lists.clear();
            c.cid = tree::chunk_lists(&leaves, size, CHUNK, FANOUT, &mut lists);
        }
        assert!(lists.len() >= 3 && lists.iter().all(|b| b.1.len() <= MAX_BLOCK), "{:?}", lists.iter().map(|b| b.1.len()).collect::<Vec<_>>());
        let top = lists.last().unwrap().1.clone();
        let change = |links: &mut Vec<Cid>| match wrong {
            "order" => links.swap(0, 4),
            "short" => drop(links.pop()),
            // The chunks of a list where the list belongs.
            "flat" => links[4] = leaves[n - 1],
            _ => {}
        };
        if !wrong.is_empty() {
            let b = if old {
                let mut top: ChunkList = tree::decode_block(&top).unwrap();
                change(&mut top.chunks);
                top.size -= u64::from(wrong == "size");
                kunai_core::records::to_cbor(&top)
            } else {
                let mut top: PieceList = tree::decode_block(&top).unwrap();
                change(&mut top.pieces);
                kunai_core::records::to_cbor(&top)
            };
            c.cid = cids::cbor_cid(&b);
            lists.push((c.cid, b));
        }
        let (root, dirs) = tree::build_dir("", vec![c], root).unwrap();
        let blocks: HashMap<Cid, Vec<u8>> = [full, end].into_iter().chain(lists).chain(dirs).collect();
        let summary = Summary { files: 1, bytes: size, largest: size };
        TreeDraft { root, blocks, summary, least: Default::default(), findings: vec![], pieces: Default::default() }
    };
    for wrong in ["piece", "order", "short", "size", "flat"] {
        let e = repo::publish_tree_new(&inst, &seed, None, false, &|k| Ok(make(k, wrong, true)), &no_progress).unwrap_err();
        assert!(format!("{e:#}").contains("chunk list"), "{wrong}: {e:#}");
    }
    // What the sealed part says is for readers to check.
    for wrong in ["order", "flat"] {
        let e = repo::publish_tree_new(&inst, &seed, None, false, &|k| Ok(make(k, wrong, false)), &no_progress).unwrap_err();
        assert!(format!("{e:#}").contains("piece list"), "{wrong}: {e:#}");
    }
    repo::publish_tree_new(&inst, &seed, None, false, &|k| Ok(make(k, "", true)), &no_progress).unwrap();
    let p = repo::publish_tree_new(&inst, &seed, None, false, &|k| Ok(make(k, "", false)), &no_progress).unwrap();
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
