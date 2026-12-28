//! Timestamps: OpenTimestamps proofs of a version record's CID (D364).
//!
//! A proof is a small tree of operations. It begins at the SHA-256 digest in
//! the version's CID and ends in attestations: a calendar's promise, or the
//! height of a Bitcoin block whose Merkle root the operations arrive at. The
//! bytes are those of an `.ots` file as every OpenTimestamps tool reads it;
//! the file it is about is the version's block. What a calendar is asked about
//! is that digest with 16 random bytes behind it, hashed: the bytes are in the
//! proof, so any tool follows it, and the calendar cannot tell the version
//! (D372).
//!
//! A proof comes from whoever uploaded it. It is read with limits on its size,
//! depth and number of operations, and of the operations kunai follows those
//! that calendars use: SHA-256, append and prepend. Nothing here is asked for
//! over a network: callers fetch, and pass in what they got.

use crate::cids::{Cid, sha256};
use crate::util::{get_varint, put_varint};
use std::collections::{BTreeMap, BTreeSet};

/// Largest proof, as a file.
pub const MAX_PROOF: usize = 32 << 10;
/// Largest answer of a calendar.
pub const MAX_ANSWER: usize = 10_000;
/// Operations one after another.
pub const MAX_DEPTH: usize = 256;
/// Operations in all.
pub const MAX_OPS: usize = 2048;
/// Attestations in all.
pub const MAX_ENDS: usize = 32;
/// Largest value on the way, and largest argument of an operation.
const MAX_VALUE: usize = 4096;
const MAX_URL: usize = 1000;

const MAGIC: &[u8] = b"\x00OpenTimestamps\x00\x00Proof\x00\xbf\x89\xe2\xe8\x84\xe8\x92\x94";
const PENDING: [u8; 8] = [0x83, 0xdf, 0xe3, 0x0d, 0x2e, 0xf9, 0x0c, 0x8e];
const BITCOIN: [u8; 8] = [0x05, 0x88, 0x96, 0x0d, 0x73, 0xd7, 0x19, 0x01];

/// The media type of a proof.
pub const MIME: &str = "application/vnd.opentimestamps.v1";

/// The calendars asked when nothing else is set: the public ones.
pub const CALENDARS: &str = "https://alice.btc.calendar.opentimestamps.org,https://bob.btc.calendar.opentimestamps.org,\
https://finney.calendar.eternitywall.com,https://btc.calendar.catallaxy.com";
/// Where block headers are read when nothing else is set.
pub const SOURCES: &str = "https://blockstream.info/api,https://mempool.space/api";

/// Why a proof is refused. Each has a code of its own, which does not change.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProofError {
    #[error("this is no proof that kunai can read: {0}")]
    Invalid(&'static str),
    #[error("this proof is for something else than this version")]
    OtherVersion,
    #[error("the proof names a calendar that is not on the list: {0}")]
    Calendar(String),
    #[error("the proof does not lead to Bitcoin block {0}: the block has another Merkle root")]
    Mismatch(u64),
    #[error("the sources of Bitcoin block headers do not agree about block {height}: {said}")]
    Disagree { height: u64, said: String },
    #[error("fewer than two sources gave the header of Bitcoin block {height}, and one is not believed alone: {said}")]
    Few { height: u64, said: String },
}

impl ProofError {
    pub fn code(&self) -> &'static str {
        match self {
            ProofError::Invalid(_) => "proof_invalid",
            ProofError::OtherVersion => "proof_other_version",
            ProofError::Calendar(_) => "proof_calendar",
            ProofError::Mismatch(_) => "proof_mismatch",
            ProofError::Disagree { .. } => "headers_disagree",
            ProofError::Few { .. } => "headers_missing",
        }
    }
}

type Result<T> = std::result::Result<T, ProofError>;

/// In the order that the format sorts them in.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Op {
    Sha256,
    Append(Vec<u8>),
    Prepend(Vec<u8>),
}

