//! Test vectors for every encoding rule. The expected values in
//! `vectors/v2.json` come from an independent Python implementation
//! (`vectors/gen_vectors.py`: PyNaCl, hmac, cbor2), not from this crate.
//!
//! Longer than 1,000 lines on purpose: each file of tests is a program of its own
//! to link and has its helpers here, and the gates name tests by their file.

use kunai_core::Error;
use kunai_core::access::Access;
use kunai_core::build::{Draft, findings, prepare_publish, prepare_publish_tree};
use kunai_core::cids::{self, Cid};
use kunai_core::crypto::{ad_file, ad_meta, ad_own, ad_symlink, ad_tree, det_nonce, pad, seal_with_nonce};
use kunai_core::git;
use kunai_core::grant::{Grant, Terms, Token, prepare_grant};
use kunai_core::ipns::IpnsRecord;
use kunai_core::keys::{NodeKey, Seed, hkdf32};
use kunai_core::links::{self, Target};
use kunai_core::pinid::PinId;
use kunai_core::records::{Command, Enc, HeadRecord, Meta, Note, Signed, VersionRecord, from_cbor_strict, to_cbor};
use kunai_core::tree::{self, Child};
use kunai_core::util::rfc3339;
use kunai_core::verify;
use kunai_core::wire::{CommandBody, PublishBody};
use serde_json::Value;
use std::collections::BTreeMap;

fn vectors() -> Value {
    serde_json::from_str(include_str!("../vectors/v2.json")).unwrap()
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
    root: NodeKey,
}
fn fx() -> Fx {
    let v = vectors();
    let seed = Seed::from_slice(&hex(&v["seed"])).unwrap();
    let index = v["index"].as_u64().unwrap();
    let created = v["created"].as_u64().unwrap();
    let pk = seed.pin_key(index).public();
    let root = seed.root_key(index, 0);
    Fx { v, seed, index, created, pk, root }
}

fn meta(title: Option<&str>, mime: &str, lang: Option<&str>) -> Meta {
    Meta { title: title.map(Into::into), mime: mime.into(), lang: lang.map(Into::into), git: git::unstamped(), ..Meta::default() }
}
fn plain(text: &[u8]) -> Draft<'_> {
    Draft { text, meta: meta(None, "text/plain", None), findings: vec![] }
}

/// Rule: key derivation is HKDF-SHA256, no salt, the info strings as written, 32 bytes out.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_key_derivation() {
    let f = fx();
    for (info, expected) in f.v["hkdf"].as_object().unwrap() {
        assert_eq!(h(&hkdf32(f.seed.as_bytes(), info)), s(expected), "{info}");
    }
    assert_eq!(h(f.seed.root_key(7, 1).secret()), s(&f.v["hkdf"]["kunai/v2/enc/7/1"]));
    assert_eq!(h(&f.seed.owner_key(7)), s(&f.v["hkdf"]["kunai/v2/own/7"]));
}

/// Rule: a child's key comes from its directory's key, its epoch and its
/// name; sealing key, tag and metadata key come from a node's key.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_node_keys() {
    let f = fx();
    let n = &f.v["nodes"];
    let src = f.root.child("src", 0);
    assert_eq!(h(src.secret()), s(&n["src"]));
    assert_eq!(h(src.child("main.rs", 0).secret()), s(&n["src/main.rs"]));
    assert_eq!(tree::path_key(&f.root, "src/main.rs").unwrap(), src.child("main.rs", 0));
    assert_eq!(h(f.root.child("src", 3).secret()), s(&n["src_epoch3"]));
    assert_eq!(h(f.root.child("caf\u{e9}", 0).secret()), s(&n["caf\u{e9}"]));
    assert_eq!(h(&f.root.seal_key()), s(&n["root_seal"]));
    assert_eq!(h(&f.root.meta_key()), s(&n["root_meta"]));
    assert_eq!(h(&src.tag()), s(&n["src_tag"]));
    assert_eq!(format!("{src:?}"), "NodeKey(..)", "a key is not printed");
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

/// Rule: associated data, the deterministic nonce, and padding.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_sealing() {
    let f = fx();
    let ad = &f.v["ad"];
    assert_eq!(h(&ad_meta(&f.pk, 1)), s(&ad["meta_n1"]));
    assert_eq!(h(&ad_own(&f.pk, 1)), s(&ad["own_n1"]));
    assert_eq!(h(&ad_file(&f.pk)), s(&ad["file"]));
    assert_eq!(h(&ad_symlink(&f.pk)), s(&ad["symlink"]));
    assert_eq!(h(&ad_tree(&f.pk)), s(&ad["tree"]));
    assert_eq!(h(&det_nonce(&f.root.seal_key(), &ad_file(&f.pk), b"hello")), s(&f.v["det_nonce"]));
    let p = &f.v["pad"];
    assert_eq!(h(&pad(&hex(&p["in"]))), s(&p["out"]));
    assert_eq!(pad(&[0; 508]).len() as u64, p["len_508"].as_u64().unwrap());
    assert_eq!(pad(&[0; 509]).len() as u64, p["len_509"].as_u64().unwrap());
}

/// The version record of the single-file vector.
fn single_version(f: &Fx) -> VersionRecord {
    let p = &f.v["single"];
    let nonce = |v: &Value| -> [u8; 24] { hex(v).try_into().unwrap() };
    let mut m = meta(Some("s"), "text/plain", Some("rust"));
    m.git.id = hex(&p["git_commit"]);
    assert_eq!(h(&to_cbor(&m)), s(&p["meta_cbor"]));
    let note: Note = from_cbor_strict(&hex(&p["note_cbor"])).unwrap();
    assert_eq!((note.findings[0].line, note.findings[0].kind.as_str()), (3, "AWS access key ID"));
    let (content, block) = tree::seal_text(&f.root, &hex(&p["text"]));
    assert_eq!(h(&block), s(&p["sealed_content"]));
    assert_eq!(block.len(), hex(&p["text"]).len() + 40, "a nonce, the ciphertext and a tag");
    let sealed_meta = seal_with_nonce(&f.root.meta_key(), &nonce(&p["nonce_meta"]), &ad_meta(&f.pk, 1), &to_cbor(&m));
    let own = seal_with_nonce(&f.seed.owner_key(f.index), &nonce(&p["nonce_own"]), &ad_own(&f.pk, 1), &pad(&to_cbor(&note)));
    VersionRecord {
        schema: 2,
        pin: f.pk.to_vec(),
        n: 1,
        content: Some(content),
        tree: None,
        origin: None,
        parents: None,
        prev: None,
        created: f.created,
        enc: Enc { alg: "xchacha20poly1305".into(), epoch: 0, meta: sealed_meta, own },
        author: None,
        after: None,
        ext: None,
        crit: None,
        sig: vec![],
        sigs: vec![],
    }
    .sign_with(&f.seed.pin_key(f.index))
}

