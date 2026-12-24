//! Line diff shown before publishing a new version.

use similar::{ChangeTag, TextDiff};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DiffLine {
    /// `+`, `-` or ` `.
    pub op: char,
    pub text: String,
}

pub fn line_diff(old: &str, new: &str) -> Vec<DiffLine> {
    TextDiff::from_lines(old, new)
        .iter_all_changes()
        .map(|c| DiffLine {
            op: match c.tag() {
                ChangeTag::Delete => '-',
                ChangeTag::Insert => '+',
                ChangeTag::Equal => ' ',
            },
            text: c.value().trim_end_matches('\n').to_string(),
        })
        .collect()
}

/// Unified-diff hunks (three lines of context) between two texts.
pub fn hunks(old: &str, new: &str) -> Vec<String> {
    let lines = line_diff(old, new);
    let changed: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.op != ' ').map(|(i, _)| i).collect();
    let mut out = vec![];
    let mut i = 0;
    while i < changed.len() {
        let start = changed[i].saturating_sub(3);
        let mut end = (changed[i] + 4).min(lines.len());
        while i + 1 < changed.len() && changed[i + 1] <= end + 2 {
            i += 1;
            end = (changed[i] + 4).min(lines.len());
        }
        let (mut o0, mut n0) = (1, 1);
        for l in &lines[..start] {
            if l.op != '+' {
                o0 += 1;
            }
            if l.op != '-' {
                n0 += 1;
            }
        }
        let on = lines[start..end].iter().filter(|l| l.op != '+').count();
        let nn = lines[start..end].iter().filter(|l| l.op != '-').count();
        out.push(format!("@@ -{o0},{on} +{n0},{nn} @@"));
        for l in &lines[start..end] {
            out.push(format!("{}{}", l.op, l.text));
        }
        i += 1;
    }
    out
}
