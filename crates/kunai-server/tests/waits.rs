//! Following a share link over plain HTTP: tags that answer 304, HEAD, held
//! requests, `/after/<n>`, and what ends a hold. The server is a process of
//! its own; what it opened and read is taken from its metrics.

mod common;

use common::*;
use kunai_cli::share::{self, Ask};
use kunai_core::build::prepare_unshare;
use kunai_core::cids;
use kunai_core::grant::Token;
use kunai_core::keys::Seed;
use kunai_core::pinid::PinId;
use kunai_core::util::b64url;
use reqwest::blocking::Response;
use std::process::Command;
use std::time::{Duration, Instant};

const DEAD: &str = "link: this link does not work: it may have expired or been turned off\n";

fn server(env: &[(&str, &str)]) -> Server {
    let mut e = vec![("KUNAI_SAMPLE_BLOCKS", "0")];
    e.extend(env);
    Server::start(&e)
}
fn h<'a>(r: &'a Response, k: &str) -> &'a str {
    r.headers().get(k).map(|v| v.to_str().unwrap()).unwrap_or("")
}
fn ask(url: &str, headers: &[(&str, &str)]) -> Response {
    headers.iter().fold(http().get(url), |r, (k, v)| r.header(*k, *v)).send().unwrap()
}
fn head(url: &str, headers: &[(&str, &str)]) -> Response {
    headers.iter().fold(http().head(url), |r, (k, v)| r.header(*k, *v)).send().unwrap()
}
#[track_caller]
fn metric(s: &Server, line: &str) -> f64 {
    let t = s.operator("/metrics").text().unwrap();
    t.lines().find_map(|l| l.strip_prefix(line)?.strip_prefix(' ')).unwrap_or_else(|| panic!("no {line} in {t}")).parse().unwrap()
}
/// Keys unwrapped for a link, and blocks read from the store.
fn work(s: &Server) -> (f64, f64) {
    (metric(s, "kunai_link_keys_total"), metric(s, r#"kunai_store_operations_total{op="read"}"#))
}
fn holds(s: &Server) -> f64 {
    metric(s, "kunai_waits")
}
fn link(s: &Server, seed: &Seed, pin: &PinId, ask: Ask) -> share::NewLink {
    share::create(&s.inst(), seed, pin, &ask).unwrap()
}
fn update(s: &Server, seed: &Seed, pin: &PinId, text: &str) {
    kunai_cli::update(&s.inst(), seed, pin, text.as_bytes(), None, &[]).unwrap();
}
fn folder(s: &Server, seed: &Seed, files: &[(&str, &str)]) -> PinId {
    use kunai_cli::repo::{FileNode, build_files, publish_tree_new};
    let f = files.iter().map(|(p, t)| (p.to_string(), FileNode::File { data: t.as_bytes().to_vec(), exec: false })).collect();
    let p = publish_tree_new(&s.inst(), seed, None, false, &|k| build_files(&f, k), &|_, _, _, _| {}).unwrap();
    PinId::parse(&p.published.pin).unwrap()
}
/// A request that runs beside the test, and how long it took.
type Held = std::thread::JoinHandle<(Response, Duration, Instant)>;
fn hold(url: &str, headers: &[(&str, &str)]) -> Held {
    let (url, headers): (_, Vec<(String, String)>) = (url.to_string(), headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect());
    std::thread::spawn(move || {
        let t = Instant::now();
        let r = headers.iter().fold(http().get(url), |r, (k, v)| r.header(k, v)).send().unwrap();
        (r, t.elapsed(), Instant::now())
    })
}

// -------------------------------------------------------------- A: tags, HEAD

/// Every form has a tag of its own, made from the version, and it says 304
/// with no key unwrapped and no block read.
#[test]
fn a_tag_answers_304_and_opens_nothing() {
    let s = server(&[]);
    let seed = Seed::generate();
    let (text, _) = s.publish(&seed, "one\n");
    let dir = folder(&s, &seed, &[("a.txt", "a\n"), ("d/b.txt", "b\n")]);
    let (t, d) = (link(&s, &seed, &text, Ask::default()).link, link(&s, &seed, &dir, Ask::default()).link);
    let urls = [
        t.clone(),
        format!("{t}/raw"),
        format!("{t}/v/1"),
        format!("{t}/about"),
        d.clone(),
        format!("{d}/raw/a.txt"),
        format!("{d}/files/d/b.txt"),
        format!("{d}/ls"),
        format!("{d}/ls/d"),
        format!("{d}/bundle"),
        format!("{d}/about"),
    ];
    for u in &urls {
        let r = ask(u, &[]);
        assert_eq!(r.status(), 200, "{u}");
        let (tag, version, number) = (h(&r, "etag").to_string(), h(&r, "kunai-version").to_string(), h(&r, "kunai-number").to_string());
        assert!(tag.starts_with(&format!("\"{version}.")) && tag.ends_with('"') && version.starts_with("bafy"), "{u}: {tag}");
        drop(r);
        let before = work(&s);
        for v in [tag.clone(), format!("W/{tag}"), format!("\"x\", {tag}"), "*".into()] {
            let r = ask(u, &[("If-None-Match", &v)]);
            assert_eq!(r.status(), 304, "{u} {v}");
            assert_eq!((h(&r, "etag"), h(&r, "kunai-version"), h(&r, "kunai-number")), (&tag[..], &version[..], &number[..]));
            assert_eq!((h(&r, "cache-control"), h(&r, "vary")), ("no-store", "Accept"));
            assert_eq!(r.bytes().unwrap().len(), 0);
        }
        assert_eq!(work(&s), before, "{u}: a 304 opened or read something");
        assert_eq!(ask(u, &[("If-None-Match", "\"other\"")]).status(), 200);
    }
    // The tag of one form is not the tag of another.
    let tag = |u: &str| h(&ask(u, &[]), "etag").to_string();
    assert_ne!(tag(&d), tag(&format!("{d}/raw/a.txt")));
    assert_ne!(tag(&d), tag(&format!("{d}/ls")));
    // The version alone will do, for whoever writes the tag by hand.
    let v = h(&ask(&t, &[]), "kunai-version").to_string();
    assert_eq!(ask(&t, &[("If-None-Match", &format!("\"{v}\""))]).status(), 304);
    // A new version: another tag, and the content.
    let old = tag(&t);
    update(&s, &seed, &text, "two\n");
    let r = ask(&t, &[("If-None-Match", &old)]);
    assert_eq!((r.status().as_u16(), r.text().unwrap().as_str()), (200, "two\n"));
    // A page for a browser has one too, which is not that of the text.
    let r = ask(&t, &[("Accept", "text/html")]);
    let page = h(&r, "etag").to_string();
    assert!(page.starts_with("W/\"") && !page.contains(&tag(&t)[1..]), "{page}");
    assert_eq!(ask(&t, &[("Accept", "text/html"), ("If-None-Match", &page)]).status(), 304);
    assert_eq!(ask(&t, &[("Accept", "text/html"), ("If-None-Match", &tag(&t))]).status(), 200);
    // An error has none.
    for u in [format!("{t}/v/9"), format!("{d}/raw/none"), format!("{t}/nothing")] {
        assert_eq!((ask(&u, &[]).status().as_u16(), h(&ask(&u, &[]), "etag")), (404, ""), "{u}");
    }
}

/// After a restart the server knows nothing of the links it has: the tag
/// itself says which branch it was made for, so a 304 opens nothing then either.
#[test]
fn a_tag_outlives_a_restart() {
    let mut s = server(&[]);
    let seed = Seed::generate();
    let (pin, _) = s.publish(&seed, "one\n");
    let l = link(&s, &seed, &pin, Ask::default()).link;
    let r = ask(&l, &[]);
    let (tag, version) = (h(&r, "etag").to_string(), h(&r, "kunai-version").to_string());
    s.kill();
    s.run(&[]);
    assert_eq!(ask(&l, &[("If-None-Match", &tag)]).status(), 304);
    let (r, took, _) = hold(&l, &[("If-None-Match", &tag), ("Prefer", "wait=1")]).join().unwrap();
    assert!(r.status() == 304 && took >= Duration::from_millis(900), "{took:?}");
    assert_eq!(work(&s).0, 0.0);
    // One written by hand does not say it: the answer is the content.
    assert_eq!(ask(&l, &[("If-None-Match", &format!("\"{version}\""))]).status(), 200);
    assert_eq!(ask(&l, &[("If-None-Match", &format!("\"{version}\""))]).status(), 304);
}

/// `If-Range` with the tag of another version gets the whole file.
#[test]
fn a_range_of_another_version_is_not_mixed_in() {
    let s = server(&[]);
    let seed = Seed::generate();
    let (pin, _) = s.publish(&seed, "0123456789");
    let l = link(&s, &seed, &pin, Ask::default()).link;
    let tag = h(&ask(&l, &[]), "etag").to_string();
    let r = ask(&l, &[("Range", "bytes=2-4"), ("If-Range", &tag)]);
    assert_eq!((r.status().as_u16(), h(&r, "etag"), r.headers().contains_key("content-range")), (206, &tag[..], true));
    assert_eq!(r.text().unwrap(), "234");
    update(&s, &seed, &pin, "abcdefghij");
    let r = ask(&l, &[("Range", "bytes=2-4"), ("If-Range", &tag)]);
    assert_eq!((r.status().as_u16(), r.text().unwrap().as_str()), (200, "abcdefghij"));
}

/// HEAD answers what GET does without its body and without decrypting.
#[test]
fn head_decrypts_nothing() {
    let s = server(&[]);
    let seed = Seed::generate();
    let (text, _) = s.publish(&seed, "one\n");
    let dir = folder(&s, &seed, &[("a.txt", "a\n"), ("b.bin", "\0\u{1}")]);
    let (t, d) = (link(&s, &seed, &text, Ask::default()).link, link(&s, &seed, &dir, Ask::default()).link);
    let mut urls: Vec<String> = ["", "/raw", "/v/1", "/v/1/raw", "/about", "/after/0"].iter().map(|p| format!("{t}{p}")).collect();
    urls.extend(["", "/raw/a.txt", "/files/b.bin", "/ls", "/bundle", "/v/1/ls", "/about"].iter().map(|p| format!("{d}{p}")));
    for u in &urls {
        for accept in ["*/*", "text/html"] {
            let get = ask(u, &[("Accept", accept)]);
            let get_headers = get.headers().clone();
            get.bytes().unwrap();
            let before = work(&s);
            let r = head(u, &[("Accept", accept)]);
            assert_eq!((r.status(), work(&s)), (reqwest::StatusCode::OK, before), "{u}");
            for (k, v) in r.headers() {
                if k != "date" {
                    assert_eq!(get_headers.get(k), Some(v), "{u}: HEAD says {k}");
                }
            }
            for k in get_headers.keys() {
                // Only decrypting tells how long it is, whether it is text
                // and what it is called.
                if !r.headers().contains_key(k) {
                    assert!(
                        ["content-length", "content-type", "content-disposition", "accept-ranges", "transfer-encoding"].contains(&k.as_str()),
                        "{u}: HEAD leaves out {k}"
                    );
                }
            }
            for k in ["etag", "kunai-pin", "kunai-version", "kunai-number", "link", "cache-control", "referrer-policy", "x-robots-tag"] {
                assert!(r.headers().contains_key(k), "{u}: HEAD has no {k}");
            }
            assert_eq!(r.bytes().unwrap().len(), 0);
        }
        let tag = h(&head(u, &[]), "etag").to_string();
        assert_eq!(head(u, &[("If-None-Match", &tag)]).status(), 304);
    }
    let (never, r) = (format!("{}/s/{}", s.base, Token::generate().text()), head(&format!("{t}/v/9"), &[]));
    assert_eq!((r.status().as_u16(), h(&r, "kunai-error")), (404, "version_not_found"));
    let r = head(&never, &[]);
    assert_eq!((r.status().as_u16(), h(&r, "kunai-error")), (404, "link"));
}

// ----------------------------------------------------------------- B: waiting

#[test]
fn a_conditional_get_waits_for_the_next_version() {
    let s = server(&[("KUNAI_WAIT_MAX", "3")]);
    let seed = Seed::generate();
    let (pin, _) = s.publish(&seed, "one\n");
    let l = link(&s, &seed, &pin, Ask::default()).link;
    let r = ask(&l, &[("Prefer", "wait=10")]);
    // With nothing to compare there is nothing to wait for.
    assert_eq!((r.status().as_u16(), h(&r, "preference-applied")), (200, ""));
    let tag = h(&r, "etag").to_string();
    let before = work(&s);
    let held = hold(&l, &[("If-None-Match", &tag), ("Prefer", "respond-async, wait=10")]);
    within("the hold", 5, || holds(&s) == 1.0);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(work(&s), before, "a held request opened or read something");
    update(&s, &seed, &pin, "two\n");
    let told = Instant::now();
    let (r, took, at) = held.join().unwrap();
    assert!(at.saturating_duration_since(told) < Duration::from_secs(1) && took < Duration::from_secs(3));
    assert_eq!((r.status().as_u16(), h(&r, "preference-applied"), h(&r, "kunai-number")), (200, "wait", "2; latest"));
    let tag = h(&r, "etag").to_string();
    assert_eq!(r.text().unwrap(), "two\n");
    // A longer wait than the instance allows is shortened, and none is refused.
    let (r, took, _) = hold(&l, &[("If-None-Match", &tag), ("Prefer", "wait=600")]).join().unwrap();
    assert_eq!((r.status().as_u16(), h(&r, "preference-applied"), h(&r, "etag")), (304, "wait", &tag[..]));
    assert!(took >= Duration::from_millis(2900) && took < Duration::from_secs(5), "{took:?}");
    let (r, took, _) = hold(&l, &[("If-None-Match", &tag), ("Prefer", "wait=1")]).join().unwrap();
    assert!(r.status() == 304 && took >= Duration::from_millis(900) && took < Duration::from_millis(2500), "{took:?}");
    // Nonsense is no preference.
    for p in ["wait", "wait=x", "wait=-1", "waiting=3"] {
        let (r, took, _) = hold(&l, &[("If-None-Match", &tag), ("Prefer", p)]).join().unwrap();
        assert!(r.status() == 304 && h(&r, "preference-applied").is_empty() && took < Duration::from_millis(900), "{p}: {took:?}");
    }
    assert_eq!(holds(&s), 0.0);
}

#[test]
fn after_a_number_comes_the_next_version() {
    let s = server(&[("KUNAI_WAIT_MAX", "2")]);
    let seed = Seed::generate();
    let (pin, _) = s.publish(&seed, "one\n");
    let l = link(&s, &seed, &pin, Ask::default()).link;
    let r = ask(&format!("{l}/after/0"), &[("Accept", "text/html")]);
    assert_eq!((r.status().as_u16(), h(&r, "content-type"), h(&r, "kunai-number")), (200, "text/plain; charset=utf-8", "1; latest"));
    assert_eq!(r.text().unwrap(), "one\n");
    let before = work(&s);
    let held = hold(&format!("{l}/after/1"), &[]);
    within("the hold", 5, || holds(&s) == 1.0);
    assert_eq!(work(&s), before);
    update(&s, &seed, &pin, "two\n");
    let (r, ..) = held.join().unwrap();
    assert_eq!((r.status().as_u16(), h(&r, "kunai-number"), h(&r, "etag").contains(h(&r, "kunai-version"))), (200, "2; latest", true));
    assert_eq!(r.text().unwrap(), "two\n");
    // Each in its turn, and a removed one is passed over.
    update(&s, &seed, &pin, "three\n");
    update(&s, &seed, &pin, "four\n");
    let r = ask(&format!("{l}/after/2"), &[]);
    assert_eq!((h(&r, "kunai-number"), r.status().as_u16()), ("3; latest=4", 200));
    assert_eq!(r.text().unwrap(), "three\n");
    kunai_cli::unpin(&s.inst(), &seed, &pin, Some(3)).unwrap();
    assert_eq!(ask(&format!("{l}/after/2"), &[]).text().unwrap(), "four\n");
    // Nothing comes: the current number, and no body.
    for n in ["4", "90"] {
        let (r, took, _) = hold(&format!("{l}/after/{n}"), &[]).join().unwrap();
        assert_eq!((r.status().as_u16(), h(&r, "kunai-number"), h(&r, "cache-control")), (204, "4; latest", "no-store"));
        assert!(took >= Duration::from_millis(1900) && took < Duration::from_secs(4), "{took:?}");
        assert_eq!(r.bytes().unwrap().len(), 0);
    }
    // `Prefer` shortens it here too.
    let (r, took, _) = hold(&format!("{l}/after/4"), &[("Prefer", "wait=0")]).join().unwrap();
    assert!(r.status() == 204 && took < Duration::from_millis(900) && h(&r, "preference-applied") == "wait");
    for bad in ["after", "after/", "after/x", "after/01", "after/-1", "after/1/x", "v/1/after/1"] {
        assert_eq!(ask(&format!("{l}/{bad}"), &[]).status(), 404, "{bad}");
    }
}

/// The first request to a link that this server sees may not know which
/// branch the link follows. It opens the link to learn it, and is not held
/// then: a request that waits has never had a key.
#[test]
fn a_request_that_had_to_open_the_link_is_not_held() {
    let s = server(&[("KUNAI_WAIT_MAX", "5")]);
    let seed = Seed::generate();
    let (pin, _) = s.publish(&seed, "one\n");
    let l = link(&s, &seed, &pin, Ask::default()).link;
    let (r, took, _) = hold(&format!("{l}/after/1"), &[]).join().unwrap();
    assert!(r.status() == 204 && h(&r, "kunai-number") == "1; latest" && took < Duration::from_secs(2), "{took:?}");
    let keys = work(&s).0;
    let (r, took, _) = hold(&format!("{l}/after/1"), &[]).join().unwrap();
    assert!(r.status() == 204 && took >= Duration::from_millis(4900), "{took:?}");
    assert_eq!(work(&s).0, keys);
}

#[test]
fn a_link_to_one_version_says_that_it_never_changes() {
    let s = server(&[]);
    let seed = Seed::generate();
    let (pin, _) = s.publish(&seed, "one\n");
    let l = link(&s, &seed, &pin, Ask { version: Some(1), ..Default::default() }).link;
    let (r, took, _) = hold(&format!("{l}/after/1"), &[]).join().unwrap();
    assert!(took < Duration::from_secs(1));
    assert_eq!((r.status().as_u16(), h(&r, "kunai-error")), (409, "never_changes"));
    assert!(r.text().unwrap().starts_with("never_changes: "));
    let follows = link(&s, &seed, &pin, Ask::default()).link;
    for u in [l.clone(), format!("{follows}/v/1")] {
        let r = ask(&u, &[]);
        assert_eq!((r.status().as_u16(), h(&r, "kunai-changes")), (200, "never"), "{u}");
        let tag = h(&r, "etag").to_string();
        let (r, took, _) = hold(&u, &[("If-None-Match", &tag), ("Prefer", "wait=30")]).join().unwrap();
        assert!(took < Duration::from_secs(1), "{u}: {took:?}");
        assert_eq!((r.status().as_u16(), h(&r, "kunai-changes"), h(&r, "preference-applied")), (304, "never", ""));
    }
    assert_eq!(h(&ask(&follows, &[]), "kunai-changes"), "");
}

#[test]
fn a_link_that_ends_ends_the_wait() {
    let s = server(&[]);
    let seed = Seed::generate();
    let (pin, _) = s.publish(&seed, "one\n");
    let revoked = link(&s, &seed, &pin, Ask::default());
    let kept = link(&s, &seed, &pin, Ask::default()).link;
    let ends = link(&s, &seed, &pin, Ask { expires: Some(kunai_cli::now() + 6), ..Default::default() }).link;
    let window = link(&s, &seed, &pin, Ask { window: Some(5), ..Default::default() }).link;
    let tag = |l: &str| h(&ask(l, &[]), "etag").to_string();
    let (a, b, c, d) = (tag(&revoked.link), tag(&kept), tag(&ends), tag(&window));
    let w = |l: &str, t: &str| hold(l, &[("If-None-Match", t), ("Prefer", "wait=15")]);
    let (a, a2, b) = (w(&revoked.link, &a), hold(&format!("{}/after/1", revoked.link), &[]), w(&kept, &b));
    let (c, d) = (w(&ends, &c), w(&window, &d));
    within("the holds", 4, || holds(&s) == 5.0);
    share::revoke(&s.inst(), &seed, &pin, &cids::parse(&revoked.id).unwrap()).unwrap();
    let told = Instant::now();
    let never = ask(&format!("{}/s/{}", s.base, Token::generate().text()), &[]);
    let same = |r: Response| {
        let mut hs: Vec<_> = r.headers().iter().filter(|(k, _)| *k != "date").map(|(k, v)| format!("{k}: {v:?}")).collect();
        hs.sort();
        (r.status().as_u16(), hs, r.text().unwrap())
    };
    let never = same(never);
    assert_eq!((never.0, never.2.as_str()), (404, DEAD));
    for j in [a, a2] {
        let (r, _, at) = j.join().unwrap();
        assert!(at.saturating_duration_since(told) < Duration::from_secs(1));
        assert_eq!(same(r), never);
    }
    assert!(!b.is_finished(), "another link of the pin goes on");
    for j in [c, d] {
        let (r, took, _) = j.join().unwrap();
        assert!(took < Duration::from_millis(7500), "{took:?}");
        assert_eq!(same(r), never);
    }
    // The pin goes, and with it every link.
    kunai_cli::unpin(&s.inst(), &seed, &pin, None).unwrap();
    let (r, took, _) = b.join().unwrap();
    assert!(took < Duration::from_secs(12));
    assert_eq!(same(r), never);
    // An operator's command is another process: noticed within about a second.
    let (pin, _) = s.publish(&seed, "again\n");
    let l = link(&s, &seed, &pin, Ask::default()).link;
    let held = w(&l, &tag(&l));
    within("the hold", 4, || holds(&s) == 1.0);
    s.cli(&["remove", &pin.to_string(), "--reason", "a test"]);
    let told = Instant::now();
    let (r, _, at) = held.join().unwrap();
    assert_eq!((r.status().as_u16(), h(&r, "kunai-error")), (410, "removed_by_instance"));
    assert!(at.saturating_duration_since(told) < Duration::from_secs(3));
}

#[test]
fn holds_are_capped_and_counted() {
    let s = server(&[("KUNAI_WAITS_PER_LINK", "2"), ("KUNAI_WAITS_PER_IP", "3"), ("KUNAI_WAIT_MAX", "8")]);
    let seed = Seed::generate();
    let (pin, _) = s.publish(&seed, "one\n");
    let (a, b, c) = (link(&s, &seed, &pin, Ask::default()).link, link(&s, &seed, &pin, Ask::default()).link, link(&s, &seed, &pin, Ask::default()).link);
    for l in [&a, &b, &c] {
        ask(l, &[]);
    }
    let after = |l: &str| format!("{l}/after/1");
    let refused = |l: &str| {
        let r = ask(&after(l), &[]);
        assert_eq!((r.status().as_u16(), h(&r, "kunai-error")), (429, "too_many_waits"));
        assert!(h(&r, "retry-after").parse::<u64>().unwrap() >= 1);
    };
    let mut held = vec![hold(&after(&a), &[]), hold(&after(&a), &[])];
    within("two holds", 5, || holds(&s) == 2.0);
    refused(&a);
    held.push(hold(&after(&b), &[]));
    within("three holds", 5, || holds(&s) == 3.0);
    refused(&c);
    // What needs no hold is answered all the same.
    assert_eq!(ask(&c, &[]).status(), 200);
    assert_eq!(ask(&format!("{c}/after/0"), &[]).status(), 200);
    // Whoever hangs up gives the place back.
    let mut sock = std::net::TcpStream::connect(("127.0.0.1", s.port)).unwrap();
    update(&s, &seed, &pin, "two\n");
    held.into_iter().for_each(|j| assert_eq!(j.join().unwrap().0.status(), 200));
    use std::io::Write;
    write!(sock, "GET {}/after/2 HTTP/1.1\r\nHost: x\r\n\r\n", a.strip_prefix(&s.base).unwrap()).unwrap();
    within("a hold", 5, || holds(&s) == 1.0);
    drop(sock);
    within("the end of it", 3, || holds(&s) == 0.0);
    let m = s.operator("/metrics").text().unwrap();
    let line = |l: &str| m.lines().any(|x| x == l);
    assert!(line(r#"kunai_waits_total{result="changed"} 3"#) && line(r#"kunai_waits_total{result="left"} 1"#), "{m}");
    assert!(line(r#"kunai_waits_total{result="refused"} 2"#) && line(r#"kunai_limit_hits_total{limit="too_many_waits"} 2"#), "{m}");
    // How long a request was held is not how long it took to answer.
    let slow: f64 = m.lines().find_map(|l| l.strip_prefix(r#"kunai_request_seconds_sum{method="GET",route="/s/{*rest}"} "#)).unwrap().parse().unwrap();
    assert!(slow < 2.0, "{slow}");
    for l in [&a, &b, &c] {
        let t = Token::parse(l.rsplit('/').next().unwrap()).unwrap();
        for secret in [t.text(), b64url(&t.lookup()), pin.to_string()] {
            assert!(!m.contains(&secret));
        }
    }
}

/// Told to stop, the server answers what it holds and ends.
#[test]
fn a_server_that_stops_answers_its_holds() {
    let mut s = server(&[]);
    let seed = Seed::generate();
    let (pin, _) = s.publish(&seed, "one\n");
    let l = link(&s, &seed, &pin, Ask::default()).link;
    let tag = h(&ask(&l, &[]), "etag").to_string();
    let (a, b) = (hold(&format!("{l}/after/1"), &[]), hold(&l, &[("If-None-Match", &tag), ("Prefer", "wait=40")]));
    within("the holds", 5, || holds(&s) == 2.0);
    let t = Instant::now();
    let child = s.child.as_mut().unwrap();
    // SAFETY: signals the process this test started.
    assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGTERM) }, 0);
    assert_eq!(a.join().unwrap().0.status(), 204);
    assert_eq!(b.join().unwrap().0.status(), 304);
    assert!(child.wait().unwrap().success());
    assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
}

/// By lookup ID, for the CLI: the token is not in the request, and the answer
/// is only that there is something new.
#[test]
fn waiting_by_lookup_id() {
    let s = server(&[("KUNAI_WAIT_MAX", "4")]);
    let seed = Seed::generate();
    let (pin, _) = s.publish(&seed, "one\n");
    let l = link(&s, &seed, &pin, Ask::default());
    let seq = s.inst().pin_info(&pin).unwrap()["seq"].as_u64().unwrap();
    let t = Token::parse(l.link.rsplit('/').next().unwrap()).unwrap();
    let at = |n: u64| s.url(&format!("/api/v1/grants/{}/after/{n}", b64url(&t.lookup())));
    let v: serde_json::Value = ask(&at(0), &[]).json().unwrap();
    assert_eq!(v, serde_json::json!({ "seq": seq }));
    let (r, took, _) = hold(&at(seq), &[("Prefer", "wait=1")]).join().unwrap();
    assert!(r.status() == 204 && took >= Duration::from_millis(900) && h(&r, "cache-control") == "no-store");
    let held = hold(&at(seq), &[]);
    within("the hold", 3, || holds(&s) == 1.0);
    update(&s, &seed, &pin, "two\n");
    let v: serde_json::Value = held.join().unwrap().0.json().unwrap();
    assert!(v["seq"].as_u64() > Some(seq));
    let held = hold(&at(v["seq"].as_u64().unwrap()), &[]);
    within("the hold", 3, || holds(&s) == 1.0);
    share::revoke(&s.inst(), &seed, &pin, &cids::parse(&l.id).unwrap()).unwrap();
    let (r, took, _) = held.join().unwrap();
    assert!(r.status() == 404 && h(&r, "kunai-error") == "link" && took < Duration::from_secs(3));
    assert_eq!(work(&s).0, 0.0, "the server opened no key");
}

/// A command signed by another key ends no wait.
#[test]
fn only_the_owner_ends_a_wait() {
    let s = server(&[("KUNAI_WAIT_MAX", "3")]);
    let seed = Seed::generate();
    let (pin, _) = s.publish(&seed, "one\n");
    let l = link(&s, &seed, &pin, Ask::default());
    ask(&l.link, &[]);
    let held = hold(&format!("{}/after/1", l.link), &[]);
    within("the hold", 3, || holds(&s) == 1.0);
    let other = prepare_unshare(&Seed::generate(), 0, &s.base, &cids::parse(&l.id).unwrap(), kunai_cli::now()).unwrap();
    http().post(s.url("/api/v1/grants/revoke")).body(other.encode()).send().unwrap();
    assert_eq!(held.join().unwrap().0.status(), 204);
}

// ------------------------------------------------- what a link of a branch does

/// A wait follows the branch the link follows, and wakes for no other.
#[test]
fn a_wait_follows_its_branch() {
    let s = server(&[("KUNAI_WAIT_MAX", "4")]);
    let (seed, dir) = (Seed::generate(), tempfile::tempdir().unwrap());
    let pin = seed.pin_key(2).pin_id();
    let git = |args: &[&str]| {
        let o = Command::new("git")
            .args(args)
            .current_dir(dir.path())
            .env("PATH", format!("{}:{}", bins().display(), std::env::var("PATH").unwrap()))
            .envs([("HOME", dir.path().to_str().unwrap()), ("GIT_CONFIG_NOSYSTEM", "1"), ("GIT_CONFIG_GLOBAL", "/dev/null")])
            .envs([("GIT_AUTHOR_NAME", "A"), ("GIT_AUTHOR_EMAIL", "a@b"), ("GIT_COMMITTER_NAME", "A"), ("GIT_COMMITTER_EMAIL", "a@b")])
            .env("KUNAI_CONFIG_DIR", dir.path().join(".cfg"))
            .env("KUNAI_SEED", seed.to_text())
            .output()
            .unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    };
    let commit = |t: &str| {
        std::fs::write(dir.path().join("f"), t).unwrap();
        git(&["add", "f"]);
        git(&["commit", "-q", "-m", t]);
    };
    let to = format!("kunai://127.0.0.1:{}/{pin}", s.port);
    git(&["init", "-q", "-b", "main"]);
    commit("m1");
    git(&["push", "-q", &to, "main"]);
    git(&["checkout", "-q", "-b", "secret-branch"]);
    commit("d1");
    git(&["push", "-q", &to, "secret-branch"]);
    let named = kunai_cli::names::Named::Branch("secret-branch".into());
    let main = link(&s, &seed, &pin, Ask::default()).link;
    let dev = link(&s, &seed, &pin, Ask { follow: Some(named), ..Default::default() }).link;
    let n = |l: &str| h(&ask(l, &[]), "kunai-number").split(';').next().unwrap().parse::<u64>().unwrap();
    let (nm, nd) = (n(&main), n(&dev));
    assert!(nm < nd);
    let r = ask(&dev, &[]);
    let tag = h(&r, "etag").to_string();
    assert!(!format!("{:?}", r.headers()).contains("secret-branch"));
    // Without a word of the branch's name, the tag knows the branch again.
    let (a, b) =
        (hold(&format!("{main}/after/{nm}"), &[]), hold(&format!("{dev}/raw/f"), &[("If-None-Match", &tag.replace(".text", ".raw")), ("Prefer", "wait=4")]));
    within("the holds", 4, || holds(&s) == 2.0);
    commit("d2");
    git(&["push", "-q", &to, "secret-branch"]);
    let (r, took, _) = b.join().unwrap();
    assert!(took < Duration::from_millis(3900), "{took:?}");
    assert_eq!((r.status().as_u16(), r.text().unwrap().as_str()), (200, "d2"));
    let (r, took, _) = a.join().unwrap();
    assert!(r.status() == 204 && took >= Duration::from_millis(3900), "main did not move: {took:?}");
    let about: serde_json::Value = ask(&format!("{dev}/about"), &[]).json().unwrap();
    assert_eq!((about["follows"].as_str(), about["kind"].as_str()), (Some("branch"), Some("repository")));
}