impl Op {
    fn on(&self, m: &[u8]) -> Result<Vec<u8>> {
        let v = match self {
            Op::Sha256 => sha256(m).to_vec(),
            Op::Append(x) => [m, x].concat(),
            Op::Prepend(x) => [x, m].concat(),
        };
        if v.len() > MAX_VALUE { Err(ProofError::Invalid("a value in it is too long")) } else { Ok(v) }
    }
}

/// An attestation: its tag and what it says. `Pending` and `Bitcoin` are
/// understood; others are kept out of what is stored.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct End {
    tag: [u8; 8],
    said: Vec<u8>,
}

impl End {
    fn url(&self) -> Option<&str> {
        let mut at = 0;
        let n = get_varint(&self.said, &mut at).ok().filter(|_| self.tag == PENDING)?;
        let url = self.said.get(at..)?;
        let ok = |b: &u8| b.is_ascii_alphanumeric() || b"-._/:".contains(b);
        if n != url.len() as u64 || url.is_empty() || url.len() > MAX_URL || !url.iter().all(ok) {
            return None;
        }
        std::str::from_utf8(url).ok()
    }
    fn height(&self) -> Option<u64> {
        let mut at = 0;
        let n = get_varint(&self.said, &mut at).ok().filter(|_| self.tag == BITCOIN)?;
        // Below this a lock time is a height; no block will have a higher one.
        (at == self.said.len() && n < 500_000_000).then_some(n)
    }
}

/// A value on the way, what is attested of it, and what follows from it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Node {
    value: Vec<u8>,
    ends: BTreeSet<End>,
    next: BTreeMap<Op, Node>,
}

struct Reader<'a> {
    bytes: &'a [u8],
    ops: usize,
    ends: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Reader { bytes, ops: MAX_OPS, ends: MAX_ENDS }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (a, rest) = self.bytes.split_at_checked(n).ok_or(ProofError::Invalid("it ends too early"))?;
        self.bytes = rest;
        Ok(a)
    }
    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn sized(&mut self, max: usize) -> Result<&'a [u8]> {
        let mut at = 0;
        let n = get_varint(self.bytes, &mut at).map_err(|_| ProofError::Invalid("it ends too early"))?;
        self.take(at)?;
        if n > max as u64 {
            return Err(ProofError::Invalid("a part of it is too long"));
        }
        self.take(n as usize)
    }
    fn node(&mut self, value: Vec<u8>, depth: usize) -> Result<Node> {
        let mut n = Node { value, ends: BTreeSet::new(), next: BTreeMap::new() };
        loop {
            let tag = self.byte()?;
            let more = tag == 0xff;
            let part = if more { self.byte()? } else { tag };
            self.part(&mut n, part, depth)?;
            if !more {
                return Ok(n);
            }
        }
    }
    fn part(&mut self, n: &mut Node, tag: u8, depth: usize) -> Result<()> {
        if tag == 0 {
            self.ends = self.ends.checked_sub(1).ok_or(ProofError::Invalid("it has too many attestations"))?;
            let tag = self.take(8)?.try_into().expect("8 bytes");
            let end = End { tag, said: self.sized(MAX_VALUE * 2)?.to_vec() };
            if (tag == PENDING && end.url().is_none()) || (tag == BITCOIN && end.height().is_none()) {
                return Err(ProofError::Invalid("an attestation in it is not well formed"));
            }
            n.ends.insert(end);
            return Ok(());
        }
        let op = match tag {
            0x08 => Op::Sha256,
            0xf0 | 0xf1 => {
                let x = self.sized(MAX_VALUE)?.to_vec();
                if x.is_empty() {
                    return Err(ProofError::Invalid("an operation in it does nothing"));
                }
                if tag == 0xf0 { Op::Append(x) } else { Op::Prepend(x) }
            }
            _ => return Err(ProofError::Invalid("it has an operation other than SHA-256, append and prepend")),
        };
        self.ops = self.ops.checked_sub(1).ok_or(ProofError::Invalid("it has too many operations"))?;
        if depth == MAX_DEPTH {
            return Err(ProofError::Invalid("it is too deep"));
        }
        let child = self.node(op.on(&n.value)?, depth + 1)?;
        n.put(op, child);
        Ok(())
    }
    fn end<T>(&self, v: T) -> Result<T> {
        if self.bytes.is_empty() { Ok(v) } else { Err(ProofError::Invalid("something follows its end")) }
    }
}

