//! Requests that are held until something changes (D354 to D358).
//!
//! A hold knows a pin, a lookup ID and what it has seen: public numbers and
//! handles. It has no key, and it reads the index only when somebody wrote to
//! that pin: whoever commits a change calls [`Waits::wake`] with the pin, and
//! only the waiters of that pin look again. An operator's command is another
//! process; `removal::spawn_watch` sees its writes and wakes everybody.

use crate::error::{ApiError, ApiResult};
use crate::grants;
use crate::guard::{Counted, Counts};
use crate::state::AppState;
use crate::stats::{Held, Named};
use axum::http::{HeaderMap, StatusCode};
use kunai_core::names::Handle;
use kunai_core::util::b64url;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{Semaphore, SemaphorePermit, watch};

/// How a hold can end, as `/metrics` counts it. `refused`: it never began.
pub const RESULTS: [&str; 6] = ["changed", "time", "ended", "stopped", "left", "refused"];

/// Links whose branch is remembered. All are forgotten when there are more:
/// each is learned again from the next request that opens the link.
const REMEMBERED: usize = 100_000;

/// Answers that are made at once for holds that ended with something new. A
/// publish can end thousands together, and other requests are to go on.
const TURNS: usize = 16;

struct Waiters {
    tell: watch::Sender<()>,
    n: usize,
}

pub struct Waits {
    pins: Mutex<HashMap<String, Waiters>>,
    stopping: AtomicBool,
    links: Counts,
    addresses: Counts,
    all: AtomicU64,
    pub ended: Named,
    /// Which branch or tag a link follows, by lookup ID (`None`: the default
    /// branch): it is sealed with the link's key. The handle alone is kept,
    /// which the pin's public record shows; no key, name or token.
    follows: Mutex<HashMap<[u8; 32], Option<Handle>>>,
    turns: Semaphore,
}

impl Default for Waits {
    fn default() -> Self {
        Waits {
            pins: Default::default(),
            stopping: Default::default(),
            links: Default::default(),
            addresses: Default::default(),
            all: Default::default(),
            ended: Default::default(),
            follows: Default::default(),
            turns: Semaphore::new(TURNS),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Waits {
    /// Something about this pin was committed: its waiters look again.
    pub fn wake(&self, pin: &str) {
        if let Some(w) = lock(&self.pins).get(pin) {
            w.tell.send_replace(());
        }
    }

    /// Another process wrote to the index, and does not say what.
    pub fn wake_all(&self) {
        lock(&self.pins).values().for_each(|w| {
            w.tell.send_replace(());
        });
    }

    /// The server stops: every hold ends as if its time were up.
    pub fn stop(&self) {
        self.stopping.store(true, SeqCst);
        self.wake_all();
    }

    pub fn now(&self) -> u64 {
        self.all.load(SeqCst)
    }

    pub fn follows(&self, lookup: &[u8; 32]) -> Option<Option<Handle>> {
        lock(&self.follows).get(lookup).copied()
    }

    pub fn learn(&self, lookup: [u8; 32], follow: Option<Handle>) {
        let mut m = lock(&self.follows);
        if m.len() >= REMEMBERED && !m.contains_key(&lookup) {
            m.clear();
        }
        m.insert(lookup, follow);
    }

    pub fn forget(&self, lookup: &[u8; 32]) {
        lock(&self.follows).remove(lookup);
    }

    /// Wait for one's turn to make the answer that a hold ended with.
    pub async fn turn(&self) -> Option<SemaphorePermit<'_>> {
        self.turns.acquire().await.ok()
    }
}

/// Who waits, and for what.
pub struct Who<'a> {
    pub pin: &'a str,
    pub lookup: &'a [u8; 32],
    pub ip: &'a str,
    pub held: Held,
}

/// One hold. However it ends, also when the client leaves, it gives its
/// place back and is counted.
struct Place<'a> {
    s: &'a AppState,
    pin: &'a str,
    held: Held,
    told: watch::Receiver<()>,
    since: Instant,
    result: &'static str,
    _counted: (Counted, Counted),
}

