//! Signed records: version records, head records and commands.
//!
//! Encoding rules:
//! * Every record is deterministic DAG-CBOR. The fields of schema 2 are always
//!   present, `null` when empty. Those added since are left out when empty.
//! * The signature is over `domain ‖ encoding`, where the encoding is the
//!   record without `sig`, and in schema 4 without `sigs`. The domain string
//!   separates record kinds signed by the same pin key.
//! * The CID is computed over the signed record.
//! * Decoding is strict: the bytes must re-encode to exactly themselves.

use crate::cids::{Cid, cbor_cid, check};
use crate::keys::{PinKey, verify_sig};
use crate::pinid::PinId;
use crate::{Error, MAX_HEAD, MAX_RECORD, Result, SCHEMA};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

pub const DOMAIN_VERSION: &[u8] = b"kunai/v2/version-record\0";
pub const DOMAIN_HEAD: &[u8] = b"kunai/v2/head-record\0";
pub const DOMAIN_COMMAND: &[u8] = b"kunai/v2/command\0";
pub const DOMAIN_AUTHOR: &[u8] = b"kunai/v2/author\0";
pub const DOMAIN_GRANT: &[u8] = b"kunai/v2/grant\0";
pub const DOMAIN_CLAIM: &[u8] = b"kunai/v2/claim\0";

pub fn to_cbor<T: Serialize>(v: &T) -> Vec<u8> {
    serde_ipld_dagcbor::to_vec(v).expect("records always serialize")
}

/// The error for a record or body of another protocol version.
pub fn wrong_schema(schema: u64) -> Error {
    if schema < SCHEMA {
        return Error::Record(format!("unsupported schema {schema}: made by an older kunai, which this one does not read"));
    }
    Error::NeedsNewer(format!("schema {schema}"))
}

/// The schema of records that belong to a history with branches
/// (SPEC.md, "Schema 3"): versions, heads and grants.
pub const GRAPH: u64 = 3;

/// The schema of records that may be added to, hold a list of signatures, and
/// seal so that a value commits to its key (SPEC.md, "Schema 4"). What is
/// written now.
pub const V4: u64 = 4;

/// The names of additions that are designed and not built
/// (docs/design-rotation.md). A record that uses one lists it in `crit`.
pub const RESERVED: &[&str] = &["writers", "moves", "rc"];

/// Everything a `crit` may name that this kunai understands.
const KNOWN: &[&str] = &[];

/// The `enc.alg` kept for a pin that is stored in the open. Nothing writes it.
pub const ALG_OPEN: &str = "none";

/// Refuse a `crit` that names what this kunai does not know.
fn check_crit(crit: Option<&[String]>) -> Result<()> {
    let Some(names) = crit else { return Ok(()) };
    let mut seen = std::collections::HashSet::new();
    if names.is_empty() || !names.iter().all(|n| seen.insert(n)) {
        return Err(Error::Record("crit names each thing once, or is left out".into()));
    }
    match names.iter().find(|n| !KNOWN.contains(&n.as_str())) {
        Some(n) => Err(Error::NeedsNewer(format!("it uses {:?}", n.chars().take(64).collect::<String>()))),
        None => Ok(()),
    }
}

/// Refuse the bytes of another protocol version by name, before anything
/// about their shape is said. Bytes with no readable schema pass: they fail
/// where they are decoded.
pub fn check_schema(bytes: &[u8]) -> Result<()> {
    #[derive(Deserialize)]
    struct Only {
        schema: u64,
        #[serde(default)]
        crit: Option<Vec<String>>,
    }
    match serde_ipld_dagcbor::from_slice::<Only>(bytes) {
        Ok(o) if o.schema < SCHEMA || o.schema > V4 => Err(wrong_schema(o.schema)),
        // For a record with a field that is not known: it may say so itself.
        Ok(Only { schema: V4, crit }) => check_crit(crit.as_deref()),
        _ => Ok(()),
    }
}

/// Decode what was sealed in a record of `schema`. From schema 4 on a key that
/// is not known is ignored, unless a sealed `crit` names it.
pub fn from_sealed<T: Serialize + DeserializeOwned>(schema: u64, bytes: &[u8]) -> Result<T> {
    // What a head seals is the largest, and a head is no larger.
    let strict = from_cbor_capped(bytes, MAX_HEAD);
    if schema < V4 || strict.is_ok() || bytes.len() > MAX_HEAD {
        return strict;
    }
    from_sealed_any(bytes)
}

