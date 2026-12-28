//! Sealed versions on their way: the reader of git's files, and the requests.

use super::*;

/// A file that was sealed before its commit was built.
pub(super) struct Sealed {
    pub(super) child: Child,
    pub(super) blocks: Vec<Block>,
    pub(super) found: Vec<Finding>,
}

/// By path, git ID and mode.
pub(super) type Ready = HashMap<(String, Oid, String), Sealed>;

/// Blocks built and not published yet.
#[derive(Default)]
pub(super) struct Store {
    pub(super) blocks: HashMap<Cid, Vec<u8>>,
    pub(super) bytes: usize,
    /// Trees of versions the pin has, under the keys it has now.
    pub(super) raised: HashMap<Oid, Child>,
    pub(super) large: Pieces,
    pub(super) spool: Spool,
}

impl Store {
    pub(super) fn add(&mut self, blocks: impl IntoIterator<Item = (Cid, Vec<u8>)>) {
        for (c, b) in blocks {
            self.bytes += b.len();
            self.blocks.insert(c, b);
        }
    }
}

/// Signed POSTs to the instance, paced: a rate-limited request waits as
/// long as the instance asks (or growing pauses) and is sent again, for up
/// to `KUNAI_PUSH_WAIT` seconds (default 900) in all.
pub(super) struct Poster {
    pub(super) base: String,
    pub(super) http: reqwest::blocking::Client,
    pub(super) patience: Patience,
}

impl Poster {
    pub(super) fn new(base: &str) -> Self {
        Poster {
            base: base.trim_end_matches('/').into(),
            http: crate::remote_helper::remote::client(),
            patience: Patience {
                max_wait: pace::seconds("KUNAI_PUSH_WAIT", 900),
                retries: 4,
                setting: "KUNAI_PUSH_WAIT",
                advice: "run git push again later: it resumes where it stopped",
            },
        }
    }

    /// POST a body made by `build` for every attempt: a signed command is
    /// valid for five minutes, and a wait can be longer.
    pub(super) fn ask(&self, path: &str, build: &mut dyn FnMut() -> Result<Vec<u8>>) -> Result<Value> {
        use crate::repo::Signed;
        self.post(path, &mut || Ok(build()?.into()))
    }

    /// `Ok(Err(body))` for a 409 conflict.
    pub(super) fn send(&self, path: &str, build: &mut dyn FnMut() -> Result<Body>) -> Result<std::result::Result<Value, Value>> {
        let url = format!("{}{path}", self.base);
        let r = self.patience.send(&mut || Ok(build()?.on(self.http.post(&url)))).with_context(|| format!("POST {path}"))?;
        let status = r.status().as_u16();
        let v: Value = pace::json(r).unwrap_or(Value::Null);
        let text = match status {
            200..=299 => return Ok(Ok(v)),
            409 => return Ok(Err(v)),
            500..=599 => format!("POST {path}: {status}: {}", v["message"].as_str().unwrap_or("server error")),
            _ => v["message"].as_str().map_or_else(|| format!("POST {path}: {status}"), String::from),
        };
        Err(pace::Refused { status, code: v["error"].as_str().map(str::to_string), text }.into())
    }
}

impl crate::repo::Signed for Poster {
    fn base(&self) -> &str {
        &self.base
    }
    fn post(&self, path: &str, build: &mut dyn FnMut() -> Result<Body>) -> Result<Value> {
        self.send(path, build)?.map_err(|v| anyhow!("409: {}", v["message"].as_str().unwrap_or("conflict")))
    }
}
