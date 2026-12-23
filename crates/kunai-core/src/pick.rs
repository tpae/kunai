//! Which files of a folder are left out unless they are asked for: one list
//! for the CLI and the browser's folder chooser.

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use std::collections::BTreeMap;

/// Why a file is left out unless it is ticked, and the path (a folder or
/// the file itself) that is left out as one.
#[derive(serde::Serialize, Debug, PartialEq, Eq, PartialOrd, Ord, Clone)]
pub struct Skip {
    pub at: String,
    pub why: &'static str,
}

const BUILD_DIRS: &[&str] = &["target", "node_modules", "__pycache__", ".venv", "venv", ".next", ".gradle", ".tox", ".parcel-cache"];
const SYSTEM: &[&str] = &[".ds_store", "thumbs.db", "desktop.ini"];

/// Git's own folder, which is never pinned.
pub fn is_git(name: &str) -> bool {
    name.eq_ignore_ascii_case(".git")
}

fn secret_name(n: &str) -> bool {
    let n = n.to_ascii_lowercase();
    if n == ".env" || n.starts_with(".env.") {
        return !["example", "sample", "template", "dist"].iter().any(|s| n.ends_with(s));
    }
    ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", ".netrc", ".npmrc", ".pypirc"].contains(&n.as_str())
        || [".pem", ".key", ".p12", ".pfx", ".keystore"].iter().any(|s| n.ends_with(s))
}

/// Decides which files of a folder are left out by default. Git's own
/// folder always is. Then what its `.gitignore` files name, as in the CLI,
/// and build output, system files and files whose names say they hold
/// secrets.
#[derive(Default)]
pub struct Picker {
    /// `.gitignore` files by the directory they are in (`""` for the root).
    rules: BTreeMap<String, Gitignore>,
}

impl Picker {
    /// `ignores` are (path, text) of every `.gitignore` in the folder.
    pub fn new(ignores: &[(String, String)]) -> Self {
        let mut p = Picker::default();
        for (path, text) in ignores {
            p.add(path.rsplit_once('/').map_or("", |(d, _)| d), text);
        }
        p
    }

    /// The `.gitignore` of the directory `dir`.
    pub fn add(&mut self, dir: &str, text: &str) {
        let mut b = GitignoreBuilder::new("");
        for line in text.strip_prefix('\u{feff}').unwrap_or(text).lines() {
            let _ = b.add_line(None, line);
        }
        if let Ok(g) = b.build() {
            self.rules.insert(dir.to_string(), g);
        }
    }

    /// Whether the nearest `.gitignore` with something to say about `path`
    /// excludes it.
    fn ignored(&self, path: &str, is_dir: bool) -> bool {
        let mut dir = path;
        loop {
            dir = dir.rsplit_once('/').map_or("", |(d, _)| d);
            if let Some(g) = self.rules.get(dir) {
                let rel = if dir.is_empty() { path } else { &path[dir.len() + 1..] };
                match g.matched(rel, is_dir) {
                    ignore::Match::Ignore(_) => return true,
                    ignore::Match::Whitelist(_) => return false,
                    ignore::Match::None => {}
                }
            }
            if dir.is_empty() {
                return false;
            }
        }
    }

    /// Why the file or folder at `path` is left out, whatever holds it.
    pub fn why(&self, path: &str, is_dir: bool) -> Option<&'static str> {
        let name = path.rsplit('/').next().unwrap_or(path);
        if is_git(name) {
            Some("Git history")
        } else if is_dir && BUILD_DIRS.contains(&name) {
            Some("Build output")
        } else if SYSTEM.contains(&name.to_ascii_lowercase().as_str()) {
            Some("System file")
        } else if !is_dir && secret_name(name) {
            Some("May hold secrets")
        } else if self.ignored(path, is_dir) {
            Some("In .gitignore")
        } else {
            None
        }
    }

    /// Whether the file at `path` is left out, by itself or with a folder
    /// it is in.
    pub fn skip(&self, path: &str) -> Option<Skip> {
        let mut end = 0;
        loop {
            let next = path[end..].find('/').map(|i| end + i);
            let at = &path[..next.unwrap_or(path.len())];
            if let Some(why) = self.why(at, next.is_some()) {
                return Some(Skip { at: at.into(), why });
            }
            end = next? + 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_out_by_name() {
        let p = Picker::new(&[]);
        let why = |x: &str| p.skip(x).map(|s| (s.at, s.why));
        assert_eq!(why(".git/objects/ab/cd"), Some((".git".into(), "Git history")));
        assert_eq!(why("web/node_modules/x/y.js"), Some(("web/node_modules".into(), "Build output")));
        assert_eq!(why("target/debug/app"), Some(("target".into(), "Build output")));
        assert_eq!(why("sub/.env"), Some(("sub/.env".into(), "May hold secrets")));
        assert_eq!(why("sub/.DS_Store"), Some(("sub/.DS_Store".into(), "System file")));
        for x in [".env.example", "target", "src/env.rs", "keys.rs"] {
            assert_eq!(why(x), None, "{x}");
        }
    }
}
