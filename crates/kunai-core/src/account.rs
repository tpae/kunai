//! The account pin: an ordinary folder pin that holds what belongs to a
//! person and not to one pin: the index of their pins, favorites, saved
//! links and the profile (docs/protocol.md, "The account pin").
//!
//! A change is an [`Op`]. Operations say what happened, not what the files
//! should be, so applying them again to another device's version is the
//! merge. Everything here works on bytes a caller fetches, as the rest of
//! this crate does; the CLI and the browser share it.

use crate::access::root_child;
use crate::build::{self, Prepared};
use crate::cids::{self, Cid};
use crate::keys::{NodeKey, Seed};
use crate::links::{self, Target};
use crate::pinid::PinId;
use crate::records::to_cbor;
use crate::tree::{self, Block, Change, Child, Fetch, Through};
use crate::verify::PinState;
use crate::{Error, Result, lang};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::{BTreeMap, HashMap};

/// The number of the first generation of the account pin. Later ones count
/// down from it. It fits the browser's 32-bit indices.
pub const FIRST: u64 = u32::MAX as u64;
/// Numbers from here up are never ordinary pins.
pub const RESERVED: u64 = FIRST - 255;
/// Pins per file of the index.
pub const SHARD: u64 = 64;
/// The schema of the files in the account pin.
pub const SCHEMA: u64 = 1;
/// The schema of one with rows that count branches and tags.
pub const COUNTED: u64 = 2;
pub const TITLE: &str = "Kunai account";

pub const MAX_NAME: usize = 200;
pub const MAX_FAVORITES: usize = 500;
pub const MAX_SAVED: usize = 500;
pub const MAX_AGENTS: usize = 500;
pub const MAX_DISPLAY_NAME: usize = 64;
pub const MAX_BIO: usize = 280;
pub const MAX_AVATAR: usize = 256 * 1024;
/// Most bytes one version may hold.
pub const MAX_VERSION: u64 = 4 << 20;
/// Versions that stay live; clients unpin older ones.
pub const KEEP: u64 = 4;
/// Versions after which a client moves on to the next generation.
pub const MAX_HISTORY: u64 = 4_000;

const FAVORITES: &str = "index/favorites";
const SAVED: &str = "index/saved";
const AGENTS: &str = "index/agents";
const PINS: &str = "index/pins";
const PROFILE: &str = "profile/profile.json";
/// The one folder of an account pin that may be shared.
pub const SHARED: &str = "profile";

/// The pin number of a generation.
pub fn index(generation: u64) -> Result<u64> {
    if generation >= FIRST - RESERVED {
        return Err(Error::Invalid("this seed has used up its account pins".into()));
    }
    Ok(FIRST - generation)
}

pub fn is_account(index: u64) -> bool {
    (RESERVED..=FIRST).contains(&index)
}

/// The generation of an account pin this seed owns.
pub fn generation_of(seed: &Seed, pin: &PinId) -> Option<u64> {
    // Moving on takes thousands of versions, so the first few are enough.
    (0..8).find(|g| seed.pin_key(FIRST - g).pin_id() == *pin)
}

// ------------------------------------------------------------------ the files

/// What a list of pins shows about one of them.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    /// The pin's number in the derivation.
    pub i: u64,
    /// In an operation it may be left out: it follows from the number.
    #[serde(with = "serde_bytes", default)]
    pub pin: Vec<u8>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub size: u64,
    /// How many versions it has.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub n: u64,
    /// How many branches and tags a repository has; 0 when that is not known.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub branches: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tags: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub created: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub updated: u64,
    /// The pin was removed; only `i` and `pin` are left.
    #[serde(default, skip_serializing_if = "is_false")]
    pub gone: bool,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}
fn is_false(b: &bool) -> bool {
    !*b
}

/// A favorite, with a copy of its row, so that favorites show before any
/// other file of the index is read.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Favorite {
    pub row: Row,
    pub on: bool,
    /// When it was starred, or lost its star.
    pub at: u64,
}

