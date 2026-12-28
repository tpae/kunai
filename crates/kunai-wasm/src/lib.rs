//! The browser's only way to touch bytes: everything that hashes, signs,
//! encrypts or verifies goes through here, so the browser produces exactly
//! the bytes the server and CLI do. JavaScript only moves bytes around.
//!
//! Byte arrays cross as `Uint8Array`; structured results as plain objects.
//! Tokens and lookup IDs are base64url strings. Times are Unix seconds.

pub mod account;
pub mod compare;
mod folder;
mod fork;
pub mod outbox;
pub mod rekey;

use kunai_core::access::{Access as CoreAccess, Found};
use kunai_core::build::{self, Draft, Prepared, find_index as core_find_index, prepare_publish as core_publish, prepare_unpin as core_unpin};
use kunai_core::cids::{self, Cid};
use kunai_core::fetch::Which;
use kunai_core::git;
use kunai_core::grant::{self, Grant, Terms, Token};
use kunai_core::keychain::{self, KeychainKeys, KeychainPut};
use kunai_core::keys::Seed;
use kunai_core::lang;
use kunai_core::links::{self, Target};
use kunai_core::names::{self, BRANCHES, Names, Ref, TAGS};
use kunai_core::pinid::PinId;
use kunai_core::records::{Meta, Signed, VersionRecord};
use kunai_core::tree::{self, Child, Kind};
use kunai_core::util::b64url;
use kunai_core::verify::{self, PinState};
use serde::Serialize;
use wasm_bindgen::prelude::*;

type R<T> = Result<T, JsError>;

fn err<E: std::fmt::Display>(e: E) -> JsError {
    JsError::new(&e.to_string())
}

fn js<T: Serialize>(v: &T) -> R<JsValue> {
    v.serialize(&serde_wasm_bindgen::Serializer::new().serialize_missing_as_null(true)).map_err(err)
}

fn seed(b: &[u8]) -> R<Seed> {
    Seed::from_slice(b).map_err(err)
}

fn cid(s: &str) -> R<Cid> {
    cids::parse(s).map_err(err)
}

fn pin(s: &str) -> R<PinId> {
    PinId::parse(s).map_err(err)
}

#[derive(Serialize)]
struct MetaOut {
    title: Option<String>,
    lang: String,
    /// The first line of the commit's message; nothing where kunai wrote it.
    subject: Option<String>,
    /// `git`, `kunai`, or `automatic` for what kunai added after a re-key.
    made: &'static str,
}

fn meta_out(m: &Meta) -> MetaOut {
    let subject = m.git.message.as_ref().map(|t| String::from_utf8_lossy(t).lines().next().unwrap_or("").to_string());
    use kunai_core::edit::Maker;
    let made = match kunai_core::edit::maker(m) {
        Maker::Git => "git",
        Maker::Kunai => "kunai",
        Maker::Automatic => "automatic",
    };
    MetaOut { title: m.title.clone(), lang: lang::lang_of(m).to_string(), subject, made }
}

// --- Seed and keys -----------------------------------------------------------

#[wasm_bindgen]
pub fn seed_new() -> Vec<u8> {
    Seed::generate().as_bytes().to_vec()
}

#[wasm_bindgen]
pub fn seed_to_text(s: &[u8]) -> R<String> {
    Ok(seed(s)?.to_text())
}

/// The seed of a key file's text or of a recovery phrase.
#[wasm_bindgen]
pub fn seed_from_text(t: &str) -> R<Vec<u8>> {
    Ok(Seed::from_any(t).map_err(err)?.as_bytes().to_vec())
}

/// The seed as the 24 words of its recovery phrase.
#[wasm_bindgen]
pub fn seed_to_phrase(s: &[u8]) -> R<String> {
    Ok(seed(s)?.to_phrase().to_string())
}

#[wasm_bindgen]
pub fn pin_id(s: &[u8], index: u32) -> R<String> {
    Ok(seed(s)?.pin_key(index as u64).pin_id().to_string())
}

/// The public key of the seed's account: how an account is named.
#[wasm_bindgen]
pub fn account_id(s: &[u8]) -> R<String> {
    Ok(seed(s)?.profile_key().pin_id().to_string())
}

#[wasm_bindgen]
pub fn find_index(s: &[u8], pin_id: &str, limit: u32) -> R<Option<u32>> {
    Ok(core_find_index(&seed(s)?, &pin(pin_id)?, limit as u64).map(|i| i as u32))
}

// --- Writing -----------------------------------------------------------------

#[derive(Serialize)]
struct PreparedOut {
    #[serde(with = "serde_bytes_compat")]
    body: Vec<u8>,
    pin: String,
    n: u64,
    version: String,
    content: String,
    head: String,
    seq: u64,
}

