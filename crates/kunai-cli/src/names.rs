//! A pin's names for its owner: listing them, changing the default branch,
//! and removing the versions that no name leads to (docs/protocol.md, "Moving names").

use crate::history::{Walk, read_all};
use crate::remote_helper::remote::{Blocks, InstanceBlocks};
use crate::{Instance, PublishError, index_of, now, pace};
use anyhow::{Result, anyhow, bail};
use kunai_core::build;
use kunai_core::cids::Cid;
use kunai_core::fetch::{self, Source};
use kunai_core::git;
use kunai_core::keys::Seed;
use kunai_core::names::{Names, Ref, TAGS, branch};
use kunai_core::pinid::PinId;
use kunai_core::records::VersionRecord;
use kunai_core::util::shown;
use kunai_core::verify::{self, PinState};
use kunai_core::wire::{BatchBody, MAX_HAVE};
use serde::Serialize;
use std::collections::HashSet;

/// One branch or tag.
#[derive(Clone, Debug, Serialize)]
pub struct Row {
    /// Without `refs/heads/` or `refs/tags/`.
    pub name: String,
    pub default: bool,
    /// The commit it leads to, or the tree or blob.
    pub commit: String,
    /// The tag object, for an annotated or signed tag.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    pub version: String,
    pub n: u64,
    pub created: u64,
    pub title: Option<String>,
}

/// The pin's verified state and its names.
pub fn read(inst: &Instance, seed: &Seed, pin: &PinId) -> Result<(PinState, Names)> {
    read_from(inst, seed, pin)
}

/// The same from any source of blocks.
pub fn read_from(src: &dyn Source, seed: &Seed, pin: &PinId) -> Result<(PinState, Names)> {
    read_own(src, seed, pin, index_of(seed, pin)?)
}

/// The same of a pin whose number is known. Finding it costs a key for each
/// number before.
pub fn read_own(src: &dyn Source, seed: &Seed, pin: &PinId, index: u64) -> Result<(PinState, Names)> {
    let (state, _, _) = fetch::latest(src, pin, now())?;
    let names = Names::of_owner(seed, index, &state)?;
    Ok((state, names))
}

/// The full name of a branch or tag that a person gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Named {
    Branch(String),
    Tag(String),
}

impl Named {
    pub fn full(&self) -> String {
        match self {
            Named::Branch(n) => branch(n),
            Named::Tag(n) if n.starts_with(TAGS) => n.clone(),
            Named::Tag(n) => format!("{TAGS}{n}"),
        }
    }
    /// Where it points. The error says the name to its owner only.
    pub fn find<'a>(&self, names: &'a Names) -> Result<&'a Ref> {
        let (kind, n) = match self {
            Named::Branch(n) => ("branch", n),
            Named::Tag(n) => ("tag", n),
        };
        let r = names.refs.get(&self.full()).ok_or_else(|| anyhow!("the pin has no {kind} {}", shown(n)))?;
        if r.what.is_some() {
            bail!("the {kind} {} leads to no commit", shown(n));
        }
        Ok(r)
    }
}

/// The branches of a pin, or its tags.
pub fn list(inst: &Instance, seed: &Seed, pin: &PinId, tags: bool) -> Result<Vec<Row>> {
    let index = index_of(seed, pin)?;
    let (_, names) = read(inst, seed, pin)?;
    let some: Vec<(&str, &Ref)> = if tags { names.tags().collect() } else { names.branches().collect() };
    let mut at: Vec<Cid> = some.iter().map(|(_, r)| r.at).collect();
    at.sort();
    at.dedup();
    let blocks = InstanceBlocks::new(&inst.base);
    let records = read_all(&blocks, &at);
    some.into_iter()
        .map(|(name, r)| {
            let bytes = records.get(&r.at).cloned().flatten().ok_or_else(|| anyhow!("version {} is missing on {}", r.at, inst.base))?;
            let rec = verify::verify_version(pin, &r.at, &bytes)?;
            let root = seed.root_key(index, rec.enc.epoch);
            kunai_core::names::check_commit_of(r, &rec, &root)?;
            Ok(Row {
                name: name.into(),
                default: !tags && names.default.as_deref() == Some(&*branch(name)),
                commit: git::hex(&r.peeled()?),
                tag: (!r.tags.is_empty()).then(|| git::hex(&r.id)),
                version: r.at.to_string(),
                n: rec.n,
                created: rec.created,
                title: verify::open_meta(&rec, &root)?.title,
            })
        })
        .collect()
}

