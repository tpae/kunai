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

use crate::pace::{self, Body, Patience};
use crate::pieces::{self, Both, Pieces};
use crate::remote_helper::Options;
use crate::remote_helper::fetch::{Listed, Session, Version};
use crate::remote_helper::gitdb::{Blob, GitDb, Spool};
use crate::remote_helper::remote::{Blocks, InstanceBlocks, Once, Src};
use crate::repo::Summary;
use anyhow::{Context, Result, anyhow, bail};
use kunai_core::build::{self, Prepared};
use kunai_core::cids::Cid;
use kunai_core::git::{self, Oid, hex};
use kunai_core::records::Finding;
use kunai_core::tree::{self, Change, Child, Fetch, PathKeys};
use kunai_core::verify::PinState;
use kunai_core::wire::MAX_HAVE;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// What became of one destination: pushed, and under which commit ID when
/// that is not the one git asked for.
pub type Pushed = std::result::Result<Option<Oid>, String>;

/// Push each `[+]<src>:<dst>` spec; one result per destination.
pub fn push(s: &mut Session, opts: &Options, specs: &[String]) -> Vec<(String, Pushed)> {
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

/// The commit `list for-push` names for main. Git compares it with what is
/// pushed and refuses anything that does not descend from it, so when the
/// latest version was removed it must be a commit this repository can have
/// built on: the newest version that remains, or the removed one in a
/// repository that still has it apart from the other.
pub fn advertised(l: &Listed) -> Result<Option<Oid>> {
    let latest = l.latest.commit;
    let main = l.main.as_ref().map(|m| m.commit);
    if main == Some(latest) {
        return Ok(main);
    }
    let has_latest = GitDb::open()?.has(&latest)?;
    Ok(match main {
        Some(m) if !has_latest || is_ancestor(&m, &latest)? => Some(m),
        None if !has_latest => None,
        _ => Some(latest),
    })
}

fn is_ancestor(a: &Oid, b: &Oid) -> Result<bool> {
    let st = std::process::Command::new("git")
        .args(["merge-base", "--is-ancestor", &hex(a), &hex(b)])
        .stderr(std::process::Stdio::null())
        .status()
        .context("running git merge-base")?;
    Ok(st.success())
}

/// One commit to publish, checked and built.
struct Draft {
    commit: Oid,
    fields: git::Fields,
    title: Option<String>,
    root: Child,
    summary: Summary,
    findings: Vec<Finding>,
}

fn short(o: &Oid) -> String {
    hex(o)[..12].to_string()
}

fn push_main(s: &mut Session, opts: &Options, src: &str, force: bool) -> Result<Option<Oid>> {
    let pin = s.pin;
    let Some((seed, index)) = s.owner.clone() else {
        if s.shared {
            bail!("this remote is a share link, which can only be read: the pin's owner pushes to kunai://<host>/<pin id> with their key");
        }
        bail!(
            "pushing to {pin} needs its key: set KUNAI_SEED or keep the key file that made the pin \
             (the pin must be one this key made)"
        )
    };
    crate::account::not_account(&seed, &pin)?;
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
    let inst_blocks = Once::new(InstanceBlocks::new(&s.base));
    let isrc = Src { blocks: &inst_blocks, fresh: s.fresh.clone() };
    let state: Option<PinState> = match inst_blocks.ipns(&pin)? {
        Some(_) => Some(kunai_core::fetch::latest(&isrc, &pin, crate::now()).map_err(|e| anyhow!("{e}"))?.0),
        None => None,
    };
    let remote_head: Option<Oid> = build::parent_commits(&seed, index, state.as_ref())?.first().copied();
    if remote_head == Some(new_tip) {
        return Ok(None);
    }
    // When the author removed the latest version, its commit is still the
    // parent of the next one, but a clone made since then has only the
    // newest version that remains.
    let removed = match &state {
        Some(st) => inst_blocks.block(&st.record.body_cid())?.is_none(),
        None => false,
    };
    let main: Option<Version> = if removed { s.newest_on_instance()? } else { None };
    let main_commit = main.as_ref().map(|m| m.commit);

    // The commits to publish: from the tip back to the pin's head, first
    // parent only, refusing merges. Reaching a root without meeting the
    // head means the push is not a fast-forward.
    let mut commits: Vec<(Oid, git::Commit)> = vec![];
    let mut cur = new_tip;
    loop {
        if Some(cur) == remote_head || Some(cur) == main_commit {
            break;
        }
        let (kind, body) =
            db.read(&cur)?.ok_or_else(|| anyhow!("commit {} is missing from this repository (a shallow clone cannot push past its boundary)", short(&cur)))?;
        if kind != "commit" {
            bail!("{src} is a {kind}, not a commit");
        }
        let c = git::parse_commit(&body).map_err(|e| anyhow!("commit {}: {e}", short(&cur)))?;
        if c.parents.len() > 1 {
            bail!("commit {} is a merge: kunai versions form a line, so merge commits are refused (kunai rule: no merges; rebase instead)", short(&cur));
        }
        let parent = c.parents.first().copied();
        commits.push((cur, c));
        match parent {
            Some(p) => cur = p,
            None => break,
        }
    }
    let Some((_, first)) = commits.last() else {
        return Ok(None);
    };
    let bottom = first.parents.first().copied();
    let reached_head = bottom.is_some() && bottom == remote_head;
    // Commits made on the newest version that remains (or, when none
    // does, one commit with no parent) are moved onto the removed one.
    let moved = removed && !reached_head && bottom == main_commit && (bottom.is_some() || commits.len() == 1);
    match remote_head {
        _ if moved => {}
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
    let mut rewritten: Vec<(Oid, Vec<u8>)> = vec![];
    if let (true, Some(h)) = (moved, remote_head) {
        rewritten = reparent(&mut commits, h);
    }
    let answer = rewritten.last().map(|(o, _)| *o);

    if let Some(st) = &state
        && !st.record.is_tree()
    {
        push_single(s, opts, &mut db, &seed, index, st, &commits)?;
        if !opts.dry_run {
            keep_rewritten(&mut db, &rewritten, remote_head)?;
        }
        return Ok(answer);
    }
    if state.is_none() {
        note(&format!("new pin {pin}: nobody else can open it until `kunai share {}/p/{pin}` makes a link", s.base));
    }
    let root_key = build::root_key(&seed, index, state.as_ref());
    let floors = kunai_core::rekey::floors(&seed, index, state.as_ref());

    // Build every version before sending anything.
    let mut blocks: HashMap<Cid, Vec<u8>> = HashMap::new();
    let (mut large, mut spool) = (Pieces::new(), Spool::default());
    // The version to build from: the latest one, or the newest that
    // remains if git has its commit, or nothing.
    let from = match (&state, &main) {
        (Some(st), _) if !removed => remote_head.map(|h| (&st.record, h)),
        // Not from a tree that is older than a re-key: its keys were locked out.
        (_, Some(m)) if floors.0.is_empty() && m.rec.enc.epoch == root_key.epoch && db.has(&m.commit)? => Some((&m.rec, m.commit)),
        _ => None,
    };
    let (mut base, mut base_tree) = match from {
        Some((rec, commit)) => {
            let root = rec.tree.ok_or_else(|| anyhow!("version {} is not a repository", rec.n))?;
            let mut src = |c: &Cid| kunai_core::fetch::Source::block(&isrc, c);
            let root = crate::repo::root_child(&mut src, &root, &seed.root_key(index, rec.enc.epoch))?;
            let t = commit_tree(&mut db, &commit)?;
            if root.entry.oid() != t {
                bail!("version {} does not match its commit {} (its tree differs)", rec.n, short(&commit));
            }
            (root, Some(t))
        }
        _ => {
            let (c, b) = tree::build_dir("", vec![], &root_key)?;
            blocks.extend(b);
            (c, None)
        }
    };
    let mut stats = TreeStats::default();
    let mut drafts: Vec<Draft> = vec![];
    for (oid, c) in &commits {
        let (mut changes, mut fresh, mut secrets) = (vec![], HashMap::new(), Secrets::default());
        let mut src = |cid: &Cid| match blocks.get(cid) {
            Some(b) => Ok(b.clone()),
            None => kunai_core::fetch::Source::block(&isrc, cid),
        };
        let mut keys = PathKeys::new(&base).starting_at(floors.clone());
        let mut found =
            Found { src: &mut src, keys: &mut keys, changes: &mut changes, blocks: &mut fresh, pieces: &mut large, spool: &mut spool, secrets: &mut secrets };
        diff(&mut db, base_tree, c.tree, "", &mut found).map_err(|e| anyhow!("commit {}: {e:#}", short(oid)))?;
        let (root, new) = tree::apply_with(&mut src, &base, &floors, changes).map_err(|e| anyhow!("commit {}: {e}", short(oid)))?;
        blocks.extend(fresh);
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
        let summary = stats.of(&mut db, &c.tree)?;
        let title = title_of(&c.fields.message);
        let findings = secrets.report(oid);
        // Catch what the builder refuses (a version record over the record
        // cap) before anything is sent.
        build::prepare_publish_commit(&seed, index, state.as_ref(), &root, title.clone(), &findings, Some(&c.fields), crate::now())
            .map_err(|e| anyhow!("commit {}: {e}", short(oid)))?;
        drafts.push(Draft { commit: *oid, fields: c.fields.clone(), title, root: root.clone(), summary, findings });
        base = root;
        base_tree = Some(c.tree);
    }

    // What the pin lacks, and the plan check, before sending anything.
    let poster = Poster::new(&s.base);
    let stock = Both(&blocks, &large);
    // Pieces in the order they lie on the disk.
    let mut later: Vec<(&Cid, u64)> = large.iter().filter(|(c, _)| !blocks.contains_key(c)).map(|(c, p)| (c, p.at())).collect();
    later.sort_by_key(|(_, at)| *at);
    let candidates: Vec<Cid> = blocks.keys().chain(later.into_iter().map(|(c, _)| c)).copied().collect();
    let mut need = vec![];
    for chunk in candidates.chunks(MAX_HAVE) {
        let v = poster.ask("/api/v1/have", &mut || Ok(build::prepare_have(&seed, index, &s.base, chunk, crate::now())?.encode()))?;
        let set: HashSet<String> =
            ["held", "staged"].iter().flat_map(|k| v[*k].as_array().cloned().unwrap_or_default()).filter_map(|c| c.as_str().map(String::from)).collect();
        need.extend(chunk.iter().filter(|c| !set.contains(&c.to_string())).copied());
    }
    let adding = crate::repo::total(&need, &stock);
    let usage = poster.ask("/api/v1/usage", &mut || Ok(build::prepare_usage(&seed.pin_key(index), &s.base, crate::now())?.encode()))?;
    for d in &drafts {
        crate::repo::precheck(&usage, &d.summary, adding).map_err(|e| anyhow!("commit {}: {e} (kunai rule: the instance's plan limits)", short(&d.commit)))?;
    }
    if opts.dry_run {
        note(&format!("dry run: {} version(s), {} block(s) to send", drafts.len(), need.len()));
        return Ok(answer);
    }

    // Upload.
    note(&format!("{} version(s): sending {} block(s), {}", drafts.len(), need.len(), crate::repo::human(adding)));
    let show: crate::repo::Progress = if progress { &crate::repo::show_progress } else { &|_, _, _, _| {} };
    let version = drafts.iter().fold(Summary::default(), |a, d| Summary {
        files: a.files.max(d.summary.files),
        bytes: a.bytes.max(d.summary.bytes),
        largest: a.largest.max(d.summary.largest),
    });
    crate::repo::stage_all(&crate::repo::Declaring { to: &poster, version }, &seed, index, &need, &stock, &usage, show)?;

    // Publish one version per commit, in order.
    let prepare = |i: usize, prev: Option<&PinState>| {
        let d = &drafts[i];
        build::prepare_publish_commit(&seed, index, prev, &d.root, d.title.clone(), &d.findings, Some(&d.fields), crate::now())
    };
    let ids: Vec<Oid> = drafts.iter().map(|d| d.commit).collect();
    publish_all(s, &poster, &usage, state, &ids, &prepare)?;
    crate::account::changed(&s.base, &seed, index);
    s.listed = None;
    keep_rewritten(&mut db, &rewritten, remote_head)?;
    Ok(answer)
}

/// Give the first of `commits` (oldest first) the parent `head`, and each
/// later one the new ID of the one before it. A signature covers the
/// parent, so it would no longer verify: it is dropped, with a notice.
/// Returns the new objects.
fn reparent(commits: &mut [(Oid, git::Commit)], head: Oid) -> Vec<(Oid, Vec<u8>)> {
    let mut parent = head;
    let mut out = vec![];
    for (oid, c) in commits {
        let kept = without_signature(&c.fields.headers);
        if kept != c.fields.headers {
            eprintln!("kunai: commit {}: its signature covers its old parent and was dropped", short(oid));
            c.fields.headers = kept;
        }
        c.parents = vec![parent];
        let f = &c.fields;
        let body = git::commit_body(&c.tree, &c.parents, &f.author, &f.committer, &f.headers, &f.message);
        *oid = git::oid_of("commit", &body);
        parent = *oid;
        out.push((*oid, body));
    }
    out
}

/// Commit header lines without `gpgsig` and `gpgsig-sha256` (whose
/// continuation lines start with a space).
fn without_signature(headers: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    let mut dropping = false;
    for line in headers.split_inclusive(|&b| b == b'\n') {
        if !line.starts_with(b" ") {
            dropping = line.starts_with(b"gpgsig ") || line.starts_with(b"gpgsig-sha256 ");
        }
        if !dropping {
            out.extend_from_slice(line);
        }
    }
    out
}

/// Put the commits that were moved onto a removed version into the local
/// repository, so that git's remote-tracking branch can name the last one.
fn keep_rewritten(db: &mut GitDb, commits: &[(Oid, Vec<u8>)], head: Option<Oid>) -> Result<()> {
    let (Some((first, _)), Some((last, _)), Some(head)) = (commits.first(), commits.last(), head) else {
        return Ok(());
    };
    let has_parent = db.has(&head)?;
    for (oid, body) in commits {
        crate::remote_helper::gitdb::write_commit(oid, body)?;
    }
    if !has_parent {
        crate::remote_helper::pack::add_shallow(&[*first])?;
    }
    eprintln!(
        "kunai: the pin's latest version (commit {}) was removed by its author or the instance, so your {} commit(s) were published on top of it with \
         new IDs, up to {}. Run `git reset --keep <remote>/main` to move your branch to them",
        short(&head),
        commits.len(),
        short(last)
    );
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
    let pin = s.pin;
    let mut meta = kunai_core::verify::open_meta(&state.record, &seed.root_key(index, state.record.enc.epoch))?;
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
        let found = build::findings("", &kunai_core::scan::scan(&String::from_utf8_lossy(&text)));
        warn(&found, &name, oid);
        let draft = build::Draft { text: &text, meta: meta.clone(), findings: found.clone() };
        build::prepare_publish(seed, index, Some(state), &draft, crate::now()).map_err(|e| anyhow!("commit {}: {e}", short(oid)))?;
        texts.push((*oid, text, meta.clone(), found));
    }
    let poster = Poster::new(&s.base);
    let usage = poster.ask("/api/v1/usage", &mut || Ok(build::prepare_usage(&seed.pin_key(index), &s.base, crate::now())?.encode()))?;
    let adding: u64 = texts.iter().map(|(_, t, ..)| t.len() as u64).sum();
    for (oid, text, ..) in &texts {
        let n = text.len() as u64;
        crate::repo::precheck(&usage, &Summary { files: 1, bytes: n, largest: n }, adding)
            .map_err(|e| anyhow!("commit {}: {e} (kunai rule: the instance's plan limits)", short(oid)))?;
    }
    if opts.dry_run {
        return Ok(());
    }
    let prepare = |i: usize, prev: Option<&PinState>| {
        let (_, text, meta, found) = &texts[i];
        build::prepare_publish(seed, index, prev, &build::Draft { text, meta: meta.clone(), findings: found.clone() }, crate::now())
    };
    let ids: Vec<Oid> = texts.iter().map(|t| t.0).collect();
    publish_all(s, &poster, &usage, Some(state.clone()), &ids, &prepare)?;
    crate::account::changed(&s.base, seed, index);
    s.listed = None;
    Ok(())
}

/// Publish one version per commit. Several go in one request, all or
/// nothing, when the instance takes batches (it says how large in
/// `usage`); a push of more commits than one batch holds sends several,
/// and a push cut short is resumed by the next.
fn publish_all(
    s: &Session,
    poster: &Poster,
    usage: &Value,
    mut prev: Option<PinState>,
    commits: &[Oid],
    prepare: &dyn Fn(usize, Option<&PinState>) -> kunai_core::Result<Prepared>,
) -> Result<()> {
    let changed = |v: Value| -> anyhow::Error {
        anyhow!(
            "the pin changed while pushing (another publish reached it first: {}); run `git pull --rebase` and push again",
            v["message"].as_str().unwrap_or("conflict")
        )
    };
    let published = |n: u64, i: usize| {
        if s.progress {
            eprintln!("kunai: version {n} published: commit {}", short(&commits[i]));
        }
    };
    let record = |seq: u64| {
        if let Some(f) = &s.fresh {
            f.seen.record(&s.pin, seq);
        }
    };
    let batch = usage["transfer"]["batch_versions"].as_u64().unwrap_or(1).max(1) as usize;
    let mut i = 0;
    let mut last = Value::Null;
    while i < commits.len() {
        let mut count = (commits.len() - i).min(batch);
        if let (true, Some(state)) = (count > 1, &prev) {
            let mut p = build::prepare_batch(state, count, &mut |k, at| prepare(i + k, Some(at)))?;
            // Records and single-file contents have a size; stay under the cap.
            while p.body.encode().len() > kunai_core::wire::MAX_BATCH_BODY && count > 1 {
                count = count.div_ceil(2);
                p = build::prepare_batch(state, count, &mut |k, at| prepare(i + k, Some(at)))?;
            }
            last = poster.send("/api/v1/publish/batch", &mut || Ok(p.body.encode().into()))?.map_err(changed)?;
            record(p.seq);
            for (k, (n, _)) in p.versions.iter().enumerate() {
                published(*n, i + k);
            }
            prev = Some(p.state);
            i += count;
            continue;
        }
        let p = prepare(i, prev.as_ref())?;
        last = poster.send("/api/v1/publish", &mut || Ok(p.body.encode().into()))?.map_err(changed)?;
        record(p.seq);
        published(p.n, i);
        i += 1;
        if i < commits.len() {
            let inst_blocks = InstanceBlocks::new(&s.base);
            let isrc = Src { blocks: &inst_blocks, fresh: s.fresh.clone() };
            let st = kunai_core::fetch::latest(&isrc, &s.pin, crate::now()).map_err(|e| anyhow!("{e}"))?.0;
            if st.version != p.version_cid {
                bail!("the pin changed while pushing; run `git pull --rebase` and push again");
            }
            prev = Some(st);
        }
    }
    crate::say_unclaimed(&last, &format!("{}/p/{}", s.base, s.pin));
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
pub struct TreeEntry {
    pub mode: String,
    pub name: Vec<u8>,
    pub oid: Oid,
}

fn read_tree(db: &mut GitDb, oid: &Oid) -> Result<Vec<TreeEntry>> {
    let (kind, body) = db.read(oid)?.ok_or_else(|| anyhow!("tree {} is missing", short(oid)))?;
    if kind != "tree" {
        bail!("{} is a {kind}, not a tree", short(oid));
    }
    parse_tree(&body).with_context(|| format!("tree {}", short(oid)))
}

/// The entries of a git tree object. The repository it is from may be a
/// stranger's.
pub fn parse_tree(body: &[u8]) -> Result<Vec<TreeEntry>> {
    let bad = || anyhow!("it is malformed");
    let mut out = vec![];
    let mut rest = body;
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

/// The scan of a push: every new or changed file of one commit, by the
/// rules of `kunai publish` and `kunai update`.
#[derive(Default)]
struct Secrets {
    /// Files read and not scanned yet: they are scanned side by side, some
    /// megabytes at a time.
    waiting: Vec<(String, Vec<u8>)>,
    bytes: usize,
    found: Vec<Finding>,
}

impl Secrets {
    const AT_ONCE: usize = 32 << 20;

    fn file(&mut self, path: &str, data: Vec<u8>) {
        self.bytes += data.len();
        self.waiting.push((path.to_string(), data));
        if self.bytes >= Self::AT_ONCE {
            self.scan();
        }
    }

    /// A file that is not in memory.
    fn large(&mut self, path: &str, data: &pieces::Content, size: u64) -> Result<()> {
        self.scan();
        self.found.extend(build::findings(path, &data.reader(size).and_then(pieces::scan)?));
        Ok(())
    }

    fn scan(&mut self) {
        let files = std::mem::take(&mut self.waiting);
        self.bytes = 0;
        for f in crate::par::map(&files, |(path, data)| build::findings(path, &crate::dir::scan_file(data))) {
            self.found.extend(f);
        }
    }

    /// Name what was found, never the secret itself. Nobody else can open
    /// the pin, so the push goes on; a share link that reaches it is
    /// refused later, from the owner's note.
    fn report(mut self, commit: &Oid) -> Vec<Finding> {
        self.scan();
        warn(&self.found, "", commit);
        self.found
    }
}

fn warn(found: &[Finding], name: &str, commit: &Oid) {
    for f in found {
        let path = if f.path.is_empty() { name } else { &f.path };
        eprintln!("kunai: warning: {}:{} looks like a {} (commit {})", kunai_core::util::shown(path), f.line, f.kind, short(commit));
    }
    if !found.is_empty() {
        eprintln!("kunai: only you can open this pin, so it is published; `kunai share` will ask before making a link that reaches this");
    }
}

/// What `diff` finds, and what it needs to seal it.
struct Found<'a, 'b> {
    src: &'a mut Fetch<'b>,
    /// Keys of the paths, from the version built on.
    keys: &'a mut PathKeys,
    changes: &'a mut Vec<Change>,
    blocks: &'a mut HashMap<Cid, Vec<u8>>,
    /// Blocks of large files, which wait in `spool`.
    pieces: &'a mut Pieces,
    spool: &'a mut Spool,
    secrets: &'a mut Secrets,
}

/// The changes that turn git tree `old` into `new`, with the blocks of
/// every changed file. Directories with equal tree IDs are skipped unread.
fn diff(db: &mut GitDb, old: Option<Oid>, new: Oid, prefix: &str, out: &mut Found) -> Result<()> {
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
            out.changes.push(Change::Delete(format!("{prefix}{}", String::from_utf8_lossy(name))));
        }
    }
    for e in &new_entries {
        let n = String::from_utf8(e.name.clone())
            .map_err(|_| anyhow!("the name {:?} in {prefix:?} is not UTF-8 (kunai rule: file names are UTF-8 in NFC)", String::from_utf8_lossy(&e.name)))?;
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
                        out.changes.push(Change::Delete(path.clone()));
                        None
                    }
                    None => None,
                };
                diff(db, old_dir, e.oid, &format!("{path}/"), out)?;
            }
            "100644" | "100755" | "120000" => {
                let blob = db.read_blob(&e.oid, &path, out.spool)?.ok_or_else(|| anyhow!("blob {} of {path} is missing", short(&e.oid)))?;
                let key = out.keys.key(out.src, &path).map_err(|err| anyhow!("{path}: {err}"))?;
                // Not a mode change of text that is published already.
                let known = before.is_some_and(|(m, o)| m.starts_with("100") && *o == e.oid);
                let c = match blob {
                    Blob::Here(data) => {
                        let (c, b) =
                            if e.mode == "120000" { tree::build_symlink(&n, &data, &key) } else { tree::build_file(&n, &data, e.mode == "100755", &key) }
                                .map_err(|err| anyhow!("{path}: {err}"))?;
                        out.blocks.extend(b);
                        if e.mode.starts_with("100") && !known {
                            out.secrets.file(&path, data);
                        }
                        c
                    }
                    Blob::Kept(..) if e.mode == "120000" => bail!("{path}: a symbolic link this long cannot be stored"),
                    Blob::Kept(data, size) => {
                        if !known {
                            out.secrets.large(&path, &data, size)?;
                        }
                        let (c, p) = pieces::file(&n, data, size, e.mode == "100755", &key, out.blocks)?;
                        out.pieces.extend(p);
                        c
                    }
                };
                out.changes.push(Change::Put(path, c));
            }
            "160000" => {
                bail!("{path} is a submodule: kunai stores files only (kunai rule: no submodules)")
            }
            m => bail!("{path} has mode {m}, which kunai cannot store (kunai rule: modes 100644, 100755, 120000 and 040000)"),
        }
    }
    Ok(())
}

