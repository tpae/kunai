//! CARv1 streams (<https://ipld.io/specs/transport/car/carv1/>): a header
//! naming the roots, then blocks, each behind its length and CID. Used to
//! move many blocks in one request, in both directions. The stream proves
//! nothing by itself: [`Decoder`] checks every block against its CID.
//!
//! The decoder is fed bytes and hands out blocks, so it works the same
//! over a blocking reader, an async body or a decompressor.

use crate::cids::{Cid, DAG_CBOR, RAW, check};
use crate::records::to_cbor;
use crate::tree::{ChunkList, PieceList, TreeBlock};
use crate::{Error, MAX_BLOCK, Result};
use serde::{Deserialize, Serialize};

/// The media type of a CAR stream.
pub const MEDIA_TYPE: &str = "application/vnd.ipld.car";

#[derive(Serialize, Deserialize)]
struct Header {
    roots: Option<Vec<Cid>>,
    version: u64,
}

fn put_varint(out: &mut Vec<u8>, mut n: u64) {
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

/// Read a varint: its value and length, or `None` if `b` ends inside it.
fn varint(b: &[u8]) -> Result<Option<(u64, usize)>> {
    let mut n = 0u64;
    for (i, &x) in b.iter().enumerate().take(9) {
        n |= u64::from(x & 0x7f) << (7 * i);
        if x & 0x80 == 0 {
            return Ok(Some((n, i + 1)));
        }
    }
    if b.len() >= 9 { Err(Error::Encoding("car: a length of more than 9 bytes".into())) } else { Ok(None) }
}

/// The header of a stream with these roots.
pub fn header(roots: &[Cid]) -> Vec<u8> {
    let h = to_cbor(&Header { roots: Some(roots.to_vec()), version: 1 });
    let mut out = Vec::with_capacity(h.len() + 4);
    put_varint(&mut out, h.len() as u64);
    out.extend_from_slice(&h);
    out
}

/// Append one block to a stream.
pub fn put_block(out: &mut Vec<u8>, cid: &Cid, bytes: &[u8]) {
    out.extend_from_slice(&frame(cid, bytes.len()));
    out.extend_from_slice(bytes);
}

/// What [`put_block`] writes before the bytes of a block of `size` bytes.
pub fn frame(cid: &Cid, size: usize) -> Vec<u8> {
    let c = cid.to_bytes();
    let mut out = Vec::with_capacity(48);
    put_varint(&mut out, (c.len() + size) as u64);
    out.extend_from_slice(&c);
    out
}

/// The length of [`frame`].
pub fn framing(cid: &Cid, size: usize) -> usize {
    frame(cid, size).len()
}

/// Decodes a stream fed to it in pieces.
pub struct Decoder {
    buf: Vec<u8>,
    at: usize,
    max_header: usize,
    roots: Option<Vec<Cid>>,
}

impl Decoder {
    /// A stream whose header may be at most `max_header` bytes. A block may
    /// be at most [`MAX_BLOCK`] bytes.
    pub fn new(max_header: usize) -> Self {
        Decoder { buf: vec![], at: 0, max_header, roots: None }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        if self.at > 0 {
            self.buf.drain(..self.at);
            self.at = 0;
        }
        self.buf.extend_from_slice(bytes);
    }

    /// The next section, once all of it has arrived.
    fn section(&mut self, max: usize, what: &str) -> Result<Option<&[u8]>> {
        let rest = &self.buf[self.at..];
        let Some((n, k)) = varint(rest)? else { return Ok(None) };
        if n > max as u64 {
            return Err(Error::TooLarge(format!("car: a {what} of {n} bytes")));
        }
        let n = n as usize;
        if rest.len() < k + n {
            return Ok(None);
        }
        let start = self.at + k;
        self.at = start + n;
        Ok(Some(&self.buf[start..start + n]))
    }

    /// The roots, once the header has arrived.
    pub fn roots(&mut self) -> Result<Option<&[Cid]>> {
        if self.roots.is_none() {
            let max = self.max_header;
            let Some(h) = self.section(max, "header")? else { return Ok(None) };
            let h: Header = serde_ipld_dagcbor::from_slice(h).map_err(|e| Error::Encoding(format!("car header: {e}")))?;
            if h.version != 1 {
                return Err(Error::Encoding(format!("car: version {} is not supported", h.version)));
            }
            self.roots = Some(h.roots.unwrap_or_default());
        }
        Ok(self.roots.as_deref())
    }

    /// The next block, once all of it has arrived, checked against its CID.
    pub fn next_block(&mut self) -> Result<Option<(Cid, Vec<u8>)>> {
        if self.roots()?.is_none() {
            return Ok(None);
        }
        // CIDv1 with a sha2-256 multihash: 36 bytes.
        let Some(s) = self.section(MAX_BLOCK + 64, "block")? else { return Ok(None) };
        let mut rest = s;
        let cid = Cid::read_bytes(&mut rest).map_err(|e| Error::Encoding(format!("car: cid: {e}")))?;
        if cid.codec() != RAW && cid.codec() != DAG_CBOR {
            return Err(Error::Encoding(format!("car: {cid}: unsupported codec")));
        }
        if rest.len() > MAX_BLOCK {
            return Err(Error::TooLarge(format!("block {cid}")));
        }
        check(&cid, rest)?;
        Ok(Some((cid, rest.to_vec())))
    }

    /// The stream ended: an error if that was inside a section.
    pub fn finish(&mut self) -> Result<()> {
        if self.roots()?.is_none() || self.at < self.buf.len() {
            return Err(Error::Encoding("car: the stream ended inside a block".into()));
        }
        Ok(())
    }
}

/// What a block of a version's content graph links to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Links {
    /// A file or chunk.
    None,
    Tree(Vec<Cid>),
    Chunks(Vec<Cid>),
}

