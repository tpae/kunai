//! A seed as 24 words, to write on paper: the encoding of BIP 39, with its
//! English list. The 256 bits of the seed and the first 8 of their SHA-256,
//! eleven at a time, each eleven a word. It is the seed itself, written
//! another way, and not a secret of its own: BIP 39 goes on to derive a wallet's
//! seed from the words, and that step is not used here.
//!
//! The list is the one of the standard, whose words differ in their first
//! four letters.

use crate::keys::Seed;
use crate::{Error, Result};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// SHA-256 2f5eed53a4727b4bf8880d8f3f199efc90e58503646d9ff8eff3a2ed3b24dbda.
const LIST: &str = include_str!("words/english.txt");
/// How many words a phrase has.
pub const WORDS: usize = 24;

fn bad(m: String) -> Error {
    Error::Encoding(m)
}

/// Whether `text` looks like a phrase, right or wrong, and not like a key.
pub fn is_phrase(text: &str) -> bool {
    text.split_whitespace().nth(1).is_some()
}

/// The words of a text a person wrote: in any case, separated by anything
/// that is no letter, so that "1. apple 2. pear" is read as well.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphabetic()).filter(|w| !w.is_empty())
}

impl Seed {
    /// The seed as 24 words with a space between them.
    pub fn to_phrase(&self) -> Zeroizing<String> {
        let list: Vec<&str> = LIST.lines().collect();
        let sum = Sha256::digest(self.as_bytes());
        let mut out = Zeroizing::new(String::with_capacity(WORDS * 9));
        let (mut held, mut bits) = (0u32, 0);
        for b in self.as_bytes().iter().chain(sum.first()) {
            held = (held << 8) | u32::from(*b);
            bits += 8;
            if bits >= 11 {
                bits -= 11;
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(list.get((held >> bits) as usize & 2047).copied().unwrap_or_default());
                held &= (1 << bits) - 1;
            }
        }
        out
    }

    /// The seed of a phrase. An error says which word is wrong, and never
    /// repeats a word that is on the list.
    pub fn from_phrase(text: &str) -> Result<Self> {
        let given: Vec<Zeroizing<String>> = words(text).map(|w| Zeroizing::new(w.to_lowercase())).collect();
        if given.len() != WORDS {
            return Err(bad(format!("a recovery phrase has {WORDS} words, and this has {}", given.len())));
        }
        let mut all = Zeroizing::new([0u8; 33]);
        for (i, w) in given.iter().enumerate() {
            let n = LIST.lines().position(|l| l == w.as_str());
            let n = n.ok_or_else(|| bad(format!("word {} (\"{}\") is not a word of recovery phrases. Look at how it is written", i + 1, w.as_str())))?;
            for b in 0..11 {
                if n >> (10 - b) & 1 == 1 {
                    let at = i * 11 + b;
                    if let Some(x) = all.get_mut(at / 8) {
                        *x |= 0x80 >> (at % 8);
                    }
                }
            }
        }
        let (seed, sum) = all.split_at(32);
        if Sha256::digest(seed).first() != sum.first() {
            return Err(bad(
                "these are words of recovery phrases, but not all of them are right or in their place: the check in the last word does not match".into()
            ));
        }
        Seed::from_slice(seed)
    }

    /// A seed as somebody kept it: a key file's text or a phrase.
    pub fn from_any(text: &str) -> Result<Self> {
        if is_phrase(text) { Self::from_phrase(text) } else { Self::from_text(text) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_the_standards() {
        let hex: String = Sha256::digest(LIST).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "2f5eed53a4727b4bf8880d8f3f199efc90e58503646d9ff8eff3a2ed3b24dbda");
        assert_eq!(LIST.lines().count(), 2048);
    }

    /// The test vectors of BIP 39 for 256 bits.
    #[test]
    fn the_vectors_of_the_standard() {
        let x = |w: &str, n: usize, last: &str| format!("{}{last}", format!("{w} ").repeat(n));
        let legal = "legal winner thank year wave sausage worth useful ";
        let letter = "letter advice cage absurd amount doctor acoustic avoid ";
        for (byte, want) in [
            (0x00, x("abandon", 23, "art")),
            (0xff, x("zoo", 23, "vote")),
            (0x7f, format!("{legal}{legal}legal winner thank year wave sausage worth title")),
            (0x80, format!("{letter}{letter}letter advice cage absurd amount doctor acoustic bless")),
        ] {
            let s = Seed::from_bytes([byte; 32]);
            assert_eq!(*s.to_phrase(), want);
            assert_eq!(Seed::from_phrase(&want).unwrap().as_bytes(), s.as_bytes());
        }
    }

    #[test]
    fn a_phrase_is_the_same_seed_however_it_is_written() {
        for _ in 0..50 {
            let s = Seed::generate();
            let p = s.to_phrase();
            assert_eq!(p.split(' ').count(), WORDS);
            let list: String = p.split(' ').enumerate().map(|(i, w)| format!("{}. {}\r\n", i + 1, w.to_uppercase())).collect();
            for t in [p.as_str(), &list, &format!("\n  {}\t", p.replace(' ', "   ")), &p.replace(' ', ", ")] {
                assert_eq!(Seed::from_any(t).unwrap().as_bytes(), s.as_bytes(), "{t}");
            }
            assert_eq!(Seed::from_any(&crate::util::b64url(s.as_bytes())).unwrap().as_bytes(), s.as_bytes(), "the oldest key files");
            assert_eq!(Seed::from_any(&s.to_text()).unwrap().as_bytes(), s.as_bytes());
        }
    }

    #[test]
    fn a_wrong_phrase_says_what_is_wrong() {
        let said = |t: &str| Seed::from_any(t).unwrap_err().to_string();
        let p = Seed::from_bytes([7; 32]).to_phrase();
        let w: Vec<&str> = p.split(' ').collect();
        assert!(said(&w[..23].join(" ")).contains("has 24 words, and this has 23"));
        let mut typo = w.clone();
        typo[4] = "aple";
        assert!(said(&typo.join(" ")).contains("word 5 (\"aple\")"));
        // Two in the wrong place. One such swap in 256 goes unseen: 8 bits.
        let mut swapped = w.clone();
        swapped.swap(0, 1);
        let e = said(&swapped.join(" "));
        assert!(e.contains("does not match") && !w.iter().any(|x| x.len() > 5 && e.contains(x)), "{e}");
    }
}
