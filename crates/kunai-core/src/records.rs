//! Signed records: version records, head records and commands.
//!
//! Encoding rules:
//! * Every record is deterministic DAG-CBOR. Every field is always present;
//!   an empty optional field is encoded as `null`, never left out.
//! * The signature is over `domain ‖ encoding-without-sig`, where the
//!   encoding is the record with the `sig` field absent. The domain string
//!   separates record kinds signed by the same pin key.
//! * The CID is computed over the signed record (with `sig`).
//! * Decoding is strict: the bytes must re-encode to exactly themselves.

use crate::cids::{Cid, cbor_cid, check};
use crate::keys::{PinKey, verify_sig};
use crate::pinid::PinId;
use crate::{Error, MAX_RECORD, Result, SCHEMA};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

pub const DOMAIN_VERSION: &[u8] = b"kunai/v1/version-record\0";
pub const DOMAIN_HEAD: &[u8] = b"kunai/v1/head-record\0";
pub const DOMAIN_COMMAND: &[u8] = b"kunai/v1/command\0";
pub const DOMAIN_AUTHOR: &[u8] = b"kunai/v1/author\0";

pub fn to_cbor<T: Serialize>(v: &T) -> Vec<u8> {
    serde_ipld_dagcbor::to_vec(v).expect("records always serialize")
}

/// Decode DAG-CBOR and require that it is in canonical form.
pub fn from_cbor_strict<T: Serialize + DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    if bytes.len() > MAX_RECORD {
        return Err(Error::TooLarge("record".into()));
    }
    let v: T = serde_ipld_dagcbor::from_slice(bytes).map_err(|e| Error::Record(e.to_string()))?;
    if to_cbor(&v) != bytes {
        return Err(Error::Record("not canonical DAG-CBOR, or unknown fields".into()));
    }
    Ok(v)
}

/// Public metadata. Encrypted into `enc.meta` for private pins.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct Meta {
    pub title: Option<String>,
    /// Media type: `text/markdown` or `text/plain`.
    pub mime: String,
    /// Language hint for code, such as `rust`. Null for prose.
    pub lang: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Enc {
    pub alg: String,
    pub epoch: u64,
    /// Sealed DAG-CBOR `Meta`.
    #[serde(with = "serde_bytes")]
    pub meta: Vec<u8>,
}

