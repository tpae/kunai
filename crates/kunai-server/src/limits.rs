//! Token buckets per IP address and per pin key, on all writes.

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
        if e.0 >= 1.0 {
            e.0 -= 1.0;
            true
        } else {
            false
        }
    }
}

pub struct Limits {
    pub ip: Bucket,
    pub pin: Bucket,
}
