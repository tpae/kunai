//! Local secret scanning before a publish. Warnings only.

use regex_lite::Regex;
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Finding {
    pub kind: &'static str,
    /// 1-based line number.
    pub line: usize,
}

/// (kind, literals, pattern). Every match of the pattern contains one of
/// the literals, in either case: only lines with one are matched against
/// it (see [`candidates`]).
#[rustfmt::skip]
const PATTERNS: &[(&str, &[&str], &str)] = &[
    ("AWS access key ID", &["AKIA", "ASIA"], r"\b(AKIA|ASIA)[0-9A-Z]{16}\b"),
    ("AWS secret access key", &["aws_secret_access_key"], r"(?i)aws_secret_access_key\s*[:=]\s*[A-Za-z0-9/+=]{40}"),
    ("Azure storage key", &["AccountKey="], r"AccountKey=[A-Za-z0-9+/]{86}=="),
    ("GitHub token", &["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"], r"\b(gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{60,})\b"),
    ("GitLab token", &["glpat-"], r"\bglpat-[A-Za-z0-9_\-]{20,}\b"),
    ("Slack token", &["xoxa-", "xoxb-", "xoxp-", "xoxo-", "xoxs-", "xoxr-"], r"\bxox[abposr]-[A-Za-z0-9-]{10,}\b"),
    ("Slack webhook", &["hooks.slack.com"], r"https://hooks\.slack\.com/services/[A-Za-z0-9/]+"),
    ("Google API key", &["AIza"], r"\bAIza[0-9A-Za-z_\-]{35}\b"),
    ("Stripe secret key", &["k_live_"], r"\b(sk|rk)_live_[0-9A-Za-z]{20,}\b"),
    ("Anthropic API key", &["sk-ant-"], r"\bsk-ant-[A-Za-z0-9_\-]{20,}"),
    ("OpenAI API key", &["sk-"], r"\bsk-(proj-|svcacct-|admin-)?[A-Za-z0-9_\-]{32,}"),
    ("Hugging Face token", &["hf_"], r"\bhf_[A-Za-z0-9]{34,}\b"),
    ("npm token", &["npm_"], r"\bnpm_[A-Za-z0-9]{36}\b"),
    ("PyPI token", &["pypi-"], r"\bpypi-AgEIcHlwaS5vcmc[A-Za-z0-9_\-]{50,}"),
    ("SendGrid API key", &["SG."], r"\bSG\.[A-Za-z0-9_\-]{22}\.[A-Za-z0-9_\-]{43}\b"),
    ("DigitalOcean token", &["dop_v1_", "doo_v1_", "dor_v1_"], r"\bdo[por]_v1_[a-f0-9]{64}\b"),
    ("Shopify token", &["shpat_", "shpca_", "shppa_", "shpss_"], r"\bshp(at|ca|pa|ss)_[a-fA-F0-9]{32}\b"),
    ("Private key", &["PRIVATE KEY"], r"-----BEGIN ([A-Z]+ )?PRIVATE KEY( BLOCK)?-----"),
    ("JSON web token", &["eyJ"], r"\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}"),
    ("Password in URL", &["://"], r"[a-z][a-z0-9+.-]*://[^\s:/@]+:([^\s:/@]{3,})@"),
    ("Kunai key", &["kunai-seed-v1:", "kunai_seed"], r"kunai-seed-v1:[A-Za-z0-9_-]{43}|(?i)KUNAI_SEED\s*[=:]\s*[A-Za-z0-9_-]{43}"),
    // Whoever reads this pin could open the one the link is for.
    ("Kunai share link", &["/s/"], r"/s/[A-Za-z0-9_-]{43}([^A-Za-z0-9_-]|$)"),
];

/// A finding of the first kind makes a finding of the second on the same
/// line redundant (an Anthropic key also has the shape of an OpenAI key).
const SUBSUMES: &[(&str, &str)] = &[("Anthropic API key", "OpenAI API key")];

