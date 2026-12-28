//! How a link reaches a command. What is on a command line can be read by
//! every user of the machine while the command runs, and a share link opens
//! what it covers. So a link can also come on standard input, for `-`, or in
//! `KUNAI_LINK`, which only the same user can see (D362).

use anyhow::{Context, Result, bail};
use kunai_core::links::{self, Target};

/// Where a link is taken from when no argument names one.
pub const ENV: &str = "KUNAI_LINK";

const NONE: &str = "give a link, - to read it from standard input, or set KUNAI_LINK";

/// The links that a command was given, in the order of its arguments.
pub fn all<const N: usize>(args: [Option<&str>; N]) -> Result<[String; N]> {
    let set = std::env::var(ENV).unwrap_or_default();
    let mut set = set.split_whitespace();
    let mut out = [const { String::new() }; N];
    for (to, arg) in out.iter_mut().zip(args) {
        *to = match arg {
            Some("-") => line()?,
            Some(l) => argument(l),
            None => set.next().context(NONE)?.to_string(),
        };
    }
    Ok(out)
}

/// A link, or a pin, that was an argument. A link is taken all the same, and
/// the first one of a run brings a word about the ways without (D393).
pub fn argument(l: &str) -> String {
    static SAID: std::sync::Once = std::sync::Once::new();
    if is_share_link(l) {
        SAID.call_once(|| {
            eprintln!(
                "kunai: every user of this machine can read a link that is an argument. Next time, with the link in a file of yours: kunai get - < link.txt; or set {ENV}."
            )
        });
    }
    l.to_string()
}

/// The links in `KUNAI_LINK`.
pub fn set() -> Result<Vec<String>> {
    let l: Vec<String> = std::env::var(ENV).unwrap_or_default().split_whitespace().map(String::from).collect();
    if l.is_empty() { bail!("KUNAI_LINK is not set") } else { Ok(l) }
}

pub fn one(arg: Option<&str>) -> Result<String> {
    all([arg]).map(|[l]| l)
}

/// The next line of standard input that is not empty.
fn line() -> Result<String> {
    let mut l = String::new();
    while l.trim().is_empty() {
        l.clear();
        if std::io::stdin().read_line(&mut l).context("reading a link from standard input")? == 0 {
            bail!("there is no link on standard input");
        }
    }
    Ok(l.trim().to_string())
}

pub fn is_share_link(s: &str) -> bool {
    matches!(links::parse(s), Ok(links::Link { target: Target::Share(..), .. }))
}

/// Whether a text has a share link somewhere in it, or what looks like one.
pub fn holds_share_link(s: &str) -> bool {
    let of_token = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    s.match_indices("/s/").any(|(i, m)| s.as_bytes()[i + m.len()..].iter().take_while(|b| of_token(**b)).count() >= 43)
}

/// For what this program starts: a link is not for it.
pub fn keep_from(c: &mut std::process::Command) -> &mut std::process::Command {
    c.env_remove(ENV)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_in_a_text_is_seen() {
        let t = kunai_core::grant::Token::generate().text();
        for s in [format!("https://a.example/s/{t}"), format!("see https://a.example/s/{t}/raw/x, please"), format!("/s/{t}")] {
            assert!(holds_share_link(&s), "{s}");
        }
        for s in ["", "docs/s/a", "/s/short", "https://a.example/p/k51/v/2"] {
            assert!(!holds_share_link(s), "{s}");
        }
    }
}