/// [`from_sealed`] for a value of any size that says nothing of its schema.
pub(crate) fn from_sealed_any<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    use ipld_core::ipld::Ipld;
    let bad = |e: String| Error::Record(e);
    let v: Ipld = serde_ipld_dagcbor::from_slice(bytes).map_err(|e| bad(e.to_string()))?;
    if to_cbor(&v) != bytes {
        return Err(bad("not canonical DAG-CBOR".into()));
    }
    let maps = match &v {
        Ipld::List(l) => l.as_slice(),
        one => std::slice::from_ref(one),
    };
    for m in maps {
        if let Ipld::Map(m) = m
            && let Some(c) = m.get("crit")
        {
            let Ipld::List(names) = c else { return Err(bad("crit is a list of names".into())) };
            let name = |n: &Ipld| if let Ipld::String(s) = n { Ok(s.clone()) } else { Err(bad("crit is a list of names".into())) };
            check_crit(Some(&names.iter().map(name).collect::<Result<Vec<_>>>()?))?;
        }
    }
    serde_ipld_dagcbor::from_slice(bytes).map_err(|e| bad(e.to_string()))
}

/// Additions to a record of schema 4: signed, and ignored by who does not know them.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(transparent)]
pub struct Ext(pub std::collections::BTreeMap<String, ipld_core::ipld::Ipld>);
// DAG-CBOR has no NaN, the one value that is not equal to itself.
impl Eq for Ext {}

/// One signature of a record of schema 4.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SigEntry {
    pub alg: String,
    pub sig: serde_bytes::ByteBuf,
}
/// The one alg that is asked for.
pub const ED25519: &str = "ed25519";

/// A Bitcoin block that existed before a version was made: its maker had its hash.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct After {
    pub height: u64,
    /// 32 bytes, in the order in which they are written as hex.
    pub hash: serde_bytes::ByteBuf,
}

/// One version of another pin. Only ever in sealed data.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    /// Its public key.
    pub pin: serde_bytes::ByteBuf,
    pub version: Cid,
}

impl Origin {
    pub fn new(pin: &PinId, version: Cid) -> Origin {
        Origin { pin: pin.public().to_vec().into(), version }
    }
    pub fn pin_id(&self) -> Result<PinId> {
        PinId::from_slice(&self.pin)
    }
}

/// A source: a version that this one was made with.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Cited {
    pub pin: serde_bytes::ByteBuf,
    pub version: Cid,
    /// The git ID of what was used of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<serde_bytes::ByteBuf>,
}

impl Cited {
    pub fn pin_id(&self) -> Result<PinId> {
        PinId::from_slice(&self.pin)
    }
}

/// Most sources of one version.
pub const MAX_SOURCES: usize = 64;

/// Decode DAG-CBOR and require that it is in canonical form.
pub fn from_cbor_strict<T: Serialize + DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    from_cbor_capped(bytes, MAX_RECORD)
}

fn from_cbor_capped<T: Serialize + DeserializeOwned>(bytes: &[u8], cap: usize) -> Result<T> {
    if bytes.len() > cap {
        return Err(Error::TooLarge("record".into()));
    }
    let v: T = serde_ipld_dagcbor::from_slice(bytes).map_err(|e| check_schema(bytes).err().unwrap_or_else(|| Error::Record(e.to_string())))?;
    if to_cbor(&v) != bytes {
        check_schema(bytes)?;
        return Err(Error::Record("not canonical DAG-CBOR, or unknown fields".into()));
    }
    Ok(v)
}

/// A version's metadata, sealed into `enc.meta`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct Meta {
    pub title: Option<String>,
    /// Media type: `text/markdown` or `text/plain` for a single-file pin,
    /// [`TREE_MIME`] for a repository.
    pub mime: String,
    /// Language hint for code, such as `rust`. Null for prose and repositories.
    pub lang: Option<String>,
    /// The version as a git commit. See [`crate::git`].
    pub git: Git,
    /// What this version was made with. Each version names its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<Cited>,
    /// What the pin is a fork of: the same in every one of its versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked: Option<Origin>,
}

