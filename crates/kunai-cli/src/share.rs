//! Share links, for the owner: make one, list a pin's, revoke one. The
//! token is made here and is in the link only: the instance gets a lookup ID
//! and a key wrapped for whoever holds the token.

use crate::names::{self, Named};
use crate::{Instance, PublishError, index_of, now};
use anyhow::{Result, anyhow, bail};
use kunai_core::access::Access;
use kunai_core::build::{prepare_grants, prepare_unshare};
use kunai_core::cids::{self, Cid};
use kunai_core::fetch::{self, Source, Which};
use kunai_core::grant::{self, Grant, Terms, Token};
use kunai_core::keys::Seed;
use kunai_core::links::{self, Target};
use kunai_core::pinid::PinId;
use kunai_core::records::{Finding, Signed as _};
use kunai_core::tree;
use kunai_core::util::from_b64url;
use kunai_core::verify;
use serde::Serialize;
use serde_json::Value;

/// What a new link is asked to be.
#[derive(Clone, Debug, Default)]
pub struct Ask {
    /// The file or folder it covers; empty for the whole pin.
    pub path: String,
    /// Unix seconds; `None` for a link with no end.
    pub expires: Option<u64>,
    /// Seconds after first use at which it ends.
    pub window: Option<u64>,
    /// One version instead of following a branch.
    pub version: Option<u64>,
    /// The branch or tag it follows; the default branch when neither this
    /// nor `version` is given.
    pub follow: Option<Named>,
    pub label: Option<String>,
    /// Whether its reader may make a fork.
    pub fork: bool,
}

/// A link just made. The instance cannot give it back: this is the only copy.
#[derive(Clone, Debug, Serialize)]
pub struct NewLink {
    pub link: String,
    /// The grant's ID, for revoking it.
    pub id: String,
    /// The short form people see.
    pub short: String,
    pub path: String,
    pub expires: Option<u64>,
    pub window: Option<u64>,
    pub fork: bool,
}

/// One of a pin's live links, as its owner sees it.
#[derive(Clone, Debug, Serialize)]
pub struct LinkRow {
    pub id: String,
    pub short: String,
    /// Empty for the whole pin.
    pub path: String,
    pub label: Option<String>,
    pub version: Option<String>,
    /// The full name it follows; `None` for the default branch.
    pub follows: Option<String>,
    pub created: u64,
    pub expires: Option<u64>,
    pub window: Option<u64>,
    /// Whether its reader may make a fork.
    pub fork: bool,
    pub first_used: Option<u64>,
    pub last_used: Option<u64>,
    /// When it ends, as things stand.
    pub ends: Option<u64>,
}

fn plain(e: PublishError) -> anyhow::Error {
    match e {
        PublishError::Conflict(v) => anyhow!("{}", v["message"].as_str().unwrap_or("conflict")),
        PublishError::Other(e) => e,
    }
}

/// What the scans of this pin have found so far, from the owner's note in
/// the version the link would show.
pub fn findings(inst: &Instance, seed: &Seed, pin: &PinId, ask: &Ask) -> Result<Vec<Finding>> {
    let v = at(inst, seed, pin, ask)?.version;
    Ok(verify::open_note(&v, &seed.owner_key(index_of(seed, pin)?))?.findings)
}

/// The version a link would show now.
fn at(inst: &Instance, seed: &Seed, pin: &PinId, ask: &Ask) -> Result<fetch::At> {
    let which = match (&ask.follow, ask.version) {
        (Some(_), Some(_)) => bail!("a link follows a branch or a tag, or shows one version"),
        (Some(f), None) => Which::Version(f.find(&names::read(inst, seed, pin)?.1)?.at),
        (None, Some(n)) => Which::Number(n),
        (None, None) => Which::Latest,
    };
    Ok(fetch::at(inst, pin, which, now())?)
}

/// Make the grant for a new link, without sending it.
pub fn prepare(inst: &Instance, seed: &Seed, pin: &PinId, ask: &Ask) -> Result<(Token, Grant)> {
    let index = index_of(seed, pin)?;
    let access = Access::Owner { seed: seed.clone(), index };
    // A branch that has not moved since a re-key is read with older keys,
    // and what is pushed to it next is not.
    if let Some(f @ Named::Branch(_)) = &ask.follow {
        f.find(&names::read(inst, seed, pin)?.1)?;
        crate::rekey::catch_up(inst, seed, pin, &f.full())?;
    }
    if ask.follow.is_some() {
        // A pin from before names has none that a link could follow yet.
        names::change(inst, seed, pin, &mut |state, _| Ok(state.names.is_none()))?;
    }
    let at = at(inst, seed, pin, ask)?;
    let path = tree::segments(&tree::nfc(&ask.path))?.join("/");
    let (key, route) = if path.is_empty() {
        (access.root_key(&at.version)?, vec![])
    } else {
        if !at.version.is_tree() {
            bail!("this pin is a single file: share it whole");
        }
        let f = access.find(&mut |c: &Cid| inst.block(c), &at.version, &path)?.expect("the owner's access covers every version");
        (f.child.key, f.route)
    };
    let token = Token::generate();
    let follow = match &ask.follow {
        Some(f) => {
            let root = seed.root_key(index, names::read(inst, seed, pin)?.1.epoch);
            Some((kunai_core::names::handle(&root, &f.full()), f.full()))
        }
        None => None,
    };
    let terms = Terms {
        key: &key,
        path: &path,
        route: &route,
        version: ask.version.map(|_| at.cid),
        label: ask.label.as_deref(),
        expires: ask.expires,
        window: ask.window,
        follow: follow.as_ref().map(|(h, n)| (*h, &**n)),
        fork: ask.fork,
        forked: access.forked(&at.version)?,
    };
    let g = grant::prepare_grant(seed, index, &inst.base, &token, &terms, now())?;
    Ok((token, g))
}

