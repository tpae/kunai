//! `/metrics` at the operator's address, in the text form that Prometheus
//! reads. Labels are route patterns, statuses and words from this code: no
//! path, pin, key or address of anybody is ever one.

use crate::state::AppState;
use crate::stats::BUCKETS;
use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use std::fmt::Write;
use std::sync::atomic::Ordering::Relaxed;

/// The errors of a limit, all shown from the start: a counter that appears
/// with its first hit shows no increase.
const LIMITS: [&str; 8] = ["rate_limited", "too_many_waits", "byte_budget", "upload_budget", "too_large", "unclaimed_limit", "unclaimed_full", "instance_full"];

struct Page(String);

impl Page {
    fn family(&mut self, name: &str, kind: &str, help: &str) {
        let _ = writeln!(self.0, "# HELP {name} {help}\n# TYPE {name} {kind}");
    }
    fn line(&mut self, name: &str, labels: &[(&str, &str)], v: impl std::fmt::Display) {
        let l: Vec<String> = labels.iter().map(|(k, v)| format!("{k}=\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n"))).collect();
        let _ = match l.is_empty() {
            true => writeln!(self.0, "{name} {v}"),
            false => writeln!(self.0, "{name}{{{}}} {v}", l.join(",")),
        };
    }
    fn one(&mut self, name: &str, kind: &str, help: &str, v: impl std::fmt::Display) {
        self.family(name, kind, help);
        self.line(name, &[], v);
    }
}

/// What this process has in memory, in bytes.
fn resident() -> Option<u64> {
    let t = std::fs::read_to_string("/proc/self/status").ok()?;
    let kib: u64 = t.lines().find_map(|l| l.strip_prefix("VmRSS:"))?.split_whitespace().next()?.parse().ok()?;
    Some(kib * 1024)
}

