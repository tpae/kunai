//! Test vectors for every encoding rule. The expected values in
//! `vectors/v1.json` come from an independent Python implementation
//! (`vectors/gen_vectors.py`: PyNaCl, hmac, cbor2), not from this crate.

use kunai_core::build::{prepare_publish, prepare_revoke, Draft};
use kunai_core::cids::{self, Cid};
use kunai_core::crypto::{ad_content, ad_meta, ad_wrap, seal_with_nonce};
use kunai_core::ipns::IpnsRecord;
use kunai_core::keys::{hkdf32, Seed};
use kunai_core::links::{self, Target};
use kunai_core::pinid::PinId;
use kunai_core::records::{Command, Enc, HeadRecord, Meta, Signed, VersionRecord, WrappedKey, to_cbor};
use kunai_core::util::{b64url, rfc3339};
use kunai_core::verify;
use kunai_core::wire::{CommandBody, PublishBody};
use serde_json::Value;

fn vectors() -> Value {
    serde_json::from_str(include_str!("../vectors/v1.json")).unwrap()
}
fn hex(s: &Value) -> Vec<u8> {
    let s = s.as_str().unwrap();
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}
fn h(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn s(v: &Value) -> &str {
    v.as_str().unwrap()
}
fn cid(v: &Value) -> Cid {
    cids::parse(s(v)).unwrap()
}

fn git_of(v: &Value) -> kunai_core::records::Git {
    kunai_core::records::Git { id: hex(v), ..Default::default() }
}

struct Fx {
    v: Value,
    seed: Seed,
    index: u64,
    created: u64,
    pk: [u8; 32],
}
fn fx() -> Fx {
    let v = vectors();
    let seed = Seed::from_slice(&hex(&v["seed"])).unwrap();
    let index = v["index"].as_u64().unwrap();
    let created = v["created"].as_u64().unwrap();
    let pk = seed.pin_key(index).public();
    Fx { v, seed, index, created, pk }
}

/// Rule: key derivation is HKDF-SHA256, no salt, the info strings as written, 32 bytes out.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_key_derivation() {
    let f = fx();
    for (info, expected) in f.v["hkdf"].as_object().unwrap() {
        assert_eq!(h(&hkdf32(f.seed.as_bytes(), info)), s(expected), "{info}");
    }
    assert_eq!(h(&f.seed.content_key(7, 1)), s(&f.v["hkdf"]["kunai/v1/enc/7/1"]));
    assert_eq!(h(&f.seed.link_key(7, 1)), s(&f.v["hkdf"]["kunai/v1/link/7/1"]));
}

/// Rule: the 32-byte HKDF output is the Ed25519 secret seed.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_signing_keys() {
    let f = fx();
    assert_eq!(h(&f.pk), s(&f.v["pin_public"]));
}

/// Rule: pin ID is CIDv1, libp2p-key, identity multihash of the protobuf key, base36.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_pin_id() {
    let f = fx();
    let id = f.seed.pin_key(f.index).pin_id();
    assert_eq!(id.to_string(), s(&f.v["pin_id"]));
    assert_eq!(id.to_string().len(), 62);
    assert_eq!(PinId::parse(s(&f.v["pin_id"])).unwrap(), id);
    assert_eq!(h(&id.routing_key()), s(&f.v["ipns"]["routing_key"]));
}

/// Rule: keys in URLs are base64url without padding (43 characters).
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_keys_in_urls() {
    let f = fx();
    let k = f.seed.link_key(f.index, 0);
    assert_eq!(b64url(&k), s(&f.v["link_key_b64url"]));
    assert_eq!(b64url(&k).len(), 43);
    let pin = f.seed.pin_key(f.index).pin_id();
    let url = links::format("https://kunai.io", &Target::Latest(pin), Some(&k), false);
    let l = links::parse(&url).unwrap();
    assert_eq!(l.key, Some(k));
    assert!(!l.key_in_fragment);
    let url = links::format("https://kunai.io", &Target::Latest(pin), Some(&k), true);
    assert!(links::parse(&url).unwrap().key_in_fragment);
    assert_eq!(url.len() - "https://kunai.io/p/".len(), 62 + 46);
}

/// Rules: associated data for content, metadata and wrapped keys.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_associated_data() {
    let f = fx();
    assert_eq!(h(&ad_content(&f.pk, 1)), s(&f.v["ad"]["content_n1"]));
    assert_eq!(h(&ad_meta(&f.pk, 1)), s(&f.v["ad"]["meta_n1"]));
    assert_eq!(h(&ad_wrap(&f.pk, 0, 0)), s(&f.v["ad"]["wrap_e0_g0"]));
    assert_eq!(h(&ad_wrap(&f.pk, 1, 1)), s(&f.v["ad"]["wrap_e1_g1"]));
}

/// Rule: encrypted values are a 24-byte nonce followed by ciphertext and tag.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_encrypted_values() {
    let f = fx();
    let p = &f.v["private"];
    let ck0 = f.seed.content_key(f.index, 0);
    let n1: [u8; 24] = hex(&p["nonce_content"]).try_into().unwrap();
    let n2: [u8; 24] = hex(&p["nonce_meta"]).try_into().unwrap();
    let sealed = seal_with_nonce(&ck0, &n1, &ad_content(&f.pk, 1), &hex(&p["text"]));
    assert_eq!(h(&sealed), s(&p["sealed_content"]));
    assert_eq!(sealed.len(), hex(&p["text"]).len() + 40);
    let meta = Meta { title: Some("s".into()), mime: "text/plain".into(), lang: Some("rust".into()), git: git_of(&p["git_commit"]) };
    assert_eq!(h(&to_cbor(&meta)), s(&p["meta_cbor"]));
    assert_eq!(h(&seal_with_nonce(&ck0, &n2, &ad_meta(&f.pk, 1), &to_cbor(&meta))), s(&p["sealed_meta"]));
    let lk0 = f.seed.link_key(f.index, 0);
    let w = seal_with_nonce(&lk0, &[0x30; 24], &ad_wrap(&f.pk, 0, 0), &ck0);
    assert_eq!(h(&w), s(&p["wrap_e0_g0"]));
    // Wrong associated data never opens.
    assert!(kunai_core::crypto::open(&ck0, &ad_meta(&f.pk, 1), &sealed, "x").is_err());
    assert_eq!(kunai_core::crypto::open(&ck0, &ad_content(&f.pk, 1), &sealed, "x").unwrap(), hex(&p["text"]));
}