/// Somebody else's share link, kept under a name of the reader's own.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    /// The first 16 bytes of the SHA-256 of the link.
    #[serde(with = "serde_bytes")]
    pub id: Vec<u8>,
    /// The link: a secret of whoever made it. Empty once removed.
    pub link: String,
    pub name: String,
    pub at: u64,
    /// When it was found not to work any more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<u64>,
    pub on: bool,
}

/// An agent that has a seed of this one ([`Seed::agent`]). The name is all it
/// takes to derive it again, so it is kept for good.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub name: String,
    /// When it first got its seed.
    pub at: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Profile {
    pub schema: u64,
    pub name: String,
    pub bio: String,
    /// The name of the picture beside this file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    /// When it was last set.
    pub at: u64,
}

#[derive(Serialize, Deserialize)]
struct RowFile {
    schema: u64,
    pins: Vec<Row>,
}
#[derive(Serialize, Deserialize)]
struct FavoriteFile {
    schema: u64,
    pins: Vec<Favorite>,
}
#[derive(Serialize, Deserialize)]
struct AgentFile {
    schema: u64,
    agents: Vec<Agent>,
}
#[derive(Serialize, Deserialize)]
struct SavedFile {
    schema: u64,
    links: Vec<Saved>,
}

/// Whether an error says that a newer kunai wrote this. Such an account pin
/// is not broken, and must never be rebuilt over.
pub fn is_newer(e: &Error) -> bool {
    matches!(e, Error::Record(m) if m.contains(NEWER))
}
const NEWER: &str = "was written by a newer kunai";

fn decode<T: DeserializeOwned>(what: &str, bytes: &[u8], json: bool) -> Result<T> {
    #[derive(Deserialize)]
    struct Probe {
        schema: u64,
    }
    fn parse<X: DeserializeOwned>(b: &[u8], json: bool) -> std::result::Result<X, String> {
        if json { serde_json::from_slice(b).map_err(|e| e.to_string()) } else { serde_ipld_dagcbor::from_slice(b).map_err(|e| e.to_string()) }
    }
    let bad = |e: String| Error::Record(format!("{what} in the account pin: {e}"));
    let p: Probe = parse(bytes, json).map_err(bad)?;
    if !(SCHEMA..=COUNTED).contains(&p.schema) {
        return Err(Error::Record(format!("{what} in the account pin {NEWER} (schema {}, this one reads up to {COUNTED})", p.schema)));
    }
    parse(bytes, json).map_err(bad)
}

/// The schema of a file with these rows.
fn schema_of<'a>(rows: impl IntoIterator<Item = &'a Row>) -> u64 {
    if rows.into_iter().any(|r| r.branches + r.tags > 0) { COUNTED } else { SCHEMA }
}

/// One file of the index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shard {
    /// The pins numbered `64 * shard` and up.
    pub shard: u64,
    /// When a pin in it last changed.
    pub updated: u64,
    /// How many of its pins are not removed.
    pub live: u64,
    child: Child,
}

impl Shard {
    pub fn cid(&self) -> Cid {
        self.child.cid
    }
}

fn shard_name(shard: u64, rows: &BTreeMap<u64, Row>) -> String {
    let live = rows.values().filter(|r| !r.gone);
    format!("{shard:06}-{}-{}", live.clone().map(|r| r.updated).max().unwrap_or(0), live.count())
}

fn parse_shard(c: Child) -> Result<Shard> {
    let bad = || Error::Record("a file of the index in the account pin has a name of another form".into());
    let mut p = c.entry.name.split('-').map(|x| x.parse::<u64>());
    let (Some(Ok(shard)), Some(Ok(updated)), Some(Ok(live)), None) = (p.next(), p.next(), p.next(), p.next()) else { return Err(bad()) };
    Ok(Shard { shard, updated, live, child: c })
}

// ------------------------------------------------------------------ operations

/// One change to the account pin.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum Op {
    /// A pin was published, updated or renamed: this is its row now.
    Put {
        row: Row,
    },
    /// A pin was removed.
    Gone {
        i: u64,
    },
    Star {
        i: u64,
        on: bool,
        at: u64,
    },
    /// Keep a share link, or give a kept one another name.
    Save {
        link: String,
        name: String,
        at: u64,
    },
    Forget {
        link: String,
        at: u64,
    },
    /// A kept link was opened and does not work any more.
    Ended {
        link: String,
        at: u64,
    },
    /// An agent got a seed.
    Agent {
        name: String,
        at: u64,
    },
    /// The name and bio. `avatar`: absent keeps the picture, empty takes it
    /// away.
    Profile {
        name: String,
        bio: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        avatar: Option<serde_bytes::ByteBuf>,
        at: u64,
    },
}