/// Rule: schema 3. A merge, a head with names, handles, a submodule's block.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_graph() {
    use kunai_core::names::{Names, handle};
    let f = fx();
    let g = &f.v["graph"];
    let pin = f.seed.pin_key(f.index).pin_id();
    let m = verify::verify_version(&pin, &cid(&g["merge_cid"]), &hex(&g["merge"])).unwrap();
    assert_eq!((m.schema, m.n, m.all_parents().count()), (3, 9, 4));
    assert_eq!(m.parents.as_ref().unwrap()[0], m.parents.as_ref().unwrap()[2], "a parent may repeat");
    let head = verify::verify_head(&pin, &cid(&g["head_cid"]), &hex(&g["head"])).unwrap();
    for (name, h16) in g["handles"].as_object().unwrap() {
        assert_eq!(h(&handle(&f.root, name)), s(h16));
        assert_eq!(head.names.as_ref().unwrap().at(&handle(&f.root, name)), Some(cid(&g["versions"][name])));
    }
    let state = verify::PinState {
        pin,
        seq: 4,
        head_record: cid(&g["head_cid"]),
        version: head.head,
        latest_n: 1,
        record: VersionRecord { n: 1, prev: None, parents: None, ..m },
        schema: head.schema,
        names: head.names.clone(),
    };
    let n = Names::of_owner(&f.seed, f.index, &state).unwrap();
    assert_eq!((n.default.as_deref(), n.last, n.kept.len(), n.refs.len()), (Some("refs/heads/main"), 9, 1, 3));
    assert_eq!((n.rekeyed[0].path.as_str(), n.rekeyed[0].epoch), ("src", 2));
    assert_eq!(h(&n.refs["refs/tags/v1"].id), s(&g["tag_id"]));
    assert_eq!(n.refs["refs/tags/v1"].peeled().unwrap(), [0x22; 20]);
    // Built again, as schema 4 now, it is the same but for the random nonces.
    let again = n.head_record(&f.seed, f.index, 4, head.names.as_ref().unwrap().replaces, head.head).unwrap();
    let blank = |r: &HeadRecord| {
        let mut r = r.clone();
        (r.sig, r.sigs) = (vec![], vec![]);
        let more = if r.schema == 4 { kunai_core::crypto::COMMIT_LEN } else { 0 };
        r.schema = 4;
        let n = r.names.as_mut().unwrap();
        let sizes = (n.sealed.len() - more, n.own.len() - more);
        (n.sealed, n.own) = (vec![], vec![]);
        (r, sizes)
    };
    assert_eq!(blank(&again), blank(&head));
    let commit: [u8; 20] = hex(&g["gitlink_commit"]).try_into().unwrap();
    let (_, b) = tree::build_gitlink("dep", commit, &f.root.child("dep", 0)).unwrap();
    assert_eq!(h(&b[0].1), s(&g["gitlink"]));
    let meta: Meta = from_cbor_strict(&hex(&g["meta_after_rekey"])).unwrap();
    assert_eq!(meta.git.parent_ids().unwrap().unwrap(), [[0x44; 20], [0x55; 20]]);
    assert_eq!(h(&to_cbor(&meta)), s(&g["meta_after_rekey"]));
}

/// Rule: a record is signed over its deterministic DAG-CBOR encoding with
/// `sig` absent; the CID is computed over the signed record. A single file
/// is sealed under the root key, its metadata under the metadata key.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_records() {
    let f = fx();
    let p = &f.v["single"];
    let key = f.seed.pin_key(f.index);
    let pin = key.pin_id();
    let v = single_version(&f);
    assert_eq!(v.content.unwrap().to_string(), s(&p["content_cid"]));
    assert_eq!(h(&v.signing_bytes()), s(&p["version_signing_bytes"]));
    let (vcid, vbytes) = v.to_block();
    assert_eq!(h(&vbytes), s(&p["version_bytes"]));
    assert_eq!(vcid.to_string(), s(&p["version_cid"]));
    assert_eq!(verify::verify_version(&pin, &vcid, &vbytes).unwrap(), v);

    let head = HeadRecord { schema: 2, pin: f.pk.to_vec(), seq: 1, head: vcid, names: None, ext: None, crit: None, sig: vec![], sigs: vec![] }.sign_with(&key);
    let (hcid, hbytes) = head.to_block();
    assert_eq!(h(&hbytes), s(&p["head_bytes"]));
    assert_eq!(hcid.to_string(), s(&p["head_cid"]));

    let sealed = hex(&p["sealed_content"]);
    let o = verify::open_version(&v, &f.root, &sealed).unwrap();
    assert_eq!(o.text, hex(&p["text"]));
    assert_eq!(o.meta.lang.as_deref(), Some("rust"));
    assert_eq!(git::single_file_name(&o.meta), s(&p["git_file"]));
    assert_eq!(h(&git::single_file_tree(&o.meta, &o.text)), s(&p["git_tree"]));
    verify::check_single_file_git(&v, &o.meta, &o.text, &[]).unwrap();
    assert!(verify::check_single_file_git(&v, &o.meta, b"other", &[]).is_err());
    assert_eq!(verify::open_note(&v, &f.seed.owner_key(f.index)).unwrap().findings.len(), 1);
    // No other key opens anything.
    for k in [f.seed.root_key(f.index, 1), f.seed.root_key(f.index + 1, 0), f.root.child("pin.rs", 0)] {
        assert!(verify::open_version(&v, &k, &sealed).is_err());
        assert!(verify::open_meta(&v, &k).is_err());
    }
    assert!(verify::open_note(&v, f.root.secret()).is_err(), "the owner's note is the owner's");

    // Tampering with any byte breaks the CID check or the signature.
    let mut bad = vbytes.clone();
    let last = bad.len() - 1;
    bad[last] ^= 1;
    assert!(verify::verify_version(&pin, &vcid, &bad).is_err());
    assert!(verify::verify_version(&pin, &cids::cbor_cid(&bad), &bad).is_err());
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
    let rec = IpnsRecord::sign(&key, &cid(&f.v["single"]["head_cid"]), 1, eol, i["ttl"].as_u64().unwrap());
    assert_eq!(h(&rec.data), s(&i["data"]));
    assert_eq!(h(&rec.encode()), s(&i["record"]));
    let info = verify::verify_ipns(&key.pin_id(), &hex(&i["record"]), f.created).unwrap();
    assert_eq!(info.head, cid(&f.v["single"]["head_cid"]));
    assert_eq!(info.sequence, 1);
    assert!(verify::verify_ipns(&key.pin_id(), &hex(&i["record"]), eol + 1).is_err());
    let other = f.seed.pin_key(f.index + 1).pin_id();
    assert!(verify::verify_ipns(&other, &hex(&i["record"]), f.created).is_err());
}

