//! What is on the disk when a client is told that something was done. The
//! server's system calls are recorded (`strace`), and the order of write,
//! flush and rename is read from them. A process that is killed does not
//! show this: the kernel still has its pages then. See docs/durability.md.
#![cfg(target_os = "linux")]

mod common;

use common::{Server, within};
use kunai_core::keys::Seed;
use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
enum Did {
    /// Bytes went to a file, or its length changed.
    Wrote(String),
    /// A file or directory is on the disk.
    Flushed(String),
    Renamed(String, String),
    Deleted(String),
    /// The first bytes of an answer to a client.
    Answered(String),
}

/// The system calls while `f` runs.
fn traced(s: &Server, f: impl FnOnce()) -> Vec<Did> {
    let out = s.dir.path().join("trace");
    let _ = std::fs::remove_file(&out);
    let calls = "trace=rename,renameat,renameat2,unlink,unlinkat,link,linkat,fsync,fdatasync,pwrite64,write,writev,sendto,ftruncate";
    let mut t = Command::new("strace")
        .args(["-f", "-y", "-s", "40", "-e", calls, "-o", out.to_str().unwrap(), "-p", &s.child.as_ref().unwrap().id().to_string()])
        .stderr(Stdio::piped())
        .spawn()
        .expect("this test needs strace");
    // It says so once it has attached to every thread.
    let mut e = t.stderr.take().unwrap();
    let mut b = [0; 1];
    std::io::Read::read_exact(&mut e, &mut b).unwrap();
    std::thread::sleep(Duration::from_millis(700));
    f();
    std::thread::sleep(Duration::from_millis(200));
    unsafe { libc::kill(t.id() as i32, libc::SIGINT) };
    let mut said = String::new();
    std::io::Read::read_to_string(&mut e, &mut said).unwrap();
    t.wait().unwrap();
    let text = std::fs::read_to_string(&out).unwrap();
    let v = parse(&text);
    assert!(v.iter().any(|d| matches!(d, Did::Answered(_))), "no answer in the trace:\n{text}\nstrace said: {}{said}", b[0] as char);
    v
}

fn parse(text: &str) -> Vec<Did> {
    let mut open: HashMap<&str, String> = HashMap::new();
    let mut out = vec![];
    for l in text.lines() {
        let Some((tid, l)) = l.split_once(' ') else { continue };
        let l = l.trim_start();
        // A call that another thread's came into: a write counts from its
        // beginning, a flush from its end.
        let whole = if let Some(begun) = l.strip_suffix("<unfinished ...>") {
            open.insert(tid, begun.to_string());
            if begun.starts_with("fsync")
                || begun.starts_with("fdatasync")
                || begun.starts_with("rename")
                || begun.starts_with("unlink")
                || begun.starts_with("link")
            {
                continue;
            }
            begun.to_string()
        } else if l.starts_with("<...") {
            let begun = open.remove(tid).unwrap_or_default();
            if !(begun.starts_with("fsync")
                || begun.starts_with("fdatasync")
                || begun.starts_with("rename")
                || begun.starts_with("unlink")
                || begun.starts_with("link"))
            {
                continue;
            }
            format!("{begun}{}", l.split_once("resumed>").map_or("", |x| x.1))
        } else {
            l.to_string()
        };
        if whole.contains("= -1") {
            continue;
        }
        let call = whole.split('(').next().unwrap();
        let fd = || whole.split_once('<').and_then(|x| x.1.split_once('>')).map(|x| x.0.to_string()).unwrap_or_default();
        let quoted: Vec<String> = whole.split('"').skip(1).step_by(2).map(String::from).collect();
        match call {
            "fsync" | "fdatasync" => out.push(Did::Flushed(fd())),
            "rename" | "renameat" | "renameat2" => out.push(Did::Renamed(quoted[0].clone(), quoted[1].clone())),
            "unlink" | "unlinkat" => out.push(Did::Deleted(quoted[0].clone())),
            _ if whole.contains("\"HTTP/1.1 ") => out.push(Did::Answered(quoted[0].chars().take(12).collect())),
            _ if fd().starts_with('/') => out.push(Did::Wrote(fd())),
            _ => {}
        }
    }
    out
}

/// Everything before the answer to the request, which is the last one: what
/// came later cannot help the client who has it.
fn until_answered(v: &[Did]) -> &[Did] {
    let at = v.iter().rposition(|d| matches!(d, Did::Answered(_))).unwrap();
    &v[..at]
}

fn parent(p: &str) -> &str {
    p.rsplit_once('/').unwrap().0
}

/// No bytes went to `file` after it was last flushed.
#[track_caller]
fn is_down(v: &[Did], file: &str) {
    let wrote = v.iter().rposition(|d| matches!(d, Did::Wrote(f) if f.ends_with(file)));
    let flushed = v.iter().rposition(|d| matches!(d, Did::Flushed(f) if f.ends_with(file)));
    let wrote = wrote.unwrap_or_else(|| panic!("{file} was not written: {v:#?}"));
    assert!(flushed.is_some_and(|f| f > wrote), "{file} was written after its last flush: {v:#?}");
}