fn compiled() -> &'static Vec<(&'static str, Regex)> {
    static R: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    R.get_or_init(|| PATTERNS.iter().map(|(k, _, p)| (*k, Regex::new(p).expect("valid pattern"))).collect())
}

/// Passwords that mark a URL as an example, not a credential.
const PLACEHOLDER_PASSWORDS: &[&str] = &["pass", "password", "passwd", "pwd", "secret", "xxx", "xxxx", "***", "****"];

/// Second look at a match, for shapes that real code is full of: the
/// documented AWS example keys, a PEM header named in prose or in a parser
/// with no key under it, and `user:pass@` URLs in docs and tests.
fn keep(kind: &str, re: &Regex, line: &str, following: &[&str]) -> bool {
    match kind {
        "AWS access key ID" => re.find_iter(line).any(|m| !m.as_str().ends_with("EXAMPLE")),
        "Private key" => {
            // The key body: the rest of this line (escaped newlines), or the
            // first following line that is not blank or an armor header.
            let after = &line[re.find(line).map_or(0, |m| m.end())..];
            let body = |t: &str| {
                let t = t.trim_start_matches("\\n").trim();
                t.starts_with("Proc-Type:") || t.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '+' || *c == '/').count() >= 40
            };
            let next = following.iter().take(4).find(|l| !l.trim().is_empty() && !l.contains(": "));
            body(after) || next.is_some_and(|l| body(l))
        }
        "Password in URL" => re.captures_iter(line).any(|c| {
            let pw = c[1].to_ascii_lowercase();
            !(PLACEHOLDER_PASSWORDS.contains(&pw.as_str()) || pw.starts_with('$') || pw.starts_with('{') || pw.starts_with('<'))
        }),
        _ => true,
    }
}

/// A literal as found by its first two bytes, lowercase.
struct Literals {
    /// For each pair of bytes, whether a literal starts with it.
    starts: Vec<bool>,
    /// (literal in lowercase, index of its pattern)
    all: Vec<(Vec<u8>, usize)>,
}

fn literals() -> &'static Literals {
    static L: OnceLock<Literals> = OnceLock::new();
    L.get_or_init(|| {
        let all: Vec<(Vec<u8>, usize)> =
            PATTERNS.iter().enumerate().flat_map(|(i, (_, ls, _))| ls.iter().map(move |l| (l.to_ascii_lowercase().into_bytes(), i))).collect();
        let mut starts = vec![false; 1 << 16];
        for (l, _) in &all {
            for a in [l[0], l[0].to_ascii_uppercase()] {
                for b in [l[1], l[1].to_ascii_uppercase()] {
                    starts[(a as usize) << 8 | b as usize] = true;
                }
            }
        }
        Literals { starts, all }
    })
}

/// Where a pattern may match: (offset of a literal, bit set of patterns),
/// in one pass over the text. Files are mostly free of all of them, and a
/// pass costs far less than matching every pattern on every line.
fn candidates(text: &[u8]) -> Vec<(usize, u32)> {
    let l = literals();
    let mut out = vec![];
    for (i, w) in text.windows(2).enumerate() {
        if !l.starts[(w[0] as usize) << 8 | w[1] as usize] {
            continue;
        }
        let rest = &text[i..];
        let hit = l.all.iter().filter(|(t, _)| rest.len() >= t.len() && rest[..t.len()].eq_ignore_ascii_case(t)).fold(0u32, |m, (_, p)| m | 1 << p);
        if hit != 0 {
            out.push((i, hit));
        }
    }
    out
}

/// [`scan`] of a file's bytes: nothing if it is not text.
pub fn scan_bytes(data: &[u8]) -> Vec<Finding> {
    if data.contains(&0) {
        return vec![];
    }
    std::str::from_utf8(data).map(scan).unwrap_or_default()
}

