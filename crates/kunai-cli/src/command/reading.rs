//! Reading, following, comparing and checking.

use super::*;

pub fn check_app_cmd(json: bool, instance: &str, key: Option<&std::path::Path>) -> Result<()> {
    let line = match key {
        Some(p) => std::fs::read_to_string(p).with_context(|| format!("reading {}", p.display()))?,
        None => release::RELEASE_KEY.to_string(),
    };
    let key = release::public_key(&line).with_context(|| match key {
        Some(p) => p.display().to_string(),
        None => "this kunai was built before there was a release key; name one with --key".into(),
    })?;
    let r = release::check_app(instance, &key)?;
    print(json, &r, |r| {
        println!("{} serves kunai {}, build {}", r.instance, shown(&r.version), r.build);
        if r.wrong.is_empty() {
            println!("  signed   the release key signed this build");
            println!("  files    all {} are the ones that were signed", r.files);
            println!("  pages    {} load those files, each by its hash, and nothing else", r.pages);
            println!("This is what it serves to this machine, now. It could serve somebody else something else.");
        }
    })?;
    let mine = env!("CARGO_PKG_VERSION");
    if r.wrong.is_empty() && r.version != mine {
        eprintln!("this kunai is {mine}: see which release is the newest");
    }
    if !r.wrong.is_empty() {
        for w in &r.wrong {
            eprintln!("WRONG  {}", shown(w));
        }
        bail!("{} does not serve a signed release: {} wrong", r.instance, plural(r.wrong.len() as u64, "thing"));
    }
    Ok(())
}

pub fn stamp_cmd(json: bool, instance: &str, pin: Option<&str>, version: Option<u64>, upgrade: bool) -> Result<()> {
    let seed = load_seed(false)?;
    let tell = |s: &stamp::Stamped| {
        for w in &s.warnings {
            eprintln!("warning: {w}");
        }
        for f in &s.failed {
            eprintln!("{}: {}", f.calendar, f.why);
        }
        let what = s.n.map_or_else(|| s.version.clone(), |n| format!("version {n}"));
        match (&s.existed_by, s.block) {
            (Some(by), Some(block)) => println!("{what}: Existed by {by}, block {block}"),
            (None, Some(block)) => println!("{what}: the proof names block {block}, which was not checked"),
            _ if s.sent => println!("{what}: sent to be stamped. Bitcoin confirms it within hours; it proves nothing until then"),
            _ => println!("{what}: Timestamp pending: it proves nothing yet"),
        }
    };
    let Some(pin) = pin else {
        if version.is_some() {
            bail!("--version needs a pin");
        }
        let all = stamp::upgrade_all(&Instance::new(instance), &seed)?;
        return print(json, &serde_json::json!({ "proofs": all }), |_| {
            if all.is_empty() {
                println!("no proof on this machine is pending");
            }
            all.iter().for_each(tell);
        });
    };
    let (l, inst) = parse_link(pin, instance)?;
    let inst = inst.with_fresh(fresh(false));
    let pin = own_pin(&inst, &l)?;
    let which = version.map_or_else(|| open::which_of(&l.target), Which::Number);
    let s = stamp::stamp(&inst, &seed, &Reader::owner(&seed, &pin, which)?, upgrade)?;
    print(json, &s, |_| tell(&s))
}

pub fn compare_cmd(json: bool, instance: &str, a: Option<&str>, b: Option<&str>) -> Result<()> {
    let [a, b] = given::all([a, b])?;
    let side = |name: &str, link: &str| -> Result<stamp::Side> {
        let (l, inst) = parse_link(link, instance)?;
        let inst = inst.with_fresh(fresh(false));
        stamp::side(&inst, &open(&inst, &l)?, l.path.as_deref().unwrap_or("")).with_context(|| format!("reading {name}"))
    };
    let c = stamp::compare(side("A", &a)?, side("B", &b)?);
    print(json, &c, |c| {
        for (name, s) in [("A", &c.a), ("B", &c.b)] {
            println!("{name}  {}", s.report.proof.line());
            println!("   version  v{}  {}", s.report.n, s.report.version);
            println!(
                "   content  {} ({}{})",
                s.content.id,
                s.content.kind,
                if s.content.read { "" } else { ", as its signer has it: the files were not read" }
            );
        }
        println!("{}", c.says);
    })?;
    if [&c.a, &c.b].iter().any(|s| s.report.proof.state == "failed") {
        bail!("a proof failed its check, so this says nothing about which block is earlier");
    }
    Ok(())
}