/// Cut to a number of bytes, not in the middle of a character.
fn cut(s: &str, max: usize) -> String {
    let mut n = s.len().min(max);
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    s[..n].to_string()
}

impl Row {
    /// A row for a pin of this seed.
    #[expect(clippy::too_many_arguments, reason = "the columns of one row")]
    pub fn new(seed: &Seed, i: u64, name: &str, kind: &str, size: u64, n: u64, created: u64, updated: u64) -> Row {
        Row { i, pin: seed.pin_key(i).public().to_vec(), name: cut(name.trim(), MAX_NAME), kind: kind.into(), size, n, created, updated, ..Default::default() }
    }
    fn gone(seed: &Seed, i: u64) -> Row {
        Row { i, pin: seed.pin_key(i).public().to_vec(), gone: true, ..Default::default() }
    }
    pub fn pin_id(&self) -> Result<PinId> {
        Ok(PinId::from_public(self.pin.as_slice().try_into().map_err(|_| Error::Record("a pin's key is 32 bytes".into()))?))
    }
}

/// A share link in its plain form, and its ID: only `https://host/s/<token>`,
/// with nothing after it.
pub fn saved_link(link: &str) -> Result<(String, Vec<u8>)> {
    let l = links::parse(link)?;
    match (&l.target, &l.base) {
        (Target::Share(t, _), Some(base)) => {
            let link = links::format(base, &Target::Share(t.clone(), None));
            let id = cids::sha256(link.as_bytes())[..16].to_vec();
            Ok((link, id))
        }
        _ => Err(Error::Link("only a share link can be saved".into())),
    }
}

/// The extension an avatar is stored under; `None` for what is not a
/// picture that may be one.
pub fn avatar_name(bytes: &[u8]) -> Option<&'static str> {
    match lang::image_type("", bytes)? {
        "image/png" => Some("avatar.png"),
        "image/jpeg" => Some("avatar.jpg"),
        "image/gif" => Some("avatar.gif"),
        "image/webp" => Some("avatar.webp"),
        _ => None,
    }
}

/// Whether an operation can be applied at all. A queue refuses one that
/// cannot before keeping it.
pub fn check(op: &Op) -> Result<()> {
    match op {
        Op::Put { row } if row.i >= RESERVED => Err(Error::Invalid("the account pin does not list itself".into())),
        Op::Save { link, name, .. } => {
            saved_link(link)?;
            if name.trim().is_empty() || name.len() > MAX_NAME {
                return Err(Error::Invalid(format!("a saved link needs a name of at most {MAX_NAME} bytes")));
            }
            Ok(())
        }
        Op::Agent { name, .. } => crate::keys::agent_name(name),
        Op::Profile { name, bio, avatar, .. } => {
            if name.chars().count() > MAX_DISPLAY_NAME {
                return Err(Error::Invalid(format!("a name is at most {MAX_DISPLAY_NAME} characters")));
            }
            if bio.chars().count() > MAX_BIO {
                return Err(Error::Invalid(format!("a bio is at most {MAX_BIO} characters")));
            }
            match avatar {
                Some(a) if a.len() > MAX_AVATAR => Err(Error::TooLarge("a picture is at most 256 kB".into())),
                Some(a) if !a.is_empty() && avatar_name(a).is_none() => Err(Error::Invalid("the picture has to be a PNG, JPEG, GIF or WebP image".into())),
                _ => Ok(()),
            }
        }
        _ => Ok(()),
    }
}

/// Which of two rows of one pin to keep: a pin that is gone stays gone,
/// then more versions win, then the later change.
fn merge(old: Option<&Row>, new: &Row) -> Row {
    let Some(old) = old else { return new.clone() };
    if old.gone {
        return old.clone();
    }
    if new.gone {
        return new.clone();
    }
    let created = [old.created, new.created].into_iter().filter(|c| *c > 0).min().unwrap_or(0);
    let win = if (new.n, new.updated) >= (old.n, old.updated) { new } else { old };
    Row { created, ..win.clone() }
}

