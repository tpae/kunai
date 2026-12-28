//! Sending a request to an instance or gateway that may ask the client to
//! slow down. A 429 is waited out and the request sent again: for as long
//! as its `Retry-After` header says, or with growing pauses without one.

use anyhow::{Result, bail};
use reqwest::blocking::{RequestBuilder, Response};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How patient a client is with one request.
#[derive(Clone, Debug)]
pub struct Patience {
    /// The longest a request may be held back by 429 answers, in all.
    pub max_wait: Duration,
    /// How often a connection error or a 5xx answer is tried again.
    pub retries: u32,
    /// The variable that sets `max_wait`, and what to do when it runs out.
    pub setting: &'static str,
    pub advice: &'static str,
}

/// Seconds from an environment variable, or `default`.
pub fn seconds(var: &str, default: u64) -> Duration {
    Duration::from_secs(std::env::var(var).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(default))
}

/// The last answer to an instance that asks for proof of work (D307). It goes
/// with every write, and does until the instance asks anew.
static WORK: Mutex<Option<String>> = Mutex::new(None);

fn worked() -> Option<String> {
    WORK.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Do what a 428 asks for. `had` went with the request.
fn work(v: &serde_json::Value, had: &Option<String>) -> Result<()> {
    let (Some(challenge), Some(bits)) = (v["work"]["challenge"].as_str(), v["work"]["bits"].as_u64()) else {
        bail!("the instance asks for work and does not say which")
    };
    let mut w = WORK.lock().unwrap_or_else(|e| e.into_inner());
    // Another request did it while this one waited.
    let pin = challenge.split('.').next().unwrap_or(challenge);
    if *w != *had && w.as_ref().is_some_and(|a| a.split('.').next() == Some(pin)) {
        return Ok(());
    }
    let t = Instant::now();
    *w = Some(kunai_core::work::solve(challenge, bits.try_into().unwrap_or(u32::MAX))?);
    if t.elapsed() > Duration::from_secs(2) {
        eprintln!("kunai: the server asks for some computing before it takes a pin without an account; that took {} s", t.elapsed().as_secs());
    }
    Ok(())
}

impl Patience {
    /// `KUNAI_WAIT` seconds (default 900); failures are not retried.
    pub fn cli() -> Self {
        Patience { max_wait: seconds("KUNAI_WAIT", 900), retries: 0, setting: "KUNAI_WAIT", advice: "try again later" }
    }

    /// Say that a request waits, why, and for how long. Requests sent side
    /// by side are held back together: one that is over before a wait that
    /// was already announced is not announced again.
    fn announce(&self, why: &str, wait: Duration) {
        static UNTIL: Mutex<Option<Instant>> = Mutex::new(None);
        let ends = Instant::now() + wait;
        let mut until = UNTIL.lock().unwrap_or_else(|e| e.into_inner());
        if until.is_some_and(|u| u >= ends) {
            return;
        }
        *until = Some(ends);
        eprintln!(
            "kunai: the server asks to slow down ({why}); waiting {} s (gives up after {} s in all, see {})",
            wait.as_secs_f64().ceil(),
            self.max_wait.as_secs(),
            self.setting
        );
    }

    /// Send the request `build` makes, waiting out 429 answers. `build` is
    /// called for every attempt, so a signed body carries a fresh time: a
    /// signature is good for five minutes, and a wait can be longer.
    /// Any other answer is returned as it is.
    pub fn send(&self, build: &mut dyn FnMut() -> Result<RequestBuilder>) -> Result<Response> {
        let start = Instant::now();
        let mut pause = Duration::from_millis(500);
        let mut failures = 0;
        let mut works = 0;
        loop {
            let had = worked();
            let (asked, refused) = match build()?.send() {
                Err(e) => {
                    failures += 1;
                    if failures > self.retries {
                        return Err(e.into());
                    }
                    (None, None)
                }
                Ok(r) if r.status().as_u16() == 429 => {
                    let asked = retry_after(&r);
                    let wait = asked.unwrap_or(pause).max(pause);
                    let url = r.url().path().to_string();
                    let v = json(r).unwrap_or_default();
                    let why = kunai_core::util::shown(v["message"].as_str().unwrap_or("too many requests"));
                    if start.elapsed() + wait > self.max_wait {
                        let text = format!(
                            "429 Too Many Requests: {url}: {why}; gave up after waiting {} s: it asks for {} s more, and {} allows {} s; {}",
                            start.elapsed().as_secs(),
                            wait.as_secs_f64().ceil(),
                            self.setting,
                            self.max_wait.as_secs(),
                            self.advice
                        );
                        return Err(Refused { status: 429, code: v["error"].as_str().map(str::to_string), text }.into());
                    }
                    (asked, Some(why))
                }
                Ok(r) if r.status().as_u16() == 428 && works < 3 => {
                    works += 1;
                    work(&json(r)?, &had)?;
                    continue;
                }
                Ok(r) if r.status().is_server_error() && failures < self.retries => {
                    failures += 1;
                    (None, None)
                }
                Ok(r) => return Ok(r),
            };
            let wait = asked.unwrap_or(pause).max(pause);
            match refused {
                Some(why) => self.announce(&why, wait),
                None if wait >= Duration::from_secs(5) => eprintln!("kunai: the server does not answer; trying again in {} s", wait.as_secs()),
                None => {}
            }
            std::thread::sleep(wait);
            pause = (pause * 2).min(Duration::from_secs(30));
        }
    }
}

/// The most of one answer that is read into memory. The largest an instance
/// gives is a page of a pin's versions, well under a megabyte.
const MAX_ANSWER: u64 = 16 << 20;

/// The body of an answer, which may not go on for ever.
pub fn read(r: Response) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut b = vec![];
    r.take(MAX_ANSWER + 1).read_to_end(&mut b)?;
    if b.len() as u64 > MAX_ANSWER {
        bail!("the answer is over {} MiB, more than any should be", MAX_ANSWER >> 20);
    }
    Ok(b)
}

