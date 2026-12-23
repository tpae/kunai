//! Passkey backup of the seed. A passkey does not sign records: its PRF
//! output unlocks the seed.
//!
//! From the 32-byte PRF output (salt `PRF_SALT`) two keys are derived:
//! * a wrapping key that seals the keychain `{seed}`: how many pins there
//!   are is the account pin's to say, so that two counts cannot disagree;
//! * an Ed25519 auth key that signs keychain requests to the server.
//!
//! The server stores the sealed keychain under the credential ID together
//! with the auth public key from the first write, and from then on accepts
//! reads and writes only when signed by that key. It cannot read the seed,
//! and nobody without the passkey can read or replace the keychain.

use crate::crypto::{open as aead_open, seal as aead_seal};
use crate::keys::{PinKey, hkdf32, verify_sig};
use crate::records::{from_cbor_strict, to_cbor};
use crate::{Error, Result, SCHEMA};
use serde::{Deserialize, Serialize};

/// The salt passed to the WebAuthn PRF extension (`eval.first`).
pub const PRF_SALT: &[u8] = b"kunai/v1/keychain";
pub const INFO_WRAP: &str = "kunai/v1/keychain/wrap";
pub const INFO_AUTH: &str = "kunai/v1/keychain/auth";
pub const AD_KEYCHAIN: &[u8] = b"kunai/v1/keychain";
pub const DOMAIN_PUT: &[u8] = b"kunai/v1/keychain-put\0";
pub const DOMAIN_GET: &[u8] = b"kunai/v1/keychain-get\0";
pub const MAX_CREDENTIAL: usize = 1023;
pub const MAX_DATA: usize = 1024;

pub struct KeychainKeys {
    wrap: [u8; 32],
    auth: PinKey,
}

impl KeychainKeys {
    pub fn from_prf(prf: &[u8]) -> Result<Self> {
        if prf.len() != 32 {
            return Err(Error::Invalid("PRF output must be 32 bytes".into()));
        }
        Ok(KeychainKeys { wrap: hkdf32(prf, INFO_WRAP), auth: PinKey::from_secret(hkdf32(prf, INFO_AUTH)) })
    }
    pub fn auth_public(&self) -> [u8; 32] {
        self.auth.public()
    }
}

/// The plaintext keychain.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Keychain {
    pub schema: u64,
    #[serde(with = "serde_bytes")]
    pub seed: Vec<u8>,
}

/// The schema of the sealed keychain. 2 also held the next pin index.
pub const KEYCHAIN_SCHEMA: u64 = 3;

fn ad(credential: &[u8]) -> Vec<u8> {
    let mut v = AD_KEYCHAIN.to_vec();
    v.extend_from_slice(credential);
    v
}

pub fn seal(keys: &KeychainKeys, credential: &[u8], seed: &[u8; 32]) -> Vec<u8> {
    let kc = Keychain { schema: KEYCHAIN_SCHEMA, seed: seed.to_vec() };
    aead_seal(&keys.wrap, &ad(credential), &to_cbor(&kc))
}

pub fn open(keys: &KeychainKeys, credential: &[u8], data: &[u8]) -> Result<Keychain> {
    let pt = aead_open(&keys.wrap, &ad(credential), data, "keychain")?;
    #[derive(Deserialize)]
    struct Probe {
        schema: u64,
    }
    match serde_ipld_dagcbor::from_slice::<Probe>(&pt) {
        Ok(Probe { schema: KEYCHAIN_SCHEMA }) => {}
        Ok(Probe { schema }) if schema < KEYCHAIN_SCHEMA => {
            return Err(Error::Record(format!(
                "this passkey's keychain was written by an older kunai (schema {schema}, this one reads {KEYCHAIN_SCHEMA}); use the key file, and make a new passkey"
            )));
        }
        Ok(Probe { schema }) => return Err(Error::Record(format!("this passkey's keychain was written by a newer kunai (schema {schema}, this one reads {KEYCHAIN_SCHEMA})"))),
        Err(e) => return Err(Error::Record(format!("keychain: {e}"))),
    }
    let kc: Keychain = from_cbor_strict(&pt)?;
    if kc.seed.len() != 32 {
        return Err(Error::Record("keychain seed must be 32 bytes".into()));
    }
    Ok(kc)
}

