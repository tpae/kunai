//! Share links: the token in the link, the grant the server keeps for it,
//! and what the owner's client builds and a reader's client opens.
//!
//! A token gives two values by separate derivations. The lookup ID names the
//! grant on the server; the wrapping key opens the node key inside it. The
//! server sees the token only in a request to the link's own address.

use crate::access::{Access, Shared};
use crate::cids::Cid;
use crate::crypto::{AD_GRANT_BODY, AD_GRANT_OWN, ad_grant, open_padded_as, seal_padded_as};
use crate::keys::{NodeKey, Secret, Seed, Tag, hkdf32, random_bytes};
use crate::names::Handle;
use crate::records::{DOMAIN_GRANT, Ext, Origin, SigEntry, Signed, V4, from_cbor_strict, from_sealed, to_cbor};
use crate::signed_record;
use crate::util::{b64url, key_from_b64url};
use crate::wire::GrantBody;
use crate::{Error, Result, SCHEMA};
use serde::{Deserialize, Serialize};

pub const INFO_LOOKUP: &str = "kunai/v2/grant/lookup";
pub const INFO_WRAP: &str = "kunai/v2/grant/wrap";

/// Longest window after first use, in seconds.
pub const MAX_WINDOW: u64 = 30 * 86_400;
/// Longest label, in bytes.
pub const MAX_LABEL: usize = 200;

/// The secret in a share link. Its `Debug` form does not show it.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(Secret);

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(..)")
    }
}

impl Token {
    pub fn generate() -> Self {
        Token(Secret(random_bytes()))
    }
    pub fn from_bytes(b: [u8; 32]) -> Self {
        Token(Secret(b))
    }
    /// The error never repeats what was given.
    pub fn parse(s: &str) -> Result<Self> {
        let bad = || Error::Link("a share link ends in 43 letters, digits, - and _".into());
        let t = key_from_b64url(s).map_err(|_| bad())?;
        // One spelling per token: the last character has spare bits.
        if b64url(&t) != s { Err(bad()) } else { Ok(Token(Secret(t))) }
    }
    /// The form in a link: 43 characters of base64url.
    pub fn text(&self) -> String {
        b64url(&self.0.0)
    }
    pub fn lookup(&self) -> [u8; 32] {
        hkdf32(&self.0.0, INFO_LOOKUP)
    }
    pub fn wrap(&self) -> [u8; 32] {
        hkdf32(&self.0.0, INFO_WRAP)
    }
}

/// What the server keeps for one share link.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    pub schema: u64,
    /// The instance's origin, as [`crate::util::origin`] writes it.
    pub origin: String,
    #[serde(with = "serde_bytes")]
    pub pin: Vec<u8>,
    #[serde(with = "serde_bytes")]
    pub lookup: Vec<u8>,
    /// The one version this link shows, or null to follow the latest.
    pub version: Option<Cid>,
    /// The handle of the branch or tag the link follows, when it is not the
    /// default branch. Since schema 4; before, only the sealed body says it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follows: Option<serde_bytes::ByteBuf>,
    /// [`Wrapped`], sealed under the token's wrapping key.
    #[serde(with = "serde_bytes")]
    pub body: Vec<u8>,
    /// [`Note`], sealed under the owner's key.
    #[serde(with = "serde_bytes")]
    pub own: Vec<u8>,
    /// Unix seconds.
    pub expires: Option<u64>,
    /// Seconds after first use.
    pub window: Option<u64>,
    pub created: u64,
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
signed_record!(Grant, DOMAIN_GRANT, "grant", v4);

/// What a holder of the token gets.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
struct Wrapped {
    #[serde(with = "serde_bytes")]
    key: Vec<u8>,
    epoch: u64,
    name: Option<String>,
    route: Vec<serde_bytes::ByteBuf>,
    /// The branch or tag the link follows: its handle and its name. Both are
    /// left out when it follows the default branch or shows one version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    follow: Option<serde_bytes::ByteBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "ref")]
    name_of: Option<String>,
    /// The owner lets whoever has the link make a fork.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    fork: bool,
    /// What the pin is a fork of, for a link to a path: its holder cannot open
    /// the metadata of a version, which says it to everybody else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    forked: Option<Origin>,
}