// ------------------------------------------------------------------ the pin

/// The account pin as it is after the operations applied to it here. What
/// is read from it comes through `src`, which must also give the blocks
/// that [`Account::apply`] returned.
#[derive(Clone, Debug)]
pub struct Account {
    seed: Seed,
    pub generation: u64,
    /// The published version this builds on.
    pub prev: Option<PinState>,
    /// The root directory with the operations applied; `None` while empty.
    root: Option<Cid>,
}

impl Account {
    /// `prev` is the verified latest state of the generation, or `None`
    /// when it was never published.
    pub fn new(seed: &Seed, generation: u64, prev: Option<PinState>) -> Result<Account> {
        let i = index(generation)?;
        let root = match &prev {
            None => None,
            Some(p) if p.record.pin != seed.pin_key(i).public() => return Err(Error::Invalid("this is not this seed's account pin".into())),
            Some(p) => Some(p.record.tree.ok_or_else(|| Error::Record("the account pin is not a folder".into()))?),
        };
        Ok(Account { seed: seed.clone(), generation, prev, root })
    }

    /// The root directory with the operations applied.
    pub fn root(&self) -> Option<Cid> {
        self.root
    }

    pub fn index(&self) -> u64 {
        FIRST - self.generation
    }

    pub fn pin(&self) -> PinId {
        self.seed.pin_key(self.index()).pin_id()
    }

    /// Whether the history is so long that the next write should start a
    /// new generation.
    pub fn is_full(&self) -> bool {
        self.prev.as_ref().is_some_and(|p| p.latest_n >= MAX_HISTORY)
    }

    /// Whether operations changed anything since the published version.
    pub fn changed(&self) -> bool {
        self.root != self.prev.as_ref().and_then(|p| p.record.tree)
    }

    fn key(&self) -> NodeKey {
        build::root_key(&self.seed, self.index(), self.prev.as_ref())
    }

    fn top(&self, src: &mut Fetch) -> Result<Option<Child>> {
        let Some(root) = self.root else { return Ok(None) };
        let key = self.key();
        let node = tree::load_node(src, &root, &key)?;
        let (oid, size) = tree::node_summary(src, &node)?;
        Ok(Some(root_child(root, key, size, oid)))
    }

    fn find(&self, src: &mut Fetch, path: &str) -> Result<Option<Child>> {
        let Some(root) = self.root else { return Ok(None) };
        let mut at = tree::load_node(src, &root, &self.key())?;
        let segs = tree::segments(path)?;
        for (i, s) in segs.iter().enumerate() {
            let Some(c) = tree::list_dir(src, &at)?.into_iter().find(|c| c.entry.name == *s) else { return Ok(None) };
            if i + 1 == segs.len() {
                return Ok(Some(c));
            }
            at = tree::load_node(src, &c.cid, &c.key)?;
        }
        Ok(None)
    }

    fn file(&self, src: &mut Fetch, path: &str) -> Result<Option<Vec<u8>>> {
        self.find(src, path)?.map(|c| tree::read_file(src, &c)).transpose()
    }

    /// Every favorite, those without their star included.
    fn all_favorites(&self, src: &mut Fetch) -> Result<Vec<Favorite>> {
        let Some(b) = self.file(src, FAVORITES)? else { return Ok(vec![]) };
        Ok(decode::<FavoriteFile>("favorites", &b, false)?.pins)
    }

    /// The favorites, the last one starred first.
    pub fn favorites(&self, src: &mut Fetch) -> Result<Vec<Favorite>> {
        let mut l = self.all_favorites(src)?;
        l.retain(|f| f.on);
        l.sort_by_key(|f| (std::cmp::Reverse(f.at), f.row.i));
        Ok(l)
    }

    fn all_saved(&self, src: &mut Fetch) -> Result<Vec<Saved>> {
        let Some(b) = self.file(src, SAVED)? else { return Ok(vec![]) };
        Ok(decode::<SavedFile>("saved links", &b, false)?.links)
    }

