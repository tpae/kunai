//! Counters for measuring an instance: requests and handler time per
//! route, calls to Kubo and the time they took, block store operations,
//! bytes of request and answer bodies.
//! `/metrics` at the operator's address shows them (`metrics`).
//! `GET /api/v1/stats` returns some of them for the benchmarks, only with `KUNAI_STATS=true`: they
//! say how busy an instance is, which is nobody else's business. They hold
//! route patterns, never paths, pins or addresses.

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use axum::Json;
use axum::body::{Body, HttpBody};
use axum::extract::{MatchedPath, Request, State};
use axum::middleware::Next;
use axum::response::Response;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

/// Calls and total time by name.
#[derive(Default)]
pub struct Timings(Mutex<BTreeMap<String, (u64, Duration)>>);

impl Timings {
    pub fn add(&self, name: &str, took: Duration) {
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        match m.get_mut(name) {
            Some(e) => {
                e.0 += 1;
                e.1 += took;
            }
            None => {
                m.insert(name.to_string(), (1, took));
            }
        }
    }

    /// (calls, seconds, per name: calls and seconds). The seconds of calls
    /// that ran at the same time add up to more than the time that passed.
    pub fn all(&self) -> BTreeMap<String, (u64, Duration)> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn json(&self) -> (u64, f64, Value) {
        let m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let by: serde_json::Map<String, Value> = m.iter().map(|(k, (n, d))| (k.clone(), json!({ "calls": n, "secs": d.as_secs_f64() }))).collect();
        (m.values().map(|v| v.0).sum(), m.values().map(|v| v.1.as_secs_f64()).sum(), Value::Object(by))
    }
}

/// Bytes of bodies received and sent, as they pass.
#[derive(Default)]
pub struct Traffic {
    received: Arc<AtomicU64>,
    sent: Arc<AtomicU64>,
}

impl Traffic {
    pub fn received(&self) -> u64 {
        self.received.load(Relaxed)
    }
    pub fn sent(&self) -> u64 {
        self.sent.load(Relaxed)
    }
}

/// A body that counts what is read from it, and is otherwise the same: its
/// size stays known, so the answer keeps its Content-Length.
struct Counted(Body, Arc<AtomicU64>);

impl HttpBody for Counted {
    type Data = bytes::Bytes;
    type Error = axum::Error;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<hyper::body::Frame<Self::Data>, Self::Error>>> {
        let r = Pin::new(&mut self.0).poll_frame(cx);
        if let Poll::Ready(Some(Ok(f))) = &r {
            self.1.fetch_add(f.data_ref().map_or(0, |d| d.len() as u64), Relaxed);
        }
        r
    }

    fn is_end_stream(&self) -> bool {
        self.0.is_end_stream()
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        self.0.size_hint()
    }
}

/// Upper ends of the buckets that request times are sorted into, in seconds.
pub const BUCKETS: [f64; 8] = [0.005, 0.025, 0.1, 0.25, 1.0, 2.5, 10.0, 60.0];

/// The requests of one method and route.
#[derive(Default, Clone)]
pub struct Route {
    /// How often each status was answered; 0 when the request ended without an
    /// answer, because the client left or its time was up.
    pub by_status: BTreeMap<u16, u64>,
    /// Answers within each of `BUCKETS`, and in none of the ones before it.
    pub within: [u64; BUCKETS.len()],
    pub took: Duration,
}

impl Route {
    pub fn calls(&self) -> u64 {
        self.by_status.values().sum()
    }
}

