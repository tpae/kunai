//! The browser's only way to touch bytes: everything that hashes, signs,
//! encrypts or verifies goes through here, so the browser produces exactly
//! the bytes the server and CLI do. JavaScript only moves bytes around.
//!
//! Byte arrays cross as `Uint8Array`; structured results as plain objects.
//! Keys in links are base64url strings. Times are Unix seconds.

use kunai_core::build::{Draft, Prepared, find_index as core_find_index, prepare_publish as core_publish, prepare_revoke as core_revoke, prepare_unpin as core_unpin};
use kunai_core::cids::{self, Cid};
use kunai_core::keychain::{self, KeychainKeys, KeychainPut};
use kunai_core::keys::Seed;
use kunai_core::lang;
use kunai_core::links::{self, Target};
use kunai_core::pinid::PinId;
use kunai_core::records::{Meta, Signed, VersionRecord};
use kunai_core::util::{b64url, key_from_b64url};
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
    mime: String,
    lang: String,
}

fn meta_out(m: &Meta) -> MetaOut {
    MetaOut { title: m.title.clone(), mime: m.mime.clone(), lang: lang::lang_of(m).to_string() }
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

#[wasm_bindgen]
pub fn seed_from_text(t: &str) -> R<Vec<u8>> {
    Ok(Seed::from_text(t).map_err(err)?.as_bytes().to_vec())
}

#[wasm_bindgen]
pub fn pin_id(s: &[u8], index: u32) -> R<String> {
    Ok(seed(s)?.pin_key(index as u64).pin_id().to_string())
}

#[wasm_bindgen]
pub fn find_index(s: &[u8], pin_id: &str, limit: u32) -> R<Option<u32>> {
    Ok(core_find_index(&seed(s)?, &pin(pin_id)?, limit as u64).map(|i| i as u32))
}

/// The current share key of a pin this seed owns, base64url.
#[wasm_bindgen]
pub fn link_key(s: &[u8], index: u32, generation: u32) -> R<String> {
    Ok(b64url(&seed(s)?.link_key(index as u64, generation as u64)))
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
    link_key: Option<String>,
    generation: Option<u64>,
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
        link_key: p.link_key.map(|k| b64url(&k)),
        generation: p.generation,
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
pub fn prepare_publish(s: &[u8], index: u32, text: &str, lang: &str, title: Option<String>, private: bool, ipns: &[u8], head: &[u8], version: &[u8], now: f64) -> R<JsValue> {
    let sd = seed(s)?;
    let prev = if ipns.is_empty() { None } else { Some(state_from(&sd, index, ipns, head, version, now)?) };
    let private = prev.as_ref().map_or(private, |p| p.private);
    let d = Draft { text: text.as_bytes(), meta: lang::meta_for(lang, title.filter(|t| !t.trim().is_empty())), private };
    prepared(core_publish(&sd, index as u64, prev.as_ref(), &d, now as u64).map_err(err)?)
}

#[wasm_bindgen]
pub fn prepare_revoke(s: &[u8], index: u32, ipns: &[u8], head: &[u8], version: &[u8], now: f64) -> R<JsValue> {
    let sd = seed(s)?;
    let st = state_from(&sd, index, ipns, head, version, now)?;
    prepared(core_revoke(&sd, index as u64, &st, now as u64).map_err(err)?)
}

#[wasm_bindgen]
pub fn prepare_unpin(s: &[u8], index: u32, origin: &str, target: Option<String>, now: f64) -> R<Vec<u8>> {
    let t = target.map(|c| cid(&c)).transpose()?;
    Ok(core_unpin(&seed(s)?, index as u64, origin, t, now as u64).map_err(err)?.encode())
}

/// A signed question for the plan, limits and usage of the seed's account
/// (`index` undefined) or of one of its pins, on the instance at `origin`.
#[wasm_bindgen]
pub fn prepare_usage(s: &[u8], index: Option<u32>, origin: &str, now: f64) -> R<Vec<u8>> {
    let sd = seed(s)?;
    let key = match index {
        Some(i) => sd.pin_key(i as u64),
        None => sd.profile_key(),
    };
    Ok(kunai_core::build::prepare_usage(&key, origin, now as u64).map_err(err)?.encode())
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
    generation: Option<u64>,
    private: bool,
}

#[wasm_bindgen]
pub fn verify_head(pin_id: &str, cid_s: &str, bytes: &[u8]) -> R<JsValue> {
    let h = verify::verify_head(&pin(pin_id)?, &cid(cid_s)?, bytes).map_err(err)?;
    js(&HeadOut { pin: pin_id.into(), seq: h.seq, version: h.head.to_string(), generation: h.generation, private: h.is_private() })
}

#[derive(Serialize)]
struct VersionOut {
    pin: String,
    cid: String,
    n: u64,
    prev: Option<String>,
    /// The content block, or for a repository the root tree.
    content: String,
    /// Whether the version is a repository.
    tree: bool,
    created: u64,
    private: bool,
    epoch: Option<u64>,
    meta: Option<MetaOut>,
}

fn version_out(cid: &Cid, v: &VersionRecord) -> R<VersionOut> {
    Ok(VersionOut {
        pin: v.pin_id().map_err(err)?.to_string(),
        cid: cid.to_string(),
        n: v.n,
        prev: v.prev.map(|c| c.to_string()),
        content: v.body_cid().to_string(),
        tree: v.tree.is_some(),
        created: v.created,
        private: v.is_private(),
        epoch: v.enc.as_ref().map(|e| e.epoch),
        meta: v.meta.as_ref().map(meta_out),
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

/// Check that `prev` of the child names the parent, one step back.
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

#[derive(Serialize)]
struct OpenedOut {
    text: String,
    meta: MetaOut,
}

fn opened(o: verify::Opened) -> R<JsValue> {
    js(&OpenedOut { text: String::from_utf8(o.text).map_err(err)?, meta: meta_out(&o.meta) })
}

/// Verify and decrypt a private version with a link key (from `#k=`).
#[wasm_bindgen]
pub fn open_private(pin_id: &str, key_b64: &str, head_cid: &str, head: &[u8], version_cid: &str, version: &[u8], content: &[u8]) -> R<JsValue> {
    let p = pin(pin_id)?;
    let h = verify::verify_head(&p, &cid(head_cid)?, head).map_err(err)?;
    let v = verify::verify_version(&p, &cid(version_cid)?, version).map_err(err)?;
    let k = key_from_b64url(key_b64).map_err(err)?;
    opened(verify::open_version(&h, &k, &v, content).map_err(err)?)
}

/// Verify and read a public version.
#[wasm_bindgen]
pub fn open_public(version_cid: &str, version: &[u8], content: &[u8]) -> R<JsValue> {
    let (_, v) = verify::verify_version_any(&cid(version_cid)?, version).map_err(err)?;
    opened(verify::open_public(&v, content).map_err(err)?)
}

/// Read a version of a pin this seed owns, public or private.
#[wasm_bindgen]
pub fn open_own(s: &[u8], index: u32, version_cid: &str, version: &[u8], content: &[u8]) -> R<JsValue> {
    let sd = seed(s)?;
    let p = sd.pin_key(index as u64).pin_id();
    let v = verify::verify_version(&p, &cid(version_cid)?, version).map_err(err)?;
    match &v.enc {
        None => opened(verify::open_public(&v, content).map_err(err)?),
        Some(e) => opened(verify::open_with_content_key(&v, &sd.content_key(index as u64, e.epoch), content).map_err(err)?),
    }
}

// --- Links and text helpers --------------------------------------------------

#[wasm_bindgen]
pub fn format_link(base: &str, pin_id: &str, key_b64: Option<String>, fragment: bool) -> R<String> {
    let k = key_b64.map(|k| key_from_b64url(&k)).transpose().map_err(err)?;
    Ok(links::format(base, &Target::Latest(pin(pin_id)?), k.as_ref(), fragment))
}

#[wasm_bindgen]
pub fn guess_lang(text: &str) -> String {
    lang::guess(text).to_string()
}

#[wasm_bindgen]
pub fn langs() -> R<JsValue> {
    js(&lang::LANGS)
}

#[wasm_bindgen]
pub fn scan_secrets(text: &str) -> R<JsValue> {
    js(&kunai_core::scan::scan(text))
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

/// Seal the seed and next index under the passkey's PRF output, and sign a
/// `PUT /api/v1/keychain` body for `version` (0 to create).
#[wasm_bindgen]
pub fn keychain_put(prf: &[u8], credential: &[u8], s: &[u8], next: u32, version: u32, now: f64) -> R<Vec<u8>> {
    let k = KeychainKeys::from_prf(prf).map_err(err)?;
    let data = keychain::seal(&k, credential, seed(s)?.as_bytes(), next as u64);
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
    next: u64,
}

#[wasm_bindgen]
pub fn keychain_open(prf: &[u8], credential: &[u8], data: &[u8]) -> R<JsValue> {
    let k = KeychainKeys::from_prf(prf).map_err(err)?;
    let kc = keychain::open(&k, credential, data).map_err(err)?;
    js(&KeychainOut { seed: kc.seed, next: kc.next })
}

#[wasm_bindgen]
pub fn b64url_encode(b: &[u8]) -> String {
    b64url(b)
}

#[wasm_bindgen]
pub fn b64url_decode(s: &str) -> R<Vec<u8>> {
    kunai_core::util::from_b64url(s).map_err(err)
}
