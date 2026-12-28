//! Many clients at once against one kunai-server: publish, update, read
//! through a link, read a block by its address, look up a pin, share, unpin
//! and upload. Each client sends its next request when the last is answered.
//! Prints latencies, errors and what the server used
//! (docs/performance.md, scripts/load-test.sh).
//!
//! Requests are built and signed before the clock starts. Clients speak
//! HTTP/1.1 over one kept connection each, written here by hand so that they
//! take little of a machine that the server is on too.

use anyhow::{Context, Result, bail, ensure};
use clap::Parser;
use kunai_core::build::{self, Draft};
use kunai_core::cids;
use kunai_core::grant::{self, Terms, Token};
use kunai_core::keys::Seed;
use kunai_core::lang::meta_for;
use kunai_core::verify::{self, PinState};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant, SystemTime};

#[derive(Parser)]
struct Args {
    /// http://<address>:<port>
    #[arg(long)]
    base: String,
    /// How many at once; several numbers are run one after the other.
    #[arg(long, value_delimiter = ',', default_value = "1,8,32,128")]
    clients: Vec<usize>,
    #[arg(long, default_value_t = 10)]
    secs: u64,
    /// What to do and how often, such as link=60,block=20,publish=10,
    /// update=5,share=3,unpin=2. Also info and upload.
    #[arg(long, default_value = "link=60,block=20,publish=8,update=5,info=2,share=3,unpin=2")]
    mix: String,
    /// Bytes of text in a pin.
    #[arg(long, default_value_t = 2000)]
    size: usize,
    /// Pins with a link that are made first, for reads.
    #[arg(long, default_value_t = 200)]
    pins: usize,
    /// The server's process: its memory and processor time are reported.
    #[arg(long)]
    pid: Option<u32>,
    /// Add one line of JSON for each row to this file.
    #[arg(long)]
    json: Option<String>,
    /// Sign this many publishes before the clock starts, and send only those.
    /// Signing one takes about what the server needs for it, and on one
    /// machine the two would share the processors. For `--mix publish=1`.
    #[arg(long, default_value_t = 0)]
    prepared: usize,
    /// Goes into the JSON.
    #[arg(long, default_value = "")]
    label: String,
}

const OPS: [&str; 8] = ["publish", "update", "link", "block", "info", "share", "unpin", "upload"];

fn now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs()
}

/// One kept connection.
struct Http {
    at: String,
    conn: Option<BufReader<TcpStream>>,
}

impl Http {
    fn call(&mut self, method: &str, path: &str, body: &[u8]) -> Result<(u16, Vec<u8>)> {
        let fresh = self.conn.is_none();
        if fresh {
            let c = TcpStream::connect(&self.at)?;
            c.set_nodelay(true)?;
            c.set_read_timeout(Some(Duration::from_secs(90)))?;
            self.conn = Some(BufReader::with_capacity(64 << 10, c));
        }
        let r = self.once(method, path, body);
        if r.is_err() {
            self.conn = None;
        }
        r
    }

    fn once(&mut self, method: &str, path: &str, body: &[u8]) -> Result<(u16, Vec<u8>)> {
        let c = self.conn.as_mut().context("no connection")?;
        let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {}\r\nContent-Length: {}\r\n\r\n", self.at, body.len()).into_bytes();
        req.extend_from_slice(body);
        c.get_mut().write_all(&req)?;
        let mut line = String::new();
        c.read_line(&mut line)?;
        let status: u16 = line.split(' ').nth(1).and_then(|s| s.parse().ok()).with_context(|| format!("not an answer: {line:?}"))?;
        let (mut len, mut chunked, mut close) = (0usize, false, false);
        loop {
            line.clear();
            ensure!(c.read_line(&mut line)? > 0, "cut off");
            let l = line.trim().to_ascii_lowercase();
            if l.is_empty() {
                break;
            }
            if let Some(v) = l.strip_prefix("content-length:") {
                len = v.trim().parse()?;
            }
            chunked |= l.starts_with("transfer-encoding:") && l.contains("chunked");
            close |= l == "connection: close";
        }
        let mut out = vec![];
        if chunked {
            loop {
                line.clear();
                c.read_line(&mut line)?;
                let n = usize::from_str_radix(line.trim(), 16)?;
                let at = out.len();
                out.resize(at + n, 0);
                c.read_exact(&mut out[at..])?;
                line.clear();
                c.read_line(&mut line)?;
                if n == 0 {
                    break;
                }
            }
        } else {
            out.resize(len, 0);
            c.read_exact(&mut out)?;
        }
        if close {
            self.conn = None;
        }
        Ok((status, out))
    }
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n.div_ceil(8)).flat_map(|_| self.next().to_le_bytes()).take(n).collect()
    }
}