pub fn get_repo(json: bool, inst: &Instance, rv: &dir::RepoVersion, path: &str, output: Option<&std::path::Path>) -> Result<()> {
    if let Some(o) = output {
        if let dir::At::File(c) = dir::resolve(inst, rv, path)? {
            dir::replace_file(o, |f| dir::read_file_to(inst, &c, None, f))?;
            let v = serde_json::json!({ "path": path, "bytes": c.entry.size, "version": rv.cid.to_string() });
            return print(json, &v, |_| eprintln!("wrote {} ({} bytes, verified)", o.display(), c.entry.size));
        }
        let w = dir::write_tree(inst, Some(inst), rv, path, o)?;
        return print(json, &w, |w| {
            eprintln!(
                "wrote {}: {} files, {} directories, {} symlinks, {} (every block verified)",
                o.display(),
                w.files,
                w.dirs,
                w.symlinks,
                repo::human(w.bytes)
            )
        });
    }
    let at = dir::resolve(inst, rv, path)?;
    let v = match &at {
        _ if !json => return wait::write_plain(inst, &at, &mut std::io::stdout()),
        dir::At::File(c) => serde_json::json!({ "path": path, "kind": kunai_core::tree::kind_name(c), "size": c.entry.size, "text": wait::text_of(inst, c)? }),
        dir::At::Dir(node) => wait::entries(&dir::list(inst, node)?).into(),
    };
    print(true, &v, |_| {})
}