/// `meta.mime` of a repository version.
pub const TREE_MIME: &str = "inode/directory";

/// A version seen as a git commit.
///
/// `id` is the SHA-1 commit ID and is always written. The other four are
/// the raw bytes of the commit's fields when the version came from git, or
/// all null, in which case [`crate::git::synthesize`] supplies them.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct Git {
    #[serde(with = "serde_bytes")]
    pub id: Vec<u8>,
    /// Author line without the `author ` prefix and newline.
    #[serde(with = "serde_bytes")]
    pub author: Option<Vec<u8>>,
    /// Committer line without the `committer ` prefix and newline.
    #[serde(with = "serde_bytes")]
    pub committer: Option<Vec<u8>>,
    /// Extra header lines after `committer`, each ending in a newline.
    #[serde(with = "serde_bytes")]
    pub headers: Option<Vec<u8>>,
    /// Everything after the blank line.
    #[serde(with = "serde_bytes")]
    pub message: Option<Vec<u8>>,
    /// The commit IDs of all parents, where one of them is a version under
    /// an older key of the pin: who holds only the new key checks the commit
    /// with them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parents: Option<Vec<serde_bytes::ByteBuf>>,
}

impl Git {
    /// `parents`, if they are written.
    pub fn parent_ids(&self) -> Result<Option<Vec<[u8; 20]>>> {
        let one = |p: &serde_bytes::ByteBuf| p.as_slice().try_into().map_err(|_| Error::Record("git.parents are 20 bytes each".into()));
        self.parents.as_ref().map(|ps| ps.iter().map(one).collect()).transpose()
    }
    /// The commit ID as 20 bytes.
    pub fn id20(&self) -> Result<[u8; 20]> {
        self.id.as_slice().try_into().map_err(|_| Error::Record("git.id must be 20 bytes".into()))
    }
    pub fn check_shape(&self) -> Result<()> {
        self.id20()?;
        self.parent_ids()?;
        let set = [&self.author, &self.committer, &self.headers, &self.message].iter().filter(|f| f.is_some()).count();
        if set != 0 && set != 4 {
            return Err(Error::Record("git author, committer, headers and message are all set or all null".into()));
        }
        if let (Some(a), Some(c), Some(h)) = (&self.author, &self.committer, &self.headers) {
            if a.contains(&b'\n') || c.contains(&b'\n') || a.is_empty() || c.is_empty() {
                return Err(Error::Record("git author and committer are one non-empty line".into()));
            }
            if !h.is_empty() && (!h.ends_with(b"\n") || h.starts_with(b"\n") || h.windows(2).any(|w| w == b"\n\n")) {
                return Err(Error::Record("git headers are whole lines with no blank line".into()));
            }
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Enc {
    pub alg: String,
    /// The epoch of the pin's root key.
    pub epoch: u64,
    /// Sealed DAG-CBOR [`Meta`].
    #[serde(with = "serde_bytes")]
    pub meta: Vec<u8>,
    /// Sealed DAG-CBOR [`Note`], for the owner only.
    #[serde(with = "serde_bytes")]
    pub own: Vec<u8>,
}

/// What only the pin's owner can read of a version.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct Note {
    pub findings: Vec<Finding>,
    /// Paths that were re-keyed, and the epoch each starts at when it does
    /// not exist (SPEC.md, "Re-keying a path").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rekeyed: Vec<Rekeyed>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Rekeyed {
    pub path: String,
    pub epoch: u64,
}

/// Most re-keyed paths a note remembers.
pub const MAX_REKEYED: usize = 200;

/// Something the secret scan found, without the secret.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    /// The version it was first found in.
    pub n: u64,
    /// The file, empty for a single-file pin.
    pub path: String,
    pub line: u64,
    pub kind: String,
}

/// Most findings kept in a note.
pub const MAX_FINDINGS: usize = 20;

/// Reserved author signature slot. Always null for now.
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
    /// The content block of a single-file pin; null for a repository.
    pub content: Option<Cid>,
    /// The root tree block of a repository; null for a single-file pin.
    pub tree: Option<Cid>,
    /// Reserved: where version 1 was copied from. Verifiers accept and
    /// ignore it; instances refuse records that set it.
    pub origin: Option<Cid>,
    /// The parents of a merge after the first, which is `prev`. Reserved in
    /// schema 2.
    pub parents: Option<Vec<Cid>>,
    pub prev: Option<Cid>,
    pub created: u64,
    pub enc: Enc,
    pub author: Option<Author>,
    /// The version was not made before this block.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<After>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ext: Option<Ext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crit: Option<Vec<String>>,
    /// Before schema 4.
    #[serde(with = "serde_bytes", default, skip_serializing_if = "Vec::is_empty")]
    pub sig: Vec<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sigs: Vec<SigEntry>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct HeadRecord {
    pub schema: u64,
    #[serde(with = "serde_bytes")]
    pub pin: Vec<u8>,
    pub seq: u64,
    pub head: Cid,
    /// Every branch and tag; only a head of schema 2 has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub names: Option<HeadNames>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ext: Option<Ext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crit: Option<Vec<String>>,
    /// Before schema 4.
    #[serde(with = "serde_bytes", default, skip_serializing_if = "Vec::is_empty")]
    pub sig: Vec<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sigs: Vec<SigEntry>,
}

/// The names of a pin as its head record carries them (see [`crate::names`]).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct HeadNames {
    /// The head record this one replaces.
    pub replaces: Option<Cid>,
    /// The highest number given to a version.
    pub last: u64,
    /// The epoch of the root key that new versions use and `sealed` is under.
    pub epoch: u64,
    /// The handle of each name and its version, in order of the handles.
    pub refs: Vec<(serde_bytes::ByteBuf, Cid)>,
    /// The tips of what no name reaches.
    pub kept: Vec<Cid>,
    #[serde(with = "serde_bytes")]
    pub sealed: Vec<u8>,
    #[serde(with = "serde_bytes")]
    pub own: Vec<u8>,
}

