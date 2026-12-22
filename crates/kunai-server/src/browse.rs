//! Repository versions: a path resolves to a file or a directory.
//!
//! * `<version>` and `<version>/files/<path>`: a page for browsers, the
//!   bytes (a file) or a plain-text index (a directory) otherwise;
//! * `<version>/raw` and `<version>/raw/<path>`: always bytes or index;
//! * `<version>/ls` and `<version>/ls/<path>`: one directory as JSON;
//! * `<version>/bundle`: a tar of the whole version, streamed;
//! * `<version>/car`: its blocks as one CAR stream (see `car.rs`).
//!
//! `<version>` is `/p/<pin>`, `/p/<pin>/v/<n>` or `/v/<cid>`.
//!
//! Only public repositories are read here. The server never opens a
//! private repository, even with a key in the link: its names, git IDs and
//! bytes stay sealed outside the reader's browser or CLI (DECISIONS D89).
//!
//! Every file is served as `text/plain` when [`tree::is_text`] says so and
//! as an `application/octet-stream` attachment otherwise: user bytes are
//! never HTML, SVG, script or style. Path routes are never publicly
//! cacheable: a path is not content-addressed, and a purge cannot name
//! every path of a version.

use crate::db::{PinRow, VersionRow};
use crate::error::{ApiError, ApiResult};
use crate::pages;
use crate::state::AppState;
use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use kunai_core::cids::Cid;
use kunai_core::links::encode_path;
use kunai_core::tree::{self, Access, Child, Kind};
use kunai_core::{Error, Result as CoreResult};
use std::cell::Cell;
use tokio::runtime::Handle;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// A page for `Accept: text/html`, bytes otherwise.
    Negotiated,
    Raw,
    Ls,
    Bundle,
    /// The version's blocks as one stream (see `car`); every kind of pin.
    Car,
}

/// Largest byte range returned at once for a file of more than one block;
/// a longer range is answered with its first part (a shorter 206 is
/// allowed, and clients ask again for the rest).
pub const MAX_RANGE: u64 = 16 << 20;

/// Largest README shown under a listing.
pub const README_MAX: usize = 256 << 10;

/// Why a block could not be read.
#[derive(Clone, Copy)]
enum Why {
    Denied,
    Missing,
}

/// A block fetcher over the block store for a blocking task. Denied blocks
/// are refused, so a takedown of one file holds on every path route.
fn fetcher<'a>(s: &'a AppState, rt: &'a Handle, why: &'a Cell<Option<Why>>) -> impl FnMut(&Cid) -> CoreResult<Vec<u8>> + 'a {
    move |c: &Cid| {
        let cs = c.to_string();
        if !matches!(s.db.denied(&[cs.as_str()]), Ok(false)) {
            why.set(Some(Why::Denied));
            return Err(Error::Invalid("blocked".into()));
        }
        match rt.block_on(s.store.get_block(&cs)) {
            Ok(Some(b)) => Ok(b.to_vec()),
            _ => {
                why.set(Some(Why::Missing));
                Err(Error::Invalid("a block is no longer stored".into()))
            }
        }
    }
}

fn map_err(e: Error, why: Option<Why>) -> ApiError {
    match why {
        Some(Why::Denied) => ApiError::denied().plain(),
        Some(Why::Missing) => ApiError::gone("part of this version is no longer stored").plain(),
        None => match &e {
            Error::Invalid(m) if m.starts_with("no such path") || m.starts_with("bad path") => {
                ApiError::new(StatusCode::NOT_FOUND, "not_found", m.clone()).plain()
            }
            _ => ApiError::internal(format!("stored data failed verification: {e}")),
        },
    }
}

/// Run a read of the tree on a blocking thread with a block fetcher.
async fn blocking<T: Send + 'static>(
    s: &AppState,
    f: impl FnOnce(&mut dyn FnMut(&Cid) -> CoreResult<Vec<u8>>) -> CoreResult<T> + Send + 'static,
) -> ApiResult<T> {
    let s = s.clone();
    let rt = Handle::current();
    tokio::task::spawn_blocking(move || {
        let why = Cell::new(None);
        let mut fetch = fetcher(&s, &rt, &why);
        f(&mut fetch).map_err(|e| map_err(e, why.get()))
    })
    .await
    .map_err(ApiError::internal)?
}

