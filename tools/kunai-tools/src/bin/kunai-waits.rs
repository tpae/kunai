//! Held requests on one server: opens many that wait for the next version of a
//! link, publishes it, and measures what a hold costs the server in memory and
//! how long after the publish the last waiter gets its first byte.
//! scripts/waits-load.sh starts the server and runs this.

use anyhow::{Context, Result, ensure};
use clap::Parser;
use kunai_cli::Instance;
use kunai_cli::share::{self, Ask};
use kunai_core::grant::Token;
use kunai_core::keys::Seed;
use kunai_core::lang::meta_for;
use kunai_core::pinid::PinId;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

#[derive(Parser)]
struct Args {
    /// `http://127.0.0.1:<port>`; its operator address is on the next port.
    #[arg(long)]
    base: String,
    /// The server's process, on this machine.
    #[arg(long)]
    pid: u32,
    #[arg(long, default_value_t = 10_000)]
    holds: usize,
    /// Pins that the holds are spread over. One of them is published to.
    #[arg(long, default_value_t = 1)]
    pins: usize,
    /// `after` (`/after/<n>`), `tag` (If-None-Match and Prefer) or `lookup`
    /// (what `kunai wait` sends).
    #[arg(long, default_value = "after")]
    by: String,
    #[arg(long, default_value_t = 1000)]
    text: usize,
}

/// What the server's memory is, in KiB.
fn memory(pid: u32) -> Result<u64> {
    let t = std::fs::read_to_string(format!("/proc/{pid}/status"))?;
    let l = t.lines().find_map(|l| l.strip_prefix("VmRSS:")).context("no VmRSS")?;
    Ok(l.trim().trim_end_matches(" kB").parse()?)
}

/// The gauge of held requests.
fn held(base: &str) -> Result<usize> {
    let (host, port) = base.rsplit_once(':').context("a port")?;
    let t = reqwest::blocking::get(format!("{host}:{}/metrics", port.parse::<u16>()? + 1))?.text()?;
    Ok(t.lines().find_map(|l| l.strip_prefix("kunai_waits ")).context("no kunai_waits")?.parse::<f64>()? as usize)
}

struct Pin {
    pin: PinId,
    path: String,
    headers: String,
}

fn main() -> Result<()> {
    let a = Args::parse();
    let inst = Instance::new(&a.base);
    let seed = Seed::generate();
    let text = |n: usize| format!("{n}\n{}\n", "x".repeat(a.text));
    let mut pins = vec![];
    for n in 0..a.pins {
        let p = kunai_cli::publish_new(&inst, &seed, text(n).as_bytes(), meta_for("text", None), &[])?;
        let pin = PinId::parse(&p.pin)?;
        let link = share::create(&inst, &seed, &pin, &Ask::default())?.link;
        // Opened once, as by whoever then waits.
        let r = reqwest::blocking::get(&link)?;
        let tag = r.headers()["etag"].to_str()?.to_string();
        let at = link.strip_prefix(&a.base).context("another instance")?.to_string();
        let (path, headers) = match a.by.as_str() {
            "after" => (format!("{at}/after/1"), String::new()),
            "tag" => (at, format!("If-None-Match: {tag}\r\nPrefer: wait=3000\r\n")),
            "lookup" => {
                let lookup = kunai_core::util::b64url(&Token::parse(at.trim_start_matches("/s/"))?.lookup());
                (format!("/api/v1/grants/{lookup}/after/1"), String::new())
            }
            _ => anyhow::bail!("--by is after, tag or lookup"),
        };
        pins.push(Arc::new(Pin { pin, path, headers }));
    }
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    let host = a.base.trim_start_matches("http://").to_string();
    // Connections that ask for nothing, to tell what one costs by itself.
    let before = memory(a.pid)?;
    let idle: Vec<TcpStream> = rt.block_on(async {
        let mut v = vec![];
        for _ in 0..a.holds {
            v.push(TcpStream::connect(&host).await?);
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        anyhow::Ok(v)
    })?;
    let connected = memory(a.pid)?;
    let t = Instant::now();
    let tasks: Vec<_> = idle
        .into_iter()
        .enumerate()
        .map(|(i, mut c)| {
            let (p, host) = (pins[i % pins.len()].clone(), host.clone());
            rt.spawn(async move {
                c.write_all(format!("GET {} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: load\r\n{}\r\n", p.path, p.headers).as_bytes()).await?;
                let mut b = vec![0; 4096];
                let n = c.read(&mut b).await?;
                let first = Instant::now();
                anyhow::Ok((first, String::from_utf8_lossy(&b[..n.min(12)]).into_owned()))
            })
        })
        .collect();
    while held(&a.base)? < a.holds {
        ensure!(t.elapsed() < Duration::from_secs(60), "only {} are held", held(&a.base)?);
        std::thread::sleep(Duration::from_millis(50));
    }
    let to_hold = t.elapsed();
    std::thread::sleep(Duration::from_secs(2));
    let full = memory(a.pid)?;

    let start = Instant::now();
    kunai_cli::update(&inst, &seed, &pins[0].pin, text(0).as_bytes(), None, &[])?;
    let done = Instant::now();
    let woken = a.holds.div_ceil(a.pins);
    let mut times: Vec<f64> = rt.block_on(async {
        let mut v = vec![];
        for (i, t) in tasks.into_iter().enumerate() {
            if i % a.pins == 0 {
                let (at, status) = t.await??;
                ensure!(status.ends_with(" 200"), "a waiter was answered {status}");
                // One can be told before the publisher is.
                v.push(at.saturating_duration_since(start).as_secs_f64() * 1000.0);
            } else {
                t.abort();
            }
        }
        anyhow::Ok(v)
    })?;
    ensure!(times.len() == woken, "{} of {woken} were woken", times.len());
    times.sort_by(f64::total_cmp);
    let publish = done.duration_since(start).as_secs_f64() * 1000.0;
    let at = |q: f64| times[((times.len() - 1) as f64 * q) as usize] - publish;
    println!(
        "{}",
        serde_json::json!({
            "by": a.by, "holds": a.holds, "pins": a.pins, "woken": woken,
            "seconds_to_hold_all": to_hold.as_secs_f64(),
            "server_mib": { "before": before / 1024, "connected": connected / 1024, "held": full / 1024 },
            "kib_per_connection": (connected.saturating_sub(before)) as f64 / a.holds as f64,
            "kib_per_hold_with_its_connection": (full.saturating_sub(before)) as f64 / a.holds as f64,
            "publish_ms": publish,
            "ms_after_the_publish_was_answered": { "first": at(0.0), "median": at(0.5), "p99": at(0.99), "last": at(1.0) },
            "last_ms_after_the_publish_began": times[times.len() - 1],
        })
    );
    Ok(())
}