fn public_version(f: &Fx) -> VersionRecord {
    let text = hex(&f.v["public"]["text"]);
    VersionRecord {
        schema: 1,
        pin: f.pk.to_vec(),
        n: 1,
        content: Some(cids::raw_cid(&text)),
        tree: None,
        origin: None,
        parents: None,
        prev: None,
        created: f.created,
        meta: Some(Meta { title: Some("hello".into()), mime: "text/markdown".into(), lang: None, git: git_of(&f.v["public"]["git_commit"]) }),
        enc: None,
        author: None,
        sig: vec![],
    }
    .sign_with(&f.seed.pin_key(f.index))
}

/// Rule: a record is signed over its deterministic DAG-CBOR encoding with
/// `sig` absent; the CID is computed over the signed record.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_signing_and_cids() {
    let f = fx();
    let p = &f.v["public"];
    let v = public_version(&f);
    assert_eq!(v.content.unwrap().to_string(), s(&p["content_cid"]));
    assert_eq!(h(&v.signing_bytes()), s(&p["version_signing_bytes"]));
    let (vcid, vbytes) = v.to_block();
    assert_eq!(h(&vbytes), s(&p["version_bytes"]));
    assert_eq!(vcid.to_string(), s(&p["version_cid"]));
    let pin = f.seed.pin_key(f.index).pin_id();
    assert_eq!(verify::verify_version(&pin, &vcid, &vbytes).unwrap(), v);

    let head = HeadRecord { schema: 1, pin: f.pk.to_vec(), seq: 1, head: vcid, generation: None, keys: None, sig: vec![] }
        .sign_with(&f.seed.pin_key(f.index));
    let (hcid, hbytes) = head.to_block();
    assert_eq!(h(&hbytes), s(&p["head_bytes"]));
    assert_eq!(hcid.to_string(), s(&p["head_cid"]));

    // Tampering with any byte breaks the CID check or the signature.
    let mut bad = vbytes.clone();
    let last = bad.len() - 1;
    bad[last] ^= 1;
    assert!(verify::verify_version(&pin, &vcid, &bad).is_err());
    assert!(verify::verify_version(&pin, &cids::cbor_cid(&bad), &bad).is_err());
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_private_records() {
    let f = fx();
    let p = &f.v["private"];
    let key = f.seed.pin_key(f.index);
    let pin = key.pin_id();
    let sealed_content = hex(&p["sealed_content"]);
    let v = VersionRecord {
        schema: 1,
        pin: f.pk.to_vec(),
        n: 1,
        content: Some(cids::raw_cid(&sealed_content)),
        tree: None,
        origin: None,
        parents: None,
        prev: None,
        created: f.created,
        meta: None,
        enc: Some(Enc { alg: "xchacha20poly1305".into(), epoch: 0, meta: hex(&p["sealed_meta"]) }),
        author: None,
        sig: vec![],
    }
    .sign_with(&key);
    let (vcid, vbytes) = v.to_block();
    assert_eq!(h(&vbytes), s(&p["version_bytes"]));
    assert_eq!(vcid.to_string(), s(&p["version_cid"]));
    let head = HeadRecord {
        schema: 1, pin: f.pk.to_vec(), seq: 1, head: vcid, generation: Some(0),
        keys: Some(vec![WrappedKey { epoch: 0, key: hex(&p["wrap_e0_g0"]) }]), sig: vec![],
    }
    .sign_with(&key);
    let (hcid, hbytes) = head.to_block();
    assert_eq!(h(&hbytes), s(&p["head_bytes"]));
    assert_eq!(hcid.to_string(), s(&p["head_cid"]));
    let revoked = HeadRecord {
        schema: 1, pin: f.pk.to_vec(), seq: 2, head: vcid, generation: Some(1),
        keys: Some(vec![
            WrappedKey { epoch: 0, key: hex(&p["wrap_e0_g1"]) },
            WrappedKey { epoch: 1, key: hex(&p["wrap_e1_g1"]) },
        ]),
        sig: vec![],
    }
    .sign_with(&key);
    let (rcid, rbytes) = revoked.to_block();
    assert_eq!(h(&rbytes), s(&p["revoked_head_bytes"]));
    assert_eq!(rcid.to_string(), s(&p["revoked_head_cid"]));
    // Decrypt through each head with its own link key; the old key fails on the new head.
    let lk0 = f.seed.link_key(f.index, 0);
    let lk1 = f.seed.link_key(f.index, 1);
    let h0 = verify::verify_head(&pin, &hcid, &hbytes).unwrap();
    let h1 = verify::verify_head(&pin, &rcid, &rbytes).unwrap();
    let o = verify::open_version(&h0, &lk0, &v, &sealed_content).unwrap();
    assert_eq!(o.text, hex(&p["text"]));
    assert_eq!(o.meta.lang.as_deref(), Some("rust"));
    assert_eq!(verify::open_version(&h1, &lk1, &v, &sealed_content).unwrap(), o);
    assert!(verify::open_version(&h1, &lk0, &v, &sealed_content).is_err());
}

