//! `kunai check-app`: an instance that serves the app as it was signed
//! passes, and one that changes anything a browser would run does not. And
//! what the CLI keeps on a machine is for its owner alone.

mod common;
use base64::Engine;
use common::{Machine, Out, Srv, start};
use kunai_cli::release;
use kunai_core::keys::PinKey;
use sha2::{Digest, Sha256, Sha512};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

const KEY: &str = include_str!("fixtures/release/key.pub");
const SAID: &[u8] = include_bytes!("fixtures/release/said");

/// Signatures made by ssh-keygen itself (OpenSSH 9.6).
#[test]
fn signatures_by_ssh_keygen_are_read() {
    let key = release::public_key(KEY).unwrap();
    let good = include_str!("fixtures/release/said.sig");
    release::verify(&key, SAID, good).unwrap();
    release::verify(&key, SAID, include_str!("fixtures/release/said.sha256.sig")).unwrap();
    let e = |key: &[u8; 32], said: &[u8], sig: &str| release::verify(key, said, sig).unwrap_err().to_string();
    assert!(e(&key, SAID, include_str!("fixtures/release/said.other-use.sig")).contains("not for a release"));
    assert!(e(&key, b"version 2\n", good).contains("changed after it was signed"));
    assert!(e(&[7; 32], SAID, good).contains("another key"));
    assert!(e(&key, SAID, "").contains("not a signature"));
    // Any byte of it changed, or its end cut off: an error and never a panic.
    let armour = |b: &[u8]| format!("-----BEGIN SSH SIGNATURE-----\n{}\n-----END SSH SIGNATURE-----\n", B64.encode(b));
    let raw = B64.decode(good.lines().filter(|l| !l.starts_with('-')).collect::<String>()).unwrap();
    for i in 0..raw.len() {
        let mut bad = raw.clone();
        bad[i] ^= 1;
        e(&key, SAID, &armour(&bad));
        e(&key, SAID, &armour(&raw[..i]));
    }
    assert!(release::public_key("ssh-rsa AAAA").is_err() && release::public_key("# a comment\n").is_err());
}

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// What the owner of the release key would do.
struct Signer(PinKey);

impl Signer {
    fn field(b: &[u8]) -> Vec<u8> {
        [&(b.len() as u32).to_be_bytes()[..], b].concat()
    }
    fn public(&self) -> Vec<u8> {
        [Self::field(b"ssh-ed25519"), Self::field(&self.0.public())].concat()
    }
    fn line(&self) -> String {
        format!("ssh-ed25519 {} test\n", B64.encode(self.public()))
    }
    fn sign(&self, said: &[u8]) -> String {
        let f = Self::field;
        let signed = [b"SSHSIG".to_vec(), f(b"kunai-release"), f(b""), f(b"sha512"), f(&Sha512::digest(said))].concat();
        let sig = [f(b"ssh-ed25519"), f(&self.0.sign(&signed))].concat();
        let all = [b"SSHSIG".to_vec(), 1u32.to_be_bytes().to_vec(), f(&self.public()), f(b"kunai-release"), f(b""), f(b"sha512"), f(&sig)].concat();
        format!("-----BEGIN SSH SIGNATURE-----\n{}\n-----END SSH SIGNATURE-----\n", B64.encode(all))
    }
}

struct Page {
    path: String,
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Page {
    fn swap(&mut self, from: &str, to: &str) {
        let t = String::from_utf8(std::mem::take(&mut self.body)).unwrap();
        assert!(t.contains(from), "{} has no {from}", self.path);
        self.body = t.replacen(from, to, 1).into_bytes();
    }
    fn header(&mut self, name: &str, f: impl Fn(&str) -> String) {
        for (_, v) in self.headers.iter_mut().filter(|(k, _)| k == name) {
            *v = f(v);
        }
    }
}

type Tamper = Arc<Mutex<Box<dyn Fn(&mut Page) + Send>>>;

/// The instance as somebody who holds its server would have it.
fn relay(s: &Srv) -> (String, Tamper) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("http://{}", l.local_addr().unwrap());
    let tamper: Tamper = Arc::new(Mutex::new(Box::new(|_| {})));
    let (t, base) = (tamper.clone(), s.base.clone());
    std::thread::spawn(move || {
        let http = reqwest::blocking::Client::builder().redirect(reqwest::redirect::Policy::none()).no_proxy().build().unwrap();
        for c in l.incoming() {
            let mut c = c.unwrap();
            let mut head = vec![];
            while !head.ends_with(b"\r\n\r\n") {
                let mut b = [0];
                if c.read(&mut b).unwrap_or(0) == 0 {
                    break;
                }
                head.push(b[0]);
            }
            let head = String::from_utf8(head).unwrap();
            let Some(path) = head.split(' ').nth(1).map(str::to_string) else { continue };
            let r = http.get(format!("{base}{path}")).header("accept", "text/html").send().unwrap();
            let status = r.status().as_u16();
            let headers = r.headers().iter().filter(|(k, _)| *k != "content-length" && *k != "connection");
            let headers = headers.map(|(k, v)| (k.to_string(), v.to_str().unwrap().to_string())).collect();
            let mut p = Page { path, status, headers, body: r.bytes().unwrap().to_vec() };
            t.lock().unwrap()(&mut p);
            let headers: String = p.headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
            let _ = c.write_all(format!("HTTP/1.1 {} X\r\n{headers}content-length: {}\r\nconnection: close\r\n\r\n", p.status, p.body.len()).as_bytes());
            let _ = c.write_all(&p.body);
        }
    });
    (at, tamper)
}

