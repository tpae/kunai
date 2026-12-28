//! What a link says of itself: `about`, the index of a folder, the README.

use super::*;

/// What `/about` answers: nothing about the content but its kind, and no name.
pub(super) fn about(s: &AppState, link: &str, at: &At, follow: &Follow, tag: Option<bool>, ends: Option<u64>, o: &Opened) -> Response {
    let url = |p: &str| s.url(&format!("{link}{p}"));
    let dir = o.top.entry.kind == Kind::Dir;
    let kind = match (&o.found, &o.meta) {
        // A commit that git made has its own author line.
        (Found::Dir(..), Some(m)) if m.git.author.is_some() => "repository",
        (Found::Dir(..), _) => "folder",
        (Found::Small(c, b), _) if tree::is_text(c.entry.kind, b) => "text",
        _ => "file",
    };
    let mut paths = serde_json::json!({ "raw": url("/raw"), "v": url("/v/{number}"), "proof": url("/proof") });
    let mut add = |k: &str, v: String| {
        if let Some(o) = paths.as_object_mut() {
            o.insert(k.into(), v.into());
        }
    };
    if dir {
        add("file", url("/raw/{path}"));
        add("ls", url("/ls/{path}"));
        add("bundle", url("/bundle"));
    }
    let fixed = matches!(follow, Follow::Version(_));
    let wait = (!fixed).then(|| {
        add("after", url("/after/{number}"));
        serde_json::json!({
            "seconds": s.cfg.wait_max,
            "next": url(&format!("/after/{}", at.v.n)),
            "how": "GET next: it answers with the next version as soon as there is one, or 204 when the time is up; then ask again. \
                    Or GET the link with If-None-Match set to its ETag and Prefer: wait=<seconds>: 200 with the new version, or 304.",
        })
    });
    axum::Json(serde_json::json!({
        "kind": kind,
        "pin": at.v.pin,
        "version": at.v.cid,
        "number": at.v.n,
        "latest": at.latest,
        "follows": match (follow, tag) {
            (Follow::Version(_), _) => "version",
            (Follow::Latest, _) => "default branch",
            (_, Some(true)) => "tag",
            _ => "branch",
        },
        "ends": ends,
        "timestamp": at.proof.json(),
        "paths": paths,
        "wait": wait,
        "fork": o.fork,
        "forked_from": o.forked.as_ref().map(|(pin, version)| serde_json::json!({ "pin": pin, "version": version })),
        "help": s.url("/agents.txt"),
    }))
    .into_response()
}

/// A directory's README, when it is a file of one block that holds text.
pub(super) async fn readme(s: &AppState, children: &[Child]) -> Option<(String, String)> {
    let c = children.iter().find(|c| c.entry.kind == Kind::File && kunai_core::lang::is_readme(&c.entry.name))?.clone();
    let name = c.entry.name.clone();
    let bytes = blocking(s, move |src| tree::read_file(src, &c)).await.ok()?;
    (bytes.len() <= README_MAX && tree::is_text(Kind::File, &bytes)).then(|| (name, String::from_utf8(bytes).unwrap_or_default()))
}

// ---------------------------------------------------------------- listings

pub(super) fn kind_name(c: &Child) -> &'static str {
    match c.entry.kind {
        Kind::File | Kind::Chunked if c.entry.exec => "exec",
        Kind::File | Kind::Chunked => "file",
        Kind::Dir => "dir",
        Kind::Symlink => "symlink",
        Kind::Gitlink => "gitlink",
        Kind::Part => "part",
    }
}

/// A name for a line of the plain-text index: quoted, with C escapes, when
/// it holds a control character, a quote or a backslash (as git does).
pub fn quote_name(n: &str) -> String {
    if !n.chars().any(|c| c.is_control() || c == '"' || c == '\\') {
        return n.to_string();
    }
    let mut s = String::from("\"");
    for c in n.chars() {
        match c {
            '"' => s.push_str("\\\""),
            '\\' => s.push_str("\\\\"),
            '\n' => s.push_str("\\n"),
            '\t' => s.push_str("\\t"),
            c if c.is_control() => s.push_str(&format!("\\x{:02x}", c as u32)),
            c => s.push(c),
        }
    }
    s.push('"');
    s
}

/// The plain-text index of a directory: one line per entry,
/// `<kind>\t<size>\t<name>`, with `/` after a directory's name.
pub(super) fn index_text(children: &[Child]) -> String {
    let mut out = String::new();
    for c in children {
        let slash = if c.entry.kind == Kind::Dir { "/" } else { "" };
        out.push_str(&format!("{}\t{}\t{}{slash}\n", kind_name(c), c.entry.size, quote_name(&c.entry.name)));
    }
    out
}

pub(super) fn entry_json(c: &Child) -> serde_json::Value {
    serde_json::json!({
        "name": c.entry.name,
        "kind": kind_name(c),
        "size": c.entry.size,
        "cid": c.cid.to_string(),
        "git": kunai_core::git::hex(&c.entry.git),
    })
}

#[expect(clippy::indexing_slicing, reason = "an index into JSON finds null, or makes the key")]
pub(super) fn listing_json(s: &AppState, v: &VersionRow, base: &str, path: &str, o: &Opened) -> Response {
    // The root's CID and git ID are those of what the link covers.
    let mut j = serde_json::json!({ "pin": v.pin, "version": v.cid, "n": v.n, "root": o.top.cid.to_string(), "path": path });
    match &o.found {
        Found::Dir(_, children) => {
            j["kind"] = "dir".into();
            j["entries"] = children.iter().map(entry_json).collect();
        }
        Found::Small(c, _) | Found::Large(c) | Found::Gitlink(c) => {
            j["kind"] = kind_name(c).into();
            j["entry"] = entry_json(c);
            j["raw"] = s.url(&format!("{base}/raw/{}", encode_path(path))).into();
        }
    }
    axum::Json(j).into_response()
}
