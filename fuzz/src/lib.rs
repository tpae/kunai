//! What each fuzz target does with its input. A target fails by a panic, an
//! overflow (checks are on), a read without end or a timeout.
//!
//! Where the interesting part of a format is signed or sealed, the target
//! signs or seals the input itself: a stranger holds the keys of their own
//! pins and links, so they can too.

use kunai_core::build::{Draft, prepare_publish};
use kunai_core::cids::{self, Cid, cbor_cid};
use kunai_core::crypto::{AD_GRANT_BODY, AD_GRANT_OWN, ad_grant, ad_meta, ad_names, ad_names_own, ad_own, ad_tree, seal_as, seal_det, seal_padded_as};
use kunai_core::grant::{Grant, Terms, Token, prepare_grant};
use kunai_core::keychain::{self, KeychainKeys, KeychainPut};
use kunai_core::keys::{NodeKey, Seed};
use kunai_core::names::{self, Names, tag_target};
use kunai_core::pinid::PinId;
use kunai_core::records::{Claim, Command, HeadNames, HeadRecord, Note, Signed, VersionRecord, from_cbor_strict, to_cbor};
use kunai_core::tree::{self, Child, ChunkList, Entry, Kind, TreeBlock};
use kunai_core::verify::PinState;
use kunai_core::wire::{BatchBody, ClaimBody, CommandBody, GrantBody, HaveBody, ProofBody, PruneBody, PublishBody, StageBody};
use kunai_core::{Error, Result, account, car, git, ipns, links, ots, verify};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

type Target = fn(&[u8]);
pub const TARGETS: [(&str, Target); 16] = [
    ("records", records),
    ("signed", signed),
    ("heads", heads),
    ("names", names),
    ("tree", tree),
    ("chunk_lists", chunk_lists),
    ("pieces", pieces),
    ("grants", grants),
    ("keychain", keychain),
    ("car", car),
    ("git", git),
    ("links", links),
    ("ipns", ipns),
    ("proofs", proofs),
    ("render", render),
    ("http", http),
];

/// The clock of every target, so that a run can be repeated.
const NOW: u64 = 1_800_000_000;

fn seed() -> Seed {
    Seed::from_bytes([3; 32])
}
fn pin() -> PinId {
    seed().pin_key(0).pin_id()
}
fn root() -> NodeKey {
    seed().root_key(0, 0)
}

/// Every request body and record, as it comes from the network.
pub fn records(b: &[u8]) {
    let _ = PublishBody::decode(b);
    let _ = BatchBody::decode(b);
    let _ = StageBody::decode(b);
    let _ = HaveBody::decode(b);
    let _ = PruneBody::decode(b);
    let _ = CommandBody::decode(b);
    let _ = ClaimBody::decode(b);
    let _ = GrantBody::decode(b);
    let _ = Command::decode_verified(&cbor_cid(b), b);
    let _ = from_cbor_strict::<Claim>(b).map(|c| c.verify());
    let _ = kunai_core::records::check_schema(b);
    let c = cbor_cid(b);
    let _ = verify::verify_version_any(&c, b);
    let _ = verify::verify_head(&pin(), &c, b);
    let _ = kunai_core::tree::links_of(&c, b);
}

/// A version record that its owner signed, whatever is in it.
pub fn signed(b: &[u8]) {
    let k = seed().pin_key(0);
    let Ok(mut v) = from_cbor_strict::<VersionRecord>(b) else { return };
    v.pin = k.public().to_vec();
    v.enc.alg = kunai_core::crypto::ALG.into();
    let (c, b) = v.sign_with(&k).to_block();
    let Ok(v) = verify::verify_version(&k.pin_id(), &c, &b) else { return };
    let _ = v.body_cid();
    let _ = verify::verify_link(&v, &c, &v);
    let _ = verify::open_meta(&v, &root());
    // The metadata as its owner sealed it.
    if let Ok(m) = from_cbor_strict::<kunai_core::records::Meta>(&v.enc.meta) {
        let _ = m.check_shape(v.is_tree());
        let _ = m.git.check_shape();
        let _ = git::version_commit(&m, "k51", v.created, &[1; 20], &[[2; 20]]);
        let _ = git::single_file_name(&m);
        let _ = git::single_file_tree(&m, b"text");
        let _ = kunai_core::lang::lang_of(&m);
        let _ = kunai_core::util::shown(m.title.as_deref().unwrap_or(""));
    }
    let _ = from_cbor_strict::<Note>(&v.enc.own);
    let _ = kunai_core::util::rfc3339(v.created);
    // And sealed again, as the schema does it, so that it opens.
    let (p, mut v) = (*k.pin_id().public(), v);
    v.enc.meta = seal_as(v.schema, &root().meta_key(), &ad_meta(&p, v.n), &v.enc.meta);
    v.enc.own = seal_padded_as(v.schema, &[9; 32], &ad_own(&p, v.n), &v.enc.own);
    let _ = verify::open_note(&v, &[9; 32]);
    if let Ok(m) = verify::open_meta(&v, &root()) {
        assert!(m.sources.len() <= kunai_core::records::MAX_SOURCES);
        let _ = m.sources.iter().map(|c| c.pin_id()).chain(m.forked.iter().map(|o| o.pin_id())).all(|p| p.is_ok());
    }
}

