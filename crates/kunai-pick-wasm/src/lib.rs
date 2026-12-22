//! Which files of a folder the browser leaves out unless they are ticked.

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use std::collections::BTreeMap;
use wasm_bindgen::prelude::*;

/// Why a file is left out unless it is ticked, and the path (a folder or
/// the file itself) that is left out as one.
#[derive(serde::Serialize, Debug, PartialEq, Eq, PartialOrd, Ord, Clone)]
pub struct Skip {
    pub at: String,
    pub why: &'static str,
}

const BUILD_DIRS: &[&str] = &["target", "node_modules", "__pycache__", ".venv", "venv", ".next", ".gradle", ".tox", ".parcel-cache"];
const SYSTEM: &[&str] = &[".ds_store", "thumbs.db", "desktop.ini"];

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
pub struct Picker {
    /// `.gitignore` files by the directory they are in (`""` for the root).
    rules: BTreeMap<String, Gitignore>,
}

impl Picker {
    pub fn new(ignores: &[(String, String)]) -> Self {
        let mut rules = BTreeMap::new();
        for (path, text) in ignores {
            let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
            let mut b = GitignoreBuilder::new("");
            for line in text.strip_prefix('\u{feff}').unwrap_or(text).lines() {
                let _ = b.add_line(None, line);
            }
            if let Ok(g) = b.build() {
                rules.insert(dir.to_string(), g);
            }
        }
        Picker { rules }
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

    pub fn skip(&self, path: &str) -> Option<Skip> {
        let mut end = 0;
        loop {
            let next = path[end..].find('/').map(|i| end + i);
            let (at, is_dir) = (&path[..next.unwrap_or(path.len())], next.is_some());
            let name = at.rsplit('/').next().unwrap_or(at);
            let why = if name.eq_ignore_ascii_case(".git") {
                Some("Git history")
            } else if is_dir && BUILD_DIRS.contains(&name) {
                Some("Build output")
            } else if SYSTEM.contains(&name.to_ascii_lowercase().as_str()) {
                Some("System file")
            } else if !is_dir && secret_name(name) {
                Some("May hold secrets")
            } else if self.ignored(at, is_dir) {
                Some("In .gitignore")
            } else {
                None
            };
            if let Some(why) = why {
                return Some(Skip { at: at.into(), why });
            }
            end = next? + 1;
        }
    }
}

/// `{at, why}` for each path left out, null for the others. `ignore_paths`
/// and `ignore_texts` are every `.gitignore` in the folder.
#[wasm_bindgen]
pub fn left_out(paths: Vec<String>, ignore_paths: Vec<String>, ignore_texts: Vec<String>) -> Result<JsValue, JsError> {
    let p = Picker::new(&ignore_paths.into_iter().zip(ignore_texts).collect::<Vec<_>>());
    let out: Vec<_> = paths.iter().map(|x| p.skip(x)).collect();
    serde::Serialize::serialize(&out, &serde_wasm_bindgen::Serializer::json_compatible()).map_err(|e| JsError::new(&e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &std::path::Path, files: &[(&str, &[u8])]) {
        for (p, b) in files {
            let f = root.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, b).unwrap();
        }
    }

    /// With the same ignore files, the files ticked by default are the ones
    /// the CLI reads, but for those the canvas leaves out by name.
    #[test]
    fn leaves_out_what_the_cli_does() {
        let d = tempfile::tempdir().unwrap();
        let all: &[(&str, &[u8])] = &[
            (".gitignore", b"*.log\n/dist\nsub/only-here\n!keep.log\n# note\nweird\\ name\n"),
            ("sub/.gitignore", b"!wanted.log\nlocal/\n"),
            ("a.log", b"x"),
            ("keep.log", b"x"),
            ("dist/x.js", b"x"),
            ("sub/dist/x.js", b"x"),
            ("sub/wanted.log", b"x"),
            ("sub/other.log", b"x"),
            ("sub/only-here", b"x"),
            ("sub/local/deep/f", b"x"),
            ("local/f", b"x"),
            ("weird name", b"x"),
            ("src/main.rs", b"x"),
            (".hidden", b"x"),
            (".github/workflows/ci.yml", b"x"),
            (".git/config", b"x"),
        ];
        write(d.path(), all);
        let cli: Vec<String> = kunai_cli::dir::read_dir(d.path(), true).unwrap().0.into_keys().collect();
        let ignores: Vec<_> = all.iter().filter(|(p, _)| p.ends_with(".gitignore")).map(|(p, t)| (p.to_string(), String::from_utf8(t.to_vec()).unwrap())).collect();
        let p = Picker::new(&ignores);
        let mut ours: Vec<String> = all.iter().filter(|(x, _)| p.skip(x).is_none()).map(|(x, _)| x.to_string()).collect();
        ours.sort();
        assert_eq!(ours, cli);
        assert_eq!(p.skip("dist/x.js"), Some(Skip { at: "dist".into(), why: "In .gitignore" }));
    }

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