impl Node {
    fn put(&mut self, op: Op, child: Node) {
        match self.next.entry(op) {
            std::collections::btree_map::Entry::Occupied(mut e) => e.get_mut().merge(child),
            std::collections::btree_map::Entry::Vacant(e) => {
                e.insert(child);
            }
        }
    }
    /// Both are about the same value.
    fn merge(&mut self, other: Node) {
        debug_assert_eq!(self.value, other.value);
        self.ends.extend(other.ends);
        for (op, n) in other.next {
            self.put(op, n);
        }
    }
    fn write(&self, out: &mut Vec<u8>) {
        let parts = self.ends.len() + self.next.len();
        let mut i = 0;
        let mut fork = |out: &mut Vec<u8>| {
            i += 1;
            if i < parts {
                out.push(0xff);
            }
        };
        for e in &self.ends {
            fork(out);
            out.push(0);
            out.extend(e.tag);
            put_varint(out, e.said.len() as u64);
            out.extend(&e.said);
        }
        for (op, n) in &self.next {
            fork(out);
            match op {
                Op::Sha256 => out.push(0x08),
                Op::Append(x) | Op::Prepend(x) => {
                    out.push(if matches!(op, Op::Append(_)) { 0xf0 } else { 0xf1 });
                    put_varint(out, x.len() as u64);
                    out.extend(x);
                }
            }
            n.write(out);
        }
    }
    fn each<'a>(&'a self, f: &mut dyn FnMut(&'a Node)) {
        f(self);
        self.next.values().for_each(|n| n.each(f));
    }
    /// Leave out what kunai does not understand; whether anything is left.
    fn tidy(&mut self) -> bool {
        self.ends.retain(|e| e.tag == PENDING || e.tag == BITCOIN);
        self.next.retain(|_, n| n.tidy());
        !self.ends.is_empty() || !self.next.is_empty()
    }
    fn pending(&self) -> Vec<(String, Vec<u8>)> {
        let mut out = vec![];
        self.each(&mut |n| out.extend(n.ends.iter().filter_map(|e| Some((e.url()?.to_string(), n.value.clone())))));
        out
    }
    fn check_calendars(&self, on: &Calendars) -> Result<()> {
        match self.pending().into_iter().find(|(u, _)| on.listed(u).is_none()) {
            Some((u, _)) => Err(ProofError::Calendar(u)),
            None => Ok(()),
        }
    }
    /// Put `more` wherever the value is that it is about.
    fn attach(&mut self, more: &Node) {
        if self.value == more.value {
            self.merge(more.clone());
        } else {
            self.next.values_mut().for_each(|n| n.attach(more));
        }
    }
}

/// What a calendar answered about a value: more of a proof.
#[derive(Clone, Debug)]
pub struct Answer(Node);

impl Answer {
    pub fn decode(value: &[u8], bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_ANSWER {
            return Err(ProofError::Invalid("it is too large"));
        }
        let mut r = Reader::new(bytes);
        let n = r.node(value.to_vec(), 0)?;
        r.end(Answer(n))
    }

    pub fn check_calendars(&self, on: &Calendars) -> Result<()> {
        self.0.check_calendars(on)
    }
}

/// The digest that is stamped for a version: the one in its CID.
pub fn digest_of(version: &Cid) -> Result<[u8; 32]> {
    let h = version.hash();
    if h.code() != 0x12 {
        return Err(ProofError::OtherVersion);
    }
    h.digest().try_into().map_err(|_| ProofError::OtherVersion)
}

