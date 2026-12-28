//! What a push is asked to do: the refs it moves, and which of them it may.

use super::*;

/// One name to move: from what git was told it is, to what is pushed.
#[derive(Clone, Debug)]
pub(super) struct Move {
    pub(super) name: String,
    pub(super) force: bool,
    pub(super) from: Option<Oid>,
    /// `None` deletes the name.
    pub(super) to: Option<Target>,
}

/// What a name will point at.
#[derive(Clone, Debug)]
pub(super) struct Target {
    pub(super) id: Oid,
    pub(super) tags: Vec<Vec<u8>>,
    /// The object at the end of the tags, and whether it is no commit.
    pub(super) end: Oid,
    pub(super) what: Option<String>,
}

/// Push each `[+]<src>:<dst>` spec; one result for each name.
pub fn push(s: &mut Session, opts: &Options, specs: &[String]) -> Vec<(String, Pushed)> {
    let mut out: Vec<(String, Pushed)> = vec![];
    let mut moves = vec![];
    match prepare(s, specs, &mut moves, &mut out) {
        Ok(_) if moves.is_empty() || opts.atomic && out.iter().any(|(_, r)| r.is_err()) => {
            out.extend(moves.into_iter().map(|m| (m.name, Err("refused with the others (--atomic)".into()))));
        }
        Ok(db) => {
            let all: Vec<String> = moves.iter().map(|m| m.name.clone()).collect();
            match send(s, opts, moves, db) {
                Ok(mut refused) => {
                    let one = opts.atomic && !refused.is_empty();
                    for n in all {
                        let r = match refused.remove(&n) {
                            Some(why) => Err(why),
                            None if one => Err("refused with the others (--atomic)".into()),
                            None => Ok(()),
                        };
                        out.push((n, r));
                    }
                }
                Err(e) => out.extend(all.into_iter().map(|n| (n, Err(format!("{e:#}"))))),
            }
        }
        Err(e) => {
            let done: HashSet<String> = out.iter().map(|(n, _)| n.clone()).collect();
            let names = specs.iter().map(|s| dst(s).to_string()).filter(|n| !done.contains(n));
            out.extend(names.map(|n| (n, Err(format!("{e:#}")))).collect::<Vec<_>>());
        }
    }
    out
}

pub(super) fn dst(spec: &str) -> &str {
    let spec = spec.strip_prefix('+').unwrap_or(spec);
    spec.split_once(':').map_or(spec, |(_, d)| d)
}

/// What each spec asks for, and what can be refused without the instance.
pub(super) fn prepare(s: &mut Session, specs: &[String], moves: &mut Vec<Move>, out: &mut Vec<(String, Pushed)>) -> Result<GitDb> {
    let pin = s.pin;
    let Some((seed, _)) = s.owner.clone() else {
        if s.shared {
            bail!("this remote is a share link, which can only be read: the pin's owner pushes to kunai://<host>/<pin id> with their key");
        }
        bail!(
            "pushing to {pin} needs its key: set KUNAI_SEED or keep the key file that made the pin \
             (the pin must be one this key made)"
        )
    };
    crate::account::not_account(&seed, &pin)?;
    s.list()?;
    let mut db = GitDb::open()?;
    for spec in specs {
        let force = spec.starts_with('+');
        let plain = spec.strip_prefix('+').unwrap_or(spec);
        let (src, name) = plain.split_once(':').unwrap_or((plain, plain));
        let from = s.listed.as_ref().and_then(|l| l.line(name)).map(|l| l.to.id);
        let r = (|| {
            if moves.iter().any(|m: &Move| m.name == name) {
                bail!("{} is pushed twice in this command", shown(name));
            }
            check_ref(name)?;
            let to = if src.is_empty() { None } else { Some(target(&mut db, src, name)?) };
            Ok(Move { name: name.into(), force, from, to })
        })();
        match r {
            Ok(m) => moves.push(m),
            Err(e) => out.push((name.into(), Err(format!("{e:#}")))),
        }
    }
    Ok(db)
}