impl HeadNames {
    /// Every version that a name points at or that is kept.
    pub fn tips(&self) -> impl Iterator<Item = Cid> + '_ {
        self.refs.iter().map(|r| r.1).chain(self.kept.iter().copied())
    }
    /// The version of the name with this handle.
    pub fn at(&self, handle: &[u8; 16]) -> Option<Cid> {
        let i = self.refs.binary_search_by(|(h, _)| h.as_slice().cmp(handle)).ok()?;
        self.refs.get(i).map(|r| r.1)
    }
}

impl HeadRecord {
    /// Rules beyond the signature.
    pub fn check_shape(&self) -> Result<()> {
        let bad = |m: &str| Err(Error::Record(format!("head record: {m}")));
        let n = match (&self.names, self.schema) {
            (None, SCHEMA) => return Ok(()),
            (Some(n), GRAPH..=V4) => n,
            _ => return bad("every schema but 2 has names"),
        };
        if n.refs.iter().any(|(h, _)| h.len() != 16) || n.refs.windows(2).any(|w| matches!(w, [a, b] if a.0 >= b.0)) {
            return bad("handles are 16 bytes, in order, each once");
        }
        let mut seen = std::collections::HashSet::new();
        if !n.kept.iter().all(|c| seen.insert(*c)) {
            return bad("a kept version is listed once");
        }
        if n.last == 0 {
            return bad("a pin has at least one version");
        }
        Ok(())
    }
    /// The version a link that follows no name of its own shows: that of the
    /// default branch, if there is one.
    pub fn default_version(&self) -> Option<Cid> {
        match &self.names {
            Some(n) if !n.refs.iter().any(|r| r.1 == self.head) => None,
            _ => Some(self.head),
        }
    }
}

