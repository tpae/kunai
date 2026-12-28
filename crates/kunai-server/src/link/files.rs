//! One file of a link, whole or by range.

use super::*;

// ---------------------------------------------------------------- raw files

/// `attachment` with an ASCII fallback name and the exact UTF-8 name.
pub fn disposition(name: &str) -> HeaderValue {
    let ascii: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || "-._".contains(c) { c } else { '_' }).collect();
    let v = format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{}", kunai_core::links::encode_name(name));
    HeaderValue::from_str(&v).unwrap_or(HeaderValue::from_static("attachment"))
}

pub(super) fn content_headers(h: &mut HeaderMap, c: &Child, text: bool) {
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

pub(super) fn raw_small(c: &Child, bytes: Vec<u8>, headers: &HeaderMap) -> Response {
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
pub(super) fn too_large(s: &AppState, base: &str, path: &str, size: u64) -> ApiError {
    let what = if path.is_empty() { "This folder" } else { "This file" };
    let t = format!(
        "{what} has {size} bytes, more than this server reads out for a link ({}). Read it with the kunai command, which fetches it in parallel and checks it: {}",
        s.cfg.link_max_bytes,
        get_command(s, base, path)
    );
    ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large", t)
}

pub(super) async fn raw_large(s: &AppState, ip: &str, c: Child, headers: &HeaderMap) -> ApiResult<Response> {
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

pub(super) fn receiver_stream<T: Send + 'static>(rx: tokio::sync::mpsc::Receiver<T>) -> impl futures::Stream<Item = T> + Send {
    futures::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|x| (x, rx)) })
}
