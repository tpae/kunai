//! Reading blocks from the block address (docs/architecture.md, "Direct reads"): the server
//! itself, or wherever its store is public. The address needs no trust:
//! whatever it answers is checked against the hash that was asked for.
//!
//! [`BlockAddress`] fetches one block. [`Ahead`] fetches many at once, in the
//! order a reader will want them, and holds a bounded number.

use crate::car::{self, Job, Spool, Transfer};
use crate::pace::Patience;
use anyhow::{Context, Result, anyhow, bail};
use kunai_core::MAX_BLOCK;
use kunai_core::cids::{self, Cid, DAG_CBOR};
use reqwest::blocking::{Client, Response};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

/// Block requests at once: 18 MiB of a large file, whose pieces are 768 KiB on
/// average, which is what 16 pieces of a whole MiB were.
pub const PARALLEL: usize = 24;
/// Blocks asked for in one request, where the server takes many.
const MANY: usize = 128;
/// What such an answer holds at most: 4 MiB, and one block whatever its size.
const MANY_BYTES: u64 = 5 << 20;
/// A block up to this size may share an object of the store with others, and
/// is then the server's to give. Larger ones never pass through it.
const SHARED: u64 = 64 << 10;
/// Bytes of blocks [`Ahead`] holds or has on the way, at most.
const WINDOW: u64 = 48 << 20;
/// Bytes of tree blocks and chunk lists it keeps after they were read:
/// readers come back to those.
const KEPT: usize = 32 << 20;
/// A version larger than this is not read as one stream, which would keep
/// all of it on disk a second time.
pub const STREAM_MAX: u64 = 2 << 30;

/// What an instance's answers say about where its blocks are.
const HEADER: &str = "kunai-blocks";

/// A block, or why there is none.
#[derive(Debug)]
pub enum Got {
    Bytes(Vec<u8>),
    /// 404, everywhere it can be.
    Missing,
    /// 410: its author removed it.
    Gone,
}

/// Where an instance's blocks are read.
#[derive(Clone)]
pub struct BlockAddress(Arc<Address>);

struct Address {
    server: String,
    http: Client,
    at: Mutex<Option<String>>,
}

impl BlockAddress {
    pub fn new(server: &str, http: Client) -> Self {
        BlockAddress(Arc::new(Address { server: server.trim_end_matches('/').into(), http, at: Mutex::new(None) }))
    }

    /// Learn the address from an answer of the instance's API. Used only if
    /// it is https, or if the instance itself is not.
    pub fn heard(&self, r: &Response) {
        let Some(a) = r.headers().get(HEADER).and_then(|v| v.to_str().ok()) else { return };
        let a = a.trim_end_matches('/');
        let ok = a.starts_with("https://") || (a.starts_with("http://") && self.0.server.starts_with("http://"));
        if ok && !a.contains(['?', '#', '@']) {
            *self.0.at.lock().unwrap() = Some(a.to_string());
        }
    }

    /// Whether blocks are read somewhere else than the server.
    pub fn elsewhere(&self) -> bool {
        self.0.at.lock().unwrap().as_ref().is_some_and(|a| *a != self.0.server)
    }

    /// Where blocks are read.
    pub fn at(&self) -> String {
        self.0.at.lock().unwrap().clone().unwrap_or_else(|| self.0.server.clone())
    }

    /// Some of these blocks, asked for in one request: as many as came, each
    /// checked against its hash. None where another address than the server's
    /// has the blocks, or from a server that does not know this. What did not
    /// come is asked for again, or on its own, which says why.
    pub fn many(&self, cids: &[Cid]) -> Vec<(Cid, Vec<u8>)> {
        if self.elsewhere() || cids.len() < 2 || matches!(car::transfer(), Ok(Transfer::PerBlock)) {
            return vec![];
        }
        let url = format!("{}/api/v1/blocks", self.0.server);
        let body = serde_json::json!({ "cids": cids.iter().map(Cid::to_string).collect::<Vec<_>>() });
        let sent = Patience { retries: 2, ..Patience::cli() }.send(&mut || Ok(self.0.http.post(&url).json(&body)));
        let Some(r) = sent.ok().filter(|r| r.status().is_success()) else { return vec![] };
        let mut b = vec![];
        // One that breaks off still brought what came before.
        let _ = r.take(2 * MANY_BYTES).read_to_end(&mut b);
        let (mut car, mut out) = (kunai_core::car::Decoder::new(1024), vec![]);
        car.feed(&b);
        while let Ok(Some((c, b))) = car.next_block() {
            if cids.contains(&c) {
                out.push((c, b));
            }
        }
        out
    }

