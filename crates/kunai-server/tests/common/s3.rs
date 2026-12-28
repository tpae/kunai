//! A stand-in for an S3-compatible store that can stop answering. It keeps
//! objects in memory and checks no signature: it is for what kunai-server
//! does when the store is not well, which MinIO cannot be told to be.

use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use futures::StreamExt;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// How the store is.
pub const WELL: u8 = 0;
/// It takes requests and never answers.
pub const HANGS: u8 = 1;
/// It answers, and the body stops half way.
pub const BREAKS_OFF: u8 = 2;
/// It answers 503 to everything.
pub const REFUSES: u8 = 3;

/// It answers, and is 50 ms away.
#[allow(dead_code, reason = "not every test file has a store that is far away")]
pub const FAR: u8 = 4;

#[derive(Clone, Default)]
pub struct Fake {
    objects: Arc<Mutex<BTreeMap<String, Bytes>>>,
    mode: Arc<AtomicU8>,
    /// Requests that were taken since the last look.
    pub asked: Arc<AtomicUsize>,
    pub port: u16,
}

impl Fake {
    pub fn start() -> Fake {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.set_nonblocking(true).unwrap();
        let f = Fake { port: l.local_addr().unwrap().port(), ..Default::default() };
        let app = axum::Router::new().fallback(answer).with_state(f.clone());
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap().block_on(async move {
                axum::serve(tokio::net::TcpListener::from_std(l).unwrap(), app).await.unwrap();
            });
        });
        f
    }
    pub fn is(&self, mode: u8) {
        self.mode.store(mode, Ordering::SeqCst);
        self.asked.store(0, Ordering::SeqCst);
    }
    /// The settings that make a kunai-server use this store.
    pub fn env(&self) -> Vec<(String, String)> {
        let kv = [
            ("KUNAI_BLOCKSTORE", "s3"),
            ("KUNAI_S3_BUCKET", "test"),
            ("KUNAI_S3_ENDPOINT", &format!("http://127.0.0.1:{}", self.port)),
            ("AWS_ACCESS_KEY_ID", "x"),
            ("AWS_SECRET_ACCESS_KEY", "x"),
            ("AWS_REGION", "auto"),
        ];
        kv.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }
}

/// Half of an answer, and then nothing more.
fn half(b: &Bytes) -> Response {
    let first = Ok::<_, std::io::Error>(b.slice(..b.len() / 2));
    let h = [("content-length", b.len().to_string()), ("etag", "\"1\"".into()), ("last-modified", "Fri, 25 Dec 2026 00:00:00 GMT".into())];
    (h, Body::from_stream(futures::stream::iter([first]).chain(futures::stream::pending()))).into_response()
}

async fn answer(State(f): State<Fake>, req: Request) -> Response {
    f.asked.fetch_add(1, Ordering::SeqCst);
    let mode = f.mode.load(Ordering::SeqCst);
    match mode {
        HANGS => std::future::pending::<()>().await,
        REFUSES => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        FAR => tokio::time::sleep(std::time::Duration::from_millis(50)).await,
        _ => {}
    }
    let path = req.uri().path().trim_start_matches("/test").trim_start_matches('/').to_string();
    let query = req.uri().query().unwrap_or_default().to_string();
    let method = req.method().as_str().to_string();
    let body = axum::body::to_bytes(req.into_body(), 1 << 26).await.unwrap();
    let head =
        |b: &Bytes| [("etag", format!("\"{}\"", b.len())), ("last-modified", "Fri, 25 Dec 2026 00:00:00 GMT".into()), ("content-length", b.len().to_string())];
    let get = |p: &str| f.objects.lock().unwrap().get(p).cloned();
    match (method.as_str(), path.as_str()) {
        ("GET", "") => {
            let prefix = query.split('&').find_map(|q| q.strip_prefix("prefix=")).unwrap_or_default().replace("%2F", "/");
            let all = f.objects.lock().unwrap();
            let items: String = all
                .iter()
                .filter(|(k, _)| k.starts_with(&prefix))
                .map(|(k, b)| {
                    format!(
                        "<Contents><Key>{k}</Key><LastModified>2026-12-25T00:00:00.000Z</LastModified><ETag>\"1\"</ETag><Size>{}</Size></Contents>",
                        b.len()
                    )
                })
                .collect();
            let xml = format!("<?xml version=\"1.0\"?><ListBucketResult><IsTruncated>false</IsTruncated>{items}</ListBucketResult>");
            if mode == BREAKS_OFF { half(&xml.into()) } else { xml.into_response() }
        }
        ("POST", "") => {
            let text = String::from_utf8(body.to_vec()).unwrap();
            let keys: Vec<&str> = text.split("<Key>").skip(1).filter_map(|t| t.split("</Key>").next()).collect();
            for k in &keys {
                f.objects.lock().unwrap().remove(*k);
            }
            let done: String = keys.iter().map(|k| format!("<Deleted><Key>{k}</Key></Deleted>")).collect();
            format!("<?xml version=\"1.0\"?><DeleteResult>{done}</DeleteResult>").into_response()
        }
        ("PUT", p) => {
            let h = [("etag", format!("\"{}\"", body.len()))];
            f.objects.lock().unwrap().insert(p.to_string(), body);
            h.into_response()
        }
        ("DELETE", p) => {
            f.objects.lock().unwrap().remove(p);
            StatusCode::NO_CONTENT.into_response()
        }
        (m, p) => match get(p) {
            None => (StatusCode::NOT_FOUND, "<Error><Code>NoSuchKey</Code></Error>").into_response(),
            Some(b) if m == "HEAD" => head(&b).into_response(),
            Some(b) if mode == BREAKS_OFF => half(&b),
            Some(b) => (head(&b), b).into_response(),
        },
    }
}