/// What calendars are asked about when a version is stamped.
#[derive(Clone, Debug)]
pub struct Asked {
    digest: [u8; 32],
    nonce: [u8; 16],
    value: [u8; 32],
}

impl Asked {
    /// With a random value of its own: no two are alike.
    pub fn new(version: &Cid) -> Result<Self> {
        let (digest, nonce) = (digest_of(version)?, crate::keys::random_bytes());
        Ok(Asked { digest, nonce, value: sha256(&[&digest[..], &nonce].concat()) })
    }
    /// All that a calendar is sent.
    pub fn value(&self) -> &[u8; 32] {
        &self.value
    }
}

/// A proof about one version. What it does not understand is left out when it
/// is read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proof(Node);

impl Proof {
    /// Read a proof that has to be about `version`.
    pub fn decode(version: &Cid, bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_PROOF {
            return Err(ProofError::Invalid("it is too large"));
        }
        let mut r = Reader::new(bytes);
        if r.take(MAGIC.len().min(bytes.len()))? != MAGIC || r.byte()? != 1 {
            return Err(ProofError::Invalid("it does not begin as an OpenTimestamps proof"));
        }
        // Another hash of the version's block would be true and is not what a CID has.
        if r.byte()? != 0x08 {
            return Err(ProofError::OtherVersion);
        }
        let digest = r.take(32)?;
        if digest != digest_of(version)? {
            return Err(ProofError::OtherVersion);
        }
        let mut n = r.node(digest.to_vec(), 0)?;
        r.end(())?;
        if !n.tidy() {
            return Err(ProofError::Invalid("it has no attestation by a calendar or by Bitcoin"));
        }
        Ok(Proof(n))
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = [MAGIC, &[1, 0x08], &self.0.value].concat();
        self.0.write(&mut out);
        out
    }

    /// What a calendar said to a question about a version.
    pub fn begin(asked: &Asked, a: Answer) -> Result<Self> {
        let Answer(mut n) = a;
        if n.value != asked.value {
            return Err(ProofError::OtherVersion);
        }
        if !n.tidy() {
            return Err(ProofError::Invalid("the calendar attests to nothing"));
        }
        let of = |value: Vec<u8>, op, n| Node { value, ends: BTreeSet::new(), next: [(op, n)].into() };
        let hashed = of([&asked.digest[..], &asked.nonce].concat(), Op::Sha256, n);
        Ok(Proof(of(asked.digest.to_vec(), Op::Append(asked.nonce.to_vec()), hashed)))
    }

    /// What another calendar said, about the version or a value in the proof.
    /// Left out if the proof would be over a limit with it.
    pub fn add(&mut self, mut a: Answer) {
        if a.0.tidy() {
            let before = self.0.clone();
            self.0.attach(&a.0);
            if self.within_limits().is_err() {
                self.0 = before;
            }
        }
    }

    /// Whether it would be read again.
    fn within_limits(&self) -> Result<()> {
        let v = self.encode();
        if v.len() > MAX_PROOF {
            return Err(ProofError::Invalid("it is too large"));
        }
        Reader::new(&v[MAGIC.len() + 34..]).node(self.0.value.clone(), 0).map(|_| ())
    }

    /// Both proofs in one.
    pub fn join(&mut self, other: Proof) -> Result<()> {
        if self.0.value != other.0.value {
            return Err(ProofError::OtherVersion);
        }
        self.0.merge(other.0);
        self.within_limits()
    }

