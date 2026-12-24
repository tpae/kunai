//! `kunai-server check`: what is wrong with a configuration, by name, before
//! anything is served; and the log, which must hold nothing it should not.

mod common;
use common::{Server, get, http};
use kunai_core::keys::Seed;

fn check(s: &Server, env: &[(&str, &str)]) -> (bool, String) {
    let o = s.command().envs(env.iter().copied()).arg("check").output().unwrap();
    (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

/// A stand-in for Kubo's RPC that knows its version.
fn kubo(status: &'static str) -> String {
    use std::io::{Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for c in l.incoming() {
            let mut c = c.unwrap();
            let _ = c.read(&mut [0; 4096]);
            let body = r#"{"Version":"0.41.0"}"#;
            let _ = write!(c, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    url
}

#[test]
fn a_good_configuration_passes_and_nothing_is_left_behind() {
    let s = Server::stopped(&[]);
    let (ok, said) = check(&s, &[("KUNAI_KUBO_API", &kubo("200 OK"))]);
    assert!(ok && !said.contains("FAIL"), "{said}");
    for want in ["KUNAI_PUBLIC_URL", "KUNAI_DATA", "block store", "index", "Kubo 0.41.0"] {
        assert!(said.contains(want), "says nothing of {want}: {said}");
    }
    assert!(!s.data().join("kunai.db").exists(), "a check makes no index");
    let left: Vec<_> = std::fs::read_dir(s.data().join("store")).unwrap().flatten().filter(|e| e.path().is_file()).collect();
    assert!(left.is_empty() && !s.data().join("store/meta/check").exists(), "{left:?}");
    // It passes beside a running server too, and what is stored stays.
    let mut s = s;
    s.run(&[]);
    s.publish(&Seed::generate(), "stays\n");
    let (ok, said) = check(&s, &[]);
    assert!(ok && said.contains("a kunai-server is running"), "{said}");
}

#[test]
fn every_mistake_is_named() {
    let s = Server::stopped(&[]);
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let taken = taken.local_addr().unwrap().to_string();
    let file = s.dir.path().join("file");
    std::fs::write(&file, "x = [").unwrap();
    let file = file.to_str().unwrap();
    let (gone, sick) = (format!("http://127.0.0.1:{}", common::own_port()), kubo("500 Internal Server Error"));
    let cases: &[(&[(&str, &str)], &str)] = &[
        (&[("KUNAI_PUBLIC_URL", "pins.example.org")], "KUNAI_PUBLIC_URL"),
        (&[("KUNAI_BLOCK_URL", "https://b.example/path")], "KUNAI_BLOCK_URL"),
        (&[("KUNAI_BIND", "here")], "KUNAI_BIND"),
        (&[("KUNAI_BIND", &taken)], "KUNAI_BIND"),
        (&[("KUNAI_OPERATOR_BIND", &taken)], "KUNAI_OPERATOR_BIND"),
        (&[("KUNAI_DATA", &format!("{file}/data"))], "KUNAI_DATA"),
        (&[("KUNAI_PLANS", file)], "KUNAI_PLANS"),
        (&[("KUNAI_OFFICIAL", "/no/such/file")], "KUNAI_OFFICIAL"),
        (&[("KUNAI_TRUSTED_PROXIES", "10.0.0.0/99")], "KUNAI_TRUSTED_PROXIES"),
        (&[("KUNAI_CLIENT_IP_HEADER", "X-Real-IP")], "KUNAI_CLIENT_IP_HEADER"),
        (&[("KUNAI_CF_ZONE", "z")], "KUNAI_CF_TOKEN"),
        (&[("KUNAI_PURGE_HOOK", "cdn")], "KUNAI_PURGE_HOOK"),
        (&[("KUNAI_KUBO_API", &gone)], "KUNAI_KUBO_API"),
        (&[("KUNAI_KUBO_API", &sick)], "KUNAI_KUBO_API"),
        (&[("KUNAI_BLOCKSTORE", "tape")], "KUNAI_BLOCKSTORE"),
        (&[("KUNAI_BLOCKSTORE", "s3")], "KUNAI_S3_BUCKET"),
        (
            &[
                ("KUNAI_BLOCKSTORE", "s3"),
                ("KUNAI_S3_BUCKET", "b"),
                ("KUNAI_S3_ENDPOINT", &gone),
                ("AWS_ACCESS_KEY_ID", "k"),
                ("AWS_SECRET_ACCESS_KEY", "SECRETKEY"),
            ],
            "block store",
        ),
        (&[("KUNAI_MAX_CONNECTIONS", "0")], "KUNAI_MAX_CONNECTIONS"),
        (&[("KUNAI_REQUEST_TIMEOUT_SECS", "0")], "KUNAI_REQUEST_TIMEOUT_SECS"),
        (&[("KUNAI_RATE_IP_PER_MIN", "-1")], "KUNAI_RATE_IP_PER_MIN"),
        (&[("KUNAI_RATE_IP_PER_MIN", "NaN")], "KUNAI_RATE_IP_PER_MIN"),
        (&[("KUNAI_DISK_HIGH_WATER_PCT", "900")], "KUNAI_DISK_HIGH_WATER_PCT"),
    ];
    for (env, names) in cases {
        let (ok, said) = check(&s, env);
        let failed: Vec<_> = said.lines().filter(|l| l.starts_with("FAIL")).collect();
        assert!(!ok && failed.len() == 1 && failed[0].contains(names), "{env:?} must fail once and name {names}: {said}");
        assert!(!said.contains("SECRETKEY"), "{said}");
    }
    // All of them are told at once, not the first alone.
    let (_, said) = check(&s, &[("KUNAI_PUBLIC_URL", "x"), ("KUNAI_PLANS", file), ("KUNAI_KUBO_API", &gone)]);
    assert_eq!(said.lines().filter(|l| l.starts_with("FAIL")).count(), 3, "{said}");
}

/// The server does not start with a setting that `check` refuses, and says
/// the same.
#[test]
fn a_wrong_setting_stops_the_start() {
    let s = Server::stopped(&[]);
    for (k, v) in [("KUNAI_MAX_CONNECTIONS", "0"), ("KUNAI_CF_ZONE", "z")] {
        let mut c = s.command();
        let child = c.env(k, v).arg("serve").stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
        let o = common::ended(child, 10).unwrap_or_else(|| panic!("it serves with {k}={v}"));
        let said = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(!o.status.success() && said.contains(k), "{said}");
    }
}

/// An index from a newer kunai is named and left alone.
#[test]
fn a_newer_index_is_named() {
    let mut s = Server::start(&[]);
    s.kill();
    rusqlite::Connection::open(s.data().join("kunai.db")).unwrap().pragma_update(None, "user_version", 9999).unwrap();
    let (ok, said) = check(&s, &[]);
    assert!(!ok && said.lines().any(|l| l.starts_with("FAIL") && l.contains("index") && l.contains("9999")), "{said}");
}

/// Every route of the server, from its source: a new one is in this test
/// without anybody thinking of it.
fn routes() -> Vec<String> {
    let src = include_str!("../src/state.rs");
    let mut all: Vec<String> = src.split(".route(\"").skip(1).map(|r| r.split('"').next().unwrap().to_string()).collect();
    assert_eq!(src.matches(".route(").count(), all.len() + 1, "a route is named by a constant: add it here");
    all.push(kunai_server::repo::STAGE_CAR.into());
    assert!(all.len() > 30);
    all
}

/// With every message kunai has, in both formats, no route writes a token,
/// a key, a seed, a path under a link, a name, a text or a client's address
/// into the log.
#[test]
fn the_log_holds_no_secret_whatever_is_asked() {
    for format in ["text", "json"] {
        let s = Server::start(&[
            ("KUNAI_LOG_FORMAT", format),
            ("RUST_LOG", "trace"),
            ("KUNAI_TRUSTED_PROXIES", "127.0.0.1"),
            ("KUNAI_RATE_LINK_MISS_BURST", "3"),
            ("KUNAI_STATS", "true"),
        ]);
        let (inst, seed) = (s.inst(), Seed::generate());
        let dir = s.dir.path().join("SECRETfolder");
        std::fs::create_dir_all(dir.join("SECRETdir")).unwrap();
        std::fs::write(dir.join("SECRETdir/SECRETname.md"), "# SECRETtext\n").unwrap();
        let out = std::process::Command::new(common::bins().join("kunai"))
            .args(["publish", dir.to_str().unwrap(), "--share", "never", "--title", "SECRETtitle"])
            .env("KUNAI_INSTANCE", &s.base)
            .env("KUNAI_SEED", seed.to_text().rsplit(':').next().unwrap())
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{said}");
        let token = said.split("/s/").nth(1).unwrap_or_else(|| panic!("no link: {said}")).split_whitespace().next().unwrap().to_string();
        let (pin, p) = s.publish(&seed, "SECRETtext\n");
        kunai_cli::update(&inst, &seed, &pin, b"SECRETtext two\n", None, &[]).unwrap();
        // The addresses a request says it is from, and one that is in the way.
        let from = "203.0.113.77";
        let real = [format!("/s/{token}"), format!("/s/{token}/SECRETdir/SECRETname.md"), format!("/s/{token}/SECRETnone")];
        let http = http();
        for r in &real {
            http.get(s.url(r)).header("X-Forwarded-For", from).send().unwrap();
        }
        for r in routes() {
            for fill in [token.clone(), format!("{token}/SECRETdir"), pin.to_string(), p.content.clone(), "SECRETword".into()] {
                let mut path = r.clone();
                while let (Some(a), Some(b)) = (path.find('{'), path.find('}')) {
                    path.replace_range(a..=b, &fill);
                }
                for m in ["GET", "HEAD", "POST", "PUT", "DELETE", "SECRETMETHOD"] {
                    for body in ["", "SECRETbody", r#"{"link":"SECRETbody","seed":"SECRETbody"}"#] {
                        let r = http
                            .request(m.parse().unwrap(), format!("{}?SECRETquery={token}", s.url(&path)))
                            .header("X-Forwarded-For", from)
                            .header("Authorization", "Bearer SECRETauth")
                            .header("Cookie", "SECRETcookie")
                            .header("Referer", format!("https://x/s/{token}"))
                            .header("User-Agent", "SECRETagent")
                            .header("Content-Type", "application/json")
                            .body(body)
                            .send();
                        assert!(r.is_ok(), "{m} {path}");
                    }
                }
            }
        }
        // A report holds a link; the operator's tools and an end of it.
        let form = format!("link={}/s/{token}&reason=SECRETreason", s.base);
        http.post(s.url("/report")).header("Content-Type", "application/x-www-form-urlencoded").body(form).send().unwrap();
        kunai_cli::unpin(&inst, &seed, &pin, None).unwrap();
        s.operator("/healthz");
        assert!(!s.operator("/metrics").text().unwrap().contains("SECRET"));
        get(&s.url("/"));

        let log = s.log();
        for r in ["/s/{*rest}", "/api/v1/publish", "/api/v1/stage/car", "/api/v1/keychain", "(no route)", "a share link was reported"] {
            assert!(log.contains(r) || r == "(no route)", "the log does not have {r}");
        }
        let half = &token[..token.len() / 2];
        for secret in ["SECRET", half, &seed.to_text(), from, "203.0.113", "127.0.0.1:4", "Bearer"] {
            let line = log.lines().find(|l| l.contains(secret));
            assert!(line.is_none(), "{secret} is in the {format} log: {}", line.unwrap());
        }
        if format == "json" {
            let mut requests = 0;
            for l in log.lines() {
                let v: serde_json::Value = serde_json::from_str(l).unwrap_or_else(|_| panic!("no JSON: {l}"));
                assert!(v["timestamp"].is_string() && v["level"].is_string() && v["target"].is_string(), "{l}");
                if v["fields"]["message"] == "request" {
                    requests += 1;
                    let f = &v["fields"];
                    assert!(f["method"].is_string() && f["route"].is_string() && f["status"].is_u64() && f["ms"].is_u64() && f["query"].is_boolean(), "{l}");
                }
            }
            assert!(requests > 1000, "{requests}");
        }
    }
}