/// What a path names, with what the page or raw answer needs.
enum Found {
    Dir(Vec<Child>),
    /// A file or symlink of one block, read and checked whole.
    Small(Child, Vec<u8>),
    /// A file of more than one block: read on demand.
    Large(Child),
    /// A submodule: nothing to read.
    Gitlink(Child),
}

async fn find(s: &AppState, root: Cid, path: String) -> ApiResult<Found> {
    blocking(s, move |src| {
        let r = tree::resolve(&Access::Public, src, &root, None, &path)?;
        match (r.child, r.dir) {
            (_, Some(dir)) => Ok(Found::Dir(tree::list_dir(&Access::Public, src, &dir)?)),
            (Some(c), None) => match c.entry.kind {
                Kind::File | Kind::Symlink => {
                    let b = tree::read_file(&Access::Public, src, &c)?;
                    Ok(Found::Small(c, b))
                }
                Kind::Chunked => Ok(Found::Large(c)),
                _ => Ok(Found::Gitlink(c)),
            },
            (None, None) => Err(Error::Invalid("no such path".into())),
        }
    })
    .await
}

pub struct Req<'a> {
    pub pin: &'a PinRow,
    pub v: &'a VersionRow,
    /// The version part of the requested URL, for links on the page.
    pub base: String,
    pub path: String,
    pub mode: Mode,
    pub html: bool,
    pub headers: &'a HeaderMap,
    pub query: Option<&'a str>,
}

pub async fn serve(s: &AppState, r: Req<'_>) -> ApiResult<Response> {
    let segs = tree::segments(&r.path).map_err(|e| ApiError::new(StatusCode::NOT_FOUND, "not_found", e.to_string()).plain())?;
    let path = segs.join("/");
    let page = r.mode == Mode::Negotiated && r.html;
    if r.pin.private {
        if !page {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "private_repository",
                "This repository is private. Open it in a browser with its #k= link, or with `kunai get`: the server never reads a private repository.",
            )
            .plain());
        }
        return repo_page(s, &r, &path, pages::RepoView::Locked);
    }
    let root = kunai_core::cids::parse(&r.v.content_cid).map_err(ApiError::from)?;
    if r.mode == Mode::Bundle {
        return Ok(bundle(s, r.pin, r.v, root));
    }
    let found = find(s, root, path.clone()).await?;
    if r.mode == Mode::Ls {
        return Ok(listing_json(s, &r, &path, &found));
    }
    if page {
        let view = match found {
            Found::Dir(children) => {
                let readme = readme(s, &children).await;
                pages::RepoView::Dir(children, readme)
            }
            Found::Small(c, b) => {
                let text = tree::is_text(c.entry.kind, &b).then(|| String::from_utf8(b).unwrap_or_default());
                pages::RepoView::File { child: c, text }
            }
            Found::Large(c) | Found::Gitlink(c) => pages::RepoView::File { child: c, text: None },
        };
        return repo_page(s, &r, &path, view);
    }
    match found {
        Found::Dir(children) => {
            let mut res = index_text(&children).into_response();
            res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
            Ok(res)
        }
        Found::Small(c, b) => Ok(raw_small(&c, b, r.headers)),
        Found::Large(c) => raw_large(s, c, r.headers).await,
        Found::Gitlink(c) => Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("{} is a submodule; its content is not part of this repository", c.entry.name),
        )
        .plain()),
    }
}

/// A directory's README, when it is a file of one block that holds text.
async fn readme(s: &AppState, children: &[Child]) -> Option<(String, String)> {
    let c = children.iter().find(|c| c.entry.kind == Kind::File && kunai_core::lang::is_readme(&c.entry.name))?.clone();
    let name = c.entry.name.clone();
    let bytes = blocking(s, move |src| tree::read_file(&Access::Public, src, &c)).await.ok()?;
    (bytes.len() <= README_MAX && tree::is_text(Kind::File, &bytes)).then(|| (name, String::from_utf8(bytes).unwrap_or_default()))
}

fn repo_page(s: &AppState, r: &Req, path: &str, view: pages::RepoView) -> ApiResult<Response> {
    let before = match crate::api::query_param(r.query, "before") {
        Some(b) => Some(crate::api::canonical_number(b).map_err(ApiError::plain)?),
        None if r.v.n + pages::HISTORY_PAGE <= r.pin.latest_n => Some(r.v.n + pages::HISTORY_PAGE / 2),
        None => None,
    };
    let versions = s.db.versions_page(&r.pin.id, before, pages::HISTORY_PAGE)?;
    Ok(pages::repo_page(s, pages::RepoCtx {
        pin: r.pin,
        version: r.v,
        versions: &versions,
        paged_from: before,
        base: &r.base,
        path,
        view,
    }))
}