    /// The agents that have a seed of this one, by name.
    pub fn agents(&self, src: &mut Fetch) -> Result<Vec<Agent>> {
        let Some(b) = self.file(src, AGENTS)? else { return Ok(vec![]) };
        Ok(decode::<AgentFile>("agents", &b, false)?.agents)
    }

    /// The saved links, the last one saved first.
    pub fn saved(&self, src: &mut Fetch) -> Result<Vec<Saved>> {
        let mut l = self.all_saved(src)?;
        l.retain(|f| f.on);
        l.sort_by(|a, b| (b.at, &a.id).cmp(&(a.at, &b.id)));
        Ok(l)
    }

    /// The files of the index, the one with the newest change first. How
    /// many pins there are is the sum of their `live`.
    pub fn shards(&self, src: &mut Fetch) -> Result<Vec<Shard>> {
        let Some(d) = self.find(src, PINS)? else { return Ok(vec![]) };
        let node = tree::load_node(src, &d.cid, &d.key)?;
        let mut l = tree::list_dir(src, &node)?.into_iter().map(parse_shard).collect::<Result<Vec<_>>>()?;
        l.sort_by_key(|s| (std::cmp::Reverse(s.updated), std::cmp::Reverse(s.shard)));
        Ok(l)
    }

    /// The pins in one file of the index, in the order of their numbers,
    /// removed ones included.
    pub fn rows(&self, src: &mut Fetch, s: &Shard) -> Result<Vec<Row>> {
        let rows = decode::<RowFile>("a file of the index", &tree::read_file(src, &s.child)?, false)?.pins;
        if rows.iter().any(|r| r.i / SHARD != s.shard) {
            return Err(Error::Record("a file of the index lists pins of another file".into()));
        }
        Ok(rows)
    }

    /// The first pin number that the index does not know of.
    pub fn next(&self, src: &mut Fetch) -> Result<u64> {
        let Some(last) = self.shards(src)?.into_iter().max_by_key(|s| s.shard) else { return Ok(0) };
        Ok(self.rows(src, &last)?.last().map_or(0, |r| r.i + 1))
    }

    pub fn profile(&self, src: &mut Fetch) -> Result<Option<Profile>> {
        self.file(src, PROFILE)?.map(|b| decode("the profile", &b, true)).transpose()
    }

    /// The picture of the profile.
    pub fn avatar(&self, src: &mut Fetch) -> Result<Option<Vec<u8>>> {
        match self.profile(src)?.and_then(|p| p.avatar) {
            Some(a) => self.file(src, &format!("{SHARED}/{a}")),
            None => Ok(None),
        }
    }

