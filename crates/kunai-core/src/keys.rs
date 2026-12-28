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
    format!("kunai/v2/pin/{index}")
}
pub fn info_enc(index: u64, epoch: u64) -> String {
    format!("kunai/v2/enc/{index}/{epoch}")
}
pub fn info_own(index: u64) -> String {
    format!("kunai/v2/own/{index}")
}
/// One spelling for each agent, and a name that is no option of a command.
pub fn agent_name(name: &str) -> Result<()> {
    let ok = (1..=64).contains(&name.len()) && !name.starts_with('-') && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok { Ok(()) } else { Err(Error::Invalid("an agent's name is 1 to 64 lowercase letters, digits and -, and does not begin with -".into())) }
}
pub fn info_agent(name: &str) -> String {
    format!("kunai/v4/agent/{name}")
}
pub fn info_node(epoch: u64, name: &str) -> String {
    format!("kunai/v2/node/{epoch}/{name}")
}
pub const INFO_SEAL: &str = "kunai/v2/seal";
pub const INFO_TAG: &str = "kunai/v2/tag";
pub const INFO_META: &str = "kunai/v2/meta";
pub const INFO_PROFILE: &str = "kunai/v2/profile";

/// HKDF-SHA256 with no salt and 32 bytes of output.
pub fn hkdf32(ikm: &[u8], info: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    Hkdf::<Sha256>::new(None, ikm).expand(info.as_bytes(), &mut out).expect("32 bytes is a valid HKDF-SHA256 output length");
    out
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("system randomness unavailable");
    b
}

/// 32 secret bytes. Overwritten when dropped, compared in constant time.
///
/// Copies that Rust makes when it moves a value are not overwritten, nor what
/// a caller copied out: this shortens the time a key lies in memory, and does
/// not end it (docs/threat-model.md).
#[derive(Clone)]
pub(crate) struct Secret(pub(crate) [u8; 32]);

impl Drop for Secret {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.0);
    }
}
impl PartialEq for Secret {
    fn eq(&self, o: &Self) -> bool {
        subtle::ConstantTimeEq::ct_eq(&self.0[..], &o.0[..]).into()
    }
}
impl Eq for Secret {}

/// Prefix of a seed written as text (key files, exports).
pub const SEED_TEXT_PREFIX: &str = "kunai-seed-v1:";
/// After the text of a seed that `kunai key agent` made. It is no part of the
/// key: it tells the program that reads it whose it is.
pub const AGENT_MARK: &str = "#agent";

/// The 32-byte root secret. Never leaves the device except as an export
/// file or wrapped under a passkey.
#[derive(Clone)]
pub struct Seed(Secret);

impl std::fmt::Debug for Seed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Seed(..)")
    }
}

impl Seed {
    pub fn generate() -> Self {
        Seed(Secret(random_bytes()))
    }
    pub fn from_bytes(b: [u8; 32]) -> Self {
        Seed(Secret(b))
    }
    pub fn from_slice(b: &[u8]) -> Result<Self> {
        Ok(Seed(Secret(b.try_into().map_err(|_| Error::Encoding("seed must be 32 bytes".into()))?)))
    }
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0.0
    }
    /// Text form used by the key file and `KUNAI_SEED`.
    /// `kunai-seed-v1:<base64url>`. The prefix makes a pasted key file
    /// recognizable to secret scanners, kunai's own included.
    pub fn to_text(&self) -> String {
        format!("{SEED_TEXT_PREFIX}{}", b64url(&self.0.0))
    }
    /// [`Seed::to_text`] of an agent's seed, which says that it is one.
    pub fn to_agent_text(&self) -> String {
        format!("{}{AGENT_MARK}", self.to_text())
    }
    /// Whether this text says that its seed is an agent's.
    pub fn is_agent_text(s: &str) -> bool {
        s.trim().ends_with(AGENT_MARK)
    }
    /// Accepts the prefixed form, with the mark of an agent's seed or without,
    /// and, for key files written before it, the bare base64url form.
    pub fn from_text(s: &str) -> Result<Self> {
        let s = s.trim();
        let s = s.strip_suffix(AGENT_MARK).unwrap_or(s);
        Ok(Seed(Secret(key_from_b64url(s.strip_prefix(SEED_TEXT_PREFIX).unwrap_or(s))?)))
    }
    pub fn pin_key(&self, index: u64) -> PinKey {
        PinKey::from_secret(hkdf32(&self.0.0, &info_pin(index)))
    }
    /// The root node key of pin `index` in `epoch`: it opens everything of
    /// the pin that was sealed in that epoch.
    pub fn root_key(&self, index: u64, epoch: u64) -> NodeKey {
        NodeKey::new(self.pin_key(index).public(), epoch, hkdf32(&self.0.0, &info_enc(index, epoch)))
    }
    /// The key of notes only the pin's owner reads.
    pub fn owner_key(&self, index: u64) -> [u8; 32] {
        hkdf32(&self.0.0, &info_own(index))
    }
    /// The seed of one agent of this seed's owner, by the name they gave it. It
    /// is a seed like any other, and does not lead back here.
    pub fn agent(&self, name: &str) -> Result<Seed> {
        agent_name(name)?;
        Ok(Seed(Secret(hkdf32(&self.0.0, &info_agent(name)))))
    }
    /// The account key. Also reserved for author signatures.
    pub fn profile_key(&self) -> PinKey {
        PinKey::from_secret(hkdf32(&self.0.0, INFO_PROFILE))
    }
}