    /// One proof of what several calendars gave, and which gave none and why.
    pub fn gather<C, E>(said: impl IntoIterator<Item = (C, std::result::Result<Proof, E>)>) -> Result<(Option<Proof>, Vec<(C, E)>)> {
        let (mut proof, mut failed): (Option<Proof>, _) = (None, vec![]);
        for (c, r) in said {
            match (r, &mut proof) {
                (Ok(p), None) => proof = Some(p),
                (Ok(p), Some(all)) => all.join(p)?,
                (Err(e), _) => failed.push((c, e)),
            }
        }
        Ok((proof, failed))
    }

    /// The calendars it names, each with the value to ask it about.
    pub fn pending(&self) -> Vec<(String, Vec<u8>)> {
        self.0.pending()
    }

    /// The calendars it names, each once.
    pub fn calendars(&self) -> Vec<String> {
        self.pending().into_iter().map(|(u, _)| u).collect::<BTreeSet<_>>().into_iter().collect()
    }

    /// The Bitcoin blocks it names, the lowest first, each with the Merkle
    /// root that the block has to have.
    pub fn blocks(&self) -> Vec<(u64, Vec<u8>)> {
        let mut out = vec![];
        self.0.each(&mut |n| out.extend(n.ends.iter().filter_map(|e| Some((e.height()?, n.value.clone())))));
        out.sort();
        out
    }

    /// Refuse a proof that names a calendar that is not on the list.
    pub fn check_calendars(&self, on: &Calendars) -> Result<()> {
        self.0.check_calendars(on)
    }

    /// What it shows by the lowest block it names, with that block's header
    /// from `header`. `None`: it is pending.
    pub fn check(&self, header: impl FnOnce(u64) -> Result<Header>) -> Result<Option<Existed>> {
        let all = self.blocks();
        let Some((height, _)) = all.first() else { return Ok(None) };
        let h = header(*height)?;
        // Two calendars may have led to one block: either way will do.
        let shown = all.iter().take_while(|b| b.0 == *height).any(|(_, root)| *root == h.root);
        if shown { Ok(Some(Existed { block: *height, time: h.time.into() })) } else { Err(ProofError::Mismatch(*height)) }
    }
}

/// The version existed by this block, at the time that the block has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Existed {
    pub block: u64,
    /// Unix seconds.
    pub time: u64,
}

/// A Bitcoin block header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub hash: [u8; 32],
    pub root: [u8; 32],
    pub time: u32,
}

impl Header {
    /// From the hash and the header that a source gave, both as hex. The
    /// header has to have that hash.
    pub fn parse(hash: &str, header: &str) -> std::result::Result<Self, &'static str> {
        let raw: [u8; 80] = unhex(header.trim()).ok_or("no header")?;
        let h = sha256(&sha256(&raw));
        let mut said: [u8; 32] = unhex(hash.trim()).ok_or("no block hash")?;
        said.reverse();
        if said != h {
            return Err("a header with another hash");
        }
        Ok(Header { hash: h, root: raw[36..68].try_into().expect("32 bytes"), time: u32::from_le_bytes(raw[68..72].try_into().expect("4 bytes")) })
    }

    /// The hash as people write it.
    pub fn hash_text(&self) -> String {
        self.hash.iter().rev().map(|b| format!("{b:02x}")).collect()
    }
}

fn unhex<const N: usize>(s: &str) -> Option<[u8; N]> {
    let b = s.as_bytes();
    if b.len() != N * 2 || !b.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let mut out = [0; N];
    for (o, p) in out.iter_mut().zip(b.chunks(2)) {
        *o = u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok()?;
    }
    Some(out)
}

/// The header that all sources that answered agree on, of which there have
/// to be two. `said`: a source's name with what it gave.
pub fn agreed(height: u64, said: &[(String, std::result::Result<Header, String>)]) -> Result<Header> {
    let given: Vec<(&String, &Header)> = said.iter().filter_map(|(n, r)| Some((n, r.as_ref().ok()?))).collect();
    let Some(((_, first), rest)) = given.split_first() else {
        return Err(ProofError::Few { height, said: tell(said) });
    };
    if rest.iter().any(|(_, h)| h != first) {
        return Err(ProofError::Disagree { height, said: tell(said) });
    }
    if rest.is_empty() { Err(ProofError::Few { height, said: tell(said) }) } else { Ok(**first) }
}

