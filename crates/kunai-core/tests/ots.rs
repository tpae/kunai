//! Timestamps: real proofs against real block headers, and what is refused.
//! tests/fixtures/ots/README.md says where the files are from.

use kunai_core::cids::{Cid, cid_of, sha256};
use kunai_core::ots::{Answer, Asked, Calendars, Header, MAX_DEPTH, MAX_PROOF, Proof, ProofError, agreed, digest_of};

fn file(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/ots/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// The CID that a file's digest has; a version's is made the same way.
fn cid(digest: &[u8]) -> Cid {
    let any = cid_of(0x71, b"");
    let mut b = any.to_bytes();
    let n = b.len() - 32;
    b[n..].copy_from_slice(digest);
    Cid::try_from(&b[..]).unwrap()
}

/// About what a file says it is about.
fn read(b: &[u8]) -> Result<Proof, ProofError> {
    Proof::decode(&cid(&b[33..65]), b)
}

fn header(height: u64) -> Header {
    let all = String::from_utf8(file("headers.txt")).unwrap();
    let l = all.lines().find(|l| l.starts_with(&height.to_string())).unwrap();
    let f: Vec<&str> = l.split(' ').collect();
    Header::parse(f[1], f[2]).unwrap()
}

/// The first proof of a kunai version that was seen to complete, made by four
/// public calendars (scripts/real-timestamp.sh).
#[test]
fn a_real_proof_of_a_version_leads_to_a_real_block() {
    let (record, b) = (file("kunai-2026-12-28.record"), file("kunai-2026-12-28.ots"));
    let version = cid_of(0x71, &record);
    assert_eq!(version.to_string(), "bafyreibahiptfzlyig62qohy5cotpza3i2byvtju5horza7qd6ncotyfwq");
    kunai_core::verify::verify_version_any(&version, &record).unwrap();
    let p = Proof::decode(&version, &b).unwrap();
    let e = p.check(|h| Ok(header(h))).unwrap().unwrap();
    assert_eq!((e.block, e.time), (982_043, 1_798_481_019));
    assert!(p.check(|_| Ok(header(523_364))).is_err(), "another block's header");
}

#[test]
fn a_real_proof_leads_to_a_real_block() {
    let b = file("osdsp.txt.ots");
    let p = read(&b).unwrap();
    assert_eq!(p.encode(), b, "written as it was read");
    let e = p.check(|h| Ok(header(h))).unwrap().unwrap();
    assert_eq!((e.block, e.time), (523_364, 1_526_719_849));
    assert_eq!(header(523_364).hash_text(), "0000000000000000000f49c7974b6428fda85bf90c481bca914dc1a9adebe764");
    // It names the four calendars that were asked. All are on the list there is.
    let mut c: Vec<String> = p.pending().into_iter().map(|x| x.0).collect();
    c.sort();
    assert_eq!(c.len(), 4);
    p.check_calendars(&Calendars::parse(kunai_core::ots::CALENDARS).unwrap()).unwrap();
    // Another block is not it.
    assert_eq!(p.check(|_| Ok(header(466_906))), Err(ProofError::Mismatch(523_364)));
}

/// A calendar's part of a proof, about a value that is no digest of ours.
#[test]
fn another_real_one_as_a_calendar_gives_it() {
    let b = file("a_or_b.sha1.ots");
    let (value, rest) = (&b[33..53], &b[53..]);
    assert_eq!((rest[0], rest[1], rest[18]), (0xf0, 16, 0x08), "a nonce, then a digest");
    // The same bytes behind the head of a proof about that digest.
    let digest = sha256(&[value, &rest[2..18]].concat());
    let p = Proof::decode(&cid(&digest), &[&head(&digest)[..], &rest[19..]].concat()).unwrap();
    let e = p.check(|h| Ok(header(h))).unwrap().unwrap();
    assert_eq!((e.block, e.time), (466_906, 1_495_071_945));
}

#[test]
fn a_pending_proof_shows_nothing_yet() {
    let p = read(&file("incomplete.txt.ots")).unwrap();
    assert_eq!(p.check(|_| panic!("no header is needed")), Ok(None));
    let (url, value) = &p.pending()[0];
    assert_eq!(url, "https://alice.btc.calendar.opentimestamps.org");
    assert_eq!(value.len(), 44);
}

#[test]
fn what_is_refused_and_with_which_code() {
    let b = file("osdsp.txt.ots");
    let code = |r: Result<Proof, ProofError>| r.unwrap_err().code();
    assert_eq!(code(Proof::decode(&cid(&[7; 32]), &b)), "proof_other_version");
    assert_eq!(code(read(&file("a_or_b.sha1.ots"))), "proof_other_version", "it is about a SHA-1 digest");
    for n in 0..b.len() {
        let e = Proof::decode(&cid(&b[33..65]), &b[..n]).unwrap_err();
        assert_eq!(e.code(), "proof_invalid", "cut at {n}: {e}");
    }
    assert_eq!(code(read(&[&b[..], b"x"].concat())), "proof_invalid");
    // Operations that calendars do not use, and another chain's.
    for f in ["hello-world.txt.ots", "bad-stamp.txt.ots", "different-blockchains.txt.ots"] {
        assert_eq!(read(&file(f)), Err(ProofError::Invalid("it has an operation other than SHA-256, append and prepend")), "{f}");
    }
    // A calendar that is not on the list.
    let p = read(&file("two-calendars.txt.ots")).unwrap();
    let only = |l: &str| p.check_calendars(&Calendars::parse(l).unwrap());
    only("https://alice.btc.calendar.opentimestamps.org,https://bob.btc.calendar.opentimestamps.org").unwrap();
    let e = only("https://alice.btc.calendar.opentimestamps.org,https://b.example").unwrap_err();
    assert_eq!((e.code(), e), ("proof_calendar", ProofError::Calendar("https://bob.btc.calendar.opentimestamps.org".into())));
    // One that kunai does not know is left out.
    assert_eq!(read(&file("known-and-unknown-notary.txt.ots")).unwrap().pending().len(), 1);
}

/// The head of a proof about `digest`, to put anything behind.
fn head(digest: &[u8; 32]) -> Vec<u8> {
    [&file("osdsp.txt.ots")[..33], digest].concat()
}

const PENDING: &[u8] = b"\x00\x83\xdf\xe3\x0d\x2e\xf9\x0c\x8e\x0d\x0chttps://a.bc";

#[test]
fn a_proof_has_limits() {
    let d = [1; 32];
    let of = |tail: Vec<u8>| Proof::decode(&cid(&d), &[head(&d), tail].concat());
    of(PENDING.to_vec()).unwrap();
    of([vec![0x08; MAX_DEPTH], PENDING.to_vec()].concat()).unwrap();
    assert_eq!(of([vec![0x08; MAX_DEPTH + 1], PENDING.to_vec()].concat()), Err(ProofError::Invalid("it is too deep")));
    assert_eq!(of(vec![0x08; MAX_PROOF]), Err(ProofError::Invalid("it is too large")));
    assert_eq!(of(vec![0xff; 20_000]), Err(ProofError::Invalid("it has an operation other than SHA-256, append and prepend")));
    let end = |i: u8| [&b"\x00\x05\x88\x96\x0d\x73\xd7\x19\x01\x01"[..], &[i]].concat();
    let many: Vec<u8> = (0..33).flat_map(|i| [vec![0xff], end(i)].concat()).chain(end(99)).collect();
    assert_eq!(of(many), Err(ProofError::Invalid("it has too many attestations")));
    let wide: Vec<u8> = (0..2100u16).flat_map(|i| [&[0xff, 0xf0, 2][..], &i.to_be_bytes(), &[0x08; 1]].concat()).collect();
    assert!(of(wide).is_err());
    // A value that doubles again and again.
    let grow = [&[0xf0, 0x80, 0x20][..], &[0; 4096]].concat();
    assert_eq!(of([grow, PENDING.to_vec()].concat()), Err(ProofError::Invalid("a value in it is too long")));
    for bad in [&b"\x00\x83\xdf\xe3\x0d\x2e\xf9\x0c\x8e\x05\x04a b?"[..], b"\x00\x05\x88\x96\x0d\x73\xd7\x19\x01\x02\x01\x01", b"\xf0\x00", b""] {
        assert_eq!(of(bad.to_vec()).unwrap_err().code(), "proof_invalid");
    }
}

/// A pending proof is completed by what the calendar says of the value that
/// it promised for.
#[test]
fn a_proof_is_begun_joined_and_completed() {
    let v = cid_of(0x71, b"a version");
    let d = digest_of(&v).unwrap();
    let ask = Asked::new(&v).unwrap();
    let of = |ask: &Asked, mark: &[u8]| Proof::begin(ask, Answer::decode(ask.value(), &[b"\xf1\x01", mark, b"\x08", PENDING].concat()).unwrap()).unwrap();
    let mut p = of(&ask, b"N");
    // It is about the version, and reads so again.
    assert_eq!(p.encode()[..65], head(&d));
    assert_eq!(Proof::decode(&v, &p.encode()).unwrap(), p);
    let mine = p.clone();
    p.join(of(&ask, b"M")).unwrap();
    assert_eq!(p.pending().len(), 2);
    p.join(mine).unwrap();
    assert_eq!(p.pending().len(), 2, "the same twice is one");
    let (_, value) = p.pending().remove(0);
    let done = Answer::decode(&value, b"\xf0\x01x\x08\x00\x05\x88\x96\x0d\x73\xd7\x19\x01\x03\xe9\xfa\x37").unwrap();
    p.add(done.clone());
    let root = sha256(&[&value[..], b"x"].concat());
    assert_eq!(p.blocks(), [(916_841, root.to_vec())]);
    let again = Proof::decode(&v, &p.encode()).unwrap();
    assert_eq!(again, p);
    // What is about nothing in it changes nothing.
    p.add(Answer::decode(b"else", PENDING).unwrap());
    assert_eq!(again, p);
    let h = Header { hash: [0; 32], root, time: 5 };
    assert_eq!(p.check(|n| Ok(Header { time: n as u32, ..h })).unwrap().unwrap().time, 916_841);
}

/// What a calendar is sent does not say which version is stamped, and any tool
/// that has the proof follows it from the version's digest.
#[test]
fn what_is_asked_hides_the_version() {
    let v = cid_of(0x71, b"a version");
    let d = digest_of(&v).unwrap();
    let (a, b) = (Asked::new(&v).unwrap(), Asked::new(&v).unwrap());
    assert!(a.value() != &d && b.value() != &d && a.value() != b.value());
    let p = Proof::begin(&a, Answer::decode(a.value(), PENDING).unwrap()).unwrap().encode();
    // Digest, append 16 bytes, SHA-256: what an OpenTimestamps client writes.
    assert_eq!((&p[33..65], p[65], p[66], p[83]), (&d[..], 0xf0, 16, 0x08));
    assert_eq!(&sha256(&[&d[..], &p[67..83]].concat()), a.value());
    // An answer to one question is none to the other.
    assert_eq!(Proof::begin(&b, Answer::decode(a.value(), PENDING).unwrap()), Err(ProofError::OtherVersion));
}

#[test]
fn two_sources_have_to_agree() {
    let (a, b) = (header(523_364), header(466_906));
    let say = |l: &[Result<Header, &str>]| agreed(523_364, &l.iter().enumerate().map(|(i, r)| (format!("s{i}"), r.map_err(String::from))).collect::<Vec<_>>());
    assert_eq!(say(&[Ok(a), Ok(a)]), Ok(a));
    assert_eq!(say(&[Err("down"), Ok(a), Ok(a)]), Ok(a));
    for (l, code) in [
        (&[Ok(a), Ok(b)][..], "headers_disagree"),
        (&[Ok(a), Ok(a), Ok(b)], "headers_disagree"),
        (&[Ok(a), Err("down")], "headers_missing"),
        (&[], "headers_missing"),
    ] {
        assert_eq!(say(l).unwrap_err().code(), code);
    }
    let text = say(&[Ok(a), Err("down")]).unwrap_err().to_string();
    assert!(text.contains("s1: down") && text.contains("block 523364"), "{text}");
    // A source cannot give one block's hash with another's header.
    let all = String::from_utf8(file("headers.txt")).unwrap();
    let f: Vec<Vec<&str>> = all.lines().map(|l| l.split(' ').collect()).collect();
    assert_eq!(Header::parse(f[0][1], f[1][2]), Err("a header with another hash"));
    assert!(Header::parse("", "").is_err() && Header::parse(f[0][1], &f[0][2][..158]).is_err());
}
