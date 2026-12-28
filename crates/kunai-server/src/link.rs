//! Reading through a share link: `/s/<token>` and what is below it.
//!
//! * `<link>` and `<link>/files/<path>`: a page for browsers, the bytes (a
//!   file) or a plain-text index (a folder) otherwise;
//! * `<link>/raw` and `<link>/raw/<path>`: always bytes or index;
//! * `<link>/ls` and `<link>/ls/<path>`: one directory as JSON;
//! * `<link>/bundle`: a tar of all the link covers, streamed;
//! * `<link>/about`: what the link is and how to read it, as JSON;
//! * `<link>/after/<n>`: the next version after number `n`, as soon as there
//!   is one;
//! * `<link>/proof`: the timestamp of the version it shows, as a file.
//!
//! Each has a tag, by which a client asks whether it changed, and can wait
//! until it does (`waits`). Neither that nor a HEAD request opens anything.
//!
//! `<link>` is `/s/<token>` or `/s/<token>/v/<n>`, and paths are relative to
//! what the link covers.
//!
//! The token arrives in the request and opens the grant's key in memory for
//! this request. Neither it nor a key is stored, logged or put in an error;
//! errors about stored data do not repeat what the data says, because it is
//! decrypted. No answer may be cached.
//!
//! Every file is served as `text/plain` when [`tree::is_text`] says so and
//! as an `application/octet-stream` attachment otherwise: user bytes are
//! never HTML, SVG, script or style.

use crate::db::VersionRow;
use crate::error::{ApiError, ApiResult};
use crate::headers::plain;
use crate::stamps::{self, Shown};
use crate::state::AppState;
use crate::stats::Held;
use crate::waits::{self, Who};
use crate::{api, grants, pages};
use axum::Extension;
use axum::body::Body;
use axum::extract::rejection::PathRejection;
use axum::extract::{ConnectInfo, Path, RawQuery, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use kunai_core::access::Access;
use kunai_core::cids::{self, Cid};
use kunai_core::grant::{Grant, Token};
use kunai_core::links::encode_path;
use kunai_core::names::Handle as NameHandle;
use kunai_core::pinid::PinId;
use kunai_core::records::{Meta, Signed, V4};
use kunai_core::tree::{self, Child, Kind};
use kunai_core::util::b64url;
use kunai_core::{Error, Result as CoreResult, verify};
use std::cell::Cell;
use std::net::SocketAddr;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use tokio::runtime::Handle;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    /// A page for `Accept: text/html`, bytes otherwise.
    Negotiated,
    Raw,
    Ls,
    Bundle,
    About,
    /// The timestamp.
    Proof,
    /// The next version after this number.
    After(u64),
}

/// Largest byte range returned at once for a file of more than one block;
/// a longer range is answered with its first part (a shorter 206 is
/// allowed, and clients ask again for the rest).
pub const MAX_RANGE: u64 = 16 << 20;

/// Where the full name of a tag begins.
const TAGS: &str = "refs/tags/";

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

/// What a failed read is answered with. An error's own text may quote
/// decrypted names, so it goes nowhere but the one case that repeats the
/// path which was asked for.
fn map_err(e: Error, why: Option<Why>) -> ApiError {
    match (why, &e) {
        (Some(Why::Denied), _) => ApiError::denied(),
        (Some(Why::Missing), _) => ApiError::gone("part of this version is no longer stored"),
        (None, Error::Invalid(m)) if m.starts_with("no such path") || m.starts_with("bad path") => ApiError::new(StatusCode::NOT_FOUND, "not_found", m.clone()),
        // The key in the grant is not the key of this version.
        (None, Error::Decrypt(_)) => grants::dead(),
        _ => ApiError::internal("stored data failed verification while answering a share link"),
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
    .map_err(|_| ApiError::internal("a task answering a share link failed"))?
}

/// The version a request shows.
struct At {
    v: VersionRow,
    /// The newest version that remains on the branch it is of.
    latest: u64,
    /// What this instance says of its timestamp.
    proof: Shown,
}

impl At {
    fn new(s: &AppState, v: VersionRow, latest: u64) -> ApiResult<Self> {
        let proof = stamps::shown(&s.db.read(), &v.cid)?;
        Ok(At { v, latest, proof })
    }
}

/// What a link shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Follow {
    Version(Cid),
    /// A branch or tag, by its handle.
    Name(NameHandle),
    /// The default branch.
    Latest,
}

impl Follow {
    pub fn of(access: &Access) -> Self {
        match access {
            Access::Shared(sh) => match (&sh.version, &sh.follow) {
                (Some(v), _) => Follow::Version(*v),
                (None, Some((h, _))) => Follow::Name(*h),
                (None, None) => Follow::Latest,
            },
            Access::Owner { .. } => Follow::Latest,
        }
    }
    /// What the open part of a grant says. `None` for one of schema 3, which
    /// says a version only: the name it follows is sealed with the link's key.
    pub fn said(g: &Grant) -> Option<Self> {
        match (g.version, g.followed()) {
            (Some(v), _) => Some(Follow::Version(v)),
            (None, Some(h)) => Some(Follow::Name(h)),
            (None, None) => (g.schema >= V4).then_some(Follow::Latest),
        }
    }
    fn handle(&self) -> Option<NameHandle> {
        match self {
            Follow::Name(h) => Some(*h),
            _ => None,
        }
    }
}

