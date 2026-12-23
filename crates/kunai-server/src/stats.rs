//! Counters for measuring an instance: requests and handler time per
//! route, calls to Kubo and the time they took, block store operations,
//! bytes of request and answer bodies.
//! `GET /api/v1/stats` returns them, only with `KUNAI_STATS=true`: they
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
    fn json(&self) -> (u64, f64, Value) {
        let m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let by: serde_json::Map<String, Value> =
            m.iter().map(|(k, (n, d))| (k.clone(), json!({ "calls": n, "secs": d.as_secs_f64() }))).collect();
        (m.values().map(|v| v.0).sum(), m.values().map(|v| v.1.as_secs_f64()).sum(), Value::Object(by))
    }
}

/// Bytes of bodies received and sent, as they pass.
#[derive(Default)]
pub struct Traffic {
    received: Arc<AtomicU64>,
    sent: Arc<AtomicU64>,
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

/// Count a request under its route pattern. The time is until the answer
/// starts; a streamed body goes on after it.
pub async fn count(State(s): State<AppState>, req: Request, next: Next) -> Response {
    let route = req.extensions().get::<MatchedPath>().map(|p| format!("{} {}", req.method(), p.as_str()));
    let counted = route.filter(|r| !r.ends_with("/api/v1/stats") && !r.ends_with("/healthz"));
    // Bodies are only wrapped where somebody can read the counts.
    let bytes = s.cfg.stats && counted.is_some();
    let req = if bytes { req.map(|b| Body::new(Counted(b, s.traffic.received.clone()))) } else { req };
    let t = Instant::now();
    let r = next.run(req).await;
    if let Some(route) = counted {
        s.requests.add(&route, t.elapsed());
    }
    if bytes { r.map(|b| Body::new(Counted(b, s.traffic.sent.clone()))) } else { r }
}

pub async fn get(State(s): State<AppState>) -> ApiResult<Json<Value>> {
    if !s.cfg.stats {
        return Err(ApiError::not_found("page"));
    }
    let (requests, handler_secs, routes) = s.requests.json();
    let (kubo_calls, kubo_secs, kubo) = s.kubo.as_ref().map(|k| k.timings.json()).unwrap_or((0, 0.0, json!({})));
    let (reads, writes, deletes) = s.store.counters.get();
    Ok(Json(json!({
        "requests": requests, "handler_secs": handler_secs, "routes": routes,
        "kubo_calls": kubo_calls, "kubo_secs": kubo_secs, "kubo": kubo,
        "bytes_in": s.traffic.received.load(Relaxed), "bytes_out": s.traffic.sent.load(Relaxed),
        "store_reads": reads, "store_writes": writes, "store_deletes": deletes,
    })))
}
