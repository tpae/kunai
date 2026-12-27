//! Request bodies: one DAG-CBOR map with a byte field per block or record.

use crate::cids::{Cid, cbor_cid};
use crate::records::{check_schema, from_cbor_strict, to_cbor, wrong_schema};
use crate::{Error, MAX_BLOCK, Result, SCHEMA};
use serde::{Deserialize, Serialize};

/// Body of `POST /api/v1/publish`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct PublishBody {
    pub schema: u64,
    #[serde(with = "serde_bytes")]
    pub content: Option<Vec<u8>>,
    #[serde(with = "serde_bytes")]
    pub version: Vec<u8>,
    #[serde(with = "serde_bytes")]
    pub head: Vec<u8>,
    #[serde(with = "serde_bytes")]
    pub ipns: Vec<u8>,
}

/// Body of `POST /api/v1/unpin`, `grants/list`, `grants/revoke` and
/// `usage`: one signed command.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct CommandBody {
    pub schema: u64,
    #[serde(with = "serde_bytes")]
    pub command: Vec<u8>,
}

pub const MAX_BODY: usize = MAX_BLOCK + crate::MAX_HEAD + 256 * 1024;

/// Most blocks in one staging request.
pub const MAX_STAGE_BLOCKS: usize = 64;
/// Largest staging request body: 16 full blocks' worth plus framing. A
/// batch of small blocks is limited by count, a batch of chunks by bytes.
pub const MAX_STAGE_BODY: usize = 16 * MAX_BLOCK + 64 * 1024;
/// The header of `POST /api/v1/stage/car` that carries the signed staging
/// command, in unpadded base64url. The body is a CAR stream whose header
/// names every block in it, in order: the command's `target` is
/// [`batch_target`] of that list, so it covers exactly those blocks and is
/// checked before the first one is read.
pub const COMMAND_HEADER: &str = "kunai-command";
/// The header of a staging request that says what the version it is for adds
/// up to: `files=<n>; bytes=<n>; largest=<n>`, each optional.
pub const UPLOAD_HEADER: &str = "kunai-upload";
/// Most blocks, and most bytes before compression, in one staged stream.
pub const MAX_CAR_BLOCKS: usize = 10_000;
pub const MAX_CAR_BYTES: usize = 128 << 20;

/// Largest body of a batch publish.
pub const MAX_BATCH_BODY: usize = 16 * MAX_BLOCK;

/// One version of a batch publish: its record, and its content if it is a
/// single file.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct BatchVersion {
    #[serde(with = "serde_bytes")]
    pub content: Option<Vec<u8>>,
    #[serde(with = "serde_bytes")]
    pub version: Vec<u8>,
}

/// Body of `POST /api/v1/publish/batch`: any number of versions, parents
/// before children, one head record that says where every name points now,
/// and one IPNS record. (With a head of schema 2: a line of versions on top
/// of the pin's head.)
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct BatchBody {
    pub schema: u64,
    pub versions: Vec<BatchVersion>,
    #[serde(with = "serde_bytes")]
    pub head: Vec<u8>,
    #[serde(with = "serde_bytes")]
    pub ipns: Vec<u8>,
}

impl BatchBody {
    pub fn encode(&self) -> Vec<u8> {
        to_cbor(self)
    }
    pub fn decode(b: &[u8]) -> Result<Self> {
        let v: Self = decode_capped(b, MAX_BATCH_BODY)?;
        if v.schema != SCHEMA {
            return Err(wrong_schema(v.schema));
        }
        Ok(v)
    }
}

/// Most CIDs in one `have` question.
pub const MAX_HAVE: usize = 10_000;

/// The `target` a staging or `have` command signs: the dag-cbor CID of the
/// list of CIDs it carries, in order. The signature thus covers exactly the
/// blocks (each checked against its CID) of the request.
pub fn batch_target(cids: &[Cid]) -> Cid {
    cbor_cid(&to_cbor(&cids.to_vec()))
}

/// Body of `POST /api/v1/stage`: blocks for a pin's next publish. `command`
/// is a signed [`crate::records::Command`] with op `stage`, the instance
/// origin, and `target` = [`batch_target`] of `cids`. `blocks[i]` must hash
/// to `cids[i]`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct StageBody {
    pub schema: u64,
    #[serde(with = "serde_bytes")]
    pub command: Vec<u8>,
    pub cids: Vec<Cid>,
    pub blocks: Vec<serde_bytes::ByteBuf>,
}

/// Body of `POST /api/v1/have`: which of `cids` does this pin already
/// reference (or have staged)? `command` has op `have` and `target` =
/// [`batch_target`] of `cids`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct HaveBody {
    pub schema: u64,
    #[serde(with = "serde_bytes")]
    pub command: Vec<u8>,
    pub cids: Vec<Cid>,
}