/// Reserved author signature slot. Always null in v1.
///
/// When used, `sig` is the profile key's signature over
/// `DOMAIN_AUTHOR ‖ encoding of the version record with sig absent and
/// author.sig empty`. The pin signature then covers the author signature.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Author {
    #[serde(with = "serde_bytes")]
    pub key: Vec<u8>,
    #[serde(with = "serde_bytes")]
    pub sig: Vec<u8>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct VersionRecord {
    pub schema: u64,
    #[serde(with = "serde_bytes")]
    pub pin: Vec<u8>,
    pub n: u64,
    pub content: Cid,
    pub prev: Option<Cid>,
    pub created: u64,
    pub meta: Option<Meta>,
    pub enc: Option<Enc>,
    pub author: Option<Author>,
    #[serde(with = "serde_bytes", default, skip_serializing_if = "Vec::is_empty")]
    pub sig: Vec<u8>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct WrappedKey {
    pub epoch: u64,
    /// Content key sealed under the link key of the head's generation.
    #[serde(with = "serde_bytes")]
    pub key: Vec<u8>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct HeadRecord {
    pub schema: u64,
    #[serde(with = "serde_bytes")]
    pub pin: Vec<u8>,
    pub seq: u64,
    pub head: Cid,
    pub generation: Option<u64>,
    pub keys: Option<Vec<WrappedKey>>,
    #[serde(with = "serde_bytes", default, skip_serializing_if = "Vec::is_empty")]
    pub sig: Vec<u8>,
}

/// A small signed instruction, such as unpin.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub schema: u64,
    /// `unpin`.
    pub op: String,
    /// The origin of the instance the command is for, as
    /// [`crate::util::origin`] writes it. An instance refuses a command
    /// signed for another origin, so it cannot be replayed elsewhere.
    pub origin: String,
    #[serde(with = "serde_bytes")]
    pub pin: Vec<u8>,
    /// A version record CID, or null for the whole pin.
    pub target: Option<Cid>,
    /// Unix seconds, set by the signer.
    pub ts: u64,
    #[serde(with = "serde_bytes", default, skip_serializing_if = "Vec::is_empty")]
    pub sig: Vec<u8>,
}

/// Shared behaviour of signed records.
pub trait Signed: Serialize + DeserializeOwned + Clone {
    const DOMAIN: &'static [u8];
    const WHAT: &'static str;
    fn sig_mut(&mut self) -> &mut Vec<u8>;
    fn sig(&self) -> &[u8];
    fn pin_bytes(&self) -> &[u8];
    fn schema(&self) -> u64;

    /// The bytes the pin key signs.
    fn signing_bytes(&self) -> Vec<u8> {
        let mut unsigned = self.clone();
        unsigned.sig_mut().clear();
        let mut msg = Self::DOMAIN.to_vec();
        msg.extend(to_cbor(&unsigned));
        msg
    }

    fn sign_with(mut self, key: &PinKey) -> Self {
        self.sig_mut().clear();
        let sig = key.sign(&self.signing_bytes());
        *self.sig_mut() = sig.to_vec();
        self
    }

    fn pin_id(&self) -> Result<PinId> {
        PinId::from_slice(self.pin_bytes())
    }

    /// Check the schema and that the pin key in the record signed it.
    fn verify_sig(&self) -> Result<PinId> {
        if self.schema() != SCHEMA {
            return Err(Error::Record(format!("unsupported schema {}", self.schema())));
        }
        let pin = self.pin_id()?;
        verify_sig(pin.public(), &self.signing_bytes(), self.sig(), Self::WHAT)?;
        Ok(pin)
    }

    fn encode(&self) -> Vec<u8> {
        to_cbor(self)
    }

    fn to_block(&self) -> (Cid, Vec<u8>) {
        let b = self.encode();
        (cbor_cid(&b), b)
    }

    /// Decode strictly, check the bytes against `cid`, check the signature.
    fn decode_verified(cid: &Cid, bytes: &[u8]) -> Result<Self> {
        check(cid, bytes)?;
        if cid.codec() != crate::cids::DAG_CBOR {
            return Err(Error::Record("record CID must use dag-cbor".into()));
        }
        let r: Self = from_cbor_strict(bytes)?;
        r.verify_sig()?;
        Ok(r)
    }
}

macro_rules! signed {
    ($t:ty, $dom:expr, $what:expr) => {
        impl Signed for $t {
            const DOMAIN: &'static [u8] = $dom;
            const WHAT: &'static str = $what;
            fn sig_mut(&mut self) -> &mut Vec<u8> {
                &mut self.sig
            }
            fn sig(&self) -> &[u8] {
                &self.sig
            }
            fn pin_bytes(&self) -> &[u8] {
                &self.pin
            }
            fn schema(&self) -> u64 {
                self.schema
            }
        }
    };
}
signed!(VersionRecord, DOMAIN_VERSION, "version record");
signed!(HeadRecord, DOMAIN_HEAD, "head record");
signed!(Command, DOMAIN_COMMAND, "command");

impl VersionRecord {
    pub fn is_private(&self) -> bool {
        self.enc.is_some()
    }
    /// Structural rules beyond the signature.
    pub fn check_shape(&self) -> Result<()> {
        if self.n == 0 {
            return Err(Error::Record("version numbers start at 1".into()));
        }
        if (self.n == 1) != self.prev.is_none() {
            return Err(Error::Record("only version 1 has no prev".into()));
        }
        if self.content.codec() != crate::cids::RAW {
            return Err(Error::Record("content must be a raw block".into()));
        }
        match (&self.meta, &self.enc) {
            (Some(_), None) | (None, Some(_)) => {}
            _ => return Err(Error::Record("exactly one of meta and enc must be set".into())),
        }
        if let Some(e) = &self.enc {
            if e.alg != crate::crypto::ALG {
                return Err(Error::Record(format!("unknown algorithm {}", e.alg)));
            }
        }
        Ok(())
    }
}

impl HeadRecord {
    pub fn is_private(&self) -> bool {
        self.generation.is_some()
    }
    pub fn check_shape(&self) -> Result<()> {
        if self.generation.is_some() != self.keys.is_some() {
            return Err(Error::Record("generation and keys go together".into()));
        }
        if let Some(keys) = &self.keys {
            for (i, k) in keys.iter().enumerate() {
                if k.epoch != i as u64 {
                    return Err(Error::Record("wrapped keys must list epochs 0..n in order".into()));
                }
            }
        }
        Ok(())
    }
}
