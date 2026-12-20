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
    ("GitHub token", r"\b(gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{60,})\b"),
    ("GitLab token", r"\bglpat-[A-Za-z0-9_\-]{20,}\b"),
    ("Slack token", r"\bxox[abposr]-[A-Za-z0-9-]{10,}\b"),
    ("Slack webhook", r"https://hooks\.slack\.com/services/[A-Za-z0-9/]+"),
    ("Google API key", r"\bAIza[0-9A-Za-z_\-]{35}\b"),
    ("Stripe secret key", r"\b(sk|rk)_live_[0-9A-Za-z]{20,}\b"),
    ("Anthropic API key", r"\bsk-ant-[A-Za-z0-9_\-]{20,}"),
    ("OpenAI API key", r"\bsk-(proj-)?[A-Za-z0-9_\-]{32,}"),
    ("Private key", r"-----BEGIN ([A-Z]+ )?PRIVATE KEY( BLOCK)?-----"),
    ("JSON web token", r"\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}"),
    ("Password in URL", r"[a-z][a-z0-9+.-]*://[^\s:/@]+:[^\s:/@]{3,}@"),
    ("Kunai seed", r"(?i)KUNAI_SEED\s*=\s*[A-Za-z0-9_-]{43}"),
];

fn compiled() -> &'static Vec<(&'static str, Regex)> {
    static R: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    R.get_or_init(|| PATTERNS.iter().map(|(k, p)| (*k, Regex::new(p).expect("valid pattern"))).collect())
}

pub fn scan(text: &str) -> Vec<Finding> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        for (kind, re) in compiled() {
            if re.is_match(line) && !out.iter().any(|f: &Finding| f.kind == *kind && f.line == i + 1) {
                out.push(Finding { kind, line: i + 1 });
            }
        }
    }
    out
}
