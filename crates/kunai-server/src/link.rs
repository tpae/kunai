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

mod about;
mod bundle;
mod files;

use about::*;
use bundle::*;
pub use files::*;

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
    let shown = req.as_ref().is_none_or(|r| r.mode == Mode::Negotiated);
    if shown && crate::assets::draws_previews(&headers) {
        return pages::card(&s);
    }
    // `/raw`, `/ls` and the like are for programs, whatever they accept.
    let page = crate::serve::wants_html(&headers) && shown;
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
