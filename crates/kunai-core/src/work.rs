//! Proof of work (D307): what an instance under a flood may ask of a pin that
//! has no account. It names a challenge, and takes the pin with a number for
//! which SHA-256 of the two begins with so many zero bits. The answer is a
//! request header; nothing of it is in a record.

use crate::error::{Error, Result};
use sha2::{Digest, Sha256};

/// The request header with the answer: `<challenge>.<number>`.
pub const HEADER: &str = "Kunai-Work";
/// More than this no client does: at about a million tries a second it is a minute.
pub const MAX_BITS: u32 = 26;

fn zeros(start: &[u8; 32], number: u64) -> u32 {
    let mut h = Sha256::new();
    h.update(start);
    h.update(number.to_le_bytes());
    let d: [u8; 32] = h.finalize().into();
    u128::from_be_bytes(d[..16].try_into().unwrap_or_default()).leading_zeros()
}

/// Try `count` numbers from `from` on. The answer, if one of them is right.
pub fn attempt(challenge: &str, bits: u32, from: u64, count: u64) -> Result<Option<String>> {
    if bits > MAX_BITS {
        return Err(Error::Invalid(format!("the instance asks for more work ({bits} bits) than this client does ({MAX_BITS})")));
    }
    let start: [u8; 32] = Sha256::digest(challenge).into();
    Ok((from..from.saturating_add(count)).find(|n| zeros(&start, *n) >= bits).map(|n| format!("{challenge}.{n}")))
}

/// Work until it is done.
pub fn solve(challenge: &str, bits: u32) -> Result<String> {
    attempt(challenge, bits, 0, u64::MAX)?.ok_or_else(|| Error::Invalid("no answer to the challenge".into()))
}

/// The challenge of an answer that has its bits.
pub fn check(answer: &str, bits: u32) -> Option<&str> {
    let (challenge, n) = answer.rsplit_once('.')?;
    let n: u64 = n.parse().ok()?;
    let start: [u8; 32] = Sha256::digest(challenge).into();
    (zeros(&start, n) >= bits).then_some(challenge)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_has_its_bits_and_fits_its_challenge_only() {
        let a = solve("a.b.c", 12).unwrap();
        assert_eq!(check(&a, 12), Some("a.b.c"));
        assert_eq!(check(&a.replace("a.b", "a.x"), 12), None);
        assert_eq!(check("a.b.c.x", 0), None);
        assert_eq!(check("", 0), None);
        // In pieces it finds the same.
        let n: u64 = a.rsplit_once('.').unwrap().1.parse().unwrap();
        assert_eq!(attempt("a.b.c", 12, 0, n).unwrap(), None);
        assert_eq!(attempt("a.b.c", 12, n, 1).unwrap(), Some(a));
        assert!(attempt("a", MAX_BITS + 1, 0, 1).is_err());
        assert_eq!(solve("a", 0).unwrap(), "a.0");
    }
}
