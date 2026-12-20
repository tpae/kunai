//! Link forms:
//! * latest           `<base>/p/<pin id>`
//! * version number   `<base>/p/<pin id>/v/<n>`
//! * permanent        `<base>/v/<version CID>`
//! * short            `<base>/s/<alias>`
//!
//! Private pins carry the link key as `?k=` (server decrypts) or `#k=`
//! (browser only). A trailing `/raw` forces raw text.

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
    let raw = segs.last() == Some(&"raw");
    if raw {
        segs.pop();
    }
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
    finish(target, base, raw, query, fragment)
}

fn finish(target: Target, base: Option<String>, raw: bool, query: Option<&str>, fragment: Option<&str>) -> Result<Link> {
    let qk = query.map(key_param).transpose()?.flatten();
    let fk = fragment.map(key_param).transpose()?.flatten();
    Ok(Link { target, key: qk.or(fk), key_in_fragment: qk.is_none() && fk.is_some(), base, raw })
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