/// IPNS record: V1+V2 signatures, canonical data, 100-year validity.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_ipns_record() {
    let f = fx();
    let key = f.seed.pin_key(f.index);
    let i = &f.v["ipns"];
    let eol = i["eol"].as_u64().unwrap();
    assert_eq!(rfc3339(eol), s(&i["validity"]));
    let rec = IpnsRecord::sign(&key, &cid(&f.v["public"]["head_cid"]), 1, eol, i["ttl"].as_u64().unwrap());
    assert_eq!(h(&rec.data), s(&i["data"]));
    assert_eq!(h(&rec.encode()), s(&i["record"]));
    let info = verify::verify_ipns(&key.pin_id(), &hex(&i["record"]), f.created).unwrap();
    assert_eq!(info.head, cid(&f.v["public"]["head_cid"]));
    assert_eq!(info.sequence, 1);
    assert!(verify::verify_ipns(&key.pin_id(), &hex(&i["record"]), eol + 1).is_err());
    let other = f.seed.pin_key(f.index + 1).pin_id();
    assert!(verify::verify_ipns(&other, &hex(&i["record"]), f.created).is_err());
}

/// Rule: publish and revoke bodies are one DAG-CBOR map with a byte field per part.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_bodies() {
    let f = fx();
    let body = PublishBody {
        schema: 1,
        content: Some(hex(&f.v["public"]["text"])),
        version: Some(hex(&f.v["public"]["version_bytes"])),
        head: hex(&f.v["public"]["head_bytes"]),
        ipns: hex(&f.v["ipns"]["record"]),
    };
    assert_eq!(h(&body.encode()), s(&f.v["publish_body"]));
    assert_eq!(PublishBody::decode(&hex(&f.v["publish_body"])).unwrap(), body);
    let revoke = PublishBody {
        schema: 1, content: None, version: None,
        head: hex(&f.v["private"]["revoked_head_bytes"]), ipns: hex(&f.v["ipns"]["record"]),
    };
    assert_eq!(h(&revoke.encode()), s(&f.v["revoke_body"]));

    let key = f.seed.pin_key(f.index);
    let cmd = Command { schema: 1, op: "unpin".into(), origin: "https://kunai.example".into(), pin: f.pk.to_vec(), target: Some(cid(&f.v["public"]["version_cid"])), ts: f.created, sig: vec![] }
        .sign_with(&key);
    assert_eq!(h(&cmd.encode()), s(&f.v["command_bytes"]));
    let cb = CommandBody { schema: 1, command: cmd.encode() };
    assert_eq!(h(&cb.encode()), s(&f.v["command_body"]));
    let back: Command = kunai_core::records::from_cbor_strict(&cmd.encode()).unwrap();
    assert_eq!(back.verify_sig().unwrap(), key.pin_id());
}

/// Non-canonical encodings and unknown fields are rejected.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn strict_decoding() {
    let f = fx();
    let v = public_version(&f);
    let mut val: ipld_core::ipld::Ipld = serde_ipld_dagcbor::from_slice(&v.encode()).unwrap();
    if let ipld_core::ipld::Ipld::Map(m) = &mut val {
        m.insert("extra".into(), ipld_core::ipld::Ipld::Integer(1));
    }
    let bytes = serde_ipld_dagcbor::to_vec(&val).unwrap();
    assert!(kunai_core::records::from_cbor_strict::<VersionRecord>(&bytes).is_err());
}