struct Pin {
    index: u64,
    state: PinState,
}

struct Client {
    http: Http,
    base: String,
    seed: Seed,
    next: u64,
    pins: Vec<Pin>,
    /// Pins that are there to be unpinned.
    spare: Vec<Pin>,
    rng: Rng,
    size: usize,
    /// Publishes that were signed before the clock started.
    ready: Vec<Vec<u8>>,
}

/// What a request was: its operation, how long it took, the answer's status
/// (0: none) and the bytes of content it moved.
type Sample = (usize, Duration, u16, u64);

impl Client {
    fn new(base: &str, n: u64, size: usize) -> Self {
        Client {
            http: Http { at: base.trim_start_matches("http://").trim_end_matches('/').into(), conn: None },
            base: base.trim_end_matches('/').into(),
            seed: Seed::generate(),
            next: 0,
            pins: vec![],
            spare: vec![],
            rng: Rng(now().wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (n + 1).wrapping_mul(0xbf58_476d_1ce4_e5b9) | 1),
            size,
            ready: vec![],
        }
    }

    fn prepare(&mut self, n: usize) -> Result<()> {
        for _ in 0..n {
            let text = self.text();
            let d = Draft { text: &text, meta: meta_for("text", None), findings: vec![] };
            self.ready.push(build::prepare_publish(&self.seed, self.next, None, &d, now())?.body.encode());
            self.next += 1;
        }
        Ok(())
    }

    fn text(&mut self) -> Vec<u8> {
        let n = self.size.div_ceil(2);
        let mut t: Vec<u8> = self.rng.bytes(n).iter().flat_map(|b| [b'a' + (b >> 4), b'a' + (b & 15)]).collect();
        t.truncate(self.size);
        t
    }

    fn timed(&mut self, op: usize, method: &str, path: &str, body: &[u8], moved: u64) -> (Sample, Vec<u8>) {
        let t = Instant::now();
        match self.http.call(method, path, body) {
            Ok((st, b)) => ((op, t.elapsed(), st, if moved == 0 { b.len() as u64 } else { moved }), b),
            Err(_) => ((op, t.elapsed(), 0, 0), vec![]),
        }
    }

    fn version(&mut self, op: usize, prev: Option<Pin>) -> Result<(Sample, Option<Pin>)> {
        let text = self.text();
        let index = prev.as_ref().map_or(self.next, |p| p.index);
        let d = Draft { text: &text, meta: meta_for("text", None), findings: vec![] };
        let p = build::prepare_publish(&self.seed, index, prev.as_ref().map(|p| &p.state), &d, now())?;
        if prev.is_none() {
            self.next += 1;
        }
        let state = PinState {
            pin: p.pin,
            seq: p.seq,
            head_record: p.head_cid,
            version: p.version_cid,
            latest_n: p.n,
            record: verify::verify_version(&p.pin, &p.version_cid, &p.body.version)?,
            schema: kunai_core::records::V4,
            names: verify::verify_head(&p.pin, &p.head_cid, &p.body.head)?.names,
        };
        let (s, _) = self.timed(op, "POST", "/api/v1/publish", &p.body.encode(), text.len() as u64);
        let ok = (200..300).contains(&s.2);
        Ok((s, if ok { Some(Pin { index, state }) } else { prev }))
    }

    /// Share one of this client's pins. Returns the link's path too.
    fn share(&mut self, which: usize) -> Result<(Sample, String)> {
        let p = &self.pins[which];
        let token = Token::generate();
        let key = self.seed.root_key(p.index, p.state.record.enc.epoch);
        let terms = Terms { key: &key, path: "", route: &[], version: None, label: None, expires: None, window: None, follow: None, fork: false, forked: None };
        let g = grant::prepare_grant(&self.seed, p.index, &self.base, &token, &terms, now())?;
        let (s, _) = self.timed(5, "POST", "/api/v1/grants", &grant::grant_body(&g).encode(), 0);
        Ok((s, format!("/s/{}", token.text())))
    }

