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
    let meta = Meta { title: Some("s".into()), mime: "text/plain".into(), lang: Some("rust".into()) };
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
        content: cids::raw_cid(&text),
        prev: None,
        created: f.created,
        meta: Some(Meta { title: Some("hello".into()), mime: "text/markdown".into(), lang: None }),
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
    assert_eq!(v.content.to_string(), s(&p["content_cid"]));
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
        content: cids::raw_cid(&sealed_content),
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
    let draft = |t: &'static [u8]| Draft { text: t, meta: Meta { title: None, mime: "text/plain".into(), lang: None }, private: true };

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
    let meta = Meta { title: None, mime: "text/plain".into(), lang: None };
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
    let draft = Draft { text: b"x", meta: Meta { title: None, mime: "text/plain".into(), lang: None }, private: true };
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
