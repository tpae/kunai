//! `kunai-server check`: the whole configuration, the store and Kubo, looked
//! at before anything is served. Each line is one finding, and a wrong one
//! names the setting that is wrong. `serve` refuses the same wrong settings;
//! it does not wait for the store or Kubo, which may be back a moment later.

use crate::config::Config;
use crate::store::Store;
use anyhow::{Result, bail};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Is {
    Ok,
    /// Works, and is seldom what somebody wants on a real instance.
    Note,
    Wrong,
}

/// What was found about one setting, or one thing it leads to.
#[derive(Debug)]
pub struct Finding {
    pub is: Is,
    pub what: String,
}

#[derive(Default)]
struct Found(Vec<Finding>);

impl Found {
    fn say(&mut self, is: Is, what: impl Into<String>) {
        self.0.push(Finding { is, what: what.into() });
    }
    /// `name` is said when the error does not say it itself.
    fn result<T>(&mut self, name: &str, r: Result<T>, good: impl FnOnce(&T) -> String) -> Option<T> {
        match r {
            Ok(v) => {
                self.say(Is::Ok, format!("{name}: {}", good(&v)));
                Some(v)
            }
            Err(e) => {
                let e = format!("{e:#}");
                self.say(Is::Wrong, if e.starts_with(name) { e } else { format!("{name}: {e}") });
                None
            }
        }
    }
}

/// How long the store and Kubo each have to answer.
const PATIENCE: Duration = Duration::from_secs(15);

fn is_http(u: &str) -> bool {
    reqwest::Url::parse(u).is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.has_host())
}