/// A small signed instruction, such as unpin.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub schema: u64,
    /// `unpin`, `unshare`, `grants`, `stage`, `have`, `usage`, `prune`,
    /// `stamp`, `proof`, and of
    /// an account `passkeys`, `passkey-add` and `passkey-remove`.
    pub op: String,
    /// The origin of the instance the command is for, as
    /// [`crate::util::origin`] writes it. An instance refuses a command
    /// signed for another origin, so it cannot be replayed elsewhere.
    pub origin: String,
    #[serde(with = "serde_bytes")]
    pub pin: Vec<u8>,
    /// What the command is about: for `unpin` a version record's CID, or
    /// null for the whole pin.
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
    /// The list that schema 4 has in place of `sig`, for records that have it.
    fn sigs_mut(&mut self) -> Option<&mut Vec<SigEntry>> {
        None
    }
    fn sigs(&self) -> &[SigEntry] {
        &[]
    }
    fn additions(&self) -> (Option<&Ext>, Option<&[String]>) {
        (None, None)
    }
    fn pin_bytes(&self) -> &[u8];
    fn schema(&self) -> u64;
    /// The newest schema this kind of record has.
    const NEWEST: u64 = SCHEMA;
    /// The largest that is read.
    const CAP: usize = MAX_RECORD;

    /// The bytes the pin key signs.
    fn signing_bytes(&self) -> Vec<u8> {
        let mut unsigned = self.clone();
        unsigned.clear_sigs();
        let mut msg = Self::DOMAIN.to_vec();
        msg.extend(to_cbor(&unsigned));
        msg
    }

    fn clear_sigs(&mut self) {
        self.sig_mut().clear();
        if let Some(l) = self.sigs_mut() {
            l.clear();
        }
    }

    fn sign_with(mut self, key: &PinKey) -> Self {
        self.clear_sigs();
        let sig = key.sign(&self.signing_bytes()).to_vec();
        let listed = self.schema() >= V4;
        match self.sigs_mut() {
            Some(l) if listed => l.push(SigEntry { alg: ED25519.into(), sig: sig.into() }),
            _ => *self.sig_mut() = sig,
        }
        self
    }

    /// The Ed25519 signature, where records of this schema have it.
    fn the_sig(&self) -> Result<&[u8]> {
        if self.schema() < V4 {
            return if self.sigs().is_empty() { Ok(self.sig()) } else { Err(Error::Record("sigs is of schema 4".into())) };
        }
        if !self.sig().is_empty() {
            return Err(Error::Record("schema 4 has sigs and no sig".into()));
        }
        let mut ours = self.sigs().iter().filter(|s| s.alg == ED25519);
        match (ours.next(), ours.next()) {
            (Some(s), None) => Ok(&s.sig),
            _ => Err(Error::Signature(Self::WHAT)),
        }
    }

    /// The rules for `ext` and `crit`.
    fn check_additions(&self) -> Result<()> {
        let (ext, crit) = self.additions();
        if self.schema() < V4 {
            return if ext.is_none() && crit.is_none() { Ok(()) } else { Err(Error::Record("ext and crit are of schema 4".into())) };
        }
        check_crit(crit)?;
        let Some(Ext(ext)) = ext else { return Ok(()) };
        if ext.is_empty() {
            return Err(Error::Record("an empty ext is left out".into()));
        }
        match RESERVED.iter().find(|r| ext.contains_key(**r) && !crit.is_some_and(|c| c.iter().any(|n| n == *r))) {
            Some(r) => Err(Error::Record(format!("{r} is listed in crit where it is used"))),
            None => Ok(()),
        }
    }

    fn pin_id(&self) -> Result<PinId> {
        PinId::from_slice(self.pin_bytes())
    }

    /// Check the schema and that the pin key in the record signed it.
    fn verify_sig(&self) -> Result<PinId> {
        if self.schema() < SCHEMA || self.schema() > Self::NEWEST {
            return Err(wrong_schema(self.schema()));
        }
        let pin = self.pin_id()?;
        verify_sig(pin.public(), &self.signing_bytes(), self.the_sig()?, Self::WHAT)?;
        self.check_additions()?;
        Ok(pin)
    }

    fn encode(&self) -> Vec<u8> {
        to_cbor(self)
    }

    fn to_block(&self) -> (Cid, Vec<u8>) {
        let b = self.encode();
        (cbor_cid(&b), b)
    }

    /// Whether it has no signature beside the one that is asked for. Readers
    /// ignore others. An instance refuses them: nobody can check them, and
    /// anybody could add one and have the same record under another CID.
    fn signed_once(&self) -> bool {
        self.sigs().len() <= 1
    }

    /// Decode strictly and check the signature.
    fn read(bytes: &[u8]) -> Result<Self> {
        let r: Self = from_cbor_capped(bytes, Self::CAP)?;
        r.verify_sig()?;
        Ok(r)
    }

    /// Decode strictly, check the bytes against `cid`, check the signature.
    fn decode_verified(cid: &Cid, bytes: &[u8]) -> Result<Self> {
        check(cid, bytes)?;
        if cid.codec() != crate::cids::DAG_CBOR {
            return Err(Error::Record("record CID must use dag-cbor".into()));
        }
        Self::read(bytes)
    }
}

