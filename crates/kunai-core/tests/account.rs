//! The account pin: finding it, what is in it, and what two devices that
//! write at once end up with.

use kunai_core::access::{Access, Shared};
use kunai_core::account::{self, Account, Op, Row, SHARD};
use kunai_core::cids::Cid;
use kunai_core::grant::{Terms, Token, prepare_grant};
use kunai_core::keys::Seed;
use kunai_core::tree::{self, Block};
use kunai_core::verify::{self, PinState};
use kunai_core::{Error, Result, build};
use std::collections::HashMap;

const T: u64 = 1_800_000_000;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nnot much of a picture";

/// An instance, as far as an account pin needs one.
#[derive(Default)]
struct World {
    blocks: HashMap<Cid, Vec<u8>>,
    state: Option<PinState>,
}

impl World {
    fn src(&self) -> impl Fn(&Cid) -> Result<Vec<u8>> + '_ {
        |c| self.blocks.get(c).cloned().ok_or_else(|| Error::Invalid(format!("no block {c}")))
    }
    fn open(&self, seed: &Seed) -> Account {
        Account::new(seed, 0, self.state.clone()).unwrap()
    }
    /// Publish; `false` when another device was first.
    fn publish(&mut self, a: &Account, blocks: Vec<Block>) -> bool {
        self.blocks.extend(blocks);
        if a.prev.as_ref().map(|p| p.latest_n) != self.state.as_ref().map(|p| p.latest_n) {
            return false;
        }
        let p = a.prepare(&mut self.src(), T).unwrap();
        self.state = Some(verify::verify_state(&p.pin, &p.body.ipns, &p.body.head, &p.body.version, T).unwrap().0);
        true
    }
    fn write(&mut self, seed: &Seed, ops: &[Op]) -> usize {
        let mut a = self.open(seed);
        let b = a.apply(&mut self.src(), ops).unwrap();
        let sent = b.iter().map(|b| b.1.len()).sum();
        if a.changed() {
            assert!(self.publish(&a, b));
        }
        sent
    }
    fn rows(&self, seed: &Seed) -> Vec<Row> {
        let a = self.open(seed);
        let mut src = self.src();
        let mut l: Vec<Row> = a.shards(&mut src).unwrap().iter().flat_map(|s| a.rows(&mut src, s).unwrap()).collect();
        l.sort_by_key(|r| r.i);
        l
    }
}

fn seed() -> Seed {
    Seed::from_bytes([21; 32])
}
fn row(i: u64, name: &str, n: u64, updated: u64) -> Row {
    Row::new(&seed(), i, name, "text", 10 * n, n, T, updated)
}
fn put(i: u64, name: &str, n: u64, updated: u64) -> Op {
    Op::Put { row: row(i, name, n, updated) }
}
fn link(n: u8) -> String {
    format!("https://kunai.example/s/{}", Token::from_bytes([n; 32]).text())
}

#[test]
fn it_is_found_from_the_seed_alone_and_is_nobodys_account_key() {
    let s = seed();
    let a = Account::new(&s, 0, None).unwrap();
    assert_eq!(a.index(), u32::MAX as u64);
    assert_eq!(a.pin(), s.pin_key(4_294_967_295).pin_id());
    assert_ne!(a.pin(), s.profile_key().pin_id());
    assert_eq!(account::generation_of(&s, &a.pin()), Some(0));
    assert_eq!(account::generation_of(&s, &s.pin_key(0).pin_id()), None);
    assert!(account::is_account(account::index(255 - 1).unwrap()) && account::index(255).is_err());
    assert!(!account::is_account(4_294_967_039) && account::is_account(4_294_967_040));
}

