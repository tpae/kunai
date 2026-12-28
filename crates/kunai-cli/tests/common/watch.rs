//! An instance that writes down all it is sent and all it logs, and a check that
//! nothing of that, nor of what it stores, ties one pin to another.

#![allow(dead_code, reason = "every test file has this module, and each uses a part of it")]

use crate::common::{Srv, start_with};
use kunai_core::cids;
use kunai_core::pinid::PinId;
use std::io::{Read, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

pub type Bytes = Arc<Mutex<Vec<u8>>>;

/// All that the server in this process logs, down to its debug lines.
pub fn logged() -> Bytes {
    static LOG: OnceLock<Bytes> = OnceLock::new();
    struct W(Bytes);
    impl std::io::Write for W {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    LOG.get_or_init(|| {
        let all = Bytes::default();
        let to = all.clone();
        tracing_subscriber::fmt().with_ansi(false).with_writer(move || W(to.clone())).with_max_level(tracing::Level::DEBUG).init();
        all
    })
    .clone()
}

pub struct Set {
    pub srv: Srv,
    pub data: String,
    /// What each connection sent, in the order of the connections.
    pub heard: Arc<Mutex<Vec<Bytes>>>,
}

/// An instance behind an address that writes down all that is sent to it.
pub fn set() -> Set {
    logged();
    let front = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", front.local_addr().unwrap());
    let (mut data, public) = (String::new(), base.clone());
    let mut srv = start_with(|c| {
        data = c.data.clone();
        c.public_url = public;
    });
    let to = srv.base.trim_start_matches("http://").to_string();
    srv.base = base;
    let heard: Arc<Mutex<Vec<Bytes>>> = Default::default();
    let all = heard.clone();
    std::thread::spawn(move || {
        for c in front.incoming().flatten() {
            let s = TcpStream::connect(&to).unwrap();
            let one = Bytes::default();
            all.lock().unwrap().push(one.clone());
            let (mut cr, mut sw, mut sr, mut cw) = (c.try_clone().unwrap(), s.try_clone().unwrap(), s, c);
            std::thread::spawn(move || {
                let mut buf = [0u8; 65536];
                while let Ok(n @ 1..) = cr.read(&mut buf) {
                    one.lock().unwrap().extend(&buf[..n]);
                    if sw.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
                let _ = sw.shutdown(std::net::Shutdown::Write);
            });
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut sr, &mut cw);
                let _ = cw.shutdown(std::net::Shutdown::Write);
            });
        }
    });
    Set { srv, data, heard }
}

pub fn has(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// Every way in which a pin and its versions could be written.
pub fn marks(pin: &str, versions: &[&str]) -> Vec<Vec<u8>> {
    let mut out = vec![];
    let mut add = |raw: &[u8]| {
        let hex: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        out.extend([raw.to_vec(), hex.into_bytes(), kunai_core::util::b64url(raw).into_bytes()]);
    };
    add(PinId::parse(pin).unwrap().public());
    versions.iter().for_each(|v| add(cids::parse(v).unwrap().hash().digest()));
    out.push(pin.as_bytes().to_vec());
    out.extend(versions.iter().map(|v| v.as_bytes().to_vec()));
    out
}

pub fn any(hay: &[u8], of: &[Vec<u8>]) -> bool {
    of.iter().any(|m| has(hay, m))
}

/// The requests of one connection. A body has a length or comes in chunks, and
/// no body here holds the first line of a request.
pub fn requests(all: &[u8]) -> Vec<&[u8]> {
    let starts: Vec<usize> = (0..all.len())
        .filter(|&i| {
            (i == 0 || all[..i].ends_with(b"\n") || all[i - 1] != b' ')
                && [&b"GET /"[..], b"POST /", b"HEAD /", b"PUT /", b"DELETE /"].iter().any(|m| all[i..].starts_with(m))
        })
        .collect();
    starts.iter().zip(starts.iter().skip(1).chain([&all.len()])).map(|(a, b)| &all[*a..*b]).collect()
}

/// No request, no log line, no row and no block has marks of both.
#[track_caller]
pub fn unrelated(set: &Set, a: (&str, &[&str]), b: (&str, &[&str])) {
    let seen = apart(set, a, b);
    assert!(seen.0 > 5 && seen.1 > 5, "the marks are found at all: {seen:?}");
}

/// As [`unrelated`]. In how many places there are marks of each.
#[track_caller]
pub fn apart(set: &Set, a: (&str, &[&str]), b: (&str, &[&str])) -> (usize, usize) {
    let (x, y) = (marks(a.0, a.1), marks(b.0, b.1));
    let mut seen = (0, 0);
    let mut check = |what: &str, bytes: &[u8]| {
        let (p, q) = (any(bytes, &x), any(bytes, &y));
        seen = (seen.0 + p as usize, seen.1 + q as usize);
        assert!(!(p && q), "{what} has both: {}", String::from_utf8_lossy(bytes).chars().take(600).collect::<String>());
    };
    for c in set.heard.lock().unwrap().iter() {
        for r in requests(&c.lock().unwrap()) {
            check("a request", r);
        }
    }
    for l in logged().lock().unwrap().split(|b| *b == b'\n') {
        check("a log line", l);
    }
    let db = rusqlite::Connection::open(format!("{}/kunai.db", set.data)).unwrap();
    let tables: Vec<String> =
        db.prepare("SELECT name FROM sqlite_master WHERE type = 'table'").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
    for t in tables {
        let mut q = db.prepare(&format!("SELECT * FROM \"{t}\"")).unwrap();
        let n = q.column_count();
        let mut rows = q.query([]).unwrap();
        while let Some(r) = rows.next().unwrap() {
            let row: Vec<u8> = (0..n)
                .flat_map(|i| match r.get_ref(i).unwrap() {
                    rusqlite::types::ValueRef::Text(b) | rusqlite::types::ValueRef::Blob(b) => [b, b"|"].concat(),
                    v => format!("{v:?}|").into_bytes(),
                })
                .collect();
            check(&format!("a row of {t}"), &row);
        }
    }
    drop(db);
    for f in files(Path::new(&set.data)) {
        if !f.file_name().unwrap().to_string_lossy().starts_with("kunai.db") {
            check(&format!("{}", f.display()), &std::fs::read(&f).unwrap());
        }
    }
    seen
}

pub fn files(d: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(d).unwrap().flatten().flat_map(|e| if e.path().is_dir() { files(&e.path()) } else { vec![e.path()] }).collect()
}