/// A head record, an IPNS record and a version as one state.
pub fn heads(b: &[u8]) {
    let k = seed().pin_key(0);
    let Ok(mut h) = from_cbor_strict::<HeadRecord>(b) else { return };
    h.pin = k.public().to_vec();
    let (c, hb) = h.sign_with(&k).to_block();
    let Ok(h) = verify::verify_head(&k.pin_id(), &c, &hb) else { return };
    let rec = ipns::IpnsRecord::sign(&k, &c, h.seq, NOW + 60, h.seq).encode();
    let _ = verify::verify_ipns(&k.pin_id(), &rec, NOW);
    let _ = verify::verify_state(&k.pin_id(), &rec, &hb, &hb, NOW);
}

/// The list of names inside a head record: what an owner's client opens, and
/// the holder of a leaked key could have written.
#[derive(Serialize, Deserialize)]
pub struct Sealed {
    pub default: Option<String>,
    pub refs: Vec<SealedRef>,
}
#[derive(Serialize, Deserialize)]
pub struct SealedRef {
    pub name: String,
    #[serde(with = "serde_bytes")]
    pub id: Vec<u8>,
    pub tags: Vec<serde_bytes::ByteBuf>,
    pub what: Option<String>,
}

/// A sealed list of names that is the input, in a record with the handles
/// that it needs. What opens can be written and opens as the same names.
pub fn names(b: &[u8]) {
    let _ = tag_target(b);
    if let Ok(s) = std::str::from_utf8(b) {
        let _ = names::check_ref(s);
    }
    let (s, k, key) = (seed(), seed().pin_key(0), root());
    static FIRST: std::sync::OnceLock<PinState> = std::sync::OnceLock::new();
    let first = FIRST.get_or_init(|| {
        let d = Draft { text: b"x", meta: kunai_core::lang::meta_for("text", None), findings: vec![] };
        let p = prepare_publish(&s, 0, None, &d, NOW).expect("a version").body;
        verify::verify_state(&k.pin_id(), &p.ipns, &p.head, &p.version, NOW).expect("a state").0
    });
    let listed = from_cbor_strict::<Sealed>(b).map(|l| l.refs).unwrap_or_default();
    let mut refs: Vec<_> = listed.iter().map(|r| (serde_bytes::ByteBuf::from(names::handle(&key, &r.name).to_vec()), first.version)).collect();
    refs.sort_by(|a, b| a.0.cmp(&b.0));
    // Sealed as each schema does it; what comes out may be read differently.
    let mut state = first.clone();
    for schema in [3, 4] {
        let sealed = seal_padded_as(schema, &names::names_key(&key), &ad_names(&k.public()), b);
        let own = seal_padded_as(schema, &s.owner_key(0), &ad_names_own(&k.public()), b);
        let head = HeadNames { replaces: Some(first.head_record), last: 1, epoch: 0, refs: refs.clone(), kept: vec![], sealed, own };
        state = PinState { names: Some(head), schema, ..first.clone() };
        let _ = Names::of_owner(&s, 0, &state);
        let _ = Names::open(&state, &key);
    }
    let Ok(n) = Names::open(&state, &key) else { return };
    let h = n.head_record(&s, 0, 2, None, first.version).expect("names that were read can be written");
    let (c, b) = h.to_block();
    let h = verify::verify_head(&k.pin_id(), &c, &b).expect("what is written is read");
    let again = Names::open(&PinState { names: h.names, ..first.clone() }, &key).expect("it opens");
    assert_eq!(again, n);
}