/// The object `src` names, through its tag objects.
pub(super) fn target(db: &mut GitDb, src: &str, name: &str) -> Result<Target> {
    let id = db.resolve(src)?.ok_or_else(|| anyhow!("{src} names nothing here"))?;
    let (mut end, mut tags) = (id, vec![]);
    let kind = loop {
        let kind = db.kind(&end)?.ok_or_else(|| anyhow!("object {} is missing from this repository", short(&end)))?;
        if kind != "tag" {
            break kind;
        }
        let (_, body) = db.read(&end)?.ok_or_else(|| anyhow!("tag {} is missing", short(&end)))?;
        end = tag_target(&body)?.0;
        tags.push(body);
    };
    if name.starts_with(BRANCHES) && (kind != "commit" || !tags.is_empty()) {
        bail!("a branch points at a commit, and {src} is a {}", if tags.is_empty() { kind.as_str() } else { "tag object" });
    }
    Ok(Target { id, tags, end, what: (kind != "commit").then_some(kind) })
}

/// The plan and what the pin stores.
pub(super) fn usage(poster: &Poster, seed: &Seed, index: u64, base: &str) -> Result<Value> {
    poster.ask("/api/v1/usage", &mut || Ok(build::prepare_usage(&seed.pin_key(index), base, crate::now())?.encode()))
}

/// How far back a push looks for what is there before it asks git to.
pub(super) const NEAR: usize = 64;

/// The commits between `wants` and `base`, parents first, if every way back
/// from `wants` comes to `base` within [`NEAR`] commits. Then all of them
/// build on `base`, so it reaches none of them. Anything else is `None`,
/// and git finds out: starting it takes longer than reading a few commits.
pub(super) fn above(db: &mut GitDb, wants: &[Oid], base: &Oid) -> Result<Option<Vec<Oid>>> {
    let (mut out, mut seen) = (vec![], HashSet::from([*base]));
    let mut todo: Vec<(Oid, bool)> = wants.iter().rev().map(|w| (*w, false)).collect();
    while let Some((id, done)) = todo.pop() {
        if done {
            out.push(id);
            continue;
        }
        if !seen.insert(id) {
            continue;
        }
        let Some((_, body)) = db.read(&id)?.filter(|(kind, _)| kind == "commit") else { return Ok(None) };
        let Ok(c) = git::parse_commit(&body) else { return Ok(None) };
        if c.parents.is_empty() || seen.len() > NEAR {
            return Ok(None);
        }
        todo.push((id, true));
        todo.extend(c.parents.iter().rev().map(|p| (*p, false)));
    }
    Ok(Some(out))
}

pub(super) fn is_ancestor(db: &mut GitDb, a: &Oid, b: &Oid) -> Result<bool> {
    if above(db, &[*b], a)?.is_some() {
        return Ok(true);
    }
    let st = Command::new("git").args(["merge-base", "--is-ancestor", &hex(a), &hex(b)]).stderr(Stdio::null()).status().context("running git merge-base")?;
    Ok(st.success())
}

/// Why git's rules do not allow a move, if they do not.
pub(super) fn refuse(db: &mut GitDb, m: &Move, is_default: bool) -> Result<Option<String>> {
    let name = shown(&m.name);
    let Some(to) = &m.to else {
        return Ok(is_default.then(|| {
            format!("{name} is the default branch and cannot be deleted: make another one the default first, with `kunai branches <pin> --default <name>`")
        }));
    };
    let Some(old) = m.from.as_ref().filter(|o| **o != to.id) else { return Ok(None) };
    if m.name.starts_with(TAGS) {
        return Ok((!m.force).then(|| "already exists: a tag moves only when forced".into()));
    }
    let commits = to.what.is_none() && to.tags.is_empty() && db.kind(old)?.is_some_and(|k| k == "commit");
    let forward = commits && is_ancestor(db, old, &to.end)?;
    Ok(if forward {
        None
    } else if is_default {
        Some(format!(
            "{name} is the default branch, and it only moves forward: {} does not build on {}. Fetch and merge or rebase first \
             (kunai rule: no forced push to the default branch)",
            short(&to.id),
            short(old)
        ))
    } else if m.force {
        None
    } else if db.has(old)? {
        Some("non-fast-forward".into())
    } else {
        Some("fetch first".into())
    })
}
