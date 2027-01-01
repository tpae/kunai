//! XChaCha20-Poly1305 sealing and the associated-data rules.
//!
//! A sealed value is a 24-byte nonce followed by ciphertext and tag.
//! Associated data always starts with a purpose string and the pin's public
//! key, so that no sealed value can stand in for another kind or another pin.

use crate::keys::random_bytes;
use crate::{Error, Result};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};

pub const ALG: &str = "xchacha20poly1305";
pub const NONCE_LEN: usize = 24;

pub const AD_META: &[u8] = b"kunai/v2/meta";
pub const AD_OWN: &[u8] = b"kunai/v2/own";
pub const AD_GRANT_BODY: &[u8] = b"kunai/v2/grant/body";
pub const AD_GRANT_OWN: &[u8] = b"kunai/v2/grant/own";
pub const AD_FILE: &[u8] = b"kunai/v2/file";
pub const AD_SYMLINK: &[u8] = b"kunai/v2/symlink";
pub const AD_TREE: &[u8] = b"kunai/v2/tree";
/// HMAC message that turns a sealing key into its nonce key.
pub const NONCE_KEY_INFO: &[u8] = b"kunai/v2/nonce-key";

fn ad(tag: &[u8], pin: &[u8; 32], nums: &[u64]) -> Vec<u8> {
    let mut v = Vec::with_capacity(tag.len() + 32 + 8 * nums.len());
    v.extend_from_slice(tag);
    v.extend_from_slice(pin);
    for n in nums {
        v.extend_from_slice(&n.to_be_bytes());
    }
    v
}

/// Sealed metadata: purpose ‖ pin public key ‖ version number (u64 BE).
pub fn ad_meta(pin: &[u8; 32], n: u64) -> Vec<u8> {
    ad(AD_META, pin, &[n])
}
/// The owner's note of a version: purpose ‖ pin ‖ version number (u64 BE).
pub fn ad_own(pin: &[u8; 32], n: u64) -> Vec<u8> {
    ad(AD_OWN, pin, &[n])
}
/// File and chunk blocks: purpose ‖ pin. No version number and no position,
/// so an unchanged file keeps its block; hash links fix where a block sits.
pub fn ad_file(pin: &[u8; 32]) -> Vec<u8> {
    ad(AD_FILE, pin, &[])
}
/// Symlink targets: purpose ‖ pin.
pub fn ad_symlink(pin: &[u8; 32]) -> Vec<u8> {
    ad(AD_SYMLINK, pin, &[])
}
/// A submodule's commit ID: purpose ‖ pin.
pub fn ad_gitlink(pin: &[u8; 32]) -> Vec<u8> {
    ad(b"kunai/v3/gitlink", pin, &[])
}
/// The names of a pin in its head record: purpose ‖ pin.
pub fn ad_names(pin: &[u8; 32]) -> Vec<u8> {
    ad(b"kunai/v3/names", pin, &[])
}
/// What of the names only the owner reads: purpose ‖ pin.
pub fn ad_names_own(pin: &[u8; 32]) -> Vec<u8> {
    ad(b"kunai/v3/names-own", pin, &[])
}
/// Sealed entries of a tree block: purpose ‖ pin.
pub fn ad_tree(pin: &[u8; 32]) -> Vec<u8> {
    ad(AD_TREE, pin, &[])
}
/// The same three with what is sealed in another form (docs/protocol.md, "Layout 4"):
/// a file block or a tree block's entries compressed, and the list of a large
/// file's pieces. The label says which form it is, to whoever can open it.
pub fn ad_file_squeezed(pin: &[u8; 32]) -> Vec<u8> {
    ad(b"kunai/v4/file", pin, &[])
}
pub fn ad_tree_squeezed(pin: &[u8; 32]) -> Vec<u8> {
    ad(b"kunai/v4/tree", pin, &[])
}
pub fn ad_pieces(pin: &[u8; 32]) -> Vec<u8> {
    ad(b"kunai/v4/pieces", pin, &[])
}
/// The proof of a version's timestamp: purpose ‖ pin.
pub fn ad_proof(pin: &[u8; 32]) -> Vec<u8> {
    ad(b"kunai/v4/proof", pin, &[])
}
/// A sealed part of a grant (`AD_GRANT_BODY` or `AD_GRANT_OWN`): purpose ‖
/// pin ‖ lookup ID.
pub fn ad_grant(what: &[u8], pin: &[u8; 32], lookup: &[u8; 32]) -> Vec<u8> {
    [what, &pin[..], &lookup[..]].concat()
}