/// What the owner sees in the list of a pin's links.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Note {
    /// The path the link covers, empty for the whole pin.
    pub path: String,
    pub label: Option<String>,
    /// The branch or tag it follows, by its full name; `None` for the default
    /// branch or one version.
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "ref")]
    pub follows: Option<String>,
    /// Whether its reader may make a fork.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fork: bool,
}

/// What a new link gives.
#[derive(Clone, Debug)]
pub struct Terms<'a> {
    /// The key of what it covers.
    pub key: &'a NodeKey,
    /// Its path and the tags on the way there; both empty for the whole pin.
    pub path: &'a str,
    pub route: &'a [Tag],
    pub version: Option<Cid>,
    /// The full name it follows; `None` for the default branch.
    pub follow: Option<(Handle, &'a str)>,
    pub label: Option<&'a str>,
    pub expires: Option<u64>,
    pub window: Option<u64>,
    /// Whether its reader may make a fork.
    pub fork: bool,
    /// What the pin is a fork of.
    pub forked: Option<Origin>,
}

impl Grant {
    pub fn lookup32(&self) -> Result<[u8; 32]> {
        self.lookup.as_slice().try_into().map_err(|_| Error::Record("a lookup ID is 32 bytes".into()))
    }

    /// Rules anyone can check, beyond the signature.
    pub fn check_shape(&self) -> Result<()> {
        self.lookup32()?;
        let bad = |m: &str| Err(Error::Record(format!("grant: {m}")));
        if let Some(f) = &self.follows
            && (self.schema < V4 || f.len() != 16 || self.version.is_some())
        {
            return bad("what it follows is a handle of 16 bytes, in schema 4, and not beside a version");
        }
        if self.expires.is_some_and(|e| e <= self.created) {
            return bad("it ends before it begins");
        }
        if self.window.is_some_and(|w| w == 0 || w > MAX_WINDOW) {
            return bad("the window after first use is 1 second to 30 days");
        }
        if self.body.len() > 64 * 1024 / 4 || self.own.len() > 64 * 1024 / 4 {
            return bad("too large");
        }
        Ok(())
    }

    /// When this grant ends, given when it was first used.
    pub fn ends(&self, first_used: Option<u64>) -> Option<u64> {
        let w = self.window.zip(first_used).map(|(w, f)| f.saturating_add(w));
        match (self.expires, w) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Unwrap what the link covers, with the wrapping key of its token. The
    /// signature is checked by [`Signed::decode_verified`] or
    /// [`Grant::decode`].
    pub fn open(&self, wrap: &[u8; 32]) -> Result<Access> {
        let (pin, lookup) = (*self.pin_id()?.public(), self.lookup32()?);
        let bytes = open_padded_as(self.schema, wrap, &ad_grant(AD_GRANT_BODY, &pin, &lookup), &self.body, "grant")?;
        let w: Wrapped = from_sealed(self.schema, &bytes)?;
        let key = w.key.as_slice().try_into().map_err(|_| Error::Decrypt("grant"))?;
        let route = w.route.iter().map(|t| Tag::try_from(t.as_slice()).map_err(|_| Error::Decrypt("grant"))).collect::<Result<Vec<_>>>()?;
        if w.name.is_some() == route.is_empty() {
            return Err(Error::Record("a grant for a path has a name and a route".into()));
        }
        if self.schema >= V4 && self.follows != w.follow {
            return Err(Error::Record("a grant follows the name that its signed part says".into()));
        }
        let follow = match (w.follow, w.name_of) {
            (None, None) => None,
            (Some(h), Some(n)) if self.version.is_none() => Some((Handle::try_from(h.as_slice()).map_err(|_| Error::Decrypt("grant"))?, n)),
            _ => return Err(Error::Record("a grant follows a name or shows a version".into())),
        };
        Ok(Access::Shared(Shared { key: NodeKey::new(pin, w.epoch, key), name: w.name, route, version: self.version, follow, fork: w.fork, forked: w.forked }))
    }

    /// The handle of the name it follows, as its open part says it.
    pub fn followed(&self) -> Option<crate::names::Handle> {
        self.follows.as_ref().and_then(|h| h[..].try_into().ok())
    }

    /// The owner's own note about this link.
    pub fn note(&self, owner_key: &[u8; 32]) -> Result<Note> {
        let bytes = open_padded_as(self.schema, owner_key, &ad_grant(AD_GRANT_OWN, self.pin_id()?.public(), &self.lookup32()?), &self.own, "link's note")?;
        from_sealed(self.schema, &bytes)
    }

    /// Decode and check a grant record: canonical, signed by its pin.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let g: Grant = from_cbor_strict(bytes)?;
        g.verify_sig()?;
        g.check_shape()?;
        Ok(g)
    }