pub fn scan(text: &str) -> Vec<Finding> {
    let found = candidates(text.as_bytes());
    if found.is_empty() {
        return vec![];
    }
    let mut out = Vec::new();
    let mut found = found.into_iter().peekable();
    let (mut at, mut number) = (0, 0);
    while let Some(&(first, _)) = found.peek() {
        // On to the line that holds the next literal.
        number += text.as_bytes()[at..first].iter().filter(|b| **b == b'\n').count();
        let start = text[..first].rfind('\n').map_or(0, |n| n + 1);
        let end = text[first..].find('\n').map_or(text.len(), |n| first + n);
        let mut may = 0;
        while let Some((_, m)) = found.next_if(|(o, _)| *o < end) {
            may |= m;
        }
        let line = text[start..].lines().next().unwrap_or("");
        let following: Vec<&str> = text.get(end + 1..).unwrap_or("").lines().take(4).collect();
        let kinds: Vec<&'static str> = compiled()
            .iter()
            .enumerate()
            .filter(|(i, (k, re))| may & 1 << i != 0 && re.is_match(line) && keep(k, re, line, &following))
            .map(|(_, (k, _))| *k)
            .collect();
        for k in &kinds {
            if SUBSUMES.iter().any(|(a, b)| b == k && kinds.contains(a)) {
                continue;
            }
            out.push(Finding { kind: k, line: number + 1 });
        }
        at = first;
    }
    out
}