/// `kunai wait`: one version, or each of them given to a command.
pub fn wait_cmd(json: bool, instance: &str, link: &str, after: Option<u64>, timeout: Option<&str>, exec: Option<&str>) -> Result<()> {
    let limit = timeout.map(|t| seconds(t).with_context(|| format!("{t:?} is not a length of time: give 30s, 10m or 2h"))).transpose()?;
    let (l, inst) = parse_link(link, instance)?;
    let inst = inst.with_fresh(fresh(false));
    let mut w = wait::Waiter::new(&inst, &l, after)?;
    let path = l.path.as_deref().unwrap_or("");
    loop {
        let r = match w.next(limit.map(|l| std::time::Instant::now() + std::time::Duration::from_secs(l))) {
            Err(e) if json && exec.is_none() && e.is::<wait::TimedOut>() => {
                print(true, &serde_json::json!({ "changed": false, "n": w.after }), |_| {})?;
                return Err(e);
            }
            r => r?,
        };
        let v = wait::show(&inst, &r, path)?;
        match exec {
            Some(c) => v.run(&inst, c, json)?,
            None if json => return print(true, &v.json(&inst)?, |_| {}),
            None => {
                eprintln!("version {}", v.n());
                return v.plain(&inst, &mut std::io::stdout());
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn diff_cmd(json: bool, inst: &Instance, r: &Reader, from: Option<u64>, to: Option<u64>, path: &str, name_only: bool) -> Result<()> {
    let new = dir::open_version(inst, &to.map_or(r.clone(), |n| r.at(Which::Number(n))))?;
    // The version it was built on: the first parent of a merge.
    let old = match (from, new.record.prev) {
        (Some(n), _) => r.at(Which::Number(n)),
        (None, Some(c)) => r.at(Which::Version(c)),
        (None, None) => bail!("version {} has no previous version; pass --from", new.record.n),
    };
    let old = dir::open_version(inst, &old)?;
    let from_n = old.record.n;
    if !new.record.is_tree() || !old.record.is_tree() {
        // Single-file pins: a line diff of the two texts.
        let a = get(inst, &inst.base, &r.at(Which::Version(old.cid)))?;
        let b = get(inst, &inst.base, &r.at(Which::Version(new.cid)))?;
        let h = kunai_core::diff::hunks(&a.text, &b.text);
        return print(json, &h, |h| {
            println!("--- v{from_n}\n+++ v{}", new.record.n);
            for x in h {
                println!("{x}");
            }
        });
    }
    let a = dir::resolve(inst, &old, path);
    let b = dir::resolve(inst, &new, path);
    let mut changes = vec![];
    let mut src = |c: &kunai_core::cids::Cid| inst.block(c);
    match (a, b) {
        (Ok(dir::At::Dir(x)), Ok(dir::At::Dir(y))) => dir::diff_dirs(&mut src, &x, &y, path, &mut changes)?,
        (Ok(dir::At::File(x)), Ok(dir::At::File(y))) => {
            // A file of several chunks at the top of a link has no git ID.
            if x.entry.git != y.entry.git || x.entry.exec != y.entry.exec || x.cid != y.cid {
                changes.push(dir::Change::Modified(path.to_string(), x, y));
            }
        }
        (Ok(dir::At::File(x)), Err(_)) => changes.push(dir::Change::Deleted(path.to_string(), x)),
        (Err(_), Ok(dir::At::File(y))) => changes.push(dir::Change::Added(path.to_string(), y)),
        (Err(e), Err(_)) => return Err(e),
        _ => bail!("{path} is a directory in one version and a file in the other"),
    }
    let text = |c: &kunai_core::tree::Child| -> Result<Option<String>> {
        if c.entry.kind != kunai_core::tree::Kind::File {
            return Ok(None);
        }
        let b = dir::read_file(inst, c)?;
        Ok(kunai_core::tree::is_text(c.entry.kind, &b).then(|| String::from_utf8(b).unwrap_or_default()))
    };
    let mut out = vec![];
    for ch in &changes {
        let mut v = serde_json::json!({ "change": ch.letter().to_string(), "path": ch.path() });
        if !name_only {
            let (a, b) = match ch {
                dir::Change::Added(_, y) => (Some(String::new()), text(y)?),
                dir::Change::Deleted(_, x) => (text(x)?, Some(String::new())),
                dir::Change::Modified(_, x, y) => (text(x)?, text(y)?),
            };
            v["hunks"] = match (a, b) {
                (Some(a), Some(b)) => serde_json::json!(kunai_core::diff::hunks(&a, &b)),
                _ => serde_json::Value::Null,
            };
        }
        out.push(v);
    }
    print(json, &out, |out| {
        for v in out {
            let (c, p) = (v["change"].as_str().unwrap_or("?"), shown(v["path"].as_str().unwrap_or("?")));
            if name_only {
                println!("{c}\t{p}");
                continue;
            }
            println!("{c} {p}");
            match v["hunks"].as_array() {
                Some(h) => {
                    println!("--- a/{p}\n+++ b/{p}");
                    for x in h {
                        println!("{}", x.as_str().unwrap_or(""));
                    }
                }
                None => println!("Binary files differ"),
            }
        }
    })
}

#[derive(serde::Serialize)]
pub struct Report {
    pub source: String,
    pub pin: String,
    pub signer: String,
    pub version: String,
    pub n: u64,
    pub latest: u64,
    pub content: String,
    /// How far the content was read and checked.
    pub checked: String,
    /// The git ID that the version holds for what was opened.
    pub content_id: stamp::Content,
    /// Not a part of what `verify` proves: it says when, not whether.
    pub proof: stamp::Shown,
    /// The block that it says it was made after.
    pub after: Option<stamp::NotBefore>,
    #[serde(flatten)]
    pub whence: stamp::Whence,
    pub history: Vec<HistoryEntry>,
}

/// Verify one version from the pin ID down and open what the reader covers:
/// a single file whole, a repository's or folder's top directory.
pub fn verify_report(from: stamp::Where, r: &Reader, source: String) -> Result<Report> {
    let src = from.src;
    let rv = dir::open_version(src, r)?;
    let checked = if rv.record.is_tree() {
        match dir::resolve(src, &rv, "")? {
            dir::At::Dir(_) if rv.access.whole_pin() => "the root directory opens and matches the signed commit; files are checked when read",
            dir::At::Dir(_) => "a folder of the signed version, opened with the link's key; names above it were not checked",
            dir::At::File(c) => {
                kunai_core::tree::read_file_with(&mut |x| src.block(x), &c, &mut |_| Ok(()))?;
                "a file of the signed version, read and checked with the link's key; names above it were not checked"
            }
        }
    } else {
        get(src, "", r)?;
        "read, hash and commit checked"
    };
    Ok(Report {
        source,
        pin: rv.pin.to_string(),
        signer: rv.pin.to_string(),
        version: rv.cid.to_string(),
        n: rv.record.n,
        latest: rv.latest_n,
        content: rv.record.body_cid().to_string(),
        checked: checked.into(),
        content_id: stamp::content(src, &rv, "")?,
        proof: stamp::look(from, r, &rv),
        after: stamp::look_after(from, &rv),
        whence: stamp::whence(from, r, &rv)?,
        history: history(src, r)?,
    })
}

/// What a version says of where it comes from, and what can be checked of it
/// without a link to that.
pub fn print_whence(w: &stamp::Whence) {
    if let Some(f) = &w.forked_from {
        println!("  forked from  {}", f.line());
    }
    for s in &w.sources {
        println!("  source   {}", s.line());
        if let Some(c) = &s.content {
            println!("           git ID {c}, as this version's author says");
        }
    }
}

/// What `kunai wait` ends with when its time is up (2 is a bad command line).
pub const TIMED_OUT: u8 = 3;