/// Body of `PUT /api/v1/keychain`. `version` is the version the writer last
/// saw (0 to create), so concurrent writers cannot overwrite each other.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct KeychainPut {
    pub schema: u64,
    #[serde(with = "serde_bytes")]
    pub credential: Vec<u8>,
    #[serde(with = "serde_bytes")]
    pub auth_key: Vec<u8>,
    #[serde(with = "serde_bytes")]
    pub data: Vec<u8>,
    pub version: u64,
    pub ts: u64,
    #[serde(with = "serde_bytes", default, skip_serializing_if = "Vec::is_empty")]
    pub sig: Vec<u8>,
}

impl KeychainPut {
    pub fn new(keys: &KeychainKeys, credential: &[u8], data: Vec<u8>, version: u64, ts: u64) -> Self {
        let mut p = KeychainPut {
            schema: SCHEMA,
            credential: credential.to_vec(),
            auth_key: keys.auth_public().to_vec(),
            data,
            version,
            ts,
            sig: vec![],
        };
        p.sig = keys.auth.sign(&p.signing_bytes()).to_vec();
        p
    }
    fn signing_bytes(&self) -> Vec<u8> {
        let mut u = self.clone();
        u.sig.clear();
        let mut m = DOMAIN_PUT.to_vec();
        m.extend(to_cbor(&u));
        m
    }
    pub fn encode(&self) -> Vec<u8> {
        to_cbor(self)
    }
    /// Decode and check the signature against the auth key it carries. The
    /// caller must also check that key against the one already stored.
    pub fn decode_verified(bytes: &[u8], now: u64) -> Result<Self> {
        let p: Self = from_cbor_strict(bytes)?;
        if p.schema != SCHEMA {
            return Err(Error::Record("unsupported schema".into()));
        }
        if p.credential.is_empty() || p.credential.len() > MAX_CREDENTIAL || p.data.len() > MAX_DATA {
            return Err(Error::TooLarge("keychain".into()));
        }
        if now.abs_diff(p.ts) > 300 {
            return Err(Error::Expired("keychain request timestamp".into()));
        }
        let ak: [u8; 32] = p.auth_key.as_slice().try_into().map_err(|_| Error::Record("auth key".into()))?;
        verify_sig(&ak, &p.signing_bytes(), &p.sig, "keychain write")?;
        Ok(p)
    }
}

fn get_message(credential: &[u8], ts: u64) -> Vec<u8> {
    let mut m = DOMAIN_GET.to_vec();
    m.extend_from_slice(&ts.to_be_bytes());
    m.extend_from_slice(credential);
    m
}

/// Signature for `GET /api/v1/keychain`.
pub fn sign_get(keys: &KeychainKeys, credential: &[u8], ts: u64) -> [u8; 64] {
    keys.auth.sign(&get_message(credential, ts))
}

pub fn verify_get(auth_key: &[u8; 32], credential: &[u8], ts: u64, sig: &[u8], now: u64) -> Result<()> {
    if now.abs_diff(ts) > 300 {
        return Err(Error::Expired("keychain request timestamp".into()));
    }
    verify_sig(auth_key, &get_message(credential, ts), sig, "keychain read")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip() {
        let k = KeychainKeys::from_prf(&[9; 32]).unwrap();
        let cred = b"credential-id";
        let data = seal(&k, cred, &[1; 32]);
        assert_eq!(open(&k, cred, &data).unwrap(), Keychain { schema: 3, seed: vec![1; 32] });
        // One from before, which also counted pins, is refused by name.
        #[derive(Serialize)]
        struct Old {
            schema: u64,
            seed: serde_bytes::ByteBuf,
            next: u64,
        }
        let old = aead_seal(&k.wrap, &ad(cred), &to_cbor(&Old { schema: 2, seed: vec![1; 32].into(), next: 5 }));
        let e = open(&k, cred, &old).unwrap_err().to_string();
        assert!(e.contains("schema 2") && e.contains("older kunai"), "{e}");
        assert!(open(&k, b"other", &data).is_err(), "bound to the credential");
        assert!(open(&KeychainKeys::from_prf(&[8; 32]).unwrap(), cred, &data).is_err());
        let p = KeychainPut::new(&k, cred, data, 0, 1000);
        assert!(KeychainPut::decode_verified(&p.encode(), 1000).is_ok());
        assert!(KeychainPut::decode_verified(&p.encode(), 2000).is_err(), "stale");
        let mut bad = p.clone();
        bad.version = 7;
        assert!(KeychainPut::decode_verified(&bad.encode(), 1000).is_err());
        let s = sign_get(&k, cred, 1000);
        assert!(verify_get(&k.auth_public(), cred, 1000, &s, 1100).is_ok());
        assert!(verify_get(&k.auth_public(), b"x", 1000, &s, 1100).is_err());
    }
}
