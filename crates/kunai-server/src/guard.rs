//! What stands between a stranger and the handlers: whose address a request
//! counts against, how many connections one address may hold, how long a
//! reader may stand still, how much memory unread bodies may take, and what
//! becomes of a panic (D238 to D241).

use crate::api::bucket_key;
use crate::config::Config;
use crate::error::ApiError;
use crate::state::AppState;
use axum::Extension;
use axum::body::{Body, HttpBody};
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, HeaderName, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use bytes::BytesMut;
use futures::{FutureExt, StreamExt};
use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

// ----------------------------------------------------------- trusted proxies

/// Cloudflare's address ranges, from <https://www.cloudflare.com/ips/>. They
/// change rarely; an operator can list ranges instead of naming `cloudflare`.
const CLOUDFLARE: &[&str] = &[
    "173.245.48.0/20",
    "103.21.244.0/22",
    "103.22.200.0/22",
    "103.31.4.0/22",
    "141.101.64.0/18",
    "108.162.192.0/18",
    "190.93.240.0/20",
    "188.114.96.0/20",
    "197.234.240.0/22",
    "198.41.128.0/17",
    "162.158.0.0/15",
    "104.16.0.0/13",
    "104.24.0.0/14",
    "172.64.0.0/13",
    "131.0.72.0/22",
    "2400:cb00::/32",
    "2606:4700::/32",
    "2803:f800::/32",
    "2405:b500::/32",
    "2405:8100::/32",
    "2a06:98c0::/29",
    "2c0f:f248::/32",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Net {
    /// As IPv6, IPv4 mapped.
    bits: u128,
    len: u32,
}

fn as_v6(ip: IpAddr) -> u128 {
    match ip {
        IpAddr::V4(a) => a.to_ipv6_mapped().into(),
        IpAddr::V6(a) => a.into(),
    }
}

impl Net {
    fn parse(s: &str) -> Option<Net> {
        let (ip, len) = s.split_once('/').map_or((s, None), |(a, b)| (a, Some(b)));
        let ip: IpAddr = ip.parse().ok()?;
        let most = if ip.is_ipv4() { 32 } else { 128 };
        let len = match len {
            Some(l) => l.parse::<u32>().ok().filter(|l| *l <= most)?,
            None => most,
        };
        Some(Net { bits: as_v6(ip), len: len + 128 - most })
    }
    fn holds(&self, ip: IpAddr) -> bool {
        let diff = self.bits ^ as_v6(ip);
        self.len == 0 || diff >> (128 - self.len) == 0
    }
}

/// Which peers are proxies, and the header they name the client in.
#[derive(Clone, Debug, Default)]
pub struct Proxies {
    nets: Vec<Net>,
    header: Option<HeaderName>,
}

const FORWARDED_FOR: &str = "x-forwarded-for";
const FROM_CLOUDFLARE: &str = "cf-connecting-ip";

impl Proxies {
    pub fn new(cfg: &Config) -> anyhow::Result<Self> {
        let mut nets = vec![];
        let mut cloudflare = cfg.trust_cloudflare;
        let named = cfg.trusted_proxies.as_deref().unwrap_or_default();
        for p in named.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            if p.eq_ignore_ascii_case("cloudflare") {
                cloudflare = true;
                continue;
            }
            nets.push(
                Net::parse(p).ok_or_else(|| {
                    anyhow::anyhow!("KUNAI_TRUSTED_PROXIES: {p:?} is neither an address, nor a range like 10.0.0.0/8, nor the word cloudflare")
                })?,
            );
        }
        let only_cloudflare = cloudflare && nets.is_empty();
        if cloudflare {
            nets.extend(CLOUDFLARE.iter().filter_map(|n| Net::parse(n)));
        }
        let header = match &cfg.client_ip_header {
            Some(h) => Some(h.parse().map_err(|_| anyhow::anyhow!("KUNAI_CLIENT_IP_HEADER: {h:?} is not the name of a header"))?),
            None if only_cloudflare => Some(HeaderName::from_static(FROM_CLOUDFLARE)),
            None => Some(HeaderName::from_static(FORWARDED_FOR)),
        };
        if nets.is_empty() {
            if let Some(h) = &cfg.client_ip_header {
                anyhow::bail!(
                    "KUNAI_CLIENT_IP_HEADER is {h}, but KUNAI_TRUSTED_PROXIES names no proxy to believe it from. Set KUNAI_TRUSTED_PROXIES to the \
                     address your proxy connects from (127.0.0.1 for one on this machine)"
                );
            }
            return Ok(Proxies::default());
        }
        Ok(Proxies { nets, header })
    }

    pub fn trusts(&self, ip: IpAddr) -> bool {
        self.nets.iter().any(|n| n.holds(ip))
    }

    /// The address a request came from. `peer` is who opened the connection;
    /// a header counts only when that is a trusted proxy. Each proxy adds the
    /// address it was called from at the end of `X-Forwarded-For`, so the last
    /// one that is no proxy is the client, and what stands before it is only
    /// what the client said. Any other header holds one address.
    pub fn client(&self, headers: &HeaderMap, peer: IpAddr) -> IpAddr {
        let Some(h) = self.header.as_ref().filter(|_| self.trusts(peer)) else { return peer };
        let list: Vec<&str> = headers.get_all(h).iter().map(|v| v.to_str().unwrap_or("?")).flat_map(|v| v.split(',')).map(str::trim).collect();
        if h.as_str() != FORWARDED_FOR {
            return match list[..] {
                [one] => one.parse().unwrap_or(peer),
                _ => peer,
            };
        }
        let mut at = peer;
        for v in list.iter().rev() {
            let Ok(ip) = v.parse::<IpAddr>() else { break };
            at = ip;
            if !self.trusts(ip) {
                break;
            }
        }
        at
    }
}

