use clap::Args;

/// Server configuration. Every option can also be set by environment variable.
#[derive(Args, Clone, Debug)]
pub struct Config {
    /// Address to listen on.
    #[arg(long, env = "KUNAI_BIND", default_value = "127.0.0.1:8080")]
    pub bind: String,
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
    #[arg(long, env = "KUNAI_S3_BUCKET")]
    pub s3_bucket: Option<String>,
    #[arg(long, env = "KUNAI_S3_ENDPOINT")]
    pub s3_endpoint: Option<String>,
    /// Kubo RPC URL. Without it, kunai stores blocks but does not pin them
    /// on IPFS or publish IPNS records.
    #[arg(long, env = "KUNAI_KUBO_API")]
    pub kubo_api: Option<String>,
    /// Pass allow-offline when publishing IPNS records (Kubo run with --offline).
    #[arg(long, env = "KUNAI_KUBO_OFFLINE", default_value_t = false)]
    pub kubo_offline: bool,
    /// Seconds between IPNS re-puts. DHT nodes drop records after 48 hours.
    #[arg(long, env = "KUNAI_REPUBLISH_SECS", default_value_t = 43_200)]
    pub republish_secs: u64,
    /// Take the client IP from CF-Connecting-IP. Only safe when the origin
    /// accepts connections from Cloudflare alone.
    #[arg(long, env = "KUNAI_TRUST_CLOUDFLARE", default_value_t = false)]
    pub trust_cloudflare: bool,
    /// Cloudflare zone and API token, to purge cached URLs on publish, unpin and denylist.
    #[arg(long, env = "KUNAI_CF_ZONE")]
    pub cf_zone: Option<String>,
    #[arg(long, env = "KUNAI_CF_TOKEN", hide_env_values = true)]
    pub cf_token: Option<String>,
    /// Writes allowed per IP: burst size, and tokens refilled per minute.
    #[arg(long, env = "KUNAI_RATE_IP_BURST", default_value_t = 30.0)]
    pub rate_ip_burst: f64,
    #[arg(long, env = "KUNAI_RATE_IP_PER_MIN", default_value_t = 30.0)]
    pub rate_ip_per_min: f64,
    /// Writes allowed per pin key.
    #[arg(long, env = "KUNAI_RATE_PIN_BURST", default_value_t = 20.0)]
    pub rate_pin_burst: f64,
    #[arg(long, env = "KUNAI_RATE_PIN_PER_MIN", default_value_t = 12.0)]
    pub rate_pin_per_min: f64,
    /// Highest version number a pin may reach.
    #[arg(long, env = "KUNAI_MAX_VERSIONS", default_value_t = 10_000)]
    pub max_versions: u64,
}

impl Config {
    pub fn for_tests(data: &str, kubo: Option<String>) -> Self {
        Config {
            bind: "127.0.0.1:0".into(),
            public_url: "http://localhost".into(),
            data: data.into(),
            blockstore: "local".into(),
            s3_bucket: None,
            s3_endpoint: None,
            kubo_offline: true,
            kubo_api: kubo,
            republish_secs: 43_200,
            trust_cloudflare: false,
            cf_zone: None,
            cf_token: None,
            rate_ip_burst: 1000.0,
            rate_ip_per_min: 1000.0,
            rate_pin_burst: 1000.0,
            rate_pin_per_min: 1000.0,
            max_versions: 10_000,
        }
    }
}