mod serde_bytes_compat {
    pub fn serialize<S: serde::Serializer>(b: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(b)
    }
}

fn prepared(p: Prepared) -> R<JsValue> {
    js(&PreparedOut {
        body: p.body.encode(),
        pin: p.pin.to_string(),
        n: p.n,
        version: p.version_cid.to_string(),
        content: p.content_cid.to_string(),
        head: p.head_cid.to_string(),
        seq: p.seq,
    })
}

fn state_from(s: &Seed, index: u32, ipns: &[u8], head: &[u8], version: &[u8], now: f64) -> R<PinState> {
    let p = s.pin_key(index as u64).pin_id();
    Ok(verify::verify_state(&p, ipns, head, version, now as u64).map_err(err)?.0)
}

/// Build a publish. For a new version, pass the pin's current IPNS record,
/// head record and latest version record: they are verified here before
/// anything is signed on top of them. For a new pin pass empty arrays.
#[wasm_bindgen]
#[allow(clippy::too_many_arguments)]
pub fn prepare_publish(s: &[u8], index: u32, text: &str, lang: &str, title: Option<String>, ipns: &[u8], head: &[u8], version: &[u8], now: f64) -> R<JsValue> {
    let sd = seed(s)?;
    let prev = if ipns.is_empty() { None } else { Some(state_from(&sd, index, ipns, head, version, now)?) };
    // What the scan finds goes into the owner's note, so that sharing the
    // pin later can warn again.
    let findings = build::findings("", &kunai_core::scan::scan(text));
    let d = Draft { text: text.as_bytes(), meta: lang::meta_for(lang, title.filter(|t| !t.trim().is_empty())), findings };
    prepared(core_publish(&sd, index as u64, prev.as_ref(), &d, now as u64).map_err(err)?)
}

#[wasm_bindgen]
pub fn prepare_unpin(s: &[u8], index: u32, origin: &str, target: Option<String>, now: f64) -> R<Vec<u8>> {
    let t = target.map(|c| cid(&c)).transpose()?;
    Ok(core_unpin(&seed(s)?, index as u64, origin, t, now as u64).map_err(err)?.encode())
}

/// A signed question for the plan, limits and usage of the seed's account
/// (`index` undefined) or of one of its pins, on the instance at `origin`.
/// A claim that links pin `index` to this seed's account.
#[wasm_bindgen]
pub fn prepare_claim(s: &[u8], index: u32, origin: &str, now: f64) -> R<Vec<u8>> {
    Ok(build::prepare_claim(&seed(s)?, index as u64, origin, "claim", now as u64).map_err(err)?.encode())
}

#[wasm_bindgen]
pub fn prepare_usage(s: &[u8], index: Option<u32>, origin: &str, now: f64) -> R<Vec<u8>> {
    let sd = seed(s)?;
    let key = match index {
        Some(i) => sd.pin_key(i as u64),
        None => sd.profile_key(),
    };
    Ok(kunai_core::build::prepare_usage(&key, origin, now as u64).map_err(err)?.encode())
}

/// A signed question for the account's passkeys.
#[wasm_bindgen]
pub fn prepare_passkeys(s: &[u8], origin: &str, now: f64) -> R<Vec<u8>> {
    Ok(build::prepare_passkeys(&seed(s)?, origin, now as u64).map_err(err)?.encode())
}

/// A signed `passkey-add` or `passkey-remove`.
#[wasm_bindgen]
pub fn prepare_passkey(s: &[u8], op: &str, credential: &[u8], origin: &str, now: f64) -> R<Vec<u8>> {
    Ok(build::prepare_passkey(&seed(s)?, origin, op, credential, now as u64).map_err(err)?.encode())
}

// --- Names ---------------------------------------------------------------------

#[derive(Serialize)]
struct RefOut {
    /// Without `refs/heads/` or `refs/tags/`.
    name: String,
    full: String,
    /// The version it leads to.
    at: String,
    /// The commit, as git names it.
    commit: String,
    /// A tag with a tag object of its own.
    annotated: bool,
}

#[derive(Serialize)]
struct NamesOut {
    /// The full name of the default branch.
    default: Option<String>,
    /// The epoch of the pin's root key, and whether some path has its own:
    /// a branch from before is caught up before it is shared (`Rekey`).
    epoch: u64,
    rekeyed: bool,
    branches: Vec<RefOut>,
    tags: Vec<RefOut>,
}

