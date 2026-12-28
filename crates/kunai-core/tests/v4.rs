//! Schema 4: what may be added later, sealed values that commit to their key,
//! signatures as a list, and what a version says of where it comes from.
#![cfg(not(target_arch = "wasm32"))]

use ipld_core::ipld::Ipld;
use kunai_core::build::{self, Draft, With};
use kunai_core::cids::{Cid, raw_cid};
use kunai_core::crypto::{self, ad_meta};
use kunai_core::grant::{Grant, Terms, Token, prepare_grant};
use kunai_core::keys::{Seed, random_bytes};
use kunai_core::lang::meta_for;
use kunai_core::names::Names;
use kunai_core::records::{self, After, Cited, Ext, HeadRecord, Meta, Origin, SigEntry, Signed, VersionRecord, to_cbor};
use kunai_core::verify::{self, PinState};
use kunai_core::{Error, access::Access};
use std::collections::BTreeMap;

const NOW: u64 = 1_790_000_000;

struct Pin {
    seed: Seed,
    v: VersionRecord,
    h: HeadRecord,
    state: PinState,
    content: Vec<u8>,
}

fn draft(t: &str) -> Draft<'_> {
    Draft { text: t.as_bytes(), meta: meta_for("markdown", Some("a title".into())), findings: vec![] }
}

fn pin_with(with: &With) -> Pin {
    let seed = Seed::generate();
    let p = build::prepare_publish_with(&seed, 0, None, &draft("one\n"), &build::root_key(&seed, 0, None), with, NOW).unwrap();
    let (state, h, v) = verify::verify_state(&p.pin, &p.body.ipns, &p.body.head, &p.body.version, NOW).unwrap();
    Pin { seed, v, h, state, content: p.body.content.unwrap() }
}
fn pin() -> Pin {
    pin_with(&With::default())
}

