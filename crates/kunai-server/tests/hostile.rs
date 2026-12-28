//! Clients that do not mean well: forged addresses, bodies that never end,
//! readers that stop, blocks and records made to break the server, commands
//! sent twice. The server is a process of its own, so a crash shows.

mod common;

use common::{Server, get, http, within};
use kunai_core::build::{prepare_claim, prepare_publish_tree, sign_command};
use kunai_core::cids::{cbor_cid, raw_cid};
use kunai_core::grant::{Terms, Token, prepare_grant};
use kunai_core::keychain::{KeychainKeys, KeychainPut, seal};
use kunai_core::keys::Seed;
use kunai_core::records::{Signed, VersionRecord, from_cbor_strict, to_cbor};
use kunai_core::tree::TreeBlock;
use kunai_core::wire::PublishBody;
use serde_json::Value;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

fn now() -> u64 {
    kunai_cli::now()
}

/// The status of a publish of garbage, with these headers.
fn garbage(s: &Server, headers: &[(&str, &str)]) -> u16 {
    let mut r = http().post(s.url("/api/v1/publish")).body(vec![1u8; 10]);
    for (k, v) in headers {
        r = r.header(*k, *v);
    }
    r.send().unwrap().status().as_u16()
}

const TWO: [(&str, &str); 2] = [("KUNAI_RATE_IP_BURST", "2"), ("KUNAI_RATE_IP_PER_MIN", "0.0001")];

// ------------------------------------------------- the address of a request

#[test]
fn a_forged_forwarding_header_does_nothing() {
    let s = Server::start(&TWO);
    let codes: Vec<u16> = ["x-forwarded-for", "cf-connecting-ip", "x-real-ip", "forwarded"].iter().map(|h| garbage(&s, &[(h, "192.0.2.1")])).collect();
    assert_eq!(codes, [400, 400, 429, 429]);
}

#[test]
fn a_header_is_believed_from_a_trusted_proxy_only() {
    let with = |proxies: &str, header: &str| Server::start(&[TWO[0], TWO[1], ("KUNAI_TRUSTED_PROXIES", proxies), ("KUNAI_CLIENT_IP_HEADER", header)]);
    // This test is not one of the proxies.
    let s = with("192.0.2.0/24, 2001:db8::/32", "x-real-ip");
    let codes: Vec<u16> = (1..4).map(|i| garbage(&s, &[("x-real-ip", &format!("198.51.100.{i}"))])).collect();
    assert_eq!(codes, [400, 400, 429], "an address that is no proxy named itself");
    // Now it is.
    let s = with("127.0.0.0/8", "x-real-ip");
    let codes: Vec<u16> = (1..4).map(|i| garbage(&s, &[("x-real-ip", &format!("198.51.100.{i}"))])).collect();
    assert_eq!(codes, [400, 400, 400]);
    let codes: Vec<u16> = (0..3).map(|_| garbage(&s, &[("x-real-ip", "198.51.100.9")])).collect();
    assert_eq!(codes, [400, 400, 429]);
}

/// Each proxy adds the address it was called from at the end. What stands
/// before the last address that is no proxy was written by the client.
#[test]
fn a_forwarded_list_is_read_from_its_end() {
    let s = Server::start(&[TWO[0], TWO[1], ("KUNAI_TRUSTED_PROXIES", "127.0.0.1,10.0.0.0/8")]);
    let codes: Vec<u16> = (1..4).map(|i| garbage(&s, &[("x-forwarded-for", &format!("203.0.113.{i}, 198.51.100.7, 10.1.2.3"))])).collect();
    assert_eq!(codes, [400, 400, 429]);
    assert_eq!(garbage(&s, &[("x-forwarded-for", "198.51.100.7, 198.51.100.8")]), 400);
}