// ---------------------------------------------------------------- listings

fn kind_name(c: &Child) -> &'static str {
    match c.entry.kind {
        Kind::File | Kind::Chunked if c.entry.exec => "exec",
        Kind::File | Kind::Chunked => "file",
        Kind::Dir => "dir",
        Kind::Symlink => "symlink",
        Kind::Gitlink => "gitlink",
        Kind::Part => "part",
    }
}

/// A name for a line of the plain-text index: quoted, with C escapes, when
/// it holds a control character, a quote or a backslash (as git does).
pub fn quote_name(n: &str) -> String {
    if !n.chars().any(|c| c.is_control() || c == '"' || c == '\\') {
        return n.to_string();
    }
    let mut s = String::from("\"");
    for c in n.chars() {
        match c {
            '"' => s.push_str("\\\""),
            '\\' => s.push_str("\\\\"),
            '\n' => s.push_str("\\n"),
            '\t' => s.push_str("\\t"),
            c if c.is_control() => s.push_str(&format!("\\x{:02x}", c as u32)),
            c => s.push(c),
        }
    }
    s.push('"');
    s
}

/// The plain-text index of a directory: one line per entry,
/// `<kind>\t<size>\t<name>`, with `/` after a directory's name.
fn index_text(children: &[Child]) -> String {
    let mut out = String::new();
    for c in children {
        let slash = if c.entry.kind == Kind::Dir { "/" } else { "" };
        out.push_str(&format!("{}\t{}\t{}{slash}\n", kind_name(c), c.entry.size, quote_name(&c.entry.name)));
    }
    out
}

fn entry_json(c: &Child) -> serde_json::Value {
    serde_json::json!({
        "name": c.entry.name,
        "kind": kind_name(c),
        "size": c.entry.size,
        "cid": c.cid.to_string(),
        "git": kunai_core::git::hex(&c.entry.git),
    })
}

fn listing_json(s: &AppState, r: &Req, path: &str, found: &Found) -> Response {
    let mut v = serde_json::json!({
        "pin": r.pin.id,
        "version": r.v.cid,
        "n": r.v.n,
        "root": r.v.content_cid,
        "path": path,
    });
    match found {
        Found::Dir(children) => {
            v["kind"] = "dir".into();
            v["entries"] = children.iter().map(entry_json).collect();
        }
        Found::Small(c, _) | Found::Large(c) | Found::Gitlink(c) => {
            v["kind"] = kind_name(c).into();
            v["entry"] = entry_json(c);
            v["raw"] = s.url(&format!("{}/raw/{}", r.base, encode_path(path))).into();
        }
    }
    axum::Json(v).into_response()
}

// ---------------------------------------------------------------- raw files

/// `attachment` with an ASCII fallback name and the exact UTF-8 name.
fn disposition(name: &str) -> HeaderValue {
    let ascii: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || "-._".contains(c) { c } else { '_' }).collect();
    let v = format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{}", kunai_core::links::encode_name(name));
    HeaderValue::from_str(&v).unwrap_or(HeaderValue::from_static("attachment"))
}

fn content_headers(h: &mut HeaderMap, c: &Child, text: bool) {
    if text {
        h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
    } else {
        h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
        h.insert(header::CONTENT_DISPOSITION, disposition(&c.entry.name));
    }
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
}

/// A single `bytes=` range of a file of `size` bytes: `Ok(None)` for no
/// usable Range header (several ranges, another unit: the whole file is
/// sent), `Err` for an unsatisfiable one.
pub fn parse_range(h: &HeaderMap, size: u64) -> Result<Option<(u64, u64)>, ()> {
    let Some(v) = h.get(header::RANGE).and_then(|v| v.to_str().ok()) else { return Ok(None) };
    let Some(spec) = v.trim().strip_prefix("bytes=") else { return Ok(None) };
    if spec.contains(',') {
        return Ok(None);
    }
    let Some((a, b)) = spec.split_once('-') else { return Ok(None) };
    let (a, b) = (a.trim(), b.trim());
    let (start, end) = if a.is_empty() {
        let n: u64 = b.parse().map_err(|_| ())?;
        if n == 0 {
            return Err(());
        }
        (size.saturating_sub(n), size)
    } else {
        let start: u64 = a.parse().map_err(|_| ())?;
        let end = if b.is_empty() { size } else { b.parse::<u64>().map_err(|_| ())?.saturating_add(1).min(size) };
        (start, end)
    };
    if start >= size || start >= end {
        return Err(());
    }
    Ok(Some((start, end)))
}