/// What can be told from the settings and the files they name.
pub fn settings(cfg: &Config) -> Vec<Finding> {
    let mut f = Found::default();
    f.result("KUNAI_PUBLIC_URL", kunai_core::util::origin(&cfg.public_url).map_err(Into::into), |_| cfg.public_url.clone());
    let host = reqwest::Url::parse(&cfg.public_url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
    let here = matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]");
    if here {
        f.say(Is::Note, "KUNAI_PUBLIC_URL is this machine: share links work here alone");
    } else if cfg.public_url.starts_with("http://") {
        f.say(Is::Note, "KUNAI_PUBLIC_URL is not https: browsers allow no passkey there, and share links cross the network in the clear");
    }
    if let Some(u) = &cfg.block_url {
        f.result("KUNAI_BLOCK_URL", crate::state::check_block_url(u), |_| format!("{u} (test it from outside: kunai-server check-block-url)"));
    }
    match cfg.blockstore.as_str() {
        "local" => {}
        "s3" if cfg.s3_bucket.is_none() => f.say(Is::Wrong, "KUNAI_S3_BUCKET is not set, and KUNAI_BLOCKSTORE is s3"),
        "s3" => {
            if let Some(e) = cfg.s3_endpoint.as_ref().filter(|e| !is_http(e)) {
                f.say(Is::Wrong, format!("KUNAI_S3_ENDPOINT: {e:?} is not an address like https://s3.example.org"));
            }
        }
        other => f.say(Is::Wrong, format!("KUNAI_BLOCKSTORE: {other:?} is neither local nor s3")),
    }
    if cfg.blockstore == "s3" && cfg.packs == "auto" && !cfg.packs() {
        f.say(
            Is::Note,
            "KUNAI_PACKS is auto, and KUNAI_BLOCK_URL is the store itself: every small block is an object of its own, which makes large publishes slow. Once the CDN asks this server for what the store does not have (docs/self-hosting.md, \"The CDN rule\"), set it to on",
        );
    }
    if let Some(p) = &cfg.plans {
        f.result("KUNAI_PLANS", crate::plans::Plans::load(Some(p)), |v| format!("{p}: {} plans, the default is {:?}", v.plans.len(), v.default));
    }
    if let Some(p) = &cfg.official {
        f.result("KUNAI_OFFICIAL", crate::official::Officials::load(Some(p)), |_| p.clone());
    }
    if cfg.trusted_proxies.is_some() || cfg.trust_cloudflare || cfg.client_ip_header.is_some() {
        f.result("KUNAI_TRUSTED_PROXIES", crate::guard::Proxies::new(cfg), |_| "understood".into());
    } else {
        f.say(
            if here { Is::Ok } else { Is::Note },
            "KUNAI_TRUSTED_PROXIES is not set: a client's address is that of its connection. Behind a proxy or a CDN all clients then share one set of limits",
        );
    }
    match (&cfg.cf_zone, &cfg.cf_token) {
        (Some(_), None) => f.say(Is::Wrong, "KUNAI_CF_TOKEN is not set, and KUNAI_CF_ZONE is: nothing would be purged"),
        (None, Some(_)) => f.say(Is::Wrong, "KUNAI_CF_ZONE is not set, and KUNAI_CF_TOKEN is: nothing would be purged"),
        (Some(_), Some(_)) => f.say(Is::Ok, "Cloudflare is purged (KUNAI_CF_ZONE, KUNAI_CF_TOKEN)"),
        (None, None) if cfg.purge_hook.is_none() && !here => {
            f.say(Is::Note, "no CDN is purged (KUNAI_CF_ZONE or KUNAI_PURGE_HOOK): with one in front, removed content stays in its cache")
        }
        (None, None) => {}
    }
    for (name, v) in [("KUNAI_PURGE_HOOK", &cfg.purge_hook), ("KUNAI_KUBO_API", &cfg.kubo_api)] {
        if let Some(u) = v.as_ref().filter(|u| !is_http(u)) {
            f.say(Is::Wrong, format!("{name}: {u:?} is not an address like http://127.0.0.1:5001"));
        }
    }
    match &cfg.operator_bind {
        None => f.say(Is::Note, "KUNAI_OPERATOR_BIND is not set: there are no metrics, and nobody sees health in detail"),
        Some(a) if a.parse::<std::net::SocketAddr>().is_ok_and(|a| a.ip().is_unspecified()) => f.say(
            Is::Note,
            format!("KUNAI_OPERATOR_BIND is {a}, every address of this machine, and asks for no password: only a firewall or a container keeps it private"),
        ),
        Some(_) => {}
    }
    if cfg.contact_email.is_none() && !here {
        f.say(Is::Note, "KUNAI_CONTACT_EMAIL is not set: the About page tells nobody whom to write to");
    }
    if cfg.stats {
        f.say(Is::Note, "KUNAI_STATS is on: anyone can read the counters at /api/v1/stats");
    }

    // With a zero in any of these nothing works, or nothing ever ends.
    let at_least_one: [(&str, u64); 15] = [
        ("KUNAI_MAX_CONNECTIONS", cfg.max_connections as u64),
        ("KUNAI_MAX_CONNECTIONS_PER_IP", cfg.max_connections_per_ip.unwrap_or(1) as u64),
        ("KUNAI_HEADER_TIMEOUT_SECS", cfg.header_timeout_secs),
        ("KUNAI_REQUEST_TIMEOUT_SECS", cfg.request_timeout_secs),
        ("KUNAI_BODY_BUFFER_MIB", cfg.body_buffer_mib as u64),
        ("KUNAI_UPLOAD_BUFFER_MIB", cfg.upload_buffer_mib as u64),
        ("KUNAI_MAX_STREAMS", cfg.max_streams as u64),
        ("KUNAI_STREAM_IDLE_SECS", cfg.stream_idle_secs),
        ("KUNAI_STREAM_TIMEOUT_SECS", cfg.stream_timeout_secs),
        ("KUNAI_MAX_BATCH_VERSIONS", cfg.max_batch_versions as u64),
        ("KUNAI_MAX_VERSIONS", cfg.max_versions),
        ("KUNAI_STAMP_PAUSE_SECS", cfg.stamp_pause_secs),
        ("KUNAI_REPUBLISH_CONCURRENCY", cfg.republish_concurrency as u64),
        ("KUNAI_REPUBLISH_PUT_TIMEOUT_SECS", cfg.republish_put_timeout_secs),
        ("KUNAI_KUBO_WRITE_TIMEOUT_SECS", cfg.kubo_write_timeout_secs),
    ];
    for (name, _) in at_least_one.iter().filter(|(_, v)| *v == 0) {
        f.say(Is::Wrong, format!("{name} is 0: it must be at least 1"));
    }
    let rates: [(&str, f64); 18] = [
        ("KUNAI_RATE_IP_BURST", cfg.rate_ip_burst),
        ("KUNAI_RATE_IP_PER_MIN", cfg.rate_ip_per_min),
        ("KUNAI_RATE_IP_NEW_KEYCHAINS_PER_DAY", cfg.rate_ip_new_keychains_per_day),
        ("KUNAI_RATE_REPORTS_PER_HOUR", cfg.rate_reports_per_hour),
        ("KUNAI_RATE_IP_STAMPS_PER_HOUR", cfg.rate_ip_stamps_per_hour),
        ("KUNAI_RATE_PIN_STAMPS_PER_HOUR", cfg.rate_pin_stamps_per_hour),
        ("KUNAI_RATE_LINK_BURST", cfg.rate_link_burst),
        ("KUNAI_RATE_LINK_PER_MIN", cfg.rate_link_per_min),
        ("KUNAI_RATE_LINK_MISS_BURST", cfg.rate_link_miss_burst),
        ("KUNAI_RATE_LINK_MISS_PER_MIN", cfg.rate_link_miss_per_min),
        ("KUNAI_RATE_IP_BYTES_BURST", cfg.rate_ip_bytes_burst),
        ("KUNAI_RATE_IP_BYTES_PER_MIN", cfg.rate_ip_bytes_per_min),
        ("KUNAI_RATE_PIN_BYTES_BURST", cfg.rate_pin_bytes_burst),
        ("KUNAI_RATE_PIN_BYTES_PER_MIN", cfg.rate_pin_bytes_per_min),
        ("KUNAI_RATE_PIN_BURST", cfg.rate_pin_burst),
        ("KUNAI_RATE_PIN_PER_MIN", cfg.rate_pin_per_min),
        ("KUNAI_RATE_IP_UPLOAD_BURST", cfg.rate_ip_upload_burst),
        ("KUNAI_RATE_IP_UPLOAD_PER_HOUR", cfg.rate_ip_upload_per_hour),
    ];
    for (name, v) in rates.iter().filter(|(_, v)| !(*v >= 0.0 && v.is_finite())) {
        f.say(Is::Wrong, format!("{name} is {v}: it must be a number that is not below 0"));
    }
    if let Err(e) = crate::stamps::Stamping::new(cfg) {
        f.say(Is::Wrong, format!("{e:#}"));
    }
    if !(0.0..=100.0).contains(&cfg.disk_high_water_pct) {
        f.say(Is::Wrong, format!("KUNAI_DISK_HIGH_WATER_PCT is {}: it is a percentage", cfg.disk_high_water_pct));
    }
    f.0
}

