//! Sending a request to an instance or gateway that may ask the client to
//! slow down. A 429 is waited out and the request sent again: for as long
//! as its `Retry-After` header says, or with growing pauses without one.

use anyhow::{Result, bail};
use reqwest::blocking::{RequestBuilder, Response};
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

impl Patience {
    /// `KUNAI_WAIT` seconds (default 900); failures are not retried.
    pub fn cli() -> Self {
        Patience { max_wait: seconds("KUNAI_WAIT", 900), retries: 0, setting: "KUNAI_WAIT", advice: "try again later" }
    }

    /// Send the request `build` makes, waiting out 429 answers. `build` is
    /// called for every attempt, so a signed body carries a fresh time: a
    /// signature is good for five minutes, and a wait can be longer.
    /// Any other answer is returned as it is.
    pub fn send(&self, build: &mut dyn FnMut() -> Result<RequestBuilder>) -> Result<Response> {
        let start = Instant::now();
        let mut pause = Duration::from_millis(500);
        let mut failures = 0;
        loop {
            let asked = match build()?.send() {
                Err(e) => {
                    failures += 1;
                    if failures > self.retries {
                        return Err(e.into());
                    }
                    None
                }
                Ok(r) if r.status().as_u16() == 429 => {
                    let asked = retry_after(&r);
                    let wait = asked.unwrap_or(pause).max(pause);
                    if start.elapsed() + wait > self.max_wait {
                        let url = r.url().path().to_string();
                        let v: serde_json::Value = r.json().unwrap_or_default();
                        bail!(
                            "429 Too Many Requests: {}: {}; waiting {} s more would go past {} ({} s); {}",
                            url,
                            v["message"].as_str().unwrap_or("too many requests"),
                            wait.as_secs_f64().ceil(),
                            self.setting,
                            self.max_wait.as_secs(),
                            self.advice
                        );
                    }
                    asked
                }
                Ok(r) if r.status().is_server_error() && failures < self.retries => {
                    failures += 1;
                    None
                }
                Ok(r) => return Ok(r),
            };
            let wait = asked.unwrap_or(pause).max(pause);
            if wait >= Duration::from_secs(5) {
                eprintln!("kunai: the server asks to slow down; waiting {} s", wait.as_secs());
            }
            std::thread::sleep(wait);
            pause = (pause * 2).min(Duration::from_secs(30));
        }
    }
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
