//! Addresses.
//!
//! A share link, the only one that opens a pin for someone else:
//! * `<base>/s/<token>`, and `<base>/s/<token>/v/<n>` for one version.
//!
//! A pin's own addresses, which only its owner can open:
//! * latest           `<base>/p/<pin id>`
//! * version number   `<base>/p/<pin id>/v/<n>`
//! * one version      `<base>/v/<version CID>`
//!
//! After any of them, `/files/<path>` and `/raw/<path>` name a path inside
//! the version and a trailing `/raw` asks for bytes. Each name of the path is
//! percent-encoded (everything but `A-Z a-z 0-9 - . _ ~`). In the app a path
//! inside the owner's own pin sits behind the `#` instead (`#/src/main.rs`),
//! so that it is not sent.

use crate::cids::{self, Cid};
use crate::grant::Token;
use crate::pinid::PinId;
use crate::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Latest(PinId),
    Number(PinId, u64),
    Version(Cid),
    /// A share link, and the version number after it.
    Share(Token, Option<u64>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub target: Target,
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

pub fn decode_name(s: &str) -> Result<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok());
            out.push(h.ok_or_else(|| Error::Link("bad percent escape".into()))?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| Error::Link("a name that is not UTF-8".into()))
}

/// Whether this host, with or without a port, is this machine: `kunai://`
/// means plain HTTP there and HTTPS everywhere else.
pub fn loopback(host: &str) -> bool {
    let h = host.rsplit_once(':').map_or(host, |(h, p)| if p.chars().all(|c| c.is_ascii_digit()) { h } else { host });
    h == "localhost" || h.starts_with("127.") || h == "[::1]"
}

/// The address git has for a pin or a share link (`kunai://<host>/<pin id>`,
/// `kunai::https://…`) as the one a browser has.
fn from_git(s: &str) -> Option<String> {
    let (scheme, rest) = match s.strip_prefix("kunai://") {
        Some(r) => (if loopback(r.split('/').next()?) { "http" } else { "https" }, r),
        None => s.strip_prefix("kunai::")?.split_once("://")?,
    };
    let (host, path) = rest.split_once('/')?;
    let pin = if path.starts_with('k') { "p/" } else { "" };
    Some(format!("{scheme}://{host}/{pin}{path}"))
}

pub fn parse(input: &str) -> Result<Link> {
    let git = from_git(input.trim());
    let s = git.as_deref().unwrap_or(input.trim());
    // A link can hold a token, so errors never repeat it.
    let bad = |m: &str| Error::Link(m.to_string());
    let (s, fragment) = s.split_once('#').map_or((s, None), |(a, f)| (a, Some(f)));
    let (s, query) = s.split_once('?').map_or((s, None), |(a, q)| (a, Some(q)));
    if [fragment, query].into_iter().flatten().any(|x| x.split('&').any(|p| p.starts_with("k="))) {
        return Err(bad("links with ?k= or #k= were made by an older kunai and no longer work; ask the owner for a share link"));
    }
    let (base, path) = if let Some(rest) = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")) {
        let scheme_len = s.len() - rest.len();
        let host_end = rest.find('/').unwrap_or(rest.len());
        (Some(s[..scheme_len + host_end].to_string()), &rest[host_end..])
    } else if s.starts_with('/') {
        (None, s)
    } else if s.starts_with("kunai.io/") {
        (Some("https://kunai.io".to_string()), &s["kunai.io".len()..])
    } else if s.starts_with('k') && !s.contains('/') {
        return Ok(Link { target: Target::Latest(PinId::parse(s)?), base: None, raw: false, path: None });
    } else if s.starts_with('b') && !s.contains('/') {
        return Ok(Link { target: Target::Version(cids::parse(s)?), base: None, raw: false, path: None });
    } else {
        return Err(bad("not a kunai link or pin ID"));
    };
    let mut segs: Vec<&str> = path.split('/').filter(|x| !x.is_empty()).collect();
    // The version part is `p/<id>`, `v/<cid>` or `s/<token>`, with `v/<n>`
    // after the first and the last.
    let head = match segs.as_slice() {
        ["p" | "s", _, "v", _, ..] => 4,
        ["p", _, ..] | ["v", _, ..] | ["s", _, ..] => 2,
        _ => return Err(bad("unknown link form")),
    };
    let rest = segs.split_off(head);
    let names = |names: &[&str]| -> Result<String> {
        let names = names.iter().map(|n| decode_name(n)).collect::<Result<Vec<_>>>()?;
        for n in &names {
            crate::tree::check_name(n).map_err(|_| bad("bad path in link"))?;
        }
        Ok(names.join("/"))
    };
    let (raw, mut path) = match rest.as_slice() {
        [] => (false, None),
        ["raw"] => (true, None),
        ["raw" | "files", n @ ..] => (rest[0] == "raw", Some(names(n)?)),
        _ => return Err(bad("unknown link form")),
    };
    if let (None, Some(f)) = (&path, fragment.and_then(|f| f.strip_prefix('/'))) {
        path = Some(names(&f.split('/').filter(|x| !x.is_empty()).collect::<Vec<_>>())?);
    }
    let number = |n: &str| n.parse::<u64>().map_err(|_| bad("bad version number"));
    let target = match segs.as_slice() {
        ["p", id] => Target::Latest(PinId::parse(id)?),
        ["p", id, "v", n] => Target::Number(PinId::parse(id)?, number(n)?),
        ["v", cid] => Target::Version(cids::parse(cid)?),
        ["s", t] => Target::Share(Token::parse(t)?, None),
        ["s", t, "v", n] => Target::Share(Token::parse(t)?, Some(number(n)?)),
        _ => return Err(bad("unknown link form")),
    };
    Ok(Link { target, base, raw, path })
}

/// The path of an address. A share link's holds its token.
pub fn path_of(t: &Target) -> String {
    match t {
        Target::Latest(p) => format!("/p/{p}"),
        Target::Number(p, n) => format!("/p/{p}/v/{n}"),
        Target::Version(c) => format!("/v/{c}"),
        Target::Share(t, None) => format!("/s/{}", t.text()),
        Target::Share(t, Some(n)) => format!("/s/{}/v/{n}", t.text()),
    }
}

pub fn format(base: &str, t: &Target) -> String {
    format!("{}{}", base.trim_end_matches('/'), path_of(t))
}