/// Blocks a stranger made, by CID; the reads of them are counted.
struct Blocks {
    held: HashMap<Cid, Vec<u8>>,
    reads: usize,
}
impl Blocks {
    fn get(&mut self, c: &Cid) -> Result<Vec<u8>> {
        self.reads += 1;
        assert!(self.reads < 100_000, "it reads without end");
        self.held.get(c).cloned().ok_or_else(|| Error::Invalid("no such block".into()))
    }
}

/// Directories whose entries are the input: for each, a byte for how many
/// earlier blocks it links to and entries as CBOR, up to a zero byte.
/// Names, kinds, sizes and links are the stranger's.
pub fn tree(b: &[u8]) {
    let _ = tree::tree_block(&cbor_cid(b), b);
    let key = root();
    let mut blocks = Blocks { held: HashMap::new(), reads: 0 };
    let leaf = tree::seal_text(&key, b"leaf");
    blocks.held.insert(leaf.0, leaf.1);
    let mut made = vec![leaf.0];
    let mut rest = b;
    // The last one made is the root; keys depend on the way down, so each
    // is sealed under the root's key and under that of a child called "a".
    while let [pick, len, more @ ..] = rest {
        let (body, next) = more.split_at((*len as usize * 4).min(more.len()));
        rest = next;
        let at = if pick & 1 == 0 { key.clone() } else { key.child("a", 0) };
        let entries: Vec<Entry> = from_cbor_strict(body).unwrap_or_default();
        let links: Vec<Cid> = entries.iter().enumerate().map(|(i, _)| made[(*pick as usize / 2 + i) % made.len()]).collect();
        let parts = entries.first().is_some_and(|e| e.kind == Kind::Part);
        let tags = entries.iter().flat_map(|e| if parts { [0; 8] } else { at.child(&e.name, e.epoch).tag() }).collect();
        let plain = if entries.is_empty() { body.to_vec() } else { to_cbor(&entries) };
        let block = to_cbor(&TreeBlock { links, tags, sealed: seal_det(&at.seal_key(), &ad_tree(&at.pin), &plain) });
        made.push(cbor_cid(&block));
        blocks.held.insert(cbor_cid(&block), block);
    }
    for c in made {
        blocks.reads = 0;
        let mut src = |x: &Cid| blocks.get(x);
        let Ok(node) = tree::load_node(&mut src, &c, &key) else { continue };
        let _ = tree::node_summary(&mut src, &node);
        for name in ["a", "README.md", "\u{e9}"] {
            let _ = tree::lookup(&mut src, &node, name);
        }
        let _ = tree::resolve(&mut src, &c, &key, "a/a/b");
        let _ = tree::follow(&mut src, &c, &[key.child("a", 0).tag()], &key.child("a", 0), "a");
        for k in tree::list_dir(&mut src, &node).unwrap_or_default() {
            let _ = tree::read_file(&mut src, &k);
            let _ = tree::spans(&mut src, &k, 0, k.entry.size);
            let _ = tree::read_range(&mut src, &k, k.entry.size / 2, k.entry.size.min(k.entry.size / 2 + 100));
        }
    }
}