#[test]
fn a_pin_is_added_changed_and_removed() {
    let (s, mut w) = (seed(), World::default());
    assert_eq!(w.open(&s).next(&mut w.src()).unwrap(), 0);
    w.write(&s, &[put(0, "a", 1, T), put(1, "b", 1, T + 1), put(70, "far", 1, T + 5)]);
    let a = w.open(&s);
    let shards = a.shards(&mut w.src()).unwrap();
    assert_eq!(shards.iter().map(|x| (x.shard, x.updated, x.live)).collect::<Vec<_>>(), [(1, T + 5, 1), (0, T + 1, 2)]);
    assert_eq!(a.next(&mut w.src()).unwrap(), 71);
    w.write(&s, &[put(0, "renamed", 2, T + 9)]);
    w.write(&s, &[Op::Gone { i: 1 }]);
    let rows = w.rows(&s);
    assert_eq!((rows[0].name.as_str(), rows[0].n, rows[0].size), ("renamed", 2, 20));
    assert!(rows[1].gone && rows[1].name.is_empty() && rows[1].pin == s.pin_key(1).public());
    let shards = w.open(&s).shards(&mut w.src()).unwrap();
    assert_eq!(shards.iter().map(|x| (x.shard, x.updated, x.live)).collect::<Vec<_>>(), [(0, T + 9, 1), (1, T + 5, 1)]);
    // Nothing new writes nothing.
    assert_eq!(w.write(&s, &[put(0, "renamed", 2, T + 9), Op::Gone { i: 1 }]), 0);
    assert_eq!(w.state.as_ref().unwrap().latest_n, 3);
    // A long name is cut, not in the middle of a character.
    w.write(&s, &[Op::Put { row: Row { name: "é".repeat(300), ..row(2, "", 1, T) } }]);
    assert_eq!(w.rows(&s)[2].name, "é".repeat(100));
}

/// The list says how many branches and tags a repository has. A file that
/// says so has a schema of its own; one that does not has the bytes it had.
#[test]
fn a_repository_is_listed_with_its_branches_and_tags() {
    let (s, mut w) = (seed(), World::default());
    let schema = |w: &World| {
        let files = opened(w, &s);
        let f = files.iter().find(|f| f.0.starts_with("index/pins/")).unwrap();
        let at = f.1.windows(7).position(|x| x == b"\x66schema").unwrap();
        f.1[at + 7]
    };
    w.write(&s, &[put(0, "text", 1, T)]);
    assert_eq!(schema(&w), 1);
    w.write(&s, &[Op::Put { row: Row { branches: 3, tags: 2, ..row(1, "repo", 9, T) } }]);
    assert_eq!(schema(&w), 2);
    let rows: Vec<_> = w.rows(&s).into_iter().map(|r| (r.i, r.branches, r.tags)).collect();
    assert_eq!(rows, [(0, 0, 0), (1, 3, 2)]);
    w.write(&s, &[Op::Gone { i: 1 }]);
    assert_eq!(schema(&w), 1);
}

/// Two devices start from the same version. The second to publish fetches,
/// applies its operations to what the first left, and both are there.
#[test]
fn two_devices_writing_at_once_lose_nothing() {
    let (s, mut w) = (seed(), World::default());
    w.write(&s, &[put(0, "a", 1, T), put(1, "b", 1, T), put(2, "c", 1, T)]);
    let one = [Op::Gone { i: 1 }, put(0, "a, by one", 2, T + 5), Op::Star { i: 2, on: true, at: T + 5 }];
    let two =
        [put(1, "b, updated", 2, T + 9), put(0, "a, by two", 2, T + 6), put(3, "d", 1, T + 6), Op::Save { link: link(1), name: "theirs".into(), at: T + 6 }];
    let merged = |first: &[Op], second: &[Op]| {
        let mut w = World { blocks: w.blocks.clone(), state: w.state.clone() };
        let (mut a, mut b) = (w.open(&s), w.open(&s));
        let (x, y) = (a.apply(&mut w.src(), first).unwrap(), b.apply(&mut w.src(), second).unwrap());
        assert!(w.publish(&a, x));
        assert!(!w.publish(&b, y), "the second is stale");
        w.write(&s, second);
        let a = w.open(&s);
        (w.rows(&s), a.favorites(&mut w.src()).unwrap(), a.saved(&mut w.src()).unwrap())
    };
    let got = merged(&one, &two);
    assert_eq!(got, merged(&two, &one), "whoever is first");
    let (rows, favorites, saved) = got;
    assert_eq!(rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["a, by two", "", "c", "d"]);
    assert!(rows[1].gone, "an update that arrives late does not bring a removed pin back");
    assert_eq!((favorites.len(), saved.len()), (1, 1));
}

