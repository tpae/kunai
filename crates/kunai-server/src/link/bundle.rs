//! A folder of a link as one tar file.

use super::*;

// ---------------------------------------------------------------- bundle

/// A tar of what the link covers, streamed. Every block is checked as it is
/// read. Entries sit under one directory, `prefix`.
pub(super) fn bundle(s: &AppState, slot: crate::car::Slot, prefix: String, mtime: u64, node: tree::Node) -> Response {
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(4);
    let (s2, rt, top) = (s.clone(), Handle::current(), prefix.clone());
    tokio::task::spawn_blocking(move || {
        let why = Cell::new(None);
        let mut fetch = fetcher(&s2, &rt, &why);
        let mut w = TarWriter { tx: &tx, mtime };
        let res = (|| -> CoreResult<()> {
            w.dir(&top)?;
            walk_tar(&mut w, &mut fetch, &node, &top)?;
            w.finish()
        })();
        if res.is_err() {
            let _ = tx.blocking_send(Err(cut_short()));
        }
        drop(slot);
    });
    let mut r = Body::from_stream(receiver_stream(rx)).into_response();
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/x-tar"));
    h.insert(header::CONTENT_DISPOSITION, disposition(&format!("{prefix}.tar")));
    r
}

/// Ends a stream that cannot go on. The server's log may print it, so it
/// does not say what the data was.
pub(super) fn cut_short() -> std::io::Error {
    std::io::Error::other("a stored block could not be read or did not verify")
}

pub(super) fn walk_tar(w: &mut TarWriter, src: &mut dyn FnMut(&Cid) -> CoreResult<Vec<u8>>, node: &tree::Node, at: &str) -> CoreResult<()> {
    for c in tree::list_dir(src, node)? {
        let path = format!("{at}/{}", c.entry.name);
        match c.entry.kind {
            Kind::Dir => {
                w.dir(&path)?;
                let sub = tree::load_node(src, &c.cid, &c.key)?;
                walk_tar(w, src, &sub, &path)?;
            }
            Kind::File | Kind::Chunked => {
                w.header(&path, b'0', if c.entry.exec { 0o755 } else { 0o644 }, c.entry.size, "")?;
                tree::read_file_with(src, &c, &mut |b| w.send(b))?;
                w.pad(c.entry.size)?;
            }
            Kind::Symlink => {
                let target = tree::read_file(src, &c)?;
                w.header(&path, b'2', 0o777, 0, &String::from_utf8_lossy(&target))?;
            }
            Kind::Gitlink | Kind::Part => {}
        }
    }
    Ok(())
}

/// A number in 12 bytes: eleven octal digits, or as GNU tar writes one that
/// needs more (8 GiB and up), in binary after a byte that says so.
pub(super) fn tar_number(n: u64) -> [u8; 12] {
    let mut out = [0; 12];
    if n < 1 << 33 {
        out[..11].copy_from_slice(format!("{n:011o}").as_bytes());
    } else {
        out[0] = 0x80;
        out[4..].copy_from_slice(&n.to_be_bytes());
    }
    out
}

/// A minimal GNU tar writer: ustar headers, with `././@LongLink` entries
/// for names and link targets longer than 100 bytes.
pub(super) struct TarWriter<'a> {
    pub(super) tx: &'a tokio::sync::mpsc::Sender<Result<Bytes, std::io::Error>>,
    pub(super) mtime: u64,
}

impl TarWriter<'_> {
    pub(super) fn send(&mut self, b: &[u8]) -> CoreResult<()> {
        self.tx.blocking_send(Ok(Bytes::copy_from_slice(b))).map_err(|_| Error::Invalid("client gone".into()))
    }
    pub(super) fn pad(&mut self, n: u64) -> CoreResult<()> {
        let rem = (512 - (n % 512) as usize) % 512;
        self.send(&vec![0; rem])
    }
    #[expect(clippy::indexing_slicing, reason = "the places in a header are fixed, and a value is cut to its own")]
    pub(super) fn raw_header(&mut self, name: &[u8], kind: u8, mode: u32, size: u64, link: &[u8]) -> CoreResult<()> {
        let mut h = [0u8; 512];
        let put = |h: &mut [u8; 512], at: usize, len: usize, v: &[u8]| h[at..at + v.len().min(len)].copy_from_slice(&v[..v.len().min(len)]);
        put(&mut h, 0, 100, name);
        put(&mut h, 100, 8, format!("{mode:07o}\0").as_bytes());
        put(&mut h, 108, 8, b"0000000\0");
        put(&mut h, 116, 8, b"0000000\0");
        put(&mut h, 124, 12, &tar_number(size));
        put(&mut h, 136, 12, &tar_number(self.mtime));
        h[156] = kind;
        put(&mut h, 157, 100, link);
        put(&mut h, 257, 8, b"ustar  \0");
        put(&mut h, 148, 8, b"        ");
        let sum: u32 = h.iter().map(|&b| b as u32).sum();
        put(&mut h, 148, 8, format!("{sum:06o}\0 ").as_bytes());
        self.send(&h)
    }
    pub(super) fn long(&mut self, kind: u8, v: &[u8]) -> CoreResult<()> {
        let mut data = v.to_vec();
        data.push(0);
        self.raw_header(b"././@LongLink", kind, 0o644, data.len() as u64, b"")?;
        self.send(&data)?;
        self.pad(data.len() as u64)
    }
    pub(super) fn header(&mut self, path: &str, kind: u8, mode: u32, size: u64, link: &str) -> CoreResult<()> {
        if path.len() > 100 {
            self.long(b'L', path.as_bytes())?;
        }
        if link.len() > 100 {
            self.long(b'K', link.as_bytes())?;
        }
        self.raw_header(path.as_bytes(), kind, mode, size, link.as_bytes())
    }
    pub(super) fn dir(&mut self, path: &str) -> CoreResult<()> {
        self.header(&format!("{path}/"), b'5', 0o755, 0, "")
    }
    pub(super) fn finish(&mut self) -> CoreResult<()> {
        self.send(&[0; 1024])
    }
}