fn unsatisfiable(size: u64) -> Response {
    let mut r = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
    r.headers_mut().insert(header::CONTENT_RANGE, HeaderValue::from_str(&format!("bytes */{size}")).unwrap());
    r
}

fn partial(mut r: Response, start: u64, end: u64, size: u64) -> Response {
    *r.status_mut() = StatusCode::PARTIAL_CONTENT;
    r.headers_mut().insert(header::CONTENT_RANGE, HeaderValue::from_str(&format!("bytes {start}-{}/{size}", end - 1)).unwrap());
    r
}

fn raw_small(c: &Child, bytes: Vec<u8>, headers: &HeaderMap) -> Response {
    let size = bytes.len() as u64;
    let text = tree::is_text(c.entry.kind, &bytes);
    let range = parse_range(headers, size);
    let mut r = match range {
        Err(()) => return unsatisfiable(size),
        Ok(None) => Bytes::from(bytes).into_response(),
        Ok(Some((a, b))) => partial(Bytes::copy_from_slice(&bytes[a as usize..b as usize]).into_response(), a, b, size),
    };
    content_headers(r.headers_mut(), c, text);
    r
}

async fn raw_large(s: &AppState, c: Child, headers: &HeaderMap) -> ApiResult<Response> {
    let size = c.entry.size;
    let mut r = match parse_range(headers, size) {
        Err(()) => return Ok(unsatisfiable(size)),
        Ok(Some((a, b))) => {
            let b = b.min(a + MAX_RANGE);
            let cc = c.clone();
            let bytes = blocking(s, move |src| tree::read_range(&Access::Public, src, &cc, a, b)).await?;
            partial(Bytes::from(bytes).into_response(), a, b, size)
        }
        Ok(None) => {
            // Streamed one block at a time; every block is hash-checked and
            // the whole file against its git blob ID. A mismatch ends the
            // stream with an error, so a client never gets a clean end.
            let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(4);
            let (s2, cc, rt) = (s.clone(), c.clone(), Handle::current());
            tokio::task::spawn_blocking(move || {
                let why = Cell::new(None);
                let mut fetch = fetcher(&s2, &rt, &why);
                let res = tree::read_file_with(&Access::Public, &mut fetch, &cc, &mut |b| {
                    tx.blocking_send(Ok(Bytes::copy_from_slice(b))).map_err(|_| Error::Invalid("client gone".into()))
                });
                if let Err(e) = res {
                    let _ = tx.blocking_send(Err(std::io::Error::other(e.to_string())));
                }
            });
            let mut r = Body::from_stream(receiver_stream(rx)).into_response();
            r.headers_mut().insert(header::CONTENT_LENGTH, HeaderValue::from(size));
            r
        }
    };
    content_headers(r.headers_mut(), &c, false);
    Ok(r)
}

fn receiver_stream<T: Send + 'static>(rx: tokio::sync::mpsc::Receiver<T>) -> impl futures::Stream<Item = T> + Send {
    futures::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|x| (x, rx)) })
}

// ---------------------------------------------------------------- bundle

/// A tar of a whole version, streamed. Every block is checked as it is
/// read. Entries sit under one directory named after the pin and version.
fn bundle(s: &AppState, pin: &PinRow, v: &VersionRow, root: Cid) -> Response {
    let prefix = format!("{}-v{}", &pin.id[pin.id.len() - 8..], v.n);
    let mtime = v.created;
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(4);
    let (s2, rt) = (s.clone(), Handle::current());
    tokio::task::spawn_blocking(move || {
        let why = Cell::new(None);
        let mut fetch = fetcher(&s2, &rt, &why);
        let mut w = TarWriter { tx: &tx, mtime };
        let res = (|| -> CoreResult<()> {
            w.dir(&prefix)?;
            let node = tree::load_node(&Access::Public, &mut fetch, &root, None)?;
            walk_tar(&mut w, &mut fetch, &node, &prefix)?;
            w.finish()
        })();
        if let Err(e) = res {
            let _ = tx.blocking_send(Err(std::io::Error::other(e.to_string())));
        }
    });
    let mut r = Body::from_stream(receiver_stream(rx)).into_response();
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/x-tar"));
    h.insert(header::CONTENT_DISPOSITION, disposition(&format!("{}-v{}.tar", &pin.id[pin.id.len() - 8..], v.n)));
    r
}

