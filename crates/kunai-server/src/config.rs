use clap::Args;

/// The documented install command: README.md says the same, and
/// scripts/install-test.sh runs it.
pub const INSTALL_COMMAND: &str = "curl -fsSL https://raw.githubusercontent.com/tpae/kunai/HEAD/scripts/install.sh | sh";

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogFormat {
    Text,
    Json,
}

/// Server configuration. Every option can also be set by environment variable.
#[derive(Args, Clone, Debug)]
pub struct Config {
    /// Address to listen on.
    #[arg(long, env = "KUNAI_BIND", default_value = "127.0.0.1:8080")]
    pub bind: String,
    /// Address for the operator alone, such as 127.0.0.1:8090: the detail of
    /// /healthz, and /metrics. It asks for no password, so keep it off the internet.
    #[arg(long, env = "KUNAI_OPERATOR_BIND")]
    pub operator_bind: Option<String>,
    /// How the log is written: `text`, or `json` with one object a line.
    #[arg(long, env = "KUNAI_LOG_FORMAT", value_enum, default_value_t = LogFormat::Text)]
    pub log_format: LogFormat,
    /// Public base URL used in links and headers, without a trailing slash.
    #[arg(long, env = "KUNAI_PUBLIC_URL", default_value = "http://localhost:8080")]
    pub public_url: String,
    /// Directory for the index database and the local block store.
    #[arg(long, env = "KUNAI_DATA", default_value = "./data")]
    pub data: String,
    /// Block store: `local` (files under <data>/store) or `s3` (R2 or any
    /// S3-compatible store, configured with the standard AWS_* variables plus
    /// KUNAI_S3_BUCKET and KUNAI_S3_ENDPOINT).
    #[arg(long, env = "KUNAI_BLOCKSTORE", default_value = "local")]
    pub blockstore: String,
    /// Wait until the disk has each block (local store). Off, a power cut can
    /// leave blocks empty that the index names.
    #[arg(long, env = "KUNAI_STORE_FSYNC", default_value_t = true, action = clap::ArgAction::Set)]
    pub store_fsync: bool,
    /// Whether small blocks that arrive together are written as one object:
    /// `on`, `off`, or `auto`: with `s3`, unless clients read from the store
    /// itself (KUNAI_BLOCK_URL), whose address then needs the CDN rule for
    /// packs. Packs that are there are read in any case.
    #[arg(long, env = "KUNAI_PACKS", default_value = "auto", value_parser = ["auto", "on", "off"])]
    pub packs: String,
    #[arg(long, env = "KUNAI_S3_BUCKET")]
    pub s3_bucket: Option<String>,
    #[arg(long, env = "KUNAI_S3_ENDPOINT")]
    pub s3_endpoint: Option<String>,
    /// How long one read or write of a block may take with `s3`, retries
    /// included. After a few that failed in a row, requests that need the
    /// store are refused at once until it answers again.
    #[arg(long, env = "KUNAI_STORE_TIMEOUT_SECS", default_value_t = 10, value_parser = clap::value_parser!(u64).range(1..=600))]
    pub store_timeout_secs: u64,
    /// Seconds between two runs of the canary, which publishes a small pin,
    /// reads it through a share link and from the block address, re-keys and
    /// unpins it, and says in the metrics and the operator's /healthz whether each
    /// step worked. 0: off.
    #[arg(long, env = "KUNAI_CANARY_SECS", default_value_t = 0)]
    pub canary_secs: u64,
    /// How many blocks of the index are compared with the store each time, a
    /// tenth as many signed records, and one block in 20 read whole. The next
    /// time goes on where this one ended. 0: none.
    #[arg(long, env = "KUNAI_SAMPLE_BLOCKS", default_value_t = 1000)]
    pub sample_blocks: usize,
    /// Seconds between two of these.
    #[arg(long, env = "KUNAI_SAMPLE_SECS", default_value_t = 3600)]
    pub sample_secs: u64,
    /// Ask for proof of work before a pin without an account is taken: SHA-256
    /// with this many leading zero bits, once an hour for each pin. Each bit
    /// doubles it. 18 is about a second on a phone, 20 three to five. 0: off.
    #[arg(long, env = "KUNAI_WORK_BITS", default_value_t = 0, value_parser = clap::value_parser!(u32).range(0..=26))]
    pub work_bits: u32,
    /// The public address blocks are read from, as an IPFS gateway would
    /// serve them: `<address>/ipfs/<cid>`. A public address of the block
    /// store, with a CDN in front. Unset: this server (KUNAI_PUBLIC_URL).
    #[arg(long, env = "KUNAI_BLOCK_URL")]
    pub block_url: Option<String>,
    /// Files and folders larger than this are not read out through a share
    /// link's own address: it answers with the `kunai get` command instead.
    #[arg(long, env = "KUNAI_LINK_MAX_BYTES", default_value_t = 1 << 30)]
    pub link_max_bytes: u64,
    /// Called after blocks were deleted, to purge a CDN: `POST` with
    /// `{"urls": [...]}`, up to 1000 at a time.
    #[arg(long, env = "KUNAI_PURGE_HOOK", hide_env_values = true)]
    pub purge_hook: Option<String>,
    /// Seconds that requests under way get to finish when the server is told
    /// to stop.
    #[arg(long, env = "KUNAI_SHUTDOWN_SECS", default_value_t = 25)]
    pub shutdown_secs: u64,
    /// Kubo RPC URL. Without it, kunai stores blocks but does not pin them
    /// on IPFS or publish IPNS records.
    #[arg(long, env = "KUNAI_KUBO_API")]
    pub kubo_api: Option<String>,
    /// Pass allow-offline when publishing IPNS records (Kubo run with --offline).
    #[arg(long, env = "KUNAI_KUBO_OFFLINE", default_value_t = false)]
    pub kubo_offline: bool,
    /// Seconds one call to Kubo may take before it is given up and tried
    /// again, with more time. Nothing a client asks for waits on Kubo.
    #[arg(long, env = "KUNAI_KUBO_WRITE_TIMEOUT_SECS", default_value_t = 15)]
    pub kubo_write_timeout_secs: u64,
    /// Seconds between IPNS re-puts. DHT nodes drop records after 48 hours.
    #[arg(long, env = "KUNAI_REPUBLISH_SECS", default_value_t = 43_200)]
    pub republish_secs: u64,
    /// IPNS puts in flight at once during a republish cycle. A DHT put can
    /// take tens of seconds, so this sets how many pins one cycle covers.
    #[arg(long, env = "KUNAI_REPUBLISH_CONCURRENCY", default_value_t = 32)]
    pub republish_concurrency: usize,
    /// Give up on one IPNS put after this many seconds (it is retried next cycle).
    #[arg(long, env = "KUNAI_REPUBLISH_PUT_TIMEOUT_SECS", default_value_t = 120)]
    pub republish_put_timeout_secs: u64,
    /// Warn when a republish cycle takes longer than this: half of the
    /// 48-hour DHT record expiry by default, leaving room for one retry.
    #[arg(long, env = "KUNAI_REPUBLISH_WARN_SECS", default_value_t = 86_400)]
    pub republish_warn_secs: u64,
    /// The proxies in front of kunai, whose word about a client's address is
    /// believed: addresses and ranges, with commas between them, or the word
    /// `cloudflare` for Cloudflare's own. Unset: nobody is believed, and a
    /// request counts against the address that opened the connection.
    #[arg(long, env = "KUNAI_TRUSTED_PROXIES")]
    pub trusted_proxies: Option<String>,
    /// The same as `cloudflare` in KUNAI_TRUSTED_PROXIES.
    #[arg(long, env = "KUNAI_TRUST_CLOUDFLARE", default_value_t = false)]
    pub trust_cloudflare: bool,
    /// The header in which a trusted proxy names the client: one that the
    /// proxy overwrites, such as X-Real-IP, or X-Forwarded-For, to which each
    /// proxy adds. Unset: CF-Connecting-IP from Cloudflare, if that is the only
    /// proxy, and X-Forwarded-For from others.
    #[arg(long, env = "KUNAI_CLIENT_IP_HEADER")]
    pub client_ip_header: Option<String>,
    /// Seconds a client may take to send a request's headers.
    #[arg(long, env = "KUNAI_HEADER_TIMEOUT_SECS", default_value_t = 15)]
    pub header_timeout_secs: u64,
    /// Seconds a request may take in total, body included.
    #[arg(long, env = "KUNAI_REQUEST_TIMEOUT_SECS", default_value_t = 60)]
    pub request_timeout_secs: u64,
    /// Open connections accepted at once; more are closed on accept.
    #[arg(long, env = "KUNAI_MAX_CONNECTIONS", default_value_t = 1024)]
    pub max_connections: usize,
    /// Of these, how many one client address may hold: a quarter if unset.
    /// Trusted proxies may hold any number.
    #[arg(long, env = "KUNAI_MAX_CONNECTIONS_PER_IP")]
    pub max_connections_per_ip: Option<usize>,
    /// MiB that the bodies of all requests together may take in memory (but
    /// uploaded streams, see KUNAI_UPLOAD_BUFFER_MIB); one client address gets
    /// a quarter. More is answered with 429.
    #[arg(long, env = "KUNAI_BODY_BUFFER_MIB", default_value_t = 256)]
    pub body_buffer_mib: u32,
    /// CAR streams served or received at once; one client address gets a
    /// quarter of them. Clients that find none free fetch and send blocks
    /// in smaller requests. As many large files and folders are read out
    /// through share links at once, with the same share for one address.
    #[arg(long, env = "KUNAI_MAX_STREAMS", default_value_t = 64)]
    pub max_streams: usize,
    /// Seconds any answer, or an uploaded stream, may stand still before the
    /// connection is ended. (KUNAI_REQUEST_TIMEOUT_SECS does not apply to streams.)
    #[arg(long, env = "KUNAI_STREAM_IDLE_SECS", default_value_t = 30)]
    pub stream_idle_secs: u64,
    /// Seconds an uploaded CAR stream may take in all.
    #[arg(long, env = "KUNAI_STREAM_TIMEOUT_SECS", default_value_t = 1800)]
    pub stream_timeout_secs: u64,
    /// MiB of blocks that all uploaded streams together may hold while they
    /// gather enough of them to store.
    #[arg(long, env = "KUNAI_UPLOAD_BUFFER_MIB", default_value_t = 192)]
    pub upload_buffer_mib: u32,
    /// Versions one batch publish may commit.
    #[arg(long, env = "KUNAI_MAX_BATCH_VERSIONS", default_value_t = 1000)]
    pub max_batch_versions: usize,
    /// Cloudflare zone and API token, to purge cached URLs on publish, unpin and denylist.
    #[arg(long, env = "KUNAI_CF_ZONE")]
    pub cf_zone: Option<String>,
    #[arg(long, env = "KUNAI_CF_TOKEN", hide_env_values = true)]
    pub cf_token: Option<String>,
    /// Cloudflare API base URL (tests point it at a fake).
    #[arg(long, env = "KUNAI_CF_API", default_value = "https://api.cloudflare.com", hide = true)]
    pub cf_api: String,
    /// Writes allowed per IP: burst size, and tokens refilled per minute.
    #[arg(long, env = "KUNAI_RATE_IP_BURST", default_value_t = 60.0)]
    pub rate_ip_burst: f64,
    #[arg(long, env = "KUNAI_RATE_IP_PER_MIN", default_value_t = 60.0)]
    pub rate_ip_per_min: f64,
    /// Passkey keychains one address may create in a day.
    #[arg(long, env = "KUNAI_RATE_IP_NEW_KEYCHAINS_PER_DAY", default_value_t = 50.0)]
    pub rate_ip_new_keychains_per_day: f64,
    /// Reports of share links per hour from one address.
    #[arg(long, env = "KUNAI_RATE_REPORTS_PER_HOUR", default_value_t = 10.0)]
    pub rate_reports_per_hour: f64,
    /// Requests to share links per address: burst, and refill per minute.
    #[arg(long, env = "KUNAI_RATE_LINK_BURST", default_value_t = 300.0)]
    pub rate_link_burst: f64,
    #[arg(long, env = "KUNAI_RATE_LINK_PER_MIN", default_value_t = 300.0)]
    pub rate_link_per_min: f64,
    /// Lookups of links that do not exist, per address. While an address has
    /// used them up, every link answers it with 429.
    #[arg(long, env = "KUNAI_RATE_LINK_MISS_BURST", default_value_t = 30.0)]
    pub rate_link_miss_burst: f64,
    #[arg(long, env = "KUNAI_RATE_LINK_MISS_PER_MIN", default_value_t = 10.0)]
    pub rate_link_miss_per_min: f64,
    /// Seconds between two sweeps that delete ended share links nobody asked
    /// for since. (A request for an ended link deletes it at once.)
    #[arg(long, env = "KUNAI_GRANT_SWEEP_SECS", default_value_t = 60)]
    pub grant_sweep_secs: u64,
    /// Seconds a request may wait for the next version of what a share link
    /// shows; one that asks for more gets this. Shorter than the time after
    /// which a proxy in front gives up (60 with nginx, 100 with Cloudflare).
    /// 0: none waits.
    #[arg(long, env = "KUNAI_WAIT_MAX", default_value_t = 50, value_parser = clap::value_parser!(u64).range(0..=3600))]
    pub wait_max: u64,
    /// Requests that may wait at once for one link, and from one address.
    /// More are answered with 429.
    #[arg(long, env = "KUNAI_WAITS_PER_LINK", default_value_t = 64)]
    pub waits_per_link: usize,
    #[arg(long, env = "KUNAI_WAITS_PER_IP", default_value_t = 64)]
    pub waits_per_ip: usize,
    /// The same for all together: half of KUNAI_MAX_CONNECTIONS if unset, as
    /// each keeps a connection.
    #[arg(long, env = "KUNAI_WAITS")]
    pub waits: Option<usize>,
    /// Bytes per client address: burst, and refill per minute. Counted on
    /// every publish body, next to the write counts.
    #[arg(long, env = "KUNAI_RATE_IP_BYTES_BURST", default_value_t = 16_777_216.0)]
    pub rate_ip_bytes_burst: f64,
    #[arg(long, env = "KUNAI_RATE_IP_BYTES_PER_MIN", default_value_t = 4_194_304.0)]
    pub rate_ip_bytes_per_min: f64,
    /// Bytes per pin key: burst, and refill per minute.
    #[arg(long, env = "KUNAI_RATE_PIN_BYTES_BURST", default_value_t = 8_388_608.0)]
    pub rate_pin_bytes_burst: f64,
    #[arg(long, env = "KUNAI_RATE_PIN_BYTES_PER_MIN", default_value_t = 2_097_152.0)]
    pub rate_pin_bytes_per_min: f64,
    /// Refuse new pins while the data directory's filesystem is more than
    /// this full (percent). Existing pins can still be updated.
    #[arg(long, env = "KUNAI_DISK_HIGH_WATER_PCT", default_value_t = 90.0)]
    pub disk_high_water_pct: f64,
    /// Writes allowed per pin key.
    #[arg(long, env = "KUNAI_RATE_PIN_BURST", default_value_t = 20.0)]
    pub rate_pin_burst: f64,
    #[arg(long, env = "KUNAI_RATE_PIN_PER_MIN", default_value_t = 12.0)]
    pub rate_pin_per_min: f64,
    /// Highest version number a pin may reach.
    #[arg(long, env = "KUNAI_MAX_VERSIONS", default_value_t = 1_000_000)]
    pub max_versions: u64,
    /// Plans file (TOML, see docs/plans.md). Without it the built-in free
    /// and pro plans apply, and every pin is on free.
    #[arg(long, env = "KUNAI_PLANS")]
    pub plans: Option<String>,
    /// Seconds a staged block waits for the publish that uses it before it
    /// is deleted.
    #[arg(long, env = "KUNAI_STAGED_TTL_SECS", default_value_t = 86_400)]
    pub staged_ttl_secs: u64,
    /// Upload budget per client address for staged blocks: burst bytes and
    /// bytes regained per hour (next to each pin's plan budget).
    #[arg(long, env = "KUNAI_RATE_IP_UPLOAD_BURST", default_value_t = 2_147_483_648.0)]
    pub rate_ip_upload_burst: f64,
    #[arg(long, env = "KUNAI_RATE_IP_UPLOAD_PER_HOUR", default_value_t = 1_073_741_824.0)]
    pub rate_ip_upload_per_hour: f64,
    /// The OpenTimestamps calendars that stamp versions, with commas between
    /// them: two or more, or off. This instance asks no others, and takes no
    /// proof that names another. Unset: the public ones.
    #[arg(long, env = "KUNAI_CALENDARS", default_value = kunai_core::ots::CALENDARS)]
    pub calendars: String,
    /// Where Bitcoin block headers are read, to check a proof: explorers with
    /// the API of Esplora, with commas between them. Two have to agree.
    #[arg(long, env = "KUNAI_BITCOIN_SOURCES", default_value = kunai_core::ots::SOURCES)]
    pub bitcoin_sources: String,
    /// The RPC address of a Bitcoin node of yours, which is one more source:
    /// http://user:password@127.0.0.1:8332.
    #[arg(long, env = "KUNAI_BITCOIN_NODE", hide_env_values = true)]
    pub bitcoin_node: Option<String>,
    /// Versions that may be stamped, and proofs uploaded, in an hour: from one
    /// client address, and for one pin. All of them may come at once.
    #[arg(long, env = "KUNAI_RATE_IP_STAMPS_PER_HOUR", default_value_t = 60.0)]
    pub rate_ip_stamps_per_hour: f64,
    #[arg(long, env = "KUNAI_RATE_PIN_STAMPS_PER_HOUR", default_value_t = 12.0)]
    pub rate_pin_stamps_per_hour: f64,
    /// Seconds until the calendars are first asked again about a pending
    /// proof. Each time after that it is twice as long, up to a day.
    #[arg(long, env = "KUNAI_STAMP_PAUSE_SECS", default_value_t = 1800)]
    pub stamp_pause_secs: u64,
    /// Serve counters (requests per route, Kubo calls and their time) at
    /// /api/v1/stats, for benchmarks. Anyone who can reach the instance can
    /// read them, so leave this off on a public one.
    #[arg(long, env = "KUNAI_STATS", default_value_t = false)]
    pub stats: bool,
    /// Who to write to about this instance, shown on its About page. Unset:
    /// the page says that the operator has set none.
    #[arg(long, env = "KUNAI_CONTACT_EMAIL")]
    pub contact_email: Option<String>,
    /// The command the app shows for installing the CLI and the git helper.
    #[arg(long, env = "KUNAI_INSTALL_COMMAND", default_value = INSTALL_COMMAND)]
    pub install_command: String,
    /// The pins this instance names as its own (TOML, see
    /// docs/self-hosting.md). They carry a badge and are listed for visitors.
    #[arg(long, env = "KUNAI_OFFICIAL")]
    pub official: Option<String>,
}