#[test]
fn favorites_carry_what_a_list_shows_and_follow_the_pin() {
    let (s, mut w) = (seed(), World::default());
    w.write(&s, &(0..200).map(|i| put(i, &format!("pin {i}"), 1, T + i)).collect::<Vec<_>>());
    let sent = w.write(&s, &[Op::Star { i: 150, on: true, at: T + 1 }]);
    assert!(sent < 4_000, "{sent} bytes for one star");
    w.write(&s, &[Op::Star { i: 3, on: true, at: T + 2 }]);
    let names = |w: &World| w.open(&s).favorites(&mut w.src()).unwrap().into_iter().map(|f| f.row.name).collect::<Vec<_>>();
    assert_eq!(names(&w), ["pin 3", "pin 150"]);
    w.write(&s, &[put(150, "new name", 2, T + 999)]);
    assert_eq!(names(&w), ["pin 3", "new name"]);
    // The later one wins, in either order.
    w.write(&s, &[Op::Star { i: 3, on: false, at: T + 9 }, Op::Star { i: 3, on: true, at: T + 8 }]);
    assert_eq!(names(&w), ["new name"]);
    w.write(&s, &[Op::Gone { i: 150 }]);
    assert!(names(&w).is_empty());
    w.write(&s, &[Op::Star { i: 150, on: true, at: T + 5000 }, Op::Star { i: 9_999, on: true, at: T }]);
    assert!(names(&w).is_empty(), "neither a removed pin nor one that is not listed");
    // Reading favorites reads no file of the index.
    let a = w.open(&s);
    let files: Vec<Cid> = {
        let mut src = w.src();
        let root = tree::load_node(&mut src, &w.state.as_ref().unwrap().record.tree.unwrap(), &s.root_key(a.index(), 0)).unwrap();
        let index = tree::load_node(&mut src, &root.children[0].cid, &root.children[0].key).unwrap();
        vec![index.children.iter().find(|c| c.entry.name == "pins").unwrap().cid]
    };
    a.favorites(&mut |c| if files.contains(c) { panic!("the list of files was read") } else { w.src()(c) }).unwrap();
}

#[test]
fn saved_links_keep_a_name_an_end_and_no_link_once_removed() {
    let (s, mut w) = (seed(), World::default());
    w.write(
        &s,
        &[Op::Save { link: format!("{}/files/a.md", link(1)), name: " Plans ".into(), at: T }, Op::Save { link: link(2), name: "Two".into(), at: T + 1 }],
    );
    let saved = |w: &World| w.open(&s).saved(&mut w.src()).unwrap();
    let l = saved(&w);
    assert_eq!(l.iter().map(|x| (x.name.as_str(), x.link.clone())).collect::<Vec<_>>(), [("Two", link(2)), ("Plans", link(1))]);
    w.write(&s, &[Op::Ended { link: link(1), at: T + 5 }, Op::Save { link: link(1), name: "Old plans".into(), at: T + 6 }]);
    let l = saved(&w);
    assert_eq!((l[0].name.as_str(), l[0].ended), ("Old plans", Some(T + 5)), "a new name does not make it work again");
    w.write(&s, &[Op::Forget { link: link(1), at: T + 7 }]);
    assert_eq!(saved(&w).len(), 1);
    assert_eq!(w.write(&s, &[Op::Save { link: link(1), name: "late".into(), at: T + 6 }]), 0, "removed later than it was saved");
    // The link of a removed one is in no file any more.
    let a = w.open(&s);
    let key = s.root_key(a.index(), 0).child("index", 0).child("saved", 0);
    let mut src = w.src();
    let root = w.state.as_ref().unwrap().record.tree.unwrap();
    let c = tree::resolve(&mut src, &root, &s.root_key(a.index(), 0), "index/saved").unwrap().child.unwrap();
    assert_eq!(c.key, key);
    let bytes = tree::read_file(&mut src, &c).unwrap();
    let has = |x: &str| bytes.windows(x.len()).any(|w| w == x.as_bytes());
    assert!(has(&link(2)) && !has(&link(1)) && !has("plans"));
    for bad in ["https://kunai.example/p/k51", "/s/abc", "kunai", &link(1)["https://".len()..]] {
        assert!(account::check(&Op::Save { link: bad.into(), name: "x".into(), at: T }).is_err(), "{bad}");
    }
}