pub async fn get(State(s): State<AppState>) -> Response {
    let mut p = Page(String::new());
    let (store, index) = crate::operator::up(&s).await;
    let up = store && index;
    let (disk, room) = crate::api::disk_status(&s);
    p.one("kunai_up", "gauge", "1 while the index and the block store both work.", u8::from(up));
    p.one("kunai_accepting_pins", "gauge", "1 while new pins are taken: the disk is below its high-water mark.", u8::from(up && room));
    p.one(
        "kunai_store_answers",
        "gauge",
        "0 while the block store fails every request, and those that need it are refused at once.",
        u8::from(s.store.answers()),
    );
    if let Some(d) = disk {
        p.one("kunai_disk_used_ratio", "gauge", "How full the disk of KUNAI_DATA is.", d / 100.0);
    }
    if let Some(m) = resident() {
        p.one("kunai_resident_memory_bytes", "gauge", "Memory of this process.", m);
    }

    let all = s.requests.all();
    p.family("kunai_requests_total", "counter", "Requests by route and status. Status 0: it ended before there was an answer.");
    for ((m, r), v) in &all {
        for (st, n) in &v.by_status {
            p.line("kunai_requests_total", &[("method", m), ("route", r), ("status", &st.to_string())], n);
        }
    }
    p.family("kunai_request_seconds", "histogram", "Time until the answer began.");
    for ((m, r), v) in &all {
        let mut sum = 0;
        for (b, n) in BUCKETS.iter().zip(v.within) {
            sum += n;
            p.line("kunai_request_seconds_bucket", &[("method", m), ("route", r), ("le", &b.to_string())], sum);
        }
        p.line("kunai_request_seconds_bucket", &[("method", m), ("route", r), ("le", "+Inf")], v.calls());
        p.line("kunai_request_seconds_sum", &[("method", m), ("route", r)], v.took.as_secs_f64());
        p.line("kunai_request_seconds_count", &[("method", m), ("route", r)], v.calls());
    }
    p.one("kunai_received_bytes_total", "counter", "Bytes of request bodies read.", s.traffic.received());
    p.one("kunai_sent_bytes_total", "counter", "Bytes of answer bodies sent.", s.traffic.sent());
    p.one("kunai_connections", "gauge", "Connections open now.", s.connections.load(Relaxed));
    p.one(
        "kunai_connections_refused_total",
        "counter",
        "Connections closed at once: too many in all, or from one address.",
        s.connections_refused.load(Relaxed),
    );
    p.one("kunai_panics_total", "counter", "Panics. Each is a bug.", crate::guard::PANICS.load(Relaxed));

    let mut hits = s.limit_hits.all();
    for l in LIMITS {
        hits.entry(l).or_default();
    }
    p.family("kunai_limit_hits_total", "counter", "Requests refused with 413, 429 or 507, by the code of the error.");
    for (l, n) in hits {
        p.line("kunai_limit_hits_total", &[("limit", l)], n);
    }

    p.one("kunai_waits", "gauge", "Requests held now until what a share link shows has changed.", s.waits.now());
    let ended = s.waits.ended.all();
    p.family("kunai_waits_total", "counter", "Held requests that ended, by how. Refused: there were too many, and it was not held.");
    for r in crate::waits::RESULTS {
        p.line("kunai_waits_total", &[("result", r)], ended.get(r).copied().unwrap_or(0));
    }
    p.one("kunai_link_keys_total", "counter", "Keys unwrapped to answer a request for a share link.", s.link_keys.load(Relaxed));

    let (reads, writes, deletes) = s.store.counters.get();
    p.family("kunai_store_operations_total", "counter", "Blocks read from the store, written and deleted.");
    for (op, n) in [("read", reads), ("write", writes), ("delete", deletes)] {
        p.line("kunai_store_operations_total", &[("op", op)], n);
    }
    let errors = s.store.counters.errors.all();
    p.family("kunai_store_errors_total", "counter", "Operations that the block store failed.");
    for op in crate::store::OPERATIONS {
        p.line("kunai_store_errors_total", &[("op", op)], errors.get(op).copied().unwrap_or(0));
    }

    let (commits, flushes) = s.db.commits();
    p.one("kunai_index_commits_total", "counter", "Writes to the index.", commits);
    p.one("kunai_index_flushes_total", "counter", "Flushes that brought them to the disk; one can serve many.", flushes);
    match s.store.packs_waiting() {
        Ok((n, oldest)) => {
            p.one("kunai_packs", "gauge", "Objects in the store that hold many small blocks.", n);
            p.one("kunai_packs_oldest_seconds", "gauge", "How long the oldest removed block has been in one; it is out within an hour.", oldest);
        }
        Err(e) => tracing::warn!("metrics: {e}"),
    }

    if s.cfg.canary_secs > 0 {
        let c = &s.canary;
        p.family("kunai_canary_runs_total", "counter", "Runs of the canary, by result.");
        p.line("kunai_canary_runs_total", &[("result", "ok")], c.ok.load(Relaxed));
        p.line("kunai_canary_runs_total", &[("result", "failed")], c.failed.load(Relaxed));
        p.one("kunai_canary_ok_timestamp_seconds", "gauge", "When all its steps last worked; 0 if not since the start.", c.well_at.load(Relaxed));
        if let Some(r) = c.last() {
            p.family("kunai_canary_step_ok", "gauge", "0 for the step that failed in the last run. Steps after it were not tried.");
            for (step, _) in &r.took {
                p.line("kunai_canary_step_ok", &[("step", step)], u8::from(r.failed.as_ref().is_none_or(|f| f.0 != *step)));
            }
            p.family("kunai_canary_step_seconds", "gauge", "How long each step took in the last run.");
            for (step, t) in &r.took {
                p.line("kunai_canary_step_seconds", &[("step", step)], t);
            }
        }
    }
    if s.cfg.work_bits > 0 {
        p.family("kunai_work_total", "counter", "Writes that need proof of work, by whether they came with it.");
        p.line("kunai_work_total", &[("result", "done")], s.work.done.load(Relaxed));
        p.line("kunai_work_total", &[("result", "asked")], s.work.asked.load(Relaxed));
    }
    if s.cfg.sample_blocks > 0 {
        let wrong = s.sample.wrong.lock().unwrap_or_else(|e| e.into_inner()).len();
        p.one("kunai_sample_disagreements", "gauge", "Blocks and records that the index has and the store has not, or has otherwise.", wrong);
        p.one("kunai_sample_looked_at_total", "counter", "Blocks and records compared.", s.sample.looked_at.load(Relaxed));
        p.one("kunai_sample_timestamp_seconds", "gauge", "When a sample was last compared; 0 if not since the start.", s.sample.at.load(Relaxed));
    }

    if let Some(k) = &s.kubo {
        p.one("kunai_kubo_up", "gauge", "1 while Kubo answers.", u8::from(k.healthy().await));
        let calls = k.timings.all();
        p.family("kunai_kubo_calls_total", "counter", "Calls to Kubo, by RPC.");
        for (rpc, (n, _)) in &calls {
            p.line("kunai_kubo_calls_total", &[("rpc", rpc)], n);
        }
        p.family("kunai_kubo_seconds_total", "counter", "Time those calls took.");
        for (rpc, (_, t)) in &calls {
            p.line("kunai_kubo_seconds_total", &[("rpc", rpc)], t.as_secs_f64());
        }
    }
    if let Err(e) = of_index(&s, &mut p) {
        tracing::warn!("metrics: {e}");
    }
    ([(header::CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8")], p.0).into_response()
}

/// What the index knows.
fn of_index(s: &AppState, p: &mut Page) -> anyhow::Result<()> {
    let c = s.db.read();
    let count = |sql: &str| -> rusqlite::Result<i64> { c.prepare_cached(sql)?.query_row([], |r| r.get(0)) };
    p.family("kunai_queue_depth", "gauge", "Work that waits, by queue.");
    for (q, sql) in [
        ("kubo", "SELECT count(*) FROM kubo_queue"),
        ("purge", "SELECT count(*) FROM purge_queue"),
        ("release", "SELECT count(*) FROM gc_queue"),
        ("delete", "SELECT count(*) FROM gc_blocks"),
        ("reports", "SELECT count(DISTINCT lookup) FROM reports"),
    ] {
        p.line("kunai_queue_depth", &[("queue", q)], count(sql)?);
    }
    let t = crate::api::now() as i64;
    p.family("kunai_queue_oldest_seconds", "gauge", "How long the oldest entry has waited; 0 for an empty queue.");
    for (q, sql) in [("kubo", "SELECT created FROM kubo_queue ORDER BY id LIMIT 1"), ("purge", "SELECT min(created) FROM purge_queue")] {
        let at: Option<i64> = c.prepare_cached(sql)?.query_map([], |r| r.get(0))?.next().transpose()?.flatten();
        p.line("kunai_queue_oldest_seconds", &[("queue", q)], at.map_or(0, |a| (t - a).max(0)));
    }
    let mut by = std::collections::BTreeMap::from([("owner".to_string(), 0i64), ("operator".into(), 0), ("lifetime".into(), 0)]);
    let mut st = c.prepare_cached("SELECT by, count(*) FROM removals GROUP BY by")?;
    for r in st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))? {
        let (who, n) = r?;
        by.insert(who, n);
    }
    p.family("kunai_removals", "gauge", "Entries in the log of removals, by who removed.");
    for (who, n) in by {
        p.line("kunai_removals", &[("by", &who)], n);
    }
    let (pins, bytes): (i64, i64) = c.prepare_cached("SELECT pins, bytes FROM unclaimed")?.query_row([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    p.one("kunai_unclaimed_pins", "gauge", "Pins that belong to no account.", pins);
    p.one("kunai_unclaimed_bytes", "gauge", "What they store.", bytes);
    drop(st);
    drop(c);
    let (oldest, never) = s.db.ipns_staleness(crate::api::now())?;
    p.one("kunai_ipns_oldest_seconds", "gauge", "Age of the stalest IPNS record on the network; it is dropped there after 48 hours.", oldest.unwrap_or(0));
    p.one("kunai_ipns_never_published", "gauge", "Pins whose IPNS record never reached Kubo.", never);
    Ok(())
}