/// End-to-end with the builders: publish, new version, revoke, publish again.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn builder_round_trip() {
    let seed = Seed::generate();
    let idx = 3;
    let pin = seed.pin_key(idx).pin_id();
    let now = 1_800_000_000;
    let draft = |t: &'static [u8]| Draft { text: t, meta: Meta { title: None, mime: "text/plain".into(), lang: None, git: kunai_core::git::unstamped() }, private: true };

    let p1 = prepare_publish(&seed, idx, None, &draft(b"one"), now).unwrap();
    let b = &p1.body;
    let (s1, h1, v1) = verify::verify_state(&pin, &b.ipns, &b.head, b.version.as_ref().unwrap(), now).unwrap();
    assert_eq!((s1.latest_n, s1.seq, s1.generation), (1, 1, Some(0)));
    let lk0 = p1.link_key.unwrap();
    assert_eq!(verify::open_version(&h1, &lk0, &v1, b.content.as_ref().unwrap()).unwrap().text, b"one");

    let p2 = prepare_publish(&seed, idx, Some(&s1), &draft(b"two"), now + 1).unwrap();
    let b2 = &p2.body;
    let (s2, h2, v2) = verify::verify_state(&pin, &b2.ipns, &b2.head, b2.version.as_ref().unwrap(), now).unwrap();
    verify::verify_link(&v2, &p1.version_cid, &v1).unwrap();
    assert_eq!(p2.link_key, p1.link_key, "a new version keeps the share link");
    assert_eq!(verify::open_version(&h2, &lk0, &v2, b2.content.as_ref().unwrap()).unwrap().text, b"two");

    // Revoke: new link key, same version and content CIDs.
    let r = prepare_revoke(&seed, idx, &s2, now + 2).unwrap();
    assert!(r.body.version.is_none() && r.body.content.is_none());
    let rh = verify::verify_head(&pin, &r.head_cid, &r.body.head).unwrap();
    assert_eq!(rh.head, p2.version_cid);
    let lk1 = r.link_key.unwrap();
    assert_ne!(lk1, lk0);
    assert!(verify::open_version(&rh, &lk0, &v2, b2.content.as_ref().unwrap()).is_err(), "old link fails");
    assert_eq!(verify::open_version(&rh, &lk1, &v1, b.content.as_ref().unwrap()).unwrap().text, b"one");
    assert_eq!(verify::open_version(&rh, &lk1, &v2, b2.content.as_ref().unwrap()).unwrap().text, b"two");

    // A version after the revoke is unreadable with any pre-revocation key material.
    let (s3, _, _) = verify::verify_state(&pin, &r.body.ipns, &r.body.head, b2.version.as_ref().unwrap(), now).unwrap();
    let p3 = prepare_publish(&seed, idx, Some(&s3), &draft(b"three"), now + 3).unwrap();
    let b3 = &p3.body;
    let (_, h3, v3) = verify::verify_state(&pin, &b3.ipns, &b3.head, b3.version.as_ref().unwrap(), now).unwrap();
    assert_eq!(v3.enc.as_ref().unwrap().epoch, 1);
    let c3 = b3.content.as_ref().unwrap();
    assert_eq!(verify::open_version(&h3, &lk1, &v3, c3).unwrap().text, b"three");
    assert!(verify::open_version(&h3, &lk0, &v3, c3).is_err());
    assert!(verify::open_version(&h1, &lk0, &v3, c3).is_err(), "old head + old link key");
    assert!(verify::open_version(&h2, &lk0, &v3, c3).is_err());
    let ck0 = verify::unwrap_content_key(&h1, &lk0, 0).unwrap();
    assert!(verify::open_with_content_key(&v3, &ck0, c3).is_err(), "epoch 0 content key");
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn size_caps() {
    let seed = Seed::generate();
    let meta = Meta { title: None, mime: "text/plain".into(), lang: None, git: kunai_core::git::unstamped() };
    let big = vec![b'a'; kunai_core::MAX_PRIVATE_TEXT];
    let p = prepare_publish(&seed, 0, None, &Draft { text: &big, meta: meta.clone(), private: true }, 1).unwrap();
    assert_eq!(p.body.content.unwrap().len(), kunai_core::MAX_BLOCK);
    let over = vec![b'a'; kunai_core::MAX_PRIVATE_TEXT + 1];
    assert!(prepare_publish(&seed, 0, None, &Draft { text: &over, meta: meta.clone(), private: true }, 1).is_err());
    assert!(prepare_publish(&seed, 0, None, &Draft { text: &over, meta: meta.clone(), private: false }, 1).is_ok());
    assert!(prepare_publish(&seed, 0, None, &Draft { text: b"a\0b", meta, private: false }, 1).is_err());
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn link_forms() {
    let f = fx();
    let pin = f.seed.pin_key(f.index).pin_id();
    let c = cid(&f.v["public"]["version_cid"]);
    let l = links::parse(&format!("https://kunai.io/p/{pin}/v/3/raw")).unwrap();
    assert_eq!(l.target, Target::Number(pin, 3));
    assert!(l.raw);
    assert_eq!(links::parse(&format!("kunai.io/v/{c}")).unwrap().target, Target::Version(c));
    assert_eq!(links::parse(&pin.to_string()).unwrap().target, Target::Latest(pin));
    assert_eq!(links::parse("http://localhost:8080/s/abc").unwrap().base.as_deref(), Some("http://localhost:8080"));
    assert!(links::parse("https://kunai.io/x/y").is_err());
    // Paths inside a repository version.
    let l = links::parse(&format!("https://kunai.io/v/{c}/files/src/a%20b.rs")).unwrap();
    assert_eq!((l.target.clone(), l.path.as_deref(), l.raw), (Target::Version(c), Some("src/a b.rs"), false));
    let l = links::parse(&format!("https://kunai.io/p/{pin}/v/2/raw/docs/%C3%A9t%C3%A9.md?k=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA")).unwrap();
    assert_eq!((l.path.as_deref(), l.raw, l.key.is_some()), (Some("docs/été.md"), true, true));
    assert_eq!(links::parse(&format!("https://kunai.io/p/{pin}/files")).unwrap().path.as_deref(), Some(""));
    assert_eq!(links::encode_path("/a b/été/x%y"), "a%20b/%C3%A9t%C3%A9/x%25y");
    for bad in ["files/..", "files/a%2Fb", "raw/%ZZ", "tree/x"] {
        assert!(links::parse(&format!("https://kunai.io/p/{pin}/{bad}")).is_err(), "{bad}");
    }
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn secret_scan() {
    // Runs natively and under wasm32: the browser and the CLI must agree.
    let text = format!(
        "ok\nAKIAABCDEFGHIJKLMNOP\n-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA{}\nsk-ant-api03-{}\nkunai-seed-v1:{}\n",
        "A".repeat(40),
        "Z".repeat(60),
        "k".repeat(43)
    );
    let hits = kunai_core::scan::scan(&text);
    assert_eq!(
        hits.iter().map(|h| (h.kind, h.line)).collect::<Vec<_>>(),
        vec![("AWS access key ID", 2), ("Private key", 3), ("Anthropic API key", 5), ("Kunai key", 6)]
    );
    assert!(kunai_core::scan::scan("nothing to see").is_empty());
    assert!(kunai_core::scan::scan("AKIAIOSFODNN7EXAMPLE http://user:pass@example.net/ -----BEGIN PRIVATE KEY-----").is_empty());
}

/// Should fix 5: every head record of a private pin carries one wrapped key
/// per generation, so a pin can be revoked only so many times before its
/// head record would exceed the record size cap. Building such a head must
/// fail with a clear error instead of producing a record no one accepts.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn revocations_stop_at_the_record_size_cap() {
    let seed = Seed::generate();
    let idx = 4;
    let now = 1_800_000_000;
    let draft = Draft { text: b"x", meta: Meta { title: None, mime: "text/plain".into(), lang: None, git: kunai_core::git::unstamped() }, private: true };
    let p = prepare_publish(&seed, idx, None, &draft, now).unwrap();
    let b = &p.body;
    let pin = seed.pin_key(idx).pin_id();
    let (s, _, _) = verify::verify_state(&pin, &b.ipns, &b.head, b.version.as_ref().unwrap(), now).unwrap();
    let at = |g: u64| verify::PinState { generation: Some(g), ..s.clone() };

    // The last revocation that fits gives a head record under the cap.
    let max = kunai_core::build::MAX_GENERATION;
    assert!(max >= 500, "the cap allows hundreds of revocations, got {max}");
    let last = prepare_revoke(&seed, idx, &at(max - 1), now).unwrap();
    assert!(last.body.head.len() <= kunai_core::MAX_RECORD);
    verify::verify_head(&pin, &last.head_cid, &last.body.head).unwrap();
    // A new version at that generation still fits.
    let s_max = at(max);
    prepare_publish(&seed, idx, Some(&s_max), &draft, now).unwrap();

    // One more is refused, clearly.
    let e = prepare_revoke(&seed, idx, &at(max), now).unwrap_err();
    let msg = e.to_string();
    assert!(matches!(e, kunai_core::Error::TooLarge(_)), "{msg}");
    assert!(msg.contains("revoked") && msg.contains(&max.to_string()) && msg.contains("new pin"), "{msg}");
    // Far past the cap, too.
    assert!(prepare_revoke(&seed, idx, &at(2000), now).is_err());
}

/// Should fix 7: unpin commands carry the instance origin in one spelling.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn instance_origins_are_canonical() {
    use kunai_core::util::origin;
    for (url, want) in [
        ("https://kunai.example", "https://kunai.example"),
        ("HTTPS://Kunai.Example:443/p/x?k=1#k=2", "https://kunai.example"),
        ("http://127.0.0.1:8080/", "http://127.0.0.1:8080"),
        ("http://localhost:80", "http://localhost"),
        ("https://kunai.example:8443", "https://kunai.example:8443"),
        ("http://[::1]:8080/x", "http://[::1]:8080"),
    ] {
        assert_eq!(origin(url).unwrap(), want, "{url}");
    }
    for bad in ["kunai.example", "ftp://kunai.example", "https://", "https://user@kunai.example", "https://kunai.example:x", "https://kunai.example:99999", "https://a:b:c"] {
        assert!(origin(bad).is_err(), "{bad}");
    }
    let seed = Seed::generate();
    assert!(kunai_core::build::prepare_unpin(&seed, 0, "not a url", None, 0).is_err());
}