/// Rule: request bodies are one DAG-CBOR map with a byte field per part.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_bodies() {
    let f = fx();
    let p = &f.v["single"];
    let body = PublishBody {
        schema: 2,
        content: Some(hex(&p["sealed_content"])),
        version: hex(&p["version_bytes"]),
        head: hex(&p["head_bytes"]),
        ipns: hex(&f.v["ipns"]["record"]),
    };
    assert_eq!(h(&body.encode()), s(&f.v["publish_body"]));
    assert_eq!(PublishBody::decode(&hex(&f.v["publish_body"])).unwrap(), body);
    let key = f.seed.pin_key(f.index);
    let target = Some(cid(&p["version_cid"]));
    let cmd = Command { schema: 2, op: "unpin".into(), origin: "https://kunai.example".into(), pin: f.pk.to_vec(), target, ts: f.created, sig: vec![] }
        .sign_with(&key);
    assert_eq!(h(&cmd.encode()), s(&f.v["command_bytes"]));
    let cb = CommandBody { schema: 2, command: cmd.encode() };
    assert_eq!(h(&cb.encode()), s(&f.v["command_body"]));
    let back: Command = from_cbor_strict(&cmd.encode()).unwrap();
    assert_eq!(back.verify_sig().unwrap(), key.pin_id());
}

/// Records and bodies of protocol 1 are refused by name, never misread.
/// These are what the first protocol wrote: a public version record, a head
/// record with wrapped keys, and a publish body.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn protocol_1_is_refused_with_a_clear_message() {
    use ipld_core::ipld;
    let c = cids::raw_cid(b"x");
    let old_version = ipld!({"schema": 1, "pin": (vec![1u8; 32]), "n": 1, "content": c, "tree": null, "origin": null, "parents": null,
        "prev": null, "created": 1, "enc": null, "author": null, "sig": (vec![0u8; 64]),
        "meta": {"title": null, "mime": "text/plain", "lang": null}});
    let old_head = ipld!({"schema": 1, "pin": (vec![1u8; 32]), "seq": 1, "head": c, "generation": 0, "keys": [], "sig": (vec![0u8; 64])});
    let old_command = ipld!({"schema": 1, "op": "unpin", "origin": "https://a", "pin": (vec![1u8; 32]), "target": null, "ts": 1, "sig": (vec![0u8; 64])});
    let bytes = |i| serde_ipld_dagcbor::to_vec(&i).unwrap();
    let pin = PinId::from_public([1; 32]);
    let (v, h1, c1) = (bytes(old_version), bytes(old_head), bytes(old_command));
    let errors = [
        verify::verify_version(&pin, &cids::cbor_cid(&v), &v).unwrap_err(),
        verify::verify_head(&pin, &cids::cbor_cid(&h1), &h1).unwrap_err(),
        Command::decode_verified(&cids::cbor_cid(&c1), &c1).unwrap_err(),
        PublishBody::decode(&bytes(ipld!({"schema": 1, "content": null, "version": null, "head": null, "ipns": null}))).unwrap_err(),
    ];
    for e in errors {
        let m = e.to_string();
        assert!(m.contains("unsupported schema 1") && m.contains("made by an older kunai"), "{m}");
    }
}

/// Non-canonical encodings and unknown fields are rejected.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn strict_decoding() {
    let f = fx();
    let v = single_version(&f);
    let mut val: ipld_core::ipld::Ipld = serde_ipld_dagcbor::from_slice(&v.encode()).unwrap();
    if let ipld_core::ipld::Ipld::Map(m) = &mut val {
        m.insert("extra".into(), ipld_core::ipld::Ipld::Integer(1));
    }
    let bytes = serde_ipld_dagcbor::to_vec(&val).unwrap();
    assert!(from_cbor_strict::<VersionRecord>(&bytes).is_err());
}

