//! The block address, when it is this server: blocks and IPNS records by
//! name, as IPFS's trustless gateway specification has them
//! (<https://specs.ipfs.tech/http-gateways/trustless-gateway/>). A public
//! address of the store answers the same requests without this code; what it
//! cannot say is added here (451 for a denied block, one block as a CAR).
//! Only what a pin holds is served: ciphertext and signed records.

use crate::api::{IMMUTABLE, query_param};
use crate::error::{ApiError, ApiResult};
use crate::headers::plain;
use crate::link::{disposition, parse_range, partial, unsatisfiable};
use crate::state::AppState;
use crate::store::{PROBE, RAW};
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures::StreamExt;
use kunai_core::cids::Cid;

#[derive(PartialEq, Clone, Copy)]
enum Format {
    Raw,
    /// One block in a CAR.
    Car,
}

/// `format` goes before `Accept`. With neither, a block: there is nothing
/// else to answer with, and a plain store does the same.
fn format(q: Option<&str>, headers: &HeaderMap) -> ApiResult<Format> {
    let accept = headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()).unwrap_or("");
    let car = match query_param(q, "format") {
        Some("raw") => false,
        Some("car") => true,
        Some(f) => return Err(ApiError::bad(format!("format={f} is not served here: raw and car are"))),
        None => !accept.contains(RAW) && accept.contains(kunai_core::car::MEDIA_TYPE),
    };
    if !car {
        return Ok(Format::Raw);
    }
    // A version record links to the version before it, so everything below
    // a block may be a pin's whole history.
    match query_param(q, "dag-scope") {
        Some("block" | "entity") => Ok(Format::Car),
        _ => Err(ApiError::bad("a CAR here holds one block (dag-scope=block); /api/v1/car/<version CID> streams a whole version")),
    }
}

/// The `filename` a caller asks for, or `default`.
fn file_name(q: Option<&str>, default: String) -> HeaderValue {
    match query_param(q, "filename").and_then(|n| kunai_core::links::decode_name(n).ok()) {
        Some(n) if !n.is_empty() && n.len() <= 255 => disposition(&n),
        _ => plain(&format!("attachment; filename=\"{default}\"")),
    }
}

/// A CID in its one spelling, of any codec: IPFS nodes ask for whatever
/// they were told is here, and get 404 for what is not.
fn gateway_cid(s: &str) -> ApiResult<Cid> {
    if s.len() > kunai_core::cids::MAX_TEXT {
        return Err(ApiError::bad("too long for a CID"));
    }
    let c: Cid = s.parse().map_err(|e| ApiError::bad(format!("cid: {e}")))?;
    if c.to_string() != s || c.version() != kunai_core::cids::Version::V1 {
        return Err(ApiError::bad("CIDs are written as CIDv1 in lower-case base32"));
    }
    Ok(c)
}

pub async fn ipfs(State(s): State<AppState>, method: Method, Path(rest): Path<String>, RawQuery(q): RawQuery, headers: HeaderMap) -> ApiResult<Response> {
    let q = q.as_deref();
    let format = format(q, &headers)?;
    let (cid, bytes) = if rest == PROBE {
        (None, Bytes::new())
    } else {
        if rest.contains('/') {
            return Err(ApiError::bad("a block has no paths below it"));
        }
        let cid = gateway_cid(&rest)?;
        // A block is denied if its CID is, or if every reference to it is.
        match s.db.block_servable(&rest)? {
            None => return Err(ApiError::not_found("block")),
            Some(false) => return Err(ApiError::denied()),
            Some(true) => {}
        }
        if method == Method::HEAD && format == Format::Raw {
            let size = s.store.block_size(&rest).await?.ok_or_else(|| ApiError::not_found("block"))?;
            let mut r = StatusCode::OK.into_response();
            r.headers_mut().insert(header::CONTENT_LENGTH, HeaderValue::from(size));
            return Ok(described(r, &rest, format, q));
        }
        (Some(cid), s.store.get_block(&rest).await?.ok_or_else(|| ApiError::not_found("block"))?)
    };
    if headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()).is_some_and(|v| matches(v, &etag(&rest, format))) {
        return Ok(described(StatusCode::NOT_MODIFIED.into_response(), &rest, format, q));
    }
    let r = match (format, cid) {
        (Format::Car, Some(c)) => {
            let mut out = kunai_core::car::header(&[c]);
            kunai_core::car::put_block(&mut out, &c, &bytes);
            Bytes::from(out).into_response()
        }
        (Format::Car, None) => return Err(ApiError::bad("an identity CID is not sent in a CAR")),
        (Format::Raw, _) => {
            let size = bytes.len() as u64;
            match parse_range(&headers, size) {
                Err(_) => return Ok(unsatisfiable(size)),
                Ok(None) => bytes.into_response(),
                Ok(Some((a, b))) => partial(bytes.slice(a as usize..b as usize).into_response(), a, b, size),
            }
        }
    };
    Ok(described(r, &rest, format, q))
}