    /// One block, checked against its hash.
    pub fn get(&self, cid: &Cid) -> Result<Got> {
        let at = self.at();
        let url = format!("{at}/ipfs/{cid}");
        let (got, mut status) = fetch(&self.0.http, &url, cid)?;
        if let Some(b) = got {
            return Ok(Got::Bytes(b));
        }
        if at != self.0.server && matches!(status, 403 | 404) {
            // Small blocks share an object, which a plain store cannot look
            // into, and it cannot say why a block is gone. The server can.
            let there = format!("{}/ipfs/{cid}", self.0.server);
            let r = Patience { retries: 2, ..Patience::cli() }.send(&mut || Ok(self.0.http.head(&there))).with_context(|| format!("HEAD {there}"))?;
            if r.status().is_success() {
                // By the header: a HEAD has no body to measure.
                let size: Option<u64> = r.headers().get("content-length").and_then(|v| v.to_str().ok()?.parse().ok());
                if size.is_none_or(|n| n > SHARED) {
                    bail!("GET {url}: {status}, although the instance has this block; try again in a few minutes");
                }
                if let (Some(b), _) = fetch(&self.0.http, &there, cid)? {
                    return Ok(Got::Bytes(b));
                }
            }
            status = r.status().as_u16();
        }
        match status {
            404 => Ok(Got::Missing),
            410 => Ok(Got::Gone),
            451 => bail!("GET {url}: 451: unavailable for legal reasons: the operator of this instance denied it"),
            s => bail!("GET {url}: {s}"),
        }
    }
}

/// GET one block, trying connection errors, short bodies and 5xx answers
/// again. A body that does not match the hash is an error at once.
fn fetch(http: &Client, url: &str, cid: &Cid) -> Result<(Option<Vec<u8>>, u16)> {
    let mut pause = Duration::from_millis(100);
    let patience = Patience { retries: 4, ..Patience::cli() };
    for attempt in 1.. {
        let failed = match patience.send(&mut || Ok(http.get(url))) {
            Err(e) => return Err(e.context(format!("GET {url}"))),
            Ok(r) if r.status().as_u16() == 200 => {
                // Read piece by piece, so that the time limit is for each
                // piece and not for the block, and no more than a block.
                let mut b = Vec::with_capacity(r.content_length().unwrap_or(0).min(MAX_BLOCK as u64) as usize);
                match r.take(MAX_BLOCK as u64 + 1).read_to_end(&mut b) {
                    Ok(_) => {
                        cids::check(cid, &b).with_context(|| format!("GET {url}: the answer does not match the hash {cid}"))?;
                        return Ok((Some(b), 200));
                    }
                    Err(e) => e,
                }
            }
            Ok(r) => return Ok((None, r.status().as_u16())),
        };
        if attempt == 5 {
            return Err(anyhow!(failed).context(format!("GET {url}")));
        }
        std::thread::sleep(pause);
        pause *= 3;
    }
    unreachable!()
}

type One = dyn Fn(&Cid) -> Result<Vec<u8>> + Send + Sync;
type Many = dyn Fn(&[Cid]) -> Vec<(Cid, Vec<u8>)> + Send + Sync;

/// How [`Ahead`] gets blocks.
#[derive(Clone)]
pub struct Get {
    one: Arc<One>,
    many: Option<Arc<Many>>,
}