#[macro_export]
#[doc(hidden)]
macro_rules! signed_record {
    ($t:ty, $dom:expr, $what:expr) => {
        $crate::signed_record!($t, $dom, $what, $crate::SCHEMA, {});
    };
    // One that schema 4 changed.
    ($t:ty, $dom:expr, $what:expr, v4) => {
        $crate::signed_record!($t, $dom, $what, v4, $crate::MAX_RECORD);
    };
    ($t:ty, $dom:expr, $what:expr, v4, $cap:expr) => {
        $crate::signed_record!($t, $dom, $what, $crate::records::V4, {
            const CAP: usize = $cap;
            fn sigs_mut(&mut self) -> Option<&mut Vec<$crate::records::SigEntry>> {
                Some(&mut self.sigs)
            }
            fn sigs(&self) -> &[$crate::records::SigEntry] {
                &self.sigs
            }
            fn additions(&self) -> (Option<&$crate::records::Ext>, Option<&[String]>) {
                (self.ext.as_ref(), self.crit.as_deref())
            }
        });
    };
    ($t:ty, $dom:expr, $what:expr, $newest:expr, {$($more:item)*}) => {
        impl $crate::records::Signed for $t {
            const DOMAIN: &'static [u8] = $dom;
            const WHAT: &'static str = $what;
            const NEWEST: u64 = $newest;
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
            $($more)*
        }
    };
}
signed_record!(VersionRecord, DOMAIN_VERSION, "version record", v4);
signed_record!(HeadRecord, DOMAIN_HEAD, "head record", v4, MAX_HEAD);
signed_record!(Command, DOMAIN_COMMAND, "command");

impl Meta {
    /// Rules on metadata.
    pub fn check_shape(&self, tree: bool) -> Result<()> {
        if tree != (self.mime == TREE_MIME) {
            return Err(Error::Record(format!("meta.mime must be {TREE_MIME} exactly when the version is a tree")));
        }
        if tree && self.lang.is_some() {
            return Err(Error::Record("a tree version has no language".into()));
        }
        if self.sources.len() > MAX_SOURCES {
            return Err(Error::Record(format!("a version names at most {MAX_SOURCES} sources")));
        }
        for s in &self.sources {
            s.pin_id()?;
            if s.content.as_ref().is_some_and(|c| c.len() != 20) {
                return Err(Error::Record("a content ID is 20 bytes".into()));
            }
        }
        if let Some(f) = &self.forked {
            f.pin_id()?;
        }
        self.git.check_shape()
    }
}