/// Sign a head with the names as `edit` leaves them and publish it, again
/// when somebody else was first. `edit` sees the names as they are then, and
/// says whether anything is to be changed.
pub fn change(inst: &Instance, seed: &Seed, pin: &PinId, edit: &mut dyn FnMut(&PinState, &mut Names) -> Result<bool>) -> Result<Option<u64>> {
    let index = index_of(seed, pin)?;
    for _ in 0..8 {
        let (state, mut names) = read(inst, seed, pin)?;
        if !edit(&state, &mut names)? {
            return Ok(None);
        }
        names.add_proofs(&crate::stamp::gather(inst, seed, index, &names));
        let (_, head, ipns, seq) = build::prepare_head(seed, index, Some(&state), &names, state.version, now())?;
        let body = BatchBody { schema: kunai_core::SCHEMA, versions: vec![], head, ipns }.encode();
        match inst.post_signed("/api/v1/publish/batch", &mut || Ok(body.clone())) {
            Ok(_) => {
                inst.record_seq(pin, seq);
                return Ok(Some(seq));
            }
            Err(PublishError::Conflict(_)) => continue,
            Err(PublishError::Other(e)) => return Err(e),
        }
    }
    bail!("the pin kept changing; try again")
}

/// Whether new blocks of a pin are compressed; `on` changes it. Blocks that
/// are stored stay as they are.
pub fn compression(inst: &Instance, seed: &Seed, pin: &PinId, on: Option<bool>) -> Result<bool> {
    if let Some(on) = on {
        change(inst, seed, pin, &mut |_, names| Ok(std::mem::replace(&mut names.plain, !on) == on))?;
        return Ok(on);
    }
    Ok(!read(inst, seed, pin)?.1.plain)
}

/// Make another branch the default. Its old name stays where it is.
pub fn set_default(inst: &Instance, seed: &Seed, pin: &PinId, name: &str) -> Result<()> {
    let full = branch(name);
    for _ in 0..5 {
        let (state, names) = read(inst, seed, pin)?;
        if !state.record.is_tree() {
            bail!("the pin {pin} is a single file: it has one branch");
        }
        if !full.starts_with(kunai_core::names::BRANCHES) || !names.refs.contains_key(&full) {
            bail!("the pin has no branch {}; push it first", shown(name));
        }
        // Links and new versions read the default branch with today's keys.
        let epochs = crate::rekey::catch_up(inst, seed, pin, &full)?;
        let mut rekeyed = false;
        change(inst, seed, pin, &mut |_, names| {
            rekeyed = epochs != (names.epoch, names.rekeyed.clone());
            if rekeyed || names.default.as_ref() == Some(&full) {
                return Ok(false);
            }
            if !names.refs.contains_key(&full) {
                bail!("the branch {} was deleted", shown(name));
            }
            names.default = Some(full.clone());
            Ok(true)
        })?;
        if !rekeyed {
            return Ok(());
        }
    }
    bail!("the pin kept changing; try again")
}

/// A version no name leads to.
#[derive(Clone, Debug, Serialize)]
pub struct Unreached {
    #[serde(serialize_with = "as_text")]
    pub version: Cid,
    pub n: u64,
    pub commit: String,
    pub created: u64,
    pub title: Option<String>,
}

fn as_text<S: serde::Serializer>(c: &Cid, s: S) -> std::result::Result<S::Ok, S::Error> {
    s.collect_str(c)
}