    /// Apply operations in order. Returns the new blocks; what does not
    /// change anything gives none. Operations that [`check`] refuses are
    /// skipped.
    pub fn apply(&mut self, src: &mut Fetch, ops: &[Op]) -> Result<Vec<Block>> {
        let ops: Vec<&Op> = ops.iter().filter(|o| check(o).is_ok()).collect();
        let mut files: Vec<(String, Option<Vec<u8>>)> = vec![];

        // Rows, file by file.
        let shards: HashMap<u64, Shard> = self.shards(src)?.into_iter().map(|s| (s.shard, s)).collect();
        let mut touched: BTreeMap<u64, (BTreeMap<u64, Row>, Vec<Row>)> = BTreeMap::new();
        for o in &ops {
            let i = match o {
                Op::Put { row } => row.i,
                Op::Gone { i } | Op::Star { i, .. } => *i,
                _ => continue,
            };
            let s = i / SHARD;
            if let std::collections::btree_map::Entry::Vacant(e) = touched.entry(s) {
                let was = shards.get(&s).map(|x| self.rows(src, x)).transpose()?.unwrap_or_default();
                e.insert((was.iter().map(|r| (r.i, r.clone())).collect(), was));
            }
            let rows = &mut touched.get_mut(&s).expect("just made").0;
            let new = match o {
                Op::Put { row } => {
                    let mut row = row.clone();
                    row.pin = self.seed.pin_key(i).public().to_vec();
                    row.name = cut(&row.name, MAX_NAME);
                    row
                }
                Op::Gone { .. } => Row::gone(&self.seed, i),
                _ => continue,
            };
            rows.insert(i, merge(rows.get(&i), &new));
        }

        // Favorites: stars, and the copies of rows that changed.
        let old = self.all_favorites(src)?;
        let mut favorites: BTreeMap<u64, Favorite> = old.iter().map(|f| (f.row.i, f.clone())).collect();
        for o in &ops {
            let Op::Star { i, on, at } = o else { continue };
            let Some(row) = touched[&(i / SHARD)].0.get(i) else { continue };
            if row.gone || favorites.get(i).is_some_and(|f| f.at > *at) || (!on && !favorites.contains_key(i)) {
                continue;
            }
            favorites.insert(*i, Favorite { row: row.clone(), on: *on, at: *at });
        }
        for f in favorites.values_mut() {
            if let Some(row) = touched.get(&(f.row.i / SHARD)).and_then(|t| t.0.get(&f.row.i)) {
                f.row = row.clone();
            }
            f.on &= !f.row.gone;
            if !f.on {
                f.row = Row { i: f.row.i, pin: f.row.pin.clone(), ..Default::default() };
            }
        }
        let new = limited(favorites.into_values().collect(), MAX_FAVORITES, |f| (f.on, f.at), "favorites")?;
        if new != sorted(old, |f| f.row.i) {
            files.push((FAVORITES.into(), Some(to_cbor(&FavoriteFile { schema: schema_of(new.iter().map(|f| &f.row)), pins: new }))));
        }

        for (s, (rows, was)) in touched {
            if rows.values().ne(was.iter()) {
                let name = shard_name(s, &rows);
                if let Some(old) = shards.get(&s).filter(|o| o.child.entry.name != name) {
                    files.push((format!("{PINS}/{}", old.child.entry.name), None));
                }
                files.push((format!("{PINS}/{name}"), Some(to_cbor(&RowFile { schema: schema_of(rows.values()), pins: rows.into_values().collect() }))));
            }
        }

        // Saved links.
        if ops.iter().any(|o| matches!(o, Op::Save { .. } | Op::Forget { .. } | Op::Ended { .. })) {
            let old = self.all_saved(src)?;
            let mut saved: BTreeMap<Vec<u8>, Saved> = old.iter().map(|s| (s.id.clone(), s.clone())).collect();
            for o in &ops {
                let (Op::Save { link, at, .. } | Op::Forget { link, at } | Op::Ended { link, at }) = o else { continue };
                let Ok((link, id)) = saved_link(link) else { continue };
                let was = saved.get(&id);
                match o {
                    Op::Ended { .. } => {
                        if let Some(s) = saved.get_mut(&id).filter(|s| s.on && s.ended.is_none() && s.at <= *at) {
                            s.ended = Some(*at);
                        }
                    }
                    _ if was.is_some_and(|s| s.at > *at) => {}
                    Op::Save { name, .. } => {
                        let ended = was.filter(|s| s.on).and_then(|s| s.ended);
                        saved.insert(id.clone(), Saved { id, link, name: name.trim().into(), at: *at, ended, on: true });
                    }
                    _ if was.is_some() => {
                        saved.insert(id.clone(), Saved { id, link: String::new(), name: String::new(), at: *at, ended: None, on: false });
                    }
                    _ => {}
                }
            }
            let new = limited(saved.into_values().collect(), MAX_SAVED, |s| (s.on, s.at), "saved links")?;
            if new != sorted(old, |s| s.id.clone()) {
                files.push((SAVED.into(), Some(to_cbor(&SavedFile { schema: SCHEMA, links: new }))));
            }
        }

        // Agents.
        if ops.iter().any(|o| matches!(o, Op::Agent { .. })) {
            let old = self.agents(src)?;
            let mut agents: BTreeMap<String, u64> = old.iter().map(|a| (a.name.clone(), a.at)).collect();
            for o in &ops {
                let Op::Agent { name, at } = o else { continue };
                agents.entry(name.clone()).and_modify(|a| *a = (*a).min(*at)).or_insert(*at);
            }
            if agents.len() > MAX_AGENTS {
                return Err(Error::TooLarge(format!("your account holds at most {MAX_AGENTS} agents")));
            }
            let new: Vec<Agent> = agents.into_iter().map(|(name, at)| Agent { name, at }).collect();
            if new != old {
                files.push((AGENTS.into(), Some(to_cbor(&AgentFile { schema: SCHEMA, agents: new }))));
            }
        }

        // The profile.
        if ops.iter().any(|o| matches!(o, Op::Profile { .. })) {
            let was = self.profile(src)?;
            let mut now = was.clone().unwrap_or(Profile { schema: SCHEMA, ..Default::default() });
            let mut picture = None;
            for o in &ops {
                let Op::Profile { name, bio, avatar, at } = o else { continue };
                if *at < now.at {
                    continue;
                }
                (now.name, now.bio, now.at) = (name.trim().into(), bio.trim().into(), *at);
                if let Some(a) = avatar {
                    now.avatar = avatar_name(a).map(Into::into);
                    picture = Some(a.to_vec());
                }
            }
            if Some(&now) != was.as_ref() {
                let before = was.and_then(|w| w.avatar);
                if let Some(b) = before.filter(|b| now.avatar.as_ref() != Some(b)) {
                    files.push((format!("{SHARED}/{b}"), None));
                }
                if let (Some(name), Some(bytes)) = (&now.avatar, picture) {
                    files.push((format!("{SHARED}/{name}"), Some(bytes)));
                }
                files.push((PROFILE.into(), Some(serde_json::to_vec_pretty(&now).expect("a profile is plain JSON"))));
            }
        }
        self.write(src, files)
    }