/// Requests by method and route pattern: as many as there are routes.
#[derive(Default)]
pub struct Requests(Mutex<BTreeMap<(&'static str, String), Route>>);

impl Requests {
    fn add(&self, method: &'static str, route: &str, status: u16, took: Duration) {
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let r = m.entry((method, route.to_string())).or_default();
        *r.by_status.entry(status).or_default() += 1;
        r.took += took;
        if let Some(n) = BUCKETS.iter().position(|b| took.as_secs_f64() <= *b).and_then(|i| r.within.get_mut(i)) {
            *n += 1;
        }
    }

    pub fn all(&self) -> BTreeMap<(&'static str, String), Route> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// Things counted by a name from the code, never by one from a request.
#[derive(Default)]
pub struct Named(Mutex<BTreeMap<&'static str, u64>>);

impl Named {
    pub fn add(&self, name: &'static str) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()).entry(name).or_default() += 1;
    }

    pub fn all(&self) -> BTreeMap<&'static str, u64> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// The method of a request, for a log or a counter. Anyone can make one up,
/// and what they write goes into neither.
pub fn method(m: &axum::http::Method) -> &'static str {
    match m.as_str() {
        "GET" => "GET",
        "HEAD" => "HEAD",
        "POST" => "POST",
        "OPTIONS" => "OPTIONS",
        "PUT" => "PUT",
        "DELETE" => "DELETE",
        "PATCH" => "PATCH",
        _ => "other",
    }
}

/// How long a request was held (`waits`), which is not time it took.
#[derive(Clone, Default)]
pub struct Held(Arc<AtomicU64>);

impl Held {
    pub fn add(&self, d: Duration) {
        self.0.fetch_add(d.as_micros() as u64, Relaxed);
    }
}

/// Counts the request when it is dropped, however it ended.
struct Under<'a> {
    s: &'a AppState,
    method: &'static str,
    route: String,
    since: Instant,
    status: u16,
    held: Held,
}

impl Drop for Under<'_> {
    fn drop(&mut self) {
        self.s.requests.add(self.method, &self.route, self.status, self.since.elapsed().saturating_sub(Duration::from_micros(self.held.0.load(Relaxed))));
    }
}

/// Count a request under its route pattern. The time is until the answer
/// starts; a streamed body goes on after it.
pub async fn count(State(s): State<AppState>, req: Request, next: Next) -> Response {
    let route = crate::headers::log_name(req.extensions().get::<MatchedPath>().map(|p| p.as_str())).to_string();
    if route == "/api/v1/stats" || route == "/healthz" {
        return next.run(req).await;
    }
    let mut under = Under { s: &s, method: method(req.method()), route, since: Instant::now(), status: 0, held: Held::default() };
    let received = s.traffic.received.clone();
    let mut req = req;
    req.extensions_mut().insert(under.held.clone());
    let r = next.run(req.map(|b| Body::new(Counted(b, received)))).await;
    under.status = r.status().as_u16();
    if let Some(crate::error::Code(code)) = r.extensions().get()
        && matches!(under.status, 413 | 429 | 507)
    {
        s.limit_hits.add(code);
    }
    drop(under);
    let sent = s.traffic.sent.clone();
    r.map(|b| Body::new(Counted(b, sent)))
}

pub async fn get(State(s): State<AppState>) -> ApiResult<Json<Value>> {
    if !s.cfg.stats {
        return Err(ApiError::not_found("page"));
    }
    let all = s.requests.all();
    let requests: u64 = all.values().map(Route::calls).sum();
    let handler_secs: f64 = all.values().map(|r| r.took.as_secs_f64()).sum();
    let routes: serde_json::Map<String, Value> =
        all.iter().map(|((m, r), v)| (format!("{m} {r}"), json!({ "calls": v.calls(), "secs": v.took.as_secs_f64() }))).collect();
    let (kubo_calls, kubo_secs, kubo) = s.kubo.as_ref().map(|k| k.timings.json()).unwrap_or((0, 0.0, json!({})));
    let (reads, writes, deletes) = s.store.counters.get();
    Ok(Json(json!({
        "requests": requests, "handler_secs": handler_secs, "routes": routes,
        "kubo_calls": kubo_calls, "kubo_secs": kubo_secs, "kubo": kubo,
        "link_keys": s.link_keys.load(Relaxed),
        "bytes_in": s.traffic.received(), "bytes_out": s.traffic.sent(),
        "store_reads": reads, "store_writes": writes, "store_deletes": deletes,
    })))
}
