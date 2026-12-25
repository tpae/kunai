//! Asking for proof of work before a pin without an account is taken
//! (`KUNAI_WORK_BITS`, D307). The challenge names the pin and an hour, and
//! has this process's mark on it, so nothing is kept for it: one answer does
//! for that pin until then, and for no other.

use crate::api::now;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use axum::http::{HeaderMap, StatusCode};
use kunai_core::keys::Seed;
use kunai_core::util::b64url;
use kunai_core::work;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

const GOOD_FOR: u64 = 3600;

pub struct Work {
    secret: [u8; 32],
    pub asked: AtomicU64,
    pub done: AtomicU64,
}

impl Default for Work {
    fn default() -> Self {
        Work { secret: Seed::generate().owner_key(0), asked: 0.into(), done: 0.into() }
    }
}

impl Work {
    /// The mark is a hash of a hash, so that nobody can go on from it to the
    /// mark of something longer.
    fn challenge(&self, pin: &str, until: u64, bits: u32) -> String {
        let what = format!("{pin}.{until}.{bits}");
        let inner = Sha256::new().chain_update(self.secret).chain_update(&what).finalize();
        let mark = Sha256::new().chain_update(self.secret).chain_update(inner).finalize();
        format!("{what}.{}", b64url(&mark))
    }

    /// Whether this answer is one of ours for this pin, in time and right.
    fn right(&self, answer: &str, pin: &str, bits: u32) -> bool {
        let Some(challenge) = work::check(answer, bits) else { return false };
        let mut p = challenge.split('.');
        let (Some(p0), Some(until)) = (p.next(), p.next().and_then(|t| t.parse().ok())) else { return false };
        p0 == pin && until >= now() && challenge == self.challenge(pin, until, bits)
    }
}

/// Refuse a write to `pin` that comes without its work, if any is asked for.
pub fn check(s: &AppState, headers: &HeaderMap, pin: &str) -> ApiResult<()> {
    let bits = s.cfg.work_bits;
    if bits == 0 || s.canary.is(pin) || s.db.claim_of(pin)?.is_some() {
        return Ok(());
    }
    ask(s, headers, pin)
}

/// The same, whatever the pin is.
pub fn ask(s: &AppState, headers: &HeaderMap, pin: &str) -> ApiResult<()> {
    let bits = s.cfg.work_bits;
    if bits == 0 || headers.get(work::HEADER).and_then(|h| h.to_str().ok()).is_some_and(|a| s.work.right(a, pin, bits)) {
        if bits > 0 {
            s.work.done.fetch_add(1, Relaxed);
        }
        return Ok(());
    }
    s.work.asked.fetch_add(1, Relaxed);
    let mut e = ApiError::new(
        StatusCode::PRECONDITION_REQUIRED,
        "work_required",
        "this instance asks for a little computing before it takes a pin without an account; this client does not know how: update it, or link the pin to an account",
    );
    e.extra = Some(json!({ "challenge": s.work.challenge(pin, now() + GOOD_FOR, bits), "bits": bits }));
    Err(e)
}
