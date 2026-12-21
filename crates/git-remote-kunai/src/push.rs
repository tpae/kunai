//! Push: each pushed commit becomes one version of the pin.
//!
//! Fast-forward only, to `main` only. Every commit is checked and built
//! before anything is sent: a refused push publishes nothing. Only the
//! changed files and the directories above them are built (unchanged
//! directories are found by git tree ID) and uploaded through the staged
//! upload flow; the commit's author, committer, extra headers and message
//! are stored as raw bytes, so the version's commit ID is the commit's.
//!
//! A push is safe to retry: blocks already staged or held are not sent
//! again, and a retry starts after the last version that was published.
//! Requests the instance rate-limits are paced and retried.

use crate::Options;
use crate::fetch::Session;
use crate::gitdb::GitDb;
use crate::remote::{Blocks, InstanceBlocks, Src};
use anyhow::{Context, Result, anyhow, bail};
use kunai_cli::repo::Summary;
use kunai_core::build::{self, Prepared};
use kunai_core::cids::Cid;
use kunai_core::git::{self, Oid, hex};
use kunai_core::tree::{self, Access, Change, Child, Sealing};
use kunai_core::verify::PinState;
use kunai_core::wire::{MAX_HAVE, MAX_STAGE_BLOCKS};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// A staging request closes at this many bytes (below the request cap).
const STAGE_BYTES: usize = 15 << 20;

/// Push each `[+]<src>:<dst>` spec; one result per destination.
pub fn push(s: &mut Session, opts: &Options, specs: &[String]) -> Vec<(String, std::result::Result<(), String>)> {
    let mut out = vec![];
    let mut main_done = false;
    for spec in specs {
        let (force, spec) = match spec.strip_prefix('+') {
            Some(r) => (true, r),
            None => (false, spec.as_str()),
        };
        let (src, dst) = spec.split_once(':').unwrap_or((spec, spec));
        let r = if dst.starts_with("refs/tags/") {
            Err("kunai pins have no tags: push only main (kunai rule: no tags)".to_string())
        } else if dst != "refs/heads/main" {
            Err(format!("a kunai pin has one branch, main: push with `git push <remote> HEAD:main` (kunai rule: main only, {dst} refused)"))
        } else if src.is_empty() {
            Err("deleting main is refused: to remove versions use `kunai unpin` (kunai rule: no deletes)".to_string())
        } else if main_done {
            Err("main was already pushed in this command".to_string())
        } else {
            main_done = true;
            push_main(s, opts, src, force).map_err(|e| format!("{e:#}"))
        };
        out.push((dst.to_string(), r));
    }
    out
}

/// One commit to publish, checked and built.
struct Draft {
    commit: Oid,
    fields: git::Fields,
    title: Option<String>,
    root: Child,
    summary: Summary,
}

fn short(o: &Oid) -> String {
    hex(o)[..12].to_string()
}