// ------------------------------------------------------------ repositories

use kunai_core::git;
use kunai_core::tree::{self, Access, Child, Sealing};
use std::collections::BTreeMap;

fn big_file() -> Vec<u8> {
    (0..kunai_core::MAX_BLOCK + 1000).map(|i| ((i * 7 + 3) % 251) as u8).collect()
}

/// The demo repository of the vectors, built with kunai-core's builders.
/// Returns the root, the named directories and every block.
fn demo_tree(seal: Option<&Sealing>) -> (Child, BTreeMap<&'static str, Child>, BTreeMap<String, Vec<u8>>) {
    let mut blocks = BTreeMap::new();
    let mut keep = |(c, bs): (Child, Vec<tree::Block>)| {
        for (cid, b) in bs {
            blocks.insert(cid.to_string(), b);
        }
        c
    };
    let modrs = keep(tree::build_file("mod.rs", b"pub mod x;\n", false, seal).unwrap());
    let lib = keep(tree::build_dir("lib", vec![modrs], seal).unwrap());
    let main = keep(tree::build_file("main.rs", b"fn main() {}\n", false, seal).unwrap());
    let src = keep(tree::build_dir("src", vec![main, lib.clone()], seal).unwrap());
    let run = keep(tree::build_file("run.sh", b"#!/bin/sh\necho hi\n", true, seal).unwrap());
    let bin = keep(tree::build_dir("bin", vec![run], seal).unwrap());
    let big = keep(tree::build_file("big.bin", &big_file(), false, seal).unwrap());
    let data = keep(tree::build_dir("data", vec![big], seal).unwrap());
    let mut top = vec![];
    for (n, t) in [("README.md", &b"# demo\n"[..]), ("B.txt", b"upper\n"), ("a.txt", b""), ("caf\u{e9}.txt", "caf\u{e9}\n".as_bytes())] {
        top.push(keep(tree::build_file(n, t, false, seal).unwrap()));
    }
    top.push(keep(tree::build_symlink("link", b"README.md", seal).unwrap()));
    top.extend([bin.clone(), src.clone(), data.clone()]);
    let root = keep(tree::build_dir("", top, seal).unwrap());
    let dirs = BTreeMap::from([("src", src), ("src/lib", lib), ("bin", bin), ("data", data)]);
    (root, dirs, blocks)
}

fn check_tree_vectors(t: &Value, seal: Option<&Sealing>) -> (Child, BTreeMap<String, Vec<u8>>) {
    let (root, dirs, blocks) = demo_tree(seal);
    assert_eq!(root.cid.to_string(), s(&t["root_cid"]));
    assert_eq!(h(&root.entry.git), s(&t["root_git"]));
    assert_eq!(root.entry.size, t["root_size"].as_u64().unwrap());
    for (k, d) in &dirs {
        assert_eq!(d.cid.to_string(), s(&t["dirs"][*k]["cid"]), "{k}");
        assert_eq!(h(&d.entry.git), s(&t["dirs"][*k]["git"]), "{k}");
    }
    let want = t["blocks"].as_object().unwrap();
    assert_eq!(blocks.len(), want.len());
    for (c, b) in &blocks {
        let w = s(&want[c]);
        match w.strip_prefix("sha256:") {
            Some(d) => assert_eq!(h(&cids::sha256(b)), d, "{c}"),
            None => assert_eq!(h(b), w, "{c}"),
        }
    }
    (root, blocks)
}