fn walk_tar(w: &mut TarWriter, src: &mut dyn FnMut(&Cid) -> CoreResult<Vec<u8>>, node: &tree::Node, at: &str) -> CoreResult<()> {
    for c in tree::list_dir(&Access::Public, src, node)? {
        let path = format!("{at}/{}", c.entry.name);
        match c.entry.kind {
            Kind::Dir => {
                w.dir(&path)?;
                let sub = tree::load_node(&Access::Public, src, &c.cid, None)?;
                walk_tar(w, src, &sub, &path)?;
            }
            Kind::File | Kind::Chunked => {
                w.header(&path, b'0', if c.entry.exec { 0o755 } else { 0o644 }, c.entry.size, "")?;
                tree::read_file_with(&Access::Public, src, &c, &mut |b| w.send(b))?;
                w.pad(c.entry.size)?;
            }
            Kind::Symlink => {
                let target = tree::read_file(&Access::Public, src, &c)?;
                w.header(&path, b'2', 0o777, 0, &String::from_utf8_lossy(&target))?;
            }
            Kind::Gitlink | Kind::Part => {}
        }
    }
    Ok(())
}

/// A minimal GNU tar writer: ustar headers, with `././@LongLink` entries
/// for names and link targets longer than 100 bytes.
struct TarWriter<'a> {
    tx: &'a tokio::sync::mpsc::Sender<Result<Bytes, std::io::Error>>,
    mtime: u64,
}

impl TarWriter<'_> {
    fn send(&mut self, b: &[u8]) -> CoreResult<()> {
        self.tx.blocking_send(Ok(Bytes::copy_from_slice(b))).map_err(|_| Error::Invalid("client gone".into()))
    }
    fn pad(&mut self, n: u64) -> CoreResult<()> {
        let rem = (512 - (n % 512) as usize) % 512;
        self.send(&vec![0; rem])
    }
    fn raw_header(&mut self, name: &[u8], kind: u8, mode: u32, size: u64, link: &[u8]) -> CoreResult<()> {
        let mut h = [0u8; 512];
        let put = |h: &mut [u8; 512], at: usize, len: usize, v: &[u8]| h[at..at + v.len().min(len)].copy_from_slice(&v[..v.len().min(len)]);
        put(&mut h, 0, 100, name);
        put(&mut h, 100, 8, format!("{mode:07o}\0").as_bytes());
        put(&mut h, 108, 8, b"0000000\0");
        put(&mut h, 116, 8, b"0000000\0");
        put(&mut h, 124, 12, format!("{size:011o}\0").as_bytes());
        put(&mut h, 136, 12, format!("{:011o}\0", self.mtime).as_bytes());
        h[156] = kind;
        put(&mut h, 157, 100, link);
        put(&mut h, 257, 8, b"ustar  \0");
        put(&mut h, 148, 8, b"        ");
        let sum: u32 = h.iter().map(|&b| b as u32).sum();
        put(&mut h, 148, 8, format!("{sum:06o}\0 ").as_bytes());
        self.send(&h)
    }
    fn long(&mut self, kind: u8, v: &[u8]) -> CoreResult<()> {
        let mut data = v.to_vec();
        data.push(0);
        self.raw_header(b"././@LongLink", kind, 0o644, data.len() as u64, b"")?;
        self.send(&data)?;
        self.pad(data.len() as u64)
    }
    fn header(&mut self, path: &str, kind: u8, mode: u32, size: u64, link: &str) -> CoreResult<()> {
        if path.len() > 100 {
            self.long(b'L', path.as_bytes())?;
        }
        if link.len() > 100 {
            self.long(b'K', link.as_bytes())?;
        }
        self.raw_header(path.as_bytes(), kind, mode, size, link.as_bytes())
    }
    fn dir(&mut self, path: &str) -> CoreResult<()> {
        self.header(&format!("{path}/"), b'5', 0o755, 0, "")
    }
    fn finish(&mut self) -> CoreResult<()> {
        self.send(&[0; 1024])
    }
}