impl Config {
    /// Whether to write small blocks as packs. A public address of the store
    /// itself has no packed block, so that takes the operator's word.
    pub fn packs(&self) -> bool {
        let own = self.block_url.as_deref().is_none_or(|u| u.trim_end_matches('/') == self.public_url.trim_end_matches('/'));
        match self.packs.as_str() {
            "on" => true,
            "off" => false,
            _ => self.blockstore == "s3" && own,
        }
    }

    /// Tests: this configuration with another data directory and, when the
    /// tests keep blocks in an S3 store (KUNAI_TEST_S3, see
    /// scripts/minio.sh), a bucket that belongs to it.
    pub fn at(mut self, data: &str) -> Self {
        self.data = data.into();
        if let Ok(endpoint) = std::env::var("KUNAI_TEST_S3") {
            use sha2::Digest;
            let name: String = sha2::Sha256::digest(data).iter().take(16).map(|b| format!("{b:02x}")).collect();
            let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/s3-bucket.py");
            let made = std::process::Command::new("python3").args(["-I", script, &endpoint, &name]).status();
            assert!(made.is_ok_and(|s| s.success()), "could not make a bucket at {endpoint}");
            self.blockstore = "s3".into();
            self.s3_bucket = Some(name);
            self.s3_endpoint = Some(endpoint);
        }
        self
    }