/// The branches and tags of a pin this seed owns, opened from its sealed
/// names. Names that lead to no commit are left out.
#[wasm_bindgen]
pub fn names_of(s: &[u8], index: u32, ipns: &[u8], head: &[u8], version: &[u8], now: f64) -> R<JsValue> {
    let (sd, index) = (seed(s)?, index as u64);
    let pin = sd.pin_key(index).pin_id();
    let state = verify::verify_state(&pin, ipns, head, version, now as u64).map_err(err)?.0;
    let names = Names::of_owner(&sd, index, &state).map_err(err)?;
    let out = |prefix: &str, (n, r): (&str, &Ref)| -> R<RefOut> {
        let commit = git::hex(&r.peeled().map_err(err)?);
        Ok(RefOut { name: n.into(), full: format!("{prefix}{n}"), at: r.at.to_string(), commit, annotated: !r.tags.is_empty() })
    };
    js(&NamesOut {
        branches: names.branches().filter(|r| r.1.what.is_none()).map(|r| out(BRANCHES, r)).collect::<R<_>>()?,
        tags: names.tags().filter(|r| r.1.what.is_none()).map(|r| out(TAGS, r)).collect::<R<_>>()?,
        epoch: names.epoch,
        rekeyed: !names.rekeyed.is_empty(),
        default: names.default,
    })
}

// --- Verifying and reading ---------------------------------------------------

#[derive(Serialize)]
struct IpnsOut {
    head: String,
    sequence: u64,
    eol: u64,
}

#[wasm_bindgen]
pub fn verify_ipns(pin_id: &str, bytes: &[u8], now: f64) -> R<JsValue> {
    let i = verify::verify_ipns(&pin(pin_id)?, bytes, now as u64).map_err(err)?;
    js(&IpnsOut { head: i.head.to_string(), sequence: i.sequence, eol: i.eol })
}

#[derive(Serialize)]
struct HeadOut {
    pin: String,
    seq: u64,
    version: String,
    /// The highest number of a version of the pin, when it has names.
    last: Option<u64>,
}

#[wasm_bindgen]
pub fn verify_head(pin_id: &str, cid_s: &str, bytes: &[u8]) -> R<JsValue> {
    let h = verify::verify_head(&pin(pin_id)?, &cid(cid_s)?, bytes).map_err(err)?;
    js(&HeadOut { pin: pin_id.into(), seq: h.seq, version: h.head.to_string(), last: h.names.as_ref().map(|n| n.last) })
}

#[derive(Serialize)]
struct VersionOut {
    pin: String,
    cid: String,
    n: u64,
    prev: Option<String>,
    /// Every version it follows from, in git's order; more than one is a merge.
    parents: Vec<String>,
    /// The content block, or for a repository the root tree.
    content: String,
    /// Whether the version is a repository.
    tree: bool,
    created: u64,
    /// The epoch of the root key it is sealed under.
    epoch: u64,
}

fn version_out(cid: &Cid, v: &VersionRecord) -> R<VersionOut> {
    Ok(VersionOut {
        pin: v.pin_id().map_err(err)?.to_string(),
        cid: cid.to_string(),
        n: v.n,
        prev: v.prev.map(|c| c.to_string()),
        parents: v.all_parents().map(|c| c.to_string()).collect(),
        content: v.body_cid().to_string(),
        tree: v.tree.is_some(),
        created: v.created,
        epoch: v.enc.epoch,
    })
}

/// Verify a version record. `pin_id` may be empty for a permanent link,
/// where the record itself names its pin.
#[wasm_bindgen]
pub fn verify_version(pin_id: &str, cid_s: &str, bytes: &[u8]) -> R<JsValue> {
    let c = cid(cid_s)?;
    let v = if pin_id.is_empty() {
        verify::verify_version_any(&c, bytes).map_err(err)?.1
    } else {
        verify::verify_version(&pin(pin_id)?, &c, bytes).map_err(err)?
    };
    js(&version_out(&c, &v)?)
}

/// Check that the child names the parent as one of its parents.
#[wasm_bindgen]
pub fn verify_link(child_cid: &str, child: &[u8], parent_cid: &str, parent: &[u8]) -> R<()> {
    let (c, p) = (cid(child_cid)?, cid(parent_cid)?);
    let (_, cv) = verify::verify_version_any(&c, child).map_err(err)?;
    let (_, pv) = verify::verify_version_any(&p, parent).map_err(err)?;
    verify::verify_link(&cv, &p, &pv).map_err(err)
}

#[wasm_bindgen]
pub fn check_block(cid_s: &str, bytes: &[u8]) -> R<()> {
    cids::check(&cid(cid_s)?, bytes).map_err(err)
}

// --- Links and text helpers --------------------------------------------------

/// The address of a pin: its owner's page.
#[wasm_bindgen]
pub fn pin_link(base: &str, pin_id: &str) -> R<String> {
    Ok(links::format(base, &Target::Latest(pin(pin_id)?)))
}