impl<'a> Place<'a> {
    fn take(s: &'a AppState, who: Who<'a>) -> ApiResult<Self> {
        let w = &s.waits;
        let refuse = || {
            w.ended.add("refused");
            ApiError::too_many(
                "too_many_waits",
                "too many requests are waiting for this link, from this address or in all; ask again later",
                Duration::from_secs(10),
            )
        };
        let link = w.links.take(b64url(who.lookup), s.cfg.waits_per_link).ok_or_else(refuse)?;
        let address = w.addresses.take(who.ip.to_string(), s.cfg.waits_per_ip).ok_or_else(refuse)?;
        let most = s.cfg.waits.unwrap_or(s.cfg.max_connections.div_ceil(2)) as u64;
        if w.all.try_update(SeqCst, SeqCst, |n| (n < most).then_some(n + 1)).is_err() {
            return Err(refuse());
        }
        let told = {
            let mut pins = lock(&w.pins);
            let e = pins.entry(who.pin.to_string()).or_insert_with(|| Waiters { tell: watch::channel(()).0, n: 0 });
            e.n += 1;
            e.tell.subscribe()
        };
        Ok(Place { s, pin: who.pin, held: who.held, told, since: Instant::now(), result: "left", _counted: (link, address) })
    }
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        let w = &self.s.waits;
        let mut pins = lock(&w.pins);
        if let Some(e) = pins.get_mut(self.pin) {
            e.n -= 1;
            if e.n == 0 {
                pins.remove(self.pin);
            }
        }
        drop(pins);
        w.all.fetch_sub(1, SeqCst);
        w.ended.add(self.result);
        self.held.add(self.since.elapsed());
    }
}

/// Hold a request for at most `max`, until `look` finds something. `look`
/// runs once more after the hold is known to whoever writes, so nothing is
/// missed between the caller's own look and now. `Ok(None)`: the time is up,
/// or the server stops. A link that ends meanwhile is answered as a new
/// request for it would be.
pub async fn hold<T>(s: &AppState, who: Who<'_>, max: Duration, look: impl Fn() -> ApiResult<Option<T>>) -> ApiResult<Option<T>> {
    if max.is_zero() {
        return Ok(None);
    }
    let lookup = who.lookup;
    let mut p = Place::take(s, who)?;
    loop {
        p.told.borrow_and_update();
        let Some(ends) = grants::live(s, lookup)? else {
            p.result = "ended";
            // Deletes one whose time is up, as any request that finds it does.
            let _ = grants::find(s, lookup)?;
            s.waits.forget(lookup);
            return Err(grants::gone(s, lookup));
        };
        match look() {
            Ok(None) => {}
            Ok(found) => {
                p.result = "changed";
                return Ok(found);
            }
            Err(e) => {
                p.result = "ended";
                return Err(e);
            }
        }
        let left = max.saturating_sub(p.since.elapsed());
        if left.is_zero() {
            p.result = "time";
            return Ok(None);
        }
        if s.waits.stopping.load(SeqCst) {
            p.result = "stopped";
            return Ok(None);
        }
        let until = ends.map_or(left, |e| left.min(until(e)));
        tokio::select! {
            _ = p.told.changed() => {}
            () = tokio::time::sleep(until) => {}
        }
    }
}

/// How long until a time in Unix seconds; never nothing, so that a clock that
/// has just not got there is asked again.
fn until(at: u64) -> Duration {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    Duration::from_secs(at).saturating_sub(now).max(Duration::from_millis(1))
}

/// The wait that a request asks for with `Prefer: wait=<seconds>` (RFC 7240),
/// no longer than the instance allows. Anything else is no preference.
pub fn preferred(s: &AppState, h: &HeaderMap) -> Option<Duration> {
    let all = h.get_all("prefer").iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(','));
    let wait = all.filter_map(|p| p.split(';').next()?.split_once('=')).find(|(k, _)| k.trim().eq_ignore_ascii_case("wait"))?.1;
    let secs: u64 = wait.trim().trim_matches('"').parse().ok()?;
    Some(Duration::from_secs(secs.min(s.cfg.wait_max)))
}

/// What a link that shows one version answers whoever waits for another.
pub fn never() -> ApiError {
    ApiError::new(StatusCode::CONFLICT, "never_changes", "this link shows one version, which never changes: there is nothing to wait for")
}