impl Get {
    pub fn new(one: impl Fn(&Cid) -> Result<Vec<u8>> + Send + Sync + 'static) -> Self {
        Get { one: Arc::new(one), many: None }
    }
    /// With a way to get several at once, which may bring any part of them.
    pub fn with(self, many: impl Fn(&[Cid]) -> Vec<(Cid, Vec<u8>)> + Send + Sync + 'static) -> Self {
        Get { many: Some(Arc::new(many)), ..self }
    }
    pub fn one(&self, cid: &Cid) -> Result<Vec<u8>> {
        (self.one)(cid)
    }

    /// All of these, an error if one cannot be had.
    pub fn all(&self, cids: &[Cid]) -> Result<HashMap<Cid, Vec<u8>>> {
        let (mut out, mut want) = (HashMap::new(), cids.to_vec());
        if let Some(many) = &self.many {
            while want.len() > 1 {
                let parts: Vec<&[Cid]> = want.chunks(MANY).collect();
                let got: Vec<_> = crate::par::map(&parts, |p| many(p)).into_iter().flatten().collect();
                if got.is_empty() {
                    break;
                }
                out.extend(got);
                want.retain(|c| !out.contains_key(c));
            }
        }
        for (c, b) in want.iter().zip(crate::par::map(&want, |c| self.one(c))) {
            out.insert(*c, b?);
        }
        Ok(out)
    }
}

/// Place of a block in the order it will be read: its position under its
/// parent, after its parent's place.
type Place = Vec<u32>;

enum Slot {
    /// On its way; the number of times it is still wanted.
    Coming(u32),
    Here(Vec<u8>, u32),
    Failed(String),
}

struct Entry {
    slot: Slot,
    /// The last place it is wanted at, of those that were reached.
    place: Place,
}

#[derive(Default)]
struct State {
    /// Not asked for yet, in reading order.
    todo: BTreeMap<Place, Cid>,
    slots: HashMap<Cid, Entry>,
    /// How far the reader is. What lies before it is not wanted any more.
    read: Place,
    /// Bytes in `slots`, with a whole block for each on its way.
    held: u64,
    kept: VecDeque<(Cid, Vec<u8>)>,
    kept_bytes: usize,
    running: usize,
    stop: bool,
    /// Asking for many at once brought little: large blocks, or a server
    /// that does not know it.
    singly: bool,
    /// Blocks and bytes fetched.
    blocks: usize,
    bytes: u64,
}

impl State {
    fn room(&self) -> bool {
        self.room_for(MAX_BLOCK as u64)
    }

    fn room_for(&self, bytes: u64) -> bool {
        self.held + bytes <= WINDOW && self.slots.len() < 4096
    }

    /// The next block to ask for that is not here or on its way.
    fn next(&mut self) -> Option<(Place, Cid)> {
        while let Some((place, cid)) = self.todo.pop_first() {
            let Some(e) = self.slots.get_mut(&cid) else {
                self.slots.insert(cid, Entry { slot: Slot::Coming(1), place: place.clone() });
                return Some((place, cid));
            };
            if let Slot::Coming(n) | Slot::Here(_, n) = &mut e.slot {
                *n += 1;
            }
            e.place = place;
        }
        None
    }

    /// Take back that a block is on its way.
    fn again(&mut self, place: Place, cid: Cid) {
        let n = match self.slots.remove(&cid) {
            Some(Entry { slot: Slot::Coming(n), .. }) => n,
            _ => 1,
        };
        // Once for each time it is wanted.
        for i in 1..n {
            self.todo.insert([&place[..], &[i]].concat(), cid);
        }
        self.todo.insert(place, cid);
    }

