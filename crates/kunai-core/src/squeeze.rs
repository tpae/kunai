//! Compression inside the seal (SPEC.md, "Compression"). One block's text in,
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
use std::sync::OnceLock;
use zstd_safe::{CCtx, CDict, CParameter, DCtx, DDict};

/// Speed against size (D310).
const LEVEL: i32 = 9;
/// What small files and folders have in common, so that the first line of each
/// has something to refer to. Never changed: another one gets another form.
static WORDS: &[u8] = include_bytes!("words/zstd-1.dict");
/// The first byte of what is sealed: which form follows.
const ZSTD_1: u8 = 1;

/// `text` in fewer bytes, or `None` if it does not get smaller.
pub fn squeeze(text: &[u8]) -> Option<Vec<u8>> {
    static DICT: OnceLock<CDict<'static>> = OnceLock::new();
    let dict = DICT.get_or_init(|| CDict::create(WORDS, LEVEL));
    // A context that was used before may look for matches in another order.
    let mut c = CCtx::create();
    c.set_parameter(CParameter::CompressionLevel(LEVEL)).ok()?;
    c.ref_cdict(dict).ok()?;
    let mut out = vec![0; zstd_safe::compress_bound(text.len()) + 1];
    out[0] = ZSTD_1;
    let n = c.compress2(&mut out[1..], text).ok()? + 1;
    out.truncate(n);
    (n < text.len()).then_some(out)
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