#[test]
fn agents_are_kept_by_name_and_outlive_a_rebuild() {
    let (s, mut w) = (seed(), World::default());
    let agent = |name: &str, at| Op::Agent { name: name.into(), at };
    w.write(&s, &[agent("reviewer", T + 5), put(1, "a", 1, T)]);
    w.write(&s, &[agent("ci", T + 6), agent("reviewer", T + 9)]);
    let names = |w: &World| w.open(&s).agents(&mut w.src()).unwrap().into_iter().map(|a| (a.name, a.at)).collect::<Vec<_>>();
    assert_eq!(names(&w), [("ci".to_string(), T + 6), ("reviewer".to_string(), T + 5)], "the first time counts");
    assert_eq!(w.write(&s, &[agent("ci", T + 7)]), 0);
    let mut a = w.open(&s);
    let made = a.rebuild(&mut w.src(), &[put(1, "a", 1, T)]).unwrap();
    w.publish(&a, made);
    assert_eq!(names(&w).len(), 2);
    for bad in ["", "-x", "Up", "a b", &"x".repeat(65)] {
        assert!(account::check(&agent(bad, T)).is_err(), "{bad}");
    }
}

/// A share link to the profile opens the profile and nothing else, and no
/// link can be made to anything else.
#[test]
fn only_the_profile_can_be_shared() {
    let (s, mut w) = (seed(), World::default());
    w.write(
        &s,
        &[
            put(0, "secret name", 1, T),
            Op::Star { i: 0, on: true, at: T },
            Op::Profile { name: "Ana".into(), bio: "Hi.".into(), avatar: Some(PNG.to_vec().into()), at: T },
        ],
    );
    let v = w.state.as_ref().unwrap().record.clone();
    let i = w.open(&s).index();
    let owner = Access::Owner { seed: s.clone(), index: i };
    let mut src = w.src();
    let token = Token::generate();
    let mut grant = |path: &str| {
        let f = owner.find(&mut src, &v, path).unwrap().unwrap();
        let t = Terms {
            key: &f.child.key,
            path,
            route: &f.route,
            version: None,
            label: None,
            expires: None,
            window: None,
            follow: None,
            fork: false,
            forked: None,
        };
        prepare_grant(&s, i, "https://kunai.example", &token, &t, T)
    };
    for path in ["", "index", "index/pins", "index/favorites"] {
        assert!(grant(path).unwrap_err().to_string().contains("only the profile"), "{path:?}");
    }
    grant("profile/avatar.png").unwrap();
    let g = grant("profile").unwrap();
    let access = g.open(&token.wrap()).unwrap();
    let mut src = w.src();
    let top = access.find(&mut src, &v, "").unwrap().unwrap();
    assert_eq!(top.dir.unwrap().children.iter().map(|c| c.entry.name.as_str()).collect::<Vec<_>>(), ["avatar.png", "profile.json"]);
    assert_eq!(access.meta(&v).unwrap(), None, "not the title");
    assert!(access.find(&mut src, &v, "../index").is_err() && access.find(&mut src, &v, "index").is_err());
    let Access::Shared(Shared { key, .. }) = &access else { unreachable!() };
    // Its key opens two files and their folder, of all blocks there are.
    let opened = w.blocks.iter().filter(|(c, b)| {
        ["", "avatar.png", "profile.json"].iter().any(|p| {
            let k = tree::path_key(key, p).unwrap();
            tree::open_node(c, b, &k).is_ok() || tree::open_text(&k, b).is_ok()
        })
    });
    assert_eq!(opened.count(), 3);
    // Other pins share what they like.
    let k = s.root_key(5, 0);
    let t = Terms { key: &k, path: "", route: &[], version: None, label: None, expires: None, window: None, follow: None, fork: false, forked: None };
    prepare_grant(&s, 5, "https://kunai.example", &token, &t, T).unwrap();
}