/// End-to-end with the builders: publish, then a new version.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn builder_round_trip() {
    let seed = Seed::generate();
    let idx = 3;
    let pin = seed.pin_key(idx).pin_id();
    let now = 1_800_000_000;
    let secret = "key = AKIAABCDEFGHIJKLMNOP\n";
    let mut d = plain(secret.as_bytes());
    d.findings = findings("", &kunai_core::scan::scan(secret));
    let p1 = prepare_publish(&seed, idx, None, &d, now).unwrap();
    let b = &p1.body;
    let (s1, _, v1) = verify::verify_state(&pin, &b.ipns, &b.head, &b.version, now).unwrap();
    assert_eq!((s1.latest_n, s1.seq), (1, 1));
    let root = seed.root_key(idx, 0);
    assert_eq!(verify::open_version(&v1, &root, b.content.as_ref().unwrap()).unwrap().text, secret.as_bytes());

    let p2 = prepare_publish(&seed, idx, Some(&s1), &plain(b"two"), now + 1).unwrap();
    let b2 = &p2.body;
    let (s2, _, v2) = verify::verify_state(&pin, &b2.ipns, &b2.head, &b2.version, now).unwrap();
    verify::verify_link(&v2, &p1.version_cid, &v1).unwrap();
    assert_eq!(verify::open_version(&v2, &root, b2.content.as_ref().unwrap()).unwrap().text, b"two");
    // The scan's findings stay with later versions: a link reaches version 1.
    let note = verify::open_note(&v2, &seed.owner_key(idx)).unwrap();
    assert_eq!(note.findings.iter().map(|f| (f.n, f.line, f.kind.as_str())).collect::<Vec<_>>(), [(1, 1, "AWS access key ID")]);
    // A note with and without findings has the same size.
    let clean = prepare_publish(&seed, idx + 1, None, &plain(b"x"), now).unwrap();
    let clean = verify::verify_version(&clean.pin, &clean.version_cid, &clean.body.version).unwrap();
    assert_eq!(clean.enc.own.len(), v2.enc.own.len());

    // The same text again is the same block: nothing new to store.
    let p3 = prepare_publish(&seed, idx, Some(&s2), &plain(b"two"), now + 2).unwrap();
    assert_eq!(p3.content_cid, p2.content_cid);
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn size_caps() {
    let seed = Seed::generate();
    let big = vec![b'a'; kunai_core::MAX_TEXT];
    let p = prepare_publish(&seed, 0, None, &plain(&big), 1).unwrap();
    // The largest text fits its block when nothing of it is saved.
    assert!(p.body.content.unwrap().len() < 1000);
    assert_eq!(tree::seal_text(&seed.root_key(0, 0), &big).1.len(), kunai_core::MAX_BLOCK);
    let over = vec![b'a'; kunai_core::MAX_TEXT + 1];
    assert!(prepare_publish(&seed, 0, None, &plain(&over), 1).is_err());
    assert!(prepare_publish(&seed, 0, None, &plain(b"a\0b"), 1).is_err());
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn link_forms() {
    let f = fx();
    let pin = f.seed.pin_key(f.index).pin_id();
    let c = cid(&f.v["single"]["version_cid"]);
    let l = links::parse(&format!("https://kunai.io/p/{pin}/v/3/raw")).unwrap();
    assert_eq!(l.target, Target::Number(pin, 3));
    assert!(l.raw);
    assert_eq!(links::parse(&format!("kunai.io/v/{c}")).unwrap().target, Target::Version(c));
    assert_eq!(links::parse(&pin.to_string()).unwrap().target, Target::Latest(pin));
    // Share links.
    let t = Token::parse(s(&f.v["grant"]["token"])).unwrap();
    let url = links::format("https://kunai.io", &Target::Share(t.clone(), None));
    assert_eq!(url.len(), "https://kunai.io/s/".len() + 43);
    assert_eq!(links::parse(&url).unwrap().target, Target::Share(t.clone(), None));
    let l = links::parse(&format!("{url}/v/2/raw/docs/%C3%A9t%C3%A9.md")).unwrap();
    assert_eq!((l.target, l.path.as_deref(), l.raw), (Target::Share(t.clone(), Some(2)), Some("docs/\u{e9}t\u{e9}.md"), true));
    let l = links::parse("http://localhost:8080/s/ZGVmZ2hpamtsbW5vcHFyc3R1dnd4eXp7fH1-f4CBgoM/files").unwrap();
    assert_eq!((l.base.as_deref(), l.path.as_deref()), (Some("http://localhost:8080"), Some("")));
    // Paths inside a version of one's own pin, also behind the #.
    // What `kunai new` prints and git has for a remote.
    for (git, base) in
        [("kunai://kunai.io", "https://kunai.io"), ("kunai://127.0.0.1:8080", "http://127.0.0.1:8080"), ("kunai::http://10.0.0.7:80", "http://10.0.0.7:80")]
    {
        let l = links::parse(&format!("{git}/{pin}")).unwrap();
        assert_eq!((l.target, l.base.as_deref()), (Target::Latest(pin), Some(base)));
    }
    let l = links::parse(&format!("kunai://kunai.io/s/{}", t.text())).unwrap();
    assert_eq!((l.target, l.base.as_deref()), (Target::Share(t.clone(), None), Some("https://kunai.io")));
    for bad in ["kunai://", "kunai://kunai.io", "kunai:://x/y", "kunai::ftp://kunai.io/kx"] {
        assert!(links::parse(bad).is_err(), "{bad}");
    }
    let l = links::parse(&format!("https://kunai.io/v/{c}/files/src/a%20b.rs")).unwrap();
    assert_eq!((l.target.clone(), l.path.as_deref(), l.raw), (Target::Version(c), Some("src/a b.rs"), false));
    assert_eq!(links::parse(&format!("https://kunai.io/p/{pin}#/src/a%20b.rs")).unwrap().path.as_deref(), Some("src/a b.rs"));
    assert_eq!(links::encode_path("/a b/\u{e9}t\u{e9}/x%y"), "a%20b/%C3%A9t%C3%A9/x%25y");
    for bad in ["files/..", "files/a%2Fb", "raw/%ZZ", "tree/x"] {
        assert!(links::parse(&format!("https://kunai.io/p/{pin}/{bad}")).is_err(), "{bad}");
    }
    // Errors about a link never repeat it, since it may hold a token.
    let token = t.text();
    for bad in [
        format!("https://kunai.io/s/{token}x"),
        format!("https://kunai.io/s/{}", &token[..42]),
        format!("https://kunai.io/z/{token}"),
        format!("https://kunai.io/s/{token}/v/x"),
        format!("https://kunai.io/s/{token}/files/%zz"),
        format!("ftp:{token}"),
    ] {
        let e = links::parse(&bad).unwrap_err().to_string();
        assert!(!e.contains(&token[..20]), "{e}");
    }
    // The old key forms say what happened to them.
    for old in [format!("https://kunai.io/p/{pin}#k={token}"), format!("https://kunai.io/p/{pin}?k={token}")] {
        assert!(links::parse(&old).unwrap_err().to_string().contains("older kunai"));
    }
}

/// Rule: a token gives a lookup ID and a wrapping key by two derivations; a
/// grant seals what the link gives under one and the owner's note under the
/// owner's key, and is signed by the pin.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_grants() {
    let f = fx();
    let g = &f.v["grant"];
    let t = Token::parse(s(&g["token"])).unwrap();
    assert_eq!(t.text(), s(&g["token"]));
    assert_eq!(h(&t.lookup()), s(&g["lookup"]));
    assert_eq!(h(&t.wrap()), s(&g["wrap"]));
    assert!(!format!("{t:?}").contains(&t.text()[..8]));

    let rec = Grant::decode(&hex(&g["record"])).unwrap();
    assert_eq!(rec.to_block().0.to_string(), s(&g["cid"]));
    assert_eq!(h(&kunai_core::grant::grant_body(&rec).encode()), s(&g["body"]));
    let Access::Shared(a) = rec.open(&t.wrap()).unwrap() else { panic!() };
    let (src, lib) = (f.root.child("src", 0), f.root.child("src", 0).child("lib", 0));
    assert_eq!((a.key.clone(), a.name.as_deref(), a.route.clone()), (lib.clone(), Some("lib"), vec![src.tag(), lib.tag()]));
    let note = rec.note(&f.seed.owner_key(f.index)).unwrap();
    assert_eq!((note.path.as_str(), note.label.as_deref()), ("src/lib", Some("for Sam")));
    assert!(rec.open(&t.lookup()).is_err(), "the lookup ID opens nothing");
    assert!(rec.note(&t.wrap()).is_err(), "a reader cannot read the owner's note");
    assert_eq!(rec.ends(None), Some(f.created + 604_800));
    assert_eq!(rec.ends(Some(f.created + 5)), Some(f.created + 605));

    // The builder makes the same record but for its random nonces, and that it is
    // of schema 4.
    let terms = Terms {
        key: &lib,
        path: "src/lib",
        route: &a.route,
        version: None,
        label: Some(" for Sam "),
        expires: Some(f.created + 604_800),
        fork: false,
        forked: None,
        window: Some(600),
        follow: None,
    };
    let made = prepare_grant(&f.seed, f.index, "https://kunai.example/x", &t, &terms, f.created).unwrap();
    assert_eq!(made.open(&t.wrap()).unwrap().path_name(), Some("lib"));
    assert_eq!(made.note(&f.seed.owner_key(f.index)).unwrap(), note);
    let blank = |g: &Grant| Grant { schema: 3, body: vec![], own: vec![], sig: vec![], sigs: vec![], ..g.clone() };
    assert_eq!(blank(&made), blank(&rec));
    let more = kunai_core::crypto::COMMIT_LEN;
    assert_eq!((made.body.len(), made.own.len()), (rec.body.len() + more, rec.own.len() + more));
    // One that follows a branch.
    let dev = kunai_core::names::handle(&f.root, "refs/heads/dev");
    let on =
        prepare_grant(&f.seed, f.index, "https://kunai.example/x", &t, &Terms { follow: Some((dev, "refs/heads/dev")), ..terms.clone() }, f.created).unwrap();
    let Access::Shared(sh) = on.open(&t.wrap()).unwrap() else { panic!() };
    assert_eq!(sh.follow, Some((dev, "refs/heads/dev".to_string())));
    assert_eq!(on.note(&f.seed.owner_key(f.index)).unwrap().follows.as_deref(), Some("refs/heads/dev"));
    assert!(!on.encode().windows(3).any(|x| x == b"dev"), "a name in the clear");
    assert_eq!(on.follows.as_deref().map(|h| h.as_slice()), Some(&dev[..]), "the handle, which the head shows too, is");
    // Nothing names the path outside sealed data.
    for w in [&b"lib"[..], b"Sam"] {
        assert!(!made.encode().windows(w.len()).any(|x| x == w));
    }
    // A changed field breaks the signature.
    let mut forged = made.clone();
    forged.expires = None;
    assert!(Grant::decode(&forged.encode()).is_err());
    // Terms that make no sense are refused.
    for bad in [Terms { expires: Some(f.created), ..terms.clone() }, Terms { window: Some(0), ..terms.clone() }, Terms { route: &[], ..terms.clone() }] {
        assert!(prepare_grant(&f.seed, f.index, "https://kunai.example", &t, &bad, f.created).is_err());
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
    for bad in [
        "kunai.example",
        "ftp://kunai.example",
        "https://",
        "https://user@kunai.example",
        "https://kunai.example:x",
        "https://kunai.example:99999",
        "https://a:b:c",
    ] {
        assert!(origin(bad).is_err(), "{bad}");
    }
    let seed = Seed::generate();
    assert!(kunai_core::build::prepare_unpin(&seed, 0, "not a url", None, 0).is_err());
}

// ------------------------------------------------------------ repositories

fn big_file() -> Vec<u8> {
    (0..kunai_core::MAX_BLOCK + 1000).map(|i| ((i * 7 + 3) % 251) as u8).collect()
}

type Blocks = BTreeMap<String, Vec<u8>>;

/// The demo repository of the vectors, built with kunai-core's builders.
/// Returns the root, the named directories and every block.
fn demo_tree(r: &NodeKey) -> (Child, BTreeMap<&'static str, Child>, Blocks) {
    let mut blocks = BTreeMap::new();
    let mut keep = |(c, bs): (Child, Vec<tree::Block>)| {
        for (cid, b) in bs {
            blocks.insert(cid.to_string(), b);
        }
        c
    };
    let k = |p: &str| tree::path_key(r, p).unwrap();
    let modrs = keep(tree::build_file("mod.rs", b"pub mod x;\n", false, &k("src/lib/mod.rs")).unwrap());
    let lib = keep(tree::build_dir("lib", vec![modrs], &k("src/lib")).unwrap());
    let main = keep(tree::build_file("main.rs", b"fn main() {}\n", false, &k("src/main.rs")).unwrap());
    let src = keep(tree::build_dir("src", vec![main, lib.clone()], &k("src")).unwrap());
    let run = keep(tree::build_file("run.sh", b"#!/bin/sh\necho hi\n", true, &k("bin/run.sh")).unwrap());
    let bin = keep(tree::build_dir("bin", vec![run], &k("bin")).unwrap());
    let big = keep(tree::build_file_with("big.bin", &big_file(), false, &k("data/big.bin"), tree::CHUNK, tree::FANOUT));
    let data = keep(tree::build_dir("data", vec![big], &k("data")).unwrap());
    let mut top = vec![];
    for (n, t) in [("README.md", &b"# demo\n"[..]), ("B.txt", b"upper\n"), ("a.txt", b""), ("caf\u{e9}.txt", "caf\u{e9}\n".as_bytes())] {
        top.push(keep(tree::build_file(n, t, false, &k(n)).unwrap()));
    }
    top.push(keep(tree::build_symlink("link", b"README.md", &k("link")).unwrap()));
    top.extend([bin.clone(), src.clone(), data.clone()]);
    let root = keep(tree::build_dir("", top, r).unwrap());
    let dirs = BTreeMap::from([("src", src), ("src/lib", lib), ("bin", bin), ("data", data)]);
    (root, dirs, blocks)
}

/// Rules: tree blocks, tags, entries, entry order, chunk lists and git IDs;
/// everything but links, tags and sizes of chunked files is sealed.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_tree() {
    let f = fx();
    let t = &f.v["tree"];
    let (root, dirs, blocks) = demo_tree(&f.root);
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
        // No name or git ID appears in the clear in any block.
        for needle in [&b"README"[..], b"main.rs", &root.entry.git] {
            assert!(!b.windows(needle.len()).any(|w| w == needle), "plaintext leaked");
        }
    }
    read_back(&root, &blocks);

    // The version record names the root and seals the commit.
    let nonce = [0x22; 24];
    let m: Meta = from_cbor_strict(&hex(&t["meta_cbor"])).unwrap();
    assert_eq!(h(&m.git.id), s(&t["commit"]));
    let bytes = hex(&t["version_bytes"]);
    let pin = f.seed.pin_key(f.index).pin_id();
    let v = verify::verify_version(&pin, &cid(&t["version_cid"]), &bytes).unwrap();
    assert_eq!(v.enc.meta, seal_with_nonce(&f.root.meta_key(), &nonce, &ad_meta(&f.pk, 1), &to_cbor(&m)));
    assert_eq!(verify::open_meta(&v, &f.root).unwrap(), m);
    verify::check_tree_git(&v, &m, &root.entry.oid(), &[]).unwrap();
    assert!(verify::check_tree_git(&v, &m, &root.entry.oid(), &[[1; 20]]).is_err(), "wrong parent");
    assert!(verify::check_tree_git(&v, &m, &[2; 20], &[]).is_err(), "wrong tree");
    // The builder stamps the same commit.
    let p = prepare_publish_tree(&f.seed, f.index, None, &root, Some("demo".into()), &[], f.created).unwrap();
    assert!(p.body.content.is_none());
    let made = verify::verify_version(&pin, &p.version_cid, &p.body.version).unwrap();
    assert_eq!(verify::open_meta(&made, &f.root).unwrap(), m);
}

