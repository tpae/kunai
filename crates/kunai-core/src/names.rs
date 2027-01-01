//! The names of a pin: branches, tags and every other ref, as the head
//! record carries them (docs/protocol.md, "History as a graph").
//!
//! In the clear the record has a keyed handle and a version for each name.
//! The names themselves are sealed under a key that the pin's root key gives.

use crate::cids::Cid;
use crate::crypto::{ad_names, ad_names_own, open_padded_as, seal_padded_as};
use crate::git::{self, Oid};
use crate::keys::{NodeKey, Seed, hkdf32};
use crate::records::{HeadNames, HeadRecord, Origin, Rekeyed, Signed, V4, VersionRecord, from_sealed, to_cbor};
use crate::verify::{self, PinState};
use crate::{Error, MAX_HEAD, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The branch a pin from before names has.
pub const MAIN: &str = "refs/heads/main";
pub const BRANCHES: &str = "refs/heads/";
pub const TAGS: &str = "refs/tags/";

/// What stands for a name outside sealed data.
pub type Handle = [u8; 16];

/// The handle of `name` in the pin whose root key is `root`.
pub fn handle(root: &NodeKey, name: &str) -> Handle {
    let k = hkdf32(root.secret(), &format!("kunai/v3/ref/{name}"));
    let mut h = [0; 16];
    h.copy_from_slice(&k[..16]);
    h
}

pub fn names_key(root: &NodeKey) -> [u8; 32] {
    hkdf32(root.secret(), "kunai/v3/names")
}

/// One name and where it points.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ref {
    /// The version it leads to.
    pub at: Cid,
    /// The object git has for the name: a commit, a tag object, or the tree
    /// or blob that `what` says.
    pub id: Oid,
    /// The raw tag objects from the name to the commit, the outermost first.
    pub tags: Vec<Vec<u8>>,
    /// `tree` or `blob` for a name that leads to no commit.
    pub what: Option<String>,
}

impl Ref {
    /// A name that points straight at a commit.
    pub fn commit(at: Cid, id: Oid) -> Ref {
        Ref { at, id, tags: vec![], what: None }
    }
    /// The object at the end of the tags.
    pub fn peeled(&self) -> Result<Oid> {
        let mut id = self.id;
        for t in &self.tags {
            if git::oid_of("tag", t) != id {
                return Err(Error::Hash("a tag object does not match its ID".into()));
            }
            id = tag_target(t)?.0;
        }
        Ok(id)
    }
}

/// The object a raw tag object names, and its type.
pub fn tag_target(body: &[u8]) -> Result<(Oid, String)> {
    let bad = || Error::Record("a tag object names its target first".into());
    let mut lines = body.split(|b| *b == b'\n');
    let mut field = |name: &str| lines.next().and_then(|l| l.strip_prefix(name.as_bytes())).and_then(|l| std::str::from_utf8(l).ok()).ok_or_else(bad);
    let id = field("object ")?;
    let id = git::parse_oid(id).ok_or_else(bad)?;
    Ok((id, field("type ")?.to_string()))
}

#[derive(Serialize, Deserialize)]
struct SealedRef {
    name: String,
    #[serde(with = "serde_bytes")]
    id: Vec<u8>,
    tags: Vec<serde_bytes::ByteBuf>,
    what: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Sealed {
    default: Option<String>,
    refs: Vec<SealedRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    forked: Option<Origin>,
    /// A version and the block that holds the proof of its timestamp, in order
    /// of the versions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    proofs: Vec<(Cid, Cid)>,
}

#[derive(Serialize, Deserialize, Default)]
struct Own {
    rekeyed: Vec<Rekeyed>,
    /// Said only where it is true.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    plain: bool,
}

/// Rules for the name of a ref: git's (`git check-ref-format`), and below
/// `refs/`.
pub fn check_ref(name: &str) -> Result<()> {
    let ok = name.starts_with("refs/")
        && name.len() <= 1024
        && !name.ends_with('.')
        && !name.contains("..")
        && !name.contains("@{")
        && !name.chars().any(|c| c.is_control() || " ~^:?*[\\".contains(c))
        && name.split('/').count() >= 2
        && name.split('/').all(|s| !s.is_empty() && !s.starts_with('.') && !s.ends_with(".lock"));
    if ok { Ok(()) } else { Err(Error::Invalid(format!("not a valid ref name: {name:?}"))) }
}

/// The full form of a branch's name.
pub fn branch(name: &str) -> String {
    if name.starts_with("refs/") { name.into() } else { format!("{BRANCHES}{name}") }
}
/// The full form of a tag's name.
pub fn tag(name: &str) -> String {
    if name.starts_with("refs/") { name.into() } else { format!("{TAGS}{name}") }
}

/// The names of a pin, opened, and what else the next head has to carry on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Names {
    /// The full name of the default branch.
    pub default: Option<String>,
    pub refs: BTreeMap<String, Ref>,
    /// Versions no name reaches, by their tips.
    pub kept: Vec<Cid>,
    /// The highest number given to a version.
    pub last: u64,
    /// The epoch of the root key for new versions.
    pub epoch: u64,
    /// The paths whose epoch is not 0. Only the owner can read them; empty
    /// when somebody else opened this.
    pub rekeyed: Vec<Rekeyed>,
    /// The owner wants new blocks of this pin not to be compressed. Only the
    /// owner can read it.
    pub plain: bool,
    /// What the pin is a fork of. Every version says it too.
    pub forked: Option<Origin>,
    /// The blocks that hold the proofs of versions' timestamps.
    pub proofs: BTreeMap<Cid, Cid>,
}

