//! The seed and everything derived from it.
//!
//! Every key derives from one 32-byte seed with HKDF-SHA256, no salt, the
//! info strings below, and 32 bytes of output.

use crate::pinid::PinId;
use crate::util::{b64url, key_from_b64url};
use crate::{Error, Result};
use ed25519_dalek::{Signer, SigningKey};
use hkdf::Hkdf;
use sha2::Sha256;

pub fn info_pin(index: u64) -> String {
    format!("kunai/v1/pin/{index}")
}
pub fn info_enc(index: u64, epoch: u64) -> String {
    format!("kunai/v1/enc/{index}/{epoch}")
}
pub fn info_link(index: u64, generation: u64) -> String {
    format!("kunai/v1/link/{index}/{generation}")
}
pub const INFO_PROFILE: &str = "kunai/v1/profile";

/// HKDF-SHA256 with no salt and 32 bytes of output.
pub fn hkdf32(ikm: &[u8], info: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    Hkdf::<Sha256>::new(None, ikm)
        .expand(info.as_bytes(), &mut out)
        .expect("32 bytes is a valid HKDF-SHA256 output length");
    out
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("system randomness unavailable");
    b
}

/// The 32-byte root secret. Never leaves the device except as an export
/// file or wrapped under a passkey.
#[derive(Clone)]
pub struct Seed([u8; 32]);

impl std::fmt::Debug for Seed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Seed(..)")
    }
}

impl Seed {
    pub fn generate() -> Self {
        Seed(random_bytes())
    }
    pub fn from_bytes(b: [u8; 32]) -> Self {
        Seed(b)
    }
    pub fn from_slice(b: &[u8]) -> Result<Self> {
        Ok(Seed(b.try_into().map_err(|_| Error::Encoding("seed must be 32 bytes".into()))?))
    }
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
    /// Text form used by the key file and `KUNAI_SEED`.
    pub fn to_text(&self) -> String {
        b64url(&self.0)
    }
    pub fn from_text(s: &str) -> Result<Self> {
        Ok(Seed(key_from_b64url(s)?))
    }
    pub fn pin_key(&self, index: u64) -> PinKey {
        PinKey::from_secret(hkdf32(&self.0, &info_pin(index)))
    }
    pub fn content_key(&self, index: u64, epoch: u64) -> [u8; 32] {
        hkdf32(&self.0, &info_enc(index, epoch))
    }
    pub fn link_key(&self, index: u64, generation: u64) -> [u8; 32] {
        hkdf32(&self.0, &info_link(index, generation))
    }
    /// Reserved for author signatures. Unused in v1.
    pub fn profile_key(&self) -> PinKey {
        PinKey::from_secret(hkdf32(&self.0, INFO_PROFILE))
    }
}

/// An Ed25519 signing key for one pin.
#[derive(Clone)]
pub struct PinKey(SigningKey);

impl PinKey {
    /// The 32-byte HKDF output is used as the Ed25519 secret seed.
    pub fn from_secret(secret: [u8; 32]) -> Self {
        PinKey(SigningKey::from_bytes(&secret))
    }
    pub fn public(&self) -> [u8; 32] {
        self.0.verifying_key().to_bytes()
    }
    pub fn pin_id(&self) -> PinId {
        PinId::from_public(self.public())
    }
    pub fn sign(&self, msg: &[u8]) -> [u8; 64] {
        self.0.sign(msg).to_bytes()
    }
}

/// Verify an Ed25519 signature (strict: rejects malleable and small-order forms).
pub fn verify_sig(public: &[u8; 32], msg: &[u8], sig: &[u8], what: &'static str) -> Result<()> {
    let vk = ed25519_dalek::VerifyingKey::from_bytes(public).map_err(|_| Error::Signature(what))?;
    let sig: [u8; 64] = sig.try_into().map_err(|_| Error::Signature(what))?;
    vk.verify_strict(msg, &ed25519_dalek::Signature::from_bytes(&sig))
        .map_err(|_| Error::Signature(what))
}
