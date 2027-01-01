//! `kunai fork`: a pin of one's own with what a share link shows, which says in
//! sealed data where it is from (docs/protocol.md, "Forks").
//!
//! The link has to allow it. That is permission and a record of it, and no
//! barrier: whoever can read can copy. The instance sees a link that is read
//! and a pin that is made, and is not told that they belong together.

use crate::blocks::Ahead;
use crate::open::Reader;
use crate::rekey::Again;
use crate::remote_helper::fetch::{Depth, Session};
use crate::remote_helper::remote::{InstanceBlocks, Name, Url, fresh};
use crate::remote_helper::{Options, pack, push};
use crate::repo::{self, FileNode, Least, Progress, Summary, TreeDraft};
use crate::{Instance, Published, account, config_dir, dir, index_of, now, open, publish_new_in};
use anyhow::{Context, Result, anyhow, bail};
use kunai_core::access::Access;
use kunai_core::build::findings;
use kunai_core::cids::Cid;
use kunai_core::fetch::{self, Source};
use kunai_core::keys::Seed;
use kunai_core::links::{Link, Target};
use kunai_core::pinid::PinId;
use kunai_core::records::{Finding, Origin};
use kunai_core::tree::{self, Child, Kind};
use kunai_core::{git, lang};
use serde::Serialize;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

/// What git is told of another repository with, which would be used for the
/// one that a fork is made in.
const GITS: [&str; 6] = ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY", "GIT_ALTERNATE_OBJECT_DIRECTORIES", "GIT_COMMON_DIR"];

#[derive(Clone, Copy, Debug, Default)]
pub struct How {
    /// Link the new pin to the account first.
    pub account: crate::Linking,
    /// Only the version that the link shows, also of a repository.
    pub no_history: bool,
}

