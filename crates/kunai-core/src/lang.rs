//! A simple language guess from the first lines. Always overridable.

use crate::records::Meta;

/// Languages the guesser can return. `markdown` and `text` are prose.
pub const LANGS: &[&str] = &[
    "markdown", "text", "rust", "python", "javascript", "typescript", "go", "json", "yaml", "toml", "shell",
    "html", "css", "sql", "diff", "c", "cpp", "java", "ruby",
];

pub fn guess(text: &str) -> &'static str {
    let head: Vec<&str> = text.lines().take(60).collect();
    let first = head.iter().find(|l| !l.trim().is_empty()).map(|l| l.trim()).unwrap_or("");
    let any = |pats: &[&str]| head.iter().any(|l| pats.iter().any(|p| l.contains(p)));
    let starts = |pats: &[&str]| head.iter().any(|l| pats.iter().any(|p| l.trim_start().starts_with(p)));

    if first.starts_with("#!") {
        if first.contains("python") {
            return "python";
        }
        if first.contains("node") {
            return "javascript";
        }
        return "shell";
    }
    if first.starts_with("diff --git") || (starts(&["--- a/"]) && starts(&["+++ b/"])) || starts(&["@@ -"]) {
        return "diff";
    }
    if first.to_ascii_lowercase().starts_with("<!doctype html") || first.starts_with("<html") {
        return "html";
    }
    // A code fence at the start of a line means Markdown, whatever the fenced
    // code is: source files almost never contain one, and checking the
    // fenced lines below would call a Markdown note with a Rust block "rust".
    if head.iter().any(|l| l.trim_start().starts_with("```") || l.trim_start().starts_with("~~~")) {
        return "markdown";
    }
    let t = text.trim();
    if (t.starts_with('{') && t.ends_with('}')) || (t.starts_with('[') && t.ends_with(']') && t.contains('"')) {
        if t.contains("\":") || t.starts_with('[') {
            return "json";
        }
    }
    if starts(&["fn ", "pub fn ", "use std", "impl ", "let mut ", "#[derive", "pub struct "]) {
        return "rust";
    }
    if starts(&["package main", "func "]) && any(&["func "]) {
        return "go";
    }
    if starts(&["def ", "import ", "from ", "class "]) && any(&["def ", "self", "import "]) && !any(&[";"]) {
        return "python";
    }
    if starts(&["interface ", "type ", "export type "]) && any(&[": string", ": number"]) || any(&[": string;", ": number;"]) {
        return "typescript";
    }
    if starts(&["const ", "let ", "function ", "import ", "export ", "module.exports"]) && any(&[";", "=>", "{"]) {
        return "javascript";
    }
    if starts(&["#include"]) {
        return if any(&["std::", "class ", "namespace ", "template<"]) { "cpp" } else { "c" };
    }
    if starts(&["public class ", "package ", "import java"]) {
        return "java";
    }
    let upper = first.to_ascii_uppercase();
    if ["SELECT ", "CREATE TABLE", "INSERT INTO", "WITH ", "UPDATE ", "ALTER TABLE"].iter().any(|k| upper.starts_with(k)) {
        return "sql";
    }
    if starts(&["# ", "## ", "### ", "- [ ]", "```"]) || any(&["](http", "**"]) {
        return "markdown";
    }
    if first.starts_with('[') && first.ends_with(']') && any(&[" = "]) {
        return "toml";
    }
    if starts(&["---"]) || (head.len() > 1 && head.iter().filter(|l| !l.trim().is_empty()).all(|l| {
        let l = l.trim_start();
        l.starts_with('#') || l.starts_with("- ") || l.split_once(": ").is_some_and(|(k, _)| !k.contains(' ')) || l.ends_with(':')
    })) {
        return "yaml";
    }
    if any(&["{"]) && any(&["}"]) && head.iter().any(|l| l.trim_end().ends_with('{')) && any(&[": "]) && any(&[";"]) && !any(&["("]) {
        return "css";
    }
    "text"
}

/// Metadata for a language choice.
pub fn meta_for(lang: &str, title: Option<String>) -> Meta {
    match lang {
        "markdown" => Meta { title, mime: "text/markdown".into(), lang: None, git: crate::git::unstamped() },
        "text" | "" => Meta { title, mime: "text/plain".into(), lang: None, git: crate::git::unstamped() },
        other => Meta { title, mime: "text/plain".into(), lang: Some(other.to_string()), git: crate::git::unstamped() },
    }
}

/// The language a `Meta` describes, the inverse of `meta_for`.
pub fn lang_of(meta: &Meta) -> &str {
    if meta.mime == "text/markdown" {
        "markdown"
    } else {
        meta.lang.as_deref().unwrap_or("text")
    }
}

/// The language of a file by its name, when the name settles it.
pub fn by_name(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    Some(match ext {
        "md" | "markdown" => "markdown",
        "txt" => "text",
        "rs" => "rust",
        "py" => "python",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "ts" | "tsx" | "mts" => "typescript",
        "go" => "go",
        "json" => "json",
        "yml" | "yaml" => "yaml",
        "toml" => "toml",
        "sh" | "bash" | "zsh" => "shell",
        "html" | "htm" => "html",
        "css" => "css",
        "sql" => "sql",
        "diff" | "patch" => "diff",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" | "hh" => "cpp",
        "java" => "java",
        "rb" => "ruby",
        _ if lower == "cargo.lock" => "toml",
        _ => return None,
    })
}

/// The language a repository file is shown in: by name, else by content.
pub fn for_file(name: &str, text: &str) -> &'static str {
    by_name(name).unwrap_or_else(|| guess(text))
}

#[cfg(test)]
mod tests {
    use super::guess;
    #[test]
    fn guesses() {
        assert_eq!(guess("# Title\n\nSome *text*."), "markdown");
        assert_eq!(guess("fn main() {\n    println!(\"hi\");\n}"), "rust");
        assert_eq!(guess("def f(x):\n    return x\n"), "python");
        assert_eq!(guess("{\"a\": 1}"), "json");
        assert_eq!(guess("#!/bin/sh\necho hi"), "shell");
        assert_eq!(guess("diff --git a/x b/x\n"), "diff");
        assert_eq!(guess("package main\n\nfunc main() {}\n"), "go");
        assert_eq!(guess("SELECT * FROM t;"), "sql");
        assert_eq!(guess("just some words"), "text");
        // Markdown with fenced code is Markdown, whatever the code.
        assert_eq!(guess("# Notes\n\n```rust\nfn main() {}\n```\n"), "markdown");
        assert_eq!(guess("Run this:\n\n```\nimport os\ndef f(): pass\n```\n"), "markdown");
        assert_eq!(guess("{\"a\": \"```\"}"), "json");
    }
}