/// Read every path of the demo tree back through path verification.
fn read_back(access: &Access, root: &Child, blocks: &BTreeMap<String, Vec<u8>>) {
    let mut src = |c: &Cid| blocks.get(&c.to_string()).cloned().ok_or(kunai_core::Error::Invalid("missing".into()));
    let r = tree::resolve(access, &mut src, &root.cid, root.entry.epoch, "").unwrap();
    assert_eq!(r.root_oid, root.entry.oid());
    assert!(r.child.is_none() && r.dir.is_some());
    for (path, want) in [
        ("README.md", b"# demo\n".to_vec()),
        ("src/lib/mod.rs", b"pub mod x;\n".to_vec()),
        ("/bin/run.sh", b"#!/bin/sh\necho hi\n".to_vec()),
        ("data/big.bin", big_file()),
        ("a.txt", vec![]),
        ("link", b"README.md".to_vec()),
        ("caf\u{e9}.txt", "caf\u{e9}\n".as_bytes().to_vec()),
    ] {
        let r = tree::resolve(access, &mut src, &root.cid, root.entry.epoch, path).unwrap();
        let c = r.child.unwrap();
        assert_eq!(tree::read_file(access, &mut src, &c).unwrap(), want, "{path}");
        if path == "bin/run.sh" || path == "/bin/run.sh" {
            assert!(c.entry.exec);
        }
    }
    let big = tree::resolve(access, &mut src, &root.cid, root.entry.epoch, "data/big.bin").unwrap().child.unwrap();
    let range = tree::read_range(access, &mut src, &big, 1_048_000, 1_049_000).unwrap();
    assert_eq!(range, big_file()[1_048_000..1_049_000]);
    let dir = tree::resolve(access, &mut src, &root.cid, root.entry.epoch, "src").unwrap();
    assert_eq!(dir.dir.unwrap().children.iter().map(|c| c.entry.name.as_str()).collect::<Vec<_>>(), ["lib", "main.rs"]);
    assert!(tree::resolve(access, &mut src, &root.cid, root.entry.epoch, "src/nope").is_err());
    assert!(tree::resolve(access, &mut src, &root.cid, root.entry.epoch, "README.md/x").is_err());
    assert!(tree::resolve(access, &mut src, &root.cid, root.entry.epoch, "src/../README.md").is_err());
}

/// Rules: tree blocks, entries, entry order, chunk lists and git IDs of a
/// public repository; the version record names the root tree.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_public_tree() {
    let f = fx();
    let t = &f.v["tree_public"];
    let (root, blocks) = check_tree_vectors(t, None);
    read_back(&Access::Public, &root, &blocks);
    let p = kunai_core::build::prepare_publish_tree(&f.seed, f.index, None, &root, Some("demo".into()), false, f.created).unwrap();
    assert_eq!(h(p.body.version.as_ref().unwrap()), s(&t["version_bytes"]));
    assert_eq!(p.version_cid.to_string(), s(&t["version_cid"]));
    assert!(p.body.content.is_none());
    let pin = f.seed.pin_key(f.index).pin_id();
    let v = verify::verify_version(&pin, &p.version_cid, p.body.version.as_ref().unwrap()).unwrap();
    let meta = v.meta.clone().unwrap();
    assert_eq!(h(&meta.git.id), s(&t["commit"]));
    assert_eq!(h(&to_cbor(&meta)), s(&t["meta_cbor"]));
    verify::check_tree_git(&v, &meta, &root.entry.oid(), None).unwrap();
    assert!(verify::check_tree_git(&v, &meta, &root.entry.oid(), Some(&[1; 20])).is_err(), "wrong parent");
    assert!(verify::check_tree_git(&v, &meta, &[2; 20], None).is_err(), "wrong tree");
}

/// Rules: a private repository seals file, chunk, symlink and tree blocks
/// under the content key with deterministic nonces and the file and tree
/// associated data; links stay in the clear.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_private_tree() {
    let f = fx();
    let t = &f.v["tree_private"];
    let ck0 = f.seed.content_key(f.index, 0);
    let seal = Sealing { pin: f.pk, epoch: 0, key: ck0 };
    assert_eq!(kunai_core::build::sealing(&f.seed, f.index, 0).key, ck0);
    let (root, blocks) = check_tree_vectors(t, Some(&seal));
    let keys = |e: u64| if e == 0 { Ok(ck0) } else { Err(kunai_core::Error::Decrypt("epoch")) };
    let access = Access::Private { pin: f.pk, keys: &keys };
    read_back(&access, &root, &blocks);
    assert!(tree::resolve(&Access::Public, &mut |c: &Cid| Ok(blocks[&c.to_string()].clone()), &root.cid, None, "").is_err());

    // The version record: meta sealed as usual, with the tree's commit.
    let meta: Meta = kunai_core::records::from_cbor_strict(&hex(&t["meta_cbor"])).unwrap();
    assert_eq!(h(&meta.git.id), s(&t["commit"]));
    let nonce: [u8; 24] = hex(&t["nonce_meta"]).try_into().unwrap();
    let v = VersionRecord {
        schema: 1, pin: f.pk.to_vec(), n: 1, content: None, tree: Some(root.cid), origin: None, parents: None,
        prev: None, created: f.created, meta: None,
        enc: Some(Enc { alg: "xchacha20poly1305".into(), epoch: 0, meta: seal_with_nonce(&ck0, &nonce, &ad_meta(&f.pk, 1), &to_cbor(&meta)) }),
        author: None, sig: vec![],
    }
    .sign_with(&f.seed.pin_key(f.index));
    let (vcid, vbytes) = v.to_block();
    assert_eq!(h(&vbytes), s(&t["version_bytes"]));
    assert_eq!(vcid.to_string(), s(&t["version_cid"]));
    assert_eq!(verify::open_meta(&v, &ck0).unwrap(), meta);
    verify::check_tree_git(&v, &meta, &root.entry.oid(), None).unwrap();
    // No name or git ID appears in the clear in any block.
    for b in blocks.values() {
        for needle in [&b"README"[..], b"main.rs", &root.entry.git] {
            assert!(!b.windows(needle.len()).any(|w| w == needle), "plaintext leaked");
        }
    }
}