/// Decode as every reader does.
fn read_v(p: &Pin, v: &VersionRecord) -> kunai_core::Result<VersionRecord> {
    let (cid, b) = v.to_block();
    verify::verify_version(&p.state.pin, &cid, &b)
}
fn read_h(p: &Pin, h: &HeadRecord) -> kunai_core::Result<HeadRecord> {
    let (cid, b) = h.to_block();
    verify::verify_head(&p.state.pin, &cid, &b)
}
fn ext(k: &str, v: Ipld) -> Option<Ext> {
    Some(Ext(BTreeMap::from([(k.to_string(), v)])))
}
fn newer<T: std::fmt::Debug>(r: kunai_core::Result<T>, name: &str) {
    match r {
        Err(e @ Error::NeedsNewer(_)) => {
            let s = e.to_string();
            assert!(s.contains(name) && s.contains("update kunai"), "{s}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn what_is_written_is_schema_4_with_one_signature_in_a_list() {
    let p = pin();
    assert_eq!((p.v.schema, p.h.schema), (4, 4));
    assert!(p.v.sig.is_empty() && p.h.sig.is_empty());
    assert_eq!(p.v.sigs.iter().map(|s| s.alg.as_str()).collect::<Vec<_>>(), ["ed25519"]);
    let o = verify::open_version(&p.v, &p.seed.root_key(0, 0), &p.content).unwrap();
    assert_eq!((o.text, o.meta.title), (b"one\n".to_vec(), Some("a title".into())));
    // Another version on top, and the state of it.
    let two = build::prepare_publish(&p.seed, 0, Some(&p.state), &draft("two\n"), NOW + 1).unwrap();
    let (s, ..) = verify::verify_state(&two.pin, &two.body.ipns, &two.body.head, &two.body.version, NOW + 1).unwrap();
    assert_eq!(s.latest_n, 2);
}

#[test]
fn an_addition_that_is_not_known_is_signed_and_ignored() {
    let (p, key) = {
        let p = pin();
        let k = p.seed.pin_key(0);
        (p, k)
    };
    let e = ext("colour", Ipld::Map(BTreeMap::from([("deep".to_string(), Ipld::List(vec![Ipld::Integer(7), Ipld::Link(raw_cid(b"x"))]))])));
    let v = VersionRecord { ext: e.clone(), ..p.v.clone() }.sign_with(&key);
    let got = read_v(&p, &v).unwrap();
    assert_eq!(got.ext, e);
    assert_eq!(verify::open_meta(&got, &p.seed.root_key(0, 0)).unwrap().title, Some("a title".into()));
    read_h(&p, &HeadRecord { ext: e.clone(), ..p.h.clone() }.sign_with(&key)).unwrap();
    // It is under the signature.
    let other = VersionRecord { ext: ext("colour", Ipld::Integer(1)), ..v.clone() };
    assert!(matches!(read_v(&p, &other), Err(Error::Signature(_))));
    let none = VersionRecord { ext: None, ..v };
    assert!(matches!(read_v(&p, &none), Err(Error::Signature(_))));
    // One form: nothing is written as an empty map.
    assert!(read_v(&p, &VersionRecord { ext: Some(Ext::default()), ..p.v.clone() }.sign_with(&key)).is_err());
}

#[test]
fn a_name_in_crit_that_is_not_known_refuses_the_pin() {
    let p = pin();
    let key = p.seed.pin_key(0);
    let crit = |n: &str| Some(vec![n.to_string()]);
    newer(read_v(&p, &VersionRecord { crit: crit("colour"), ..p.v.clone() }.sign_with(&key)), "colour");
    newer(read_h(&p, &HeadRecord { crit: crit("colour"), ..p.h.clone() }.sign_with(&key)), "colour");
    // Nothing is said on the word of a record that its pin did not sign.
    let unsigned = VersionRecord { crit: crit("colour"), ..p.v.clone() };
    assert!(matches!(read_v(&p, &unsigned), Err(Error::Signature(_))));
    // The reserved names, used as they are to be: listed in `crit`. And not listed.
    for name in ["writers", "moves", "rc"] {
        assert!(records::RESERVED.contains(&name));
        let e = ext(name, Ipld::List(vec![Ipld::Bytes(vec![1; 32])]));
        newer(read_h(&p, &HeadRecord { ext: e.clone(), crit: crit(name), ..p.h.clone() }.sign_with(&key)), name);
        newer(read_v(&p, &VersionRecord { ext: e.clone(), crit: crit(name), ..p.v.clone() }.sign_with(&key)), name);
        assert!(read_h(&p, &HeadRecord { ext: e, ..p.h.clone() }.sign_with(&key)).is_err());
    }
    for bad in [vec![], vec!["a".to_string(), "a".into()]] {
        assert!(read_v(&p, &VersionRecord { crit: Some(bad), ..p.v.clone() }.sign_with(&key)).is_err());
    }
}

#[test]
fn a_field_beside_ext_is_refused_and_named_when_crit_names_it() {
    let p = pin();
    let mut m: BTreeMap<String, Ipld> = serde_ipld_dagcbor::from_slice(&p.v.encode()).unwrap();
    m.insert("colour".into(), Ipld::Integer(1));
    let read = |m: &BTreeMap<String, Ipld>| {
        let b = to_cbor(m);
        verify::verify_version(&p.state.pin, &kunai_core::cids::cbor_cid(&b), &b)
    };
    assert!(matches!(read(&m), Err(Error::Record(_))));
    m.insert("crit".into(), Ipld::List(vec![Ipld::String("colour".into())]));
    newer(read(&m), "colour");
    m.insert("schema".into(), Ipld::Integer(5));
    newer(read(&m), "schema 5");
}

#[test]
fn schema_3_takes_none_of_it() {
    let p = pin();
    let key = p.seed.pin_key(0);
    let v3 = VersionRecord { schema: 3, sigs: vec![], ..p.v.clone() }.sign_with(&key);
    assert!(!v3.sig.is_empty() && v3.sigs.is_empty(), "a record of schema 3 is signed as it was");
    read_v(&p, &v3).unwrap();
    for bad in [
        VersionRecord { ext: ext("a", Ipld::Null), ..v3.clone() },
        VersionRecord { crit: Some(vec!["a".into()]), ..v3.clone() },
        VersionRecord { after: Some(After { height: 1, hash: vec![0; 32].into() }), ..v3.clone() },
    ] {
        assert!(matches!(read_v(&p, &bad.sign_with(&key)), Err(Error::Record(_))));
    }
    let both = VersionRecord { sigs: p.v.sigs.clone(), ..v3 };
    assert!(read_v(&p, &both).is_err());
    let both = VersionRecord { sig: vec![1; 64], ..p.v.clone() };
    assert!(read_v(&p, &both).is_err());
}

/// Entries of `sigs` are not under the signature. A reader that skipped one it
/// does not know would take the same signed record under a second address (D389).
#[test]
fn a_record_has_exactly_one_signature() {
    let p = pin();
    let key = p.seed.pin_key(0);
    let ours = p.v.sigs[0].clone();
    let strange = SigEntry { alg: "ml-dsa-65".into(), sig: vec![9; 3309].into() };
    let other = Seed::generate().pin_key(0);
    let theirs = p.v.clone().sign_with(&other).sigs[0].clone();
    let g = grant(&p, &Token::generate(), false, None);
    let lists = |ours: &SigEntry| {
        let (o, s) = (ours.clone(), strange.clone());
        [vec![], vec![s.clone()], vec![o.clone(), s.clone()], vec![s, o.clone()], vec![o.clone(), o.clone()], vec![o, theirs.clone()]]
    };
    let one = |e: Error| assert!(matches!(e, Error::NotOneSignature(_)) && e.code() == "not_one_signature", "{e:?}");
    for sigs in lists(&ours) {
        one(read_v(&p, &VersionRecord { sigs, ..p.v.clone() }).unwrap_err());
    }
    for sigs in lists(&p.h.sigs[0]) {
        one(read_h(&p, &HeadRecord { sigs, ..p.h.clone() }).unwrap_err());
    }
    for sigs in lists(&g.sigs[0]) {
        one(Grant::decode(&Grant { sigs, ..g.clone() }.encode()).unwrap_err());
    }
    // One entry of another key is a bad signature.
    assert!(matches!(read_v(&p, &VersionRecord { sigs: vec![theirs], ..p.v.clone() }), Err(Error::Signature(_))));
    // A signature of another kind comes with a name in `crit`. Who has that
    // much is told to update, whatever else the list holds.
    let v = VersionRecord { crit: Some(vec!["pq".into()]), ..p.v.clone() }.sign_with(&key);
    newer(read_v(&p, &v), "pq");
    newer(read_v(&p, &VersionRecord { sigs: vec![v.sigs[0].clone(), strange], ..v }), "pq");
}

#[test]
fn an_unknown_way_of_sealing_needs_a_newer_kunai() {
    let p = pin();
    for alg in [records::ALG_OPEN, "aes"] {
        let mut v = p.v.clone();
        v.enc.alg = alg.into();
        newer(read_v(&p, &v.sign_with(&p.seed.pin_key(0))), alg);
    }
}

/// `p`'s version with this metadata, whatever is in it.
fn with_meta(p: &Pin, f: impl FnOnce(&mut BTreeMap<String, Ipld>)) -> VersionRecord {
    let root = p.seed.root_key(0, 0);
    let ad = ad_meta(&root.pin, 1);
    let plain = crypto::open_committed(&root.meta_key(), &ad, &p.v.enc.meta, "metadata").unwrap();
    let mut m: BTreeMap<String, Ipld> = serde_ipld_dagcbor::from_slice(&plain).unwrap();
    f(&mut m);
    let mut v = p.v.clone();
    v.enc.meta = crypto::seal_committed(&root.meta_key(), &ad, &to_cbor(&m));
    v.sign_with(&p.seed.pin_key(0))
}

#[test]
fn sealed_data_has_the_same_two_rules() {
    let p = pin();
    let root = p.seed.root_key(0, 0);
    let v = with_meta(&p, |m| {
        m.insert("colour".into(), Ipld::Integer(3));
    });
    assert_eq!(verify::open_meta(&v, &root).unwrap().title, Some("a title".into()));
    let v = with_meta(&p, |m| {
        m.insert("crit".into(), Ipld::List(vec![Ipld::String("colour".into())]));
    });
    newer(verify::open_meta(&v, &root), "colour");
    // What is known still has to be right.
    let v = with_meta(&p, |m| {
        m.insert("mime".into(), Ipld::Integer(3));
    });
    assert!(verify::open_meta(&v, &root).is_err());
}

#[test]
fn deep_and_strange_additions_end_in_an_error() {
    let p = pin();
    let mut deep = Ipld::Null;
    for _ in 0..20_000 {
        deep = Ipld::List(vec![deep]);
    }
    // Written by hand: a nested value of that depth is not to be recursed into.
    let head = to_cbor(&BTreeMap::from([("ext", BTreeMap::from([("a", 0)]))]));
    let mut b = head[..head.len() - 1].to_vec();
    b.extend(vec![0x81; 60_000]);
    b.push(0xf6);
    std::mem::forget(deep);
    let r = std::thread::Builder::new().stack_size(2 << 20).spawn(move || records::from_cbor_strict::<VersionRecord>(&b).is_err()).unwrap().join().unwrap();
    assert!(r);
    let v = VersionRecord { ext: ext("a", Ipld::Float(f64::NAN)), ..p.v.clone() };
    assert!(std::panic::catch_unwind(|| read_v(&p, &v.sign_with(&p.seed.pin_key(0)))).map_or(true, |r| r.is_err()));
}

// --------------------------------------------------------------- commitment

/// Arithmetic modulo 2^130 - 5: (the top bits, the low 128).
type F = (u128, u128);
const P: F = (3, u128::MAX - 4);
fn less(a: F, b: F) -> bool {
    a < b
}
fn minus(a: F, b: F) -> F {
    let (lo, borrow) = a.1.overflowing_sub(b.1);
    (a.0 - b.0 - borrow as u128, lo)
}
fn add(a: F, b: F) -> F {
    let (lo, carry) = a.1.overflowing_add(b.1);
    let s = (a.0 + b.0 + carry as u128, lo);
    if less(s, P) { s } else { minus(s, P) }
}
fn sub(a: F, b: F) -> F {
    if less(a, b) { minus((a.0 + P.0 + a.1.overflowing_add(P.1).1 as u128, a.1.wrapping_add(P.1)), b) } else { minus(a, b) }
}
fn mul(a: F, b: F) -> F {
    let mut r = (0, 0);
    for i in (0..130).rev() {
        r = add(r, r);
        if (if i >= 128 { b.0 >> (i - 128) } else { b.1 >> i }) & 1 == 1 {
            r = add(r, a);
        }
    }
    r
}
fn inverse(a: F) -> F {
    // a^(p-2)
    let e = minus(P, (0, 2));
    let mut r = (0, 1);
    for i in (0..130).rev() {
        r = mul(r, r);
        if (if i >= 128 { e.0 >> (i - 128) } else { e.1 >> i }) & 1 == 1 {
            r = mul(r, a);
        }
    }
    r
}

/// The one-time key of the authenticator: r and s.
fn poly_key(key: &[u8; 32], nonce: &[u8; 24]) -> (F, u128) {
    use chacha20::cipher::{KeyIvInit, StreamCipher};
    let mut b = [0u8; 32];
    chacha20::XChaCha20::new(key.into(), nonce.into()).apply_keystream(&mut b);
    let r = u128::from_le_bytes(b[..16].try_into().unwrap()) & 0x0ffffffc_0ffffffc_0ffffffc_0fffffff;
    ((0, r), u128::from_le_bytes(b[16..].try_into().unwrap()))
}

/// The sum before `s` is added.
fn poly(r: F, ad: &[u8], ct: &[u8]) -> F {
    let mut msg = ad.to_vec();
    msg.resize(msg.len().next_multiple_of(16), 0);
    msg.extend(ct);
    msg.extend((ad.len() as u64).to_le_bytes());
    msg.extend((ct.len() as u64).to_le_bytes());
    msg.chunks(16).fold((0, 0), |h, m| mul(add(h, (1, u128::from_le_bytes(m.try_into().unwrap()))), r))
}

/// The known attack on Poly1305 (Albertini et al., "How to abuse and fix
/// authenticated encryption without key commitment"): one sealed value that
/// opens under two keys. One block of the text is chosen so that both tags
/// come out the same.
fn opens_under_two(k1: &[u8; 32], k2: &[u8; 32], nonce: &[u8; 24], ad: &[u8]) -> Vec<u8> {
    let ((r1, s1), (r2, s2)) = (poly_key(k1, nonce), poly_key(k2, nonce));
    for try_ in 0u64.. {
        let mut ct = vec![0u8; 64];
        ct[..8].copy_from_slice(&try_.to_le_bytes());
        // The last block of the text is followed by one of lengths.
        let gap = sub(mul(r1, r1), mul(r2, r2));
        let now = sub(poly(r1, ad, &ct), poly(r2, ad, &ct));
        for k in 0..4 {
            let x = mul(sub((k, s2.wrapping_sub(s1)), now), inverse(gap));
            if x.0 != 0 {
                continue;
            }
            ct[48..].copy_from_slice(&x.1.to_le_bytes());
            let tag = |r, s: u128| poly(r, ad, &ct).1.wrapping_add(s);
            if tag(r1, s1) == tag(r2, s2) {
                return [&nonce[..], &ct, &tag(r1, s1).to_le_bytes()].concat();
            }
        }
    }
    unreachable!()
}

#[test]
fn what_opens_under_two_keys_without_a_commitment_is_refused_with_it() {
    for _ in 0..5 {
        let (k1, k2, ad) = (random_bytes::<32>(), random_bytes::<32>(), ad_meta(&[7; 32], 1));
        // As schema 3 seals metadata: one value, two texts.
        let two = opens_under_two(&k1, &k2, &random_bytes(), &ad);
        let (a, b) = (crypto::open(&k1, &ad, &two, "x").unwrap(), crypto::open(&k2, &ad, &two, "x").unwrap());
        assert_ne!(a, b);
        // Folders and files, of every schema: the nonce is checked.
        assert!(crypto::open_det(&k1, &ad, &two, "x").is_err() && crypto::open_det(&k2, &ad, &two, "x").is_err());
        // Schema 4, by somebody who knows how it is made: what is inside does
        // open under the keys that both give.
        let nonce = random_bytes::<24>();
        let ((c1, e1), (c2, e2)) = (crypto::committed_key(&k1, &nonce, &ad), crypto::committed_key(&k2, &nonce, &ad));
        let two = opens_under_two(&e1, &e2, &nonce, &ad);
        assert!(crypto::open(&e1, &ad, &two, "x").is_ok() && crypto::open(&e2, &ad, &two, "x").is_ok());
        let made = |c: &[u8; 32]| [&nonce[..], c, &two[24..]].concat();
        assert!(crypto::open_committed(&k1, &ad, &made(&c1), "x").is_ok());
        assert!(crypto::open_committed(&k2, &ad, &made(&c1), "x").is_err());
        assert!(crypto::open_committed(&k1, &ad, &made(&c2), "x").is_err());
        assert!(crypto::open_committed(&k2, &ad, &made(&c2), "x").is_ok());
    }
}

#[test]
fn a_committed_value_opens_as_it_was_sealed_and_no_other_way() {
    let (k, ad) = (random_bytes::<32>(), b"for this");
    let s = crypto::seal_committed(&k, ad, b"text");
    assert_eq!(s.len(), 24 + 32 + 4 + 16);
    assert_eq!(crypto::open_committed(&k, ad, &s, "x").unwrap(), b"text");
    assert!(crypto::open_committed(&k, b"for that", &s, "x").is_err());
    for i in 0..s.len() {
        let mut t = s.clone();
        t[i] ^= 1;
        assert!(crypto::open_committed(&k, ad, &t, "x").is_err(), "byte {i}");
    }
    assert!((0..s.len()).all(|n| crypto::open_committed(&k, ad, &s[..n], "x").is_err()));
    // Neither form opens as the other.
    assert!(crypto::open(&k, ad, &s, "x").is_err());
    assert!(crypto::open_committed(&k, ad, &crypto::seal(&k, ad, &[0; 64]), "x").is_err());
}

#[test]
fn every_value_with_a_random_nonce_is_sealed_so_in_schema_4() {
    let p = pin();
    let (root, own, id) = (p.seed.root_key(0, 0), p.seed.owner_key(0), *p.state.pin.public());
    let n = p.h.names.clone().unwrap();
    crypto::open_committed(&root.meta_key(), &ad_meta(&id, 1), &p.v.enc.meta, "x").unwrap();
    crypto::open_committed(&own, &crypto::ad_own(&id, 1), &p.v.enc.own, "x").unwrap();
    crypto::open_committed(&kunai_core::names::names_key(&root), &crypto::ad_names(&id), &n.sealed, "x").unwrap();
    crypto::open_committed(&own, &crypto::ad_names_own(&id), &n.own, "x").unwrap();
    let t = Token::generate();
    let g = grant(&p, &t, false, None);
    let l = t.lookup();
    crypto::open_committed(&t.wrap(), &crypto::ad_grant(crypto::AD_GRANT_BODY, &id, &l), &g.body, "x").unwrap();
    crypto::open_committed(&own, &crypto::ad_grant(crypto::AD_GRANT_OWN, &id, &l), &g.own, "x").unwrap();
}

// ------------------------------------------------------------------- grants

fn grant(p: &Pin, t: &Token, fork: bool, follow: Option<([u8; 16], &str)>) -> Grant {
    let key = p.seed.root_key(0, 0);
    let terms = Terms { key: &key, path: "", route: &[], version: None, follow, label: None, expires: None, window: None, fork, forked: None };
    prepare_grant(&p.seed, 0, "https://kunai.example", t, &terms, NOW).unwrap()
}

#[test]
fn a_grant_says_whether_it_may_be_forked_and_what_it_follows() {
    let p = pin();
    let t = Token::generate();
    let h = kunai_core::names::handle(&p.seed.root_key(0, 0), "refs/heads/dev");
    let g = grant(&p, &t, true, Some((h, "refs/heads/dev")));
    assert_eq!((g.schema, g.follows.as_ref().map(|f| f.to_vec())), (4, Some(h.to_vec())));
    let Access::Shared(s) = Grant::decode(&g.encode()).unwrap().open(&t.wrap()).unwrap() else { unreachable!() };
    assert!(s.fork);
    assert_eq!(s.follow, Some((h, "refs/heads/dev".into())));
    let plain = grant(&p, &t, false, None);
    let Access::Shared(s) = plain.open(&t.wrap()).unwrap() else { unreachable!() };
    assert!(!s.fork && plain.follows.is_none());
    assert_eq!(plain.body.len(), g.body.len(), "the size does not tell");
    // What is outside has to be what is inside.
    let key = p.seed.pin_key(0);
    let other = Grant { follows: Some(vec![1; 16].into()), ..g.clone() }.sign_with(&key);
    assert!(Grant::decode(&other.encode()).unwrap().open(&t.wrap()).is_err());
    let none = Grant { follows: None, ..g.clone() }.sign_with(&key);
    assert!(Grant::decode(&none.encode()).unwrap().open(&t.wrap()).is_err());
    for bad in [Grant { follows: Some(vec![1; 15].into()), ..g.clone() }, Grant { version: Some(raw_cid(b"v")), ..g.clone() }] {
        assert!(Grant::decode(&bad.sign_with(&key).encode()).is_err());
    }
    newer(Grant::decode(&Grant { crit: Some(vec!["colour".into()]), ..g }.sign_with(&key).encode()), "colour");
}

// ------------------------------------------------- after, sources, forked from

fn some_origin() -> Origin {
    Origin { pin: Seed::generate().pin_key(0).public().to_vec().into(), version: raw_cid(b"v") }
}

#[test]
fn a_version_names_its_sources_and_the_block_it_was_made_after() {
    let from = some_origin();
    let sources = vec![Cited { pin: from.pin.clone(), version: from.version, content: Some(vec![3; 20].into()) }];
    let after = After { height: 900_000, hash: vec![5; 32].into() };
    let p = pin_with(&With { after: Some(after.clone()), sources: sources.clone(), ..With::default() });
    assert_eq!(p.v.after, Some(after));
    let m = verify::open_meta(&p.v, &p.seed.root_key(0, 0)).unwrap();
    assert_eq!(m.sources, sources);
    // Nothing of a source is outside what is sealed.
    let clear = p.v.encode();
    assert!(!clear.windows(32).any(|w| w == &from.pin[..]) && !clear.windows(36).any(|w| w == from.version.to_bytes()));
    // The next version names its own.
    let two = build::prepare_publish(&p.seed, 0, Some(&p.state), &draft("two\n"), NOW).unwrap();
    let v = VersionRecord::decode_verified(&two.version_cid, &two.body.version).unwrap();
    assert!(v.after.is_none() && verify::open_meta(&v, &p.seed.root_key(0, 0)).unwrap().sources.is_empty());
    let short = VersionRecord { after: Some(After { height: 1, hash: vec![5; 31].into() }), ..p.v.clone() };
    assert!(read_v(&p, &short.sign_with(&p.seed.pin_key(0))).is_err());
}

#[test]
fn a_fork_says_so_in_every_version_whoever_writes_it() {
    let from = some_origin();
    let p = pin_with(&With { forked: Some(from.clone()), ..With::default() });
    let root = p.seed.root_key(0, 0);
    let of = |v: &VersionRecord| verify::open_meta(v, &p.seed.root_key(0, v.enc.epoch)).unwrap().forked;
    assert_eq!(of(&p.v), Some(from.clone()));
    assert_eq!(Names::open(&p.state, &root).unwrap().forked, Some(from.clone()));
    let two = build::prepare_publish(&p.seed, 0, Some(&p.state), &draft("two\n"), NOW).unwrap();
    let (s, h, v) = verify::verify_state(&two.pin, &two.body.ipns, &two.body.head, &two.body.version, NOW).unwrap();
    assert_eq!(of(&v), Some(from.clone()));
    // Through a re-key too, which no caller tells about it.
    let three = kunai_core::rekey::prepare_text(&p.seed, 0, &s, &two.body.content.unwrap(), &Default::default(), NOW).unwrap();
    let v3 = VersionRecord::decode_verified(&three.version_cid, &three.body.version).unwrap();
    assert_eq!(of(&v3), Some(from.clone()));
    for clear in [p.v.encode(), v.encode(), h.encode(), v3.encode(), three.body.head] {
        assert!(!clear.windows(32).any(|w| w == &from.pin[..]) && !clear.windows(36).any(|w| w == from.version.to_bytes()));
    }
}

#[test]
fn the_head_names_the_blocks_of_proofs_in_its_sealed_part() {
    let p = pin();
    let mut n = Names::of_owner(&p.seed, 0, &p.state).unwrap();
    assert!(n.proofs.is_empty());
    let v = p.state.version;
    let proof = b"a proof, as a file".to_vec();
    let (cid, block) = build::seal_proof(&p.seed.root_key(0, p.v.enc.epoch), &proof);
    assert_eq!(build::open_proof(&p.seed.root_key(0, 0), &cid, &block).unwrap(), proof);
    assert!(build::open_proof(&Seed::generate().root_key(0, 0), &cid, &block).is_err());
    n.proofs.insert(v, cid);
    let (hc, hb, ipns, _) = build::prepare_head(&p.seed, 0, Some(&p.state), &n, v, NOW).unwrap();
    let at = |b: &[u8], c: &Cid| b.windows(36).any(|w| w == c.to_bytes());
    assert!(!at(&hb, &cid));
    let (s, ..) = verify::verify_state(&p.state.pin, &ipns, &hb, &p.v.encode(), NOW).unwrap();
    assert_eq!(s.head_record, hc);
    assert_eq!(Names::open(&s, &p.seed.root_key(0, 0)).unwrap().proofs, BTreeMap::from([(v, cid)]));
    // The next head carries it on.
    let two = build::prepare_publish(&p.seed, 0, Some(&s), &draft("two\n"), NOW).unwrap();
    let (s2, ..) = verify::verify_state(&two.pin, &two.body.ipns, &two.body.head, &two.body.version, NOW).unwrap();
    assert_eq!(Names::open(&s2, &p.seed.root_key(0, 0)).unwrap().proofs, BTreeMap::from([(v, cid)]));
}

#[test]
fn an_agents_seed_is_its_own_and_follows_from_the_name() {
    let s = Seed::generate();
    let (a, b) = (s.agent("build-bot").unwrap(), s.agent("writer").unwrap());
    assert_eq!(a.as_bytes(), s.agent("build-bot").unwrap().as_bytes());
    assert_ne!(a.as_bytes(), b.as_bytes());
    assert_ne!(a.as_bytes(), s.as_bytes());
    assert_ne!(a.profile_key().public(), s.profile_key().public());
    for bad in ["", "Bad", "a b", "a/b", "é", &"x".repeat(65), "-a"] {
        assert!(s.agent(bad).is_err(), "{bad:?}");
    }
    let _: Meta = meta_for("text", None);
}