    /// Drop what the reader has passed without asking for it.
    fn forget(&mut self) {
        let (read, mut freed) = (std::mem::take(&mut self.read), 0);
        self.slots.retain(|_, e| match &e.slot {
            Slot::Coming(_) => true,
            _ if e.place >= read => true,
            Slot::Here(b, _) => {
                freed += b.len() as u64;
                false
            }
            Slot::Failed(_) => false,
        });
        self.held -= freed;
        self.read = read;
    }
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    get: Get,
    /// Follow the links of trees and chunk lists.
    follow: bool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn wait<'a>(&self, s: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.changed.wait(s).unwrap_or_else(|e| e.into_inner())
    }

    /// Queue what `bytes` links to, right after its own place.
    fn expand(&self, s: &mut State, place: &Place, cid: &Cid, bytes: &[u8]) {
        if !self.follow || cid.codec() != DAG_CBOR {
            return;
        }
        for (i, c) in kunai_core::tree::links_of(cid, bytes).into_iter().enumerate() {
            let mut p = place.clone();
            p.push(i as u32);
            s.todo.insert(p, c);
        }
    }

    fn work(&self) {
        let mut s = self.lock();
        loop {
            if s.stop {
                return;
            }
            // What is wanted next, if there is room for it.
            if !s.room() && !s.todo.is_empty() {
                s.forget();
            }
            let next = if s.room() { s.next() } else { None };
            let Some((place, cid)) = next else {
                if s.todo.is_empty() && s.running == 0 {
                    self.changed.notify_all();
                    return;
                }
                if s.todo.is_empty() || !s.room() {
                    s = self.wait(s);
                }
                continue;
            };
            let mut asked = vec![(place, cid)];
            if self.get.many.is_some() && !s.singly && s.room_for(MANY_BYTES) {
                while asked.len() < MANY
                    && let Some(x) = s.next()
                {
                    asked.push(x);
                }
            }
            s = self.fetch(s, asked);
            self.changed.notify_all();
        }
    }

    /// Get blocks that are marked as on their way.
    fn fetch<'a>(&'a self, mut s: MutexGuard<'a, State>, asked: Vec<(Place, Cid)>) -> MutexGuard<'a, State> {
        let most = if asked.len() > 1 { MANY_BYTES } else { MAX_BLOCK as u64 };
        s.held += most;
        s.running += 1;
        drop(s);
        let mut got: HashMap<Cid, Result<Vec<u8>>> = match (&asked[..], &self.get.many) {
            ([_, _, ..], Some(many)) => many(&asked.iter().map(|a| a.1).collect::<Vec<_>>()).into_iter().map(|(c, b)| (c, Ok(b))).collect(),
            _ => asked.iter().map(|(_, c)| (*c, self.get.one(c))).collect(),
        };
        let mut s = self.lock();
        s.running -= 1;
        s.held -= most;
        s.singly |= got.len() * 4 < asked.len();
        for (place, cid) in asked {
            let slot = match got.remove(&cid) {
                None => {
                    s.again(place, cid);
                    continue;
                }
                Some(Ok(b)) => {
                    s.blocks += 1;
                    s.bytes += b.len() as u64;
                    s.held += b.len() as u64;
                    self.expand(&mut s, &place, &cid, &b);
                    let n = match s.slots.get(&cid) {
                        Some(Entry { slot: Slot::Coming(n), .. }) => *n,
                        _ => 1,
                    };
                    Slot::Here(b, n)
                }
                // The reader's to hear, if it ever wants this one.
                Some(Err(e)) => Slot::Failed(format!("{e:#}")),
            };
            if let Some(e) = s.slots.get_mut(&cid) {
                e.slot = slot;
            }
        }
        s
    }
}

/// Blocks fetched ahead of a reader, [`PARALLEL`] at a time. The reader
/// asks for them with [`Ahead::block`], about in the order they were
/// announced; memory stays under a fixed bound whatever their number.
/// Dropping it stops it.
pub struct Ahead(Arc<Shared>);

impl Ahead {
    /// Everything below `roots`, depth first, as [`crate::dir`] reads it.
    pub fn below(roots: &[Cid], get: Get) -> Self {
        Self::start(roots, get, true)
    }

    /// Exactly these blocks.
    pub fn these(cids: &[Cid], get: Get) -> Self {
        Self::start(cids, get, false)
    }

    fn start(cids: &[Cid], get: Get, follow: bool) -> Self {
        let todo = cids.iter().enumerate().map(|(i, c)| (vec![i as u32], *c)).collect();
        let shared = Arc::new(Shared { state: Mutex::new(State { todo, ..Default::default() }), changed: Condvar::new(), get, follow });
        let n = if follow { PARALLEL } else { PARALLEL.min(cids.len()) };
        for _ in 0..n {
            let s = shared.clone();
            std::thread::spawn(move || s.work());
        }
        Ahead(shared)
    }

