//! Whether the app an instance serves is one that was released: the release
//! key, its signatures, and `kunai check-app` (D292, docs/releases.md).

use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use sha2::{Digest, Sha256, Sha512};
use std::collections::{BTreeMap, BTreeSet};

/// The release key, as `ssh-keygen` writes a public key. The owner of the
/// project puts it here with scripts/release-sign.sh; scripts/install.sh has
/// the same line, which scripts/install-test.sh checks.
pub const RELEASE_KEY: &str = include_str!("release.pub");
/// What `ssh-keygen -Y sign -n` is given, so that a signature made with the
/// same key for something else is none for a release.
pub const NAMESPACE: &str = "kunai-release";

/// The Ed25519 key in a line such as `ssh-ed25519 AAAA… comment`.
pub fn public_key(line: &str) -> Result<[u8; 32]> {
    let line = line.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#')).unwrap_or_default();
    let mut words = line.split_whitespace();
    let (Some("ssh-ed25519"), Some(k)) = (words.next(), words.next()) else { bail!("not an Ed25519 public key as ssh-keygen writes it (ssh-ed25519 AAAA...)") };
    let raw = BASE64.decode(k).context("the public key is not base64")?;
    let mut r = Fields(&raw);
    if r.next()? != b"ssh-ed25519" {
        bail!("not an Ed25519 public key");
    }
    Ok(r.next()?.try_into()?)
}

/// The length-prefixed fields that SSH writes everything in.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n).context("the signature is cut short")?;
        self.0 = b;
        Ok(a)
    }
    fn next(&mut self) -> Result<&'a [u8]> {
        let n = u32::from_be_bytes(self.take(4)?.try_into()?);
        self.take(n as usize)
    }
}

/// Check a signature that `ssh-keygen -Y sign -n kunai-release` made of
/// `said` (the format is PROTOCOL.sshsig of OpenSSH).
pub fn verify(key: &[u8; 32], said: &[u8], signature: &str) -> Result<()> {
    let body = signature
        .trim()
        .strip_prefix("-----BEGIN SSH SIGNATURE-----")
        .and_then(|s| s.strip_suffix("-----END SSH SIGNATURE-----"))
        .context("this is not a signature by ssh-keygen")?;
    let raw = BASE64.decode(body.split_whitespace().collect::<String>()).context("the signature is not base64")?;
    let mut r = Fields(&raw);
    if r.take(6)? != b"SSHSIG" || r.take(4)? != 1u32.to_be_bytes() {
        bail!("a signature of another kind");
    }
    let (public, namespace, reserved, hash, sig) = (r.next()?, r.next()?, r.next()?, r.next()?, r.next()?);
    if !r.0.is_empty() {
        bail!("there is more after the signature");
    }
    let mut p = Fields(public);
    if p.next()? != b"ssh-ed25519" || p.next()? != key {
        bail!("it was made with another key");
    }
    if namespace != NAMESPACE.as_bytes() {
        bail!("it was made for {:?} and not for a release", String::from_utf8_lossy(namespace));
    }
    let digest = match hash {
        b"sha512" => Sha512::digest(said).to_vec(),
        b"sha256" => Sha256::digest(said).to_vec(),
        _ => bail!("it uses a hash that is not known here"),
    };
    let mut s = Fields(sig);
    if s.next()? != b"ssh-ed25519" {
        bail!("a signature of another kind");
    }
    let mut signed = b"SSHSIG".to_vec();
    for f in [namespace, reserved, hash, &digest] {
        signed.extend(u32::try_from(f.len())?.to_be_bytes());
        signed.extend(f);
    }
    kunai_core::keys::verify_sig(key, &signed, s.next()?, "release").map_err(|_| anyhow::anyhow!("the text was changed after it was signed"))
}

// ---------------------------------------------------------------------------