/// Files, bytes and the largest file of git trees, for the plan check.
/// A subtree or blob several commits share is read or looked up once.
#[derive(Default)]
struct TreeStats {
    done: HashMap<Oid, Summary>,
    sizes: HashMap<Oid, u64>,
}

impl TreeStats {
    fn of(&mut self, db: &mut GitDb, root: &Oid) -> Result<Summary> {
        // The trees not seen before, parents first, then the sizes of
        // their blobs in one go.
        let mut trees: Vec<(Oid, Vec<TreeEntry>)> = vec![];
        let mut queued = HashSet::from([*root]);
        let mut stack = vec![*root];
        let mut blobs = vec![];
        while let Some(oid) = stack.pop() {
            if self.done.contains_key(&oid) {
                continue;
            }
            let entries = read_tree(db, &oid)?;
            for e in &entries {
                match e.mode.as_str() {
                    "40000" => {
                        if queued.insert(e.oid) {
                            stack.push(e.oid);
                        }
                    }
                    "160000" => {}
                    _ => {
                        if !self.sizes.contains_key(&e.oid) && queued.insert(e.oid) {
                            blobs.push(e.oid);
                        }
                    }
                }
            }
            trees.push((oid, entries));
        }
        self.sizes.extend(db.look_up(&blobs)?);
        let trees: HashMap<Oid, Vec<TreeEntry>> = trees.into_iter().collect();
        self.sum(&trees, root)
    }