/// Chunk lists that name each other, read with small chunks and lists.
pub fn chunk_lists(b: &[u8]) {
    let _ = tree::decode_block::<ChunkList>(b);
    let key = root();
    let mut blocks = Blocks { held: HashMap::new(), reads: 0 };
    let mut made: Vec<Cid> = [&b"abcd"[..], b"ab", b""]
        .map(|t| {
            let p = tree::seal_piece(&key, t);
            blocks.held.insert(p.0, p.1);
            p.0
        })
        .to_vec();
    let mut size = 0;
    let mut rest = b;
    while let [n, s @ ..] = rest {
        let Some((head, more)) = s.split_first_chunk::<8>() else { break };
        size = u64::from_le_bytes(*head);
        let (picks, next) = more.split_at((*n as usize).min(more.len()));
        rest = next;
        let l = to_cbor(&ChunkList { chunks: picks.iter().map(|p| made[*p as usize % made.len()]).collect(), size });
        made.push(cbor_cid(&l));
        blocks.held.insert(cbor_cid(&l), l);
    }
    let Some(top) = made.last().copied() else { return };
    let entry = Entry { name: "f".into(), kind: Kind::Chunked, size, exec: false, git: vec![1; 20], epoch: 0, mode: None };
    let c = Child { entry, cid: top, key };
    let mut src = |x: &Cid| blocks.get(x);
    let _ = tree::read_file_param(&mut src, &c, 4, 3, &mut |_| Ok(()));
    let _ = tree::chunk_leaves(&mut src, &top, size, 1, 5, 4, 3);
    let _ = tree::read_file(&mut src, &c);
    let _ = tree::spans(&mut src, &c, size / 3, size / 2);
    let _ = tree::read_range(&mut src, &c, size.saturating_sub(5), size);
}

/// The sealed side of a piece list, for the target below.
#[derive(serde::Serialize)]
struct Inner<'a> {
    cut: &'a str,
    #[serde(with = "serde_bytes")]
    sizes: &'a [u8],
}

/// Compressed blocks and piece lists whose owner is the stranger: the first
/// byte says which. What opens is no larger than a block; a file has the bytes
/// its entry says or is refused; and what is compressed here opens again.
pub fn pieces(b: &[u8]) {
    let key = root().squeezing(true);
    let Some((way, b)) = b.split_first() else { return };
    let ad = kunai_core::crypto::ad_file_squeezed(&key.pin);
    let form = if way & 1 == 0 { b.to_vec() } else { [&[1], b].concat() };
    if let Ok(t) = tree::open_text(&key, &seal_det(&key.seal_key(), &ad, &form)) {
        assert!(t.len() <= kunai_core::MAX_BLOCK);
    }
    assert_eq!(tree::open_text(&key, &tree::seal_text(&key, b).1).expect("what is sealed opens"), b);
    let _ = tree::decode_block::<tree::PieceList>(b);

    let mut blocks = Blocks { held: HashMap::new(), reads: 0 };
    let mut made: Vec<Cid> = [&b"abcd"[..], b"ab", b"", &[b'x'; 200]]
        .map(|t| {
            let p = tree::seal_piece(&key, t);
            blocks.held.insert(p.0, p.1);
            p.0
        })
        .to_vec();
    let mut rest = b;
    let mut size = 0u64;
    // A list: how many links, then for each which block and what size it says.
    while let [n, s @ ..] = rest {
        let n = (*n as usize % 9).min(s.len() / 3);
        let (links, next) = s.split_at(n * 3);
        rest = next;
        let said: Vec<u64> = links.chunks(3).map(|l| u64::from(l[1]) << (l[2] % 64)).collect();
        size = said.iter().fold(0, |a: u64, b| a.wrapping_add(*b));
        let sizes: Vec<u8> = said.iter().flat_map(|s| s.to_be_bytes()).collect();
        let inner = to_cbor(&Inner { cut: if n.is_multiple_of(2) { "keyed" } else { "fixed" }, sizes: &sizes });
        let pieces = links.chunks(3).map(|l| made[l[0] as usize % made.len()]).collect();
        let l = to_cbor(&tree::PieceList { pieces, sealed: seal_det(&key.seal_key(), &kunai_core::crypto::ad_pieces(&key.pin), &inner) });
        made.push(cbor_cid(&l));
        blocks.held.insert(cbor_cid(&l), l);
        if made.len() > 40 {
            break;
        }
    }
    let Some(top) = made.last().copied().filter(|_| made.len() > 4) else { return };
    let entry = Entry { name: "f".into(), kind: Kind::Chunked, size, exec: false, git: vec![1; 20], epoch: 0, mode: None };
    let c = Child { entry, cid: top, key };
    let mut src = |x: &Cid| blocks.get(x);
    let mut got = 0;
    let whole = tree::read_file_with(&mut src, &c, &mut |p| {
        got += p.len() as u64;
        Ok(())
    });
    assert!(whole.is_err() || got == size);
    let _ = tree::spans(&mut src, &c, size / 3, size / 2);
    let (from, to) = (size / 2, size.min((size / 2).saturating_add(5)));
    if let Ok(r) = tree::read_range(&mut src, &c, from, to) {
        assert_eq!(r.len() as u64, to - from);
    }
}