    /// Apply a queue of operations. One that no longer fits (two devices may
    /// have filled the favorites together) is left out and named, so that it
    /// cannot hold up the others: `(blocks, [(place in the queue, why)])`.
    pub fn apply_queue(&mut self, src: &mut Fetch, ops: &[Op]) -> Result<(Vec<Block>, Vec<(usize, String)>)> {
        match self.apply(src, ops) {
            Err(Error::TooLarge(_)) => {}
            r => return Ok((r?, vec![])),
        }
        let (mut made, mut out, mut refused) = (HashMap::new(), vec![], vec![]);
        for (i, op) in ops.iter().enumerate() {
            let mut look = |c: &Cid| made.get(c).cloned().map_or_else(|| src(c), Ok);
            match self.apply(&mut look, std::slice::from_ref(op)) {
                Ok(blocks) => {
                    made.extend(blocks.iter().cloned());
                    out.extend(blocks);
                }
                Err(Error::TooLarge(why)) => refused.push((i, why)),
                Err(e) => return Err(e),
            }
        }
        Ok((out, refused))
    }

    /// Put or delete files; the new blocks.
    fn write(&mut self, src: &mut Fetch, files: Vec<(String, Option<Vec<u8>>)>) -> Result<Vec<Block>> {
        if files.is_empty() {
            return Ok(vec![]);
        }
        let mut out: Vec<Block> = vec![];
        let top = match self.top(src)? {
            Some(t) => t,
            None => {
                let (c, b) = tree::build_dir("", vec![], &self.key())?;
                out.extend(b);
                c
            }
        };
        let made: HashMap<Cid, Vec<u8>> = out.iter().cloned().collect();
        let mut src = |c: &Cid| made.get(c).map_or_else(|| src(c), |b| Ok(b.clone()));
        let mut keys = tree::PathKeys::new(&top);
        let mut changes = vec![];
        for (path, data) in files {
            changes.push(match data {
                None => Change::Delete(path),
                Some(d) => {
                    let key = keys.key(&mut src, &path)?;
                    let (c, b) = tree::build_file(path.rsplit('/').next().unwrap_or(&path), &d, false, &key)?;
                    out.extend(b);
                    Change::Put(path, c)
                }
            });
        }
        let (root, blocks) = tree::apply(&mut src, &top, changes)?;
        if root.entry.size > MAX_VERSION {
            return Err(Error::TooLarge(format!("the account pin holds at most {} MiB", MAX_VERSION >> 20)));
        }
        self.root = Some(root.cid);
        // Not the empty folder that a first version starts from.
        out.retain(|(c, _)| *c != top.cid);
        out.extend(blocks);
        Ok(out)
    }

