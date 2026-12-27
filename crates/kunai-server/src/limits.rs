//! Token buckets per IP address and per pin key, on all writes: one counts
//! writes, one counts bytes.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub struct Bucket {
    burst: f64,
    per_sec: f64,
    map: Mutex<HashMap<String, (f64, Instant)>>,
    /// Keys that are never charged.
    free: std::sync::Arc<crate::canary::Free>,
}

impl Bucket {
    pub fn new(burst: f64, per_min: f64) -> Self {
        Bucket { burst, per_sec: per_min / 60.0, map: Mutex::new(HashMap::new()), free: Default::default() }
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
        if self.free.has(key) {
            return Ok(());
        }
        let n = n.min(self.burst);
        let m = self.map.lock().unwrap_or_else(|e| e.into_inner());
        let Some((t, at)) = m.get(key) else { return Ok(()) };
        let left = (t + at.elapsed().as_secs_f64() * self.per_sec).min(self.burst);
        if left >= n { Ok(()) } else { Err(refill_time(left, n, self.burst, self.per_sec)) }
    }

    /// Take `n` tokens for `key`, or none if fewer are left: then the
    /// error is the time until the bucket holds enough.
    pub fn take_n(&self, key: &str, n: f64) -> Result<(), Duration> {
        if self.free.has(key) {
            return Ok(());
        }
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
    /// Versions stamped and proofs uploaded, per address and per pin.
    pub stamp_ip: Bucket,
    pub stamp_pin: Bucket,
}

impl Limits {
    /// Never charge these keys.
    pub fn spare(&mut self, free: &std::sync::Arc<crate::canary::Free>) {
        let all = [
            &mut self.ip_upload,
            &mut self.ip,
            &mut self.new_keychains,
            &mut self.pin,
            &mut self.link,
            &mut self.link_miss,
            &mut self.ip_bytes,
            &mut self.pin_bytes,
            &mut self.reports,
            &mut self.stamp_ip,
            &mut self.stamp_pin,
        ];
        let some = [&mut self.unclaimed_pins, &mut self.unclaimed_bytes, &mut self.new_accounts].into_iter().flatten();
        for b in all.into_iter().chain(some) {
            b.free = free.clone();
        }
    }
}

/// How full the filesystem holding `path` is for this process, in percent.
pub fn disk_used_pct(path: &str) -> Option<f64> {
    let c = std::ffi::CString::new(path).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid NUL-terminated path and `st` a writable statvfs.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    used_pct(st.f_blocks as f64, st.f_bfree as f64, st.f_bavail as f64)
}

/// What is taken, of what is taken and what can still be written. Space that
/// is neither (the reserve for root, or what a container's allowance leaves
/// out) is no part of it: it can never be filled, so it says nothing about
/// how close the end is (D288). `df` counts the same way.
fn used_pct(blocks: f64, free: f64, available: f64) -> Option<f64> {
    let used = blocks - free;
    (used + available > 0.0).then_some(100.0 * used / (used + available))
}

/// Give freed blocks back to the system at once. glibc raises the size from
/// which it does so each time a larger piece is freed, and then keeps the blocks
/// that threads hand to each other: the server grew with the size of an upload
/// (D339, and D287 for the CLI). The first thing a program does.
pub fn return_freed_blocks() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: a plain call that changes a number of the allocator.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 << 10);
    }
}

#[cfg(test)]
mod tests {
    use super::used_pct;

    /// The container of session 10: 252 GB, of which it may use 60. It had
    /// written 35 and had 25 left, and was called 90% full.
    #[test]
    fn space_that_can_never_be_used_is_not_taken() {
        let near = |a: Option<f64>, b: f64| assert!(a.is_some_and(|a| (a - b).abs() < 0.1), "{a:?}, not {b}");
        near(used_pct(252.0, 252.0 - 35.0, 25.0), 100.0 * 35.0 / 60.0);
        // An ordinary disk with 5% for root: full when an ordinary process
        // can write nothing more.
        near(used_pct(100.0, 5.0, 0.0), 100.0);
        near(used_pct(100.0, 52.5, 47.5), 50.0);
        near(used_pct(100.0, 100.0, 95.0), 0.0);
        assert_eq!(used_pct(0.0, 0.0, 0.0), None);
    }
}
