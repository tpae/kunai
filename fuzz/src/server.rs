//! Whole requests against a server in this process, with one pin and a link
//! that opens it.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use kunai_core::build::{prepare_publish_tree, prepare_stage};
use kunai_core::grant::{Terms, Token, grant_body, prepare_grant};
use kunai_core::keys::Seed;
use kunai_core::tree;
use kunai_server::{AppState, Config};
use std::cell::OnceCell;
use tower::ServiceExt;

const BASE: &str = "http://localhost";

struct World {
    rt: tokio::runtime::Runtime,
    app: axum::Router,
    /// What a request's first byte picks.
    starts: Vec<(Method, String)>,
}

fn world() -> World {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().expect("a runtime");
    let dir = Box::leak(Box::new(tempfile::tempdir().expect("a folder")));
    let mut cfg = Config::for_tests(dir.path().to_str().expect("a plain name"), None);
    cfg.public_url = BASE.into();
    cfg.rate_ip_burst = 1e12;
    cfg.rate_ip_per_min = 1e12;
    cfg.rate_ip_bytes_burst = 1e15;
    cfg.rate_ip_bytes_per_min = 1e15;
    cfg.rate_pin_burst = 1e12;
    cfg.rate_pin_per_min = 1e12;
    cfg.disk_high_water_pct = 101.0;
    let app = kunai_server::router(rt.block_on(AppState::open(cfg)).expect("a server"));

    let (seed, now) = (Seed::from_bytes([3; 32]), kunai_cli::now());
    let key = seed.root_key(0, 0);
    let mut blocks = vec![];
    let mut files = vec![];
    for (path, text) in [("README.md", "# Hello\n"), ("data.csv", "a,b\n1,2\n"), ("src/main.rs", "fn main() {}\n"), ("\u{e9} b.txt", "x\n")] {
        let name = path.rsplit('/').next().unwrap_or(path);
        let (c, b) = tree::build_file(name, text.as_bytes(), false, &tree::path_key(&key, path).expect("a path")).expect("a file");
        blocks.extend(b);
        files.push((path.to_string(), c));
    }
    let root = tree::build_root(files, &key, &mut |b| blocks.push(b)).expect("a tree");
    let p = prepare_publish_tree(&seed, 0, None, &root, None, &[], now).expect("a version");
    let token = Token::from_bytes(super::TOKEN);
    let t = Terms { key: &key, path: "", route: &[], version: None, follow: None, label: None, expires: None, window: None, fork: false, forked: None };
    let g = prepare_grant(&seed, 0, BASE, &token, &t, now).expect("a link");
    if std::env::var_os("KUNAI_FUZZ_SAYS").is_some() {
        eprintln!("the pin's blocks: {} {}", root.cid, p.version_cid);
    }
    let w = World { rt, app, starts: vec![] };
    for (path, body) in [
        ("/api/v1/stage", prepare_stage(&seed, 0, BASE, &blocks, now).expect("blocks").encode()),
        ("/api/v1/publish", p.body.encode()),
        ("/api/v1/grants", grant_body(&g).encode()),
    ] {
        let (st, _) = w.send(Request::post(path).body(Body::from(body)).expect("a request"));
        assert!(st.is_success(), "{path}: {st}");
    }
    let (link, get) = (format!("/s/{}", token.text()), Method::GET);
    let gets = [
        link.clone(),
        format!("{link}/files/"),
        format!("{link}/raw/"),
        format!("{link}/v/1/files/src"),
        format!("{link}?"),
        "/s/".into(),
        "/p/".into(),
        "/v/".into(),
        "/ipfs/".into(),
        format!("/ipfs/{}?", root.cid),
        format!("/ipfs/{}?", p.version_cid),
        "/ipns/".into(),
        format!("/ipns/{}?", p.pin),
        "/api/v1/car/".into(),
        format!("/api/v1/car/{}?", p.version_cid),
        "/api/v1/ipns/".into(),
        "/api/v1/pins/".into(),
        format!("/api/v1/pins/{}?", p.pin),
        "/api/v1/grants/".into(),
        "/api/v1/keychain?".into(),
        "/static/".into(),
        "/".into(),
    ];
    let posts = ["publish", "publish/batch", "stage", "stage/car", "have", "claim", "usage", "unpin", "grants", "grants/list", "grants/revoke"];
    let mut starts: Vec<_> = gets.into_iter().map(|p| (get.clone(), p)).collect();
    starts.extend(posts.map(|p| (Method::POST, format!("/api/v1/{p}"))));
    starts.push((Method::PUT, "/api/v1/keychain".into()));
    starts.extend(["car", "prune"].map(|p| (Method::POST, format!("/api/v1/{p}"))));
    World { starts, ..w }
}

impl World {
    fn send(&self, rq: Request<Body>) -> (StatusCode, usize) {
        self.rt.block_on(async {
            let r = self.app.clone().oneshot(rq).await.expect("a router always answers");
            let st = r.status();
            let b = axum::body::to_bytes(r.into_body(), 64 << 20).await.map_or(0, |b| b.len());
            (st, b)
        })
    }
}

thread_local!(static WORLD: OnceCell<World> = const { OnceCell::new() });

const LATER: [&str; 6] = ["blocks", "aside", "proofs", "proofs/stamp", "proofs/get", "proofs/list"];

/// The first byte picks a route; then come the rest of the path, a `Range`,
/// an `Accept` and a `Cookie` header, each on a line, and the body.
pub fn http(b: &[u8]) {
    let Some((pick, b)) = b.split_first() else { return };
    WORLD.with(|w| {
        let w = w.get_or_init(world);
        // The last picks are routes that came later: the others keep their inputs.
        let later = LATER.get(255 - *pick as usize).map(|p| (Method::POST, format!("/api/v1/{p}")));
        let (method, start) = later.as_ref().unwrap_or_else(|| &w.starts[*pick as usize % w.starts.len()]);
        let get = method == Method::GET;
        let mut parts = b.splitn(if get { 5 } else { 1 }, |c| *c == b'\n');
        let mut rq = Request::builder().method(method.clone());
        if get {
            // Bytes a client may not send in a path arrive as escapes.
            let rest: String =
                parts.next().unwrap_or_default().iter().map(|c| if c.is_ascii_graphic() { (*c as char).to_string() } else { format!("%{c:02X}") }).collect();
            rq = rq.uri(format!("{start}{rest}"));
            for h in ["range", "accept", "if-none-match"] {
                rq = match parts.next() {
                    Some(v) if !v.is_empty() => rq.header(h, v),
                    _ => rq,
                };
            }
        } else {
            rq = rq.uri(start.as_str());
        }
        let Ok(rq) = rq.body(Body::from(parts.next().unwrap_or_default().to_vec())) else { return };
        let (st, _) = w.send(rq);
        assert!(st.as_u16() != 500, "{method} {start}: {st}");
    });
}
