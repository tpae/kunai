//! XChaCha20-Poly1305 sealing and the associated-data rules.
//!
//! A sealed value is a 24-byte random nonce followed by ciphertext and tag.
//! Associated data always starts with a purpose tag so that content,
//! metadata and wrapped keys can never be swapped for each other.

use crate::keys::random_bytes;
use crate::{Error, Result};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};

pub const ALG: &str = "xchacha20poly1305";
pub const NONCE_LEN: usize = 24;

pub const AD_CONTENT: &[u8] = b"kunai/v1/content";
pub const AD_META: &[u8] = b"kunai/v1/meta";
pub const AD_WRAP: &[u8] = b"kunai/v1/wrap";

fn ad(tag: &[u8], pin: &[u8; 32], nums: &[u64]) -> Vec<u8> {
    let mut v = Vec::with_capacity(tag.len() + 32 + 8 * nums.len());
    v.extend_from_slice(tag);
    v.extend_from_slice(pin);
    for n in nums {
        v.extend_from_slice(&n.to_be_bytes());
    }
    v
}

/// Content block: tag ‖ pin public key ‖ version number (u64 BE).
pub fn ad_content(pin: &[u8; 32], n: u64) -> Vec<u8> {
    ad(AD_CONTENT, pin, &[n])
}
/// Encrypted metadata: tag ‖ pin public key ‖ version number (u64 BE).
pub fn ad_meta(pin: &[u8; 32], n: u64) -> Vec<u8> {
    ad(AD_META, pin, &[n])
}
/// Wrapped content key: tag ‖ pin public key ‖ epoch (u64 BE) ‖ generation (u64 BE).
pub fn ad_wrap(pin: &[u8; 32], epoch: u64, generation: u64) -> Vec<u8> {
    ad(AD_WRAP, pin, &[epoch, generation])
}

pub fn seal_with_nonce(key: &[u8; 32], nonce: &[u8; NONCE_LEN], ad: &[u8], pt: &[u8]) -> Vec<u8> {
    let c = XChaCha20Poly1305::new_from_slice(key).expect("32-byte key");
    let ct = c
        .encrypt(&XNonce::from(*nonce), Payload { msg: pt, aad: ad })
        .expect("encryption cannot fail for in-memory buffers");
    let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
    out.extend_from_slice(nonce);
    out.extend_from_slice(&ct);
    out
}

/// Seal with a fresh random nonce.
pub fn seal(key: &[u8; 32], ad: &[u8], pt: &[u8]) -> Vec<u8> {
    seal_with_nonce(key, &random_bytes(), ad, pt)
}

pub fn open(key: &[u8; 32], ad: &[u8], sealed: &[u8], what: &'static str) -> Result<Vec<u8>> {
    if sealed.len() < NONCE_LEN + 16 {
        return Err(Error::Decrypt(what));
    }
    let c = XChaCha20Poly1305::new_from_slice(key).expect("32-byte key");
    let nonce: [u8; NONCE_LEN] = sealed[..NONCE_LEN].try_into().unwrap();
    c.decrypt(&XNonce::from(nonce), Payload { msg: &sealed[NONCE_LEN..], aad: ad })
        .map_err(|_| Error::Decrypt(what))
}