/// Say once that a proxy seems to stand in front that nobody told us about:
/// then all clients share one address, and its limits.
fn hint(s: &AppState, headers: &HeaderMap) {
    static SAID: AtomicBool = AtomicBool::new(false);
    if s.proxies.nets.is_empty() && [FORWARDED_FOR, FROM_CLOUDFLARE].iter().any(|h| headers.contains_key(*h)) && !SAID.swap(true, Ordering::Relaxed) {
        tracing::warn!(
            "a request names its client in a forwarding header, which is not believed: KUNAI_TRUSTED_PROXIES is not set. \
             If a proxy stands in front of kunai, all clients now share its limits"
        );
    }
}

// -------------------------------------------------------------- connections

/// How many of something each address has.
#[derive(Clone, Default)]
pub struct Counts(Arc<Mutex<HashMap<String, usize>>>);

pub struct Counted(Counts, String);

impl Counts {
    /// One more for `key`, unless it has `max`.
    pub fn take(&self, key: String, max: usize) -> Option<Counted> {
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let n = m.entry(key.clone()).or_default();
        if *n >= max {
            return None;
        }
        *n += 1;
        Some(Counted(self.clone(), key))
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        let mut m = self.0.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = m.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.1);
            }
        }
    }
}

/// A connection that ends when its reader stands still: when what is being
/// sent moves on by less than `LEAST` bytes in `idle`.
pub struct Stall<T> {
    io: T,
    idle: Duration,
    /// Since when sending has waited, and what went out since.
    wait: Option<(Pin<Box<tokio::time::Sleep>>, usize)>,
}

const LEAST: usize = 16 << 10;

impl<T> Stall<T> {
    pub fn new(io: T, idle: Duration) -> Self {
        Stall { io, idle, wait: None }
    }