/// Read every path of the demo tree back through path verification.
fn read_back(root: &Child, blocks: &Blocks) {
    let mut src = |c: &Cid| blocks.get(&c.to_string()).cloned().ok_or(Error::Invalid("missing".into()));
    let r = tree::resolve(&mut src, &root.cid, &root.key, "").unwrap();
    assert_eq!(r.root_oid, root.entry.oid());
    assert!(r.child.is_none() && r.dir.is_some() && r.route.is_empty());
    for (path, want) in [
        ("README.md", b"# demo\n".to_vec()),
        ("src/lib/mod.rs", b"pub mod x;\n".to_vec()),
        ("/bin/run.sh", b"#!/bin/sh\necho hi\n".to_vec()),
        ("data/big.bin", big_file()),
        ("a.txt", vec![]),
        ("link", b"README.md".to_vec()),
        ("caf\u{e9}.txt", "caf\u{e9}\n".as_bytes().to_vec()),
    ] {
        let r = tree::resolve(&mut src, &root.cid, &root.key, path).unwrap();
        let c = r.child.unwrap();
        assert_eq!(tree::read_file(&mut src, &c).unwrap(), want, "{path}");
        assert_eq!(c.entry.exec, path == "/bin/run.sh");
    }
    let big = tree::resolve(&mut src, &root.cid, &root.key, "data/big.bin").unwrap().child.unwrap();
    let range = tree::read_range(&mut src, &big, 1_048_000, 1_049_000).unwrap();
    assert_eq!(range, big_file()[1_048_000..1_049_000]);
    let dir = tree::resolve(&mut src, &root.cid, &root.key, "src").unwrap();
    assert_eq!(dir.dir.unwrap().children.iter().map(|c| c.entry.name.as_str()).collect::<Vec<_>>(), ["lib", "main.rs"]);
    for bad in ["src/nope", "README.md/x", "src/../README.md"] {
        assert!(tree::resolve(&mut src, &root.cid, &root.key, bad).is_err(), "{bad}");
    }
}