/// The settings of before this one, and mistakes, are named at the start and
/// not silently ignored.
#[test]
fn proxy_settings_that_cannot_work_stop_the_start() {
    for (env, says) in [
        (vec![("KUNAI_CLIENT_IP_HEADER", "x-real-ip")], "KUNAI_TRUSTED_PROXIES"),
        (vec![("KUNAI_TRUSTED_PROXIES", "10.0.0.0/40")], "10.0.0.0/40"),
        (vec![("KUNAI_TRUSTED_PROXIES", "my-proxy")], "my-proxy"),
        (vec![("KUNAI_TRUSTED_PROXIES", "10.0.0.1"), ("KUNAI_CLIENT_IP_HEADER", "not a header")], "not a header"),
    ] {
        let s = Server::stopped(&env);
        let mut c = s.command().arg("serve").stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
        let t = Instant::now();
        let ended = loop {
            if let Some(st) = c.try_wait().unwrap() {
                break Some(st);
            }
            if t.elapsed() > Duration::from_secs(5) {
                let _ = c.kill();
                break None;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(ended.is_some_and(|e| !e.success()), "{env:?} was accepted");
        let mut text = String::new();
        c.stderr.take().unwrap().read_to_string(&mut text).unwrap();
        assert!(text.contains(says), "{env:?}: {text}");
    }
}

// ------------------------------------------ bodies, connections and time

fn head(s: &Server, path: &str, length: usize) -> TcpStream {
    let mut t = TcpStream::connect(("127.0.0.1", s.port)).unwrap();
    t.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(t, "POST {path} HTTP/1.1\r\nhost: x\r\ncontent-length: {length}\r\n\r\n").unwrap();
    t
}

/// The first line of the answer, or nothing if the connection closed.
fn line(t: &mut TcpStream) -> String {
    let mut b = [0; 64];
    let n = t.read(&mut b).unwrap_or(0);
    String::from_utf8_lossy(&b[..n]).lines().next().unwrap_or_default().to_string()
}

#[test]
fn an_address_over_its_limit_is_refused_before_its_body() {
    let s = Server::start(&TWO);
    assert_eq!([garbage(&s, &[]), garbage(&s, &[])], [400, 400]);
    let mut t = head(&s, "/api/v1/stage", 16 << 20);
    let at = Instant::now();
    assert!(line(&mut t).contains(" 429 "));
    assert!(at.elapsed() < Duration::from_secs(2));
    // A client that sends all of it before it reads gets the answer too.
    let r = http().post(s.url("/api/v1/stage")).body(vec![0; 15 << 20]).send().unwrap();
    assert_eq!((r.status().as_u16(), r.headers().contains_key("retry-after")), (429, true));
}

fn rss_mib(s: &Server) -> u64 {
    let t = std::fs::read_to_string(format!("/proc/{}/status", s.child.as_ref().unwrap().id())).unwrap();
    t.lines().find_map(|l| l.strip_prefix("VmHWM:")).unwrap().trim().trim_end_matches(" kB").parse::<u64>().unwrap() / 1024
}

#[test]
#[cfg(target_os = "linux")]
fn unfinished_bodies_share_a_bounded_memory() {
    let s = Server::start(&[("KUNAI_BODY_BUFFER_MIB", "64")]);
    let before = rss_mib(&s);
    let all = 15 << 20;
    let mut open = vec![];
    for _ in 0..24 {
        let mut t = head(&s, "/api/v1/stage", all);
        t.set_write_timeout(Some(Duration::from_secs(3))).unwrap();
        let _ = t.write_all(&vec![7; all - 1]);
        open.push(t);
    }
    std::thread::sleep(Duration::from_millis(300));
    let grown = rss_mib(&s) - before;
    assert!(grown < 130, "24 unfinished bodies took {grown} MiB");
    // Somebody else's small write still goes through.
    assert_eq!(garbage(&s, &[]), 400);
    // Those over the limit were told so, with a time to come back.
    let refused = open.iter_mut().map(|t| {
        t.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        usize::from(line(t).contains(" 429 "))
    });
    assert!(refused.sum::<usize>() >= 15);
}

/// Not hostile, only much: what has passed through is not kept.
#[test]
#[cfg(target_os = "linux")]
fn large_uploads_leave_no_memory_behind() {
    use kunai_cli::repo::{FileNode, build_files, publish_tree_new};
    let s = Server::start(&[("KUNAI_RATE_IP_UPLOAD_BURST", "1000000000000"), ("KUNAI_RATE_IP_UPLOAD_PER_HOUR", "1000000000000")]);
    let noise = |n: u64| {
        let mut x = n.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        let mut words = std::iter::repeat_with(|| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x.to_le_bytes()
        });
        words.by_ref().take(125_000).flatten().collect::<Vec<u8>>()
    };
    std::thread::scope(|t| {
        for who in 0..4 {
            let (s, noise) = (&s, &noise);
            t.spawn(move || {
                for round in 0..5 {
                    let files = (0..50).map(|i| (format!("{i}.bin"), FileNode::File { data: noise(who * 1000 + round * 50 + i), exec: false })).collect();
                    publish_tree_new(&s.inst(), &Seed::generate(), None, false, &|k| build_files(&files, k), &|_, _, _, _| {}).unwrap();
                }
            });
        }
    });
    let most = rss_mib(&s);
    assert!(most < 150, "1 GB in blocks of 1 MB took {most} MiB");
}

#[test]
fn one_address_cannot_take_every_connection() {
    let s = Server::start(&[("KUNAI_MAX_CONNECTIONS", "16"), ("KUNAI_HEADER_TIMEOUT_SECS", "2")]);
    std::thread::sleep(Duration::from_millis(100));
    let mut open: Vec<TcpStream> = (0..16).map(|_| TcpStream::connect(("127.0.0.1", s.port)).unwrap()).collect();
    std::thread::sleep(Duration::from_millis(300));
    let mut closed = 0;
    for t in &mut open {
        t.set_read_timeout(Some(Duration::from_millis(30))).unwrap();
        closed += usize::from(matches!(t.read(&mut [0; 1]), Ok(0)) || t.write_all(b"GET").is_err());
    }
    assert!(closed >= 12, "one address holds {} of 16 connections", 16 - closed);
    // Idle ones are closed, before a first request and after one.
    within("idle connections end", 6, || http().get(s.url("/healthz")).send().is_ok_and(|r| r.status() == 200));
    let mut t = TcpStream::connect(("127.0.0.1", s.port)).unwrap();
    t.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
    t.write_all(b"GET /healthz HTTP/1.1\r\nhost: x\r\n\r\n").unwrap();
    let at = Instant::now();
    let mut all = vec![];
    t.read_to_end(&mut all).expect("a connection stays open after its request");
    assert!(all.starts_with(b"HTTP/1.1 200") && at.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_reader_that_stops_is_let_go() {
    let s = Server::start(&[("KUNAI_STREAM_IDLE_SECS", "1"), ("KUNAI_MAX_STREAMS", "4")]);
    let seed = Seed::generate();
    let files = [("big.bin".to_string(), kunai_cli::repo::FileNode::File { data: vec![5; 24 << 20], exec: false })].into();
    let build = |k: &kunai_core::keys::NodeKey| kunai_cli::repo::build_files(&files, k);
    let p = kunai_cli::repo::publish_tree_new(&s.inst(), &seed, None, false, &build, &|_, _, _, _| {}).unwrap();
    let pin = kunai_core::pinid::PinId::parse(&p.published.pin).unwrap();
    let link = kunai_cli::share::create(&s.inst(), &seed, &pin, &Default::default()).unwrap().link;
    let path = link.strip_prefix(&s.base).unwrap();
    for what in ["raw/big.bin", "bundle"] {
        // The one before may still be on its way out.
        within("the last stream has ended", 5, || http().head(format!("{link}/{what}")).send().unwrap().status() == 200);
        std::thread::sleep(Duration::from_millis(200));
        let mut t = TcpStream::connect(("127.0.0.1", s.port)).unwrap();
        write!(t, "GET {path}/{what} HTTP/1.1\r\nhost: x\r\n\r\n").unwrap();
        assert!(line(&mut t).contains(" 200 "), "{what}");
        // One stream for each address: another has to wait for this one.
        let busy = get(&format!("{link}/{what}"));
        assert_eq!(busy.status(), 503, "{what}");
        assert!(busy.headers().contains_key("retry-after"));
        within("the stream that stands still ends", 8, || get(&format!("{link}/{what}")).status() == 200);
        // It was cut off, not finished.
        let mut rest = vec![];
        t.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let _ = t.read_to_end(&mut rest);
        assert!(rest.len() < 24 << 20, "{what} was sent whole to who did not read");
    }
}

// ------------------------------------------------------- blocks and numbers

fn tree_of(links: Vec<kunai_core::cids::Cid>, salt: u64) -> (kunai_core::cids::Cid, Vec<u8>) {
    let mut sealed = vec![9; 48];
    sealed[..8].copy_from_slice(&salt.to_le_bytes());
    let b = to_cbor(&TreeBlock { tags: vec![0; 8 * links.len()], links, sealed });
    (cbor_cid(&b), b)
}

fn publish_tree(s: &Server, seed: &Seed, index: u64, blocks: &[(kunai_core::cids::Cid, Vec<u8>)]) -> Result<Value, String> {
    let inst = s.inst();
    let of = if blocks.iter().any(|b| b.1.len() > 100_000) { 8 } else { kunai_core::wire::MAX_STAGE_BLOCKS };
    for b in blocks.chunks(of) {
        inst.stage(seed, index, b).map_err(|e| format!("{e:#}"))?;
    }
    let root = kunai_core::access::root_child(blocks[blocks.len() - 1].0, seed.root_key(index, 0), 0, kunai_core::git::tree_id(&[]));
    let p = prepare_publish_tree(seed, index, None, &root, None, &[], now()).unwrap();
    inst.publish(&p).map_err(|e| match e {
        kunai_cli::PublishError::Conflict(v) => v.to_string(),
        kunai_cli::PublishError::Other(e) => format!("{e:#}"),
    })
}

#[test]
fn a_tree_nested_without_end_does_not_stop_the_server() {
    let s = Server::start(&[]);
    let seed = Seed::generate();
    let mut chain = vec![tree_of(vec![], 0)];
    for i in 1..30_000 {
        let below = chain[i - 1].0;
        chain.push(tree_of(vec![below], i as u64));
    }
    let r = publish_tree(&s, &seed, 0, &chain);
    assert_eq!(get(&s.url("/healthz")).status(), 200, "{r:?}");
    // The server cannot see what the blocks are for, and takes them; its
    // removal then walks them too.
    r.unwrap();
    kunai_cli::unpin(&s.inst(), &seed, &seed.pin_key(0).pin_id(), None).unwrap();
    within("the blocks go", 30, || s.count("SELECT count(*) FROM held") == 0);
    assert_eq!(get(&s.url("/healthz")).status(), 200);
}

/// Each block links twice to the one before: 2^70 files, in 70 blocks.
#[test]
fn a_tree_that_adds_up_to_more_than_there_is() {
    let s = Server::start(&[]);
    let seed = Seed::generate();
    let file = vec![1; 1000];
    let mut all = vec![(raw_cid(&file), file)];
    for i in 0..70 {
        let c = all[i].0;
        all.push(tree_of(vec![c, c], i as u64));
    }
    let e = publish_tree(&s, &seed, 0, &all).unwrap_err();
    assert!(e.contains("files per version") || e.contains("version holds"), "{e}");
    // The same file, a million times from a few blocks.
    let c = all[0].0;
    let wide: Vec<_> = (0..30).map(|i| tree_of(vec![c; 20_000], i)).collect();
    let mut all = vec![all[0].clone()];
    all.extend(wide.iter().cloned());
    all.push(tree_of(wide.iter().map(|b| b.0).collect(), 99));
    let at = Instant::now();
    let e = publish_tree(&s, &seed, 1, &all).unwrap_err();
    assert!(e.contains("plan"), "{e}");
    assert!(at.elapsed() < Duration::from_secs(20), "{:?}", at.elapsed());
}

fn send(s: &Server, path: &str, body: Vec<u8>) -> (u16, Value) {
    let r = http().post(s.url(path)).body(body).send().unwrap();
    (r.status().as_u16(), r.json().unwrap_or_default())
}

#[test]
fn numbers_the_index_cannot_hold_are_refused() {
    let s = Server::start(&[]);
    let seed = Seed::generate();
    let key = seed.pin_key(0);
    let meta = kunai_core::lang::meta_for("text", None);
    let draft = kunai_core::build::Draft { text: b"x", meta, findings: vec![] };
    // Times that no clock reaches.
    let good = kunai_core::build::prepare_publish(&seed, 0, None, &draft, now()).unwrap();
    let mut v: VersionRecord = from_cbor_strict(&good.body.version).unwrap();
    v.created = u64::MAX;
    let v = to_cbor(&v.sign_with(&key));
    let mut h: kunai_core::records::HeadRecord = from_cbor_strict(&good.body.head).unwrap();
    h.head = cbor_cid(&v);
    h.names.as_mut().unwrap().refs[0].1 = h.head;
    let h = to_cbor(&h.sign_with(&key));
    let ipns = kunai_core::ipns::IpnsRecord::sign(&key, &cbor_cid(&h), 1, now() + 1_000_000, 60_000_000_000).encode();
    let (code, why) =
        send(&s, "/api/v1/publish", PublishBody { schema: good.body.schema, content: good.body.content.clone(), version: v, head: h, ipns }.encode());
    assert_eq!(code, 400, "{why}");
    assert_eq!(s.count("SELECT count(*) FROM pins"), 0);

    s.inst().publish(&good).unwrap();
    let root = seed.root_key(0, 0);
    for expires in [u64::MAX, i64::MAX as u64 + 1] {
        let t = Terms {
            key: &root,
            path: "",
            route: &[],
            version: None,
            label: None,
            expires: Some(expires),
            window: None,
            follow: None,
            fork: false,
            forked: None,
        };
        let g = prepare_grant(&seed, 0, &s.base, &Token::generate(), &t, now()).unwrap();
        let (code, why) = send(&s, "/api/v1/grants", kunai_core::wire::GrantBody { schema: kunai_core::SCHEMA, grant: g.encode() }.encode());
        assert_eq!(code, 400, "{why}");
    }
    let link = kunai_cli::share::create(&s.inst(), &seed, &key.pin_id(), &Default::default()).unwrap().link;
    let n = u64::MAX;
    for (path, code) in [(format!("{link}/v/{n}"), 404), (s.url(&format!("/api/v1/pins/{}?before={n}", key.pin_id())), 400)] {
        assert_eq!(get(&path).status(), code, "{path}");
    }
    assert!(!s.log().contains("internal error"), "{}", s.log());
}

/// The same signed record with an entry of `sigs` more, which anybody can add,
/// would have a second address.
#[test]
fn a_record_with_a_second_signature_is_refused_by_name() {
    use kunai_core::records::{HeadRecord, SigEntry};
    let s = Server::start(&[]);
    let seed = Seed::generate();
    let key = seed.pin_key(0);
    let draft = kunai_core::build::Draft { text: b"x", meta: kunai_core::lang::meta_for("text", None), findings: vec![] };
    let good = kunai_core::build::prepare_publish(&seed, 0, None, &draft, now()).unwrap();
    let more = SigEntry { alg: "ml-dsa-65".into(), sig: vec![9; 3309].into() };
    let mut v: VersionRecord = from_cbor_strict(&good.body.version).unwrap();
    v.sigs.push(more.clone());
    let v = to_cbor(&v);
    let mut h: HeadRecord = from_cbor_strict(&good.body.head).unwrap();
    h.sigs.push(more.clone());
    let h2 = to_cbor(&h);
    let body = |version: Vec<u8>, head: Vec<u8>| {
        let ipns = kunai_core::ipns::IpnsRecord::sign(&key, &cbor_cid(&head), 1, now() + 1_000_000, 60_000_000_000).encode();
        PublishBody { schema: good.body.schema, content: good.body.content.clone(), version, head, ipns }.encode()
    };
    let refused = |path: &str, b: Vec<u8>, what: &str| {
        let r = http().post(s.url(path)).body(b).send().unwrap();
        let (code, why) = (r.status().as_u16(), r.text().unwrap());
        assert!(code == 400 && why.starts_with("not_one_signature: "), "{what}: {code} {why}");
    };
    // The head has to name the version, so its pin's key signs that one.
    let mut h3: HeadRecord = from_cbor_strict(&good.body.head).unwrap();
    h3.head = cbor_cid(&v);
    h3.names.as_mut().unwrap().refs[0].1 = h3.head;
    for (what, b) in [("head", body(good.body.version.clone(), h2)), ("version", body(v, to_cbor(&h3.sign_with(&key))))] {
        refused("/api/v1/publish", b, what);
    }
    assert_eq!(s.count("SELECT count(*) FROM pins"), 0);
    s.inst().publish(&good).unwrap();
    let root = seed.root_key(0, 0);
    let t = Terms { key: &root, path: "", route: &[], version: None, label: None, expires: None, window: None, follow: None, fork: false, forked: None };
    let mut g = prepare_grant(&seed, 0, &s.base, &Token::generate(), &t, now()).unwrap();
    g.sigs.push(more);
    refused("/api/v1/grants", kunai_core::wire::GrantBody { schema: kunai_core::SCHEMA, grant: g.encode() }.encode(), "grant");
}

#[test]
fn a_name_that_is_far_too_long_costs_nothing() {
    let s = Server::start(&[]);
    // One that is longer still is refused by its length (D298).
    assert_eq!(get(&s.url(&format!("/ipfs/z{}", "z".repeat(60_000)))).status(), 431);
    let long = "z".repeat(15_000);
    let t = Instant::now();
    for path in [format!("/api/v1/pins/k{long}"), format!("/ipfs/z{long}"), format!("/ipns/k{long}"), format!("/api/v1/car/z{long}")] {
        for _ in 0..5 {
            assert_eq!(get(&s.url(&path)).status(), 400);
        }
    }
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
}

// ------------------------------------------------------------------ replays

#[test]
fn a_claim_sent_again_does_not_undo_what_came_after() {
    let s = Server::start(&[]);
    let seed = Seed::generate();
    s.publish(&seed, "x");
    let claim = prepare_claim(&seed, 0, &s.base, "claim", now()).unwrap().encode();
    let undo = prepare_claim(&seed, 0, &s.base, "unclaim", now()).unwrap().encode();
    let linked = || s.count("SELECT count(*) FROM claims");
    assert_eq!(send(&s, "/api/v1/claim", claim.clone()).0, 200);
    // A client that lost the answer asks again.
    assert_eq!(send(&s, "/api/v1/claim", claim.clone()).0, 200);
    assert_eq!(send(&s, "/api/v1/claim", undo.clone()).0, 200);
    assert_eq!((send(&s, "/api/v1/claim", claim).0, linked()), (409, 0));
    // The owner's own next one works, and the old way back does not.
    std::thread::sleep(Duration::from_millis(1100));
    let again = prepare_claim(&seed, 0, &s.base, "claim", now()).unwrap().encode();
    assert_eq!((send(&s, "/api/v1/claim", again).0, linked()), (200, 1));
    assert_eq!((send(&s, "/api/v1/claim", undo).0, linked()), (409, 1));
}

/// A signed command is good for one instance, one purpose, five minutes.
#[test]
fn a_command_for_another_time_place_or_purpose_is_refused() {
    let s = Server::start(&[]);
    let seed = Seed::generate();
    s.publish(&seed, "x");
    let key = seed.pin_key(0);
    let routes = [("unpin", "unpin"), ("usage", "usage"), ("grants", "grants/list"), ("unshare", "grants/revoke")];
    let body = |origin: &str, op: &str, t: u64| {
        let target = (op == "unshare").then(|| raw_cid(b"x"));
        kunai_core::wire::CommandBody { schema: kunai_core::SCHEMA, command: to_cbor(&sign_command(&key, origin, op, target, t).unwrap()) }.encode()
    };
    for (op, path) in routes {
        let path = format!("/api/v1/{path}");
        for t in [now() - 310, now() + 310, 0, u64::MAX] {
            assert_eq!(send(&s, &path, body(&s.base, op, t)).0, 400, "{op} at {t}");
        }
        assert_eq!(send(&s, &path, body("https://elsewhere.example", op, now())).0, 400, "{op} elsewhere");
        for (other, _) in routes.iter().filter(|r| r.0 != op) {
            assert_eq!(send(&s, &path, body(&s.base, other, now())).0, 400, "{other} as {op}");
        }
        // One flipped bit.
        let mut b = body(&s.base, op, now());
        let n = b.len();
        b[n - 5] ^= 1;
        assert_eq!(send(&s, &path, b).0, 400, "{op} with another signature");
    }
    assert_eq!(s.count("SELECT count(*) FROM pins WHERE removed = 0"), 1);
}

#[test]
fn keychains_are_not_free_storage() {
    let s = Server::start(&[("KUNAI_RATE_IP_NEW_KEYCHAINS_PER_DAY", "3")]);
    let put = |i: u8, version: u64| {
        let keys = KeychainKeys::from_prf(&[i; 32]).unwrap();
        let cred = [i; 16];
        let data = seal(&keys, &cred, &[1; 32]);
        http().put(s.url("/api/v1/keychain")).body(KeychainPut::new(&keys, &cred, data, version, now()).encode()).send().unwrap().status().as_u16()
    };
    assert_eq!([put(1, 0), put(2, 0), put(3, 0), put(4, 0)], [201, 201, 201, 429]);
    // Who has one can still change it.
    assert_eq!(put(1, 1), 200);
}

// ----------------------------------------------------------- the operator

/// A web page can have its own name point at the operator's address, and then
/// read it as itself: a name with a dot in it is no way to get here.
#[test]
fn the_operators_address_is_not_read_by_a_web_page() {
    let s = Server::start(&[]);
    let ask = |host: &str| http().get(format!("http://127.0.0.1:{}/healthz", s.operator)).header("host", host).send().unwrap().status().as_u16();
    for ok in ["127.0.0.1:8090", "localhost:8090", "[::1]:8090", "kunai:8090", "10.1.2.3"] {
        assert_eq!(ask(ok), 200, "{ok}");
    }
    for no in ["evil.example", "evil.example:8090", "127.0.0.1.evil.example"] {
        assert_eq!(ask(no), 403, "{no}");
    }
}