/// A share link, from its token.
#[wasm_bindgen]
pub fn share_link(base: &str, token: &str) -> R<String> {
    Ok(links::format(base, &Target::Share(Token::parse(token).map_err(err)?, None)))
}

/// The lookup ID of a token: all of a share link that a page may send
/// anywhere but to the link's own address.
#[wasm_bindgen]
pub fn token_lookup(token: &str) -> R<String> {
    Ok(b64url(&Token::parse(token).map_err(err)?.lookup()))
}

#[wasm_bindgen]
pub fn guess_lang(text: &str) -> String {
    lang::guess(text).to_string()
}

/// The language of a file, by its name when the name settles it, else by
/// its text.
#[wasm_bindgen]
pub fn lang_for(name: &str, text: &str) -> String {
    lang::for_file(name, text).to_string()
}

/// `text`, `code`, `html` or `data`: which icon a file gets in a list.
#[wasm_bindgen]
pub fn kind_of(name: &str, lang: &str) -> String {
    kunai_render::kind_of(name, lang).as_str().into()
}

/// The media type of a picture the page can show, or nothing.
#[wasm_bindgen]
pub fn image_type(name: &str, bytes: &[u8]) -> Option<String> {
    lang::image_type(name, bytes).map(str::to_string)
}

#[wasm_bindgen]
pub fn is_readme(name: &str) -> bool {
    lang::is_readme(name)
}

#[wasm_bindgen]
pub fn langs() -> R<JsValue> {
    js(&lang::LANGS)
}

#[wasm_bindgen]
pub fn scan_secrets(text: &str) -> R<JsValue> {
    js(&kunai_core::scan::scan(text))
}

/// The changed parts of a text as `diff -u` shows them, three lines around each.
#[wasm_bindgen]
pub fn text_hunks(old: &str, new: &str) -> Vec<String> {
    kunai_core::diff::hunks(old, new)
}

#[wasm_bindgen]
pub fn line_diff(old: &str, new: &str) -> R<JsValue> {
    js(&kunai_core::diff::line_diff(old, new))
}

/// A short fingerprint of a version CID for the "sealed" state.
#[wasm_bindgen]
pub fn fingerprint(cid_s: &str) -> R<String> {
    let d = cids::sha256(&cid(cid_s)?.to_bytes());
    Ok(d[..6].iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().chunks(2).map(|c| c.concat()).collect::<Vec<_>>().join("-"))
}

// --- Passkey keychain ----------------------------------------------------------

#[wasm_bindgen]
pub fn keychain_salt() -> Vec<u8> {
    keychain::PRF_SALT.to_vec()
}

/// Seal the seed under the passkey's PRF output, and sign a
/// `PUT /api/v1/keychain` body for `version` (0 to create).
#[wasm_bindgen]
pub fn keychain_put(prf: &[u8], credential: &[u8], s: &[u8], version: u32, now: f64) -> R<Vec<u8>> {
    let k = KeychainKeys::from_prf(prf).map_err(err)?;
    let data = keychain::seal(&k, credential, seed(s)?.as_bytes());
    Ok(KeychainPut::new(&k, credential, data, version as u64, now as u64).encode())
}

/// Signature headers for `GET /api/v1/keychain`.
#[wasm_bindgen]
pub fn keychain_get_signature(prf: &[u8], credential: &[u8], now: f64) -> R<String> {
    let k = KeychainKeys::from_prf(prf).map_err(err)?;
    Ok(b64url(&keychain::sign_get(&k, credential, now as u64)))
}

#[derive(Serialize)]
struct KeychainOut {
    #[serde(with = "serde_bytes_compat")]
    seed: Vec<u8>,
}

#[wasm_bindgen]
pub fn keychain_open(prf: &[u8], credential: &[u8], data: &[u8]) -> R<JsValue> {
    let k = KeychainKeys::from_prf(prf).map_err(err)?;
    let kc = keychain::open(&k, credential, data).map_err(err)?;
    js(&KeychainOut { seed: kc.seed })
}

#[wasm_bindgen]
pub fn b64url_encode(b: &[u8]) -> String {
    b64url(b)
}

#[wasm_bindgen]
pub fn b64url_decode(s: &str) -> R<Vec<u8>> {
    kunai_core::util::from_b64url(s).map_err(err)
}

// --- Share links, for the owner ----------------------------------------------

/// A signed question for a pin's grants on the instance at `origin`.
#[wasm_bindgen]
pub fn prepare_grants(s: &[u8], index: u32, origin: &str, now: f64) -> R<Vec<u8>> {
    Ok(build::prepare_grants(&seed(s)?, index as u64, origin, now as u64).map_err(err)?.encode())
}