#[test]
fn check_app_passes_what_was_signed_and_nothing_else() {
    let s = start();
    let m = Machine::new(&s);
    let owner = Arc::new(Signer(PinKey::from_secret([9; 32])));
    let key = m.file("release.pub", &owner.line());
    let (at, tamper) = relay(&s);
    let check = |f: Box<dyn Fn(&mut Page) + Send>| -> Out {
        let owner = owner.clone();
        *tamper.lock().unwrap() = Box::new(move |p| {
            f(p);
            if p.path == "/static/manifest.txt.sig" && p.status == 404 {
                let said = kunai_server::assets::manifest();
                (p.status, p.body) = (200, owner.sign(said.as_bytes()).into_bytes());
            }
        });
        m.run(&["check-app", &at, "--key", &key])
    };
    let version = env!("CARGO_PKG_VERSION");
    let o = check(Box::new(|_| {}));
    assert!(o.ok, "{}{}", o.out, o.err);
    assert!(o.out.contains(&format!("serves kunai {version}, build {}", kunai_server::assets::build_id())), "{}", o.out);
    assert!(o.out.contains("signed this build") && o.out.contains("somebody else something else"), "{}", o.out);

    // Not signed at all, which is what this source serves by itself.
    let o = m.run(&["check-app", &s.base, "--key", &key]);
    assert!(!o.ok && o.err.contains("never released"), "{}{}", o.out, o.err);
    // Signed by somebody else.
    let other = m.file("other.pub", &Signer(PinKey::from_secret([8; 32])).line());
    assert!(m.err(&["check-app", &at, "--key", &other]).contains("another key"));

    let bad = |what: &str, says: &str, f: Box<dyn Fn(&mut Page) + Send>| {
        let o = check(f);
        assert!(!o.ok && o.err.contains(says), "{what}: {}{}", o.out, o.err);
    };
    bad(
        "a script",
        "kunai.js: other bytes",
        Box::new(|p| {
            if p.path.ends_with("/kunai.js") {
                p.body.extend(b"\nfetch('https://evil.example/')")
            }
        }),
    );
    bad(
        "the WebAssembly",
        "kunai_wasm_bg.wasm: other bytes",
        Box::new(|p| {
            if p.path.ends_with("/kunai_wasm_bg.wasm") {
                p.body[100] ^= 1
            }
        }),
    );
    bad(
        "a style",
        "style.css: other bytes",
        Box::new(|p| {
            if p.path.ends_with("/style.css") {
                p.body.push(b' ')
            }
        }),
    );
    bad(
        "a file left out",
        "seal.js: status 404",
        Box::new(|p| {
            if p.path.ends_with("/seal.js") {
                p.status = 404
            }
        }),
    );
    // The manifest made to fit a changed script: no longer what was signed.
    let real = kunai_server::assets::manifest();
    let forged = real.replacen(real.lines().last().unwrap().split(' ').next().unwrap(), &"0".repeat(64), 1);
    bad(
        "the manifest",
        "changed after it was signed",
        Box::new(move |p| {
            if p.path == "/static/manifest.txt" {
                p.body = forged.clone().into_bytes()
            }
        }),
    );

    let page = |f: fn(&mut Page)| -> Box<dyn Fn(&mut Page) + Send> {
        Box::new(move |p| {
            if p.path == "/signin" {
                f(p)
            }
        })
    };
    let extra = "the page /signin: it has something the release does not write";
    bad("one more script", extra, page(|p| p.swap("</head>", "<script src=\"/static/evil.js\"></script></head>")));
    bad("a script got ahead of time", extra, page(|p| p.swap("</head>", "<link rel=\"modulepreload\" href=\"/static/evil.js\"></head>")));
    bad("one of ours without its hash", extra, page(|p| p.swap("<link rel=\"modulepreload\" href=\"", "<link rel=\"modulepreload\" title=\"\" href=\"")));
    bad("the same in capitals", extra, page(|p| p.swap("</head>", "<SCRIPT SRC=/s/evil></SCRIPT></head>")));
    bad("a frame", extra, page(|p| p.swap("</body>", "<iframe srcdoc=x></iframe></body>")));
    bad("a refresh", extra, page(|p| p.swap("</head>", "<meta http-equiv=\"refresh\" content=\"0; url=https://evil.example/\"></head>")));
    bad("a module without its hash", "/signin: it lacks", page(|p| p.swap("<script type=\"module\"", "<script async type=\"module\"")));
    bad("the import map", "/signin: it lacks", page(|p| p.swap("{\"integrity\":{", "{\"imports\":{\"x\":\"/s/evil\"},\"integrity\":{")));
    bad(
        "the policy",
        "content security policy has script-src",
        page(|p| p.header("content-security-policy", |v| v.replace("script-src 'self'", "script-src 'self' 'unsafe-inline'"))),
    );
    bad(
        "a rule before the real one",
        "content security policy has script-src",
        page(|p| p.header("content-security-policy", |v| format!("script-src *; {v}"))),
    );
    bad("a rule that wins over another", "script-src-elem", page(|p| p.header("content-security-policy", |v| format!("{v}; script-src-elem *"))));
    bad("no policy", "0 content security policies", page(|p| p.headers.retain(|(k, _)| k != "content-security-policy")));
    bad(
        "another site",
        "sends people on",
        page(|p| {
            p.status = 302;
            p.headers.push(("location".into(), "https://evil.example/signin".into()));
        }),
    );

    // The source has no release key yet, and says so rather than pass.
    if release::public_key(release::RELEASE_KEY).is_err() {
        assert!(m.err(&["check-app", &at]).contains("before there was a release key"));
    }
    let v = {
        check(Box::new(|_| {}));
        m.json(&["check-app", &at, "--key", &key])
    };
    assert_eq!((v["signed"].as_bool(), v["wrong"].as_array().map(Vec::len)), (Some(true), Some(0)), "{v}");
    let build: String = Sha256::digest(real).iter().take(8).map(|b| format!("{b:02x}")).collect();
    assert_eq!(v["build"], build);
}

