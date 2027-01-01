//! What an instance tells an agent that has a link and nothing else: /about,
//! /agents.txt, the skill file, the Link header and errors with a code.

mod common;

use common::*;
use kunai_cli::share::{self, Ask};
use kunai_core::grant::Token;
use kunai_core::keys::Seed;
use kunai_core::pinid::PinId;
use reqwest::blocking::Response;
use serde_json::{Value, json};
use std::collections::BTreeSet;

const DEAD: &str = "link: this link does not work: it may have expired or been turned off\n";

fn h<'a>(r: &'a Response, k: &str) -> &'a str {
    r.headers().get(k).map(|v| v.to_str().unwrap()).unwrap_or("")
}
fn ask(url: &str, accept: &str) -> Response {
    http().get(url).header("Accept", accept).send().unwrap()
}
fn about(link: &str) -> Value {
    get(&format!("{link}/about")).json().unwrap()
}
fn link(s: &Server, seed: &Seed, pin: &PinId, ask: Ask) -> String {
    share::create(&s.inst(), seed, pin, &ask).unwrap().link
}
fn folder(s: &Server, seed: &Seed, files: &[(&str, &[u8])]) -> PinId {
    use kunai_cli::repo::{FileNode, build_files, publish_tree_new};
    let f = files.iter().map(|(p, t)| (p.to_string(), FileNode::File { data: t.to_vec(), exec: false })).collect();
    let p = publish_tree_new(&s.inst(), seed, Some("a sealed title".into()), false, &|k| build_files(&f, k), &|_, _, _, _| {}).unwrap();
    PinId::parse(&p.published.pin).unwrap()
}

#[test]
fn a_link_says_what_it_is_and_how_to_read_it() {
    let s = Server::start(&[("KUNAI_WAIT_MAX", "7")]);
    let seed = Seed::generate();
    let (pin, one) = s.publish(&seed, "one\n");
    let l = link(&s, &seed, &pin, Ask { expires: Some(kunai_cli::now() + 3600), ..Ask::default() });
    let r = get(&format!("{l}/about"));
    assert_eq!((h(&r, "content-type"), h(&r, "cache-control"), h(&r, "referrer-policy")), ("application/json", "no-store", "no-referrer"));
    let a: Value = r.json().unwrap();
    assert_eq!((&a["kind"], &a["number"], &a["latest"], &a["version"]), (&json!("text"), &json!(1), &json!(1), &json!(one.version)), "{a}");
    assert_eq!((&a["pin"], &a["follows"], &a["fork"]), (&json!(pin.to_string()), &json!("default branch"), &json!(false)), "{a}");
    assert!(a["ends"].as_u64().unwrap().abs_diff(kunai_cli::now() + 3600) < 10);
    assert_eq!((&a["wait"]["seconds"], &a["help"]), (&json!(7), &json!(s.url("/agents.txt"))));
    // Every address it gives works, and the one to wait at waits.
    let at = |k: &str| a["paths"][k].as_str().unwrap().replace("{number}", "1");
    assert_eq!((get(&at("raw")).text().unwrap(), get(&at("v")).text().unwrap()), ("one\n".to_string(), "one\n".to_string()));
    let next = a["wait"]["next"].as_str().unwrap().to_string();
    assert_eq!(next, at("after"));
    let w = std::thread::spawn(move || get(&next).text().unwrap());
    std::thread::sleep(std::time::Duration::from_millis(400));
    kunai_cli::update(&s.inst(), &seed, &pin, b"two\n", None, &[]).unwrap();
    assert_eq!(w.join().unwrap(), "two\n");

    // A link that cannot change says so, and gives no address to wait at.
    let a = about(&link(&s, &seed, &pin, Ask { version: Some(1), ..Ask::default() }));
    assert_eq!((&a["follows"], &a["wait"], &a["ends"], &a["number"]), (&json!("version"), &Value::Null, &Value::Null, &json!(1)), "{a}");
    assert!(a["paths"].get("after").is_none());

    let dir = folder(&s, &seed, &[("a.txt", b"a\n"), ("sealed-name/b.bin", b"\0\x01")]);
    let l = link(&s, &seed, &dir, Ask::default());
    let text = get(&format!("{l}/about")).text().unwrap();
    assert!(!text.contains("sealed-name") && !text.contains("a.txt") && !text.contains("title"), "no names: {text}");
    let a: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(a["kind"], "folder");
    let at = |k: &str, p: &str| a["paths"][k].as_str().unwrap().replace("{path}", p);
    assert_eq!(get(&at("file", "a.txt")).text().unwrap(), "a\n");
    assert_eq!(get(&at("ls", "sealed-name")).json::<Value>().unwrap()["entries"][0]["name"], "b.bin");
    assert_eq!(get(&at("bundle", "")).status(), 200);
    assert_eq!(about(&link(&s, &seed, &dir, Ask { path: "sealed-name/b.bin".into(), ..Ask::default() }))["kind"], "file");
}