/// Revoke the grant with this ID (its record's CID).
#[wasm_bindgen]
pub fn prepare_unshare(s: &[u8], index: u32, origin: &str, grant_cid: &str, now: f64) -> R<Vec<u8>> {
    Ok(build::prepare_unshare(&seed(s)?, index as u64, origin, &cid(grant_cid)?, now as u64).map_err(err)?.encode())
}

/// Ask the instance to have this version of a pin stamped.
#[wasm_bindgen]
pub fn prepare_stamp(s: &[u8], index: u32, origin: &str, version_cid: &str, now: f64) -> R<Vec<u8>> {
    Ok(build::prepare_stamp(&seed(s)?, index as u64, origin, &cid(version_cid)?, now as u64).map_err(err)?.encode())
}

/// Ask what the instance holds of the timestamps of a pin.
#[wasm_bindgen]
pub fn prepare_proof_read(s: &[u8], index: u32, origin: &str, now: f64) -> R<Vec<u8>> {
    Ok(build::prepare_proof_read(&seed(s)?, index as u64, origin, None, now as u64).map_err(err)?.encode())
}

#[derive(Serialize)]
struct GrantOut {
    id: String,
    short: String,
    path: String,
    label: Option<String>,
    version: Option<String>,
    /// The full name of the branch or tag it follows; `None` for the
    /// default branch.
    follows: Option<String>,
    expires: Option<u64>,
    window: Option<u64>,
    created: u64,
    /// Its reader may make a fork.
    fork: bool,
}

/// One grant of a pin this seed owns, with the note only its owner reads.
#[wasm_bindgen]
pub fn read_grant(s: &[u8], index: u32, record: &[u8]) -> R<JsValue> {
    let g = Grant::decode(record).map_err(err)?;
    let sd = seed(s)?;
    if g.pin != sd.pin_key(index as u64).public() {
        return Err(err("this grant is another pin's"));
    }
    let note = g.note(&sd.owner_key(index as u64)).map_err(err)?;
    js(&GrantOut {
        id: cids::cbor_cid(record).to_string(),
        short: g.short_id(),
        path: note.path,
        label: note.label,
        version: g.version.map(|c| c.to_string()),
        follows: note.follows,
        expires: g.expires,
        window: g.window,
        created: g.created,
        fork: note.fork,
    })
}

// --- Reading ------------------------------------------------------------------

/// What opens a pin: the owner's seed, or a share link's grant and token.
/// Everything a page reads goes through one of these, on the device.
#[wasm_bindgen]
#[derive(Clone)]
pub struct Access {
    pin: PinId,
    access: CoreAccess,
    /// The one version a grant names.
    only: Option<Cid>,
}

#[wasm_bindgen]
impl Access {
    pub fn owner(s: &[u8], index: u32) -> R<Access> {
        let sd = seed(s)?;
        Ok(Access { pin: sd.pin_key(index as u64).pin_id(), access: CoreAccess::Owner { seed: sd, index: index as u64 }, only: None })
    }

    /// Open a grant record with its token.
    pub fn shared(record: &[u8], token: &str) -> R<Access> {
        let t = Token::parse(token).map_err(err)?;
        let g = Grant::decode(record).map_err(err)?;
        if g.lookup != t.lookup() {
            return Err(err("the instance answered with another link's grant"));
        }
        Ok(Access { pin: g.pin_id().map_err(err)?, access: g.open(&t.wrap()).map_err(err)?, only: g.version })
    }

    pub fn pin(&self) -> String {
        self.pin.to_string()
    }

    /// The one version a link shows; nothing when it follows the latest.
    pub fn only(&self) -> Option<String> {
        self.only.map(|c| c.to_string())
    }

    /// The full name of the branch or tag a link follows, which only its
    /// token opens; nothing for the default branch.
    pub fn follows(&self) -> Option<String> {
        match &self.access {
            CoreAccess::Shared(s) => s.follow.as_ref().map(|f| f.1.clone()),
            _ => None,
        }
    }

    /// The version a link shows by this verified head; nothing when the
    /// branch or tag it follows is gone.
    pub fn shown(&self, head_cid: &str, head: &[u8]) -> R<Option<String>> {
        let h = verify::verify_head(&self.pin, &cid(head_cid)?, head).map_err(err)?;
        Ok(match self.access.follows() {
            Which::Version(c) => Some(c),
            Which::Name(n) => h.names.as_ref().and_then(|x| x.at(&n)),
            _ => h.default_version(),
        }
        .map(|c| c.to_string()))
    }

    /// Whether the link allows its reader a fork.
    pub fn forks(&self) -> bool {
        matches!(&self.access, CoreAccess::Shared(s) if s.fork)
    }

    /// The last name of the one path this opens; nothing for a whole pin.
    pub fn path_name(&self) -> Option<String> {
        self.access.path_name().map(Into::into)
    }
}

