//! Where a large file is cut (docs/protocol.md, "Cutting"): where its content says, as
//! seen through a secret of the file's own key. Bytes that did not change are
//! then cut where they were, wherever they have moved to, and whoever knows
//! the file but not the key cannot tell where that is.
//!
//! A rolling hash over the last 64 bytes, by a table made from the key, picks
//! one position in 256. A function of the hash that is random to anyone
//! without the key ranks each, and says how far after it a cut would be. So
//! what a cut shows of the table is hidden by a distance that shows nothing.
//! A piece ends at the cut of the best rank between [`LEAST`] and [`CHUNK`]
//! bytes from where it starts.

use crate::keys::NodeKey;
use crate::tree::CHUNK;
use std::collections::VecDeque;

/// Fewest bytes in a piece, but the last.
pub const LEAST: usize = 512 << 10;
/// Bytes the rolling hash looks back on.
const WINDOW: usize = 64;
/// What [`Knife::marks`] has to see of what comes before.
pub const BEFORE: usize = WINDOW - 1;
/// How far after the bytes that ask for it a cut can be.
const FAR: u32 = 256 << 10;

/// A place where a file may be cut, and its rank: the lowest wins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    pub at: u64,
    rank: u64,
}

/// What of the file's key says where to cut.
pub struct Knife {
    table: Box<[u64; 256]>,
    key: [u8; 32],
}

impl Knife {
    pub fn new(file: &NodeKey) -> Self {
        let (table, key) = file.cut_keys();
        let mut t = Box::new([0; 256]);
        for (t, b) in t.iter_mut().zip(table.chunks(8)) {
            *t = u64::from_le_bytes(b.try_into().unwrap());
        }
        Knife { table: t, key }
    }

    /// The marks that `data` asks for, which starts at `at` in the file and
    /// follows `before`: at least the [`BEFORE`] bytes in front of it, or all
    /// there are. So parts of a file can be looked through side by side.
    pub fn marks(&self, before: &[u8], data: &[u8], at: u64) -> Vec<Mark> {
        // Each byte waits for the hash before it, so four places are looked at
        // in turns. A hash holds the last 64 bytes and nothing older.
        let quarter = data.len() / 4;
        let starts = [0, quarter, 2 * quarter, 3 * quarter];
        let warm = |b: &[u8]| b[b.len().saturating_sub(BEFORE)..].iter().fold(0, |h, b| self.roll(h, *b));
        let mut h = starts.map(|s| if s < BEFORE { warm(&[before, &data[..s]].concat()) } else { warm(&data[..s]) });
        // Which places ask is found first: with the ranks in between, the
        // hashes would not stay in registers.
        let mut asked: [Vec<(u64, u64)>; 4] = starts.map(|_| Vec::with_capacity(data.len() / 800));
        let part = |i: usize| &data[starts[i]..starts[i] + quarter];
        for (i, (((a, b), c), d)) in part(0).iter().zip(part(1)).zip(part(2)).zip(part(3)).enumerate() {
            h = [self.roll(h[0], *a), self.roll(h[1], *b), self.roll(h[2], *c), self.roll(h[3], *d)];
            if h[0].min(h[1]).min(h[2]).min(h[3]) >> 56 == 0 {
                Self::note(&mut asked, &h, i as u64);
            }
        }
        let mut h = h[3];
        for (i, b) in data.iter().enumerate().skip(4 * quarter) {
            h = self.roll(h, *b);
            if h >> 56 == 0 {
                asked[3].push((h, (i - starts[3]) as u64));
            }
        }
        asked.iter().zip(starts).flat_map(|(a, s)| a.iter().map(move |(h, i)| self.mark(*h, at + s as u64 + i + 1))).collect()
    }

    #[cold]
    #[inline(never)]
    fn note(asked: &mut [Vec<(u64, u64)>; 4], h: &[u64; 4], i: u64) {
        asked.iter_mut().zip(h).filter(|(_, h)| **h >> 56 == 0).for_each(|(a, h)| a.push((*h, i)));
    }

    #[inline(always)]
    fn roll(&self, h: u64, b: u8) -> u64 {
        (h << 1).wrapping_add(self.table[b as usize])
    }