/// Rule: an entry's epoch is part of its key, and readers and builders
/// honour it, so a path can be re-keyed later without a new format.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_epochs() {
    let f = fx();
    let e = &f.v["rekeyed"];
    let mut blocks = Blocks::new();
    let mut keep = |(c, bs): (Child, Vec<tree::Block>)| {
        blocks.extend(bs.into_iter().map(|(c, b)| (c.to_string(), b)));
        c
    };
    let d1 = f.root.child("d", 1);
    assert_eq!(h(d1.secret()), s(&e["d_key"]));
    let x = keep(tree::build_file("x.txt", b"same bytes\n", false, &d1.child("x.txt", 0)).unwrap());
    let d = keep(tree::build_dir("d", vec![x], &d1).unwrap());
    let y = keep(tree::build_file("y.txt", b"new\n", false, &f.root.child("y.txt", 0)).unwrap());
    let root = keep(tree::build_dir("", vec![d, y], &f.root).unwrap());
    assert_eq!(root.cid.to_string(), s(&e["root"]));
    let b0 = blocks.clone();
    let mut src = |c: &Cid| Ok(b0[&c.to_string()].clone());
    let r = tree::resolve(&mut src, &root.cid, &root.key, "d/x.txt").unwrap();
    assert_eq!(tree::read_file(&mut src, &r.child.unwrap()).unwrap(), b"same bytes\n");
    // A change below the re-keyed folder is sealed under its new key.
    let mut keys = tree::PathKeys::new(&root);
    let k = keys.key(&mut src, "d/z/deep.txt").unwrap();
    assert_eq!(k, d1.child("z", 0).child("deep.txt", 0));
    let (z, zb) = tree::build_file("deep.txt", b"z", false, &k).unwrap();
    let (root2, more) = tree::apply(&mut src, &root, vec![tree::Change::Put("d/z/deep.txt".into(), z)]).unwrap();
    blocks.extend(zb.into_iter().chain(more).map(|(c, b)| (c.to_string(), b)));
    let mut src = |c: &Cid| Ok(blocks[&c.to_string()].clone());
    let r = tree::resolve(&mut src, &root2.cid, &root2.key, "d").unwrap();
    assert_eq!(r.child.unwrap().entry.epoch, 1);
    // One built under the key of the wrong epoch is refused.
    let (wrong, _) = tree::build_file("w", b"w", false, &f.root.child("d", 0).child("w", 0)).unwrap();
    assert!(tree::apply(&mut src, &root2, vec![tree::Change::Put("d/w".into(), wrong)]).is_err());
}

/// Rule: the shape of chunk lists, checked with a small chunk and fanout.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_chunk_lists() {
    let f = fx();
    let c = &f.v["chunk_shape"];
    let (chunk, fanout, len) = (c["chunk"].as_u64().unwrap() as usize, c["fanout"].as_u64().unwrap() as usize, c["data_len"].as_u64().unwrap() as usize);
    let data: Vec<u8> = (0..len as u8).collect();
    let key = f.root.child("s", 0);
    let (ch, blocks) = tree::build_file_with("s", &data, false, &key, chunk, fanout);
    assert_eq!(ch.entry.kind.as_str(), s(&c["kind"]));
    assert_eq!(ch.cid.to_string(), s(&c["top"]));
    assert_eq!(blocks.iter().filter(|b| b.0.codec() == cids::DAG_CBOR).count() as u64, c["lists"].as_u64().unwrap());
    let raw: Vec<Cid> = blocks.iter().filter(|b| b.0.codec() == cids::RAW).map(|b| b.0).collect();
    let map: Blocks = blocks.into_iter().map(|(c, b)| (c.to_string(), b)).collect();
    let mut src = |c: &Cid| Ok(map[&c.to_string()].clone());
    let mut out = vec![];
    tree::read_file_param(&mut src, &ch, chunk, fanout, &mut |b| {
        out.extend_from_slice(b);
        Ok(())
    })
    .unwrap();
    assert_eq!(out, data);
    let leaves = tree::chunk_leaves(&mut src, &ch.cid, len as u64, 5, 9, chunk, fanout).unwrap();
    assert_eq!(leaves, raw[5..9]);
    assert!(tree::chunk_leaves(&mut src, &ch.cid, len as u64 + 1, 5, 9, chunk, fanout).is_err(), "the list says how large the file is");
    assert_eq!(tree::chunk_span(3, 3), None);
    assert_eq!(tree::chunk_span(4, 3), Some(3));
    assert_eq!(tree::chunk_span(10, 3), Some(9));
}