fn push_main(s: &mut Session, opts: &Options, src: &str, force: bool) -> Result<()> {
    let pin = s.url.pin;
    let Some((seed, index)) = s.owner.clone() else {
        bail!(
            "pushing to {pin} needs its key: set KUNAI_SEED or keep the key file that made the pin \
             (the pin must be one this key made)"
        )
    };
    let progress = s.progress;
    let note = |m: &str| {
        if progress {
            eprintln!("kunai: {m}");
        }
    };
    let new_tip = resolve(src)?;
    let mut db = GitDb::open()?;

    // The pin's state, read from the instance (pushes go to the instance
    // even when reads come from a gateway).
    let inst_blocks = InstanceBlocks::new(&s.url.base);
    let isrc = Src { blocks: &inst_blocks, fresh: s.fresh.clone() };
    let state: Option<PinState> = match inst_blocks.ipns(&pin)? {
        Some(_) => Some(kunai_core::fetch::latest(&isrc, &pin, kunai_cli::now()).map_err(|e| anyhow!("{e}"))?.0),
        None => None,
    };
    let remote_head: Option<Oid> = build::parent_commit(&seed, index, state.as_ref())?;
    if remote_head == Some(new_tip) {
        return Ok(());
    }

    // The commits to publish: from the tip back to the pin's head, first
    // parent only, refusing merges. Reaching a root without meeting the
    // head means the push is not a fast-forward.
    let mut commits: Vec<(Oid, git::Commit)> = vec![];
    let mut cur = new_tip;
    loop {
        if Some(cur) == remote_head {
            break;
        }
        let (kind, body) = db.read(&cur)?.ok_or_else(|| {
            anyhow!("commit {} is missing from this repository (a shallow clone cannot push past its boundary)", short(&cur))
        })?;
        if kind != "commit" {
            bail!("{src} is a {kind}, not a commit");
        }
        let c = git::parse_commit(&body).map_err(|e| anyhow!("commit {}: {e}", short(&cur)))?;
        if c.parents.len() > 1 {
            bail!(
                "commit {} is a merge: kunai versions form a line, so merge commits are refused (kunai rule: no merges; rebase instead)",
                short(&cur)
            );
        }
        let parent = c.parents.first().copied();
        commits.push((cur, c));
        match parent {
            Some(p) => cur = p,
            None => break,
        }
    }
    let reached_head = commits.last().is_none_or(|(_, c)| c.parents.first().copied() == remote_head);
    match remote_head {
        Some(h) if !reached_head => bail!(
            "{} does not build on the pin's latest version (commit {}): {}kunai accepts fast-forwards only; \
             run `git pull --rebase` (kunai rule: no force pushes, history is never rewritten)",
            short(&new_tip),
            short(&h),
            if force { "force pushes are refused; " } else { "" }
        ),
        None if commits.len() != 1 || !commits[0].1.parents.is_empty() => bail!(
            "the pin {pin} does not exist yet, and a new pin starts from a single commit with no parent: kunai does not \
             import history. Run `kunai publish <dir>` on your files, then `git clone kunai://<instance>/<pin>` and \
             push from that clone (kunai rule: no history import)"
        ),
        _ => {}
    }
    commits.reverse();

    // The pin's privacy and keys.
    if let Some(st) = &state
        && !st.record.is_tree()
    {
        return push_single(s, opts, &mut db, &seed, index, st, &commits);
    }
    let private = match &state {
        Some(st) => st.private,
        None => std::env::var("KUNAI_PRIVATE").is_ok_and(|v| v == "1"),
    };
    let generation = state.as_ref().and_then(|s| s.generation).or(private.then_some(0));
    let seal: Option<Sealing> = generation.map(|g| build::sealing(&seed, index, g));
    let keyf = |e: u64| -> kunai_core::Result<[u8; 32]> { Ok(seed.content_key(index, e)) };
    let access = if private { Access::Private { pin: *pin.public(), keys: &keyf } } else { Access::Public };

    // Build every version before sending anything.
    let mut blocks: HashMap<Cid, Vec<u8>> = HashMap::new();
    let readable = match &state {
        Some(st) => {
            let root = st.record.tree.ok_or_else(|| anyhow!("the latest version is not a repository"))?;
            let epoch = st.record.enc.as_ref().map(|e| e.epoch);
            let mut src = |c: &Cid| kunai_core::fetch::Source::block(&isrc, c);
            // A removed latest version cannot be read: build from nothing.
            kunai_cli::repo::root_child(&access, &mut src, &root, epoch).ok()
        }
        None => None,
    };
    let (mut base, mut base_tree) = match (readable, remote_head) {
        (Some(root), Some(h)) => {
            let t = commit_tree(&mut db, &h)?;
            if root.entry.oid() != t {
                bail!("the pin's latest version does not match its commit {} (its tree differs)", short(&h));
            }
            (root, Some(t))
        }
        _ => {
            let (c, b) = tree::build_dir("", vec![], seal.as_ref())?;
            blocks.extend(b);
            (c, None)
        }
    };
    let mut memo: HashMap<Oid, Summary> = HashMap::new();
    let mut drafts: Vec<Draft> = vec![];
    for (oid, c) in &commits {
        let mut changes = vec![];
        diff(&mut db, base_tree, c.tree, "", seal.as_ref(), &mut changes, &mut blocks).map_err(|e| anyhow!("commit {}: {e:#}", short(oid)))?;
        let mut src = |cid: &Cid| match blocks.get(cid) {
            Some(b) => Ok(b.clone()),
            None => kunai_core::fetch::Source::block(&isrc, cid),
        };
        let (root, new) = tree::apply(&access, seal.as_ref(), &mut src, &base, changes).map_err(|e| anyhow!("commit {}: {e}", short(oid)))?;
        blocks.extend(new);
        if root.entry.oid() != c.tree {
            bail!(
                "commit {}: kunai cannot store its tree exactly (git tree {}, kunai would make {}). kunai stores files \
                 (100644, 100755), symlinks and non-empty directories, with names in Unicode NFC that differ in more than case \
                 (kunai rule: trees must round-trip)",
                short(oid),
                short(&c.tree),
                short(&root.entry.oid())
            );
        }
        let summary = tree_stats(&mut db, &c.tree, &mut memo)?;
        let title = title_of(&c.fields.message);
        // Catch what the builder refuses (a version record over the record
        // cap) before anything is sent.
        build::prepare_publish_commit(&seed, index, state.as_ref(), &root, title.clone(), private, Some(&c.fields), kunai_cli::now())
            .map_err(|e| anyhow!("commit {}: {e}", short(oid)))?;
        drafts.push(Draft { commit: *oid, fields: c.fields.clone(), title, root: root.clone(), summary });
        base = root;
        base_tree = Some(c.tree);
    }

    // What the pin lacks, and the plan check, before sending anything.
    let poster = Poster::new(&s.url.base);
    let candidates: Vec<Cid> = blocks.keys().copied().collect();
    let mut need = vec![];
    for chunk in candidates.chunks(MAX_HAVE) {
        let body = build::prepare_have(&seed, index, &s.url.base, chunk, kunai_cli::now())?.encode();
        let v = poster.post("/api/v1/have", body)?;
        let set: HashSet<String> = ["held", "staged"]
            .iter()
            .flat_map(|k| v[*k].as_array().cloned().unwrap_or_default())
            .filter_map(|c| c.as_str().map(String::from))
            .collect();
        need.extend(chunk.iter().filter(|c| !set.contains(&c.to_string())).copied());
    }
    let adding: u64 = need.iter().map(|c| blocks[c].len() as u64).sum();
    let usage = poster.post("/api/v1/usage", build::prepare_usage(&seed.pin_key(index), &s.url.base, kunai_cli::now())?.encode())?;
    for d in &drafts {
        kunai_cli::repo::precheck(&usage, &d.summary, adding)
            .map_err(|e| anyhow!("commit {}: {e} (kunai rule: the instance's plan limits)", short(&d.commit)))?;
    }
    if opts.dry_run {
        note(&format!("dry run: {} version(s), {} block(s) to send", drafts.len(), need.len()));
        return Ok(());
    }

    // Upload.
    note(&format!("{} version(s): sending {} block(s), {}", drafts.len(), need.len(), kunai_cli::repo::human(adding)));
    let stage = |batch: &[(Cid, Vec<u8>)]| -> Result<()> {
        let body = build::prepare_stage(&seed, index, &s.url.base, batch, kunai_cli::now())?.encode();
        poster.post("/api/v1/stage", body).context("upload interrupted; run git push again to resume (staged blocks are kept for a day)")?;
        Ok(())
    };
    let mut batch: Vec<(Cid, Vec<u8>)> = vec![];
    let mut size = 0;
    for c in &need {
        let b = &blocks[c];
        if batch.len() == MAX_STAGE_BLOCKS || (size + b.len() > STAGE_BYTES && !batch.is_empty()) {
            stage(&batch)?;
            batch.clear();
            size = 0;
        }
        size += b.len();
        batch.push((*c, b.clone()));
    }
    if !batch.is_empty() {
        stage(&batch)?;
    }

    // Publish one version per commit, in order.
    let mut prev = state;
    for d in &drafts {
        let p: Prepared =
            build::prepare_publish_commit(&seed, index, prev.as_ref(), &d.root, d.title.clone(), private, Some(&d.fields), kunai_cli::now())?;
        if let Err(v) = poster.send("/api/v1/publish", p.body.encode())? {
            bail!(
                "the pin changed while pushing (another publish reached it first: {}); run `git pull --rebase` and push again",
                v["message"].as_str().unwrap_or("conflict")
            );
        }
        if let Some(f) = &s.fresh {
            f.seen.record(&pin, p.seq);
        }
        note(&format!("version {} published: commit {}", p.n, short(&d.commit)));
        let st = kunai_core::fetch::latest(&isrc, &pin, kunai_cli::now()).map_err(|e| anyhow!("{e}"))?.0;
        if st.version != p.version_cid {
            bail!("the pin changed while pushing; run `git pull --rebase` and push again");
        }
        prev = Some(st);
    }
    s.listed = None;
    Ok(())
}

