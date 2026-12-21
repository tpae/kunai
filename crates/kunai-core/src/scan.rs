//! Local secret scanning before a public publish. Warnings only.

use regex_lite::Regex;
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Finding {
    pub kind: &'static str,
    /// 1-based line number.
    pub line: usize,
}

const PATTERNS: &[(&str, &str)] = &[
    ("AWS access key ID", r"\b(AKIA|ASIA)[0-9A-Z]{16}\b"),
    ("AWS secret access key", r"(?i)aws_secret_access_key\s*[:=]\s*[A-Za-z0-9/+=]{40}"),
    ("Azure storage key", r"AccountKey=[A-Za-z0-9+/]{86}=="),
    ("GitHub token", r"\b(gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{60,})\b"),
    ("GitLab token", r"\bglpat-[A-Za-z0-9_\-]{20,}\b"),
    ("Slack token", r"\bxox[abposr]-[A-Za-z0-9-]{10,}\b"),
    ("Slack webhook", r"https://hooks\.slack\.com/services/[A-Za-z0-9/]+"),
    ("Google API key", r"\bAIza[0-9A-Za-z_\-]{35}\b"),
    ("Stripe secret key", r"\b(sk|rk)_live_[0-9A-Za-z]{20,}\b"),
    ("Anthropic API key", r"\bsk-ant-[A-Za-z0-9_\-]{20,}"),
    ("OpenAI API key", r"\bsk-(proj-|svcacct-|admin-)?[A-Za-z0-9_\-]{32,}"),
    ("Hugging Face token", r"\bhf_[A-Za-z0-9]{34,}\b"),
    ("npm token", r"\bnpm_[A-Za-z0-9]{36}\b"),
    ("PyPI token", r"\bpypi-AgEIcHlwaS5vcmc[A-Za-z0-9_\-]{50,}"),
    ("SendGrid API key", r"\bSG\.[A-Za-z0-9_\-]{22}\.[A-Za-z0-9_\-]{43}\b"),
    ("DigitalOcean token", r"\bdo[por]_v1_[a-f0-9]{64}\b"),
    ("Shopify token", r"\bshp(at|ca|pa|ss)_[a-fA-F0-9]{32}\b"),
    ("Private key", r"-----BEGIN ([A-Z]+ )?PRIVATE KEY( BLOCK)?-----"),
    ("JSON web token", r"\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}"),
    ("Password in URL", r"[a-z][a-z0-9+.-]*://[^\s:/@]+:([^\s:/@]{3,})@"),
    ("Kunai key", r"kunai-seed-v1:[A-Za-z0-9_-]{43}|(?i)KUNAI_SEED\s*[=:]\s*[A-Za-z0-9_-]{43}"),
    // Not a credential, but it hands a private pin to everyone who reads this one.
    ("Kunai private link with its key", r"/(p|v|s)/[A-Za-z0-9]+(/v/[0-9]+)?(/raw)?[?#&]k=[A-Za-z0-9_-]{43}"),
];

/// A finding of the first kind makes a finding of the second on the same
/// line redundant (an Anthropic key also has the shape of an OpenAI key).
const SUBSUMES: &[(&str, &str)] = &[("Anthropic API key", "OpenAI API key")];

fn compiled() -> &'static Vec<(&'static str, Regex)> {
    static R: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    R.get_or_init(|| PATTERNS.iter().map(|(k, p)| (*k, Regex::new(p).expect("valid pattern"))).collect())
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
                t.starts_with("Proc-Type:")
                    || t.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '+' || *c == '/').count() >= 40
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

pub fn scan(text: &str) -> Vec<Finding> {
    let mut out = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        let kinds: Vec<&'static str> = compiled()
            .iter()
            .filter(|(k, re)| re.is_match(line) && keep(k, re, line, &lines[i + 1..]))
            .map(|(k, _)| *k)
            .collect();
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
    use super::scan;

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
            (format!("see https://kunai.io/p/k51qzi5uqu5dl?k={}", r('K', 43)), "Kunai private link with its key"),
            (format!("https://kunai.io/v/bafyrei#k={}", r('K', 43)), "Kunai private link with its key"),
            (format!("https://kunai.io/p/k51qzi/v/2/raw?k={}", r('K', 43)), "Kunai private link with its key"),
        ];
        for (text, want) in &cases {
            assert_eq!(kinds(text), vec![*want], "{text}");
        }
        // Every pattern has a case.
        for (k, _) in super::PATTERNS {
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