/// The number of the version at the tip of what a link follows. `None` when
/// the pin is gone, or no branch or tag has that name any more.
pub fn followed(s: &AppState, pin: &str, follow: &Follow) -> anyhow::Result<Option<u64>> {
    let Some(row) = s.db.pin(pin)?.filter(|p| !p.removed) else { return Ok(None) };
    match follow {
        Follow::Name(handle) => s.db.name(pin, handle),
        Follow::Latest => Ok(row.named.then_some(row.latest_n)),
        Follow::Version(_) => Ok(Some(row.latest_n)),
    }
}

/// The link works, and has no such version: none, one that was removed, or
/// one that is not of what the link follows.
fn no_version() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "version_not_found", "this link has no version with that number")
}

/// The version `n` if what the link follows has it in its history, the one
/// the link names, or the newest that remains.
fn version(s: &AppState, pin: &str, follow: &Follow, n: Option<u64>) -> ApiResult<At> {
    let Some(tip) = followed(s, pin, follow)? else { return Err(grants::dead()) };
    let newest = match follow {
        Follow::Version(c) => s.db.version_by_cid(&c.to_string())?.filter(|v| v.pin == pin),
        _ => s.db.remaining(pin, tip)?,
    };
    let Some(newest) = newest else {
        let last = s.db.version_by_n(pin, tip)?;
        return Err(if last.is_some_and(|v| v.by_instance) { ApiError::removed("version", true) } else { grants::dead() });
    };
    // Of one version: the newest on the default branch, when that has it.
    let latest = match follow {
        Follow::Version(_) if s.db.reaches(pin, tip, newest.n)? => s.db.remaining(pin, tip)?.map_or(newest.n, |v| v.n),
        _ => newest.n,
    };
    let v = match (follow, n) {
        (_, None) => Some(newest),
        (Follow::Version(_), Some(n)) => Some(newest).filter(|v| n == v.n),
        (_, Some(n)) if !s.db.reaches(pin, tip, n)? => None,
        (_, Some(n)) => s.db.version_by_n(pin, n)?,
    };
    if v.as_ref().is_some_and(|v| v.by_instance) {
        return Err(ApiError::removed("version", true));
    }
    let v = v.filter(|v| !v.removed).ok_or_else(|| if n.is_some() { no_version() } else { grants::dead() })?;
    if s.db.denied(&[pin, &v.cid, &v.content_cid])? {
        return Err(ApiError::denied());
    }
    At::new(s, v, latest)
}

/// The first version after number `n` in the history of what the link
/// follows, of those that can still be read.
fn after(s: &AppState, pin: &str, follow: &Follow, n: u64) -> ApiResult<Option<At>> {
    let Some(tip) = followed(s, pin, follow)? else { return Err(grants::dead()) };
    let mut n = n;
    while let Some(v) = s.db.next_version(pin, tip, n)? {
        if !s.db.denied(&[pin, &v.cid, &v.content_cid])? {
            let latest = s.db.remaining(pin, tip)?.map_or(v.n, |l| l.n);
            return At::new(s, v, latest).map(Some);
        }
        n = v.n;
    }
    Ok(None)
}

/// What a path names, with what the page or raw answer needs.
enum Found {
    Dir(tree::Node, Vec<Child>),
    /// A file or symlink of one block, read and checked whole.
    Small(Child, Vec<u8>),
    /// A file of more than one block: read on demand.
    Large(Child),
    /// A submodule: nothing to read.
    Gitlink(Child),
}

struct Opened {
    /// Title and kind; `None` for a link to one path.
    meta: Option<Meta>,
    /// What the link covers.
    top: Child,
    found: Found,
    /// Whether the link allows a fork, and what the pin is one of. Only ever in
    /// an answer to who has the link.
    fork: bool,
    forked: Option<(String, String)>,
}

/// Open what the link covers, down to `path`. `None` when this version does
/// not have it.
async fn open(s: &AppState, access: Access, v: &VersionRow, path: String) -> ApiResult<Option<Opened>> {
    let (pin, cid) = (PinId::parse(&v.pin)?, cids::parse(&v.cid)?);
    blocking(s, move |src| {
        let bytes = src(&cid)?;
        let record = verify::verify_version(&pin, &cid, &bytes)?;
        let Some(f) = access.find(src, &record, &path)? else { return Ok(None) };
        let meta = access.meta(&record)?;
        let found = match (f.dir, f.child.entry.kind) {
            (Some(dir), _) => {
                let list = tree::list_dir(src, &dir)?;
                Found::Dir(dir, list)
            }
            (None, Kind::File | Kind::Symlink) => {
                let b = if record.is_tree() { tree::read_file(src, &f.child)? } else { tree::open_text(&f.child.key, &src(&f.child.cid)?)? };
                Found::Small(f.child, b)
            }
            (None, Kind::Chunked) => Found::Large(f.child),
            _ => Found::Gitlink(f.child),
        };
        let fork = matches!(&access, Access::Shared(s) if s.fork);
        let forked = access.forked(&record)?.map(|o| Ok::<_, kunai_core::Error>((o.pin_id()?.to_string(), o.version.to_string()))).transpose()?;
        Ok(Some(Opened { meta, top: f.top, found, fork, forked }))
    })
    .await
}