/// Sizes of padded plaintexts are multiples of this.
pub const PAD: usize = 512;

/// [`seal_as`] with a random nonce after padding to a multiple of [`PAD`] bytes
/// (a 4-byte big-endian length, the value, zeros), so that the size does not
/// tell what is inside.
pub fn seal_padded_as(schema: u64, key: &[u8; 32], ad: &[u8], pt: &[u8]) -> Vec<u8> {
    seal_as(schema, key, ad, &pad(pt))
}

pub fn pad(pt: &[u8]) -> Vec<u8> {
    let mut v = (pt.len() as u32).to_be_bytes().to_vec();
    v.extend_from_slice(pt);
    v.resize(v.len().next_multiple_of(PAD), 0);
    v
}

/// Open what [`seal_padded_as`] made.
pub fn open_padded_as(schema: u64, key: &[u8; 32], ad: &[u8], sealed: &[u8], what: &'static str) -> Result<Vec<u8>> {
    unpad(open_as(schema, key, ad, sealed, what)?, what)
}

/// What [`pad`] was given.
pub fn unpad(mut v: Vec<u8>, what: &'static str) -> Result<Vec<u8>> {
    let n = v.get(..4).map(|b| u32::from_be_bytes(b.try_into().unwrap()) as usize).ok_or(Error::Decrypt(what))?;
    if v.len() - 4 < n || v.len() != (n + 4).next_multiple_of(PAD) || v[4 + n..].iter().any(|b| *b != 0) {
        return Err(Error::Decrypt(what));
    }
    v.truncate(4 + n);
    Ok(v.split_off(4))
}

/// Bytes that the commitment adds to a sealed value.
pub const COMMIT_LEN: usize = 32;

/// What a key gives for one nonce and one associated data: the commitment that
/// stands before the ciphertext, and the key that is sealed under.
/// `HKDF-SHA256(key, "kunai/v4/commit" ‖ nonce ‖ ad)`, 64 bytes.
pub fn committed_key(key: &[u8; 32], nonce: &[u8; NONCE_LEN], ad: &[u8]) -> ([u8; COMMIT_LEN], [u8; 32]) {
    let mut out = [0u8; 64];
    let info = [&b"kunai/v4/commit"[..], nonce, ad].concat();
    hkdf::Hkdf::<sha2::Sha256>::new(None, key).expand(&info, &mut out).expect("under 255 hashes");
    let (mut c, mut k) = ([0; COMMIT_LEN], [0; 32]);
    c.copy_from_slice(&out[..COMMIT_LEN]);
    k.copy_from_slice(&out[COMMIT_LEN..]);
    (c, k)
}

/// Seal with a fresh random nonce so that the value commits to its key, nonce
/// and associated data, and so to its text: nobody can make one that opens
/// under two keys. How schema 4 seals what schema 3 sealed with [`seal`].
/// Nonce ‖ commitment ‖ ciphertext and tag.
pub fn seal_committed(key: &[u8; 32], ad: &[u8], pt: &[u8]) -> Vec<u8> {
    let nonce = random_bytes();
    let (c, k) = committed_key(key, &nonce, ad);
    let sealed = seal_with_nonce(&k, &nonce, ad, pt);
    [&nonce[..], &c, &sealed[NONCE_LEN..]].concat()
}

/// Open what [`seal_committed`] made, and nothing else.
pub fn open_committed(key: &[u8; 32], ad: &[u8], sealed: &[u8], what: &'static str) -> Result<Vec<u8>> {
    let short = || Error::Decrypt(what);
    let (nonce, rest) = sealed.split_first_chunk::<NONCE_LEN>().ok_or_else(short)?;
    let (commit, ct) = rest.split_first_chunk::<COMMIT_LEN>().ok_or_else(short)?;
    let (c, k) = committed_key(key, nonce, ad);
    if !bool::from(subtle::ConstantTimeEq::ct_eq(&c[..], &commit[..])) {
        return Err(Error::Decrypt(what));
    }
    open(&k, ad, &[&nonce[..], ct].concat(), what)
}

