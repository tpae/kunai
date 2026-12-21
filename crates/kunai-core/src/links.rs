//! Link forms:
//! * latest           `<base>/p/<pin id>`
//! * version number   `<base>/p/<pin id>/v/<n>`
//! * permanent        `<base>/v/<version CID>`
//! * short            `<base>/s/<alias>`
//!
//! Private pins carry the link key as `?k=` (server decrypts) or `#k=`
//! (browser only). A trailing `/raw` forces raw text.
//!
//! A path inside a repository version follows the version part:
//! `<version link>/files/<path>` (page, or bytes when the client does not
//! ask for HTML) and `<version link>/raw/<path>` (bytes). Each name of the
//! path is percent-encoded (everything but `A-Z a-z 0-9 - . _ ~`).

use crate::cids::{self, Cid};
use crate::pinid::PinId;
use crate::util::{b64url, key_from_b64url};
use crate::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Latest(PinId),
    Number(PinId, u64),
    Version(Cid),
    Alias(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub target: Target,
    pub key: Option<[u8; 32]>,
    pub key_in_fragment: bool,
    /// `scheme://host[:port]` when the link was a full URL.
    pub base: Option<String>,
    pub raw: bool,
    /// A path inside a repository version (decoded), when the link names one.
    pub path: Option<String>,
}

/// Percent-encode one name for a link path.
pub fn encode_name(name: &str) -> String {
    let mut s = String::with_capacity(name.len());
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

/// Percent-encode a path, name by name.
pub fn encode_path(path: &str) -> String {
    path.split('/').filter(|x| !x.is_empty()).map(encode_name).collect::<Vec<_>>().join("/")
}

fn decode_name(s: &str) -> Result<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok());
            out.push(h.ok_or_else(|| Error::Link(format!("bad escape in {s:?}")))?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| Error::Link(format!("bad name {s:?}")))
}

fn key_param(s: &str) -> Result<Option<[u8; 32]>> {
    for part in s.split('&') {
        if let Some(v) = part.strip_prefix("k=") {
            return key_from_b64url(v).map(Some);
        }
    }
    Ok(None)
}

pub fn parse(input: &str) -> Result<Link> {
    let s = input.trim();
    let bad = |m: &str| Error::Link(format!("{m}: {s}"));
    let (s, fragment) = match s.split_once('#') {
        Some((a, f)) => (a, Some(f)),
        None => (s, None),
    };
    let (s, query) = match s.split_once('?') {
        Some((a, q)) => (a, Some(q)),
        None => (s, None),
    };
    let (base, path) = if let Some(rest) = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")) {
        let scheme_len = s.len() - rest.len();
        let host_end = rest.find('/').unwrap_or(rest.len());
        (Some(s[..scheme_len + host_end].to_string()), &rest[host_end..])
    } else if s.starts_with('/') {
        (None, s)
    } else if s.starts_with("kunai.io/") {
        (Some("https://kunai.io".to_string()), &s["kunai.io".len()..])
    } else if s.starts_with('k') {
        let t = Target::Latest(PinId::parse(s)?);
        return finish(t, None, false, query, fragment);
    } else if s.starts_with('b') {
        let t = Target::Version(cids::parse(s)?);
        return finish(t, None, false, query, fragment);
    } else {
        return Err(bad("not a kunai link"));
    };
    let mut segs: Vec<&str> = path.split('/').filter(|x| !x.is_empty()).collect();
    // The version part is `p/<id>`, `p/<id>/v/<n>`, `v/<cid>` or `s/<alias>`.
    let head = match segs.as_slice() {
        ["p", _, "v", _, ..] => 4,
        ["p", _, ..] | ["v", _, ..] | ["s", _, ..] => 2,
        _ => return Err(bad("unknown link form")),
    };
    let rest = segs.split_off(head.min(segs.len()));
    let (raw, file_path) = match rest.as_slice() {
        [] => (false, None),
        ["raw"] => (true, None),
        ["raw" | "files", names @ ..] => {
            let names = names.iter().map(|n| decode_name(n)).collect::<Result<Vec<_>>>()?;
            for n in &names {
                crate::tree::check_name(n).map_err(|_| bad("bad path in link"))?;
            }
            (rest[0] == "raw", Some(names.join("/")))
        }
        _ => return Err(bad("unknown link form")),
    };
    let target = match segs.as_slice() {
        ["p", id] => Target::Latest(PinId::parse(id)?),
        ["p", id, "v", n] => {
            let n: u64 = n.parse().map_err(|_| bad("bad version number"))?;
            Target::Number(PinId::parse(id)?, n)
        }
        ["v", cid] => Target::Version(cids::parse(cid)?),
        ["s", alias] => Target::Alias(alias.to_string()),
        _ => return Err(bad("unknown link form")),
    };
    let mut l = finish(target, base, raw, query, fragment)?;
    l.path = file_path;
    Ok(l)
}

fn finish(target: Target, base: Option<String>, raw: bool, query: Option<&str>, fragment: Option<&str>) -> Result<Link> {
    let qk = query.map(key_param).transpose()?.flatten();
    let fk = fragment.map(key_param).transpose()?.flatten();
    Ok(Link { target, key: qk.or(fk), key_in_fragment: qk.is_none() && fk.is_some(), base, raw, path: None })
}

pub fn path_of(t: &Target) -> String {
    match t {
        Target::Latest(p) => format!("/p/{p}"),
        Target::Number(p, n) => format!("/p/{p}/v/{n}"),
        Target::Version(c) => format!("/v/{c}"),
        Target::Alias(a) => format!("/s/{a}"),
    }
}

/// Format a link. `fragment` selects the browser-only `#k=` form.
pub fn format(base: &str, t: &Target, key: Option<&[u8; 32]>, fragment: bool) -> String {
    let mut s = format!("{}{}", base.trim_end_matches('/'), path_of(t));
    if let Some(k) = key {
        s.push_str(if fragment { "#k=" } else { "?k=" });
        s.push_str(&b64url(k));
    }
    s
}