/// Most proofs that a head names. Those after them stay with the instance
/// that has them.
pub const MAX_PROOFS: usize = 4_000;

impl Names {
    /// The names of a pin at `state`, for its owner.
    pub fn of_owner(seed: &Seed, index: u64, state: &PinState) -> Result<Names> {
        let mut n = Names::open(state, &seed.root_key(index, state.epoch()))?;
        let own = match &state.names {
            Some(h) => {
                let pin = *state.pin.public();
                from_sealed::<Own>(state.schema, &open_padded_as(state.schema, &seed.owner_key(index), &ad_names_own(&pin), &h.own, "owner's names")?)?
            }
            None => Own { rekeyed: verify::open_note(&state.record, &seed.owner_key(index)).unwrap_or_default().rekeyed, plain: false },
        };
        (n.rekeyed, n.plain) = (own.rekeyed, own.plain);
        Ok(n)
    }

    /// The names of a pin at `state`, for whoever has its root key. Checks
    /// everything a reader can check without other versions.
    pub fn open(state: &PinState, root: &NodeKey) -> Result<Names> {
        let Some(h) = &state.names else {
            // A head from before names: one branch.
            let meta = verify::open_meta(&state.record, root)?;
            let id = meta.git.id20()?;
            return Ok(Names {
                default: Some(MAIN.into()),
                refs: [(MAIN.to_string(), Ref::commit(state.version, id))].into(),
                kept: vec![],
                last: state.latest_n,
                epoch: state.record.enc.epoch,
                rekeyed: vec![],
                plain: false,
                forked: None,
                proofs: BTreeMap::new(),
            });
        };
        if root.pin != *state.pin.public() || root.epoch != h.epoch {
            return Err(Error::Decrypt("this key does not open the pin's names"));
        }
        let bad = |m: &str| Error::Record(format!("names: {m}"));
        let s: Sealed = from_sealed(state.schema, &open_padded_as(state.schema, &names_key(root), &ad_names(&root.pin), &h.sealed, "names")?)?;
        if s.refs.len() != h.refs.len() {
            return Err(bad("the sealed names are not those of the record"));
        }
        let mut refs = BTreeMap::new();
        let mut before: Option<&str> = None;
        for r in &s.refs {
            check_ref(&r.name)?;
            if before.is_some_and(|b| b.as_bytes() >= r.name.as_bytes()) {
                return Err(bad("out of order"));
            }
            before = Some(&r.name);
            let at = h.at(&handle(root, &r.name)).ok_or_else(|| bad("a name has no version in the record"))?;
            if r.what.as_deref().is_some_and(|w| w != "tree" && w != "blob") {
                return Err(bad("an unknown kind of object"));
            }
            let id = r.id.as_slice().try_into().map_err(|_| bad("an object ID is 20 bytes"))?;
            let e = Ref { at, id, tags: r.tags.iter().map(|t| t.to_vec()).collect(), what: r.what.clone() };
            e.peeled()?;
            refs.insert(r.name.clone(), e);
        }
        if let Some(d) = &s.default
            && refs.get(d).map(|r| r.at) != Some(state.version)
        {
            return Err(bad("the default branch is not what the head names"));
        }
        if s.proofs.len() > MAX_PROOFS {
            return Err(bad("too many proofs"));
        }
        if let Some(f) = &s.forked {
            f.pin_id()?;
        }
        Ok(Names {
            default: s.default,
            refs,
            kept: h.kept.clone(),
            last: h.last,
            epoch: h.epoch,
            rekeyed: vec![],
            plain: false,
            forked: s.forked,
            proofs: s.proofs.into_iter().collect(),
        })
    }