/// Rule: associated data of file and tree blocks, and the deterministic nonce.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_tree_sealing() {
    use kunai_core::crypto::{ad_file, ad_tree, det_nonce};
    let f = fx();
    assert_eq!(h(&ad_file(&f.pk, 0)), s(&f.v["ad"]["file_e0"]));
    assert_eq!(h(&ad_tree(&f.pk, 1)), s(&f.v["ad"]["tree_e1"]));
    let ck0 = f.seed.content_key(f.index, 0);
    assert_eq!(h(&det_nonce(&ck0, &ad_file(&f.pk, 0), b"hello")), s(&f.v["det_nonce"]));
    // After a revocation: an unchanged file keeps its epoch-0 block, a new
    // one is sealed under epoch 1, and each entry records its epoch.
    let e = &f.v["tree_epochs"];
    let s0 = Sealing { pin: f.pk, epoch: 0, key: ck0 };
    let s1 = Sealing { pin: f.pk, epoch: 1, key: f.seed.content_key(f.index, 1) };
    let (x0, _) = tree::build_file("x.txt", b"same bytes\n", false, Some(&s0)).unwrap();
    let (x1, _) = tree::build_file("x.txt", b"same bytes\n", false, Some(&s1)).unwrap();
    assert_eq!(x0.cid.to_string(), s(&e["x_e0"]));
    assert_eq!(x1.cid.to_string(), s(&e["x_e1"]));
    let (y, _) = tree::build_file("y.txt", b"new\n", false, Some(&s1)).unwrap();
    let (root, _) = tree::build_dir("", vec![x0.clone(), y], Some(&s1)).unwrap();
    assert_eq!(root.cid.to_string(), s(&e["root_e1"]));
    assert_eq!(tree::build_file("x.txt", b"same bytes\n", false, Some(&s0)).unwrap().0, x0, "deterministic");
}

/// Rule: the shape of chunk lists, checked with a small chunk and fanout.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_chunk_lists() {
    let f = fx();
    let c = &f.v["chunk_shape"];
    let (chunk, fanout, len) = (c["chunk"].as_u64().unwrap() as usize, c["fanout"].as_u64().unwrap() as usize, c["data_len"].as_u64().unwrap() as usize);
    let data: Vec<u8> = (0..len as u8).collect();
    let (ch, blocks) = tree::build_file_with("s", &data, false, None, chunk, fanout);
    assert_eq!(ch.entry.kind.as_str(), s(&c["kind"]));
    assert_eq!(ch.cid.to_string(), s(&c["top"]));
    assert_eq!(blocks.iter().filter(|b| b.0.codec() == cids::DAG_CBOR).count() as u64, c["lists"].as_u64().unwrap());
    let map: BTreeMap<String, Vec<u8>> = blocks.into_iter().map(|(c, b)| (c.to_string(), b)).collect();
    let mut src = |c: &Cid| Ok(map[&c.to_string()].clone());
    let mut out = vec![];
    tree::read_file_param(&Access::Public, &mut src, &ch, chunk, fanout, &mut |b| {
        out.extend_from_slice(b);
        Ok(())
    })
    .unwrap();
    assert_eq!(out, data);
    let leaves = tree::chunk_leaves(&mut src, &ch.cid, len.div_ceil(chunk), 5, 9, fanout).unwrap();
    assert_eq!(leaves, (5..9).map(|i| cids::raw_cid(&data[i * chunk..(i + 1) * chunk])).collect::<Vec<_>>());
    assert_eq!(tree::chunk_span(3, 3), None);
    assert_eq!(tree::chunk_span(4, 3), Some(3));
    assert_eq!(tree::chunk_span(10, 3), Some(9));
}

/// Rule (builder convention): a directory too large for one block is split
/// into parts at content-defined boundaries, under an index block.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_large_directory() {
    let f = fx();
    let l = &f.v["large_dir"];
    let (empty, eb) = tree::build_file("x", b"", false, None).unwrap();
    let n = l["entries"].as_u64().unwrap() as usize;
    let suffix = "x".repeat(l["name_suffix"].as_u64().unwrap() as usize);
    let kids: Vec<Child> = (0..n)
        .map(|i| {
            let mut c = empty.clone();
            c.entry.name = format!("{i:05}-{suffix}");
            c
        })
        .collect();
    let (dir, blocks) = tree::build_dir("", kids, None).unwrap();
    assert_eq!(dir.cid.to_string(), s(&l["root"]));
    assert_eq!(h(&dir.entry.git), s(&l["git"]));
    let mut map: BTreeMap<String, Vec<u8>> = blocks.into_iter().map(|(c, b)| (c.to_string(), b)).collect();
    map.extend(eb.into_iter().map(|(c, b)| (c.to_string(), b)));
    let mut fetched = 0;
    let mut src = |c: &Cid| {
        fetched += 1;
        Ok(map[&c.to_string()].clone())
    };
    let root = tree::load_node(&Access::Public, &mut src, &dir.cid, None).unwrap();
    assert!(root.is_index());
    assert_eq!(root.children.len() as u64, l["parts"].as_u64().unwrap());
    let name = format!("04321-{suffix}");
    let hit = tree::lookup(&Access::Public, &mut src, &root, &name).unwrap().unwrap();
    assert_eq!(hit.entry.name, name);
    assert!(tree::lookup(&Access::Public, &mut src, &root, "zzz").unwrap().is_none());
    let all = tree::list_dir(&Access::Public, &mut src, &root).unwrap();
    assert_eq!(all.len(), n);
    assert_eq!(tree::node_summary(&Access::Public, &mut src, &root).unwrap().0, dir.entry.oid());
}

