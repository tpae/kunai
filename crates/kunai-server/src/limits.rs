//! Token buckets per IP address and per pin key, on all writes: one counts
//! writes, one counts bytes.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

pub struct Bucket {
    burst: f64,
    per_sec: f64,
    map: Mutex<HashMap<String, (f64, Instant)>>,
}

impl Bucket {
    pub fn new(burst: f64, per_min: f64) -> Self {
        Bucket { burst, per_sec: per_min / 60.0, map: Mutex::new(HashMap::new()) }
    }

    /// Take one token for `key`. Returns false when the bucket is empty.
    pub fn take(&self, key: &str) -> bool {
        self.take_n(key, 1.0)
    }

    /// Take `n` tokens for `key`, or none if fewer are left.
    pub fn take_n(&self, key: &str, n: f64) -> bool {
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
            true
        } else {
            false
        }
    }
}

/// Token buckets whose size and refill rate are given per call: a pin's
/// upload budget follows its plan, which can change.
#[derive(Default)]
pub struct SizedBuckets {
    map: Mutex<HashMap<String, (f64, Instant)>>,
}

impl SizedBuckets {
    /// Take `n` from `key`'s bucket of `burst` refilled at `per_hour`, or
    /// nothing if fewer are left. Returns the tokens left either way.
    pub fn take(&self, key: &str, n: f64, burst: f64, per_hour: f64) -> Result<f64, f64> {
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
            Ok(e.0)
        } else {
            Err(e.0)
        }
    }
}

pub struct Limits {
    /// Staged bytes per pin, sized by its plan.
    pub pin_upload: SizedBuckets,
    /// Staged bytes per client address.
    pub ip_upload: Bucket,
    pub ip: Bucket,
    pub pin: Bucket,
    pub ip_bytes: Bucket,
    pub pin_bytes: Bucket,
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