/// [`read`], as JSON.
pub fn json(r: Response) -> Result<serde_json::Value> {
    Ok(serde_json::from_slice(&read(r)?)?)
}

/// The `Retry-After` header in seconds. (The other form it may take, a
/// date, is read as absent.)
pub fn retry_after(r: &Response) -> Option<Duration> {
    r.headers().get("retry-after")?.to_str().ok()?.trim().parse().ok().map(Duration::from_secs)
}

/// A request the server refused, with its answer.
#[derive(Debug, Clone)]
pub struct Refused {
    pub status: u16,
    /// The `error` code of the answer, if it had one.
    pub code: Option<String>,
    pub text: String,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for Refused {}

/// The JSON body of a refused request as an error.
pub fn refusal(status: reqwest::StatusCode, v: &serde_json::Value) -> anyhow::Error {
    Refused {
        status: status.as_u16(),
        code: v["error"].as_str().map(str::to_string),
        text: format!("{status}: {}", v["message"].as_str().unwrap_or("request failed")),
    }
    .into()
}

/// The bytes of a request.
pub enum Payload {
    Here(bytes::Bytes),
    /// Made while they are sent; how many there are is known before.
    Stream(Box<dyn std::io::Read + Send>, u64),
}

/// The slowest upload that is waited for, in bytes a second.
const SLOWEST: u64 = 100_000;

/// A request body, with the headers that go with it.
pub struct Body {
    pub payload: Payload,
    pub headers: Vec<(&'static str, String)>,
}

impl From<Vec<u8>> for Body {
    fn from(b: Vec<u8>) -> Self {
        Body { payload: Payload::Here(b.into()), headers: vec![("Content-Type", "application/cbor".into())] }
    }
}

impl Body {
    /// Put this body on a request.
    pub fn on(self, mut rq: RequestBuilder) -> RequestBuilder {
        for (k, v) in self.headers {
            rq = rq.header(k, v);
        }
        if let Some(w) = worked() {
            rq = rq.header(kunai_core::work::HEADER, w);
        }
        let len = match &self.payload {
            Payload::Here(b) => b.len() as u64,
            Payload::Stream(_, n) => *n,
        };
        // A client's own limit is meant for small requests.
        if len > 4 << 20 {
            rq = rq.timeout(Duration::from_secs(120 + len / SLOWEST));
        }
        match self.payload {
            Payload::Here(b) => rq.body(b),
            Payload::Stream(r, n) => rq.body(reqwest::blocking::Body::sized(r, n)),
        }
    }
}
