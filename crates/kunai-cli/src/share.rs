//! Share links, for the owner: make one, list a pin's, revoke one. The
//! token is made here and is in the link only: the instance gets a lookup ID
//! and a key wrapped for whoever holds the token.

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
use kunai_core::records::Finding;
use kunai_core::tree;
use kunai_core::util::from_b64url;
use kunai_core::verify;
use serde::Serialize;

/// What a new link is asked to be.
#[derive(Clone, Debug, Default)]
pub struct Ask {
    /// The file or folder it covers; empty for the whole pin.
    pub path: String,
    /// Unix seconds; `None` for a link with no end.
    pub expires: Option<u64>,
    /// Seconds after first use at which it ends.
    pub window: Option<u64>,
    /// One version instead of following the latest.
    pub version: Option<u64>,
    pub label: Option<String>,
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
    pub created: u64,
    pub expires: Option<u64>,
    pub window: Option<u64>,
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

/// Which of the scan's findings a link to `path` reaches.
pub fn reached<'a>(findings: &'a [Finding], path: &str) -> Vec<&'a Finding> {
    findings.iter().filter(|f| path.is_empty() || f.path == path || f.path.strip_prefix(path).is_some_and(|r| r.starts_with('/'))).collect()
}

/// What the scans of this pin have found so far, from the owner's note in
/// its latest version.
pub fn findings(inst: &Instance, seed: &Seed, pin: &PinId) -> Result<Vec<Finding>> {
    let index = index_of(seed, pin)?;
    let (_, _, v) = fetch::latest(inst, pin, now())?;
    Ok(verify::open_note(&v, &seed.owner_key(index))?.findings)
}

/// Make the grant for a new link, without sending it.
pub fn prepare(inst: &Instance, seed: &Seed, pin: &PinId, ask: &Ask) -> Result<(Token, Grant)> {
    let index = index_of(seed, pin)?;
    let access = Access::Owner { seed: seed.clone(), index };
    let at = fetch::at(inst, pin, ask.version.map_or(Which::Latest, Which::Number), now())?;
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
    let terms = Terms {
        key: &key,
        path: &path,
        route: &route,
        version: ask.version.map(|_| at.cid),
        label: ask.label.as_deref(),
        expires: ask.expires,
        window: ask.window,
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
        out.push(LinkRow {
            id: cids::cbor_cid(&bytes).to_string(),
            short: g.short_id(),
            path: note.path,
            label: note.label,
            version: g.version.map(|c| c.to_string()),
            created: g.created,
            expires: g.expires,
            window: g.window,
            first_used: r["first_used"].as_u64(),
            last_used: r["last_used"].as_u64(),
            ends: r["ends"].as_u64(),
        });
    }
    out.sort_by(|a, b| b.created.cmp(&a.created));
    Ok((out, v["limit"].as_u64()))
}

/// Revoke by the grant's ID. Revoking a link that is gone succeeds.
pub fn revoke(inst: &Instance, seed: &Seed, pin: &PinId, id: &Cid) -> Result<()> {
    let index = index_of(seed, pin)?;
    inst.post_signed("/api/v1/grants/revoke", &mut || Ok(prepare_unshare(seed, index, &inst.base, id, now())?.encode())).map_err(plain)?;
    Ok(())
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
