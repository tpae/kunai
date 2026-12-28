//! Milestone 2: measure IPNS from outside, as kunai would use it.
//!
//! `setup` creates throwaway pins and publishes them through a local
//! Kubo node. `run` keeps them alive exactly as kunai-server does (re-put
//! every 12 hours), publishes a new version now and then, and probes each
//! pin through public gateways, delegated routing and optionally a second
//! Kubo node. Targets are probed in parallel, each target's pins in turn. After each update the pins
//! are probed again at short offsets (`--followups`), so propagation is timed
//! to within seconds rather than to the round interval. Every probe is a CSV
//! row. `summary` turns the CSV into success rate, freshness, latency and
//! update-propagation numbers (`--json` for machine-readable output).

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use kunai_core::build::{Draft, prepare_publish};
use kunai_core::keys::Seed;
use kunai_core::lang::meta_for;
use kunai_core::pinid::PinId;
use kunai_core::verify::{self, PinState};
use kunai_tools::Kubo;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create test pins and publish them through the local Kubo node.
    Setup {
        #[arg(long, default_value = "http://127.0.0.1:5001")]
        kubo: String,
        #[arg(long, default_value_t = 5)]
        pins: u64,
        #[arg(long, default_value = "ipns-measure.json")]
        state: String,
        #[arg(long)]
        offline: bool,
    },
    /// Republish, update and probe until the duration is over.
    Run {
        #[arg(long, default_value = "http://127.0.0.1:5001")]
        kubo: String,
        #[arg(long, default_value = "ipns-measure.json")]
        state: String,
        #[arg(long, default_value = "ipns-measure.csv")]
        csv: String,
        /// Seconds between probe rounds.
        #[arg(long, default_value_t = 900)]
        interval: u64,
        /// Seconds between re-puts of the same signed record (kunai: 12 h).
        #[arg(long, default_value_t = 43_200)]
        republish: u64,
        /// Seconds between new versions of each pin, to measure propagation.
        #[arg(long, default_value_t = 86_400)]
        update: u64,
        /// Total run time in seconds (default one week).
        #[arg(long, default_value_t = 604_800)]
        duration: u64,
        /// Gateways probed with `?format=ipns-record`.
        #[arg(long = "gateway", default_values_t = ["https://ipfs.io".to_string(), "https://dweb.link".to_string(), "https://trustless-gateway.link".to_string()])]
        gateways: Vec<String>,
        /// Delegated routing endpoints (`/routing/v1/ipns/<name>`).
        #[arg(long = "delegated", default_values_t = ["https://delegated-ipfs.dev".to_string()])]
        delegated: Vec<String>,
        /// RPC of a second Kubo node, ideally on another network, probed with `name/resolve --nocache`.
        #[arg(long)]
        resolver_kubo: Option<String>,
        /// Per-probe timeout in seconds.
        #[arg(long, default_value_t = 60)]
        timeout: u64,
        #[arg(long)]
        offline: bool,
        /// Seconds after each update at which to probe again, to time propagation.
        #[arg(long, value_delimiter = ',', default_value = "10,30,60,120,300,600,1800")]
        followups: Vec<u64>,
    },
    /// Summarize a CSV produced by `run`.
    Summary {
        #[arg(long, default_value = "ipns-measure.csv")]
        csv: String,
        /// Print JSON instead of a table.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Serialize, Deserialize, Clone)]
struct PinEntry {
    index: u64,
    pin: String,
    seq: u64,
    latest_n: u64,
    version: String,
    head_record: String,
    ipns_hex: String,
    /// The latest version record, hex (the next version's commit parent).
    #[serde(default)]
    version_hex: String,
    head_hex: String,
}

#[derive(Serialize, Deserialize)]
struct State {
    seed: String,
    pins: Vec<PinEntry>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn unhex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

fn head(e: &PinEntry) -> kunai_core::records::HeadRecord {
    kunai_core::records::Signed::read(&unhex(&e.head_hex)).expect("state file has the head record")
}

fn publish_version(k: &Kubo, seed: &Seed, e: &mut PinEntry, offline: bool) -> Result<()> {
    let pin = PinId::parse(&e.pin)?;
    let prev = (e.seq > 0).then(|| PinState {
        pin,
        seq: e.seq,
        head_record: kunai_core::cids::parse(&e.head_record).unwrap(),
        version: kunai_core::cids::parse(&e.version).unwrap(),
        latest_n: e.latest_n,
        record: kunai_core::records::from_cbor_strict(&unhex(&e.version_hex)).expect("state file has the version record"),
        schema: head(e).schema,
        names: head(e).names,
    });
    let text = format!("ipns measurement pin {}, version {}, {}\n", e.index, e.latest_n + 1, now());
    let d = Draft { text: text.as_bytes(), meta: meta_for("text", None), findings: vec![] };
    let p = prepare_publish(seed, e.index, prev.as_ref(), &d, now())?;
    k.put_body(&p.body, &pin, offline)?;
    e.seq = p.seq;
    e.latest_n = p.n;
    e.version = p.version_cid.to_string();
    e.head_record = p.head_cid.to_string();
    e.ipns_hex = hex(&p.body.ipns);
    e.version_hex = hex(&p.body.version);
    e.head_hex = hex(&p.body.head);
    Ok(())
}

fn save(path: &str, s: &State) -> Result<()> {
    std::fs::write(path, serde_json::to_string_pretty(s)?)?;
    Ok(())
}

struct Probe {
    ok: bool,
    seq: Option<u64>,
    err: String,
}

fn probe_record(http: &Client, url: &str, pin: &PinId) -> Probe {
    let res = http.get(url).header("Accept", "application/vnd.ipfs.ipns-record").send();
    match res {
        Ok(r) if r.status().is_success() => match r.bytes() {
            Ok(b) => match verify::verify_ipns(pin, &b, now()) {
                Ok(info) => Probe { ok: true, seq: Some(info.sequence), err: String::new() },
                Err(e) => Probe { ok: false, seq: None, err: format!("invalid record: {e}") },
            },
            Err(e) => Probe { ok: false, seq: None, err: e.to_string() },
        },
        Ok(r) => Probe { ok: false, seq: None, err: format!("http {}", r.status().as_u16()) },
        Err(e) => Probe { ok: false, seq: None, err: request_error(e) },
    }
}

/// An error category without the URL, so the summary groups like with like.
fn request_error(e: reqwest::Error) -> String {
    if e.is_timeout() {
        "timeout".into()
    } else if e.is_connect() {
        "connect failed".into()
    } else {
        let e = e.without_url();
        let mut s = e.to_string();
        let mut src = std::error::Error::source(&e);
        while let Some(c) = src {
            s = format!("{s}: {c}");
            src = c.source();
        }
        s
    }
}

fn probe_kubo(k: &Kubo, pin: &PinId, heads: &BTreeMap<String, u64>) -> Probe {
    match k.post("name/resolve", &[("arg", &pin.to_string()), ("nocache", "true")]) {
        Ok(b) => {
            let v: serde_json::Value = serde_json::from_slice(&b).unwrap_or_default();
            let path = v["Path"].as_str().unwrap_or("");
            let seq = path.strip_prefix("/ipfs/").and_then(|c| heads.get(c)).copied();
            Probe { ok: true, seq, err: if seq.is_none() { format!("unknown head {path}") } else { String::new() } }
        }
        Err(e) => Probe { ok: false, seq: None, err: e.to_string() },
    }
}

fn csv_escape(s: &str) -> String {
    s.replace([',', '\n', '\r'], " ")
}

/// Where a pin is probed from.
enum Target {
    /// A trustless gateway: `<base>/ipns/<pin>?format=ipns-record`.
    Gateway(String),
    /// Delegated routing: `<base>/routing/v1/ipns/<pin>`.
    Delegated(String),
    /// A second Kubo node: `name/resolve --nocache`.
    Kubo(Kubo),
}

impl Target {
    fn name(&self) -> String {
        match self {
            Target::Gateway(g) => format!("gateway:{g}"),
            Target::Delegated(d) => format!("delegated:{d}"),
            Target::Kubo(k) => format!("kubo:{}", k.url),
        }
    }
    fn probe(&self, http: &Client, pin: &PinId, heads: &BTreeMap<String, u64>) -> Probe {
        match self {
            Target::Gateway(g) => probe_record(http, &format!("{}/ipns/{pin}?format=ipns-record", g.trim_end_matches('/')), pin),
            Target::Delegated(d) => probe_record(http, &format!("{}/routing/v1/ipns/{pin}", d.trim_end_matches('/')), pin),
            Target::Kubo(k) => probe_kubo(k, pin, heads),
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64
}

/// One CSV row. `kind` is `probe` (regular round), `followup` (shortly after
/// an update, to time propagation), `publish` or `republish`.
#[expect(clippy::too_many_arguments, reason = "one row, or the options of one run")]
fn row(out: &mut impl Write, ts: u64, pin: &str, target: &str, kind: &str, ok: bool, ms: u64, seen: Option<u64>, expected: u64, err: &str) -> Result<()> {
    writeln!(
        out,
        "{ts},{pin},{},{kind},{},{ms},{},{expected},{}",
        csv_escape(target),
        ok as u8,
        seen.map(|s| s.to_string()).unwrap_or_default(),
        csv_escape(err)
    )?;
    Ok(())
}

/// Probe every (pin, target) pair in parallel and write one row each.
/// Returns the pairs (pin index, target index) whose probe saw `seq_expected`.
fn probe_all(
    out: &mut impl Write,
    http: &Client,
    st: &State,
    targets: &[Target],
    heads: &BTreeMap<String, u64>,
    only: Option<&std::collections::BTreeSet<(usize, usize)>>,
    kind: &str,
) -> Result<Vec<(usize, usize)>> {
    let pairs: Vec<(usize, usize)> =
        (0..st.pins.len()).flat_map(|p| (0..targets.len()).map(move |t| (p, t))).filter(|pt| only.is_none_or(|o| o.contains(pt))).collect();
    // Targets in parallel; within one target, pins one after another, so a
    // public gateway never sees a burst from us (a 429 would read as an IPNS
    // failure).
    let results: Vec<((usize, usize), u64, u64, Probe)> = std::thread::scope(|sc| {
        let hs: Vec<_> = (0..targets.len())
            .map(|t| {
                let mine: Vec<usize> = pairs.iter().filter(|pt| pt.1 == t).map(|pt| pt.0).collect();
                sc.spawn(move || {
                    mine.into_iter()
                        .map(|p| {
                            let pin = PinId::parse(&st.pins[p].pin).expect("pin id from state");
                            let t0 = Instant::now();
                            let r = targets[t].probe(http, &pin, heads);
                            ((p, t), now_ms(), t0.elapsed().as_millis() as u64, r)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        hs.into_iter().flat_map(|h| h.join().expect("probe thread")).collect()
    });
    let mut fresh = Vec::new();
    for ((p, t), ts, ms, r) in results {
        let e = &st.pins[p];
        if r.seq.is_some_and(|s| s >= e.seq) {
            fresh.push((p, t));
        }
        row(out, ts, &e.pin, &targets[t].name(), kind, r.ok, ms, r.seq, e.seq, &r.err)?;
    }
    Ok(fresh)
}

fn sleep_until_ms(t: u64) {
    while now_ms() < t {
        std::thread::sleep(Duration::from_millis((t - now_ms()).min(1000)));
    }
}

#[expect(clippy::too_many_arguments, reason = "one row, or the options of one run")]
fn run(
    kubo: &str,
    state_path: &str,
    csv: &str,
    interval: u64,
    republish: u64,
    update: u64,
    duration: u64,
    gateways: &[String],
    delegated: &[String],
    resolver: Option<&str>,
    timeout: u64,
    offline: bool,
    followups: &[u64],
) -> Result<()> {
    let k = Kubo::new(kubo);
    let mut st: State = serde_json::from_str(&std::fs::read_to_string(state_path).context("run setup first")?)?;
    let seed = Seed::from_text(&st.seed)?;
    let http = Client::builder().timeout(Duration::from_secs(timeout)).build()?;
    let mut targets: Vec<Target> = gateways.iter().map(|g| Target::Gateway(g.clone())).collect();
    targets.extend(delegated.iter().map(|d| Target::Delegated(d.clone())));
    targets.extend(resolver.map(|r| Target::Kubo(Kubo::new(r))));
    let new_file = !std::path::Path::new(csv).exists();
    let mut out = std::fs::OpenOptions::new().create(true).append(true).open(csv)?;
    if new_file {
        writeln!(out, "ts_ms,pin,target,kind,ok,latency_ms,seq_seen,seq_expected,error")?;
    }
    // Every head CID this run has published, to map Kubo resolve paths to sequence numbers.
    let mut heads: BTreeMap<String, u64> = st.pins.iter().map(|p| (p.head_record.clone(), p.seq)).collect();
    let (start, end) = (now_ms(), now_ms() + duration * 1000);
    let (mut last_republish, mut last_update) = (start, start);
    // Regular rounds keep their own schedule, follow-ups included, so that
    // freshness is also measured while an update is still propagating.
    let mut next_round = start;
    let mut followup_at: std::collections::VecDeque<u64> = Default::default();
    let mut pending: std::collections::BTreeSet<(usize, usize)> = Default::default();
    while now_ms() < end {
        let t = now_ms();
        if t >= last_update + update * 1000 {
            for e in st.pins.iter_mut() {
                let ts = now_ms();
                match publish_version(&k, &seed, e, offline) {
                    Ok(()) => row(&mut out, ts, &e.pin, "publish", "publish", true, 0, Some(e.seq), e.seq, "")?,
                    Err(err) => row(&mut out, ts, &e.pin, "publish", "publish", false, 0, None, e.seq + 1, &err.to_string())?,
                }
                heads.insert(e.head_record.clone(), e.seq);
            }
            save(state_path, &st)?;
            out.flush()?;
            last_update = t;
            last_republish = t;
            // Follow-up probes at short offsets, only for pairs that have not
            // seen the new sequence yet. This is what times propagation; the
            // regular rounds are too far apart for it.
            pending = (0..st.pins.len()).flat_map(|p| (0..targets.len()).map(move |x| (p, x))).collect();
            followup_at = followups.iter().map(|o| t + o * 1000).collect();
        } else if t >= last_republish + republish * 1000 {
            for e in &st.pins {
                let r = k.ipns_put(&PinId::parse(&e.pin)?, &unhex(&e.ipns_hex), offline);
                let err = r.as_ref().err().map(|e| e.to_string()).unwrap_or_default();
                row(&mut out, now_ms(), &e.pin, "republish", "republish", r.is_ok(), 0, Some(e.seq), e.seq, &err)?;
            }
            last_republish = t;
        }
        if now_ms() >= next_round {
            probe_all(&mut out, &http, &st, &targets, &heads, None, "probe")?;
            next_round += interval * 1000;
            let mut skipped = 0;
            while next_round <= now_ms() {
                next_round += interval * 1000;
                skipped += 1;
            }
            if skipped > 0 {
                eprintln!("warning: skipped {skipped} probe round(s): the previous work overran the interval; use a longer --interval or shorter --timeout");
            }
        }
        if followup_at.front().is_some_and(|&f| f <= now_ms()) {
            // Offsets that were missed while a slow round ran collapse into one.
            while followup_at.front().is_some_and(|&f| f <= now_ms()) {
                followup_at.pop_front();
            }
            if !pending.is_empty() {
                for pt in probe_all(&mut out, &http, &st, &targets, &heads, Some(&pending), "followup")? {
                    pending.remove(&pt);
                }
            }
        }
        out.flush()?;
        let wake = [Some(next_round), followup_at.front().copied(), Some(last_update + update * 1000), Some(last_republish + republish * 1000), Some(end)]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(end);
        sleep_until_ms(wake);
    }
    Ok(())
}

fn pct(sorted: &[u64], p: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    sorted[((sorted.len() as f64 - 1.0) * p).round() as usize]
}

#[derive(Serialize, Default)]
struct TargetSummary {
    target: String,
    /// Regular probes only (follow-ups are excluded, they would bias these).
    probes: usize,
    resolved_pct: f64,
    /// Share of regular probes that returned the latest sequence.
    fresh_pct: f64,
    latency_p50_ms: u64,
    latency_p90_ms: u64,
    latency_p99_ms: u64,
    updates: usize,
    updates_seen: usize,
    updates_never_seen: usize,
    /// Time from publish to the first probe that saw it. An upper bound: the
    /// true time is between the previous probe and this one.
    propagation_p50_ms: u64,
    propagation_p90_ms: u64,
    propagation_max_ms: u64,
    errors: BTreeMap<String, usize>,
}

#[derive(Serialize)]
struct Summary {
    rows: usize,
    hours: f64,
    targets: Vec<TargetSummary>,
    publishes: usize,
    failed_publishes: usize,
    republishes: usize,
    failed_republishes: usize,
}

struct Row {
    ts: u64,
    pin: String,
    target: String,
    kind: String,
    ok: bool,
    ms: u64,
    seen: Option<u64>,
    expected: u64,
    err: String,
}

fn summarize(csv: &str) -> Result<Summary> {
    let text = std::fs::read_to_string(csv)?;
    let mut lines = text.lines();
    if lines.next() != Some("ts_ms,pin,target,kind,ok,latency_ms,seq_seen,seq_expected,error") {
        bail!("{csv} is not a CSV written by this version of kunai-ipns-measure");
    }
    let rows: Vec<Row> = lines
        .filter_map(|l| {
            let f: Vec<&str> = l.splitn(9, ',').collect();
            (f.len() == 9).then(|| Row {
                ts: f[0].parse().unwrap_or(0),
                pin: f[1].into(),
                target: f[2].into(),
                kind: f[3].into(),
                ok: f[4] == "1",
                ms: f[5].parse().unwrap_or(0),
                seen: f[6].parse().ok(),
                expected: f[7].parse().unwrap_or(0),
                err: f[8].into(),
            })
        })
        .collect();
    if rows.is_empty() {
        bail!("no rows in {csv}");
    }
    let span = rows.iter().map(|r| r.ts).max().unwrap() - rows.iter().map(|r| r.ts).min().unwrap();
    let mut by_target: BTreeMap<&str, Vec<&Row>> = BTreeMap::new();
    for r in rows.iter().filter(|r| r.kind == "probe" || r.kind == "followup") {
        by_target.entry(&r.target).or_default().push(r);
    }
    let publishes: Vec<&Row> = rows.iter().filter(|r| r.kind == "publish" && r.ok).collect();
    let mut targets = Vec::new();
    for (t, rs) in &by_target {
        let regular: Vec<&&Row> = rs.iter().filter(|r| r.kind == "probe").collect();
        let ok: Vec<&&&Row> = regular.iter().filter(|r| r.ok).collect();
        let fresh = ok.iter().filter(|r| r.seen == Some(r.expected)).count();
        let mut lat: Vec<u64> = ok.iter().map(|r| r.ms).collect();
        lat.sort();
        let mut errors = BTreeMap::new();
        for r in regular.iter().filter(|r| !r.ok) {
            *errors.entry(r.err.clone()).or_insert(0) += 1;
        }
        let mut delays = Vec::new();
        for p in &publishes {
            if let Some(r) = rs.iter().filter(|r| r.pin == p.pin && r.ts >= p.ts && r.seen.is_some_and(|s| s >= p.expected)).min_by_key(|r| r.ts) {
                delays.push(r.ts - p.ts);
            }
        }
        delays.sort();
        let n = regular.len().max(1) as f64;
        targets.push(TargetSummary {
            target: t.to_string(),
            probes: regular.len(),
            resolved_pct: 100.0 * ok.len() as f64 / n,
            fresh_pct: 100.0 * fresh as f64 / n,
            latency_p50_ms: pct(&lat, 0.5),
            latency_p90_ms: pct(&lat, 0.9),
            latency_p99_ms: pct(&lat, 0.99),
            updates: publishes.len(),
            updates_seen: delays.len(),
            updates_never_seen: publishes.len() - delays.len(),
            propagation_p50_ms: pct(&delays, 0.5),
            propagation_p90_ms: pct(&delays, 0.9),
            propagation_max_ms: delays.last().copied().unwrap_or(0),
            errors,
        });
    }
    let count = |kind: &str, ok: bool| rows.iter().filter(|r| r.kind == kind && r.ok == ok).count();
    Ok(Summary {
        rows: rows.len(),
        hours: span as f64 / 3_600_000.0,
        targets,
        publishes: count("publish", true) + count("publish", false),
        failed_publishes: count("publish", false),
        republishes: count("republish", true) + count("republish", false),
        failed_republishes: count("republish", false),
    })
}

fn summary(csv: &str, json: bool) -> Result<()> {
    let s = summarize(csv)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&s)?);
        return Ok(());
    }
    println!("{} rows over {:.1} hours\n", s.rows, s.hours);
    println!("{:<48} {:>7} {:>9} {:>8} {:>8} {:>8} {:>8}", "target", "probes", "resolved", "fresh", "p50 ms", "p90 ms", "p99 ms");
    for t in &s.targets {
        println!(
            "{:<48} {:>7} {:>8.1}% {:>7.1}% {:>8} {:>8} {:>8}",
            t.target, t.probes, t.resolved_pct, t.fresh_pct, t.latency_p50_ms, t.latency_p90_ms, t.latency_p99_ms
        );
    }
    println!("\nupdate propagation (publish -> first probe that sees it; an upper bound)");
    for t in &s.targets {
        println!(
            "{:<48} updates {:>4}  seen {:>4}  never {:>4}  p50 {:>8.1}s  p90 {:>8.1}s  max {:>8.1}s",
            t.target,
            t.updates,
            t.updates_seen,
            t.updates_never_seen,
            t.propagation_p50_ms as f64 / 1000.0,
            t.propagation_p90_ms as f64 / 1000.0,
            t.propagation_max_ms as f64 / 1000.0
        );
    }
    println!("\nerrors (regular probes)");
    for t in s.targets.iter().filter(|t| !t.errors.is_empty()) {
        for (e, n) in &t.errors {
            println!("{:<48} {n:>6}  {e}", t.target);
        }
    }
    println!("\npublishes: {} ({} failed)   republishes: {} ({} failed)", s.publishes, s.failed_publishes, s.republishes, s.failed_republishes);
    Ok(())
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Setup { kubo, pins, state, offline } => {
            let k = Kubo::new(&kubo);
            let seed = Seed::generate();
            let mut st = State { seed: seed.to_text(), pins: vec![] };
            for index in 0..pins {
                let pin = seed.pin_key(index).pin_id().to_string();
                let mut e = PinEntry {
                    index,
                    pin,
                    seq: 0,
                    latest_n: 0,
                    version: String::new(),
                    head_record: String::new(),
                    ipns_hex: String::new(),
                    version_hex: String::new(),
                    head_hex: String::new(),
                };
                publish_version(&k, &seed, &mut e, offline)?;
                println!("published {}", e.pin);
                st.pins.push(e);
            }
            save(&state, &st)?;
            println!("state written to {state} (contains a throwaway seed)");
            Ok(())
        }
        Cmd::Run { kubo, state, csv, interval, republish, update, duration, gateways, delegated, resolver_kubo, timeout, offline, followups } => {
            run(&kubo, &state, &csv, interval, republish, update, duration, &gateways, &delegated, resolver_kubo.as_deref(), timeout, offline, &followups)
        }
        Cmd::Summary { csv, json } => summary(&csv, json),
    }
}