impl Links {
    pub fn into_vec(self) -> Vec<Cid> {
        match self {
            Links::None => vec![],
            Links::Tree(l) | Links::Chunks(l) => l,
        }
    }
}

/// The links of a block, for walking a graph whose blocks are checked
/// elsewhere: links are in the clear. The
/// encoding is not checked to be canonical, and a dag-cbor block that is
/// neither a tree block nor a chunk list is an error.
pub fn links(cid: &Cid, bytes: &[u8]) -> Result<Links> {
    if cid.codec() == RAW {
        return Ok(Links::None);
    }
    if let Ok(t) = serde_ipld_dagcbor::from_slice::<TreeBlock>(bytes) {
        return Ok(Links::Tree(t.links));
    }
    if let Ok(c) = serde_ipld_dagcbor::from_slice::<ChunkList>(bytes) {
        return Ok(Links::Chunks(c.chunks));
    }
    if let Ok(p) = serde_ipld_dagcbor::from_slice::<PieceList>(bytes) {
        return Ok(Links::Chunks(p.pieces));
    }
    Err(Error::Record(format!("block {cid} is neither a tree block nor a chunk list")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cids::{cbor_cid, raw_cid};

    fn stream(blocks: &[(Cid, Vec<u8>)]) -> Vec<u8> {
        let mut s = header(&[blocks[0].0]);
        for (c, b) in blocks {
            put_block(&mut s, c, b);
        }
        s
    }

    fn decode(s: &[u8], step: usize) -> Result<Vec<(Cid, Vec<u8>)>> {
        let mut d = Decoder::new(1024);
        let mut out = vec![];
        for part in s.chunks(step) {
            d.feed(part);
            while let Some(b) = d.next_block()? {
                out.push(b);
            }
        }
        d.finish()?;
        Ok(out)
    }

    #[test]
    fn round_trip_in_any_pieces() {
        let list = to_cbor(&ChunkList { chunks: vec![raw_cid(b"a")], size: 1 });
        let blocks = vec![(cbor_cid(&list), list), (raw_cid(b"a"), b"a".to_vec()), (raw_cid(b""), vec![]), (raw_cid(&[7; 70_000]), vec![7; 70_000])];
        let s = stream(&blocks);
        for step in [1, 7, 4096, s.len()] {
            assert_eq!(decode(&s, step).unwrap(), blocks);
        }
    }

    /// The example of the CARv1 specification's header: roots then version,
    /// as DAG-CBOR.
    #[test]
    fn header_bytes() {
        let h = header(&[raw_cid(b"x")]);
        assert_eq!(h[0] as usize, h.len() - 1);
        assert_eq!(&h[1..9], b"\xa2\x65roots\x81");
        assert_eq!(&h[h.len() - 9..], b"\x67version\x01");
    }

    #[test]
    fn bad_streams() {
        let good = stream(&[(raw_cid(b"abc"), b"abc".to_vec())]);
        let mut wrong = good.clone();
        *wrong.last_mut().unwrap() ^= 1;
        assert!(matches!(decode(&wrong, 9), Err(Error::Hash(_))));
        assert!(decode(&good[..good.len() - 1], 9).is_err(), "cut short");
        assert!(decode(&[], 9).is_err());
        assert!(decode(&[0xff; 20], 9).is_err());
        let mut big = header(&[raw_cid(b"x")]);
        put_varint(&mut big, 1 << 30);
        assert!(matches!(decode(&big, 9), Err(Error::TooLarge(_))), "refused before it is buffered");
    }
}
