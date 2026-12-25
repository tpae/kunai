//! CIDs: CIDv1, sha2-256. Content blocks use the `raw` codec, records use
//! `dag-cbor`.

use crate::{Error, Result};
use ipld_core::cid::multihash::Multihash;
pub use ipld_core::cid::{Cid, Version};
use sha2::{Digest, Sha256};

pub const RAW: u64 = 0x55;
pub const DAG_CBOR: u64 = 0x71;
pub const SHA2_256: u64 = 0x12;

pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

pub fn cid_of(codec: u64, bytes: &[u8]) -> Cid {
    let mh = Multihash::<64>::wrap(SHA2_256, &sha256(bytes)).expect("32-byte digest fits");
    Cid::new_v1(codec, mh)
}

/// Whether a CID holds its bytes itself and names no block.
pub fn is_identity(cid: &Cid) -> bool {
    cid.hash().code() == 0
}

pub fn raw_cid(bytes: &[u8]) -> Cid {
    cid_of(RAW, bytes)
}

pub fn cbor_cid(bytes: &[u8]) -> Cid {
    cid_of(DAG_CBOR, bytes)
}

/// Check that `bytes` hash to `cid`. Only CIDv1 sha2-256 is accepted.
pub fn check(cid: &Cid, bytes: &[u8]) -> Result<()> {
    if cid.version() != ipld_core::cid::Version::V1 || cid.hash().code() != SHA2_256 {
        return Err(Error::Hash(format!("unsupported CID {cid}")));
    }
    if cid.hash().digest() != sha256(bytes) {
        return Err(Error::Hash(format!("bytes do not match {cid}")));
    }
    Ok(())
}

/// Longest text of a CID that is looked at. Ours have 59 characters; the time
/// to decode some other bases grows with the square of the length.
pub const MAX_TEXT: usize = 128;

pub fn parse(s: &str) -> Result<Cid> {
    let s = s.trim();
    if s.len() > MAX_TEXT {
        return Err(Error::Encoding("too long for a CID".into()));
    }
    let c: Cid = s.parse().map_err(|e| Error::Encoding(format!("cid: {e}")))?;
    if c.version() != ipld_core::cid::Version::V1 || c.hash().code() != SHA2_256 {
        return Err(Error::Encoding("only CIDv1 sha2-256 is supported".into()));
    }
    if c.codec() != RAW && c.codec() != DAG_CBOR {
        return Err(Error::Encoding("unsupported codec".into()));
    }
    Ok(c)
}