    fn sum(&mut self, trees: &HashMap<Oid, Vec<TreeEntry>>, oid: &Oid) -> Result<Summary> {
        if let Some(s) = self.done.get(oid) {
            return Ok(*s);
        }
        let mut s = Summary::default();
        for e in trees.get(oid).ok_or_else(|| anyhow!("tree {} was not read", short(oid)))? {
            match e.mode.as_str() {
                "40000" => {
                    let sub = self.sum(trees, &e.oid)?;
                    s.files += sub.files;
                    s.bytes += sub.bytes;
                    s.largest = s.largest.max(sub.largest);
                }
                "160000" => {}
                m => {
                    let size = *self.sizes.get(&e.oid).ok_or_else(|| anyhow!("blob {} is missing", short(&e.oid)))?;
                    s.files += 1;
                    s.bytes += size;
                    if m != "120000" {
                        s.largest = s.largest.max(size);
                    }
                }
            }
        }
        self.done.insert(*oid, s);
        Ok(s)
    }
}

/// Signed POSTs to the instance, paced: a rate-limited request waits as
/// long as the instance asks (or growing pauses) and is sent again, for up
/// to `KUNAI_PUSH_WAIT` seconds (default 900) in all.
struct Poster {
    base: String,
    http: reqwest::blocking::Client,
    patience: Patience,
}