/// Make a share link. A lost answer is asked for again: the same grant twice
/// is one link.
pub fn create(inst: &Instance, seed: &Seed, pin: &PinId, ask: &Ask) -> Result<NewLink> {
    let (token, g) = prepare(inst, seed, pin, ask)?;
    inst.post_cbor("/api/v1/grants", grant::grant_body(&g).encode()).map_err(plain)?;
    Ok(NewLink {
        link: links::format(&inst.base, &Target::Share(token, None)),
        id: cids::cbor_cid(&kunai_core::records::Signed::encode(&g)).to_string(),
        short: g.short_id(),
        path: g.note(&seed.owner_key(index_of(seed, pin)?))?.path,
        expires: g.expires,
        window: g.window,
        fork: ask.fork,
    })
}

/// A pin's live links, newest first, and how many its plan allows.
pub fn list(inst: &Instance, seed: &Seed, pin: &PinId) -> Result<(Vec<LinkRow>, Option<u64>)> {
    let index = index_of(seed, pin)?;
    let v = inst.post_signed("/api/v1/grants/list", &mut || Ok(prepare_grants(seed, index, &inst.base, now())?.encode())).map_err(plain)?;
    let mut out = vec![];
    for r in v["grants"].as_array().into_iter().flatten() {
        let bytes = from_b64url(r["grant"].as_str().unwrap_or_default())?;
        let g = Grant::decode(&bytes)?;
        if g.pin != pin.public() {
            bail!("{} listed another pin's link", inst.base);
        }
        let note = g.note(&seed.owner_key(index))?;
        out.push(row(cids::cbor_cid(&bytes).to_string(), &g, note, r));
    }
    out.sort_by_key(|l| std::cmp::Reverse(l.created));
    Ok((out, v["limit"].as_u64()))
}

/// Revoke by the grant's ID. Revoking a link that is gone succeeds.
pub fn revoke(inst: &Instance, seed: &Seed, pin: &PinId, id: &Cid) -> Result<()> {
    let index = index_of(seed, pin)?;
    inst.post_signed("/api/v1/grants/revoke", &mut || Ok(prepare_unshare(seed, index, &inst.base, id, now())?.encode())).map_err(plain)?;
    Ok(())
}

/// Revoke a link of one of this seed's pins. Its grant says which pin it is
/// of: asking for it is a use of the link, which ends now.
pub fn revoke_link(inst: &Instance, seed: &Seed, link: &links::Link) -> Result<LinkRow> {
    let Target::Share(token, _) = &link.target else { bail!("this is no share link") };
    let g = inst.grant(token)?;
    let pin = g.pin_id()?;
    let index = index_of(seed, &pin).map_err(|_| anyhow!("this link is for a pin that was not made with this key: only its owner can turn it off"))?;
    let (id, note) = (cids::cbor_cid(&kunai_core::records::Signed::encode(&g)), g.note(&seed.owner_key(index))?);
    revoke(inst, seed, &pin, &id)?;
    Ok(row(id.to_string(), &g, note, &Value::Null))
}

fn row(id: String, g: &Grant, note: grant::Note, used: &Value) -> LinkRow {
    LinkRow {
        id,
        short: g.short_id(),
        path: note.path,
        label: note.label,
        version: g.version.map(|c| c.to_string()),
        follows: note.follows,
        created: g.created,
        expires: g.expires,
        window: g.window,
        fork: note.fork,
        first_used: used["first_used"].as_u64(),
        last_used: used["last_used"].as_u64(),
        ends: used["ends"].as_u64(),
    }
}

/// The live link that `what` names: a share link, a full ID, or the start of
/// the short ID in the list.
pub fn find(rows: &[LinkRow], what: &str) -> Result<LinkRow> {
    let what = what.trim();
    let short = match links::parse(what) {
        Ok(links::Link { target: Target::Share(t, _), .. }) => kunai_core::util::b64url(&t.lookup())[..10].to_string(),
        _ => what.to_string(),
    };
    let hits: Vec<_> = rows.iter().filter(|r| r.id == short || (short.len() >= 4 && r.short.starts_with(&short))).collect();
    match hits.as_slice() {
        [r] => Ok((*r).clone()),
        [] => bail!("this pin has no such link (it may have ended or been revoked); `kunai links <pin>` lists them"),
        _ => bail!("{} links start with that; give more of the ID", hits.len()),
    }
}