fn tell(said: &[(String, std::result::Result<Header, String>)]) -> String {
    said.iter()
        .map(|(n, r)| match r {
            Ok(h) => format!("{n} says {}", h.hash_text()),
            Err(e) => format!("{n}: {e}"),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Addresses of servers from a setting: https, or this machine, with commas
/// between them. No two are on one host.
fn addresses(list: &str) -> std::result::Result<Vec<String>, String> {
    let mut out: Vec<String> = vec![];
    let mut hosts = BTreeSet::new();
    for u in list.split(',').map(|u| u.trim().trim_end_matches('/')).filter(|u| !u.is_empty()) {
        let rest = match u.split_once("://") {
            Some(("https", r)) => r,
            Some(("http", r)) if crate::links::loopback(r.split('/').next().unwrap_or_default()) => r,
            _ => return Err(format!("{u:?} is not an address like https://calendar.example")),
        };
        let host = rest.split('/').next().unwrap_or_default().to_ascii_lowercase();
        if host.is_empty() || rest.contains(['@', '?', '#', '\\']) || rest.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(format!("{u:?} is not an address like https://calendar.example"));
        }
        if !hosts.insert(host) {
            return Err(format!("{u:?} is on the same host as another one"));
        }
        out.push(u.to_string());
    }
    Ok(out)
}

/// The calendars that may be asked: these and no others, whatever a proof says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Calendars(Vec<String>);

impl Calendars {
    /// From a setting: `off`, or two addresses or more.
    pub fn parse(list: &str) -> std::result::Result<Self, String> {
        if list.trim() == "off" {
            return Ok(Calendars(vec![]));
        }
        let c = addresses(list)?;
        if c.len() < 2 { Err("name two calendars or more, with a comma between them, or off".into()) } else { Ok(Calendars(c)) }
    }
    pub fn off(&self) -> bool {
        self.0.is_empty()
    }
    pub fn list(&self) -> &[String] {
        &self.0
    }
    /// The calendar on the list that a proof names: ask at this address, and
    /// not at the one in the proof.
    pub fn listed(&self, url: &str) -> Option<&str> {
        self.0.iter().find(|c| *c == url.trim_end_matches('/')).map(String::as_str)
    }
}

/// The host in an address, to name a server by.
pub fn host_of(url: &str) -> &str {
    url.split_once("://").map_or(url, |x| x.1).split('/').next().unwrap_or_default()
}

/// Explorers with the API that Esplora has, from a setting. How many are
/// needed depends on whether there is a node too.
pub fn sources(list: &str, node: bool) -> std::result::Result<Vec<String>, String> {
    let s = addresses(list)?;
    if s.len() + usize::from(node) < 2 { Err("name two sources of Bitcoin block headers or more: one is not believed alone".into()) } else { Ok(s) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_is_two_hosts_or_more() {
        assert_eq!(Calendars::parse(CALENDARS).unwrap().list().len(), 4);
        assert!(Calendars::parse("off").unwrap().off());
        let c = Calendars::parse("https://a.example/, http://127.0.0.1:9/x").unwrap();
        let has = |u| c.listed(u).is_some();
        assert!(has("https://a.example") && has("https://a.example/") && has("http://127.0.0.1:9/x"));
        assert!(!has("https://a.example/x") && !has("https://a.example.evil") && !has("http://a.example"));
        for bad in
            ["", "https://a.example", "https://a.example,https://a.example/2", "http://a.example,https://b.example", "https://u@a.example,https://b.example"]
        {
            assert!(Calendars::parse(bad).is_err(), "{bad}");
        }
        assert!(sources(SOURCES, false).is_ok() && sources("https://a.example", false).is_err() && sources("https://a.example", true).is_ok());
    }
}