#[cfg(unix)]
fn mode(p: &std::path::Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

/// The config directory and every file in it, also those from an older kunai.
#[cfg(unix)]
#[test]
fn the_config_directory_is_its_owners_alone() {
    use std::os::unix::fs::PermissionsExt;
    let s = start();
    let m = Machine::new(&s);
    let cfg = m.dir.path().join("cfg");
    let closed = |when: &str| {
        assert_eq!(mode(&cfg), 0o700, "{when}");
        let files: Vec<_> = std::fs::read_dir(&cfg).unwrap().map(|f| f.unwrap()).collect();
        assert!(files.len() >= 4, "{when}: {files:?}");
        for f in &files {
            assert_eq!(mode(&f.path()), 0o600, "{when}: {f:?}");
        }
    };
    let pin = m.ok(&["publish", &m.file("a.txt", "one\n")]);
    m.ok(&["get", &pin]);
    m.ok(&["pins"]);
    closed("new");
    let open = |d: u32, f: u32| {
        for e in std::fs::read_dir(&cfg).unwrap() {
            std::fs::set_permissions(e.unwrap().path(), std::fs::Permissions::from_mode(f)).unwrap();
        }
        std::fs::set_permissions(&cfg, std::fs::Permissions::from_mode(d)).unwrap();
    };
    open(0o755, 0o644);
    m.ok(&["key", "path"]);
    closed("fixed on start");
    // git starts the helper by itself.
    open(0o755, 0o664);
    let mut helper = std::process::Command::new(env!("CARGO_BIN_EXE_git-remote-kunai"));
    let _ = helper.args(["origin", &format!("{}/p/x", s.base)]).env("KUNAI_CONFIG_DIR", &cfg).stdin(std::process::Stdio::null()).output().unwrap();
    closed("fixed by the helper");
    // A directory that is used for more stays as it is; kunai's files do not.
    std::fs::write(cfg.join("notes.txt"), "mine").unwrap();
    std::fs::set_permissions(cfg.join("notes.txt"), std::fs::Permissions::from_mode(0o644)).unwrap();
    open(0o755, 0o644);
    m.ok(&["key", "path"]);
    assert_eq!((mode(&cfg), mode(&cfg.join("notes.txt")), mode(&cfg.join("seed"))), (0o755, 0o644, 0o600));
    // In kunai's own directory everything is closed, a key file left there too.
    let home = m.dir.path().join("home");
    let own = home.join("kunai");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::copy(cfg.join("seed"), own.join("seed")).unwrap();
    std::fs::copy(cfg.join("seed"), own.join("old-key.txt")).unwrap();
    std::fs::set_permissions(own.join("old-key.txt"), std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::set_permissions(&own, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut kunai = std::process::Command::new(env!("CARGO_BIN_EXE_kunai"));
    assert!(
        kunai
            .args(["key", "path"])
            .env_remove("KUNAI_CONFIG_DIR")
            .env_remove("KUNAI_SEED")
            .env("KUNAI_CALENDARS", "off")
            .env("XDG_CONFIG_HOME", &home)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!((mode(&own), mode(&own.join("old-key.txt")), mode(&own.join("seed"))), (0o700, 0o600, 0o600));
}
