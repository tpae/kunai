//! Request bodies: one DAG-CBOR map with a byte field per block or record.

use crate::records::{from_cbor_strict, to_cbor};
use crate::{Error, MAX_BLOCK, Result, SCHEMA};
use serde::{Deserialize, Serialize};

/// Body of `POST /api/v1/publish` and `POST /api/v1/revoke`.
/// A revoke carries no content or version.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct PublishBody {
    pub schema: u64,
    #[serde(with = "serde_bytes")]
    pub content: Option<Vec<u8>>,
    #[serde(with = "serde_bytes")]
    pub version: Option<Vec<u8>>,
    #[serde(with = "serde_bytes")]
    pub head: Vec<u8>,
    #[serde(with = "serde_bytes")]
    pub ipns: Vec<u8>,
}

/// Body of `POST /api/v1/unpin`: one signed command.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct CommandBody {
    pub schema: u64,
    #[serde(with = "serde_bytes")]
    pub command: Vec<u8>,
}

pub const MAX_BODY: usize = MAX_BLOCK + 256 * 1024;

impl PublishBody {
    pub fn encode(&self) -> Vec<u8> {
        to_cbor(self)
    }
    pub fn decode(b: &[u8]) -> Result<Self> {
        if b.len() > MAX_BODY {
            return Err(Error::TooLarge("request body".into()));
        }
        let v: Self = serde_ipld_dagcbor::from_slice(b).map_err(|e| Error::Record(e.to_string()))?;
        if v.schema != SCHEMA {
            return Err(Error::Record("unsupported schema".into()));
        }
        Ok(v)
    }
}

impl CommandBody {
    pub fn encode(&self) -> Vec<u8> {
        to_cbor(self)
    }
    pub fn decode(b: &[u8]) -> Result<Self> {
        from_cbor_strict(b)
    }
}
