//! Names of entries, and their order.

use super::*;

// ---------------------------------------------------------------- names

/// Name rules: one path segment of 1 to 255 bytes of UTF-8 in NFC, with no
/// `/` or NUL, and not `.`, `..` or `.git` (in any case).
pub fn check_name(name: &str) -> Result<()> {
    let bad = |why: &str| Err(Error::Invalid(format!("bad file name {name:?}: {why}")));
    if name.is_empty() {
        return bad("empty");
    }
    if name.len() > MAX_NAME {
        return bad("longer than 255 bytes");
    }
    if name.contains('/') || name.contains('\0') {
        return bad("contains / or NUL");
    }
    if name == "." || name == ".." || name.eq_ignore_ascii_case(".git") {
        return bad("reserved");
    }
    let nfc = match is_nfc_quick(name.chars()) {
        IsNormalized::Yes => true,
        _ => unicode_normalization::UnicodeNormalization::nfc(name).eq(name.chars()),
    };
    if !nfc {
        return bad("not in Unicode NFC");
    }
    Ok(())
}

/// Normalize a file name from a file system to NFC.
pub fn nfc(name: &str) -> String {
    unicode_normalization::UnicodeNormalization::nfc(name).collect()
}

/// The form two names are compared in for uniqueness: Unicode lowercase.
pub fn fold(name: &str) -> String {
    name.to_lowercase()
}

/// Entry order rule: strictly increasing by the bytes of the name, and no
/// two names equal ignoring case.
pub(super) fn check_order<'a>(names: impl Iterator<Item = &'a str>) -> Result<()> {
    let mut prev: Option<&str> = None;
    let mut folded = std::collections::HashSet::new();
    for n in names {
        if prev.is_some_and(|p| p.as_bytes() >= n.as_bytes()) {
            return Err(Error::Invalid(format!("entries out of order or repeated at {n:?}")));
        }
        if !folded.insert(fold(n)) {
            return Err(Error::Invalid(format!("two names differ only in case: {n:?}")));
        }
        prev = Some(n);
    }
    Ok(())
}