/// Blocks in one request, and the bytes in which an answer ends.
const MANY: usize = 256;
const MANY_BYTES: usize = 4 << 20;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ask {
    cids: Vec<String>,
}

/// `POST /api/v1/blocks`: blocks whose hashes the client knows, in one
/// answer (docs/http-api.md, "Several blocks in one request"). One that cannot be served
/// is left out: asking for it alone says why.
pub async fn blocks(State(s): State<AppState>, body: Bytes) -> ApiResult<Response> {
    let ask: Ask = serde_json::from_slice(&body).map_err(|e| ApiError::bad(format!("the blocks to send: {e}")))?;
    if ask.cids.is_empty() || ask.cids.len() > MANY {
        return Err(ApiError::bad(format!("1 to {MANY} blocks")));
    }
    let mut seen = std::collections::HashSet::new();
    let mut open = vec![];
    for text in &ask.cids {
        let c = gateway_cid(text)?;
        if seen.insert(c) && s.db.block_servable(text)? == Some(true) {
            open.push(c);
        }
    }
    let mut out = kunai_core::car::header(&[]);
    // A few ahead: what does not fit was read for nothing.
    let mut got = std::pin::pin!(
        futures::stream::iter(open.into_iter().map(|c| {
            let s = &s;
            async move { s.store.get_block_near(&c.to_string()).await.map(|b| (c, b)) }
        }))
        .buffered(8)
    );
    let mut any = false;
    while let Some(r) = got.next().await {
        let (c, Some(b)) = r? else { continue };
        if any && out.len() + b.len() > MANY_BYTES {
            break;
        }
        any = true;
        kunai_core::car::put_block(&mut out, &c, &b);
    }
    let mut r = Bytes::from(out).into_response();
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/vnd.ipld.car; version=1; order=unk; dups=n"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(r)
}

fn etag(cid: &str, f: Format) -> String {
    format!("\"{cid}.{}\"", if f == Format::Raw { "raw" } else { "car" })
}

/// Whether an `If-None-Match` names this tag (compared weakly).
fn matches(header: &str, etag: &str) -> bool {
    header.split(',').map(|t| t.trim().trim_start_matches("W/")).any(|t| t == etag || t == "*")
}

fn described(mut r: Response, cid: &str, f: Format, q: Option<&str>) -> Response {
    let h = r.headers_mut();
    let (kind, ext) = match f {
        Format::Raw => (RAW, "bin"),
        Format::Car => ("application/vnd.ipld.car; version=1; order=dfs; dups=n", "car"),
    };
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    h.insert(header::CONTENT_DISPOSITION, file_name(q, format!("{cid}.{ext}")));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(IMMUTABLE));
    h.insert(header::ETAG, plain(&etag(cid, f)));
    h.insert(HeaderName::from_static("x-ipfs-roots"), plain(cid));
    if f == Format::Raw {
        h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    }
    // The answer depends on it where `format` does not say.
    h.insert(header::VARY, HeaderValue::from_static("Accept"));
    r
}

/// `GET /ipns/<pin id>?format=ipns-record`: the signed record.
pub async fn ipns(State(s): State<AppState>, Path(pin): Path<String>, RawQuery(q): RawQuery) -> ApiResult<Response> {
    if let Some(f) = query_param(q.as_deref(), "format").filter(|f| *f != "ipns-record") {
        return Err(ApiError::bad(format!("format={f} is not served here: ipns-record is")));
    }
    let mut r = crate::api::ipns_record(&s, &pin, None)?;
    r.headers_mut().insert(header::CONTENT_DISPOSITION, file_name(q.as_deref(), format!("{pin}.ipns-record")));
    Ok(r)
}