/// One version, verified, opened with an [`Access`], and the blocks fetched
/// for it so far. JavaScript fetches blocks; every one is hash-checked
/// here. `resolve`, `read` and `share` answer `{need: [cid, ...]}` until
/// they have the blocks they need, then the verified result. Nothing is
/// trusted from the server but bytes: each directory on the way is checked
/// against the git tree ID and size its parent names, the root against the
/// version's signed commit, and a file against its git blob ID. With a link
/// to one path the way to it is proved by hashes and by the key.
#[wasm_bindgen]
pub struct Version {
    pin: PinId,
    access: CoreAccess,
    cid: Cid,
    record: VersionRecord,
    blocks: std::collections::HashMap<Cid, Vec<u8>>,
    /// The previous version's commit: Some(None) for version 1.
    /// The commit ID of each parent, as far as they are known.
    parents: Vec<Option<git::Oid>>,
}

#[derive(Serialize, Clone)]
struct EntryOut {
    name: String,
    kind: &'static str,
    size: u64,
    cid: String,
}

fn kind_name(c: &Child) -> &'static str {
    match c.entry.kind {
        Kind::File | Kind::Chunked if c.entry.exec => "exec",
        Kind::File | Kind::Chunked => "file",
        k => k.as_str(),
    }
}

fn entry_out(c: &Child) -> EntryOut {
    EntryOut { name: c.entry.name.clone(), kind: kind_name(c), size: c.entry.size, cid: c.cid.to_string() }
}

#[derive(Serialize)]
struct NeedOut {
    need: Vec<String>,
}

#[derive(Serialize)]
struct ResolvedOut {
    path: String,
    kind: &'static str,
    /// The directory's entries, when the path names one.
    entries: Option<Vec<EntryOut>>,
    entry: EntryOut,
    /// Everything the access covers.
    top: EntryOut,
    /// The git tree ID of the root; only for the whole pin.
    root_git: Option<String>,
    /// "checked" (against the previous version's commit too), "unchecked"
    /// when the previous record was not given, or "path" for a link to one
    /// path, which cannot open the commit.
    commit: &'static str,
    /// Directories checked on the way, the first and last included.
    dirs: usize,
}

#[derive(Serialize)]
struct FileOut {
    name: String,
    size: u64,
    #[serde(with = "serde_bytes_compat")]
    bytes: Vec<u8>,
    text: bool,
    lang: String,
}

#[derive(Serialize)]
struct SharedOut {
    #[serde(with = "serde_bytes_compat")]
    body: Vec<u8>,
    token: String,
    id: String,
    short: String,
}

#[derive(Serialize)]
struct OriginOut {
    pin: String,
    version: String,
}

#[derive(Serialize)]
struct FindingOut {
    n: u64,
    path: String,
    line: u64,
    kind: String,
}

/// What a new link is asked to be.
#[wasm_bindgen]
#[derive(Default)]
pub struct Ask {
    label: Option<String>,
    expires: Option<u64>,
    window: Option<u64>,
    fixed: bool,
    follow: Option<String>,
    /// The epoch of the pin's root key now, which gives the name its handle.
    epoch: Option<u64>,
    fork: bool,
}

/// Try `count` numbers from `from` on for an instance that asks for proof of
/// work; the answer, if one is right.
#[wasm_bindgen]
pub fn work_attempt(challenge: &str, bits: u32, from: f64, count: u32) -> R<Option<String>> {
    kunai_core::work::attempt(challenge, bits, from as u64, count.into()).map_err(err)
}

#[wasm_bindgen]
impl Ask {
    /// `expires` in Unix seconds, `window` in seconds after first use; with
    /// `fixed` the link shows this version only, with `follow` what that
    /// branch or tag (its full name) leads to, else the default branch.
    /// `epoch` is that of `names_of`.
    /// With `fork` its reader may make a fork.
    #[wasm_bindgen(constructor)]
    pub fn new(
        label: Option<String>,
        expires: Option<f64>,
        window: Option<u32>,
        fixed: bool,
        follow: Option<String>,
        epoch: Option<u32>,
        fork: Option<bool>,
    ) -> Ask {
        Ask { label, expires: expires.map(|e| e as u64), window: window.map(u64::from), fixed, follow, epoch: epoch.map(u64::from), fork: fork == Some(true) }
    }
}

enum Step<T> {
    Need(Vec<Cid>),
    Done(T),
}

fn answer<T: Serialize>(s: Step<T>) -> R<JsValue> {
    match s {
        Step::Need(n) => js(&NeedOut { need: n.iter().map(|c| c.to_string()).collect() }),
        Step::Done(o) => js(&o),
    }
}