    /// A block. One that was not announced, or was read already, is fetched
    /// now.
    pub fn block(&self, cid: &Cid) -> Result<Vec<u8>> {
        let mut s = self.0.lock();
        loop {
            if let Some((_, b)) = s.kept.iter().find(|(c, _)| c == cid) {
                return Ok(b.clone());
            }
            let place = s.slots.get(cid).map(|e| e.place.clone());
            match s.slots.get_mut(cid).map(|e| &mut e.slot) {
                Some(Slot::Failed(e)) => bail!("{e}"),
                Some(Slot::Coming(_)) => {
                    s = self.0.wait(s);
                    continue;
                }
                Some(Slot::Here(b, n)) => {
                    let last = *n <= 1;
                    *n -= u32::from(!last);
                    let b = if last { std::mem::take(b) } else { b.clone() };
                    if last {
                        s.slots.remove(cid);
                        s.held -= b.len() as u64;
                        s.read = place.unwrap_or_default();
                        self.0.changed.notify_all();
                    }
                    self.keep(&mut s, cid, &b);
                    return Ok(b);
                }
                None => {}
            }
            // Next in line anyway: take it over from the workers.
            let place = match s.todo.first_key_value() {
                Some((p, c)) if c == cid => Some(p.clone()),
                _ => None,
            };
            if let Some(p) = &place {
                s.todo.remove(p);
            }
            s.running += 1;
            drop(s);
            let r = self.0.get.one(cid);
            let mut s = self.0.lock();
            s.running -= 1;
            if let Ok(b) = &r {
                s.blocks += 1;
                s.bytes += b.len() as u64;
                if let Some(p) = &place {
                    self.0.expand(&mut s, p, cid, b);
                }
                self.keep(&mut s, cid, b);
            }
            self.0.changed.notify_all();
            return r;
        }
    }

    fn keep(&self, s: &mut State, cid: &Cid, b: &[u8]) {
        if cid.codec() != DAG_CBOR || s.kept.iter().any(|(c, _)| c == cid) {
            return;
        }
        s.kept_bytes += b.len();
        s.kept.push_back((*cid, b.to_vec()));
        while s.kept_bytes > KEPT {
            let Some((_, b)) = s.kept.pop_front() else { break };
            s.kept_bytes -= b.len();
        }
    }

    /// Blocks and bytes fetched so far.
    pub fn fetched(&self) -> (usize, u64) {
        let s = self.0.lock();
        (s.blocks, s.bytes)
    }
}

impl Drop for Ahead {
    fn drop(&mut self) {
        self.0.lock().stop = true;
        self.0.changed.notify_all();
    }
}

/// A whole version's blocks: as one stream, or many at once.
pub enum Whole {
    Stream(Spool, Get),
    Ahead(Ahead),
}

impl Whole {
    /// One stream where the server itself is the block address and offers
    /// one; block by block otherwise, all that is below `roots`. `near`: a
    /// directory for the stream's blocks.
    pub fn start(at: &BlockAddress, car: &car::CarSource, job: Job, roots: &[Cid], size: u64, near: &Path, get: Get) -> Result<Self> {
        let mode = car::transfer()?;
        let stream = match mode {
            Transfer::PerBlock => false,
            Transfer::Stream => true,
            Transfer::Auto => !at.elsewhere() && size <= STREAM_MAX,
        };
        if stream { Ok(Whole::Stream(Spool::start(car, vec![job], near, mode == Transfer::Stream)?, get)) } else { Ok(Whole::Ahead(Ahead::below(roots, get))) }
    }

    pub fn block(&self, cid: &Cid) -> Result<Vec<u8>> {
        match self {
            Whole::Stream(s, rest) => match s.block(cid)? {
                Some(b) => Ok(b),
                None => rest.one(cid),
            },
            Whole::Ahead(a) => a.block(cid),
        }
    }
}