    fn mark(&self, h: u64, at: u64) -> Mark {
        let mut input = [0; 16];
        input[..8].copy_from_slice(&h.to_le_bytes());
        let r = chacha20::hchacha::<chacha20::R20>(&self.key.into(), &input.into());
        let far = u32::from_le_bytes(r[8..12].try_into().unwrap()) % FAR;
        Mark { at: at + u64::from(far), rank: u64::from_le_bytes(r[..8].try_into().unwrap()) }
    }
}

/// The cuts of one file of `size` bytes, from its marks.
pub struct Cuts {
    size: u64,
    start: u64,
    marks: VecDeque<Mark>,
}

impl Cuts {
    pub fn new(size: u64) -> Self {
        Cuts { size, start: 0, marks: VecDeque::new() }
    }

    /// The marks of what follows what was given before.
    pub fn add(&mut self, m: Vec<Mark>) {
        self.marks.extend(m);
    }

    /// The end of the next piece, once the marks of the first `seen` bytes of
    /// the file are here; `None` when more are needed or the file is done.
    pub fn next(&mut self, seen: u64) -> Option<u64> {
        let last = self.start + CHUNK as u64;
        if self.start == self.size || seen < last.min(self.size) {
            return None;
        }
        let end = if last >= self.size {
            self.size
        } else {
            let from = self.start + LEAST as u64;
            let there = self.marks.iter().take_while(|m| m.at < last + u64::from(FAR));
            there.filter(|m| m.at > from && m.at <= last).min_by_key(|m| (m.rank, m.at)).map_or(last, |m| m.at)
        };
        self.start = end;
        // In the order of the bytes that asked; a later one may cut earlier.
        while self.marks.front().is_some_and(|m| m.at <= end) {
            self.marks.pop_front();
        }
        Some(end)
    }
}