#[test]
fn a_profile_has_a_name_a_bio_and_a_small_picture() {
    let (s, mut w) = (seed(), World::default());
    let set =
        |name: &str, bio: &str, avatar: Option<&[u8]>, at| Op::Profile { name: name.into(), bio: bio.into(), avatar: avatar.map(|a| a.to_vec().into()), at };
    w.write(&s, &[set("Ana", "Hi.", Some(PNG), T)]);
    w.write(&s, &[set("Ana B", "Hi.", None, T + 1)]);
    let (p, a) = (w.open(&s).profile(&mut w.src()).unwrap().unwrap(), w.open(&s).avatar(&mut w.src()).unwrap());
    assert_eq!((p.name.as_str(), p.avatar.as_deref(), a.as_deref()), ("Ana B", Some("avatar.png"), Some(PNG)));
    w.write(&s, &[set("Ana C", "", Some(b"GIF89a..."), T + 2), set("late", "", None, T)]);
    let p = w.open(&s).profile(&mut w.src()).unwrap().unwrap();
    assert_eq!((p.name.as_str(), p.avatar.as_deref()), ("Ana C", Some("avatar.gif")));
    let find = |path: &str| tree::resolve(&mut w.src(), &w.state.as_ref().unwrap().record.tree.unwrap(), &s.root_key(w.open(&s).index(), 0), path).is_ok();
    assert!(find("profile/avatar.gif") && !find("profile/avatar.png"), "the picture before is gone");
    w.write(&s, &[set("Ana C", "", Some(b""), T + 3)]);
    assert_eq!(w.open(&s).avatar(&mut w.src()).unwrap(), None);
    let big = [PNG, &vec![0; account::MAX_AVATAR][..]].concat();
    for (bad, why) in [
        (set(&"x".repeat(65), "", None, T), "64"),
        (set("x", &"é".repeat(281), None, T), "280"),
        (set("x", "", Some(&big), T), "256 kB"),
        (set("x", "", Some(b"<svg xmlns='x'/>"), T), "PNG"),
    ] {
        assert!(account::check(&bad).unwrap_err().to_string().contains(why), "{why}");
    }
    account::check(&set(&"é".repeat(64), &"é".repeat(280), Some(&big[..account::MAX_AVATAR]), T)).unwrap();
}

/// A broken index is built again from what a scan found; what else still
/// opens is kept. One a newer kunai wrote is left alone.
#[test]
fn a_broken_index_is_rebuilt_and_a_newer_one_is_not() {
    let (s, mut w) = (seed(), World::default());
    w.write(
        &s,
        &[
            put(0, "a", 1, T),
            put(1, "b", 1, T),
            put(2, "c", 1, T),
            put(100, "far", 1, T),
            Op::Gone { i: 1 },
            Op::Star { i: 2, on: true, at: T },
            Op::Save { link: link(1), name: "theirs".into(), at: T },
            Op::Ended { link: link(1), at: T + 1 },
            Op::Profile { name: "Ana".into(), bio: String::new(), avatar: Some(PNG.to_vec().into()), at: T },
        ],
    );
    // One file of the index holds rubbish.
    let spoil = |w: &World, path: &str, data: &[u8]| {
        let mut n = World { blocks: w.blocks.clone(), state: w.state.clone() };
        let st = w.state.as_ref().unwrap();
        let key = s.root_key(u32::MAX as u64, 0);
        let mut src = w.src();
        let r = tree::resolve(&mut src, &st.record.tree.unwrap(), &key, "").unwrap();
        let root = kunai_core::access::root_child(st.record.tree.unwrap(), key.clone(), r.root_size, r.root_oid);
        let (c, b) = tree::build_file(path.rsplit('/').next().unwrap(), data, false, &tree::path_key(&key, path).unwrap()).unwrap();
        let (root, more) = tree::apply(&mut src, &root, vec![tree::Change::Put(path.into(), c)]).unwrap();
        n.blocks.extend(b.into_iter().chain(more));
        let p = build::prepare_publish_tree(&s, u32::MAX as u64, Some(st), &root, None, &[], T).unwrap();
        n.state = Some(verify::verify_state(&p.pin, &p.body.ipns, &p.body.head, &p.body.version, T).unwrap().0);
        n
    };
    let mut bad = spoil(&w, &format!("index/pins/000000-{T}-2"), b"\xa0");
    let mut a = bad.open(&s);
    let shard = a.shards(&mut bad.src()).unwrap().into_iter().find(|x| x.shard == 0).unwrap();
    assert!(a.rows(&mut bad.src(), &shard).is_err());
    assert!(a.apply(&mut bad.src(), &[put(0, "a", 2, T)]).is_err(), "nothing is written over it unasked");
    let blocks = a.rebuild(&mut bad.src(), &[put(0, "a found", 1, T), Op::Gone { i: 1 }, put(2, "c found", 1, T)]).unwrap();
    assert!(bad.publish(&a, blocks));
    let names: Vec<_> = bad.rows(&s).into_iter().map(|r| (r.i, r.name, r.gone)).collect();
    assert_eq!(names, [(0, "a found".into(), false), (1, String::new(), true), (2, "c found".into(), false)]);
    let a = bad.open(&s);
    assert_eq!(a.favorites(&mut bad.src()).unwrap()[0].row.name, "c found");
    assert_eq!(a.saved(&mut bad.src()).unwrap()[0].ended, Some(T + 1));
    assert_eq!(a.avatar(&mut bad.src()).unwrap().as_deref(), Some(PNG));

    // {"pins": [], "schema": 3}
    let newer = spoil(&w, "index/favorites", b"\xa2dpins\x80fschema\x03");
    let mut a = newer.open(&s);
    let e = a.favorites(&mut newer.src()).unwrap_err();
    assert!(account::is_newer(&e) && e.to_string().contains("schema 3"), "{e}");
    assert!(account::is_newer(&a.rebuild(&mut newer.src(), &[]).unwrap_err()));
    // A block that is only missing breaks nothing.
    let gone = a.rebuild(&mut |_| Err(Error::Invalid("not fetched".into())), &[]).unwrap_err();
    assert_eq!(gone, Error::Invalid("not fetched".into()));
}