impl VersionRecord {
    pub fn is_tree(&self) -> bool {
        self.tree.is_some()
    }
    /// The content block CID of a single-file version.
    pub fn content_cid(&self) -> Result<Cid> {
        self.content.ok_or_else(|| Error::Invalid("this version is a repository, not a single file".into()))
    }
    /// The block the version's data starts from: the content block of a
    /// single file, or the root tree of a repository.
    pub fn body_cid(&self) -> Cid {
        self.content.or(self.tree).expect("check_shape: one of content and tree is set")
    }
    /// Every parent, the first one first.
    pub fn all_parents(&self) -> impl Iterator<Item = &Cid> {
        self.prev.iter().chain(self.parents.iter().flatten().filter(|_| self.schema >= GRAPH))
    }
    /// Whether the record uses a field its schema reserves for later (origin,
    /// and in schema 2 parents). Verifiers ignore them; instances refuse such
    /// records.
    pub fn uses_reserved(&self) -> bool {
        self.origin.is_some() || (self.schema < GRAPH && self.parents.is_some())
    }
    /// Structural rules beyond the signature.
    pub fn check_shape(&self) -> Result<()> {
        if self.n == 0 {
            return Err(Error::Record("version numbers start at 1".into()));
        }
        if self.schema < GRAPH && (self.n == 1) != self.prev.is_none() {
            return Err(Error::Record("only version 1 has no prev".into()));
        }
        if self.n == 1 && (self.prev.is_some() || (self.schema >= GRAPH && self.parents.is_some())) {
            return Err(Error::Record("version 1 has no parent".into()));
        }
        match (&self.content, &self.tree) {
            (Some(c), None) if c.codec() == crate::cids::RAW => {}
            (None, Some(t)) if t.codec() == crate::cids::DAG_CBOR => {}
            (Some(_), None) => return Err(Error::Record("content must be a raw block".into())),
            (None, Some(_)) => return Err(Error::Record("tree must be a dag-cbor block".into())),
            _ => return Err(Error::Record("exactly one of content and tree must be set".into())),
        }
        if self.origin.is_some() && self.n != 1 {
            return Err(Error::Record("only version 1 may name an origin".into()));
        }
        if let Some(ps) = &self.parents
            && self.schema >= GRAPH
        {
            if ps.is_empty() || self.prev.is_none() {
                return Err(Error::Record("further parents come after a first one, or are null".into()));
            }
        } else if let Some(ps) = &self.parents {
            let mut seen = std::collections::BTreeSet::new();
            if ps.is_empty() || !ps.iter().all(|p| seen.insert(p.to_bytes())) || self.prev.is_some_and(|p| ps.contains(&p)) {
                return Err(Error::Record("parents must be distinct, non-empty and not repeat prev".into()));
            }
        }
        if let Some(a) = &self.after
            && (self.schema < V4 || a.hash.len() != 32)
        {
            return Err(Error::Record("after is a block's height and its 32-byte hash, in schema 4".into()));
        }
        if self.enc.alg != crate::crypto::ALG {
            let what = self.enc.alg.chars().take(64).collect::<String>();
            return Err(if self.schema < V4 { Error::Record(format!("unknown algorithm {what}")) } else { Error::NeedsNewer(format!("sealed with {what:?}")) });
        }
        Ok(())
    }
}

/// Links a pin to an account (`op` = `claim`) or unlinks it (`unclaim`) on
/// one instance. Signed by both keys over the same bytes:
/// `DOMAIN_CLAIM ‖ encoding with sig and account_sig absent`. The account
/// is a profile key (`Seed::profile_key`), written like a pin ID.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Claim {
    pub schema: u64,
    pub op: String,
    /// The instance's origin, as [`crate::util::origin`] writes it.
    pub origin: String,
    #[serde(with = "serde_bytes")]
    pub pin: Vec<u8>,
    #[serde(with = "serde_bytes")]
    pub account: Vec<u8>,
    pub ts: u64,
    #[serde(with = "serde_bytes", default, skip_serializing_if = "Vec::is_empty")]
    pub sig: Vec<u8>,
    #[serde(with = "serde_bytes", default, skip_serializing_if = "Vec::is_empty")]
    pub account_sig: Vec<u8>,
}

impl Claim {
    pub fn signing_bytes(&self) -> Vec<u8> {
        let mut u = self.clone();
        u.sig.clear();
        u.account_sig.clear();
        let mut msg = DOMAIN_CLAIM.to_vec();
        msg.extend(to_cbor(&u));
        msg
    }
    pub fn sign_with(mut self, pin: &PinKey, account: &PinKey) -> Self {
        let msg = self.signing_bytes();
        self.sig = pin.sign(&msg).to_vec();
        self.account_sig = account.sign(&msg).to_vec();
        self
    }
    /// Check the schema, the op and both signatures. Returns (pin, account).
    pub fn verify(&self) -> Result<(PinId, PinId)> {
        if self.schema != SCHEMA {
            return Err(wrong_schema(self.schema));
        }
        if self.op != "claim" && self.op != "unclaim" {
            return Err(Error::Record("a claim's op is claim or unclaim".into()));
        }
        let pin = PinId::from_slice(&self.pin)?;
        let account = PinId::from_slice(&self.account)?;
        let msg = self.signing_bytes();
        verify_sig(pin.public(), &msg, &self.sig, "claim (pin key)")?;
        verify_sig(account.public(), &msg, &self.account_sig, "claim (account key)")?;
        Ok((pin, account))
    }
    pub fn encode(&self) -> Vec<u8> {
        to_cbor(self)
    }
}