#[wasm_bindgen]
impl Version {
    /// Verify a version record of the access's pin.
    #[wasm_bindgen(constructor)]
    pub fn new(access: &Access, version_cid: &str, version: &[u8]) -> R<Version> {
        let cid = cid(version_cid)?;
        let record = verify::verify_version(&access.pin, &cid, version).map_err(err)?;
        // After a re-key the version says what its parents' commits are.
        let said = access.access.meta(&record).ok().flatten().and_then(|m| m.git.parent_ids().ok().flatten()).unwrap_or_default();
        let parents = record.all_parents().enumerate().map(|(i, _)| said.get(i).copied()).collect();
        Ok(Version { pin: access.pin, access: access.access.clone(), cid, record, blocks: Default::default(), parents })
    }

    /// Give the record of a parent. With all of them the commit is checked.
    pub fn set_prev(&mut self, prev_cid: &str, prev: &[u8]) -> R<()> {
        let c = cid(prev_cid)?;
        let pv = verify::verify_version(&self.pin, &c, prev).map_err(err)?;
        verify::verify_link(&self.record, &c, &pv).map_err(err)?;
        // A link reaches back to the last re-key of the whole pin.
        let locked = matches!(self.access, CoreAccess::Shared(_)) && pv.enc.epoch != self.record.enc.epoch;
        if let Some(m) = if locked { None } else { self.access.meta(&pv).map_err(err)? } {
            let id = m.git.id20().map_err(err)?;
            for (p, at) in self.record.all_parents().zip(&mut self.parents) {
                if *p == c {
                    *at = Some(id);
                }
            }
        }
        Ok(())
    }

    /// Add a fetched block; its hash is checked.
    pub fn put(&mut self, cid_s: &str, bytes: Vec<u8>) -> R<()> {
        let c = cid(cid_s)?;
        cids::check(&c, &bytes).map_err(err)?;
        self.blocks.insert(c, bytes);
        Ok(())
    }

    /// The version's name and language; nothing with a link to one path,
    /// which cannot open them.
    pub fn meta(&self) -> R<JsValue> {
        js(&self.access.meta(&self.record).map_err(err)?.as_ref().map(meta_out))
    }

    /// What the pin is a fork of, `{pin, version}`, or nothing.
    pub fn forked(&self) -> R<JsValue> {
        let o = self.access.forked(&self.record).map_err(err)?;
        js(&o.map(|o| Ok::<_, JsError>(OriginOut { pin: o.pin_id().map_err(err)?.to_string(), version: o.version.to_string() })).transpose()?)
    }

    /// Possible secrets that the scans up to this version have found under
    /// `path`, for its owner: `{n, path, line, kind}`.
    pub fn findings(&self, path: &str) -> R<JsValue> {
        let CoreAccess::Owner { seed, index } = &self.access else { return Err(err("only the owner reads this")) };
        let note = verify::open_note(&self.record, &seed.owner_key(*index)).map_err(err)?;
        let found = build::reached(&note.findings, path, None);
        let out: Vec<_> = found.into_iter().map(|f| FindingOut { n: f.n, path: f.path.clone(), line: f.line, kind: f.kind.clone() }).collect();
        js(&out)
    }

    /// Resolve and verify a path below what the access covers: `{need}`,
    /// the verified directory or entry, or nothing when the version does
    /// not have what a link covers.
    pub fn resolve(&self, path: &str) -> R<JsValue> {
        answer(self.with(|src| {
            let Some(f) = self.find(src, path)? else { return Ok(None) };
            let commit = self.commit(&f)?;
            let segs = tree::segments(path)?;
            let entries = f.dir.as_ref().map(|d| tree::list_dir(src, d)).transpose()?;
            Ok(Some(ResolvedOut {
                path: segs.join("/"),
                kind: kind_name(&f.child),
                entries: entries.map(|e| e.iter().map(entry_out).collect()),
                entry: entry_out(&f.child),
                top: entry_out(&f.top),
                root_git: self.access.whole_pin().then(|| git::hex(&f.top.entry.git)),
                commit,
                dirs: f.route.len() + usize::from(f.dir.is_some()),
            }))
        })?)
    }