    /// Tests: with an operator's address on a port that is free now. It is
    /// bound later, so it is none of those the system gives to connections
    /// (32768 and up on Linux), which could take it in between.
    pub fn with_operator(mut self) -> Self {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        self.operator_bind = (0..12_000)
            .map(|_| NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
            .map(|n| format!("127.0.0.1:{}", 20_000 + (std::process::id().wrapping_mul(101).wrapping_add(6_000 + n)) % 12_000))
            .find(|at| std::net::TcpStream::connect(at).is_err());
        self
    }

    pub fn for_tests(data: &str, kubo: Option<String>) -> Self {
        Config {
            bind: "127.0.0.1:0".into(),
            operator_bind: None,
            log_format: LogFormat::Text,
            public_url: "http://localhost".into(),
            data: data.into(),
            blockstore: "local".into(),
            store_fsync: false,
            packs: "auto".into(),
            shutdown_secs: 5,
            s3_bucket: None,
            s3_endpoint: None,
            store_timeout_secs: 10,
            canary_secs: 0,
            sample_blocks: 0,
            sample_secs: 3600,
            work_bits: 0,
            block_url: None,
            link_max_bytes: 1 << 30,
            purge_hook: None,
            kubo_offline: true,
            kubo_write_timeout_secs: 15,
            kubo_api: kubo,
            republish_secs: 43_200,
            republish_concurrency: 32,
            republish_put_timeout_secs: 120,
            republish_warn_secs: 86_400,
            trusted_proxies: None,
            trust_cloudflare: false,
            client_ip_header: None,
            header_timeout_secs: 15,
            request_timeout_secs: 60,
            max_connections: 1024,
            max_connections_per_ip: None,
            body_buffer_mib: 256,
            max_streams: 64,
            stream_idle_secs: 30,
            stream_timeout_secs: 1800,
            upload_buffer_mib: 192,
            max_batch_versions: 1000,
            cf_zone: None,
            cf_token: None,
            cf_api: "https://api.cloudflare.com".into(),
            rate_ip_burst: 1000.0,
            rate_ip_per_min: 1000.0,
            rate_ip_new_keychains_per_day: 1e9,
            rate_reports_per_hour: 1e9,
            rate_link_burst: 1e9,
            rate_link_per_min: 1e9,
            rate_link_miss_burst: 1e9,
            rate_link_miss_per_min: 1e9,
            grant_sweep_secs: 60,
            wait_max: 50,
            waits_per_link: 64,
            waits_per_ip: 64,
            waits: None,
            rate_ip_bytes_burst: 16_777_216.0,
            rate_ip_bytes_per_min: 4_194_304.0,
            rate_pin_bytes_burst: 8_388_608.0,
            rate_pin_bytes_per_min: 2_097_152.0,
            // A developer's disk may be fuller than an instance's should be.
            disk_high_water_pct: std::env::var("KUNAI_DISK_HIGH_WATER_PCT").ok().and_then(|v| v.parse().ok()).unwrap_or(90.0),
            rate_pin_burst: 1000.0,
            rate_pin_per_min: 1000.0,
            max_versions: 1_000_000,
            plans: None,
            staged_ttl_secs: 86_400,
            rate_ip_upload_burst: 1e12,
            rate_ip_upload_per_hour: 1e12,
            calendars: "off".into(),
            bitcoin_sources: kunai_core::ots::SOURCES.into(),
            bitcoin_node: None,
            rate_ip_stamps_per_hour: 1e9,
            rate_pin_stamps_per_hour: 1e9,
            stamp_pause_secs: 1800,
            stats: false,
            contact_email: None,
            install_command: INSTALL_COMMAND.into(),
            official: None,
        }
        .at(data)
    }
}