/// Seal as records of `schema` do.
pub fn seal_as(schema: u64, key: &[u8; 32], ad: &[u8], pt: &[u8]) -> Vec<u8> {
    if schema >= crate::records::V4 { seal_committed(key, ad, pt) } else { seal(key, ad, pt) }
}
/// Open as records of `schema` are sealed.
pub fn open_as(schema: u64, key: &[u8; 32], ad: &[u8], sealed: &[u8], what: &'static str) -> Result<Vec<u8>> {
    if schema >= crate::records::V4 { open_committed(key, ad, sealed, what) } else { open(key, ad, sealed, what) }
}

fn hmac256(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    use hmac::{KeyInit as _, Mac};
    let mut m = hmac::Hmac::<sha2::Sha256>::new_from_slice(key).expect("HMAC takes any key length");
    for p in parts {
        m.update(p);
    }
    m.finalize().into_bytes().into()
}

/// The nonce of a deterministically sealed block: the first 24 bytes of
/// HMAC-SHA256(nonce key, ad ‖ plaintext), where the nonce key is
/// HMAC-SHA256(sealing key, `kunai/v2/nonce-key`). Equal plaintexts under
/// the same key and associated data seal to equal bytes, which is what
/// lets an unchanged file keep its CID; nothing else repeats a nonce.
pub fn det_nonce(key: &[u8; 32], ad: &[u8], pt: &[u8]) -> [u8; NONCE_LEN] {
    let nk = hmac256(key, &[NONCE_KEY_INFO]);
    hmac256(&nk, &[ad, pt])[..NONCE_LEN].try_into().unwrap()
}

/// Seal with the deterministic nonce of [`det_nonce`].
pub fn seal_det(key: &[u8; 32], ad: &[u8], pt: &[u8]) -> Vec<u8> {
    seal_with_nonce(key, &det_nonce(key, ad, pt), ad, pt)
}

pub fn seal_with_nonce(key: &[u8; 32], nonce: &[u8; NONCE_LEN], ad: &[u8], pt: &[u8]) -> Vec<u8> {
    let c = XChaCha20Poly1305::new_from_slice(key).expect("32-byte key");
    let ct = c.encrypt(&XNonce::from(*nonce), Payload { msg: pt, aad: ad }).expect("encryption cannot fail for in-memory buffers");
    let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
    out.extend_from_slice(nonce);
    out.extend_from_slice(&ct);
    out
}

/// Seal with a fresh random nonce.
pub fn seal(key: &[u8; 32], ad: &[u8], pt: &[u8]) -> Vec<u8> {
    seal_with_nonce(key, &random_bytes(), ad, pt)
}

pub fn open(key: &[u8; 32], ad: &[u8], sealed: &[u8], what: &'static str) -> Result<Vec<u8>> {
    if sealed.len() < NONCE_LEN + 16 {
        return Err(Error::Decrypt(what));
    }
    let c = XChaCha20Poly1305::new_from_slice(key).expect("32-byte key");
    let nonce: [u8; NONCE_LEN] = sealed[..NONCE_LEN].try_into().unwrap();
    c.decrypt(&XNonce::from(nonce), Payload { msg: &sealed[NONCE_LEN..], aad: ad }).map_err(|_| Error::Decrypt(what))
}

/// Open what [`seal_det`] made, and nothing else: the nonce must be the one
/// that follows from the key and the text. The cipher alone does not commit
/// to its key, and an owner who knows two keys could make one block that
/// shows two readers two different texts. With this check that takes a
/// collision of the nonce's hash.
pub fn open_det(key: &[u8; 32], ad: &[u8], sealed: &[u8], what: &'static str) -> Result<Vec<u8>> {
    let pt = open(key, ad, sealed, what)?;
    if !sealed.starts_with(&det_nonce(key, ad, &pt)) {
        return Err(Error::Decrypt(what));
    }
    Ok(pt)
}
