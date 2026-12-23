//! Counters for measuring an instance: requests and handler time per
//! route, calls to Kubo and the time they took, block store operations.
//! `GET /api/v1/stats` returns them, only with `KUNAI_STATS=true`: they
//! say how busy an instance is, which is nobody else's business. They hold
//! route patterns, never paths, pins or addresses.

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use axum::Json;
use axum::extract::{MatchedPath, Request, State};
use axum::middleware::Next;
use axum::response::Response;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Mutex;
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

/// Count a request under its route pattern. The time is until the answer
/// starts; a streamed body goes on after it.
pub async fn count(State(s): State<AppState>, req: Request, next: Next) -> Response {
    let route = req.extensions().get::<MatchedPath>().map(|p| format!("{} {}", req.method(), p.as_str()));
    let t = Instant::now();
    let r = next.run(req).await;
    if let Some(route) = route.filter(|r| !r.ends_with("/api/v1/stats") && !r.ends_with("/healthz")) {
        s.requests.add(&route, t.elapsed());
    }
    r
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
        "store_reads": reads, "store_writes": writes, "store_deletes": deletes,
    })))
}