/// Every pattern on every line, without the search for literals.
#[cfg(test)]
fn scan_all(text: &str) -> Vec<Finding> {
    let mut out = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        let kinds: Vec<&'static str> = compiled().iter().filter(|(k, re)| re.is_match(line) && keep(k, re, line, &lines[i + 1..])).map(|(k, _)| *k).collect();
        for k in &kinds {
            if SUBSUMES.iter().any(|(a, b)| b == k && kinds.contains(a)) {
                continue;
            }
            out.push(Finding { kind: k, line: i + 1 });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{PATTERNS, scan, scan_all};

    fn kinds(t: &str) -> Vec<&'static str> {
        scan(t).into_iter().map(|f| f.kind).collect()
    }

    /// One realistic-shaped (fake) example per pattern.
    #[test]
    fn each_pattern_fires() {
        let r = |c: char, n: usize| c.to_string().repeat(n);
        let cases: Vec<(String, &str)> = vec![
            ("key AKIAI44QH8DHBF3KP2XY here".into(), "AWS access key ID"),
            (format!("aws_secret_access_key = {}", r('a', 40)), "AWS secret access key"),
            (format!("DefaultEndpointsProtocol=https;AccountName=x;AccountKey={}==;", r('A', 86)), "Azure storage key"),
            (format!("token: ghp_{}", r('a', 36)), "GitHub token"),
            (format!("glpat-{}", r('x', 20)), "GitLab token"),
            ("xoxb-1234567890-abcdefghij".into(), "Slack token"),
            ("https://hooks.slack.com/services/T000/B000/XXXX".into(), "Slack webhook"),
            (format!("AIza{}", r('B', 35)), "Google API key"),
            (format!("sk_live_{}", r('9', 24)), "Stripe secret key"),
            (format!("ANTHROPIC_API_KEY=sk-ant-api03-{}", r('Z', 40)), "Anthropic API key"),
            (format!("OPENAI_API_KEY=sk-proj-{}", r('Q', 48)), "OpenAI API key"),
            (format!("hf_{}", r('h', 34)), "Hugging Face token"),
            (format!("//registry.npmjs.org/:_authToken=npm_{}", r('n', 36)), "npm token"),
            (format!("pypi-AgEIcHlwaS5vcmc{}", r('p', 60)), "PyPI token"),
            (format!("SG.{}.{}", r('s', 22), r('g', 43)), "SendGrid API key"),
            (format!("dop_v1_{}", r('a', 64)), "DigitalOcean token"),
            (format!("shpat_{}", r('f', 32)), "Shopify token"),
            (format!("-----BEGIN RSA PRIVATE KEY-----\nMIIEow{}", r('A', 58)), "Private key"),
            (format!("-----BEGIN PGP PRIVATE KEY BLOCK-----\nVersion: x\n\nlQOYBF{}", r('q', 50)), "Private key"),
            (format!("let k = \"-----BEGIN PRIVATE KEY-----\\nMC4CAQAw{}\\n\";", r('B', 40)), "Private key"),
            ("eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTYifQ.SflKxwRJSMeKKF2QT4fwpM".into(), "JSON web token"),
            ("postgres://app:hunter22@db.internal/app".into(), "Password in URL"),
            (format!("kunai-seed-v1:{}", r('k', 43)), "Kunai key"),
            (format!("export KUNAI_SEED={}", r('k', 43)), "Kunai key"),
            (format!("see https://kunai.io/s/{}", r('K', 43)), "Kunai share link"),
            (format!("git clone kunai://kunai.io/s/{}-", r('K', 42)), "Kunai share link"),
            (format!("https://kunai.io/s/{}/v/2/raw?x=1", r('K', 43)), "Kunai share link"),
        ];
        for (text, want) in &cases {
            assert_eq!(kinds(text), vec![*want], "{text}");
        }
        // Every pattern has a case.
        for (k, _, _) in PATTERNS {
            assert!(cases.iter().any(|(_, w)| w == k), "no case for {k}");
        }
    }

    /// Things that look a little like secrets and are not.
    #[test]
    fn ordinary_text_is_quiet() {
        let quiet = [
            "let task_id = \"task-0123456789abcdef0123456789abcdef\";",
            "https://kunai.io/p/k51qzi5uqu5dl29xojivqb788piuhvxk7ua9thbws1i3pcewzoqpg1ivwnwchl",
            "https://kunai.io/v/bafyreianakwzbvvirf6ju57ko6v747i276bs3j624j5lpxzgl7rge6x7oi",
            "git clone kunai::<share link> or https://kunai.io/s/<token>",
            "https://cdn.example/s/0123456789abcdef0123456789abcdef0123456789abcdef.js",
            "-----BEGIN PUBLIC KEY-----",
            "-----BEGIN CERTIFICATE-----",
            "git clone https://github.com/tpae/kunai.git",
            "mailto:someone@example.com",
            "ssh://git@github.com/x/y.git",
            "AKIA is the prefix of AWS access key IDs",
            "sk-short",
            "Authorization: Bearer <token>",
            "const hash = 'sha256-LdNhKDZ4rRnh0ecxtqKCVQtmZ/ZuKlnK9xUPv7nTOQA=';",
            "SELECT * FROM users WHERE id = $1;",
            // Documented examples and placeholders, as found in real crates.
            "key_id: \"AKIAIOSFODNN7EXAMPLE\".to_string(),",
            "/// -----BEGIN PRIVATE KEY-----",
            "if pem.starts_with(\"-----BEGIN PRIVATE KEY-----\") {",
            "Url::parse(\"http://user:pass@example.net/\")",
            "postgres://app:${DB_PASSWORD}@db/app",
            "https://user:<password>@host/",
        ];
        for t in quiet {
            assert!(scan(t).is_empty(), "false positive on {t}: {:?}", scan(t));
        }
    }

    /// Searching for literals first finds exactly what trying every
    /// pattern on every line finds: on every case, cut in many
    /// places, with other line ends and in the middle of a text.
    #[test]
    fn literals_miss_nothing() {
        let r = |c: char, n: usize| c.to_string().repeat(n);
        let mut cases: Vec<String> = PATTERNS
            .iter()
            .flat_map(|(_, ls, _)| ls.iter())
            .flat_map(|l| [r('a', 86), r('A', 40), r('7', 64), r('f', 32)].map(|t| format!("x {l}{t}= {t}")))
            .collect();
        cases.push(format!("AWS_Secret_Access_Key: {}\r\nkunai_SEED : {}\r\n", r('a', 40), r('k', 43)));
        cases.push(format!("AccountKey={}==\n\nSG.{}.{}\neyJ{}.eyJ{}.{}", r('A', 86), r('s', 22), r('g', 43), r('a', 12), r('b', 12), r('c', 12)));
        cases.push(format!("-----BEGIN RSA PRIVATE KEY-----\r\n\r\nMIIEow{}\n-----BEGIN PRIVATE KEY-----", r('A', 58)));
        cases.push(format!("postgres://app:hunter22@db/app sk-ant-{} https://k.io/s/{}", r('Z', 40), r('K', 43)));
        let mut found = 0;
        for c in &cases {
            // Every other byte of the mixed texts, fewer of the generated ones.
            for i in (0..=c.len()).step_by(if c.starts_with("x ") { 13 } else { 2 }) {
                for t in [c[..i].to_string(), c[i..].to_string(), format!("{}\n{}", &c[..i], &c[i..]), format!("é\n\n{}\n{c}\r\nend\n", &c[i..])] {
                    let want = scan_all(&t);
                    found += want.len();
                    assert_eq!(scan(&t), want, "{t:?}");
                }
            }
        }
        assert!(found > 1000, "{found}");
    }

    /// The part of the regex syntax the patterns use, as something to
    /// generate matching text from.
    enum Re {
        Lit(char, bool),
        Set(Vec<char>),
        Seq(Vec<Re>),
        Alt(Vec<Re>),
        Rep(Box<Re>, usize, usize),
    }

    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as usize % n
        }
    }

    /// Parse alternatives up to the end or a closing bracket. Panics on
    /// syntax it does not know, so a new pattern cannot go untested.
    fn parse(p: &mut std::iter::Peekable<std::str::Chars>, mut fold: bool) -> Re {
        let mut alts = vec![vec![]];
        while let Some(c) = p.next_if(|c| *c != ')') {
            let seq: &mut Vec<Re> = alts.last_mut().unwrap();
            match c {
                '|' => alts.push(vec![]),
                '(' => {
                    if p.next_if_eq(&'?').is_some() {
                        assert_eq!((p.next(), p.next()), (Some('i'), Some(')')), "only (?i)");
                        fold = true;
                    } else {
                        seq.push(parse(p, fold));
                        assert_eq!(p.next(), Some(')'));
                    }
                }
                '[' => {
                    let not = p.next_if_eq(&'^').is_some();
                    let mut set = vec![];
                    while let Some(c) = p.next_if(|c| *c != ']') {
                        let c = if c == '\\' { p.next().unwrap() } else { c };
                        if c == 's' && not {
                            set.extend([' ', '\t']);
                        } else if p.peek() == Some(&'-') && p.clone().nth(1) != Some(']') {
                            p.next();
                            set.extend(c..=p.next().unwrap());
                        } else {
                            set.push(c);
                        }
                    }
                    assert_eq!(p.next(), Some(']'));
                    seq.push(Re::Set(if not { ('!'..='~').chain(['é', '本']).filter(|c| !set.contains(c)).collect() } else { set }));
                }
                '\\' => match p.next().unwrap() {
                    'b' => {}
                    's' => seq.push(Re::Set(vec![' ', '\t'])),
                    c if c.is_ascii_punctuation() => seq.push(Re::Lit(c, false)),
                    c => panic!("\\{c}"),
                },
                '*' | '+' | '?' | '{' => {
                    let (lo, hi) = match c {
                        '*' => (0, 3),
                        '+' => (1, 12),
                        '?' => (0, 1),
                        _ => {
                            let n: String = std::iter::from_fn(|| p.next_if(|c| *c != '}')).collect();
                            p.next();
                            match n.split_once(',') {
                                None => (n.parse().unwrap(), n.parse().unwrap()),
                                Some((lo, "")) => (lo.parse().unwrap(), lo.parse::<usize>().unwrap() + 9),
                                Some((lo, hi)) => (lo.parse().unwrap(), hi.parse().unwrap()),
                            }
                        }
                    };
                    let last = seq.pop().unwrap();
                    seq.push(Re::Rep(Box::new(last), lo, hi));
                }
                '$' => {} // like \b: where it stands, not a character
                '^' | '.' => panic!("{c}"),
                c => seq.push(Re::Lit(c, fold)),
            }
        }
        Re::Alt(alts.into_iter().map(Re::Seq).collect())
    }

    fn generate(re: &Re, rng: &mut Rng, out: &mut String) {
        match re {
            Re::Lit(c, true) if rng.below(2) == 0 => out.push(if c.is_ascii_lowercase() { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() }),
            Re::Lit(c, _) => out.push(*c),
            Re::Set(s) => out.push(s[rng.below(s.len())]),
            Re::Seq(v) => v.iter().for_each(|r| generate(r, rng, out)),
            Re::Alt(v) => generate(&v[rng.below(v.len())], rng, out),
            Re::Rep(r, lo, hi) => (0..lo + rng.below(hi - lo + 1)).for_each(|_| generate(r, rng, out)),
        }
    }

    /// For every rule, texts generated from its own pattern: each match
    /// holds one of the rule's literals (what the search for literals
    /// rests on), and the scanner finds in it, in altered copies of it and
    /// among other rules' matches just what every pattern on every line finds.
    #[test]
    fn literals_miss_nothing_generated_from_every_rule() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let rules: Vec<Re> = PATTERNS
            .iter()
            .map(|(_, _, p)| {
                let mut it = p.chars().peekable();
                let re = parse(&mut it, false);
                assert_eq!(it.next(), None, "{p}");
                re
            })
            .collect();
        for (i, (kind, literals, _)) in PATTERNS.iter().enumerate() {
            let re = &super::compiled()[i].1;
            let (mut matched, mut fired) = (0, 0);
            for _ in 0..400 {
                let mut m = String::new();
                generate(&rules[i], &mut rng, &mut m);
                // A generated text can still miss a word boundary at its end.
                let Some(hit) = re.find(&m) else { continue };
                let lower = hit.as_str().to_ascii_lowercase();
                assert!(literals.iter().any(|l| lower.contains(&l.to_ascii_lowercase())), "{kind}: {m:?} holds no literal");
                matched += 1;
                if matched > 100 {
                    break;
                }
                let mut other = String::new();
                generate(&rules[rng.below(rules.len())], &mut rng, &mut other);
                let chars: Vec<char> = m.chars().collect();
                let at = rng.below(chars.len());
                let cut: String = chars.iter().enumerate().filter(|(j, _)| *j != at).map(|(_, c)| c).collect();
                let split: String = chars[..at].iter().chain(&['\n']).chain(&chars[at..]).collect();
                let swapped: String = chars.iter().map(|c| if c.is_ascii_lowercase() { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() }).collect();
                // Key material, so that a private key header counts.
                let body = "Q".repeat(64);
                for t in [
                    format!("{m}\n{body}"),
                    format!("é\r\n\r\nlet x = \"{m}\";\r\n{body}\r\n{other}"),
                    format!("{other} {m}\n\n{m}{other}\n"),
                    cut,
                    split,
                    swapped,
                ] {
                    let want = scan_all(&t);
                    fired += want.iter().filter(|f| f.kind == *kind).count();
                    assert_eq!(scan(&t), want, "{t:?}");
                }
            }
            assert!(matched >= 50 && fired >= 50, "{kind}: {matched} matches, {fired} findings");
        }
    }

    #[test]
    fn anthropic_key_reported_once() {
        let t = format!("sk-ant-api03-{}", "Z".repeat(60));
        assert_eq!(kinds(&t), vec!["Anthropic API key"]);
    }

    #[test]
    fn findings_carry_line_numbers() {
        let hits = scan(&format!("ok\nAKIAABCDEFGHIJKLMNOP\n\n-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA{}\n", "A".repeat(40)));
        assert_eq!(hits.iter().map(|h| (h.kind, h.line)).collect::<Vec<_>>(), vec![("AWS access key ID", 2), ("Private key", 4)]);
    }
}