    fn sent(&mut self, cx: &mut Context<'_>, r: Poll<io::Result<usize>>) -> Poll<io::Result<usize>> {
        match r {
            Poll::Ready(Ok(n)) => {
                if let Some((_, moved)) = &mut self.wait {
                    *moved += n;
                    if *moved >= LEAST {
                        self.wait = None;
                    }
                }
                Poll::Ready(Ok(n))
            }
            Poll::Pending => {
                let idle = self.idle;
                let (timer, _) = self.wait.get_or_insert_with(|| (Box::pin(tokio::time::sleep(idle)), 0));
                match timer.as_mut().poll(cx) {
                    Poll::Ready(()) => Poll::Ready(Err(io::ErrorKind::TimedOut.into())),
                    Poll::Pending => Poll::Pending,
                }
            }
            r => r,
        }
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Stall<T> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Stall<T> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let r = Pin::new(&mut self.io).poll_write(cx, buf);
        self.sent(cx, r)
    }
    fn poll_write_vectored(mut self: Pin<&mut Self>, cx: &mut Context<'_>, bufs: &[io::IoSlice<'_>]) -> Poll<io::Result<usize>> {
        let r = Pin::new(&mut self.io).poll_write_vectored(cx, bufs);
        self.sent(cx, r)
    }
    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        // Everything there was has gone to the socket.
        self.wait = None;
        Pin::new(&mut self.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

// ------------------------------------------------------------------- bodies

/// The largest body a route takes.
fn largest(path: &str) -> usize {
    use kunai_core::wire::{MAX_BATCH_BODY, MAX_BODY, MAX_STAGE_BODY};
    match path {
        "/api/v1/stage" => MAX_STAGE_BODY,
        "/api/v1/publish/batch" => MAX_BATCH_BODY,
        _ => MAX_BODY,
    }
}

/// A 429 also when the address itself did nothing wrong: every client of
/// kunai waits one out and goes on.
fn busy() -> ApiError {
    ApiError::too_many("busy", "the server is taking in as many uploads as it can; try again in a moment", Duration::from_secs(2))
}

/// Before any handler: an address that has used up its writes is told so
/// before its body is read, and a body is taken in as it arrives, out of a
/// memory that all bodies share and of which one address gets a quarter. A
/// sender that stands still holds only what it has sent, until its time is up.
/// The one stream among the routes counts its own (`repo::stage_car`).
pub async fn bodies(State(s): State<AppState>, addr: Option<Extension<ConnectInfo<SocketAddr>>>, req: Request, next: Next) -> Response {
    hint(&s, req.headers());
    if matches!(*req.method(), Method::GET | Method::HEAD) || req.body().is_end_stream() || req.uri().path() == crate::repo::STAGE_CAR {
        return next.run(req).await;
    }
    let ip = crate::api::client_ip(&s, req.headers(), addr.map(|a| (a.0).0));
    let limit = largest(req.uri().path());
    let too_large = || ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large", format!("the request is too large: this address takes {limit} bytes"));
    let (parts, body) = req.into_parts();
    let declared = body.size_hint().lower();
    let mut body = body.into_data_stream();
    if declared > limit as u64 {
        return refuse(too_large(), body, limit);
    }
    // Lists of links have a budget of their own, taken by their handler, and
    // asking for versions or blocks is a read.
    if !matches!(parts.uri.path(), "/api/v1/grants/list" | "/api/v1/car" | "/api/v1/blocks")
        && let Err(w) = s.limits.ip.peek(&ip)
    {
        return refuse(ApiError::too_many("rate_limited", "too many writes, slow down", w), body, limit);
    }
    let (mut all, mut size) = (vec![], 0usize);
    let mut held = vec![];
    while let Some(piece) = body.next().await {
        let Ok(piece) = piece else { return ApiError::bad("the request broke off").into_response() };
        size += piece.len();
        if size > limit {
            return refuse(too_large(), body, 0);
        }
        // In steps. The first is free: it is less than a connection takes.
        while (held.len() + 1) * STEP < size {
            let mine = s.body_counts.take(ip.clone(), (s.cfg.body_buffer_mib as usize * (1 << 20) / STEP).div_ceil(4));
            match (mine, s.body_room.clone().try_acquire_owned()) {
                (Some(m), Ok(p)) => held.push((m, p)),
                _ => return refuse(busy(), body, limit - size),
            }
        }
        keep(&mut all, piece);
    }
    let body = Body::from_stream(futures::stream::iter(all.into_iter().map(|b| Ok::<_, std::convert::Infallible>(b.freeze()))));
    let r = next.run(Request::from_parts(parts, body)).await;
    drop(held);
    r
}

/// Answer now, and let the rest of the body come and go: many clients read the
/// answer only once they have sent everything.
fn refuse(e: ApiError, mut body: axum::body::BodyDataStream, mut rest: usize) -> Response {
    tokio::spawn(async move {
        while let Some(Ok(b)) = body.next().await {
            let Some(r) = rest.checked_sub(b.len()) else { return };
            rest = r;
        }
    });
    e.into_response()
}

/// Put a piece with the others: small ones together, for a piece may be one
/// byte of the body and hundreds of the memory.
fn keep(all: &mut Vec<BytesMut>, piece: bytes::Bytes) {
    match all.last_mut() {
        Some(l) if l.len() + piece.len() <= l.capacity() => l.extend_from_slice(&piece),
        _ => {
            let mut b = BytesMut::with_capacity(piece.len().max(STEP));
            b.extend_from_slice(&piece);
            all.push(b);
        }
    }
}

/// What one step of `bodies` counts.
pub const STEP: usize = 64 << 10;

// ------------------------------------------------------------------- panics

/// Panics since the start.
pub static PANICS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A panic says where it happened and not what: its message may quote data.
pub fn quiet_panics() {
    std::panic::set_hook(Box::new(|p| {
        let at = p.location().map_or_else(|| "an unknown place".into(), |l| format!("{}:{}", l.file(), l.line()));
        PANICS.fetch_add(1, Ordering::Relaxed);
        tracing::error!("panic at {at}");
    }));
}

/// A panic in a handler is that request's 500 and nobody else's.
pub async fn catch(req: Request, next: Next) -> Response {
    match std::panic::AssertUnwindSafe(next.run(req)).catch_unwind().await {
        Ok(r) => r,
        Err(_) => ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", "internal error").into_response(),
    }
}

/// The key an address is counted under, unless it is a proxy's: then the
/// clients behind it are counted, by request.
pub fn connection_key(s: &AppState, peer: IpAddr) -> Option<String> {
    (!s.proxies.trusts(peer)).then(|| bucket_key(peer))
}

// ------------------------------------------------------------- request heads

/// The most a request's address and headers may be together. Browsers and
/// proxies send one to four KiB; nothing of kunai's sends more.
const MAX_HEAD: usize = 16 << 10;
/// What a connection may hold of a request before it is read. A head that
/// does not end within this is refused by hyper, also with a 431.
pub const READ_BUFFER: usize = 64 << 10;

/// Refuse a request with a large head before anything looks at it.
pub async fn heads(req: Request, next: Next) -> Response {
    let line = req.uri().path_and_query().map_or(0, |p| p.as_str().len());
    let size: usize = line + req.headers().iter().map(|(k, v)| k.as_str().len() + v.len() + 4).sum::<usize>();
    if size > MAX_HEAD {
        return (StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE, "the address and headers of a request may be 16 KiB together\n").into_response();
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        let n = |s| Net::parse(s).unwrap();
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert!(n("10.0.0.0/8").holds(ip("10.255.0.1")) && !n("10.0.0.0/8").holds(ip("11.0.0.1")));
        assert!(n("10.0.0.0/8").holds(ip("::ffff:10.0.0.1")));
        assert!(n("0.0.0.0/0").holds(ip("8.8.8.8")) && !n("0.0.0.0/0").holds(ip("2001:db8::1")));
        assert!(n("::/0").holds(ip("2001:db8::1")));
        assert!(n("2001:db8::/33").holds(ip("2001:db8::1")) && !n("2001:db8::/33").holds(ip("2001:db8:8000::1")));
        assert!(n("192.0.2.1").holds(ip("192.0.2.1")) && !n("192.0.2.1").holds(ip("192.0.2.2")));
        assert!(["10.0.0.0/33", "x", "", "10.0.0/8", "::/129", "10.0.0.1/-1"].iter().all(|s| Net::parse(s).is_none()));
        assert_eq!(CLOUDFLARE.iter().filter(|c| Net::parse(c).is_some()).count(), CLOUDFLARE.len());
    }

    #[tokio::test]
    async fn a_panic_is_one_answer() {
        use tower::ServiceExt;
        async fn breaks() -> &'static str {
            panic!("a secret name")
        }
        let app = axum::Router::new()
            .route("/break", axum::routing::get(breaks))
            .route("/", axum::routing::get(|| async { "fine" }))
            .layer(axum::middleware::from_fn(catch));
        let ask = |p: &str| app.clone().oneshot(Request::get(p).body(Body::empty()).unwrap());
        let r = ask("/break").await.unwrap();
        assert_eq!(r.status(), 500);
        let b = axum::body::to_bytes(r.into_body(), 1000).await.unwrap();
        assert!(!b.windows(6).any(|w| w == b"secret"));
        assert_eq!(ask("/").await.unwrap().status(), 200);
    }
}