    /// Start the index over with what a scan of the seed's pins found, as
    /// puts and gones. Favorites, saved links, agents and the profile are kept when
    /// they open, and so is what the index says of removed pins. A file that
    /// a newer kunai wrote is an error, never something to replace.
    pub fn rebuild(&mut self, src: &mut Fetch, found: &[Op]) -> Result<Vec<Block>> {
        /// Nothing when it is broken; an error when it is newer, or not
        /// here yet.
        fn whole<T>(missing: &std::cell::Cell<bool>, r: Result<T>) -> Result<Option<T>> {
            match r {
                Ok(v) => Ok(Some(v)),
                Err(e) if missing.get() || is_newer(&e) => Err(e),
                Err(_) => Ok(None),
            }
        }
        let missing = std::cell::Cell::new(false);
        let mut look = |c: &Cid| src(c).inspect_err(|_| missing.set(true));
        let mut kept: Vec<Op> = vec![];
        for s in whole(&missing, self.shards(&mut look))?.unwrap_or_default() {
            for r in whole(&missing, self.rows(&mut look, &s))?.unwrap_or_default() {
                kept.push(if r.gone { Op::Gone { i: r.i } } else { continue });
            }
        }
        let favorites = whole(&missing, self.favorites(&mut look))?.unwrap_or_default();
        kept.extend(found.iter().cloned());
        // Oldest first, so that the order they were starred in stays.
        kept.extend(favorites.iter().map(|f| Op::Star { i: f.row.i, on: true, at: f.at }));
        for s in whole(&missing, self.saved(&mut look))?.unwrap_or_default() {
            kept.push(Op::Save { link: s.link.clone(), name: s.name, at: s.at });
            kept.extend(s.ended.map(|at| Op::Ended { link: s.link, at }));
        }
        kept.extend(whole(&missing, self.agents(&mut look))?.unwrap_or_default().into_iter().map(|a| Op::Agent { name: a.name, at: a.at }));
        if let Some(Some(p)) = whole(&missing, self.profile(&mut look))? {
            let avatar = whole(&missing, self.avatar(&mut look))?.flatten().map(serde_bytes::ByteBuf::from);
            kept.push(Op::Profile { name: p.name, bio: p.bio, avatar, at: p.at });
        }
        self.root = None;
        self.apply(src, &kept)
    }

    /// The same contents as the next generation, under its own keys:
    /// `prev` is that generation's latest state, if it was published.
    pub fn moved(&self, src: &mut Fetch, prev: Option<PinState>) -> Result<(Account, Vec<Block>)> {
        let mut next = Account::new(&self.seed, self.generation + 1, prev)?;
        let mut out = vec![];
        if let Some(top) = self.top(src)? {
            let mut sink = |b| {
                out.push(b);
                Ok(())
            };
            next.root = Some(tree::reseal(&mut Through { src, sink: &mut sink }, &top, &next.key())?.cid);
        }
        Ok((next, out))
    }

    /// The version that publishes what was applied, once its blocks are
    /// staged.
    pub fn prepare(&self, src: &mut Fetch, now: u64) -> Result<Prepared> {
        let root = self.top(src)?.ok_or_else(|| Error::Invalid("the account pin has nothing in it".into()))?;
        build::prepare_publish_tree(&self.seed, self.index(), self.prev.as_ref(), &root, Some(TITLE.into()), &[], now)
    }
}

fn sorted<T, K: Ord>(mut v: Vec<T>, key: impl Fn(&T) -> K) -> Vec<T> {
    v.sort_by_key(key);
    v
}

/// Drop the oldest entries that are off until the rest fits.
fn limited<T>(mut v: Vec<T>, max: usize, key: impl Fn(&T) -> (bool, u64), what: &str) -> Result<Vec<T>> {
    if v.len() <= max {
        return Ok(v);
    }
    if v.iter().filter(|x| key(x).0).count() > max {
        return Err(Error::TooLarge(format!("an account keeps at most {max} {what}")));
    }
    let mut order: Vec<(bool, u64)> = v.iter().map(&key).collect();
    order.sort();
    let mut drop = v.len() - max;
    let least = order[drop - 1];
    v.retain(|x| {
        let out = drop > 0 && key(x) <= least;
        drop -= usize::from(out);
        !out
    });
    Ok(v)
}