/// An error as kunai-core's readers take them.
pub fn core(e: anyhow::Error) -> kunai_core::Error {
    kunai_core::Error::Invalid(format!("{e:#}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn raw(n: usize) -> (Vec<Cid>, HashMap<Cid, Vec<u8>>) {
        let blocks: Vec<Vec<u8>> = (0..n).map(|i| format!("block {i}").into_bytes()).collect();
        let cids: Vec<Cid> = blocks.iter().map(|b| cids::raw_cid(b)).collect();
        (cids.clone(), cids.into_iter().zip(blocks).collect())
    }

    #[test]
    fn many_at_once_in_any_order_with_repeats() {
        let (mut cids, blocks) = raw(500);
        cids.extend_from_within(100..150);
        cids.push(cids[0]);
        let (now, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (b2, n2, m2) = (blocks.clone(), now.clone(), most.clone());
        let get = Get::new(move |c| {
            m2.fetch_max(n2.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(1));
            n2.fetch_sub(1, Ordering::SeqCst);
            Ok(b2[c].clone())
        });
        let a = Ahead::these(&cids, get.clone());
        for c in &cids {
            assert_eq!(a.block(c).unwrap(), blocks[c]);
        }
        let a = Ahead::these(&cids, get);
        for c in cids.iter().rev() {
            assert_eq!(a.block(c).unwrap(), blocks[c]);
        }
        assert!((8..=PARALLEL + 1).contains(&most.load(Ordering::SeqCst)));
    }

    /// Blocks nobody reads do not pile up, and an error reaches the reader.
    #[test]
    fn holds_no_more_than_its_window() {
        let blocks: Vec<Vec<u8>> = (0..200u32).map(|i| i.to_le_bytes().repeat(MAX_BLOCK / 4)).collect();
        let cids: Vec<Cid> = blocks.iter().map(|b| cids::raw_cid(b)).collect();
        let map: HashMap<Cid, Vec<u8>> = cids.iter().copied().zip(blocks).collect();
        let last = cids[199];
        let a = Ahead::these(&cids, Get::new(move |c| if *c == last { bail!("lost") } else { Ok(map[c].clone()) }));
        std::thread::sleep(Duration::from_millis(300));
        let (n, bytes) = a.fetched();
        assert!(bytes <= WINDOW && n >= 40, "{n} blocks, {bytes} bytes");
        let mut r = Ok(vec![]);
        for c in &cids {
            r = a.block(c);
            if r.is_err() {
                break;
            }
        }
        assert!(r.unwrap_err().to_string().contains("lost"));
    }

    /// Many go in one request; what that does not bring comes one by one.
    #[test]
    fn many_at_once_and_the_rest_singly() {
        let blocks: Vec<Vec<u8>> = (0..1000u32).map(|i| i.to_le_bytes().to_vec()).collect();
        let cids: Vec<Cid> = blocks.iter().map(|b| cids::raw_cid(b)).collect();
        let map: Arc<HashMap<Cid, Vec<u8>>> = Arc::new(cids.iter().copied().zip(blocks).collect());
        // Every seventh is left out of every answer, and at most 50 come.
        for (most, lost) in [(50, 7), (0, 7), (128, 2000)] {
            let (one, many) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
            let (m1, m2, o, m) = (map.clone(), map.clone(), one.clone(), many.clone());
            let left_out: std::collections::HashSet<Cid> = cids.iter().step_by(lost).copied().collect();
            let get = Get::new(move |c| {
                o.fetch_add(1, Ordering::SeqCst);
                Ok(m1[c].clone())
            })
            .with(move |cs| {
                m.fetch_add(1, Ordering::SeqCst);
                cs.iter().filter(|c| !left_out.contains(*c)).take(most).map(|c| (*c, m2[c].clone())).collect()
            });
            assert_eq!(get.all(&cids).unwrap(), *map);
            if most == 128 {
                assert_eq!((one.load(Ordering::SeqCst), many.load(Ordering::SeqCst)), (1, 8));
            }
            // Each twice: the reader comes back to them.
            let twice: Vec<Cid> = cids.iter().chain(&cids).copied().collect();
            let a = Ahead::these(&twice, get);
            for c in &twice {
                assert_eq!(a.block(c).unwrap(), map[c]);
            }
        }
    }
}