#[test]
fn it_moves_to_the_next_generation_whole() {
    let (s, mut w) = (seed(), World::default());
    w.write(
        &s,
        &[
            put(0, "a", 1, T),
            put(90, "b", 3, T),
            Op::Star { i: 90, on: true, at: T },
            Op::Profile { name: "Ana".into(), bio: String::new(), avatar: Some(PNG.to_vec().into()), at: T },
        ],
    );
    let a = w.open(&s);
    let (b, blocks) = a.moved(&mut w.src(), None).unwrap();
    assert_eq!((b.index(), b.pin()), (u32::MAX as u64 - 1, s.pin_key(u32::MAX as u64 - 1).pin_id()));
    let new: HashMap<Cid, Vec<u8>> = blocks.into_iter().collect();
    // On its own: under the next one's keys, with none of the old blocks.
    let mut src = |c: &Cid| new.get(c).cloned().ok_or_else(|| Error::Invalid("not one of the new blocks".into()));
    assert_eq!(b.favorites(&mut src).unwrap()[0].row.name, "b");
    assert_eq!(b.avatar(&mut src).unwrap().as_deref(), Some(PNG));
    assert_eq!(b.shards(&mut src).unwrap().iter().map(|x| x.live).sum::<u64>(), 2);
    let p = b.prepare(&mut src, T).unwrap();
    assert_eq!((p.n, p.pin), (1, b.pin()));
    let mut old = a.clone();
    old.prev.as_mut().unwrap().latest_n = account::MAX_HISTORY;
    assert!(old.is_full() && !a.is_full());
}

/// One pin more or less rewrites the file of its 64 pins and the folders
/// above it.
#[test]
fn one_change_to_ten_thousand_pins_is_small() {
    let (s, mut w) = (seed(), World::default());
    let name = |i| format!("notes about something or other {i}.md");
    w.write(&s, &(0..10_000).map(|i| put(i, &name(i), 1, T + i)).collect::<Vec<_>>());
    let a = w.open(&s);
    let shards = a.shards(&mut w.src()).unwrap();
    assert_eq!((shards.len() as u64, shards.iter().map(|x| x.live).sum::<u64>()), (10_000u64.div_ceil(SHARD), 10_000));
    let size = a.prepare(&mut w.src(), T).map(|_| w.state.as_ref().unwrap().record.enc.meta.len()).unwrap();
    assert!(size < 1000);
    for op in [put(10_000, "one more", 1, T + 20_000), put(17, "changed", 2, T + 20_001), Op::Gone { i: 5_000 }, Op::Star { i: 9, on: true, at: T }] {
        let sent = w.write(&s, std::slice::from_ref(&op));
        println!("{op:?}: {sent} bytes");
        assert!(sent < 60_000, "{sent} bytes for {op:?}");
    }
}