    /// Read and verify a file (or symlink target). `{need}` lists every
    /// missing block it can name at once (all chunks once the chunk lists
    /// are here), so a large file is fetched in parallel.
    pub fn read(&self, path: &str) -> R<JsValue> {
        let out = self.with(|src| {
            let gone = || kunai_core::Error::Invalid("this version does not have what the link covers".into());
            let f = self.find(src, path)?.ok_or_else(gone)?;
            self.commit(&f)?;
            let c = f.child;
            if c.entry.kind == Kind::Chunked {
                let missing: Vec<Cid> = tree::spans(src, &c, 0, c.entry.size)?.into_iter().map(|s| s.cid).filter(|l| !self.blocks.contains_key(l)).collect();
                if !missing.is_empty() {
                    return Ok(Err(missing));
                }
            }
            let bytes = tree::read_file(src, &c)?;
            let text = tree::is_text(c.entry.kind, &bytes);
            let lang = match self.access.meta(&self.record)? {
                // A single-file pin says itself what it holds.
                Some(m) if !self.record.is_tree() => lang::lang_of(&m).to_string(),
                _ if text => lang::for_file(&c.entry.name, std::str::from_utf8(&bytes).unwrap_or("")).to_string(),
                _ => String::new(),
            };
            Ok(Ok(FileOut { name: c.entry.name.clone(), size: c.entry.size, bytes, text, lang }))
        })?;
        answer(match out {
            Step::Need(n) | Step::Done(Err(n)) => Step::Need(n),
            Step::Done(Ok(o)) => Step::Done(o),
        })
    }

    /// Make a share link's grant for this path: `{need}`, or the request
    /// body for `POST /api/v1/grants` with the token for the link.
    pub fn share(&self, path: &str, ask: &Ask, origin: &str, now: f64) -> R<JsValue> {
        let CoreAccess::Owner { seed, index } = &self.access else { return Err(err("only the owner makes links")) };
        answer(self.with(|src| {
            let segs = tree::segments(path)?.join("/");
            // The whole pin needs no block: its key follows from the seed.
            let (key, route) = if segs.is_empty() {
                (self.access.root_key(&self.record)?, vec![])
            } else {
                let f = self.find(src, &segs)?.expect("the owner's access covers every version");
                (f.child.key, f.route)
            };
            let token = Token::generate();
            let root = seed.root_key(*index, ask.epoch.unwrap_or(self.record.enc.epoch));
            let follow = ask.follow.as_deref().map(|n| (names::handle(&root, n), n));
            let terms = Terms {
                key: &key,
                path: &segs,
                route: &route,
                version: ask.fixed.then_some(self.cid),
                label: ask.label.as_deref(),
                expires: ask.expires,
                window: ask.window,
                follow,
                fork: ask.fork,
                forked: self.access.forked(&self.record)?,
            };
            let g = grant::prepare_grant(seed, *index, origin, &token, &terms, now as u64)?;
            Ok(SharedOut { body: grant::grant_body(&g).encode(), token: token.text(), id: cids::cbor_cid(&g.encode()).to_string(), short: g.short_id() })
        })?)
    }
}

impl Version {
    fn parts(&self) -> (CoreAccess, Cid, VersionRecord) {
        (self.access.clone(), self.cid, self.record.clone())
    }

    /// The same version, without the blocks fetched for it.
    fn again(&self) -> Version {
        let (access, record, parents) = (self.access.clone(), self.record.clone(), self.parents.clone());
        Version { pin: self.pin, access, cid: self.cid, record, blocks: Default::default(), parents }
    }

    fn find(&self, src: &mut tree::Fetch, path: &str) -> kunai_core::Result<Option<Found>> {
        self.access.find(src, &self.record, path)
    }

    /// Check the signed commit where the access can open it.
    fn commit(&self, f: &Found) -> kunai_core::Result<&'static str> {
        let (Some(meta), true) = (self.access.meta(&self.record)?, self.record.is_tree()) else { return Ok("path") };
        match self.parents.iter().copied().collect::<Option<Vec<_>>>() {
            Some(p) => {
                verify::check_tree_git(&self.record, &meta, &f.top.entry.oid(), &p)?;
                Ok("checked")
            }
            None => Ok("unchecked"),
        }
    }

    /// Run `f` over the fetched blocks; a missing block becomes `Need`.
    fn with<T>(&self, f: impl FnOnce(&mut tree::Fetch) -> kunai_core::Result<T>) -> R<Step<T>> {
        with_blocks(&self.blocks, f)
    }
}

/// Run `f` over the blocks that are here; a missing one becomes `Need`.
fn with_blocks<T>(blocks: &std::collections::HashMap<Cid, Vec<u8>>, f: impl FnOnce(&mut tree::Fetch) -> kunai_core::Result<T>) -> R<Step<T>> {
    let need = std::cell::RefCell::new(Vec::new());
    let mut src = |c: &Cid| match blocks.get(c) {
        Some(b) => Ok(b.clone()),
        None => {
            need.borrow_mut().push(*c);
            Err(kunai_core::Error::Invalid(format!("block {c} not fetched yet")))
        }
    };
    let r = f(&mut src);
    let need = need.into_inner();
    match r {
        Ok(v) => Ok(Step::Done(v)),
        Err(_) if !need.is_empty() => Ok(Step::Need(need)),
        Err(e) => Err(err(e)),
    }
}