    fn step(&mut self, op: usize, shared: &Shared) -> Result<Sample> {
        Ok(match OPS[op] {
            "publish" => {
                let (s, p) = self.version(op, None)?;
                self.spare.extend(p);
                s
            }
            "update" => {
                if self.pins.is_empty() {
                    let p = self.version(0, None)?.1.context("no pin to update")?;
                    self.pins.push(p);
                }
                let i = self.rng.below(self.pins.len());
                let p = self.pins.swap_remove(i);
                let (s, p) = self.version(op, Some(p))?;
                self.pins.extend(p);
                s
            }
            "link" => {
                let path = &shared.links[self.rng.below(shared.links.len())];
                self.timed(op, "GET", path, b"", 0).0
            }
            "block" => {
                let path = &shared.blocks[self.rng.below(shared.blocks.len())];
                self.timed(op, "GET", path, b"", 0).0
            }
            "info" => {
                let path = &shared.infos[self.rng.below(shared.infos.len())];
                self.timed(op, "GET", path, b"", 0).0
            }
            "share" => {
                if self.pins.is_empty() {
                    let p = self.version(0, None)?.1.context("no pin to share")?;
                    self.pins.push(p);
                }
                let i = self.rng.below(self.pins.len());
                self.share(i)?.0
            }
            "unpin" => {
                let p = match self.spare.pop() {
                    Some(p) => p,
                    None => self.version(0, None)?.1.context("no pin to unpin")?,
                };
                let b = build::prepare_unpin(&self.seed, p.index, &self.base, None, now())?.encode();
                self.timed(op, "POST", "/api/v1/unpin", &b, 0).0
            }
            "upload" => {
                let blocks: Vec<_> = (0..4).map(|_| self.rng.bytes(256 << 10)).map(|b| (cids::raw_cid(&b), b)).collect();
                let b = build::prepare_stage(&self.seed, 1 << 20, &self.base, &blocks, now())?.encode();
                self.timed(op, "POST", "/api/v1/stage", &b, 1 << 20).0
            }
            other => bail!("unknown operation {other}"),
        })
    }
}

#[derive(Default)]
struct Shared {
    links: Vec<String>,
    blocks: Vec<String>,
    infos: Vec<String>,
}

fn setup(base: &str, pins: usize, size: usize) -> Result<Shared> {
    let mut c = Client::new(base, u64::MAX / 2, size);
    let mut sh = Shared::default();
    for i in 0..pins.max(1) {
        let (s, p) = c.version(0, None)?;
        let p = p.with_context(|| format!("the first publish was answered {}", s.2))?;
        sh.blocks.push(format!("/ipfs/{}?format=raw", p.state.version));
        sh.infos.push(format!("/api/v1/pins/{}", p.state.pin));
        c.pins.push(p);
        let (s, link) = c.share(i)?;
        ensure!(s.2 == 200 || s.2 == 201, "the first share was answered {}", s.2);
        sh.links.push(link);
    }
    Ok(sh)
}

/// Resident memory in MiB, and processor seconds used so far.
fn used(pid: u32) -> Option<(f64, f64)> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let rss = status.lines().find_map(|l| l.strip_prefix("VmRSS:"))?.trim().trim_end_matches(" kB").parse::<f64>().ok()? / 1024.0;
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let f: Vec<&str> = stat.rsplit(')').next()?.split_whitespace().collect();
    // Clock ticks are 1/100 s on every Linux that kunai runs on.
    Some((rss, (f.get(11)?.parse::<f64>().ok()? + f.get(12)?.parse::<f64>().ok()?) / 100.0))
}