/// A push to a single-file pin (one made in the browser, or with `kunai
/// publish` of one file): every commit must hold exactly the pin's one
/// file, `pin.<ext>`, mode 100644, whose bytes become the version's text.
/// Title, media type and language are kept from the latest version.
fn push_single(
    s: &mut Session,
    opts: &Options,
    db: &mut GitDb,
    seed: &kunai_core::keys::Seed,
    index: u64,
    state: &PinState,
    commits: &[(Oid, git::Commit)],
) -> Result<()> {
    let pin = s.url.pin;
    let mut meta = match (&state.record.meta, &state.record.enc) {
        (Some(m), _) => m.clone(),
        (None, Some(e)) => kunai_core::verify::open_meta(&state.record, &seed.content_key(index, e.epoch))?,
        _ => bail!("the latest version has no metadata"),
    };
    let name = git::single_file_name(&meta);
    let mut texts = vec![];
    for (oid, c) in commits {
        let entries = read_tree(db, &c.tree)?;
        let one = match entries.as_slice() {
            [e] if e.mode == "100644" && e.name == name.as_bytes() => e.oid,
            _ => bail!(
                "commit {}: the pin {pin} holds a single file, so each pushed commit must hold exactly one file, {name}, \
                 mode 100644 (kunai rule: a single-file pin stays one file; publish a repository pin for more)",
                short(oid)
            ),
        };
        let (_, text) = db.read(&one)?.ok_or_else(|| anyhow!("blob {} is missing", short(&one)))?;
        meta.git = git::unstamped();
        meta.git.author = Some(c.fields.author.clone());
        meta.git.committer = Some(c.fields.committer.clone());
        meta.git.headers = Some(c.fields.headers.clone());
        meta.git.message = Some(c.fields.message.clone());
        if git::single_file_tree(&meta, &text) != c.tree {
            bail!("commit {}: its tree is not the pin's single-file tree", short(oid));
        }
        let draft = build::Draft { text: &text, meta: meta.clone(), private: state.private };
        build::prepare_publish(seed, index, Some(state), &draft, kunai_cli::now()).map_err(|e| anyhow!("commit {}: {e}", short(oid)))?;
        texts.push((*oid, text, meta.clone()));
    }
    let poster = Poster::new(&s.url.base);
    let usage = poster.post("/api/v1/usage", build::prepare_usage(&seed.pin_key(index), &s.url.base, kunai_cli::now())?.encode())?;
    let adding: u64 = texts.iter().map(|(_, t, _)| t.len() as u64).sum();
    for (oid, text, _) in &texts {
        let n = text.len() as u64;
        kunai_cli::repo::precheck(&usage, &Summary { files: 1, bytes: n, largest: n }, adding)
            .map_err(|e| anyhow!("commit {}: {e} (kunai rule: the instance's plan limits)", short(oid)))?;
    }
    if opts.dry_run {
        return Ok(());
    }
    let inst_blocks = InstanceBlocks::new(&s.url.base);
    let isrc = Src { blocks: &inst_blocks, fresh: s.fresh.clone() };
    let mut prev = state.clone();
    for (oid, text, meta) in texts {
        let draft = build::Draft { text: &text, meta, private: state.private };
        let p = build::prepare_publish(seed, index, Some(&prev), &draft, kunai_cli::now())?;
        if let Err(v) = poster.send("/api/v1/publish", p.body.encode())? {
            bail!(
                "the pin changed while pushing (another publish reached it first: {}); run `git pull --rebase` and push again",
                v["message"].as_str().unwrap_or("conflict")
            );
        }
        if let Some(f) = &s.fresh {
            f.seen.record(&pin, p.seq);
        }
        if s.progress {
            eprintln!("kunai: version {} published: commit {}", p.n, short(&oid));
        }
        prev = kunai_core::fetch::latest(&isrc, &pin, kunai_cli::now()).map_err(|e| anyhow!("{e}"))?.0;
        if prev.version != p.version_cid {
            bail!("the pin changed while pushing; run `git pull --rebase` and push again");
        }
    }
    s.listed = None;
    Ok(())
}