/// A grant as it comes, and one whose sealed parts are the input.
pub fn grants(b: &[u8]) {
    let _ = Grant::decode(b);
    let token = Token::from_bytes([7; 32]);
    let (s, key) = (seed(), root());
    let t = Terms { key: &key, path: "", route: &[], version: None, follow: None, label: None, expires: None, window: None, fork: false, forked: None };
    let mut g = prepare_grant(&s, 0, "https://kunai.example", &token, &t, NOW).expect("a grant");
    let (p, l) = (*pin().public(), token.lookup());
    for schema in [3, 4] {
        g.schema = schema;
        g.body = seal_padded_as(schema, &token.wrap(), &ad_grant(AD_GRANT_BODY, &p, &l), b);
        g.own = seal_padded_as(schema, &[9; 32], &ad_grant(AD_GRANT_OWN, &p, &l), b);
        let _ = g.open(&token.wrap());
        let _ = g.note(&[9; 32]);
        let _ = g.followed();
    }
    if let Ok(mut g) = from_cbor_strict::<Grant>(b) {
        g.pin = p.to_vec();
        let g = g.sign_with(&s.pin_key(0));
        if let Ok(g) = Grant::decode(&to_cbor(&g)) {
            let _ = g.ends(Some(g.created));
            let _ = g.ends(Some(u64::MAX));
            let _ = g.short_id();
        }
    }
}

/// The sealed keychain and the requests around it.
pub fn keychain(b: &[u8]) {
    let keys = KeychainKeys::from_prf(&[5; 32]).expect("32 bytes");
    let _ = KeychainPut::decode_verified(b, NOW);
    let _ = keychain::open(&keys, b"credential", b);
    let _ = keychain::verify_get(&[4; 32], b, NOW, b, NOW);
    if let Ok(p) = from_cbor_strict::<KeychainPut>(b) {
        let p = KeychainPut::new(&keys, &p.credential, p.data, p.version, NOW);
        let _ = KeychainPut::decode_verified(&p.encode(), NOW);
    }
    // The owner's own list of pins and links, from a server that may lie.
    let _ = std::str::from_utf8(b).map(account::saved_link);
    let _ = account::avatar_name(b);
    let _ = from_cbor_strict::<account::Op>(b).map(|o| account::check(&o));
}

/// A stream in pieces: the first byte says how long they are.
pub fn car(b: &[u8]) {
    let Some((step, b)) = b.split_first() else { return };
    let mut d = car::Decoder::new(4096);
    let mut all = || -> Result<()> {
        for piece in b.chunks(*step as usize + 1) {
            d.feed(piece);
            let _ = d.roots()?;
            while let Some((c, block)) = d.next_block()? {
                cids::check(&c, &block)?;
                let _ = car::links(&c, &block);
                let _ = kunai_core::tree::links_of(&c, &block);
            }
        }
        d.finish()
    };
    let _ = all();
}

/// Objects of a repository that is somebody else's.
pub fn git(b: &[u8]) {
    if let Ok(c) = git::parse_commit(b) {
        let _ = git::hex(&c.tree);
    }
    let _ = kunai_cli::remote_helper::push::parse_tree(b);
    let text = String::from_utf8_lossy(b);
    let _ = tree::check_name(&text);
    let _ = tree::segments(&text);
    let _ = tree::fold(&tree::nfc(&text));
}

/// Addresses, share-link paths and what their parts hold.
pub fn links(b: &[u8]) {
    let Ok(s) = std::str::from_utf8(b) else { return };
    if let Ok(l) = links::parse(s) {
        let _ = links::parse(&links::format("https://kunai.example", &l.target)).expect("what is written is read");
    }
    let _ = links::parse(&format!("https://kunai.example/s/{s}"));
    let _ = links::decode_name(s);
    assert_eq!(links::decode_name(&links::encode_name(s)).as_deref().ok(), Some(s));
    let _ = Token::parse(s);
    let _ = PinId::parse(s);
    let _ = cids::parse(s);
    let _ = kunai_core::util::origin(s);
    let _ = kunai_core::util::parse_rfc3339(s);
    let _ = kunai_cli::remote_helper::remote::parse_url(s);
    let _ = kunai_server::link::disposition(s);
    let mut h = axum::http::HeaderMap::new();
    if let Ok(v) = axum::http::HeaderValue::from_str(s) {
        h.insert(axum::http::header::RANGE, v);
        for size in [0, 1, 1000, u64::MAX] {
            if let Ok(Some((a, b))) = kunai_server::link::parse_range(&h, size) {
                assert!(a < b && b <= size);
            }
        }
    }
    assert!(!kunai_core::util::shown(s).contains(|c: char| c.is_control()));
}