/// The versions the instance holds and no name leads to, newest first. The
/// instance says which there are; what the names lead to is walked and
/// checked here, so a version that is in use is never among them.
pub fn unreached(inst: &Instance, seed: &Seed, pin: &PinId) -> Result<Vec<Unreached>> {
    let index = index_of(seed, pin)?;
    let blocks = InstanceBlocks::new(&inst.base);
    // First what is there: a version published after this is not in the list.
    let mut there: Vec<Cid> = vec![];
    let mut next = Some(format!("/api/v1/pins/{pin}?limit=1000"));
    while let Some(at) = next {
        let v = pace::json(inst.get_paced(&at)?.error_for_status()?)?;
        for e in v["versions"].as_array().into_iter().flatten() {
            there.push(kunai_core::cids::parse(e["cid"].as_str().unwrap_or_default())?);
        }
        next = v["page"]["next"].as_str().map(Into::into);
    }
    let (_, names) = read(inst, seed, pin)?;
    let mut walk = Walk::new(&blocks, *pin, false);
    let mut used: HashSet<Cid> = HashSet::new();
    walk.bring(&names.refs.values().map(|r| r.at).collect::<Vec<_>>());
    names.refs.values().try_for_each(|r| walk.from(r.at))?;
    while let Some((cid, rec)) = walk.step()? {
        used.insert(cid);
        for (p, _) in walk.parents(&rec)? {
            walk.from(p)?;
        }
    }
    there.retain(|c| !used.contains(c));
    let mut out = vec![];
    for some in there.chunks(1000) {
        let records = read_all(&blocks, some);
        for c in some {
            // The record of a version that was taken down is not served.
            let bytes = match records.get(c) {
                Some(b) => b.clone(),
                None => blocks.block(c)?,
            };
            let Some(bytes) = bytes else { continue };
            let rec = verify::verify_version(pin, c, &bytes)?;
            let meta = verify::open_meta(&rec, &seed.root_key(index, rec.enc.epoch))?;
            out.push(Unreached { version: *c, n: rec.n, commit: git::hex(&meta.git.id20()?), created: rec.created, title: meta.title });
        }
    }
    out.sort_by_key(|u| std::cmp::Reverse(u.n));
    Ok(out)
}

/// Remove these versions: the head stops keeping them, then a signed request
/// removes them. The instance refuses it when a name leads to one by then.
pub fn prune(inst: &Instance, seed: &Seed, pin: &PinId, versions: &[Unreached]) -> Result<u64> {
    let index = index_of(seed, pin)?;
    let gone: HashSet<Cid> = versions.iter().map(|v| v.version).collect();
    change(inst, seed, pin, &mut |_, names| {
        let had = names.kept.len();
        names.kept.retain(|k| !gone.contains(k));
        Ok(names.kept.len() != had)
    })?;
    // Children first: until the last request every parent is there.
    let mut done = 0;
    let cids: Vec<Cid> = versions.iter().map(|v| v.version).collect();
    for some in cids.chunks(MAX_HAVE) {
        let v = inst.post_signed("/api/v1/prune", &mut || Ok(build::prepare_prune(seed, index, &inst.base, some, now())?.encode())).map_err(|e| match e {
            PublishError::Conflict(v) => anyhow!("{}; run the same command again", v["message"].as_str().unwrap_or("the pin changed")),
            PublishError::Other(e) => e,
        })?;
        done += v["pruned"].as_u64().unwrap_or(0);
    }
    Ok(done)
}

/// Version `n` of a pin on any of its branches, or one that is only kept.
pub fn numbered(inst: &Instance, seed: &Seed, pin: &PinId, n: u64) -> Result<(Cid, VersionRecord)> {
    let (_, names) = read(inst, seed, pin)?;
    let blocks = InstanceBlocks::new(&inst.base);
    let mut walk = Walk::new(&blocks, *pin, false);
    let tips: Vec<Cid> = names.refs.values().map(|r| r.at).chain(names.kept.iter().copied()).collect();
    walk.bring(&tips);
    tips.into_iter().try_for_each(|c| walk.from(c))?;
    while let Some((cid, rec)) = walk.step()? {
        if rec.n == n {
            return Ok((cid, rec));
        }
        if rec.n < n {
            break;
        }
        for (p, _) in walk.parents(&rec)? {
            walk.from(p)?;
        }
    }
    bail!("version {n} does not exist")
}