/// Rule (builder convention): a directory too large for one block is split
/// into parts at content-defined boundaries, under an index block. A route
/// finds a path inside a part.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn rule_large_directory() {
    let f = fx();
    let l = &f.v["large_dir"];
    let n = l["entries"].as_u64().unwrap() as usize;
    let suffix = "x".repeat(l["name_suffix"].as_u64().unwrap() as usize);
    let mut map = Blocks::new();
    let kids: Vec<Child> = (0..n)
        .map(|i| {
            let name = format!("{i:05}-{suffix}");
            let (c, b) = tree::build_file(&name, b"", false, &f.root.child(&name, 0)).unwrap();
            map.extend(b.into_iter().map(|(c, b)| (c.to_string(), b)));
            c
        })
        .collect();
    let (dir, blocks) = tree::build_dir("", kids, &f.root).unwrap();
    assert_eq!(dir.cid.to_string(), s(&l["root"]));
    assert_eq!(h(&dir.entry.git), s(&l["git"]));
    map.extend(blocks.into_iter().map(|(c, b)| (c.to_string(), b)));
    let mut src = |c: &Cid| Ok(map[&c.to_string()].clone());
    let root = tree::load_node(&mut src, &dir.cid, &f.root).unwrap();
    assert!(root.is_index());
    assert_eq!(root.children.len() as u64, l["parts"].as_u64().unwrap());
    let name = format!("04321-{suffix}");
    let hit = tree::lookup(&mut src, &root, &name).unwrap().unwrap();
    assert_eq!(hit.entry.name, name);
    assert!(tree::lookup(&mut src, &root, "zzz").unwrap().is_none());
    assert_eq!(tree::list_dir(&mut src, &root).unwrap().len(), n);
    assert_eq!(tree::node_summary(&mut src, &root).unwrap().0, dir.entry.oid());
    let found = tree::follow(&mut src, &dir.cid, &[hit.key.tag()], &hit.key, &name).unwrap().unwrap();
    assert_eq!(found, hit);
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
        h(&git::commit_id(
            &t,
            &[],
            b"A U Thor <a@example.com> 1700000000 +0100",
            b"C O Mitter <c@example.com> 1700000001 -0500",
            b"encoding ISO-8859-1\n",
            b"subject\n\nbody\n"
        )),
        s(&g["commit_given"])
    );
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
    let (a, _) = tree::build_file("Read.me", b"", false, &f.root.child("Read.me", 0)).unwrap();
    let (b, _) = tree::build_file("read.ME", b"", false, &f.root.child("read.ME", 0)).unwrap();
    assert!(tree::build_dir("", vec![a.clone(), b], &f.root).is_err());
    assert!(tree::build_dir("", vec![a.clone(), a], &f.root).is_err());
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
    let text = hex(&f.v["single"]["sealed_content"]);
    let vbytes = hex(&f.v["single"]["version_bytes"]);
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

/// A file of more than one list of chunks (over 16 GiB) has sizes that do
/// not fit in 32 bits, which is what a browser counts with: the arithmetic is
/// in 64 bits.
#[test]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn lists_of_a_very_large_file() {
    let n = tree::FANOUT + 1;
    let leaves = vec![cids::raw_cid(b"x"); n];
    let size = (n as u64) * tree::CHUNK as u64 - 5;
    let mut blocks = vec![];
    let top = tree::chunk_lists(&leaves, size, tree::CHUNK, tree::FANOUT, &mut blocks);
    let map: BTreeMap<String, Vec<u8>> = blocks.into_iter().map(|(c, b)| (c.to_string(), b)).collect();
    let got = tree::chunk_leaves(&mut |c| Ok(map[&c.to_string()].clone()), &top, size, n - 1, n, tree::CHUNK, tree::FANOUT).unwrap();
    assert_eq!(got.len(), 1);
}

// ------------------------------------------------------------------ layout 4

/// `vectors/schema4.json`, by `gen_schema4.py`, which has none of this code:
/// what it sealed and signed opens here and says what it put in.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn schema_4_records_of_the_second_implementation() {
    use kunai_core::crypto::{open_committed, seal_committed};
    let v: Value = serde_json::from_str(include_str!("../vectors/schema4.json")).unwrap();
    let (seed, index) = (Seed::from_slice(&hex(&v["seed"])).unwrap(), v["index"].as_u64().unwrap());
    let (key, root) = (seed.pin_key(index), seed.root_key(index, 0));
    let own = seed.owner_key(index);
    assert_eq!(h(&key.public()), s(&v["pin"]));
    for (name, want) in v["agents"].as_object().unwrap() {
        assert_eq!(h(seed.agent(name).unwrap().as_bytes()), s(want), "{name}");
    }
    for c in v["commit"].as_array().unwrap() {
        let (k, ad, text, sealed) = (hex(&c["key"]).try_into().unwrap(), hex(&c["ad"]), hex(&c["text"]), hex(&c["sealed"]));
        assert_eq!(open_committed(&k, &ad, &sealed, "vector").unwrap(), text);
        assert_eq!(seal_committed(&k, &ad, &text).len(), sealed.len());
    }

    let (bytes, at) = (hex(&v["version"]["record"]), cid(&v["version"]["cid"]));
    let r = verify::verify_version(&key.pin_id(), &at, &bytes).unwrap();
    assert_eq!((r.schema, r.ext.as_ref().unwrap().0.len(), r.after.as_ref().unwrap().height), (4, 1, 900_123));
    let m = verify::open_meta(&r, &root).unwrap();
    let from = m.forked.clone().unwrap();
    assert_eq!((h(&from.pin), from.version), (s(&v["other"]).to_string(), cid(&v["version"]["before"])));
    assert_eq!((m.title.as_deref(), m.sources.len(), m.sources[1].content.as_ref().map(|c| c.len())), (Some("Plan"), 2, Some(20)));
    assert!(verify::open_note(&r, &own).unwrap().findings.is_empty());
    let mut block = |c: &Cid| if *c == r.content.unwrap() { Ok(hex(&v["version"]["content"])) } else { Err(Error::Invalid("no block".into())) };
    let owner = Access::Owner { seed: seed.clone(), index };
    let top = owner.top(&mut block, &r).unwrap().unwrap();
    assert_eq!(tree::read_file(&mut block, &top).unwrap(), hex(&v["version"]["text"]));
    // Signed again here, it is the same to the last byte.
    assert_eq!(r.clone().sign_with(&key).encode(), bytes);

    let p = &v["proof"];
    assert_eq!(kunai_core::build::open_proof(&root, &cid(&p["cid"]), &hex(&p["block"])).unwrap(), hex(&p["text"]));
    assert_eq!(kunai_core::build::seal_proof(&root, &hex(&p["text"])).0, cid(&p["cid"]));

    let hc = cid(&v["head"]["cid"]);
    let head = verify::verify_head(&key.pin_id(), &hc, &hex(&v["head"]["record"])).unwrap();
    let state =
        verify::PinState { pin: key.pin_id(), seq: 1, head_record: hc, version: head.head, latest_n: 1, record: r, schema: head.schema, names: head.names };
    let n = kunai_core::names::Names::of_owner(&seed, index, &state).unwrap();
    assert_eq!((n.default.as_deref(), n.forked, n.proofs.get(&at)), (Some("refs/heads/main"), Some(from), Some(&cid(&p["cid"]))));

    let t = Token::from_bytes(hex(&v["token"]).try_into().unwrap());
    let g = Grant::decode(&hex(&v["grant"]["record"])).unwrap();
    let Access::Shared(a) = g.open(&t.wrap()).unwrap() else { unreachable!() };
    assert!(a.fork && a.follow.unwrap().1 == "refs/heads/dev" && a.key.pin == root.pin);
    let note = g.note(&own).unwrap();
    assert_eq!((note.label.as_deref(), note.fork), (Some("for a friend"), true));

    // The same records with another number of signatures than one.
    let refused = v["refused"].as_array().unwrap();
    assert_eq!(refused.len(), 18);
    for r in refused {
        let (b, at) = (hex(&r["record"]), cid(&r["cid"]));
        let e = match s(&r["what"]) {
            "version" => verify::verify_version(&key.pin_id(), &at, &b).map(drop),
            "head" => verify::verify_head(&key.pin_id(), &at, &b).map(drop),
            _ => Grant::decode(&b).map(drop),
        };
        assert_eq!(e.unwrap_err().code(), s(&r["code"]), "{} with {}", r["what"], r["why"]);
    }
}