/// A branch and a tag are told apart, and neither is named.
#[test]
fn a_link_to_a_branch_or_a_tag_does_not_name_it() {
    let s = Server::start(&[]);
    let w = tempfile::tempdir().unwrap();
    let run = |cmd: &str, args: &[&str]| {
        let o = std::process::Command::new(cmd)
            .args(args)
            .current_dir(w.path())
            .env("PATH", format!("{}:{}", bins().display(), std::env::var("PATH").unwrap()))
            .env("HOME", w.path())
            .env("KUNAI_CONFIG_DIR", w.path().join("cfg"))
            .env("KUNAI_INSTANCE", &s.base)
            .env("NO_PROXY", "127.0.0.1")
            .envs([("GIT_AUTHOR_NAME", "A"), ("GIT_AUTHOR_EMAIL", "a@b"), ("GIT_COMMITTER_NAME", "A"), ("GIT_COMMITTER_EMAIL", "a@b")])
            .output()
            .unwrap();
        assert!(o.status.success(), "{cmd} {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8(o.stdout).unwrap().trim().to_string()
    };
    let kunai = bins().join("kunai");
    let kunai = kunai.to_str().unwrap();
    run("git", &["init", "-q", "-b", "main"]);
    std::fs::write(w.path().join("f"), "x\n").unwrap();
    run("git", &["add", "f"]);
    run("git", &["commit", "-qm", "x"]);
    run("git", &["branch", "sealed-branch"]);
    run("git", &["tag", "sealed-tag"]);
    let at = run(kunai, &["new"]);
    run("git", &["push", "-q", &at, "main", "sealed-branch", "sealed-tag"]);
    let pin = at.rsplit('/').next().unwrap();
    for (args, follows) in [(vec![], "default branch"), (vec!["--branch", "sealed-branch"], "branch"), (vec!["--tag", "sealed-tag"], "tag")] {
        let l = run(kunai, &[vec!["share", pin], args].concat());
        let r = get(&format!("{l}/about"));
        let tag = h(&r, "etag").to_string();
        let t = r.text().unwrap();
        let a: Value = serde_json::from_str(&t).unwrap();
        assert_eq!((&a["follows"], &a["kind"]), (&json!(follows), &json!("repository")), "{t}");
        assert!(!t.contains("sealed") && !tag.contains("sealed"));
    }
}

#[test]
fn the_guide_and_the_skill_are_plain_and_cacheable() {
    let s = Server::start(&[("KUNAI_INSTALL_COMMAND", "get-kunai --now")]);
    let r = get(&s.url("/agents.txt"));
    assert_eq!((r.status().as_u16(), h(&r, "content-type"), h(&r, "cache-control")), (200, "text/plain; charset=utf-8", "public, max-age=86400"));
    assert_eq!(h(&r, "x-content-type-options"), "nosniff");
    let t = r.text().unwrap();
    assert!(t.lines().count() < 80 && t.contains(&s.base) && t.contains("get-kunai --now") && !t.contains("{{"), "{t}");
    for word in ["/raw/", "/ls/", "/v/", "/after/", "/about", "If-None-Match", "Prefer: wait=", "Kunai-Number", "kunai get", "kunai mcp", "Retry-After"] {
        assert!(t.contains(word), "it does not say {word}");
    }
    let r = get(&s.url("/agents/skill.md"));
    assert_eq!((h(&r, "content-type"), h(&r, "cache-control")), ("text/markdown; charset=utf-8", "public, max-age=86400"));
    assert_eq!(r.text().unwrap(), include_str!("../../../docs/agents/SKILL.md"));
    // The same whatever pins there are.
    let seed = Seed::generate();
    let (pin, _) = s.publish(&seed, "one\n");
    get(&link(&s, &seed, &pin, Ask::default()));
    assert_eq!(get(&s.url("/agents.txt")).text().unwrap(), t);
}

/// Whoever has any answer to a link finds the guide, and the body is the
/// content and nothing else.
#[test]
fn every_answer_to_a_link_points_to_the_guide() {
    let s = Server::start(&[]);
    let seed = Seed::generate();
    let (pin, _) = s.publish(&seed, "exact");
    let l = link(&s, &seed, &pin, Ask::default());
    let tag = h(&get(&l), "etag").to_string();
    let never = s.url(&format!("/s/{}", Token::generate().text()));
    for (u, status) in [(l.clone(), 200), (format!("{l}/about"), 200), (format!("{l}/v/9"), 404), (never, 404), (s.url("/s/short"), 404)] {
        for accept in ["*/*", "text/html", "application/json"] {
            let r = ask(&u, accept);
            assert_eq!((r.status().as_u16(), h(&r, "link")), (status, "</agents.txt>; rel=\"help\""), "{u} {accept}");
        }
        assert_eq!(h(&http().head(&u).send().unwrap(), "link"), "</agents.txt>; rel=\"help\"");
    }
    let r = http().get(&l).header("If-None-Match", tag).send().unwrap();
    assert_eq!((r.status().as_u16(), h(&r, "link")), (304, "</agents.txt>; rel=\"help\""));
    assert_eq!(get(&l).text().unwrap(), "exact");
}

/// Text unless JSON is asked for, with one code in the body and the header.
#[test]
fn an_error_has_a_code_and_a_sentence() {
    let s = Server::start(&[]);
    let seed = Seed::generate();
    let (pin, _) = s.publish(&seed, "one\n");
    let l = link(&s, &seed, &pin, Ask::default());
    let fixed = link(&s, &seed, &pin, Ask { version: Some(1), ..Ask::default() });
    let cases = [
        (format!("{l}/v/9"), 404, "version_not_found"),
        (format!("{l}/raw/none"), 404, "not_found"),
        (format!("{l}/no/such/form"), 404, "not_found"),
        (format!("{fixed}/after/1"), 409, "never_changes"),
        (s.url("/s/short"), 404, "link"),
        (s.url("/api/v1/none"), 404, "not_found"),
        (s.url("/api/v1/grants/x"), 404, "link"),
        (s.url("/api/v1/publish"), 405, "method_not_allowed"),
        (s.url("/api/v1/pins/x"), 400, "bad_request"),
    ];
    for (u, status, code) in cases {
        let r = get(&u);
        assert_eq!((r.status().as_u16(), h(&r, "content-type"), h(&r, "cache-control")), (status, "text/plain; charset=utf-8", "no-store"), "{u}");
        let header = h(&r, "kunai-error").to_string();
        let t = r.text().unwrap();
        assert!(t.starts_with(&format!("{header}: ")) && t.ends_with('\n') && t.lines().count() == 1, "{u}: {t:?}");
        let r = ask(&u, "application/json");
        assert_eq!((r.status().as_u16(), h(&r, "content-type")), (status, "application/json"), "{u}");
        let j: Value = r.json().unwrap();
        assert_eq!(t, format!("{}: {}\n", j["error"].as_str().unwrap(), j["message"].as_str().unwrap()));
        if code != "bad_request" {
            assert_eq!(header, code, "{u}");
        }
        assert!(!t.contains(l.rsplit('/').next().unwrap()), "an error repeats the token");
    }
    // Releases of the CLI from before there was a choice.
    for client in ["kunai-cli/0.1.0", "git-remote-kunai/0.1.0"] {
        let r = http().get(s.url("/api/v1/grants/x")).header("User-Agent", client).send().unwrap();
        assert_eq!(r.json::<Value>().unwrap()["error"], "link");
    }
}

/// Ended, revoked, on a pin that is gone, or never made: the same bytes and
/// the same headers, at every address and in every form.
#[test]
fn links_that_do_not_work_cannot_be_told_apart() {
    let s = Server::start(&[]);
    let seed = Seed::generate();
    let (pin, _) = s.publish(&seed, "one\n");
    let (gone, _) = s.publish(&seed, "two\n");
    let of_gone = link(&s, &seed, &gone, Ask::default());
    kunai_cli::unpin(&s.inst(), &seed, &gone, None).unwrap();
    let ended = link(&s, &seed, &pin, Ask { window: Some(1), ..Ask::default() });
    get(&ended);
    let revoked = share::create(&s.inst(), &seed, &pin, &Ask::default()).unwrap();
    get(&revoked.link);
    share::revoke(&s.inst(), &seed, &pin, &kunai_core::cids::parse(&revoked.id).unwrap()).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(2100));
    let never = s.url(&format!("/s/{}", Token::generate().text()));
    let look = |u: &str, accept: &str, head: bool| {
        let r = if head { http().head(u) } else { http().get(u) }.header("Accept", accept).header("If-None-Match", "*").send().unwrap();
        let mut hs: Vec<_> = r.headers().iter().filter(|(k, _)| *k != "date").map(|(k, v)| (k.to_string(), v.to_str().unwrap().to_string())).collect();
        hs.sort();
        (r.status().as_u16(), hs, r.text().unwrap())
    };
    for path in ["", "/raw", "/raw/x", "/v/1", "/about", "/after/0", "/after/9", "/ls", "/nothing"] {
        for accept in ["*/*", "application/json", "text/html"] {
            for head in [false, true] {
                let want = look(&format!("{never}{path}"), accept, head);
                assert_eq!(want.0, 404);
                for l in [&ended, &revoked.link, &of_gone] {
                    assert_eq!(look(&format!("{l}{path}"), accept, head), want, "{path} {accept} HEAD: {head}");
                }
            }
        }
    }
    assert_eq!(get(&never).text().unwrap(), DEAD);
}

/// docs/http-api.md has every code, and no other.
#[test]
fn the_specification_lists_every_code() {
    let spec = include_str!("../../../docs/http-api.md");
    let table = spec.split("**Errors**").nth(1).unwrap().split("**Rate limits**").next().unwrap();
    let listed: BTreeSet<&str> = table.lines().filter_map(|l| l.strip_prefix("| `")?.split('`').next()).collect();
    assert_eq!(listed, kunai_server::error::CODES.iter().copied().collect());
    // And none is made up elsewhere in the source.
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for f in std::fs::read_dir(src).unwrap().flatten() {
        let t = std::fs::read_to_string(f.path()).unwrap_or_default();
        for start in ["ApiError::new(", "ApiError::too_many(", "Self::new("] {
            for call in t.split(start).skip(1) {
                let args = call.trim_start();
                let rest = if args.starts_with("StatusCode::") { args.split_once(',').unwrap().1.trim_start() } else { args };
                if let Some(code) = rest.strip_prefix('"').and_then(|r| r.split('"').next()) {
                    assert!(listed.contains(code), "{:?}: {code}", f.file_name());
                }
            }
        }
    }
}