/// Two devices can fill the favorites together. What no longer fits is left
/// out and named, and does not hold up what comes after it in the queue.
#[test]
fn a_queue_goes_on_past_what_does_not_fit() {
    let (s, mut w) = (seed(), World::default());
    let full = account::MAX_FAVORITES as u64;
    let mut ops: Vec<Op> = (0..full + 2).map(|i| put(i, &format!("p{i}"), 1, T)).collect();
    ops.extend((0..full).map(|i| Op::Star { i, on: true, at: T }));
    w.write(&s, &ops);
    let queue = [
        Op::Star { i: full, on: true, at: T + 1 },
        put(full + 1, "renamed", 2, T + 2),
        Op::Star { i: 0, on: false, at: T + 3 },
        Op::Star { i: full + 1, on: true, at: T + 4 },
    ];
    let mut a = w.open(&s);
    assert!(a.apply(&mut w.src(), &queue[..1]).is_err());
    let mut a2 = w.open(&s);
    let (blocks, refused) = a2.apply_queue(&mut w.src(), &queue).unwrap();
    assert!(refused.len() <= 1 && refused.iter().all(|(i, _)| *i == 0), "{refused:?}");
    assert!(w.publish(&a2, blocks));
    let l = w.open(&s).favorites(&mut w.src()).unwrap();
    assert_eq!((l.len(), l[0].row.name.as_str()), (full as usize, "renamed"));
    assert_eq!(w.rows(&s)[full as usize + 1].n, 2);
}

/// Every file of the account pin, opened, with its path and its name.
fn opened(w: &World, s: &Seed) -> Vec<(String, Vec<u8>)> {
    let v = w.state.as_ref().unwrap().record.clone();
    let owner = Access::Owner { seed: s.clone(), index: w.open(s).index() };
    let (mut todo, mut out) = (vec![String::new()], vec![]);
    while let Some(path) = todo.pop() {
        let f = owner.find(&mut w.src(), &v, &path).unwrap().unwrap();
        match f.dir {
            Some(d) => todo.extend(d.children.iter().map(|c| if path.is_empty() { c.entry.name.clone() } else { format!("{path}/{}", c.entry.name) })),
            None => out.push((path, tree::open_text(&f.child.key, &w.blocks[&f.child.cid]).unwrap())),
        }
    }
    out
}

/// The account pin names pins by public key and number. Neither the seed nor
/// a key made from it is in any of its files, as bytes or written out.
#[test]
fn no_secret_is_in_it() {
    use kunai_core::keys;
    let s = seed();
    let i = u32::MAX as u64;
    let mut secrets = vec![*s.as_bytes(), keys::hkdf32(s.as_bytes(), "kunai/v2/profile")];
    for n in [0, 1, 2, i] {
        secrets.extend([keys::hkdf32(s.as_bytes(), &keys::info_pin(n)), *s.root_key(n, 0).secret(), s.owner_key(n)]);
    }
    assert_eq!(keys::PinKey::from_secret(secrets[1]).pin_id(), s.profile_key().pin_id(), "these are the keys in use");
    assert_eq!(keys::PinKey::from_secret(secrets[2]).pin_id(), s.pin_key(0).pin_id());
    let mut words: Vec<Vec<u8>> = secrets.iter().flat_map(|k| [k.to_vec(), k.iter().map(|b| format!("{b:02x}")).collect::<String>().into_bytes()]).collect();
    words.push(s.to_text().trim().as_bytes().to_vec());
    let found = |bio: &str| {
        let mut w = World::default();
        w.write(
            &s,
            &[
                put(0, "a", 1, T),
                put(1, "b", 1, T),
                put(2, "c", 1, T),
                Op::Star { i: 0, on: true, at: T },
                Op::Save { link: link(9), name: "theirs".into(), at: T },
            ],
        );
        w.write(&s, &[Op::Gone { i: 1 }, Op::Profile { name: "Ana".into(), bio: bio.into(), avatar: Some(PNG.to_vec().into()), at: T }]);
        let files = opened(&w, &s);
        assert_eq!(files.len(), 5, "favorites, saved, one file of pins, the profile and its picture");
        files.iter().filter(|(p, b)| words.iter().any(|x| b.windows(x.len()).any(|y| y == x) || p.as_bytes().windows(x.len()).any(|y| y == x))).count()
    };
    assert_eq!(found("Hi."), 0);
    assert_eq!(found(s.to_text().trim()), 1, "one put there by hand is noticed");
}