/// Rules: git object IDs (blob, tree, commit), the synthesized commit
/// fields, and the single-file mapping to `pin.<ext>`.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_git_ids() {
    let f = fx();
    let g = &f.v["git"];
    assert_eq!(h(&git::blob_id(b"hello\n")), s(&g["blob_hello"]));
    assert_eq!(h(&git::tree_id(&[])), s(&g["empty_tree"]));
    let pin = f.seed.pin_key(f.index).pin_id().to_string();
    let syn = git::synthesize(&pin, f.created, None);
    let t: [u8; 20] = std::array::from_fn(|i| i as u8);
    assert_eq!(h(&git::commit_id(&t, &[[9; 20]], &syn.author, &syn.committer, &syn.headers, &syn.message)), s(&g["commit_parent"]));
    assert_eq!(
        h(&git::commit_id(&t, &[], b"A U Thor <a@example.com> 1700000000 +0100", b"C O Mitter <c@example.com> 1700000001 -0500", b"encoding ISO-8859-1\n", b"subject\n\nbody\n")),
        s(&g["commit_given"])
    );
    // Single-file pins: the public vector is a commit of pin.md.
    let p = &f.v["public"];
    let v = public_version(&f);
    let meta = v.meta.clone().unwrap();
    assert_eq!(git::single_file_name(&meta), s(&p["git_file"]));
    assert_eq!(h(&git::single_file_tree(&meta, &hex(&p["text"]))), s(&p["git_tree"]));
    verify::check_single_file_git(&v, &meta, &hex(&p["text"]), None).unwrap();
    assert!(verify::check_single_file_git(&v, &meta, b"other", None).is_err());
    // The builder stamps the same commit, so it reproduces the record.
    let mut m = meta.clone();
    m.git = git::unstamped();
    let prep = prepare_publish(&f.seed, f.index, None, &Draft { text: &hex(&p["text"]), meta: m, private: false }, f.created).unwrap();
    assert_eq!(h(prep.body.version.as_ref().unwrap()), s(&p["version_bytes"]));
    // Frozen extension table.
    for (lang, ext) in [("rust", "rs"), ("python", "py"), ("text", "txt"), ("ruby", "rb"), ("nonesuch", "txt")] {
        let m = kunai_core::lang::meta_for(lang, None);
        assert_eq!(git::single_file_name(&m), format!("pin.{ext}"), "{lang}");
    }
}

/// Rule: names are one NFC path segment of at most 255 bytes, not `.`,
/// `..` or `.git`.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_names() {
    let f = fx();
    for (name, ok) in f.v["names"].as_object().unwrap() {
        assert_eq!(tree::check_name(name).is_ok(), ok.as_bool().unwrap(), "{name:?}");
    }
    // Unique ignoring case, ordered by bytes.
    let (a, _) = tree::build_file("Read.me", b"", false, None).unwrap();
    let mut b = a.clone();
    b.entry.name = "read.ME".into();
    assert!(tree::build_dir("", vec![a.clone(), b], None).is_err());
    assert!(tree::build_dir("", vec![a.clone(), a], None).is_err());
}

/// Rules: staging and `have` requests sign the dag-cbor CID of their CID
/// list; claims carry both the pin's and the account's signatures; usage
/// questions are commands signed by the pin or account key.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_staging_and_claims() {
    use kunai_core::build::{prepare_claim, prepare_have, prepare_stage, prepare_usage};
    use kunai_core::records::Claim;
    use kunai_core::wire::{ClaimBody, HaveBody, StageBody, batch_target};
    let f = fx();
    let st = &f.v["staging"];
    let origin = s(&st["origin"]);
    let text = hex(&f.v["public"]["text"]);
    let vbytes = hex(&f.v["public"]["version_bytes"]);
    let blocks = vec![(cids::raw_cid(&text), text.clone()), (cids::cbor_cid(&vbytes), vbytes.clone())];
    let cids: Vec<Cid> = blocks.iter().map(|b| b.0).collect();
    assert_eq!(batch_target(&cids).to_string(), s(&st["batch_target"]));
    let body = prepare_stage(&f.seed, f.index, origin, &blocks, f.created).unwrap();
    assert_eq!(h(&body.command), s(&st["stage_command"]));
    assert_eq!(h(&body.encode()), s(&st["stage_body"]));
    assert_eq!(StageBody::decode(&body.encode()).unwrap(), body);
    let have = prepare_have(&f.seed, f.index, origin, &cids, f.created).unwrap();
    assert_eq!(h(&have.encode()), s(&st["have_body"]));
    assert_eq!(HaveBody::decode(&have.encode()).unwrap(), have);
    let claim = prepare_claim(&f.seed, f.index, origin, "claim", f.created).unwrap();
    assert_eq!(h(&claim.encode()), s(&st["claim_body"]));
    let c: Claim = kunai_core::records::from_cbor_strict(&ClaimBody::decode(&claim.encode()).unwrap().claim).unwrap();
    assert_eq!(h(&c.signing_bytes()), s(&st["claim_signing_bytes"]));
    let (pin, account) = c.verify().unwrap();
    assert_eq!(pin, f.seed.pin_key(f.index).pin_id());
    assert_eq!(account.to_string(), s(&st["account_id"]));
    // Either signature alone is not enough.
    let mut forged = c.clone();
    forged.account_sig = forged.sig.clone();
    assert!(forged.verify().is_err());
    let u = prepare_usage(&f.seed.profile_key(), origin, f.created).unwrap();
    assert_eq!(h(&u.encode()), s(&st["usage_body"]));
}