/// The full object ID `rev` names.
fn resolve(rev: &str) -> Result<Oid> {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--verify", "--end-of-options", &format!("{rev}^{{commit}}")])
        .output()
        .context("running git rev-parse")?;
    if !out.status.success() {
        bail!("{rev} does not name a commit");
    }
    parse_oid(String::from_utf8_lossy(&out.stdout).trim()).ok_or_else(|| anyhow!("git rev-parse: unexpected output"))
}

fn parse_oid(s: &str) -> Option<Oid> {
    if s.len() != 40 {
        return None;
    }
    let mut o = [0u8; 20];
    for (i, b) in o.iter_mut().enumerate() {
        *b = u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(o)
}

fn commit_tree(db: &mut GitDb, commit: &Oid) -> Result<Oid> {
    let (_, body) = db.read(commit)?.ok_or_else(|| anyhow!("commit {} is missing", short(commit)))?;
    Ok(git::parse_commit(&body)?.tree)
}

/// The subject line of a commit message, as the version's title.
fn title_of(message: &[u8]) -> Option<String> {
    let line = message.split(|&b| b == b'\n').next().unwrap_or_default();
    let t: String = String::from_utf8_lossy(line).trim().chars().take(200).collect();
    (!t.is_empty()).then_some(t)
}

/// One entry of a git tree object.
struct TreeEntry {
    mode: String,
    name: Vec<u8>,
    oid: Oid,
}

fn read_tree(db: &mut GitDb, oid: &Oid) -> Result<Vec<TreeEntry>> {
    let (kind, body) = db.read(oid)?.ok_or_else(|| anyhow!("tree {} is missing", short(oid)))?;
    if kind != "tree" {
        bail!("{} is a {kind}, not a tree", short(oid));
    }
    let bad = || anyhow!("tree {} is malformed", short(oid));
    let mut out = vec![];
    let mut rest = &body[..];
    while !rest.is_empty() {
        let sp = rest.iter().position(|&b| b == b' ').ok_or_else(bad)?;
        let nul = rest.iter().position(|&b| b == 0).ok_or_else(bad)?;
        if nul < sp || rest.len() < nul + 21 {
            return Err(bad());
        }
        let mode = String::from_utf8_lossy(&rest[..sp]).into_owned();
        let name = rest[sp + 1..nul].to_vec();
        let mut id = [0u8; 20];
        id.copy_from_slice(&rest[nul + 1..nul + 21]);
        out.push(TreeEntry { mode, name, oid: id });
        rest = &rest[nul + 21..];
    }
    Ok(out)
}

/// The changes that turn git tree `old` into `new`, with the blocks of
/// every changed file. Directories with equal tree IDs are skipped unread.
fn diff(
    db: &mut GitDb,
    old: Option<Oid>,
    new: Oid,
    prefix: &str,
    seal: Option<&Sealing>,
    changes: &mut Vec<Change>,
    blocks: &mut HashMap<Cid, Vec<u8>>,
) -> Result<()> {
    if old == Some(new) {
        return Ok(());
    }
    let old_entries: HashMap<Vec<u8>, (String, Oid)> = match old {
        Some(o) => read_tree(db, &o)?.into_iter().map(|e| (e.name, (e.mode, e.oid))).collect(),
        None => HashMap::new(),
    };
    let new_entries = read_tree(db, &new)?;
    let new_names: HashSet<&[u8]> = new_entries.iter().map(|e| e.name.as_slice()).collect();
    for name in old_entries.keys() {
        if !new_names.contains(name.as_slice()) {
            // Old names were stored by kunai, so they are UTF-8.
            changes.push(Change::Delete(format!("{prefix}{}", String::from_utf8_lossy(name))));
        }
    }
    for e in &new_entries {
        let n = String::from_utf8(e.name.clone()).map_err(|_| {
            anyhow!("the name {:?} in {prefix:?} is not UTF-8 (kunai rule: file names are UTF-8 in NFC)", String::from_utf8_lossy(&e.name))
        })?;
        let path = format!("{prefix}{n}");
        let before = old_entries.get(&e.name);
        if before.is_some_and(|(m, o)| *m == e.mode && *o == e.oid) {
            continue;
        }
        match e.mode.as_str() {
            "40000" => {
                let old_dir = match before {
                    Some((m, o)) if m == "40000" => Some(*o),
                    Some(_) => {
                        changes.push(Change::Delete(path.clone()));
                        None
                    }
                    None => None,
                };
                diff(db, old_dir, e.oid, &format!("{path}/"), seal, changes, blocks)?;
            }
            "100644" | "100755" | "120000" => {
                let (kind, data) = db.read(&e.oid)?.ok_or_else(|| anyhow!("blob {} of {path} is missing", short(&e.oid)))?;
                if kind != "blob" {
                    bail!("{path} is not a blob");
                }
                let (c, b) = if e.mode == "120000" {
                    tree::build_symlink(&n, &data, seal)
                } else {
                    tree::build_file(&n, &data, e.mode == "100755", seal)
                }
                .map_err(|err| anyhow!("{path}: {err}"))?;
                blocks.extend(b);
                changes.push(Change::Put(path, c));
            }
            "160000" => bail!("{path} is a submodule: kunai stores files only (kunai rule: no submodules)"),
            m => bail!("{path} has mode {m}, which kunai cannot store (kunai rule: modes 100644, 100755, 120000 and 040000)"),
        }
    }
    Ok(())
}

/// Files, bytes and the largest file of a git tree, for the plan check.
fn tree_stats(db: &mut GitDb, oid: &Oid, memo: &mut HashMap<Oid, Summary>) -> Result<Summary> {
    if let Some(s) = memo.get(oid) {
        return Ok(*s);
    }
    let mut s = Summary::default();
    for e in read_tree(db, oid)? {
        match e.mode.as_str() {
            "40000" => {
                let sub = tree_stats(db, &e.oid, memo)?;
                s.files += sub.files;
                s.bytes += sub.bytes;
                s.largest = s.largest.max(sub.largest);
            }
            "160000" => {}
            m => {
                let (_, size) = db.info(&e.oid)?.ok_or_else(|| anyhow!("blob {} is missing", short(&e.oid)))?;
                s.files += 1;
                s.bytes += size;
                if m != "120000" {
                    s.largest = s.largest.max(size);
                }
            }
        }
    }
    memo.insert(*oid, s);
    Ok(s)
}

/// Signed POSTs to the instance, paced: a rate-limited request waits and
/// is sent again, with growing pauses, for up to `KUNAI_PUSH_WAIT`
/// seconds (default 900) in all.
struct Poster {
    base: String,
    http: reqwest::blocking::Client,
    max_wait: Duration,
}

impl Poster {
    fn new(base: &str) -> Self {
        let max = std::env::var("KUNAI_PUSH_WAIT").ok().and_then(|v| v.parse().ok()).unwrap_or(900);
        Poster { base: base.trim_end_matches('/').into(), http: crate::remote::client(), max_wait: Duration::from_secs(max) }
    }

    fn post(&self, path: &str, body: Vec<u8>) -> Result<Value> {
        match self.send(path, body)? {
            Ok(v) => Ok(v),
            Err(v) => bail!("409: {}", v["message"].as_str().unwrap_or("conflict")),
        }
    }

    /// `Ok(Err(body))` for a 409 conflict.
    fn send(&self, path: &str, body: Vec<u8>) -> Result<std::result::Result<Value, Value>> {
        let url = format!("{}{path}", self.base);
        let start = Instant::now();
        let mut pause = Duration::from_millis(500);
        let mut failures = 0;
        loop {
            let r = self.http.post(&url).header("Content-Type", "application/cbor").body(body.clone()).send();
            let wait = match r {
                Err(e) => {
                    failures += 1;
                    if failures > 4 {
                        return Err(anyhow!("POST {path}: {e}"));
                    }
                    None
                }
                Ok(r) => {
                    let status = r.status().as_u16();
                    let retry_after = r.headers().get("retry-after").and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
                    let v: Value = r.json().unwrap_or(Value::Null);
                    match status {
                        200..=299 => return Ok(Ok(v)),
                        409 => return Ok(Err(v)),
                        429 => retry_after.map(Duration::from_secs),
                        500..=599 => {
                            failures += 1;
                            if failures > 4 {
                                bail!("POST {path}: {status}: {}", v["message"].as_str().unwrap_or("server error"));
                            }
                            None
                        }
                        _ => bail!("{}", v["message"].as_str().map_or_else(|| format!("POST {path}: {status}"), String::from)),
                    }
                }
            };
            let sleep = wait.unwrap_or(pause).min(Duration::from_secs(60));
            if start.elapsed() + sleep > self.max_wait {
                bail!(
                    "the instance kept refusing requests as too frequent for {} s; run git push again later: it resumes where it stopped",
                    self.max_wait.as_secs()
                );
            }
            std::thread::sleep(sleep);
            pause = (pause * 2).min(Duration::from_secs(30));
        }
    }
}
