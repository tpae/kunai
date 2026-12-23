//! What only the operator sees, on an address of its own
//! (`KUNAI_OPERATOR_BIND`, D231): the detail of `/healthz`. It asks for no
//! password, so it must listen where only the operator can reach it.

use crate::api::{disk_status, now};
use crate::state::AppState;
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub fn router(s: AppState) -> axum::Router {
    axum::Router::new().route("/healthz", get(healthz)).with_state(s)
}

/// Whether kunai can serve and accept writes. Kubo works behind it: without
/// it everything is still served and every write is accepted (D129).
async fn up(s: &AppState) -> (bool, bool) {
    (s.store.healthy().await, s.db.writable())
}

pub async fn healthz(State(s): State<AppState>) -> Response {
    let kubo = match &s.kubo {
        None => "disabled",
        Some(k) if k.healthy().await => "ok",
        Some(_) => "down",
    };
    let word = |ok: bool| if ok { "ok" } else { "down" };
    let (store, index) = up(&s).await;
    let ok = store && index;
    let mut degraded = vec![];
    if kubo == "down" {
        degraded.push("kubo");
    }
    // Republishing: the last full cycle, and the stalest record (seconds
    // since its last successful put, or since it was received if never).
    let last: Value = s.db.meta("republish_last_cycle").ok().flatten().and_then(|m| serde_json::from_str(&m).ok()).unwrap_or(Value::Null);
    let (oldest, never) = s.db.ipns_staleness(now()).unwrap_or((None, 0));
    let ipns = json!({
        "last_cycle_secs": last["secs"],
        "last_cycle_finished": last["finished"],
        "last_cycle_ok": last["ok"],
        "last_cycle_failed": last["failed"],
        "last_cycle_over_budget": last["over_budget"],
        "oldest_unpublished_secs": oldest,
        "never_published": never,
    });
    let (used, accepting) = disk_status(&s);
    let disk = json!({ "used_pct": used, "high_water_pct": s.cfg.disk_high_water_pct, "accepting_new_pins": accepting });
    if !accepting {
        degraded.push("disk");
    }
    let purge = crate::purge::status(&s).unwrap_or_default();
    // A purge takes a second: one that is older has failed before.
    if purge["failed_before"].as_u64().unwrap_or(0) > 0 {
        degraded.push("purge");
    }
    let status = if !ok {
        "down"
    } else if degraded.is_empty() {
        "ok"
    } else {
        "degraded"
    };
    let queue = crate::kubo_queue::status(&s).unwrap_or_default();
    let body = json!({
        "ok": ok, "status": status, "degraded": degraded, "index": word(index), "kubo": kubo, "kubo_queue": queue,
        "purge_queue": purge, "blockstore": word(store), "ipns": ipns, "disk": disk,
    });
    (if ok { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE }, Json(body)).into_response()
}

/// How long the public answer is kept: it costs a write lock and a request
/// to the store, and anyone may ask.
const KEEP: Duration = Duration::from_secs(1);

/// The public `/healthz`: whether the instance is up and accepts pins, and
/// nothing about why not.
pub async fn public_healthz(State(s): State<AppState>) -> Response {
    let mut kept = s.health.lock().await;
    let (ok, accepting) = match *kept {
        Some((at, ok, accepting)) if at.elapsed() < KEEP => (ok, accepting),
        _ => {
            let (store, index) = up(&s).await;
            let ok = store && index;
            let accepting = ok && disk_status(&s).1;
            *kept = Some((Instant::now(), ok, accepting));
            (ok, accepting)
        }
    };
    let status = if ok { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE };
    (status, Json(json!({ "up": ok, "accepting_pins": accepting }))).into_response()
}