/// The texts of `vectors/v4.json`, by its recipes.
fn recipe(v: &Value, r: &Value) -> Vec<u8> {
    let size = r["size"].as_u64().unwrap() as usize;
    let mut x = r["start"].as_u64().unwrap();
    let mut step = || {
        x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        x
    };
    let mut out = Vec::with_capacity(size + 32);
    match s(&r["kind"]) {
        "text" => return s(&r["text"]).into(),
        "noise" => {
            while out.len() < size {
                out.extend_from_slice(&((step() >> 32) as u32).to_be_bytes());
            }
        }
        "words" => {
            let words: Vec<&str> = v["words"].as_array().unwrap().iter().map(s).collect();
            while out.len() < size {
                let x = step();
                out.extend_from_slice(words[((x >> 33) % words.len() as u64) as usize].as_bytes());
                out.push(if x >> 61 == 0 { b'\n' } else { b' ' });
            }
        }
        k => panic!("{k}"),
    }
    out.truncate(size);
    out
}

fn v4() -> (Value, NodeKey) {
    let v: Value = serde_json::from_str(include_str!("../vectors/v4.json")).unwrap();
    let seed = Seed::from_bytes(hex(&v["seed"]).try_into().unwrap());
    (v.clone(), seed.root_key(v["index"].as_u64().unwrap(), 0).squeezing(true))
}

fn b64(b: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(b)
}

/// Compression gives the bytes it gave when the vectors were written, here and
/// under wasm32. If this fails after an update of zstd, unchanged files would
/// be stored again: see docs/protocol.md, "Compression".
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn layout_4_blocks() {
    let (v, root) = v4();
    let mut kids = vec![];
    for f in v["files"].as_array().unwrap() {
        let name = s(&f["name"]);
        let (c, blocks) = tree::build_file(name, &recipe(&v, f), false, &root.child(name, 0)).unwrap();
        assert_eq!((c.cid.to_string().as_str(), b64(&blocks[0].1).as_str()), (s(&f["cid"]), s(&f["block"])), "{name}");
        kids.push(c);
    }
    for (what, key) in [("dir", &root), ("dir_plain", &root.clone().squeezing(false))] {
        let (c, blocks) = tree::build_dir("", kids.clone(), key).unwrap();
        assert_eq!((c.cid.to_string().as_str(), b64(&blocks[0].1).as_str()), (s(&v[what]["cid"]), s(&v[what]["block"])), "{what}");
    }
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn layout_4_cuts() {
    let (v, root) = v4();
    for f in v["large"].as_array().unwrap() {
        let name = s(&f["name"]);
        let (key, data) = (root.child(name, 0), recipe(&v, f));
        let ends: Vec<Value> = kunai_core::cut::cuts(&key, &data).into_iter().map(Value::from).collect();
        assert_eq!(&ends, f["ends"].as_array().unwrap(), "{name}");
        let (c, _) = tree::build_file(name, &data, false, &key).unwrap();
        assert_eq!(c.cid.to_string(), s(&f["cid"]), "{name}");
    }
}

/// Write `vectors/v4.json` again from its recipes, for a new decision about
/// the format: then run `vectors/check_v4.py`, which shares no code with this.
#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "writes vectors/v4.json"]
fn layout_4_write() {
    let (mut v, root) = v4();
    let from = v.clone();
    let mut kids = vec![];
    for f in v["files"].as_array_mut().unwrap() {
        let name = s(&f["name"]).to_string();
        let (c, blocks) = tree::build_file(&name, &recipe(&from, f), false, &root.child(&name, 0)).unwrap();
        (f["cid"], f["block"]) = (c.cid.to_string().into(), b64(&blocks[0].1).into());
        kids.push(c);
    }
    for (what, key) in [("dir", &root), ("dir_plain", &root.clone().squeezing(false))] {
        let (c, blocks) = tree::build_dir("", kids.clone(), key).unwrap();
        v[what] = serde_json::json!({ "cid": c.cid.to_string(), "block": b64(&blocks[0].1) });
    }
    for f in v["large"].as_array_mut().unwrap() {
        let name = s(&f["name"]).to_string();
        let (key, data) = (root.child(&name, 0), recipe(&from, f));
        (f["ends"], f["cid"]) = (kunai_core::cut::cuts(&key, &data).into(), tree::build_file(&name, &data, false, &key).unwrap().0.cid.to_string().into());
    }
    std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/vectors/v4.json"), serde_json::to_string_pretty(&v).unwrap() + "\n").unwrap();
}