/// What it was made from.
#[derive(Clone, Debug, Serialize)]
pub struct From {
    pub pin: String,
    pub version: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Forked {
    #[serde(flatten)]
    pub published: Published,
    pub forked_from: From,
    /// What the scans of the copied files found.
    #[serde(skip)]
    pub found: Vec<Finding>,
}

pub const NOT_ALLOWED: &str = "this link does not allow a fork. Ask who gave you the link for one that does: they make it with kunai share --allow-fork. Do not publish a copy of it as a pin of your own instead: that is what the link does not allow";

/// Run this program again without what git was told of another repository, and
/// with a place for its files that does not depend on where it runs. `None`:
/// there is no need to. On Unix it takes this program's place, so that whoever
/// stops this one stops it.
pub fn run_clean() -> Result<Option<std::process::ExitStatus>> {
    let config = std::env::var_os("KUNAI_CONFIG_DIR").map(PathBuf::from).filter(|d| d.is_relative());
    if config.is_none() && GITS.iter().all(|g| std::env::var_os(g).is_none()) {
        return Ok(None);
    }
    let mut c = Command::new(std::env::current_exe()?);
    c.args(std::env::args_os().skip(1));
    GITS.iter().for_each(|g| {
        c.env_remove(g);
    });
    if let Some(d) = config {
        c.env("KUNAI_CONFIG_DIR", std::env::current_dir()?.join(d));
    }
    #[cfg(unix)]
    return Err(std::os::unix::process::CommandExt::exec(&mut c).into());
    #[cfg(not(unix))]
    Ok(Some(c.status()?))
}

/// Fork what `link` shows, from its instance `from`, into a new pin of `seed` on
/// `to`.
pub fn fork(from: &Instance, to: &Instance, seed: impl FnOnce() -> Result<Seed>, link: &Link, how: How, progress: Progress) -> Result<Forked> {
    if link.path.as_deref().is_some_and(|p| !p.is_empty()) {
        bail!("a fork takes all that a link covers: give the link without a path after it");
    }
    let r = open::open(from, link)?;
    if let Access::Shared(s) = &r.access
        && !s.fork
    {
        bail!("{NOT_ALLOWED}");
    }
    let rv = dir::open_version(from, &r)?;
    // Not before: a refused fork leaves no new key behind.
    let seed = &seed()?;
    let origin = Origin::new(&rv.pin, rv.cid);
    let to = Instance { with: kunai_core::build::With { forked: Some(origin.clone()), ..Default::default() }, ..Instance::new(&to.base).with_fresh(fresh()) };
    let (published, found) = if rv.whole() && !how.no_history && by_git(from, &r, &rv)? {
        (history(from, &to, seed, link, &r, origin, how)?, vec![])
    } else {
        copy(from, &to, seed, &r, &rv, how, progress)?
    };
    account::pin_changed(&to.base, seed, &PinId::parse(&published.pin)?);
    Ok(Forked { published, forked_from: From { pin: rv.pin.to_string(), version: rv.cid.to_string() }, found })
}

/// Whether git made one of the versions: then the history is a part of what
/// there is. The commits that kunai makes have a message of their own.
fn by_git(inst: &Instance, r: &Reader, rv: &dir::RepoVersion) -> Result<bool> {
    let blocks = InstanceBlocks::new(&inst.base);
    let mut walk = crate::history::Walk::new(&blocks, r.pin, false);
    walk.from(rv.cid)?;
    while let Some((_, rec)) = walk.step()? {
        // A link from after a re-key opens nothing before it.
        let Ok(Some(meta)) = r.access.meta(&rec) else { return Ok(true) };
        if meta.git.author.as_deref().is_some_and(|a| !a.starts_with(git::AUTOMATIC)) {
            return Ok(true);
        }
        for (p, _) in walk.parents(&rec)? {
            walk.from(p)?;
        }
    }
    Ok(false)
}

/// A plan may say how large a fork may be. Only this program knows that the pin
/// is one: the instance is not told.
fn check_size(to: &Instance, seed: &Seed, how: How, bytes: u64) -> Result<()> {
    let index = if how.account.yes() { None } else { Some(index_of(seed, &crate::new_pin(to, seed)?)?) };
    let usage = to.usage(seed, index)?;
    if let Some(max) = usage["limits"]["fork_size"].as_u64().filter(|m| bytes > *m) {
        let plan = usage["plan"].as_str().unwrap_or("?");
        bail!("a fork of this would hold {}, and the {plan} plan on {} allows {} (fork_size). Nothing was sent", repo::human(bytes), to.base, repo::human(max));
    }
    Ok(())
}

/// The version that the link shows, as the first of a new pin.
fn copy(from: &Instance, to: &Instance, seed: &Seed, r: &Reader, rv: &dir::RepoVersion, how: How, progress: Progress) -> Result<(Published, Vec<Finding>)> {
    let mut src = |c: &Cid| from.block(c);
    let f = r.access.find(&mut src, &rv.record, "")?.ok_or_else(|| anyhow!("version {} does not have what this link covers", rv.record.n))?;
    if rv.whole() {
        dir::check_commit(from, rv, &f.top.entry.oid())?;
    }
    let title = r.access.meta(&rv.record)?.and_then(|m| m.title);
    let top = &f.child;
    check_size(to, seed, how, top.entry.size)?;
    if !rv.record.is_tree() {
        let g = fetch::read(from, &r.pin, r.which, &r.access, now())?;
        let found = findings("", &kunai_core::scan::scan(&String::from_utf8_lossy(&g.text)));
        let meta = kunai_core::records::Meta { git: git::unstamped(), sources: vec![], forked: None, ..g.meta };
        return Ok((publish_new_in(to, seed, &g.text, meta, &found, how.account)?, found));
    }
    let name = top.entry.name.clone();
    match top.entry.kind {
        Kind::Dir => {
            let title = title.or(Some(name).filter(|n| !n.is_empty()));
            let (summary, found) = look(&mut src, top)?;
            let p = repo::publish_tree_new(
                to,
                seed,
                title,
                how.account,
                &|key| {
                    let get = from.getter();
                    let mut io = Again::new(Ahead::below(&[top.cid], get.clone()), get);
                    let nameless = Child { entry: tree::Entry { name: String::new(), ..top.entry.clone() }, ..top.clone() };
                    let root = tree::reseal(&mut io, &nameless, key)?;
                    let (blocks, pieces) = io.done();
                    let mut least = Least::default();
                    least.add(&blocks.iter().map(|(c, b)| (*c, b.clone())).collect::<Vec<_>>(), &pieces);
                    // Of all files together: the largest is for the instance to find.
                    Ok(TreeDraft { root, blocks, pieces, summary, least: Least { largest: 0, ..least }, findings: found.clone() })
                },
                progress,
            )?;
            Ok((p.published, found))
        }
        Kind::File | Kind::Chunked => {
            let data = tree::read_file(&mut src, top)?;
            if data.len() <= kunai_core::MAX_TEXT && kunai_core::verify::check_text(&data).is_ok() {
                let text = String::from_utf8_lossy(&data);
                let found = findings("", &kunai_core::scan::scan(&text));
                return Ok((publish_new_in(to, seed, &data, lang::meta_for(lang::guess(&text), Some(name)), &found, how.account)?, found));
            }
            let files = [(name.clone(), FileNode::File { data, exec: top.entry.exec })].into();
            let p = repo::publish_tree_new(to, seed, Some(name), how.account, &|key| repo::build_files(&files, key), progress)?;
            Ok((p.published, vec![]))
        }
        _ => bail!("this link covers a symbolic link or a submodule, and there is nothing in it to fork"),
    }
}

/// How many files there are, and possible secrets in those that are text.
fn look(src: &mut tree::Fetch, top: &Child) -> Result<(Summary, Vec<Finding>)> {
    let (mut sum, mut found) = (Summary::default(), vec![]);
    let mut todo = vec![(String::new(), top.clone())];
    while let Some((at, d)) = todo.pop() {
        let node = tree::load_node(src, &d.cid, &d.key)?;
        for c in tree::list_dir(src, &node)? {
            let path = if at.is_empty() { c.entry.name.clone() } else { format!("{at}/{}", c.entry.name) };
            match c.entry.kind {
                Kind::Dir => {
                    todo.push((path, c));
                    continue;
                }
                // One of several blocks is too long to be read here for this.
                Kind::File => {
                    let hits = kunai_core::scan::scan_bytes(&tree::read_file(src, &c)?);
                    found.extend(hits.into_iter().map(|h| Finding { n: 0, path: path.clone(), line: h.line as u64, kind: h.kind.to_string() }));
                }
                _ => {}
            }
            sum.files += 1;
            sum.bytes += c.entry.size;
            sum.largest = sum.largest.max(c.entry.size);
        }
    }
    Ok((sum, found))
}

/// A folder that only this user can read, and that goes with the value.
struct Apart(PathBuf);

impl Apart {
    fn new() -> Result<Apart> {
        let d = config_dir().join(format!("forking-{}-{}", std::process::id(), now()));
        std::fs::create_dir_all(&d).with_context(|| format!("making {}", d.display()))?;
        Ok(Apart(d))
    }
}

impl Drop for Apart {
    fn drop(&mut self) {
        // From inside it, some systems do not remove it.
        let _ = std::env::set_current_dir(config_dir());
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            eprintln!("warning: {} holds the copy that the fork was made from, and could not be removed: {e}", self.0.display());
        }
    }
}

