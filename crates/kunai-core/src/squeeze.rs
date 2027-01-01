//! Compression inside the seal (docs/protocol.md, "Compression"). One block's text in,
//! one zstd frame out, and always the same one: an unchanged file keeps its
//! block only if whoever builds it again, on any machine, gets the same bytes.
//!
//! So everything that decides about the bytes is fixed here: the library
//! (pinned to one version in Cargo.toml), the level, the words it starts from
//! and that every block starts from nothing else. Another version of the
//! library may write other bytes. What is stored would still open, as any zstd
//! reads what another wrote; files built again would lose their blocks once.
//! `tests/vectors.rs` holds blocks that must come out the same, natively and
//! under wasm32.

use crate::{Error, MAX_BLOCK, Result};
use std::cell::RefCell;
use std::sync::{Mutex, OnceLock};
use zstd_safe::{CCtx, CDict, CParameter, DCtx, DDict};

/// Speed against size: on a history of source code level 15 saves 2% more, and
/// level 3 costs 5%. The bytes are part of the format, so this does not change.
const LEVEL: i32 = 9;
/// A block from this size on is tried at the fastest level first, and stays as
/// it is if that finds nothing: large files are mostly pictures, video and
/// archives.
const TRIED: usize = 256 << 10;
const FAST: i32 = 1;
/// What small files and folders have in common, so that the first line of each
/// has something to refer to. Never changed: another one gets another form.
static WORDS: &[u8] = include_bytes!("words/zstd-1.dict");
/// The first byte of what is sealed: which form follows.
const ZSTD_1: u8 = 1;

/// `text` in fewer bytes, or `None` if it does not get smaller.
pub fn squeeze(text: &[u8]) -> Option<Vec<u8>> {
    // Memory of the blocks before, as many pieces as there are threads at it.
    static KEPT: Mutex<Vec<Bench>> = Mutex::new(vec![]);
    let kept = KEPT.lock().unwrap().pop();
    let mut bench = kept.unwrap_or_else(Bench::new);
    let out = bench.squeeze(text);
    KEPT.lock().unwrap().push(bench);
    out
}

fn words() -> &'static CDict<'static> {
    static DICT: OnceLock<CDict<'static>> = OnceLock::new();
    DICT.get_or_init(|| CDict::create(WORDS, LEVEL))
}

/// Room for a context's tables and for what comes out. The tables take
/// megabytes, and to get them from the system for each block costs more than to
/// use them.
struct Bench {
    tables: Vec<u64>,
    out: Vec<u8>,
}

impl Bench {
    fn new() -> Self {
        // SAFETY: a plain function of a number.
        let size = unsafe { zstd_sys::ZSTD_estimateCCtxSize(LEVEL) };
        Bench { tables: vec![0; size / 8 + 1], out: vec![] }
    }

    fn squeeze(&mut self, text: &[u8]) -> Option<Vec<u8>> {
        self.out.resize(self.out.len().max(zstd_safe::compress_bound(text.len()) + 1), 0);
        if text.len() >= TRIED && self.frame(FAST, text)? + 1 >= text.len() {
            return None;
        }
        let n = self.frame(LEVEL, text)? + 1;
        self.out[0] = ZSTD_1;
        (n < text.len()).then(|| self.out[..n].to_vec())
    }

    /// The length of the frame, which starts at the second byte of `out`. A
    /// context that was used before may look for matches in another order, so
    /// each frame gets its own, whatever memory it is in.
    fn frame(&mut self, level: i32, text: &[u8]) -> Option<usize> {
        self.in_kept_memory(level, text).or_else(|| Self::in_new_memory(level, &mut self.out[1..], text))
    }

    /// A new context in the memory of the last one. zstd takes nothing it
    /// finds there for its own: what it reads, it has written or cleared.
    fn in_kept_memory(&mut self, level: i32, text: &[u8]) -> Option<usize> {
        use zstd_sys::*;
        let (out, at) = (&mut self.out[1..], self.tables.as_mut_ptr());
        // SAFETY: the memory is aligned to 8 bytes, has the size given and is
        // borrowed for as long as the context is used, as are `text` and `out`;
        // the dictionary lives for ever. Such a context is not freed.
        unsafe {
            let c = ZSTD_initStaticCCtx(at.cast(), self.tables.len() * 8);
            if c.is_null() {
                return None;
            }
            let ok = |n| (ZSTD_isError(n) == 0).then_some(n);
            // Its parameters are all 0 until they are reset to the usual ones.
            ok(ZSTD_CCtx_reset(c, ZSTD_ResetDirective::ZSTD_reset_session_and_parameters))?;
            ok(ZSTD_CCtx_setParameter(c, ZSTD_cParameter::ZSTD_c_compressionLevel, level))?;
            if level == LEVEL {
                ok(ZSTD_CCtx_refCDict(c, raw_words()))?;
            }
            ok(ZSTD_compress2(c, out.as_mut_ptr().cast(), out.len(), text.as_ptr().cast(), text.len()))
        }
    }

    fn in_new_memory(level: i32, out: &mut [u8], text: &[u8]) -> Option<usize> {
        let mut c = CCtx::create();
        c.set_parameter(CParameter::CompressionLevel(level)).ok()?;
        if level == LEVEL {
            c.ref_cdict(words()).ok()?;
        }
        c.compress2(out, text).ok()
    }
}