struct Req<'a> {
    token: &'a str,
    n: Option<u64>,
    mode: Mode,
    path: String,
}

/// The number after `/after/`: 0 comes before the first version.
fn number(t: &str) -> Option<u64> {
    if t == "0" { Some(0) } else { api::canonical_number(t).ok() }
}

/// Take apart what comes after `/s/`. `None` for anything that is no link.
fn parse(rest: &str) -> Option<Req<'_>> {
    let (token, mut rest) = rest.split_once('/').unwrap_or((rest, ""));
    let mut n = None;
    if let Some(r) = rest.strip_prefix("v/") {
        let (num, r) = r.split_once('/').unwrap_or((r, ""));
        n = Some(api::canonical_number(num).ok()?);
        rest = r;
    }
    let (verb, path) = rest.split_once('/').unwrap_or((rest, ""));
    let mode = match verb {
        "" if path.is_empty() => Mode::Negotiated,
        "files" if !path.is_empty() => Mode::Negotiated,
        "raw" => Mode::Raw,
        "ls" => Mode::Ls,
        "bundle" if path.is_empty() => Mode::Bundle,
        "about" if path.is_empty() => Mode::About,
        "proof" if path.is_empty() => Mode::Proof,
        "after" if n.is_none() => return Some(Req { token, n, mode: Mode::After(number(path)?), path: String::new() }),
        _ => return None,
    };
    Some(Req { token, n, mode, path: path.to_string() })
}