/// Body of `POST /api/v1/prune`: versions no name of the pin reaches, to be
/// removed. `command` has op `prune` and `target` = [`batch_target`] of
/// `versions`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct PruneBody {
    pub schema: u64,
    #[serde(with = "serde_bytes")]
    pub command: Vec<u8>,
    pub versions: Vec<Cid>,
}

/// Body of `POST /api/v1/claim`: one [`crate::records::Claim`].
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ClaimBody {
    pub schema: u64,
    #[serde(with = "serde_bytes")]
    pub claim: Vec<u8>,
}

/// Decode, naming the protocol version first when it is another one.
fn decode_any<T: serde::de::DeserializeOwned>(b: &[u8]) -> Result<T> {
    check_schema(b)?;
    serde_ipld_dagcbor::from_slice(b).map_err(|e| Error::Record(e.to_string()))
}

fn decode_capped<T: Serialize + serde::de::DeserializeOwned>(b: &[u8], cap: usize) -> Result<T> {
    if b.len() > cap {
        return Err(Error::TooLarge("request body".into()));
    }
    let v: T = decode_any(b)?;
    if to_cbor(&v) != b {
        return Err(Error::Record("not canonical DAG-CBOR, or unknown fields".into()));
    }
    Ok(v)
}

/// Body of `POST /api/v1/proofs`: a timestamp of a version (`ots`). `command`
/// is a signed [`crate::records::Command`] with op `proof` and `target` =
/// [`batch_target`] of the version and the raw CID of the proof.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ProofBody {
    pub schema: u64,
    #[serde(with = "serde_bytes")]
    pub command: Vec<u8>,
    pub version: Cid,
    #[serde(with = "serde_bytes")]
    pub proof: Vec<u8>,
}

impl ProofBody {
    pub fn encode(&self) -> Vec<u8> {
        to_cbor(self)
    }
    pub fn decode(b: &[u8]) -> Result<Self> {
        let v: Self = decode_capped(b, crate::ots::MAX_PROOF + 4096)?;
        if v.schema == SCHEMA { Ok(v) } else { Err(Error::Record(format!("schema {} where {SCHEMA} was expected", v.schema))) }
    }
}

/// Body of `POST /api/v1/grants`: one signed [`crate::grant::Grant`].
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct GrantBody {
    pub schema: u64,
    #[serde(with = "serde_bytes")]
    pub grant: Vec<u8>,
}

impl GrantBody {
    pub fn encode(&self) -> Vec<u8> {
        to_cbor(self)
    }
    pub fn decode(b: &[u8]) -> Result<Self> {
        from_cbor_strict(b)
    }
}

impl StageBody {
    pub fn encode(&self) -> Vec<u8> {
        to_cbor(self)
    }
    pub fn decode(b: &[u8]) -> Result<Self> {
        let v: Self = decode_capped(b, MAX_STAGE_BODY)?;
        if v.schema != SCHEMA || v.cids.len() != v.blocks.len() || v.cids.len() > MAX_STAGE_BLOCKS {
            return Err(Error::Record(format!("a staging request has one block per CID, at most {MAX_STAGE_BLOCKS}")));
        }
        Ok(v)
    }
}

impl HaveBody {
    pub fn encode(&self) -> Vec<u8> {
        to_cbor(self)
    }
    pub fn decode(b: &[u8]) -> Result<Self> {
        let v: Self = decode_capped(b, MAX_HAVE * 48 + 64 * 1024)?;
        if v.schema != SCHEMA || v.cids.len() > MAX_HAVE {
            return Err(Error::Record(format!("at most {MAX_HAVE} CIDs per question")));
        }
        Ok(v)
    }
}

impl PruneBody {
    pub fn encode(&self) -> Vec<u8> {
        to_cbor(self)
    }
    pub fn decode(b: &[u8]) -> Result<Self> {
        let v: Self = decode_capped(b, MAX_HAVE * 48 + 64 * 1024)?;
        if v.schema != SCHEMA || v.versions.is_empty() || v.versions.len() > MAX_HAVE {
            return Err(Error::Record(format!("1 to {MAX_HAVE} versions per request")));
        }
        Ok(v)
    }
}

impl ClaimBody {
    pub fn encode(&self) -> Vec<u8> {
        to_cbor(self)
    }
    pub fn decode(b: &[u8]) -> Result<Self> {
        from_cbor_strict(b)
    }
}

impl PublishBody {
    pub fn encode(&self) -> Vec<u8> {
        to_cbor(self)
    }
    pub fn decode(b: &[u8]) -> Result<Self> {
        if b.len() > MAX_BODY {
            return Err(Error::TooLarge("request body".into()));
        }
        let v: Self = decode_any(b)?;
        if v.schema != SCHEMA {
            return Err(wrong_schema(v.schema));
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