/// [`words`] for a context that zstd-safe does not make.
fn raw_words() -> *const zstd_sys::ZSTD_CDict {
    struct Words(*const zstd_sys::ZSTD_CDict);
    // SAFETY: a dictionary is only read once it is made.
    unsafe impl Send for Words {}
    unsafe impl Sync for Words {}
    static DICT: OnceLock<Words> = OnceLock::new();
    // SAFETY: the words are copied, and the result is kept for ever.
    DICT.get_or_init(|| Words(unsafe { zstd_sys::ZSTD_createCDict(WORDS.as_ptr().cast(), WORDS.len(), LEVEL) })).0
}

/// What [`squeeze`] was given. Never more than one block, whatever the frame
/// says of itself.
pub fn unsqueeze(b: &[u8]) -> Result<Vec<u8>> {
    let bad = |m: &str| Error::Record(format!("compressed block: {m}"));
    let Some((&ZSTD_1, frame)) = b.split_first() else { return Err(bad("an unknown form")) };
    let size = match zstd_safe::get_frame_content_size(frame) {
        Ok(Some(n)) if n <= MAX_BLOCK as u64 => n as usize,
        _ => return Err(bad("it does not say its size, or is larger than a block")),
    };
    if zstd_safe::find_frame_compressed_size(frame) != Ok(frame.len()) {
        return Err(bad("not one frame"));
    }
    // Reading comes out the same whatever was read before, so a thread keeps
    // its context: making one costs more than a small block.
    static DICT: OnceLock<DDict<'static>> = OnceLock::new();
    thread_local!(static CONTEXT: RefCell<DCtx<'static>> = RefCell::new(DCtx::create()));
    let dict = DICT.get_or_init(|| DDict::create(WORDS));
    let mut out = vec![0; size];
    match CONTEXT.with_borrow_mut(|d| d.decompress_using_ddict(&mut out[..], frame, dict)) {
        Ok(n) if n == size => Ok(out),
        _ => Err(bad("it does not open")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comes_back_as_it_was() {
        let text = "fn main() {\n    println!(\"hello\");\n}\n".repeat(40);
        let b = squeeze(text.as_bytes()).unwrap();
        assert!(b.len() < 120, "{}", b.len());
        assert_eq!(unsqueeze(&b).unwrap(), text.as_bytes());
        assert_eq!(squeeze(text.as_bytes()).unwrap(), b);
        let zeros = vec![0; MAX_BLOCK];
        assert_eq!(unsqueeze(&squeeze(&zeros).unwrap()).unwrap(), zeros);
    }

    /// Memory that was used before changes no byte, whatever is in it.
    #[test]
    fn kept_memory_gives_the_bytes_that_new_memory_gives() {
        let code = include_str!("squeeze.rs").repeat(130);
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        let noise: Vec<u8> = std::iter::repeat_with(|| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 32) as u8
        })
        .take(1 << 20)
        .collect();
        let mut mixed = code.as_bytes()[..1 << 20].to_vec();
        mixed.chunks_mut(3000).zip(noise.chunks(3000)).step_by(2).for_each(|(m, n)| m.copy_from_slice(&n[..m.len()]));
        let mut bench = Bench::new();
        for fill in [0, u64::MAX, 0x0101_0101_0101_0101] {
            bench.tables.fill(fill);
            for size in [1, 40, 300, 5000, 16 << 10, 17 << 10, 128 << 10, 200_000, 256 << 10, 257 << 10, 700_000, 1 << 20] {
                for all in [&mixed[..], &noise, code.as_bytes()] {
                    let text = &all[all.len() - size..];
                    for level in [FAST, LEVEL] {
                        let mut out = vec![0; zstd_safe::compress_bound(size)];
                        let n = Bench::in_new_memory(level, &mut out, text).unwrap();
                        bench.out.resize(zstd_safe::compress_bound(1 << 20) + 1, 0);
                        assert_eq!(bench.in_kept_memory(level, text), Some(n), "{size}");
                        assert!(bench.out[1..=n] == out[..n], "{size}");
                    }
                }
            }
        }
    }

    #[test]
    fn what_does_not_get_smaller_stays() {
        assert_eq!(squeeze(b""), None);
        assert_eq!(squeeze(b"\x01"), None);
        assert_eq!(squeeze(&crate::keys::random_bytes::<4000>()), None);
    }

    #[test]
    fn a_frame_cannot_grow_past_a_block() {
        // A small frame of far more than a block, with and without its size.
        let zeros = vec![0u8; 64 * MAX_BLOCK];
        for said in [true, false] {
            let mut c = CCtx::create();
            c.set_parameter(CParameter::ContentSizeFlag(said)).unwrap();
            let mut f = vec![0; 1 << 20];
            let n = c.compress2(&mut f[..], &zeros).unwrap();
            f.truncate(n);
            f.insert(0, ZSTD_1);
            assert!(unsqueeze(&f).is_err());
        }
        let b = squeeze(&[7; 1000]).unwrap();
        for broken in [&b""[..], &b[..1], &b[..b.len() - 1], &[&b[..], b"x"].concat(), &[&[2], &b[1..]].concat(), &[&b[..], &b[1..]].concat()] {
            assert!(unsqueeze(broken).is_err());
        }
    }
}