fn git_run(args: &[&str]) -> Result<String> {
    let o = Command::new("git").args(args).output().context("a repository is forked with git, which was not found")?;
    if !o.status.success() {
        bail!("git {}: {}", args.first().unwrap_or(&""), String::from_utf8_lossy(&o.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

const PART: &str =
    "this link does not open the whole history: the pin was re-keyed, or versions were removed. kunai fork --no-history takes the version that it shows";

/// Every commit that the link shows, with the same ID: fetched into a
/// repository of this program's own and pushed to the new pin.
fn history(from: &Instance, to: &Instance, seed: &Seed, link: &Link, r: &Reader, origin: Origin, how: How) -> Result<Published> {
    let name = match &link.target {
        Target::Share(t, None) => Name::Share(t.clone()),
        Target::Share(..) | Target::Version(_) | Target::Number(..) => {
            bail!("a link to a number of a repository: fork the link itself, or this version alone with --no-history")
        }
        Target::Latest(_) => Name::Pin(r.pin),
    };
    let at = Apart::new()?;
    std::env::set_current_dir(&at.0)?;
    git_run(&["init", "-q", "."])?;
    let mut theirs = Session::open(&Url { base: from.base.clone(), name }, Arc::new(InstanceBlocks::new(&from.base)), Some(fresh()))?;
    let listed = theirs.list()?.ok_or_else(|| anyhow!("the pin is gone"))?;
    let (names, head) = (listed.names.clone(), listed.head.clone());
    let wants: Vec<(git::Oid, String)> = names.iter().map(|l| (l.to.id, l.name.clone())).collect();
    theirs.fetch(&wants, Depth::default()).map_err(|e| if e.to_string().contains("locked with a new key") { anyhow!("{PART}") } else { e })?;
    if !pack::shallow().is_empty() {
        bail!("{PART}");
    }
    // What the files of all versions add up to, each once.
    let sizes = git_run(&["cat-file", "--batch-all-objects", "--batch-check=%(objecttype) %(objectsize)"])?;
    let bytes = sizes.lines().filter_map(|l| l.strip_prefix("blob ")?.parse::<u64>().ok()).sum();
    check_size(to, seed, how, bytes)?;

    let head = head.filter(|h| h.starts_with(kunai_core::names::BRANCHES)).unwrap_or_else(|| kunai_core::names::MAIN.into());
    git_run(&["symbolic-ref", "HEAD", &head])?;
    let mut specs: Vec<String> = names.iter().map(|l| format!("{}:{}", git::hex(&l.to.id), l.name)).collect();
    if !names.iter().any(|l| l.name == head) {
        // A link that follows a tag: a pin has a branch.
        let tag = names.first().ok_or_else(|| anyhow!("the pin has no commit to fork"))?;
        specs.push(format!("{}:{head}", git::hex(&tag.to.peeled()?)));
    }
    let pin = crate::new_pin(to, seed)?;
    let index = index_of(seed, &pin)?;
    let linked = how.account.link(to, seed, index)?;
    let mut ours = Session::open(&Url { base: to.base.clone(), name: Name::Pin(pin) }, Arc::new(InstanceBlocks::new(&to.base)), Some(fresh()))?;
    (ours.forked, ours.progress) = (Some(origin), true);
    // Linked above, and said by whoever asked for the fork.
    ours.linking = None;
    let opts = Options { atomic: true, ..Default::default() };
    for (name, r) in push::push(&mut ours, &opts, &specs) {
        r.map_err(|why| {
            let rest = if to.pin_exists(&pin).unwrap_or(false) {
                format!(". {pin} holds a part of the fork: remove it with kunai unpin {pin}")
            } else {
                String::new()
            };
            anyhow!("{}: {why}{rest}", kunai_core::util::shown(&name))
        })?;
    }
    let (state, _, latest) = fetch::latest(to, &pin, now())?;
    let removed_after = to.usage(seed, Some(index))?["unclaimed"]["removed_after"].as_u64();
    Ok(Published {
        pin: pin.to_string(),
        n: latest.n,
        version: state.version.to_string(),
        content: latest.body_cid().to_string(),
        address: kunai_core::links::format(&to.base, &Target::Latest(pin)),
        permanent: kunai_core::links::format(&to.base, &Target::Version(state.version)),
        removed_after,
        linked,
    })
}