pub fn ipns(b: &[u8]) {
    let _ = verify::verify_ipns(&pin(), b, NOW);
    if let Ok(r) = ipns::IpnsRecord::decode(b) {
        let _ = r.signed_ttl();
        let _ = ipns::IpnsRecord::decode(&r.encode());
    }
    let _ = kunai_server::store::record_cache(b);
}

/// A timestamp's proof: a whole file; what follows the digest of a version, as
/// a proof and as a calendar's answer; and a source's header.
pub fn proofs(b: &[u8]) {
    let _ = ProofBody::decode(b);
    // The block that a head names: what was sealed, and anything else.
    let (c, sealed) = kunai_core::build::seal_proof(&root(), b);
    assert!(kunai_core::build::open_proof(&root(), &c, &sealed).expect("what was sealed") == b);
    let _ = kunai_core::build::open_proof(&root(), &cids::raw_cid(b), b);
    let of = |digest: &[u8]| Cid::try_from([&[1, 0x71, 0x12, 0x20][..], digest].concat()).expect("a CID");
    let on = ots::Calendars::parse(ots::CALENDARS).expect("the public ones");
    let begin = b"\x00OpenTimestamps\x00\x00Proof\x00\xbf\x89\xe2\xe8\x84\xe8\x92\x94\x01\x08";
    let (zero, version) = ([0; 32], of(&[0; 32]));
    for (v, file) in [(b.get(begin.len()..begin.len() + 32).map_or(version, of), b.to_vec()), (version, [&begin[..], &zero, b].concat())] {
        let Ok(p) = ots::Proof::decode(&v, &file) else { continue };
        let again = p.encode();
        assert!(ots::Proof::decode(&v, &again).expect("what kunai writes") == p);
        assert!(p.pending().len() + p.blocks().len() <= ots::MAX_ENDS);
        let mut twice = p.clone();
        twice.join(p.clone()).expect("the same twice");
        assert!(twice == p);
        let _ = p.check_calendars(&on);
        let few = ots::agreed(1, &[]);
        let _ = p.check(|_| few);
        if let Ok(a) = ots::Answer::decode(&zero, b) {
            let _ = a.check_calendars(&on);
            twice.add(a);
            let _ = ots::Proof::decode(&v, &twice.encode()).expect("within the limits");
        }
    }
    if let Some((hash, raw)) = std::str::from_utf8(b).ok().and_then(|s| s.split_once(' ')) {
        if let Ok(h) = ots::Header::parse(hash, raw) {
            assert_eq!(h.hash_text(), hash.to_ascii_lowercase());
        }
    }
    if let Ok(s) = std::str::from_utf8(b) {
        let _ = ots::Calendars::parse(s);
        let _ = ots::sources(s, false);
    }
}

/// Text of a stranger's file as the server draws it: the first line is the
/// file's name.
pub fn render(b: &[u8]) {
    let Ok(s) = std::str::from_utf8(b) else { return };
    let (name, text) = s.split_once('\n').unwrap_or(("a.rs", s));
    let lang = kunai_core::lang::for_file(name, text);
    for lang in [lang, name] {
        let _ = kunai_render::kind_of(name, lang);
        let _ = kunai_render::view(name, lang, text);
        let _ = kunai_render::render(text, lang);
        let _ = kunai_render::code_lines(text, lang);
    }
    let _ = kunai_render::line_count(text);
    let _ = kunai_core::lang::guess(text);
    let _ = kunai_core::lang::image_type(name, text.as_bytes());
    let _ = kunai_core::scan::scan(text);
}

mod server;
pub use server::http;

/// A token whose link opens the folder that `http` serves.
pub const TOKEN: [u8; 32] = [7; 32];