    /// The short form people see: the start of the lookup ID.
    pub fn short_id(&self) -> String {
        b64url(&self.lookup)[..10].to_string()
    }
}

/// Build the grant for `token` on the instance at `instance`.
pub fn prepare_grant(seed: &Seed, index: u64, instance: &str, token: &Token, t: &Terms, now: u64) -> Result<Grant> {
    let pk = seed.pin_key(index);
    let (pin, lookup) = (pk.public(), token.lookup());
    if t.key.pin != pin {
        return Err(Error::Invalid("the key is another pin's".into()));
    }
    let path = crate::tree::segments(t.path)?;
    if path.len() != t.route.len() {
        return Err(Error::Invalid("the route does not match the path".into()));
    }
    if crate::account::is_account(index) && path.first() != Some(&crate::account::SHARED) {
        return Err(Error::Invalid("only the profile of an account pin can be shared".into()));
    }
    let label = t.label.map(str::trim).filter(|l| !l.is_empty());
    if label.is_some_and(|l| l.len() > MAX_LABEL) {
        return Err(Error::TooLarge(format!("a label is at most {MAX_LABEL} bytes")));
    }
    if t.version.is_some() && t.follow.is_some() {
        return Err(Error::Invalid("a link follows a name or shows a version".into()));
    }
    let body = Wrapped {
        key: t.key.secret().to_vec(),
        epoch: t.key.epoch,
        name: path.last().map(|s| s.to_string()),
        route: t.route.iter().map(|t| serde_bytes::ByteBuf::from(t.to_vec())).collect(),
        follow: t.follow.map(|f| serde_bytes::ByteBuf::from(f.0.to_vec())),
        name_of: t.follow.map(|f| f.1.into()),
        fork: t.fork,
        forked: t.forked.clone().filter(|_| !path.is_empty()),
    };
    let own = Note { path: path.join("/"), label: label.map(Into::into), follows: t.follow.map(|f| f.1.into()), fork: t.fork };
    let g = Grant {
        schema: V4,
        origin: crate::util::origin(instance)?,
        pin: pin.to_vec(),
        lookup: lookup.to_vec(),
        version: t.version,
        follows: t.follow.map(|f| f.0.to_vec().into()),
        body: seal_padded_as(V4, &token.wrap(), &ad_grant(AD_GRANT_BODY, &pin, &lookup), &to_cbor(&body)),
        own: seal_padded_as(V4, &seed.owner_key(index), &ad_grant(AD_GRANT_OWN, &pin, &lookup), &to_cbor(&own)),
        expires: t.expires,
        window: t.window,
        created: now,
        ext: None,
        crit: None,
        sig: vec![],
        sigs: vec![],
    }
    .sign_with(&pk);
    g.check_shape()?;
    if g.encode().len() > crate::MAX_RECORD {
        return Err(Error::TooLarge("the grant record".into()));
    }
    Ok(g)
}

pub fn grant_body(g: &Grant) -> GrantBody {
    GrantBody { schema: SCHEMA, grant: g.encode() }
}