/// Refuse to start with a wrong setting: all of them are named at once.
pub fn or_stop(cfg: &Config) -> Result<()> {
    let wrong: Vec<String> = settings(cfg).into_iter().filter(|f| f.is == Is::Wrong).map(|f| f.what).collect();
    if !wrong.is_empty() {
        bail!("{} (kunai-server check looks at all of it)", wrong.join("; "));
    }
    Ok(())
}

async fn in_time<T>(f: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(PATIENCE, f).await.unwrap_or_else(|_| Err(anyhow::anyhow!("no answer within {} s", PATIENCE.as_secs())))
}

/// Everything: `settings`, the addresses, the data, the store and Kubo.
pub async fn all(cfg: &Config) -> Vec<Finding> {
    let mut f = Found(settings(cfg));
    let wrote = (|| {
        std::fs::create_dir_all(&cfg.data)?;
        let probe = std::path::Path::new(&cfg.data).join(".check");
        std::fs::write(&probe, "x")?;
        std::fs::remove_file(&probe)?;
        anyhow::Ok(())
    })();
    let data = f.result("KUNAI_DATA", wrote, |_| format!("{} can be written", cfg.data)).is_some();
    let running = data && matches!(crate::state::serving(&cfg.data), Ok(None));
    if running {
        f.say(Is::Ok, "a kunai-server is running on this data: its addresses are not tried");
    }
    for (name, at) in [("KUNAI_BIND", Some(&cfg.bind)), ("KUNAI_OPERATOR_BIND", cfg.operator_bind.as_ref())] {
        if let Some(at) = at.filter(|_| !running) {
            f.result(name, tokio::net::TcpListener::bind(at).await.map_err(|e| anyhow::anyhow!("cannot listen on {at}: {e}")), |_| at.clone());
        }
    }
    if !data {
        return f.0;
    }
    if let Some(used) = crate::limits::disk_used_pct(&cfg.data) {
        let full = used > cfg.disk_high_water_pct;
        let what = format!("the disk of KUNAI_DATA is {used:.0}% full; new pins are refused above {}%", cfg.disk_high_water_pct);
        f.say(if full { Is::Wrong } else { Is::Ok }, what);
    }

    let path = std::path::Path::new(&cfg.data).join("kunai.db");
    if path.exists() {
        let newest = crate::db::SCHEMA_VERSION;
        f.result("the index", crate::db::version_of(&path), |v| match *v < newest {
            true => format!("version {v}; the server brings it to version {newest} when it starts. Back it up first"),
            false => format!("version {v}"),
        });
    } else {
        f.say(Is::Ok, "the index: none yet, the server makes one");
    }
    if matches!(cfg.blockstore.as_str(), "local") || cfg.blockstore == "s3" && cfg.s3_bucket.is_some() {
        let store = in_time(async {
            let s = Store::open(cfg)?;
            let v = s.layout().await?;
            s.probe().await?;
            Ok(v)
        });
        let name = format!("the block store ({})", cfg.blockstore);
        let store = store.await;
        let named = path.exists()
            && rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .and_then(|c| c.query_row("SELECT EXISTS (SELECT 1 FROM held)", [], |r| r.get::<_, bool>(0)))
                .unwrap_or(false);
        if named && matches!(store, Ok(0)) {
            f.say(Is::Wrong, format!("{name} is empty, and the index names blocks in it. Is its disk mounted, or its bucket the right one?"));
        }
        f.result(&name, store, |v| match *v {
            0 => "empty; can be written, read and deleted from".into(),
            v => format!("layout {v}; can be written, read and deleted from"),
        });
    }
    match &cfg.kubo_api {
        None => f.say(Is::Note, "KUNAI_KUBO_API is not set: pins are stored and served, and the IPFS network does not hear of them"),
        Some(u) if is_http(u) => {
            f.result("KUNAI_KUBO_API", in_time(crate::kubo::Kubo::new(u, cfg.kubo_offline).version()).await, |v| format!("{u} is Kubo {v}"));
        }
        Some(_) => {}
    }
    f.0
}

pub async fn command(cfg: Config) -> Result<()> {
    let found = all(&cfg).await;
    for f in &found {
        let word = match f.is {
            Is::Ok => "ok  ",
            Is::Note => "note",
            Is::Wrong => "FAIL",
        };
        println!("{word}  {}", f.what);
    }
    match found.iter().filter(|f| f.is == Is::Wrong).count() {
        0 => Ok(()),
        n => bail!("not ready to serve: {n} thing(s) are wrong"),
    }
}
