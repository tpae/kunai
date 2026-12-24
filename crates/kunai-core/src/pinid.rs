//! Pin IDs: the pin's Ed25519 public key in standard IPNS name form.
//!
//! CIDv1, `libp2p-key` codec (0x72), identity multihash of the
//! protobuf-encoded public key, multibase base36 (`k` prefix).

use crate::util::{base36_decode, base36_encode};
use crate::{Error, Result};

pub const LIBP2P_KEY: u8 = 0x72;

/// libp2p `PublicKey` protobuf for Ed25519: field 1 (KeyType) = 1, field 2 (Data) = key.
pub fn libp2p_public_key_proto(public: &[u8; 32]) -> [u8; 36] {
    let mut out = [0u8; 36];
    out[..4].copy_from_slice(&[0x08, 0x01, 0x12, 0x20]);
    out[4..].copy_from_slice(public);
    out
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PinId([u8; 32]);

impl PinId {
    pub fn from_public(public: [u8; 32]) -> Self {
        PinId(public)
    }
    pub fn from_slice(b: &[u8]) -> Result<Self> {
        Ok(PinId(b.try_into().map_err(|_| Error::Record("pin key must be 32 bytes".into()))?))
    }
    pub fn public(&self) -> &[u8; 32] {
        &self.0
    }
    /// CID bytes: 0x01 0x72 0x00 0x24 <36-byte protobuf key>.
    pub fn cid_bytes(&self) -> Vec<u8> {
        let mut out = vec![0x01, LIBP2P_KEY, 0x00, 36];
        out.extend_from_slice(&libp2p_public_key_proto(&self.0));
        out
    }
    /// Routing key used for IPNS in the DHT: `/ipns/` + multihash bytes.
    pub fn routing_key(&self) -> Vec<u8> {
        let mut k = b"/ipns/".to_vec();
        k.extend_from_slice(&self.cid_bytes()[2..]);
        k
    }
    pub fn parse(s: &str) -> Result<Self> {
        let s = s.trim();
        let rest = s.strip_prefix('k').ok_or_else(|| Error::Encoding("pin id must start with k".into()))?;
        // Ours have 62 characters, and base36 takes the square of its length.
        if rest.len() > 80 {
            return Err(Error::Encoding("too long for a pin ID".into()));
        }
        let b = base36_decode(rest)?;
        let prefix = [0x01, LIBP2P_KEY, 0x00, 36, 0x08, 0x01, 0x12, 0x20];
        if b.len() != 40 || b[..8] != prefix {
            return Err(Error::Encoding("not an Ed25519 IPNS name".into()));
        }
        PinId::from_slice(&b[8..])
    }
}

impl std::fmt::Display for PinId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "k{}", base36_encode(&self.cid_bytes()))
    }
}

impl std::fmt::Debug for PinId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PinId({self})")
    }
}

impl std::str::FromStr for PinId {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        PinId::parse(s)
    }
}