impl Poster {
    fn new(base: &str) -> Self {
        Poster {
            base: base.trim_end_matches('/').into(),
            http: crate::remote_helper::remote::client(),
            patience: Patience {
                max_wait: pace::seconds("KUNAI_PUSH_WAIT", 900),
                retries: 4,
                setting: "KUNAI_PUSH_WAIT",
                advice: "run git push again later: it resumes where it stopped",
            },
        }
    }

    /// POST a body made by `build` for every attempt: a signed command is
    /// valid for five minutes, and a wait can be longer.
    fn ask(&self, path: &str, build: &mut dyn FnMut() -> Result<Vec<u8>>) -> Result<Value> {
        use crate::repo::Signed;
        self.post(path, &mut || Ok(build()?.into()))
    }

    /// `Ok(Err(body))` for a 409 conflict.
    fn send(&self, path: &str, build: &mut dyn FnMut() -> Result<Body>) -> Result<std::result::Result<Value, Value>> {
        let url = format!("{}{path}", self.base);
        let r = self.patience.send(&mut || Ok(build()?.on(self.http.post(&url)))).with_context(|| format!("POST {path}"))?;
        let status = r.status().as_u16();
        let v: Value = pace::json(r).unwrap_or(Value::Null);
        let text = match status {
            200..=299 => return Ok(Ok(v)),
            409 => return Ok(Err(v)),
            500..=599 => format!("POST {path}: {status}: {}", v["message"].as_str().unwrap_or("server error")),
            _ => v["message"].as_str().map_or_else(|| format!("POST {path}: {status}"), String::from),
        };
        Err(pace::Refused { status, code: v["error"].as_str().map(str::to_string), text }.into())
    }
}

impl crate::repo::Signed for Poster {
    fn base(&self) -> &str {
        &self.base
    }
    fn post(&self, path: &str, build: &mut dyn FnMut() -> Result<Body>) -> Result<Value> {
        self.send(path, build)?.map_err(|v| anyhow!("409: {}", v["message"].as_str().unwrap_or("conflict")))
    }
}