/// Whether the end of a link is missing: what stands where its token should
/// is the beginning of one. Told from the address alone, so it says nothing
/// about any link there is or was.
fn no_end(rest: &str) -> bool {
    let token = rest.split('/').next().unwrap_or_default();
    token.len() < 43 && token.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// What a request says beside its address. The rest of its headers is let
/// go, so that one that waits keeps little.
struct Asked {
    head: bool,
    /// For a browser: a page.
    page: bool,
    /// `If-None-Match`.
    tags: Option<String>,
    /// `Prefer: wait`, as the instance allows it.
    wait: Option<Duration>,
    /// `Range` and `If-Range`, or none.
    range: HeaderMap,
    before: Option<String>,
    held: Held,
}

pub async fn serve(
    State(s): State<AppState>,
    method: Method,
    rest: Result<Path<String>, PathRejection>,
    RawQuery(q): RawQuery,
    addr: Option<Extension<ConnectInfo<SocketAddr>>>,
    held: Option<Extension<Held>>,
    headers: HeaderMap,
) -> Response {
    let ip = api::client_ip(&s, &headers, addr.map(|a| (a.0).0));
    let rest = rest.map(|p| p.0).unwrap_or_default();
    let req = parse(&rest);
    let short = no_end(&rest);
    // `/raw`, `/ls` and the like are for programs, whatever they accept.
    let page = crate::serve::wants_html(&headers) && req.as_ref().is_none_or(|r| r.mode == Mode::Negotiated);
    let tags: Vec<&str> = headers.get_all(header::IF_NONE_MATCH).iter().filter_map(|v| v.to_str().ok()).collect();
    let asked = Asked {
        head: method == Method::HEAD,
        page,
        tags: (!tags.is_empty()).then(|| tags.join(",")),
        wait: waits::preferred(&s, &headers),
        range: [header::RANGE, header::IF_RANGE].into_iter().filter_map(|k| Some((k.clone(), headers.get(k)?.clone()))).collect(),
        before: api::query_param(q.as_deref(), "before").map(Into::into),
        held: held.map(|h| h.0).unwrap_or_default(),
    };
    drop((headers, q));
    // Told from the address alone, so the same whether the link works.
    let no_form = req.is_none() && Token::parse(rest.split('/').next().unwrap_or_default()).is_ok();
    let done = match answer(&s, &ip, req, asked).await {
        Err(e) if no_form && e.code == "link" => {
            Err(ApiError::new(StatusCode::NOT_FOUND, "not_found", "a link has no address of this form; the link with /about after it lists those it has"))
        }
        r => r,
    };
    let mut r = match done {
        Ok(r) => r,
        Err(e) if page && e.status != StatusCode::TOO_MANY_REQUESTS => {
            let said = e.said();
            let mut r = if e.code == "link" && short {
                pages::cut_link(&s)
            } else if e.code == "link" {
                pages::dead_link(&s)
            } else if matches!(e.code, "removed_by_instance" | "denied") {
                pages::removed(&s, "pin")
            } else {
                pages::error_page(&s, e.status)
            };
            r.extensions_mut().insert(said);
            r
        }
        Err(e) => e.into_response(),
    };
    r.headers_mut().insert(header::VARY, HeaderValue::from_static("Accept"));
    r
}

/// The form of an answer, as its tag has it.
fn form(r: &Req<'_>, page: bool) -> &'static str {
    match r.mode {
        Mode::Negotiated if page => "page",
        Mode::Negotiated | Mode::Raw if !r.path.is_empty() => "raw",
        Mode::Negotiated | Mode::Raw | Mode::After(_) => "text",
        Mode::Ls => "ls",
        Mode::Bundle => "tar",
        Mode::About => "about",
        Mode::Proof => "proof",
    }
}

/// The tag of an answer: the version, the form, and the handle of the branch
/// the link follows if that is not the default one. From the last a server
/// knows what an older link follows without opening it. A page also shows which version is the newest, and changes with the app.
fn etag(at: &At, form: &str, follow: &Follow) -> String {
    let handle = follow.handle().map_or(String::new(), |h| format!(".{}", b64url(&h)));
    match form {
        "page" => format!("W/\"{}.page-{}-{}{}{handle}\"", at.v.cid, crate::assets::build_id(), at.latest, at.proof.tag()),
        "about" => format!("\"{}.about{}{handle}\"", at.v.cid, at.proof.tag()),
        f => format!("\"{}.{f}{handle}\"", at.v.cid),
    }
}

/// The tags in an `If-None-Match`, without quotes and marks of weakness.
fn each(tags: &str) -> impl Iterator<Item = &str> {
    tags.split(',').map(|t| t.trim().trim_start_matches("W/").trim_matches('"'))
}

fn matches(tags: &str, tag: &str, at: &At) -> bool {
    let tag = tag.trim_start_matches("W/").trim_matches('"');
    each(tags).any(|t| t == "*" || t == tag || t == at.v.cid)
}

/// What a tag that this server gave says about the link: used for this
/// request alone, as anybody can write a tag.
fn claimed(tags: &str, form: &str) -> Option<Follow> {
    each(tags).find_map(|t| {
        let mut parts = t.splitn(3, '.');
        let (cid, f, handle) = (parts.next()?, parts.next()?, parts.next());
        cids::parse(cid).ok()?;
        if f.split('-').next() != Some(form) {
            return None;
        }
        match handle {
            None => Some(Follow::Latest),
            Some(h) => Some(Follow::Name(kunai_core::util::from_b64url(h).ok()?.try_into().ok()?)),
        }
    })
}

/// Unwrap the key of a link, for this request.
fn unwrap(s: &AppState, g: &Grant, token: &Token) -> ApiResult<Access> {
    s.link_keys.fetch_add(1, Relaxed);
    g.open(&token.wrap()).map_err(|_| grants::dead())
}

fn numbered(at: &At) -> String {
    if at.v.n == at.latest { format!("{}; latest", at.v.n) } else { format!("{}; latest={}", at.v.n, at.latest) }
}

/// The headers of every answer that shows a version, or says there is none newer.
fn shown_headers(h: &mut HeaderMap, pin: &str, at: &At, tag: &str, never: bool) {
    h.insert(header::ETAG, plain(tag));
    h.insert("kunai-pin", plain(pin));
    h.insert("kunai-version", plain(&at.v.cid));
    h.insert("kunai-number", plain(&numbered(at)));
    h.insert("kunai-labels", HeaderValue::from_static(""));
    h.insert(stamps::HEADER, plain(&at.proof.header()));
    if never {
        h.insert("kunai-changes", HeaderValue::from_static("never"));
    }
}

/// The answer to a HEAD request: what is known without opening the version.
/// Whether a file is text, its size and its name are not, nor whether there
/// is one at that path.
fn head(r: &Req<'_>, at: &At, page: bool) -> Response {
    // A body of no known length: an empty one would be announced as 0 bytes.
    let mut res = Body::from_stream(futures::stream::empty::<Result<Bytes, std::io::Error>>()).into_response();
    let kind = match r.mode {
        Mode::Ls | Mode::About => Some("application/json"),
        Mode::Bundle => Some("application/x-tar"),
        Mode::Negotiated if page => Some("text/html; charset=utf-8"),
        // A pin that is one text.
        _ if !at.v.tree && r.path.is_empty() => Some("text/plain; charset=utf-8"),
        _ => None,
    };
    if let Some(k) = kind {
        res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(k));
    }
    res
}

async fn answer(s: &AppState, ip: &str, req: Option<Req<'_>>, asked: Asked) -> ApiResult<Response> {
    grants::gate(s, ip)?;
    let Some((r, token)) = req.and_then(|r| Token::parse(r.token).ok().map(|t| (r, t))) else {
        grants::missed(s, ip);
        return Err(grants::dead());
    };
    let lookup = token.lookup();
    let Some(g) = grants::find(s, &lookup)? else {
        grants::missed(s, ip);
        return Err(grants::gone(s, &lookup));
    };
    let pin = g.pin_id()?.to_string();
    let known = Follow::said(&g);
    let form = form(&r, asked.page);
    let who = || Who { pin: &pin, lookup: &lookup, ip, held: asked.held.clone() };
    let applied = |mut res: Response| {
        res.headers_mut().insert("preference-applied", HeaderValue::from_static("wait"));
        res
    };
    if r.mode == Mode::Proof {
        let f = match known {
            Some(f) => f,
            None => Follow::of(&unwrap(s, &g, &token)?),
        };
        let at = version(s, &pin, &f, r.n)?;
        let mut res = stamps::file(s, &at.v.cid)?;
        shown_headers(res.headers_mut(), &pin, &at, "", false);
        // It changes while the version does not.
        res.headers_mut().remove(header::ETAG);
        return Ok(res);
    }
    let (mut at, mut waited, mut turn) = (None, false, None);
    let mut follow = known;

    if let Mode::After(n) = r.mode {
        // An older link has to be opened to know what it follows. Its key is
        // let go before the request is held.
        let f = match known {
            Some(f) => f,
            None => Follow::of(&unwrap(s, &g, &token)?),
        };
        if let Follow::Version(_) = f {
            return Err(waits::never());
        }
        follow = Some(f);
        waited = asked.wait.is_some();
        let look = || after(s, &pin, &f, n);
        at = look()?;
        if at.is_none() {
            at = waits::hold(s, who(), asked.wait.unwrap_or(Duration::from_secs(s.cfg.wait_max)), look).await?;
            turn = s.waits.turn().await;
        }
        if at.is_none() {
            let now = version(s, &pin, &f, None)?;
            let mut res = StatusCode::NO_CONTENT.into_response();
            shown_headers(res.headers_mut(), &pin, &now, &etag(&now, form, &f), false);
            return Ok(if waited { applied(res) } else { res });
        }
    }

    // Whether it changed is told from the tag and the index alone.
    let fixed = |f: &Follow| !asked.page && (r.n.is_some() || matches!(f, Follow::Version(_)));
    if let Some(tags) = &asked.tags
        && let Some(f) = follow.or_else(|| claimed(tags, form))
    {
        let now = match at.take() {
            Some(at) => at,
            None => version(s, &pin, &f, r.n)?,
        };
        let tag = etag(&now, form, &f);
        if matches(tags, &tag, &now) {
            let mut changed = None;
            if let Some(max) = asked.wait.filter(|_| !fixed(&f) && !matches!(r.mode, Mode::After(_))) {
                waited = true;
                let look = || Ok(Some(version(s, &pin, &f, r.n)?).filter(|at| etag(at, form, &f) != tag));
                changed = waits::hold(s, who(), max, look).await?;
            }
            if changed.is_none() {
                let mut res = StatusCode::NOT_MODIFIED.into_response();
                shown_headers(res.headers_mut(), &pin, &now, &tag, fixed(&f));
                return Ok(if waited { applied(res) } else { res });
            }
            turn = s.waits.turn().await;
        } else {
            waited = asked.wait.is_some() && !fixed(&f);
        }
        if matches!(r.mode, Mode::After(_)) {
            at = Some(now);
        }
    }

    let n = at.as_ref().map(|at| at.v.n).or(r.n);
    let res = if asked.head {
        let f = match follow {
            Some(f) => f,
            None => Follow::of(&unwrap(s, &g, &token)?),
        };
        let at = at.map_or_else(|| version(s, &pin, &f, n), Ok)?;
        let mut res = head(&r, &at, asked.page);
        shown_headers(res.headers_mut(), &pin, &at, &etag(&at, form, &f), fixed(&f));
        res
    } else {
        // In a box: what waits keeps no room for what comes after.
        Box::pin(content(s, ip, &r, n, asked, &g, &token, form)).await?
    };
    drop(turn);
    Ok(if waited { applied(res) } else { res })
}

/// Open the link and answer with what it shows.
#[expect(clippy::too_many_arguments, reason = "the parts of one request")]
async fn content(s: &AppState, ip: &str, r: &Req<'_>, n: Option<u64>, mut asked: Asked, g: &Grant, token: &Token, form: &'static str) -> ApiResult<Response> {
    let access = unwrap(s, g, token)?;
    let (pin, page, follow) = (g.pin_id()?.to_string(), asked.page, Follow::of(&access));
    let at = version(s, &pin, &follow, n)?;
    let tag = etag(&at, form, &follow);
    // A part of another version is not mixed with one of this.
    if asked.range.remove(header::IF_RANGE).is_some_and(|v| v.as_bytes() != tag.as_bytes()) {
        asked.range.clear();
    }
    let name = access.path_name().map(str::to_string);
    let named = match &access {
        Access::Shared(sh) => sh.follow.as_ref().map(|f| f.1.starts_with(TAGS)),
        Access::Owner { .. } => None,
    };
    let path = tree::segments(&r.path).map_err(|_| ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such path"))?.join("/");
    let o = open(s, access, &at.v, path.clone()).await?.ok_or_else(grants::dead)?;
    let link = format!("/s/{}", token.text());
    let base = if n.is_some() { format!("{link}/v/{}", at.v.n) } else { link.clone() };
    let is_dir = matches!(o.found, Found::Dir(..));
    let mut res = match r.mode {
        Mode::Ls | Mode::Bundle if o.top.entry.kind != Kind::Dir => {
            return Err(ApiError::new(StatusCode::NOT_FOUND, "not_found", "this is a single file: it has no paths"));
        }
        Mode::Ls => listing_json(s, &at.v, &base, &path, &o),
        Mode::About => about(s, &link, &at, &follow, named, grants::live(s, &token.lookup())?.flatten(), &o),
        Mode::Bundle => {
            let Found::Dir(node, _) = o.found else { return Err(grants::dead()) };
            if o.top.entry.size > s.cfg.link_max_bytes {
                return Err(too_large(s, &base, "", o.top.entry.size));
            }
            let name = name.unwrap_or_else(|| pin.get(pin.len().saturating_sub(8)..).unwrap_or("pin").to_string());
            let slot = s.link_streams.open(ip)?;
            bundle(s, slot, format!("{name}-v{}", at.v.n), at.v.created, node)
        }
        Mode::Negotiated if page => {
            let readme = if let Found::Dir(_, l) = &o.found { readme(s, l).await } else { None };
            let view = match o.found {
                Found::Dir(_, l) => pages::View::Dir(l, readme),
                Found::Small(c, b) => {
                    let text = tree::is_text(c.entry.kind, &b).then(|| String::from_utf8(b).unwrap_or_default());
                    pages::View::File { child: c, text }
                }
                Found::Large(c) | Found::Gitlink(c) => pages::View::File { child: c, text: None },
            };
            let before = match &asked.before {
                Some(b) => Some(api::canonical_number(b)?),
                None if at.v.n + pages::HISTORY_PAGE <= at.latest => Some(at.v.n + pages::HISTORY_PAGE / 2),
                None => None,
            };
            let versions = match g.version {
                Some(_) => vec![at.v.clone()],
                None => s.db.history_page(&pin, at.latest, before, pages::HISTORY_PAGE)?,
            };
            pages::link_page(
                s,
                pages::LinkPage {
                    version: &at.v,
                    latest: at.latest,
                    proof: at.proof,
                    versions: &versions,
                    paged_from: before,
                    link: &link,
                    base: &base,
                    path: &path,
                    title: o.meta.as_ref().and_then(|m| m.title.as_deref()),
                    lang: o.meta.as_ref().map(kunai_core::lang::lang_of),
                    covers: name.as_deref(),
                    top: &o.top,
                    fixed: g.version.is_some(),
                    ends: g.ends(None),
                    view,
                },
            )
        }
        _ => match o.found {
            Found::Dir(_, children) => index_text(&children).into_response(),
            Found::Small(c, b) => raw_small(&c, b, &asked.range),
            Found::Large(c) if c.entry.size > s.cfg.link_max_bytes => return Err(too_large(s, &base, &path, c.entry.size)),
            Found::Large(c) => raw_large(s, ip, c, &asked.range).await?,
            Found::Gitlink(_) => {
                return Err(ApiError::new(StatusCode::NOT_FOUND, "not_found", "this is a submodule; its content is not part of this pin"));
            }
        },
    };
    let ok = res.status().is_success();
    let h = res.headers_mut();
    if is_dir && !page && matches!(r.mode, Mode::Negotiated | Mode::Raw | Mode::After(_)) {
        h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
    }
    shown_headers(h, &pin, &at, &tag, !page && (r.n.is_some() || g.version.is_some()));
    if !ok {
        h.remove(header::ETAG);
    }
    Ok(res)
}

/// What `/about` answers: nothing about the content but its kind, and no name.
fn about(s: &AppState, link: &str, at: &At, follow: &Follow, tag: Option<bool>, ends: Option<u64>, o: &Opened) -> Response {
    let url = |p: &str| s.url(&format!("{link}{p}"));
    let dir = o.top.entry.kind == Kind::Dir;
    let kind = match (&o.found, &o.meta) {
        // A commit that git made has its own author line.
        (Found::Dir(..), Some(m)) if m.git.author.is_some() => "repository",
        (Found::Dir(..), _) => "folder",
        (Found::Small(c, b), _) if tree::is_text(c.entry.kind, b) => "text",
        _ => "file",
    };
    let mut paths = serde_json::json!({ "raw": url("/raw"), "v": url("/v/{number}"), "proof": url("/proof") });
    let mut add = |k: &str, v: String| {
        if let Some(o) = paths.as_object_mut() {
            o.insert(k.into(), v.into());
        }
    };
    if dir {
        add("file", url("/raw/{path}"));
        add("ls", url("/ls/{path}"));
        add("bundle", url("/bundle"));
    }
    let fixed = matches!(follow, Follow::Version(_));
    let wait = (!fixed).then(|| {
        add("after", url("/after/{number}"));
        serde_json::json!({
            "seconds": s.cfg.wait_max,
            "next": url(&format!("/after/{}", at.v.n)),
            "how": "GET next: it answers with the next version as soon as there is one, or 204 when the time is up; then ask again. \
                    Or GET the link with If-None-Match set to its ETag and Prefer: wait=<seconds>: 200 with the new version, or 304.",
        })
    });
    axum::Json(serde_json::json!({
        "kind": kind,
        "pin": at.v.pin,
        "version": at.v.cid,
        "number": at.v.n,
        "latest": at.latest,
        "follows": match (follow, tag) {
            (Follow::Version(_), _) => "version",
            (Follow::Latest, _) => "default branch",
            (_, Some(true)) => "tag",
            _ => "branch",
        },
        "ends": ends,
        "timestamp": at.proof.json(),
        "paths": paths,
        "wait": wait,
        "fork": o.fork,
        "forked_from": o.forked.as_ref().map(|(pin, version)| serde_json::json!({ "pin": pin, "version": version })),
        "help": s.url("/agents.txt"),
    }))
    .into_response()
}

/// A directory's README, when it is a file of one block that holds text.
async fn readme(s: &AppState, children: &[Child]) -> Option<(String, String)> {
    let c = children.iter().find(|c| c.entry.kind == Kind::File && kunai_core::lang::is_readme(&c.entry.name))?.clone();
    let name = c.entry.name.clone();
    let bytes = blocking(s, move |src| tree::read_file(src, &c)).await.ok()?;
    (bytes.len() <= README_MAX && tree::is_text(Kind::File, &bytes)).then(|| (name, String::from_utf8(bytes).unwrap_or_default()))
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

#[expect(clippy::indexing_slicing, reason = "an index into JSON finds null, or makes the key")]
fn listing_json(s: &AppState, v: &VersionRow, base: &str, path: &str, o: &Opened) -> Response {
    // The root's CID and git ID are those of what the link covers.
    let mut j = serde_json::json!({ "pin": v.pin, "version": v.cid, "n": v.n, "root": o.top.cid.to_string(), "path": path });
    match &o.found {
        Found::Dir(_, children) => {
            j["kind"] = "dir".into();
            j["entries"] = children.iter().map(entry_json).collect();
        }
        Found::Small(c, _) | Found::Large(c) | Found::Gitlink(c) => {
            j["kind"] = kind_name(c).into();
            j["entry"] = entry_json(c);
            j["raw"] = s.url(&format!("{base}/raw/{}", encode_path(path))).into();
        }
    }
    axum::Json(j).into_response()
}

// ---------------------------------------------------------------- raw files

/// `attachment` with an ASCII fallback name and the exact UTF-8 name.
pub fn disposition(name: &str) -> HeaderValue {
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

/// A Range header that asks for no byte the file has.
pub struct Unsatisfiable;

/// A single `bytes=` range of a file of `size` bytes: `Ok(None)` for no
/// usable Range header (several ranges, another unit: the whole file is
/// sent), `Err` for an unsatisfiable one.
pub fn parse_range(h: &HeaderMap, size: u64) -> Result<Option<(u64, u64)>, Unsatisfiable> {
    let Some(v) = h.get(header::RANGE).and_then(|v| v.to_str().ok()) else { return Ok(None) };
    let Some(spec) = v.trim().strip_prefix("bytes=") else { return Ok(None) };
    if spec.contains(',') {
        return Ok(None);
    }
    let Some((a, b)) = spec.split_once('-') else { return Ok(None) };
    let (a, b) = (a.trim(), b.trim());
    let (start, end) = if a.is_empty() {
        let n: u64 = b.parse().map_err(|_| Unsatisfiable)?;
        if n == 0 {
            return Err(Unsatisfiable);
        }
        (size.saturating_sub(n), size)
    } else {
        let start: u64 = a.parse().map_err(|_| Unsatisfiable)?;
        let end = if b.is_empty() { size } else { b.parse::<u64>().map_err(|_| Unsatisfiable)?.saturating_add(1).min(size) };
        (start, end)
    };
    if start >= size || start >= end {
        return Err(Unsatisfiable);
    }
    Ok(Some((start, end)))
}

pub fn unsatisfiable(size: u64) -> Response {
    let mut r = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
    r.headers_mut().insert(header::CONTENT_RANGE, plain(&format!("bytes */{size}")));
    r
}

pub fn partial(mut r: Response, start: u64, end: u64, size: u64) -> Response {
    *r.status_mut() = StatusCode::PARTIAL_CONTENT;
    r.headers_mut().insert(header::CONTENT_RANGE, plain(&format!("bytes {start}-{}/{size}", end - 1)));
    r
}

fn raw_small(c: &Child, bytes: Vec<u8>, headers: &HeaderMap) -> Response {
    let size = bytes.len() as u64;
    let text = tree::is_text(c.entry.kind, &bytes);
    let range = parse_range(headers, size);
    let mut r = match range {
        Err(Unsatisfiable) => return unsatisfiable(size),
        Ok(None) => Bytes::from(bytes).into_response(),
        Ok(Some((a, b))) => partial(Bytes::copy_from_slice(bytes.get(a as usize..b as usize).unwrap_or_default()).into_response(), a, b, size),
    };
    content_headers(r.headers_mut(), c, text);
    r
}

/// The command that reads what a link shows at `path` (all of it when
/// empty), for a shell. `base` is the link, with its version if it has one.
pub fn get_command(s: &AppState, base: &str, path: &str) -> String {
    let quote = |t: &str| format!("'{}'", t.replace('\'', "'\\''"));
    let (at, name) = match path.rsplit('/').next() {
        None | Some("") => (String::new(), "folder"),
        Some(n) => (format!("/files/{}", encode_path(path)), n),
    };
    format!("kunai get {} -o {}", quote(&s.url(&format!("{base}{at}"))), quote(name))
}

/// The answer for what is too large to read through the server
/// (`KUNAI_LINK_MAX_BYTES`). The command repeats the link to whoever just
/// used it; like every answer here it is `no-store`, and nothing logs it.
fn too_large(s: &AppState, base: &str, path: &str, size: u64) -> ApiError {
    let what = if path.is_empty() { "This folder" } else { "This file" };
    let t = format!(
        "{what} has {size} bytes, more than this server reads out for a link ({}). Read it with the kunai command, which fetches it in parallel and checks it: {}",
        s.cfg.link_max_bytes,
        get_command(s, base, path)
    );
    ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large", t)
}

async fn raw_large(s: &AppState, ip: &str, c: Child, headers: &HeaderMap) -> ApiResult<Response> {
    let size = c.entry.size;
    let mut r = match parse_range(headers, size) {
        Err(Unsatisfiable) => return Ok(unsatisfiable(size)),
        Ok(Some((a, b))) => {
            let slot = s.link_streams.open(ip)?;
            let b = b.min(a.saturating_add(MAX_RANGE));
            // The first piece before the answer begins, to say what is wrong.
            let cc = c.clone();
            let (first, rest) = blocking(s, move |src| {
                let spans = tree::spans(src, &cc, a, b)?;
                let first = spans.first().map(|p| tree::read_span(src, &cc, p, a, b)).transpose()?.unwrap_or_default();
                Ok((first, spans.into_iter().skip(1).collect::<Vec<_>>()))
            })
            .await?;
            let next = futures::stream::unfold((s.clone(), c.clone(), rest.into_iter(), slot), move |(s, c, mut rest, slot)| async move {
                let p = rest.next()?;
                let cc = c.clone();
                match blocking(&s, move |src| tree::read_span(src, &cc, &p, a, b)).await {
                    Ok(v) => Some((Ok(Bytes::from(v)), (s, c, rest, slot))),
                    Err(_) => Some((Err(cut_short()), (s, c, vec![].into_iter(), slot))),
                }
            });
            let body = futures::StreamExt::chain(futures::stream::iter([Ok(Bytes::from(first))]), next);
            let mut r = partial(Body::from_stream(body).into_response(), a, b, size);
            r.headers_mut().insert(header::CONTENT_LENGTH, HeaderValue::from(b - a));
            r
        }
        Ok(None) => {
            // Streamed one block at a time; every block is hash-checked and
            // the whole file against its git blob ID. A mismatch ends the
            // stream with an error, so a client never gets a clean end.
            let slot = s.link_streams.open(ip)?;
            let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(4);
            let (s2, cc, rt) = (s.clone(), c.clone(), Handle::current());
            tokio::task::spawn_blocking(move || {
                let why = Cell::new(None);
                let mut fetch = fetcher(&s2, &rt, &why);
                let res = tree::read_file_with(&mut fetch, &cc, &mut |b| {
                    tx.blocking_send(Ok(Bytes::copy_from_slice(b))).map_err(|_| Error::Invalid("client gone".into()))
                });
                if res.is_err() {
                    let _ = tx.blocking_send(Err(cut_short()));
                }
                drop(slot);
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

/// A tar of what the link covers, streamed. Every block is checked as it is
/// read. Entries sit under one directory, `prefix`.
fn bundle(s: &AppState, slot: crate::car::Slot, prefix: String, mtime: u64, node: tree::Node) -> Response {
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
fn cut_short() -> std::io::Error {
    std::io::Error::other("a stored block could not be read or did not verify")
}

fn walk_tar(w: &mut TarWriter, src: &mut dyn FnMut(&Cid) -> CoreResult<Vec<u8>>, node: &tree::Node, at: &str) -> CoreResult<()> {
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
fn tar_number(n: u64) -> [u8; 12] {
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
    #[expect(clippy::indexing_slicing, reason = "the places in a header are fixed, and a value is cut to its own")]
    fn raw_header(&mut self, name: &[u8], kind: u8, mode: u32, size: u64, link: &[u8]) -> CoreResult<()> {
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

#[cfg(test)]
mod tests {
    use super::tar_number;

    #[test]
    fn numbers_in_a_tar() {
        assert_eq!(&tar_number(420), b"00000000644\0");
        assert_eq!(&tar_number((8 << 30) - 1), b"77777777777\0");
        // As GNU tar writes the size of a file of 8 GiB.
        assert_eq!(tar_number(8 << 30), [0x80, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0]);
        assert_eq!(tar_number(u64::MAX)[4..], [255; 8]);
    }
}
