//! Milestone 2: measure IPNS from outside, as kunai would use it.
//!
//! `setup` creates throwaway public pins and publishes them through a local
//! Kubo node. `run` keeps them alive exactly as kunai-server does (re-put
//! every 12 hours), publishes a new version now and then, and probes each
//! pin through public gateways, delegated routing and optionally a second
//! Kubo node. Every probe is a CSV row. `summary` turns the CSV into
//! success rate, freshness, latency and update-propagation numbers.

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
    },
    /// Summarize a CSV produced by `run`.
    Summary {
        #[arg(long, default_value = "ipns-measure.csv")]
        csv: String,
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

fn publish_version(k: &Kubo, seed: &Seed, e: &mut PinEntry, offline: bool) -> Result<()> {
    let pin = PinId::parse(&e.pin)?;
    let prev = (e.seq > 0).then(|| PinState {
        pin,
        seq: e.seq,
        head_record: kunai_core::cids::parse(&e.head_record).unwrap(),
        version: kunai_core::cids::parse(&e.version).unwrap(),
        latest_n: e.latest_n,
        private: false,
        generation: None,
    });
    let text = format!("ipns measurement pin {}, version {}, {}\n", e.index, e.latest_n + 1, now());
    let d = Draft { text: text.as_bytes(), meta: meta_for("text", None), private: false };
    let p = prepare_publish(seed, e.index, prev.as_ref(), &d, now())?;
    k.put_body(&p.body, &pin, offline)?;
    e.seq = p.seq;
    e.latest_n = p.n;
    e.version = p.version_cid.to_string();
    e.head_record = p.head_cid.to_string();
    e.ipns_hex = hex(&p.body.ipns);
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
        Err(e) => Probe { ok: false, seq: None, err: if e.is_timeout() { "timeout".into() } else { e.to_string() } },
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

#[allow(clippy::too_many_arguments)]
fn run(
    kubo: &str, state_path: &str, csv: &str, interval: u64, republish: u64, update: u64, duration: u64,
    gateways: &[String], delegated: &[String], resolver: Option<&str>, timeout: u64, offline: bool,
) -> Result<()> {
    let k = Kubo::new(kubo);
    let mut st: State = serde_json::from_str(&std::fs::read_to_string(state_path).context("run setup first")?)?;
    let seed = Seed::from_text(&st.seed)?;
    let http = Client::builder().timeout(Duration::from_secs(timeout)).build()?;
    let resolver = resolver.map(Kubo::new);
    let new_file = !std::path::Path::new(csv).exists();
    let mut out = std::fs::OpenOptions::new().create(true).append(true).open(csv)?;
    if new_file {
        writeln!(out, "ts,pin,target,ok,latency_ms,seq_seen,seq_expected,error")?;
    }
    // Every head CID this run has published, to map Kubo resolve paths to sequence numbers.
    let mut heads: BTreeMap<String, u64> = st.pins.iter().map(|p| (p.head_record.clone(), p.seq)).collect();
    let start = now();
    let (mut last_republish, mut last_update) = (start, start);
    while now() < start + duration {
        let t = now();
        if t >= last_update + update {
            for e in st.pins.iter_mut() {
                match publish_version(&k, &seed, e, offline) {
                    Ok(()) => writeln!(out, "{t},{},publish,1,0,{},{},", e.pin, e.seq, e.seq)?,
                    Err(err) => writeln!(out, "{t},{},publish,0,0,,{},{}", e.pin, e.seq, csv_escape(&err.to_string()))?,
                }
                heads.insert(e.head_record.clone(), e.seq);
            }
            save(state_path, &st)?;
            last_update = t;
            last_republish = t;
        } else if t >= last_republish + republish {
            for e in &st.pins {
                let ok = k.ipns_put(&PinId::parse(&e.pin)?, &unhex(&e.ipns_hex), offline).is_ok();
                writeln!(out, "{t},{},republish,{},0,{},{},", e.pin, ok as u8, e.seq, e.seq)?;
            }
            last_republish = t;
        }
        for e in &st.pins {
            let pin = PinId::parse(&e.pin)?;
            let mut targets: Vec<(String, Box<dyn Fn() -> Probe>)> = Vec::new();
            for g in gateways {
                let url = format!("{}/ipns/{pin}?format=ipns-record", g.trim_end_matches('/'));
                let http = http.clone();
                targets.push((format!("gateway:{g}"), Box::new(move || probe_record(&http, &url, &pin))));
            }
            for d in delegated {
                let url = format!("{}/routing/v1/ipns/{pin}", d.trim_end_matches('/'));
                let http = http.clone();
                targets.push((format!("delegated:{d}"), Box::new(move || probe_record(&http, &url, &pin))));
            }
            if let Some(r) = &resolver {
                let heads = heads.clone();
                targets.push((format!("kubo:{}", r.url), Box::new(move || probe_kubo(r, &pin, &heads))));
            }
            for (name, f) in targets {
                let t0 = Instant::now();
                let p = f();
                let ms = t0.elapsed().as_millis();
                writeln!(
                    out,
                    "{},{},{},{},{ms},{},{},{}",
                    now(), e.pin, csv_escape(&name), p.ok as u8,
                    p.seq.map(|s| s.to_string()).unwrap_or_default(), e.seq, csv_escape(&p.err)
                )?;
            }
        }
        out.flush()?;
        let next = t + interval;
        while now() < next && now() < start + duration {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    Ok(())
}

fn pct(sorted: &[u64], p: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    sorted[((sorted.len() as f64 - 1.0) * p).round() as usize]
}

fn summary(csv: &str) -> Result<()> {
    let text = std::fs::read_to_string(csv)?;
    struct Row { ts: u64, pin: String, target: String, ok: bool, ms: u64, seen: Option<u64>, expected: u64 }
    let rows: Vec<Row> = text.lines().skip(1).filter_map(|l| {
        let f: Vec<&str> = l.splitn(8, ',').collect();
        (f.len() >= 7).then(|| Row {
            ts: f[0].parse().unwrap_or(0), pin: f[1].into(), target: f[2].into(), ok: f[3] == "1",
            ms: f[4].parse().unwrap_or(0), seen: f[5].parse().ok(), expected: f[6].parse().unwrap_or(0),
        })
    }).collect();
    if rows.is_empty() {
        bail!("no rows in {csv}");
    }
    let span = rows.last().unwrap().ts.saturating_sub(rows[0].ts);
    println!("{} rows over {:.1} hours\n", rows.len(), span as f64 / 3600.0);
    println!("{:<48} {:>7} {:>9} {:>8} {:>8} {:>8} {:>8}", "target", "probes", "resolved", "fresh", "p50 ms", "p90 ms", "p99 ms");
    let mut targets: BTreeMap<&str, Vec<&Row>> = BTreeMap::new();
    for r in &rows {
        if r.target != "publish" && r.target != "republish" {
            targets.entry(&r.target).or_default().push(r);
        }
    }
    for (t, rs) in &targets {
        let ok: Vec<&&Row> = rs.iter().filter(|r| r.ok).collect();
        let fresh = ok.iter().filter(|r| r.seen == Some(r.expected)).count();
        let mut lat: Vec<u64> = ok.iter().map(|r| r.ms).collect();
        lat.sort();
        println!(
            "{:<48} {:>7} {:>8.1}% {:>7.1}% {:>8} {:>8} {:>8}",
            t, rs.len(), 100.0 * ok.len() as f64 / rs.len() as f64, 100.0 * fresh as f64 / rs.len() as f64,
            pct(&lat, 0.5), pct(&lat, 0.9), pct(&lat, 0.99)
        );
    }
    // Update propagation: time from a publish until each target first reports that sequence.
    println!("\nupdate propagation (publish -> first probe that sees the new sequence)");
    let publishes: Vec<&Row> = rows.iter().filter(|r| r.target == "publish" && r.ok).collect();
    for (t, rs) in &targets {
        let mut delays = Vec::new();
        let mut never = 0;
        for p in &publishes {
            match rs.iter().find(|r| r.pin == p.pin && r.ts >= p.ts && r.seen.is_some_and(|s| s >= p.expected)) {
                Some(r) => delays.push(r.ts - p.ts),
                None => never += 1,
            }
        }
        delays.sort();
        println!(
            "{:<48} updates {:>4}  seen {:>4}  never {:>4}  p50 {:>6}s  p90 {:>6}s  max {:>6}s",
            t, publishes.len(), delays.len(), never, pct(&delays, 0.5), pct(&delays, 0.9), delays.last().copied().unwrap_or(0)
        );
    }
    let failed: usize = rows.iter().filter(|r| r.target == "republish" && !r.ok).count();
    println!("\nfailed republishes: {failed}");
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
                let mut e = PinEntry { index, pin, seq: 0, latest_n: 0, version: String::new(), head_record: String::new(), ipns_hex: String::new() };
                publish_version(&k, &seed, &mut e, offline)?;
                println!("published {}", e.pin);
                st.pins.push(e);
            }
            save(&state, &st)?;
            println!("state written to {state} (contains a throwaway seed)");
            Ok(())
        }
        Cmd::Run { kubo, state, csv, interval, republish, update, duration, gateways, delegated, resolver_kubo, timeout, offline } => run(
            &kubo, &state, &csv, interval, republish, update, duration, &gateways, &delegated, resolver_kubo.as_deref(), timeout, offline,
        ),
        Cmd::Summary { csv } => summary(&csv),
    }
}