#[test]
fn what_a_client_is_told_is_on_the_disk() {
    let s = Server::start(&[]);
    let seed = Seed::generate();
    // The first publish makes directories; the second is the ordinary one.
    for round in 0..2 {
        let mut pin = None;
        let v = traced(&s, || pin = Some(s.publish(&seed, &format!("text {round}\n")).0));
        let v = until_answered(&v);
        let renames: Vec<(usize, &String, &String)> = v
            .iter()
            .enumerate()
            .filter_map(|(i, d)| if let Did::Renamed(a, b) = d { Some((i, a, b)) } else { None })
            .filter(|r| r.2.contains("/store/"))
            .collect();
        assert!(renames.iter().any(|r| r.2.contains("/ipfs/")) && renames.iter().any(|r| r.2.contains("/ipns/")), "{v:#?}");
        let index = v.iter().position(|d| matches!(d, Did::Wrote(f) if f.ends_with("kunai.db-wal"))).unwrap();
        for (i, staged, at) in renames {
            // Bytes, flush, rename, flush of the directory.
            let of = |d: &Did, p: &str, w: bool| matches!(d, Did::Wrote(f) if w && f == p) || matches!(d, Did::Flushed(f) if !w && f == p);
            let flushed = v[..i].iter().rposition(|d| of(d, staged, false)).unwrap_or_else(|| panic!("{at} got its name before its bytes: {v:#?}"));
            assert!(v[..i].iter().rposition(|d| of(d, staged, true)).is_none_or(|w| w < flushed), "{at}: written after its flush");
            assert!(v[i..].iter().any(|d| of(d, parent(at), false)), "the name of {at} is not on the disk: {v:#?}");
            // The index names nothing that is not there.
            if at.contains("/ipfs/") {
                assert!(i < index, "{at} came after the index that names it: {v:#?}");
            }
        }
        is_down(v, "kunai.db-wal");
        assert!(pin.is_some());
    }

    // An unpin: the names are gone from the disk too, and the index says so.
    let (pin, _) = s.publish(&seed, "goes again\n");
    let v = traced(&s, || {
        kunai_cli::unpin(&s.inst(), &seed, &pin, None).unwrap();
        within("the blocks go", 10, || s.count("SELECT count(*) FROM gc_queue") == 0);
    });
    let deleted: Vec<(usize, &String)> =
        v.iter().enumerate().filter_map(|(i, d)| if let Did::Deleted(p) = d { Some((i, p)) } else { None }).filter(|d| d.1.contains("/store/")).collect();
    assert!(deleted.iter().any(|d| d.1.contains("/ipfs/")) && deleted.iter().any(|d| d.1.contains("/ipns/")), "{v:#?}");
    for (i, p) in deleted {
        assert!(v[i..].iter().any(|d| matches!(d, Did::Flushed(f) if f == parent(p))), "{p} can come back after a power cut: {v:#?}");
    }
    is_down(until_answered(&v), "kunai.db-wal");
}

/// The record that leads to a publish's blocks gets its name when theirs are
/// on the disk, though all go to the store as one job (D328).
#[test]
fn a_record_is_named_after_its_blocks_are_there_to_stay() {
    let s = Server::start(&[]);
    let seed = Seed::generate();
    s.publish(&seed, "the first makes the folders\n");
    let v = traced(&s, || drop(s.publish(&seed, "the second\n")));
    let named = |dir: &str| v.iter().rposition(|d| matches!(d, Did::Renamed(_, to) if to.contains(dir))).unwrap();
    let (blocks, record) = (named("/store/ipfs/"), named("/store/ipns/"));
    let down = v.iter().enumerate().skip(blocks).find(|(_, d)| matches!(d, Did::Flushed(f) if f.ends_with("/store/ipfs"))).unwrap().0;
    assert!(down < record, "{v:#?}");
}

/// A restore puts the new index in the place of the old in an order that a
/// power cut cannot spoil: a log of the old index must never lie beside the
/// new one, nor the old index without its log.
#[test]
fn a_restore_changes_the_index_in_one_step() {
    let mut s = Server::start(&[]);
    let seed = Seed::generate();
    s.publish(&seed, "one\n");
    let to = s.dir.path().join("backup");
    s.cli(&["backup", to.to_str().unwrap()]);
    s.publish(&seed, "after the backup\n");
    s.kill(); // its log holds the last publish
    assert!(std::fs::metadata(s.data().join("kunai.db-wal")).unwrap().len() > 0);

    let (o, v) = {
        let out = s.dir.path().join("trace");
        let mut c = Command::new("strace");
        c.args(["-f", "-y", "-e", "trace=rename,renameat,renameat2,unlink,unlinkat,fsync,fdatasync,pwrite64,ftruncate", "-o", out.to_str().unwrap()]);
        c.arg(env!("CARGO_BIN_EXE_kunai-server")).args(["restore", to.to_str().unwrap(), "--force"]);
        let own = s.command();
        c.envs(own.get_envs().filter_map(|(k, v)| Some((k, v?))));
        let o = c.output().expect("this test needs strace");
        (o, parse(&std::fs::read_to_string(&out).unwrap()))
    };
    assert!(o.status.success(), "{o:?}");
    let new = v.iter().position(|d| matches!(d, Did::Renamed(_, b) if b.ends_with("/kunai.db"))).unwrap();
    let Did::Renamed(from, _) = &v[new] else { unreachable!() };
    is_down(&v[..new], from);
    let log = v.iter().position(|d| matches!(d, Did::Deleted(f) if f.ends_with("/kunai.db-wal"))).expect("the old log goes");
    // The old index took in its log before that went.
    let old = v[..log].iter().rposition(|d| matches!(d, Did::Flushed(f) if f.ends_with("/kunai.db")));
    assert!(old.is_some(), "the old index lost its log: {v:#?}");
    let dir = |d: &Did| matches!(d, Did::Flushed(f) if f.ends_with("/data"));
    assert!(v[log..new].iter().any(dir), "the old log can come back beside the new index: {v:#?}");
    assert!(v[new..].iter().any(dir), "the new index's name is not on the disk: {v:#?}");
}
