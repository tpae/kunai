//! What a reader can open: the owner everything, the holder of a share link
//! what the link covers. The CLI, the git helper, the server and the browser
//! all read through this.

use crate::cids::Cid;
use crate::keys::{NodeKey, Seed, Tag};
use crate::records::{Meta, VersionRecord};
use crate::tree::{self, Child, Entry, Fetch, Kind};
use crate::{Error, Result, git, verify};

#[derive(Clone, Debug)]
pub enum Access {
    /// The owner, with pin number `index` of the seed.
    Owner { seed: Seed, index: u64 },
    /// An opened share link.
    Shared(Shared),
}

/// What a share link's grant holds, once opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shared {
    /// The pin's root key, or the key of the path.
    pub key: NodeKey,
    /// The last name of the path; null for the whole pin.
    pub name: Option<String>,
    /// The tags from the root to the path; empty for the whole pin.
    pub route: Vec<Tag>,
    /// The only version the link shows, if it names one.
    pub version: Option<Cid>,
    /// The branch or tag the link follows, its handle and full name; `None`
    /// for the default branch.
    pub follow: Option<(crate::names::Handle, String)>,
    /// Whether the owner lets the link's reader make a fork.
    pub fork: bool,
    /// What the pin is a fork of, in a link to a path.
    pub forked: Option<crate::records::Origin>,
}

impl Access {
    /// The name of the one path this covers, or `None` for the whole pin.
    pub fn path_name(&self) -> Option<&str> {
        match self {
            Access::Shared(s) => s.name.as_deref(),
            _ => None,
        }
    }
    pub fn whole_pin(&self) -> bool {
        self.path_name().is_none()
    }
    /// What this access shows when nothing else is asked for.
    pub fn follows(&self) -> crate::fetch::Which {
        use crate::fetch::Which;
        match self {
            Access::Shared(Shared { version: Some(v), .. }) => Which::Version(*v),
            Access::Shared(Shared { follow: Some((h, _)), .. }) => Which::Name(*h),
            _ => Which::Latest,
        }
    }
    pub fn is_owner(&self) -> bool {
        matches!(self, Access::Owner { .. })
    }

    /// The pin's root key for the epoch of `v`.
    pub fn root_key(&self, v: &VersionRecord) -> Result<NodeKey> {
        let key = match self {
            Access::Owner { seed, index } => seed.root_key(*index, v.enc.epoch),
            Access::Shared(s) if s.name.is_none() => s.key.clone(),
            _ => return Err(Error::Invalid("this link covers one path, not the whole pin".into())),
        };
        if v.pin != key.pin || v.enc.epoch != key.epoch {
            return Err(Error::Decrypt("this key does not open this version"));
        }
        Ok(key)
    }

    /// The version's title, kind and commit; `None` when only a path is
    /// covered.
    pub fn meta(&self, v: &VersionRecord) -> Result<Option<Meta>> {
        if !self.whole_pin() {
            return Ok(None);
        }
        verify::open_meta(v, &self.root_key(v)?).map(Some)
    }

    /// What the pin of `v` is a fork of.
    pub fn forked(&self, v: &VersionRecord) -> Result<Option<crate::records::Origin>> {
        match self {
            Access::Shared(s) if s.name.is_some() => Ok(s.forked.clone()),
            _ => Ok(self.meta(v)?.and_then(|m| m.forked)),
        }
    }

    /// The top of what this access covers in version `v`: the root
    /// directory, the text of a single-file pin (named `pin.<ext>`), or the
    /// path of a link, verified from the version record down. `None` when
    /// the version does not have the path.
    pub fn top(&self, src: &mut Fetch, v: &VersionRecord) -> Result<Option<Child>> {
        if let Access::Shared(Shared { key, name: Some(name), route, .. }) = self {
            return match v.tree {
                Some(root) if v.pin == key.pin => tree::follow(src, &root, route, key, name),
                _ => Ok(None),
            };
        }
        let key = self.root_key(v)?;
        if let Some(root) = v.tree {
            let node = tree::load_node(src, &root, &key)?;
            let (oid, size) = tree::node_summary(src, &node)?;
            return Ok(Some(root_child(root, key, size, oid)));
        }
        let cid = v.content_cid()?;
        let bytes = src(&cid)?;
        let o = verify::open_version(v, &key, &bytes)?;
        let entry = Entry {
            name: git::single_file_name(&o.meta),
            kind: Kind::File,
            size: o.text.len() as u64,
            exec: false,
            git: git::blob_id(&o.text).to_vec(),
            epoch: key.epoch,
            mode: None,
        };
        Ok(Some(Child { entry, cid, key }))
    }
}

/// What a path names below the top of what an access covers.
#[derive(Clone, Debug)]
pub struct Found {
    /// What the access covers in this version.
    pub top: Child,
    /// What the path names; the top itself for the empty path.
    pub child: Child,
    /// The directory, when it is one.
    pub dir: Option<tree::Node>,
    /// The tags from the pin's root to the path, for a share link to it.
    pub route: Vec<Tag>,
}

impl Access {
    /// Resolve `path`, which is relative to what this access covers, in
    /// version `v`, verified from the version record down. `None` when the
    /// version does not have what the access covers; a path that is not
    /// below it is an error starting with "no such path".
    ///
    /// For the whole pin, the caller checks the version's commit against
    /// `top.entry.git` (see [`verify::check_tree_git`]).
    pub fn find(&self, src: &mut Fetch, v: &VersionRecord, path: &str) -> Result<Option<Found>> {
        let segs = tree::segments(path)?;
        let (top, before) = match (self, v.tree) {
            (Access::Shared(s), _) if s.name.is_some() => match self.top(src, v)? {
                Some(top) => (top, s.route.clone()),
                None => return Ok(None),
            },
            (_, Some(root)) => {
                let key = self.root_key(v)?;
                let r = tree::resolve(src, &root, &key, path)?;
                let top = root_child(root, key, r.root_size, r.root_oid);
                return Ok(Some(Found { child: r.child.unwrap_or_else(|| top.clone()), top, dir: r.dir, route: r.route }));
            }
            (_, None) => (self.top(src, v)?.expect("a single file has a top"), vec![]),
        };
        if top.entry.kind != Kind::Dir {
            if !segs.is_empty() {
                return Err(Error::Invalid(format!("no such path: {path} (this is a single file, which has no paths)")));
            }
            return Ok(Some(Found { child: top.clone(), top, dir: None, route: before }));
        }
        let r = tree::resolve(src, &top.cid, &top.key, path)?;
        let route = before.into_iter().chain(r.route).collect();
        Ok(Some(Found { child: r.child.unwrap_or_else(|| top.clone()), top, dir: r.dir, route }))
    }
}

/// The root directory as a child with no name.
pub fn root_child(cid: Cid, key: NodeKey, size: u64, oid: git::Oid) -> Child {
    Child { entry: Entry { name: String::new(), kind: Kind::Dir, size, exec: false, git: oid.to_vec(), epoch: key.epoch, mode: None }, cid, key }
}
