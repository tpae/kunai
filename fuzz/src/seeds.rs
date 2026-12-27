//! Writes the first inputs of each target into `corpus/`: one of each valid
//! thing, for the fuzzer to change. `cargo run --no-default-features --bin seeds`

use kunai_core::account::Op;
use kunai_core::build::*;
use kunai_core::cids::raw_cid;
use kunai_core::grant::{Terms, Token, grant_body, prepare_grant};
use kunai_core::keychain::{Keychain, KeychainKeys, KeychainPut};
use kunai_core::keys::Seed;
use kunai_core::records::{After, Cited, Finding, Git, Meta, Note, Origin, Signed, VersionRecord, from_cbor_strict, to_cbor};
use kunai_core::tree::{Entry, Kind};
use kunai_core::{git, tree};
use serde::Serialize;

fn main() {
    let mut n = 0;
    let mut put = |target: &str, b: Vec<u8>| {
        let d = format!("{}/corpus/{target}", env!("CARGO_MANIFEST_DIR"));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(format!("{d}/seed-{n:03}"), b).unwrap();
        n += 1;
    };
    const NOW: u64 = 1_800_000_000;
    let (seed, at) = (Seed::from_bytes([3; 32]), "https://kunai.example");
    let key = seed.root_key(0, 0);

    // Records and bodies.
    let text = prepare_publish(
        &seed,
        0,
        None,
        &Draft { text: b"hello\n", meta: kunai_core::lang::meta_for("markdown", Some("a title".into())), findings: vec![] },
        NOW,
    )
    .unwrap();
    let (file, mut blocks) = tree::build_file("a.txt", b"text", true, &tree::path_key(&key, "a.txt").unwrap()).unwrap();
    let (link, b) = tree::build_symlink("b", b"a.txt", &tree::path_key(&key, "b").unwrap()).unwrap();
    blocks.extend(b);
    let root = tree::build_root(vec![("a.txt".into(), file), ("b".into(), link)], &key, &mut |b| blocks.push(b)).unwrap();
    let repo = prepare_publish_tree(&seed, 0, None, &root, None, &[], NOW).unwrap();
    let token = Token::from_bytes([7; 32]);
    let t = Terms {
        key: &key,
        path: "",
        route: &[],
        version: None,
        follow: None,
        label: Some("for a friend"),
        expires: Some(NOW + 60),
        window: Some(60),
        fork: false,
        forked: None,
    };
    let g = prepare_grant(&seed, 0, at, &token, &t, NOW).unwrap();
    let cids = [text.content_cid, text.version_cid];
    let stage = prepare_stage(&seed, 0, at, &blocks, NOW).unwrap();
    let unpin = prepare_unpin(&seed, 0, at, Some(text.version_cid), NOW).unwrap();
    let claim = prepare_claim(&seed, 0, at, "claim", NOW).unwrap();
    for b in [
        text.body.encode(),
        repo.body.encode(),
        text.body.version.clone(),
        repo.body.version.clone(),
        text.body.head.clone(),
        to_cbor(&g),
        grant_body(&g).encode(),
        unpin.command.clone(),
        unpin.encode(),
        claim.claim.clone(),
        claim.encode(),
        prepare_have(&seed, 0, at, &cids, NOW).unwrap().encode(),
        stage.encode(),
    ] {
        put("records", b);
    }

    let author = Git {
        id: vec![2; 20],
        author: Some(b"A <a@b> 1 +0000".to_vec()),
        committer: Some(b"A <a@b> 1 +0000".to_vec()),
        headers: Some(b"x y\n".to_vec()),
        message: Some(b"m\n".to_vec()),
        parents: None,
    };
    let meta = |mime: &str, git: Git| Meta { title: Some("t".into()), mime: mime.into(), lang: None, git, ..Default::default() };
    for (body, m) in [(&text.body.version, meta("text/plain", git::unstamped())), (&repo.body.version, meta(kunai_core::records::TREE_MIME, author))] {
        let mut v: VersionRecord = from_cbor_strict(body).unwrap();
        v.enc.meta = to_cbor(&m);
        v.enc.own = to_cbor(&Note { findings: vec![Finding { n: 0, path: "a".into(), line: 1, kind: "key".into() }], ..Default::default() });
        put("signed", to_cbor(&v));
    }
    put("heads", text.body.head.clone());
    put("ipns", text.body.ipns.clone());

    // Real proofs whole, and without what comes before their steps.
    let real = concat!(env!("CARGO_MANIFEST_DIR"), "/../crates/kunai-core/tests/fixtures/ots");
    for f in std::fs::read_dir(real).unwrap() {
        let p = f.unwrap().path();
        let b = std::fs::read(&p).unwrap();
        if p.extension().is_some_and(|e| e == "ots") {
            put("proofs", b[31 + 34..].to_vec());
            put("proofs", b);
        }
    }
    let line = std::fs::read_to_string(format!("{real}/headers.txt")).unwrap();
    let h: Vec<&str> = line.lines().find(|l| !l.starts_with('#') && !l.is_empty()).unwrap().split(' ').collect();
    put("proofs", format!("{} {}", h[h.len() - 2], h[h.len() - 1]).into_bytes());

    // A directory in two blocks: each entry list with its two bytes before it.
    let e = |name: &str, kind| Entry {
        name: name.into(),
        kind,
        size: 4,
        exec: false,
        git: if kind == Kind::Part { vec![0; 20] } else { vec![1; 20] },
        epoch: 0,
        mode: None,
    };
    let part = |pick: u8, es: &[Entry]| {
        let mut b = to_cbor(&es);
        b.resize(b.len().next_multiple_of(4), 0);
        [vec![pick, (b.len() / 4) as u8], b].concat()
    };
    for lists in [
        vec![part(0, &[e("a", Kind::File), e("b", Kind::Symlink)])],
        vec![part(1, &[e("a", Kind::File)]), part(2, &[e("a", Kind::Dir)])],
        vec![part(0, &[e("a", Kind::File)]), part(2, &[e("a", Kind::Part)]), part(4, &[e("a", Kind::Part), e("b", Kind::Part)])],
        vec![part(0, &[e("big", Kind::Chunked), e("sub", Kind::Gitlink)])],
    ] {
        put("tree", lists.concat());
    }
    let list = |size: u64, picks: &[u8]| [&[picks.len() as u8][..], &size.to_le_bytes(), picks].concat();
    put("chunk_lists", list(6, &[0, 1]));
    put("chunk_lists", [list(12, &[0, 0, 0]), list(6, &[0, 1]), list(18, &[3, 4])].concat());

    let lines = "a line of text\n".repeat(20);
    put("pieces", [&[0], &kunai_core::squeeze::squeeze(lines.as_bytes()).expect("it gets smaller")[..]].concat());
    // Links as (block, size, shift): two pieces, and a list of two lists.
    put("pieces", vec![0, 2, 0, 4, 0, 1, 2, 0]);
    put("pieces", vec![0, 2, 0, 4, 0, 1, 2, 0, 2, 3, 200, 0, 0, 4, 0, 2, 4, 6, 0, 5, 204, 0]);

    // What a link's token opens, and what its owner notes.
    #[derive(Serialize)]
    struct Wrapped {
        #[serde(with = "serde_bytes")]
        key: Vec<u8>,
        epoch: u64,
        name: Option<String>,
        route: Vec<serde_bytes::ByteBuf>,
    }
    put("grants", to_cbor(&Wrapped { key: vec![1; 32], epoch: 0, name: None, route: vec![] }));
    put("grants", to_cbor(&Wrapped { key: vec![1; 32], epoch: 1, name: Some("a".into()), route: vec![serde_bytes::ByteBuf::from(vec![2; 8])] }));
    put("grants", to_cbor(&kunai_core::grant::Note { path: "a/b".into(), label: Some("l".into()), follows: None, fork: true }));
    put("grants", to_cbor(&g));

    let keys = KeychainKeys::from_prf(&[5; 32]).unwrap();
    put("keychain", KeychainPut::new(&keys, b"credential", kunai_core::keychain::seal(&keys, b"credential", &[1; 32]), 0, NOW).encode());
    put("keychain", to_cbor(&Keychain { schema: 3, seed: vec![1; 32] }));
    put("keychain", to_cbor(&Op::Star { i: 1, on: true, at: NOW }));
    put("keychain", format!("{at}/s/{}", token.text()).into_bytes());

    let mut car = vec![50];
    car.extend(kunai_core::car::header(&[root.cid]));
    blocks.iter().for_each(|(c, b)| kunai_core::car::put_block(&mut car, c, b));
    put("car", car);
    put("car", [&[0][..], &kunai_core::car::header(&[raw_cid(b"x")])].concat());

    put("git", git::commit_body(&[1; 20], &[[2; 20], [3; 20]], b"A <a@b> 1 +0000", b"C <c@d> 2 -0130", b"gpgsig x\n y\n", b"message\n"));
    put("git", [b"100644 a.txt\0".as_slice(), &[1; 20], b"40000 dir\0", &[2; 20]].concat());
    put("git", b"dir/name.txt".to_vec());

    for l in [
        format!("{at}/s/{}", token.text()),
        format!("{at}/s/{}/v/2/files/a%20b/c.txt", token.text()),
        format!("{at}/p/{}/raw/x", text.pin),
        format!("/v/{}", text.version_cid),
        format!("kunai://127.0.0.1:80/{}", text.pin),
        text.pin.to_string(),
        token.text(),
        "2026-12-21T14:03:00.5+01:30".into(),
        "bytes=1-5".into(),
        "bytes=-5".into(),
    ] {
        put("links", l.into_bytes());
    }

    for t in [
        "a.rs\nfn main() { let s = \"a\\\"b\"; } // c\n/* x */ 'a' 0x1f\n",
        "a.html\n<!-- c --><a href=\"x\">t</a>\n<style>b{}</style>\n",
        "a.csv\na,b\n\"x, y\",1\n",
        "README.md\n# T\n\n- a\n- [x](y)\n\n```rs\nfn\n```\n|a|b|\n|-|-|\n|1|2|\n",
        "a.py\ndef f():\n  '''doc'''\n  return 1 # c\n",
        "a.json\n{\"a\": [1, null, \"b\"]}\n",
        "x.env\nAWS_SECRET_ACCESS_KEY=abcdabcdabcdabcdabcdabcdabcdabcdabcdabcd\n",
    ] {
        put("render", t.into());
    }

    for i in 0..22u8 {
        put("http", [&[i][..], if i == 1 || i == 2 { b"README.md\nbytes=0-3\n\n" } else { b"\n\ntext/html\n" }].concat());
    }
    for q in ["ls=1", "raw=1", "bundle=1", "download=1", "v=1", "history=1"] {
        put("http", [&[4][..], q.as_bytes()].concat());
    }
    let bodies = [text.body.encode(), stage.encode(), unpin.encode(), claim.encode(), grant_body(&g).encode()];
    for (i, b) in bodies.into_iter().enumerate() {
        put("http", [vec![22 + [0u8, 2, 7, 5, 8][i]], b].concat());
    }

    // Session 10: names, merges, submodules, links that follow, many versions.
    let sr = |name: &str, id: Vec<u8>, tags: Vec<Vec<u8>>, what: Option<&str>| kunai_fuzz::SealedRef {
        name: name.into(),
        id,
        tags: tags.into_iter().map(serde_bytes::ByteBuf::from).collect(),
        what: what.map(Into::into),
    };
    let tag = format!("object {}\ntype commit\ntag v1\ntagger T <t@u> 1 +0000\n\nm\n", git::hex(&[1; 20])).into_bytes();
    let tag_id = git::oid_of("tag", &tag).to_vec();
    let refs = vec![
        sr("refs/heads/main", vec![1; 20], vec![], None),
        sr("refs/heads/a/b", vec![1; 20], vec![], None),
        sr("refs/notes/commits", vec![1; 20], vec![], None),
        sr("refs/tags/tree", vec![1; 20], vec![], Some("tree")),
        sr("refs/tags/v1", tag_id, vec![tag.clone()], None),
    ];
    let sorted = |mut r: Vec<kunai_fuzz::SealedRef>| {
        r.sort_by(|a, b| a.name.cmp(&b.name));
        r
    };
    put("names", to_cbor(&kunai_fuzz::Sealed { default: Some("refs/heads/main".into()), refs: sorted(refs) }));
    put("names", to_cbor(&kunai_fuzz::Sealed { default: None, refs: vec![sr("refs/heads/x", vec![1; 20], vec![], None)] }));
    put("names", tag);
    put("names", b"refs/heads/topic/one".to_vec());
    let names = kunai_core::names::Names {
        default: Some("refs/heads/main".into()),
        refs: [("refs/heads/main".to_string(), kunai_core::names::Ref::commit(text.version_cid, [1; 20]))].into(),
        last: 1,
        ..Default::default()
    };
    let head = names.head_record(&seed, 0, 2, Some(raw_cid(b"h")), text.version_cid).unwrap().encode();
    put("heads", head.clone());
    put("records", head);
    let prune = prepare_prune(&seed, 0, at, &cids, NOW).unwrap().encode();
    put("records", prune.clone());
    put("tree", part(0, &[Entry { mode: Some("100664".into()), ..e("a", Kind::File) }]));
    let follow = kunai_core::names::handle(&key, "refs/heads/x");
    let t = Terms { version: None, follow: Some((follow, "refs/heads/x")), label: None, ..t };
    put("grants", to_cbor(&prepare_grant(&seed, 0, at, &token, &t, NOW).unwrap()));
    #[derive(Serialize)]
    struct Follows {
        #[serde(with = "serde_bytes")]
        key: Vec<u8>,
        epoch: u64,
        name: Option<String>,
        route: Vec<serde_bytes::ByteBuf>,
        follow: serde_bytes::ByteBuf,
    }
    put("grants", to_cbor(&Follows { key: vec![1; 32], epoch: 0, name: None, route: vec![], follow: serde_bytes::ByteBuf::from(follow.to_vec()) }));
    put("http", [&[34][..], format!("{{\"versions\":[[\"{}\"]],\"send\":\"records\"}}", text.version_cid).as_bytes()].concat());
    put("http", [vec![35], prune].concat());

    // Schema 4: a version, a head and a grant that hold all they may.
    let (d, other) =
        (Draft { text: b"hello\n", meta: kunai_core::lang::meta_for("markdown", None), findings: vec![] }, Seed::from_bytes([4; 32]).pin_key(0).pin_id());
    let from = Origin::new(&other, text.version_cid);
    let with = With {
        after: Some(After { height: 900_123, hash: serde_bytes::ByteBuf::from(vec![7; 32]) }),
        sources: vec![Cited { pin: from.pin.clone(), version: from.version, content: Some(serde_bytes::ByteBuf::from(vec![1; 20])) }],
        forked: Some(from.clone()),
        proofs: vec![(text.version_cid, raw_cid(b"proof"))],
    };
    let p = prepare_publish_with(&seed, 0, None, &d, &key, &with, NOW).unwrap();
    for t in ["records", "signed"] {
        put(t, p.body.version.clone());
    }
    for t in ["records", "heads"] {
        put(t, p.body.head.clone());
    }
    let mut v: VersionRecord = from_cbor_strict(&p.body.version).unwrap();
    let meta = Meta { sources: with.sources.clone(), forked: with.forked.clone(), ..kunai_core::lang::meta_for("rust", Some("a".into())) };
    v.enc.meta = to_cbor(&meta);
    put("signed", to_cbor(&v));
    v.ext = from_cbor_strict(&to_cbor(&std::collections::BTreeMap::from([("new", 1)]))).unwrap();
    put("signed", to_cbor(&v));
    v.crit = Some(vec!["new".into()]);
    put("signed", to_cbor(&v));
    put("records", to_cbor(&v));
    let t = Terms { fork: true, forked: Some(from), version: None, follow: None, label: None, ..t };
    put("grants", to_cbor(&prepare_grant(&seed, 0, at, &token, &t, NOW).unwrap()));
    put("keychain", to_cbor(&Op::Agent { name: "reviewer".into(), at: NOW }));
    let aside = prepare_aside(&seed, 0, at, &[seal_proof(&key, b"proof")], NOW).unwrap().encode();
    put("records", aside.clone());
    put("http", [vec![254], aside].concat());
}
