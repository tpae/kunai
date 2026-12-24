//! Token buckets per IP address and per pin key, on all writes: one counts
//! writes, one counts bytes.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub struct Bucket {
    burst: f64,
    per_sec: f64,
    map: Mutex<HashMap<String, (f64, Instant)>>,
}

impl Bucket {
    pub fn new(burst: f64, per_min: f64) -> Self {
        Bucket { burst, per_sec: per_min / 60.0, map: Mutex::new(HashMap::new()) }
    }

    /// `n` a day, all of which may come at once.
    pub fn daily(n: u64) -> Self {
        Self::new(n as f64, n as f64 / 1440.0)
    }

    /// Take one token for `key`, or say how long until there is one.
    pub fn take(&self, key: &str) -> Result<(), Duration> {
        self.take_n(key, 1.0)
    }

    /// Whether `key` has a token, without taking it.
    pub fn peek(&self, key: &str) -> Result<(), Duration> {
        self.peek_n(key, 1.0)
    }

    /// Whether `key` has `n` tokens, or as many as the bucket holds.
    pub fn peek_n(&self, key: &str, n: f64) -> Result<(), Duration> {
        let n = n.min(self.burst);
        let m = self.map.lock().unwrap_or_else(|e| e.into_inner());
        let Some((t, at)) = m.get(key) else { return Ok(()) };
        let left = (t + at.elapsed().as_secs_f64() * self.per_sec).min(self.burst);
        if left >= n { Ok(()) } else { Err(refill_time(left, n, self.burst, self.per_sec)) }
    }

    /// Take `n` tokens for `key`, or none if fewer are left: then the
    /// error is the time until the bucket holds enough.
    pub fn take_n(&self, key: &str, n: f64) -> Result<(), Duration> {
        let now = Instant::now();
        let mut m = self.map.lock().unwrap_or_else(|e| e.into_inner());
        if m.len() > 100_000 {
            // Drop buckets that have refilled completely.
            let (burst, rate) = (self.burst, self.per_sec);
            m.retain(|_, (t, at)| *t + now.duration_since(*at).as_secs_f64() * rate < burst);
        }
        let e = m.entry(key.to_string()).or_insert((self.burst, now));
        e.0 = (e.0 + now.duration_since(e.1).as_secs_f64() * self.per_sec).min(self.burst);
        e.1 = now;
        if e.0 >= n {
            e.0 -= n;
            Ok(())
        } else {
            Err(refill_time(e.0, n, self.burst, self.per_sec))
        }
    }
}

/// How long until a bucket holding `left` holds `n`. A request larger than
/// the bucket is told when the bucket is full: it never fits, but nothing
/// better can be said about time.
fn refill_time(left: f64, n: f64, burst: f64, per_sec: f64) -> Duration {
    const MONTH: f64 = 30.0 * 86400.0;
    let secs = (n.min(burst) - left).max(0.0) / per_sec;
    Duration::from_secs_f64(if secs.is_finite() { secs.min(MONTH) } else { MONTH })
}

/// Token buckets whose size and refill rate are given per call: a pin's
/// upload budget follows its plan, which can change.
#[derive(Default)]
pub struct SizedBuckets {
    map: Mutex<HashMap<String, (f64, Instant)>>,
}

impl SizedBuckets {
    /// Take `n` from `key`'s bucket of `burst` refilled at `per_hour`, or
    /// nothing if fewer are left: then the error is the tokens left and
    /// the time until there are enough.
    pub fn take(&self, key: &str, n: f64, burst: f64, per_hour: f64) -> Result<(), (f64, Duration)> {
        let now = Instant::now();
        let mut m = self.map.lock().unwrap_or_else(|e| e.into_inner());
        if m.len() > 100_000 {
            m.retain(|_, (t, at)| *t + now.duration_since(*at).as_secs_f64() * per_hour / 3600.0 < burst);
        }
        let e = m.entry(key.to_string()).or_insert((burst, now));
        e.0 = (e.0 + now.duration_since(e.1).as_secs_f64() * per_hour / 3600.0).min(burst);
        e.1 = now;
        if e.0 >= n {
            e.0 -= n;
            Ok(())
        } else {
            Err((e.0, refill_time(e.0, n, burst, per_hour / 3600.0)))
        }
    }
}

pub struct Limits {
    /// Staged bytes per pin, sized by its plan.
    pub pin_upload: SizedBuckets,
    /// Staged bytes per client address.
    pub ip_upload: Bucket,
    pub ip: Bucket,
    /// Keychains created, per client address.
    pub new_keychains: Bucket,
    pub pin: Bucket,
    /// Requests to share links and for grants, per client address.
    pub link: Bucket,
    /// Lookups that found no grant, per client address.
    pub link_miss: Bucket,
    pub ip_bytes: Bucket,
    pub pin_bytes: Bucket,
    /// Per client address and day, for pins linked to no account (D247);
    /// `None` where the instance sets no limit.
    pub unclaimed_pins: Option<Bucket>,
    pub unclaimed_bytes: Option<Bucket>,
    pub new_accounts: Option<Bucket>,
    /// Reports of share links, per client address.
    pub reports: Bucket,
}

/// Percentage of the filesystem holding `path` that is in use, counting
/// the space reserved for root as used (what an unprivileged process can
/// still write is what matters).
pub fn disk_used_pct(path: &str) -> Option<f64> {
    let c = std::ffi::CString::new(path).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid NUL-terminated path and `st` a writable statvfs.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 || st.f_blocks == 0 {
        return None;
    }
    Some(100.0 * (1.0 - st.f_bavail as f64 / st.f_blocks as f64))
}