/// The ends of the pieces of a file that is in memory.
pub fn cuts(file: &NodeKey, data: &[u8]) -> Vec<u64> {
    let (knife, mut cuts) = (Knife::new(file), Cuts::new(data.len() as u64));
    cuts.add(knife.marks(&[], data, 0));
    std::iter::from_fn(|| cuts.next(data.len() as u64)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::Seed;
    use std::collections::HashSet;

    fn key(n: u8) -> NodeKey {
        Seed::from_bytes([n; 32]).root_key(0, 0)
    }

    /// Bytes with nothing in common, quickly.
    fn noise(n: usize, seed: u64) -> Vec<u8> {
        let mut x = seed | 1;
        let mut out = Vec::with_capacity(n + 8);
        while out.len() < n {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            out.extend_from_slice(&x.to_le_bytes());
        }
        out.truncate(n);
        out
    }

    fn pieces<'a>(data: &'a [u8], cuts: &[u64]) -> Vec<&'a [u8]> {
        let mut at = 0;
        cuts.iter()
            .map(|c| {
                let p = &data[at..*c as usize];
                at = *c as usize;
                p
            })
            .collect()
    }

    #[test]
    fn pieces_have_their_sizes_and_make_the_file() {
        for (data, what) in
            [(noise(20 << 20, 3), "noise"), (vec![0; 20 << 20], "zeros"), (b"one line\n".repeat(300_000), "lines"), (noise(CHUNK + 1, 4), "two")]
        {
            let c = cuts(&key(1), &data);
            let p = pieces(&data, &c);
            assert_eq!(p.concat(), data, "{what}");
            let (last, others) = p.split_last().unwrap();
            assert!(others.iter().all(|p| p.len() > LEAST && p.len() <= CHUNK) && !last.is_empty() && last.len() <= CHUNK, "{what}");
        }
        assert_eq!(cuts(&key(1), &noise(CHUNK, 5)), [CHUNK as u64]);
    }

    #[test]
    fn an_insertion_changes_the_pieces_near_it() {
        let data = noise(100 << 20, 6);
        let old: HashSet<&[u8]> = pieces(&data, &cuts(&key(1), &data)).into_iter().collect();
        let mut most = 0;
        for (i, at) in [5000, 9 << 20, 50 << 20].into_iter().enumerate() {
            let mut new = data.clone();
            new.splice(at..at, noise(1024, 70 + i as u64));
            let c = cuts(&key(1), &new);
            let changed: usize = pieces(&new, &c).into_iter().filter(|p| !old.contains(p)).map(<[u8]>::len).sum();
            most = most.max(changed);
        }
        assert!(most < 10 << 20, "{most} bytes changed");
    }

    /// As docs/protocol.md has it: one byte after the other.
    #[test]
    fn four_places_at_once_see_what_one_sees() {
        let (knife, data) = (Knife::new(&key(1)), noise(40_000, 5));
        for (from, len) in [(0, 0), (0, 1), (0, 3), (0, 70), (0, 300), (10, 255), (63, 256), (64, 1023), (5000, 35_000)] {
            let (mut h, mut want) = (0, vec![]);
            for (i, b) in data[..from + len].iter().enumerate() {
                h = knife.roll(h, *b);
                if i >= from && h >> 56 == 0 {
                    want.push(knife.mark(h, i as u64 + 1));
                }
            }
            assert_eq!(knife.marks(&data[..from], &data[from..from + len], from as u64), want, "{from} {len}");
        }
    }

    #[test]
    fn another_key_cuts_elsewhere() {
        let data = noise(40 << 20, 8);
        let (a, b) = (cuts(&key(1), &data), cuts(&key(2), &data));
        let both = a.iter().filter(|c| b.contains(c)).count();
        assert_eq!(both, 1, "only the end is common");
        // The same bytes at another path of the same pin, too.
        assert_ne!(cuts(&key(1).child("a", 0), &data), cuts(&key(1).child("b", 0), &data));
    }

    /// A file looked through in parts, of any size, is cut as in one go.
    #[test]
    fn parts_give_the_same_cuts() {
        let data = noise(5 << 20, 9);
        let want = cuts(&key(1), &data);
        for step in [1 << 16, 777_777, CHUNK] {
            let (knife, mut c) = (Knife::new(&key(1)), Cuts::new(data.len() as u64));
            let mut got = vec![];
            for (i, part) in data.chunks(step).enumerate() {
                let at = i * step;
                c.add(knife.marks(&data[at.saturating_sub(WINDOW)..at], part, at as u64));
                while let Some(e) = c.next((at + part.len()) as u64) {
                    got.push(e);
                }
            }
            assert_eq!(got, want);
        }
    }

    /// Where pieces end within the room they have shows no preference.
    #[test]
    fn sizes_are_spread_evenly() {
        let data = noise(200 << 20, 10);
        let c = cuts(&key(3), &data);
        let sizes: Vec<usize> = pieces(&data, &c).iter().map(|p| p.len()).collect();
        let whole = &sizes[..sizes.len() - 1];
        let step = (CHUNK - LEAST) / 4;
        let mut quarter = [0usize; 4];
        whole.iter().for_each(|s| quarter[((s - LEAST - 1) / step).min(3)] += 1);
        let want = whole.len() / 4;
        assert!(quarter.iter().all(|q| q.abs_diff(want) < want / 2), "{quarter:?} of {}", whole.len());
    }

    #[test]
    #[ignore = "a measurement: cargo test --release -p kunai-core --lib cut -- --ignored --nocapture"]
    fn how_fast() {
        let data = noise(1 << 30, 11);
        let t = std::time::Instant::now();
        let old = cuts(&key(1), &data);
        eprintln!("{:.2} s for 1 GiB, {} pieces", t.elapsed().as_secs_f64(), old.len());
        let old: HashSet<&[u8]> = pieces(&data, &old).into_iter().collect();
        for n in 1..=10 {
            let mut new = data[..64 << 20].to_vec();
            new.splice(5000..5000, noise(1024, 90 + n));
            let c = cuts(&key(1), &new);
            let p = pieces(&new, &c);
            eprint!("{} ", p[..p.len() - 1].iter().filter(|p| !old.contains(*p)).count());
        }
        eprintln!("pieces changed by 1 KiB more at 5000");
    }
}