fn main() -> Result<()> {
    let a = Args::parse();
    let mix: Vec<(usize, u32)> = a
        .mix
        .split(',')
        .map(|m| {
            let (op, n) = m.split_once('=').unwrap_or((m, "1"));
            Ok((OPS.iter().position(|o| *o == op).with_context(|| format!("unknown operation {op}"))?, n.parse()?))
        })
        .collect::<Result<_>>()?;
    let total: u32 = mix.iter().map(|m| m.1).sum();
    ensure!(a.prepared == 0 || mix.iter().all(|m| OPS[m.0] == "publish"), "--prepared is for publishes alone");
    let shared = Arc::new(setup(&a.base, a.pins, a.size)?);
    println!("{:>7} {:>8} {:>9} {:>9} {:>8} {:>8} {:>8} {:>8}  failed", "clients", "what", "requests", "per sec", "p50 ms", "p95 ms", "p99 ms", "max ms");
    for &n in &a.clients {
        let stop = Arc::new(AtomicBool::new(false));
        let begin = Arc::new(Barrier::new(n + 1));
        let each = a.prepared.div_ceil(n);
        let threads: Vec<_> = (0..n)
            .map(|i| {
                let (shared, stop, mix, base, size) = (shared.clone(), stop.clone(), mix.clone(), a.base.clone(), a.size);
                let begin = begin.clone();
                std::thread::Builder::new().stack_size(1 << 20).spawn(move || -> Result<Vec<Sample>> {
                    let mut c = Client::new(&base, i as u64, size);
                    let mut out = vec![];
                    let ready = c.prepare(each);
                    begin.wait();
                    ready?;
                    if each > 0 {
                        while !stop.load(Ordering::Relaxed) {
                            let b = c.ready.pop().context("all prepared publishes were sent: give a larger --prepared")?;
                            out.push(c.timed(0, "POST", "/api/v1/publish", &b, size as u64).0);
                        }
                        return Ok(out);
                    }
                    while !stop.load(Ordering::Relaxed) {
                        let mut r = c.rng.below(total as usize) as u32;
                        let op = mix
                            .iter()
                            .find(|m| {
                                if r < m.1 {
                                    true
                                } else {
                                    r -= m.1;
                                    false
                                }
                            })
                            .map_or(0, |m| m.0);
                        match c.step(op, &shared) {
                            Ok(s) => out.push(s),
                            // What it needed first did not work.
                            Err(_) => out.push((op, Duration::ZERO, 0, 0)),
                        }
                    }
                    Ok(out)
                })
            })
            .collect::<std::io::Result<_>>()?;
        begin.wait();
        let before = a.pid.and_then(used);
        let started = Instant::now();
        let mut peak = 0f64;
        while started.elapsed() < Duration::from_secs(a.secs) {
            std::thread::sleep(Duration::from_millis(100));
            peak = peak.max(a.pid.and_then(used).map_or(0.0, |u| u.0));
        }
        stop.store(true, Ordering::Relaxed);
        let secs = started.elapsed().as_secs_f64();
        let after = a.pid.and_then(used);
        let mut all: Vec<Sample> = vec![];
        for t in threads {
            all.extend(t.join().map_err(|_| anyhow::anyhow!("a client panicked"))??);
        }
        let cores = before.zip(after).map(|(b, a)| (a.1 - b.1) / secs);
        let row = |name: &str, s: Vec<&Sample>| -> Result<()> {
            let mut failed: BTreeMap<u16, u64> = BTreeMap::new();
            let mut ms: Vec<f64> = vec![];
            let mut moved = 0;
            for x in &s {
                if (200..300).contains(&x.2) {
                    ms.push(x.1.as_secs_f64() * 1000.0);
                    moved += x.3;
                } else {
                    *failed.entry(x.2).or_default() += 1;
                }
            }
            ms.sort_by(f64::total_cmp);
            let p = |q: f64| ms.get(((ms.len() as f64 * q) as usize).min(ms.len().saturating_sub(1))).copied().unwrap_or(0.0);
            let rate = ms.len() as f64 / secs;
            println!("{n:>7} {name:>8} {:>9} {rate:>9.0} {:>8.1} {:>8.1} {:>8.1} {:>8.1}  {failed:?}", s.len(), p(0.5), p(0.95), p(0.99), p(1.0));
            if let Some(f) = &a.json {
                let line = serde_json::json!({
                    "label": a.label, "mix": a.mix, "clients": n, "what": name, "secs": secs, "requests": s.len(), "per_sec": rate,
                    "p50_ms": p(0.5), "p95_ms": p(0.95), "p99_ms": p(0.99), "max_ms": p(1.0), "mib_per_sec": moved as f64 / secs / 1048576.0,
                    "failed": failed, "server_cores": cores, "server_peak_mib": peak,
                });
                writeln!(std::fs::File::options().create(true).append(true).open(f)?, "{line}")?;
            }
            Ok(())
        };
        for (i, name) in OPS.iter().enumerate() {
            let s: Vec<&Sample> = all.iter().filter(|x| x.0 == i).collect();
            if !s.is_empty() {
                row(name, s)?;
            }
        }
        if mix.len() > 1 {
            row("all", all.iter().collect())?;
        }
        if let Some(c) = cores {
            println!("{n:>7}   server: {c:.1} cores, {peak:.0} MiB");
        }
    }
    Ok(())
}