    /// The version of the default branch, if there is one.
    pub fn head(&self) -> Option<&Ref> {
        self.refs.get(self.default.as_ref()?)
    }

    pub fn branches(&self) -> impl Iterator<Item = (&str, &Ref)> {
        self.refs.iter().filter_map(|(n, r)| Some((n.strip_prefix(BRANCHES)?, r)))
    }
    pub fn tags(&self) -> impl Iterator<Item = (&str, &Ref)> {
        self.refs.iter().filter_map(|(n, r)| Some((n.strip_prefix(TAGS)?, r)))
    }

    /// Name the blocks of more proofs, while there is room.
    pub fn add_proofs(&mut self, more: &[(Cid, Cid)]) {
        for (version, block) in more {
            if self.proofs.len() < MAX_PROOFS || self.proofs.contains_key(version) {
                self.proofs.insert(*version, *block);
            }
        }
    }

    /// Keep a version that is about to lose its name.
    pub fn keep(&mut self, at: Cid) {
        if !self.kept.contains(&at) {
            self.kept.push(at);
        }
    }

    /// The signed head record that carries these names. `fallback` is the
    /// version `head` has when there is no default branch.
    pub fn head_record(&self, seed: &Seed, index: u64, seq: u64, replaces: Option<Cid>, fallback: Cid) -> Result<HeadRecord> {
        let key = seed.pin_key(index);
        let pin = key.public();
        let root = seed.root_key(index, self.epoch);
        let mut refs: Vec<(serde_bytes::ByteBuf, Cid)> = vec![];
        let mut sealed = vec![];
        for (name, r) in &self.refs {
            check_ref(name)?;
            refs.push((serde_bytes::ByteBuf::from(handle(&root, name).to_vec()), r.at));
            sealed.push(SealedRef {
                name: name.clone(),
                id: r.id.to_vec(),
                tags: r.tags.iter().map(|t| serde_bytes::ByteBuf::from(t.clone())).collect(),
                what: r.what.clone(),
            });
        }
        refs.sort_by(|a, b| a.0.cmp(&b.0));
        let tips: std::collections::HashSet<Cid> = self.refs.values().map(|r| r.at).collect();
        let head = match &self.default {
            Some(d) => self.refs.get(d).ok_or_else(|| Error::Invalid("the default branch does not exist".into()))?.at,
            None => fallback,
        };
        let h = HeadRecord {
            schema: V4,
            pin: pin.to_vec(),
            seq,
            head,
            names: Some(HeadNames {
                replaces,
                last: self.last,
                epoch: self.epoch,
                refs,
                kept: self.kept.iter().filter(|k| !tips.contains(k)).copied().collect(),
                sealed: seal_padded_as(
                    V4,
                    &names_key(&root),
                    &ad_names(&pin),
                    &to_cbor(&Sealed {
                        default: self.default.clone(),
                        refs: sealed,
                        forked: self.forked.clone(),
                        proofs: self.proofs.iter().map(|(v, b)| (*v, *b)).collect(),
                    }),
                ),
                own: seal_padded_as(V4, &seed.owner_key(index), &ad_names_own(&pin), &to_cbor(&Own { rekeyed: self.rekeyed.clone(), plain: self.plain })),
            }),
            ext: None,
            crit: None,
            sig: vec![],
            sigs: vec![],
        }
        .sign_with(&key);
        let size = h.encode().len();
        if size > MAX_HEAD {
            return Err(Error::TooLarge(format!("this pin has too many names: with them its head record is {size} bytes, and it may have {MAX_HEAD}")));
        }
        Ok(h)
    }
}

/// Whether `v` is the commit `r` says it is, when `root` opens it.
pub fn check_commit_of(r: &Ref, v: &VersionRecord, root: &NodeKey) -> Result<()> {
    if r.what.is_none() && verify::open_meta(v, root)?.git.id20()? != r.peeled()? {
        return Err(Error::Hash("a name's version is another commit than the name says".into()));
    }
    Ok(())
}