/// What `/static/manifest.txt` says.
pub struct Manifest {
    pub version: String,
    /// Name to SHA-256.
    pub files: BTreeMap<String, [u8; 32]>,
    pub build: String,
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self> {
        let mut lines = text.lines();
        if lines.next() != Some("kunai app manifest 1") {
            bail!("it is not a manifest that this kunai can read");
        }
        let version = lines.next().and_then(|l| l.strip_prefix("version ")).context("it names no version")?.to_string();
        let mut files = BTreeMap::new();
        for l in lines {
            let (h, name) = l.split_once("  ").context("a line is not a hash and a name")?;
            let plain = |b: u8| b.is_ascii_alphanumeric() || b"._-".contains(&b);
            if name.is_empty() || name.starts_with('.') || !name.bytes().all(plain) {
                bail!("it names a file {name:?}");
            }
            let hash: [u8; 32] = unhex(h).and_then(|h| h.try_into().ok()).context("a hash is not a SHA-256")?;
            if files.insert(name.to_string(), hash).is_some() {
                bail!("it names {name} twice");
            }
        }
        let mut build = hex(&Sha256::digest(text));
        build.truncate(16);
        Ok(Manifest { version, files, build })
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    (s.len().is_multiple_of(2) && s.is_ascii()).then_some(())?;
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

fn sri(hash: &[u8]) -> String {
    format!("sha256-{}", BASE64.encode(hash))
}

/// What `kunai check-app` found.
#[derive(serde::Serialize)]
pub struct Report {
    pub instance: String,
    pub version: String,
    pub build: String,
    /// The manifest carries a good signature of the release key.
    pub signed: bool,
    pub files: usize,
    pub pages: usize,
    /// Everything that is not as it should be.
    pub wrong: Vec<String>,
}

/// The pages looked at: every screen, and those of a link and a pin.
const PAGES: [&str; 11] = [
    "/",
    "/pins",
    "/me",
    "/signin",
    "/plans",
    "/welcome",
    "/cli",
    "/about",
    "/report",
    "/s/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    "/p/k51qzi5uqu5dgutdk6i1ynyzgkqngpha5xpgia3a5qqp4jsh0u4csozksxel2r",
];
/// More than any file or page of the app.
const MOST: u64 = 16 << 20;

struct Site {
    base: String,
    http: reqwest::blocking::Client,
}

struct Answer {
    status: u16,
    headers: reqwest::header::HeaderMap,
    body: Vec<u8>,
}

impl Site {
    /// Ask as a browser would: a server that tells tools the truth and
    /// browsers something else should have to work for it.
    fn get(&self, path: &str) -> Result<Answer> {
        use std::io::Read;
        let mut path = path.to_string();
        for _ in 0..4 {
            let url = format!("{}{path}", self.base);
            let r = self
                .http
                .get(&url)
                .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
                .header("Accept-Language", "en-US,en;q=0.5")
                .send()?;
            let (status, headers) = (r.status().as_u16(), r.headers().clone());
            // An instance's guides may be pins of its own.
            if (300..400).contains(&status) {
                let to = headers.get("location").and_then(|l| l.to_str().ok()).unwrap_or_default();
                let to = to.strip_prefix(&self.base).unwrap_or(to);
                if !to.starts_with('/') || to.starts_with("//") {
                    bail!("it sends people on to {to:?}");
                }
                path = to.to_string();
                continue;
            }
            let mut body = vec![];
            r.take(MOST + 1).read_to_end(&mut body)?;
            if body.len() as u64 > MOST {
                bail!("it is larger than anything the app has");
            }
            return Ok(Answer { status, headers, body });
        }
        bail!("it sends people on and on")
    }
}

/// Everything `instance` serves as the app, held against the manifest, and
/// the manifest against the release key.
pub fn check_app(instance: &str, key: &[u8; 32]) -> Result<Report> {
    let base = instance.trim_end_matches('/').to_string();
    let http = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0")
        .build()?;
    let site = Site { base: base.clone(), http };
    let mut wrong = vec![];

    let r = site.get("/static/manifest.txt")?;
    if r.status != 200 {
        bail!("{base} serves no manifest (status {}): it is no kunai instance, or one from before there were manifests", r.status);
    }
    let text = String::from_utf8(r.body).context("the manifest is not text")?;
    let m = Manifest::parse(&text).context("the manifest cannot be used")?;
    let sig = site.get("/static/manifest.txt.sig")?;
    let checked = match sig.status {
        200 => String::from_utf8(sig.body).context("the signature is not text").and_then(|s| verify(key, text.as_bytes(), &s)),
        _ => Err(anyhow::anyhow!("there is none: this build was never released, or the instance does not serve its signature")),
    };
    let signed = checked.is_ok();
    if let Err(e) = checked {
        wrong.push(format!("the manifest has no good signature of the release key: {e:#}"));
    }

    for (name, want) in &m.files {
        match site.get(&format!("/static/{}/{name}", m.build)) {
            Ok(r) if r.status != 200 => wrong.push(format!("{name}: status {}", r.status)),
            Ok(r) if Sha256::digest(&r.body)[..] != want[..] => wrong.push(format!("{name}: other bytes than the manifest says")),
            Ok(_) => {}
            Err(e) => wrong.push(format!("{name}: {e:#}")),
        }
    }
    let mut said = BTreeSet::new();
    for page in PAGES {
        match site.get(page).and_then(|r| page_problems(&m, &r)) {
            Ok(p) => said.extend(p.into_iter().map(|p| format!("the page {page}: {p}"))),
            Err(e) => drop(said.insert(format!("the page {page}: {e:#}"))),
        }
    }
    wrong.extend(said);
    Ok(Report { instance: base, version: m.version, build: m.build, signed, files: m.files.len(), pages: PAGES.len(), wrong })
}

/// A page may run the files of the manifest and nothing else: its script and
/// style tags are exactly those the release writes, and its policy keeps the
/// browser from running anything else that may be in it.
fn page_problems(m: &Manifest, r: &Answer) -> Result<Vec<String>> {
    let mut wrong = vec![];
    let html = std::str::from_utf8(&r.body).context("it is not text")?;
    let ctype = r.headers.get("content-type").and_then(|v| v.to_str().ok()).unwrap_or_default();
    if !ctype.starts_with("text/html") {
        bail!("it is {ctype:?} (status {}) and not a page", r.status);
    }
    // The one inline block: hashes of what the scripts load.
    let map: serde_json::Map<_, _> = (m.files.iter())
        .filter(|(n, _)| n.ends_with(".js") || n.ends_with(".wasm"))
        .map(|(n, h)| (format!("/static/{}/{n}", m.build), sri(h).into()))
        .collect();
    let map = serde_json::json!({ "integrity": map }).to_string();
    let hash = |n: &str| m.files.get(n).map(|h| sri(h)).unwrap_or_default();
    let at = |n: &str| format!("/static/{}/{n}", m.build);
    let allowed = [
        format!("<script src=\"{}\" integrity=\"{}\" crossorigin=\"anonymous\">", at("theme.js"), hash("theme.js")),
        format!("<script type=\"module\" src=\"{}\" integrity=\"{}\">", at("app.js"), hash("app.js")),
        format!("<script type=\"importmap\">{map}</script>"),
        format!("<link rel=\"stylesheet\" href=\"{}\" integrity=\"{}\">", at("style.css"), hash("style.css")),
    ];
    for a in &allowed {
        if html.matches(a.as_str()).count() != 1 {
            wrong.push(format!("it lacks the release's {}", a.chars().take(48).collect::<String>()));
        }
    }
    // Files that the browser may get ahead of time: only the release's own
    // scripts, with their hashes. Loading one ahead does not run it.
    let ahead: Vec<String> =
        (m.files.keys()).filter(|n| n.ends_with(".js")).map(|n| format!("<link rel=\"modulepreload\" href=\"{}\" integrity=\"{}\">", at(n), hash(n))).collect();
    let lower = html.to_ascii_lowercase();
    let known = |i: usize| allowed.iter().chain(&ahead).any(|a| html.get(i..).is_some_and(|h| h.starts_with(a.as_str())));
    for tag in ["<script", "<iframe", "<object", "<embed", "<base", "<style", "http-equiv", "stylesheet", "modulepreload"] {
        for (i, _) in lower.match_indices(tag) {
            // A word counts inside a tag, not in what a page says.
            let start = if tag.starts_with('<') { Some(i) } else { lower.get(..i).and_then(|h| h.rfind('<').filter(|o| !h[*o..].contains('>'))) };
            if start.is_some_and(|s| !known(s)) {
                wrong
                    .push(format!("it has something the release does not write: {:?}", html.get(i..).unwrap_or_default().chars().take(80).collect::<String>()));
            }
        }
    }
    let policies: Vec<_> = r.headers.get_all("content-security-policy").iter().filter_map(|v| v.to_str().ok()).collect();
    let [policy] = policies[..] else { bail!("it has {} content security policies and not one", policies.len()) };
    let mut rules: BTreeMap<&str, &str> = BTreeMap::new();
    for d in policy.split(';').map(str::trim).filter(|d| !d.is_empty()) {
        let (name, value) = d.split_once(' ').unwrap_or((d, ""));
        // The first of a name counts for browsers.
        rules.entry(name).or_insert(value);
    }
    let scripts = format!("'self' 'wasm-unsafe-eval' '{}'", sri(&Sha256::digest(&map)));
    let must = [
        ("default-src", "'none'"),
        ("script-src", scripts.as_str()),
        ("style-src", "'self'"),
        ("worker-src", "blob:"),
        ("base-uri", "'none'"),
        ("form-action", "'self'"),
        ("frame-ancestors", "'none'"),
        ("require-trusted-types-for", "'script'"),
        ("trusted-types", "kunai"),
    ];
    for (name, value) in must {
        if rules.get(name) != Some(&value) {
            wrong.push(format!("its content security policy has {name} {} and not {value}", rules.get(name).unwrap_or(&"(nothing)")));
        }
    }
    let known = |n: &str| must.iter().any(|(m, _)| *m == n) || ["img-src", "font-src", "connect-src"].contains(&n);
    for name in rules.keys().filter(|n| !known(n)) {
        wrong.push(format!("its content security policy has {name}, which the release does not"));
    }
    Ok(wrong)
}
