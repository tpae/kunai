//! Sealed blocks on their way to `POST /api/v1/stage/car`: packed into
//! signed CAR streams, and forgotten once the page says a stream arrived.

use kunai_core::build;
use kunai_core::cids::Cid;
use kunai_core::keys::PinKey;
use kunai_core::keys::Seed;
use kunai_core::tree::Block;
use kunai_core::{Error, Result};
use std::collections::{BTreeMap, BTreeSet};

/// Blocks in one stream. The instance takes up to 10,000.
const STREAM_BLOCKS: usize = 2_000;

/// A stream on its way: kept until the page says it arrived.
struct Stream {
    cids: Vec<Cid>,
    blocks: Vec<Block>,
}

pub struct Outbox {
    key: PinKey,
    waiting: Vec<Block>,
    waiting_bytes: usize,
    known: BTreeSet<Cid>,
    streams: BTreeMap<u32, Stream>,
    next: u32,
}

impl Outbox {
    pub fn new(seed: &Seed, index: u64) -> Self {
        Outbox { key: seed.pin_key(index), waiting: vec![], waiting_bytes: 0, known: Default::default(), streams: Default::default(), next: 0 }
    }

    pub fn push(&mut self, (c, b): Block) {
        // The same bytes twice under one key are one block.
        if self.known.insert(c) {
            self.waiting_bytes += b.len();
            self.waiting.push((c, b));
        }
    }

    pub fn waiting(&self) -> (usize, usize) {
        (self.waiting.len(), self.waiting_bytes)
    }

    /// Close a stream of the blocks waiting, at most `max` bytes of them
    /// (always one block). `None` when none wait.
    pub fn pack(&mut self, max: usize) -> Option<(u32, usize)> {
        let mut size = 0;
        let mut n = 0;
        for (_, b) in self.waiting.iter().take(STREAM_BLOCKS) {
            if n > 0 && size + b.len() > max {
                break;
            }
            size += b.len();
            n += 1;
        }
        if n == 0 {
            return None;
        }
        let blocks: Vec<Block> = self.waiting.drain(..n).collect();
        self.waiting_bytes -= size;
        let id = self.next;
        self.next += 1;
        self.streams.insert(id, Stream { cids: blocks.iter().map(|b| b.0).collect(), blocks });
        Some((id, size))
    }

    fn stream(&self, id: u32) -> Result<&Stream> {
        self.streams.get(&id).ok_or_else(|| Error::Invalid(format!("no stream {id}")))
    }

    /// The signed command that goes in the stream's header.
    pub fn command(&self, id: u32, instance: &str, now: u64) -> Result<String> {
        let target = kunai_core::wire::batch_target(&self.stream(id)?.cids);
        let cmd = build::sign_command(&self.key, instance, "stage", Some(target), now)?;
        Ok(kunai_core::util::b64url(&kunai_core::records::to_cbor(&cmd)))
    }

    /// The stream itself.
    pub fn body(&self, id: u32) -> Result<Vec<u8>> {
        let s = self.stream(id)?;
        let mut out = kunai_core::car::header(&s.cids);
        out.reserve(s.blocks.iter().map(|b| b.1.len() + 48).sum());
        for (c, b) in &s.blocks {
            kunai_core::car::put_block(&mut out, c, b);
        }
        Ok(out)
    }

    /// The stream arrived: forget its blocks.
    pub fn arrived(&mut self, id: u32) {
        self.streams.remove(&id);
    }
}