/// First bytes of a node's tag key: what a tree block says about a child in
/// the clear.
pub type Tag = [u8; 8];

/// The key of one directory or file of a pin. It gives the keys of
/// everything below it and says nothing about what is above or beside it.
#[derive(Clone)]
pub struct NodeKey {
    /// The pin's public key, bound into everything sealed under this key.
    pub pin: [u8; 32],
    /// This node's own epoch: `enc.epoch` for the root, `entry.epoch` below.
    pub epoch: u64,
    key: Secret,
    /// How many times [`NodeKey::child`] led here. Not part of the key.
    depth: u16,
    /// Whether what is sealed under it from here on is compressed first. Not
    /// part of the key, and nothing to a reader.
    squeeze: bool,
}

impl PartialEq for NodeKey {
    fn eq(&self, o: &Self) -> bool {
        self.pin == o.pin && self.epoch == o.epoch && self.key == o.key
    }
}
impl Eq for NodeKey {}

impl std::fmt::Debug for NodeKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NodeKey(..)")
    }
}

impl NodeKey {
    pub fn new(pin: [u8; 32], epoch: u64, key: [u8; 32]) -> Self {
        NodeKey { pin, epoch, key: Secret(key), depth: 0, squeeze: false }
    }
    /// The same key, for building blocks that are compressed or are not. A key
    /// says no unless told: [`crate::build::root_key`] knows what the pin's
    /// owner wants, and the keys below follow the one above.
    pub fn squeezing(mut self, on: bool) -> Self {
        self.squeeze = on;
        self
    }
    pub fn squeezes(&self) -> bool {
        self.squeeze
    }
    pub fn depth(&self) -> usize {
        self.depth.into()
    }
    /// The key itself, for wrapping it in a grant.
    pub fn secret(&self) -> &[u8; 32] {
        &self.key.0
    }
    /// The key of the child `name`, whose entry has `epoch`.
    pub fn child(&self, name: &str, epoch: u64) -> NodeKey {
        NodeKey { pin: self.pin, epoch, key: Secret(hkdf32(&self.key.0, &info_node(epoch, name))), depth: self.depth.saturating_add(1), squeeze: self.squeeze }
    }
    /// What this node's blocks are sealed under.
    pub fn seal_key(&self) -> [u8; 32] {
        hkdf32(&self.key.0, INFO_SEAL)
    }
    /// This node's tag in its directory's block.
    pub fn tag(&self) -> Tag {
        hkdf32(&self.key.0, INFO_TAG)[..8].try_into().unwrap()
    }
    /// What decides where a large file is cut (see [`crate::cut`]): a table for
    /// the rolling hash, and the key of the function that ranks positions.
    pub fn cut_keys(&self) -> ([u8; 2048], [u8; 32]) {
        let mut table = [0; 2048];
        Hkdf::<Sha256>::new(None, &self.key.0).expand(b"kunai/v4/cut/table", &mut table).expect("under 255 hashes");
        (table, hkdf32(&self.key.0, "kunai/v4/cut/key"))
    }
    /// What a version's metadata is sealed under. Only of use on a root key.
    pub fn meta_key(&self) -> [u8; 32] {
        hkdf32(&self.key.0, INFO_META)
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
    vk.verify_strict(msg, &ed25519_dalek::Signature::from_bytes(&sig)).map_err(|_| Error::Signature(what))
}

#[cfg(test)]
mod seed_text_tests {
    use super::*;

    #[test]
    fn seed_text_round_trips_and_reads_old_files() {
        let s = Seed::generate();
        let t = s.to_text();
        assert!(t.starts_with(SEED_TEXT_PREFIX) && t.len() == SEED_TEXT_PREFIX.len() + 43);
        assert_eq!(Seed::from_text(&t).unwrap().as_bytes(), s.as_bytes());
        // Key files written before the prefix existed: bare base64url.
        let bare = t.strip_prefix(SEED_TEXT_PREFIX).unwrap();
        assert_eq!(Seed::from_text(bare).unwrap().as_bytes(), s.as_bytes());
        assert_eq!(Seed::from_text(&format!("{t}\n")).unwrap().as_bytes(), s.as_bytes());
        assert!(Seed::from_text("kunai-seed-v2:abc").is_err());
        // An agent's says so, and is the same key.
        let a = s.to_agent_text();
        assert_eq!(Seed::from_text(&format!("{a}\n")).unwrap().as_bytes(), s.as_bytes());
        assert!(Seed::is_agent_text(&format!("{a}\n")) && !Seed::is_agent_text(&t));
        assert!(Seed::from_text(&format!("{t}#other")).is_err() && Seed::from_text(&format!("{a}{AGENT_MARK}")).is_err());
        // A key file is something the scanner recognizes.
        assert_eq!(crate::scan::scan(&t).iter().map(|f| f.kind).collect::<Vec<_>>(), vec!["Kunai key"]);
    }
}
