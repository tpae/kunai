//! Time many requests for a repository page or a directory listing, one
//! after another over a kept-alive connection, and print percentiles.
//!
//! For a public pin the server answers: the HTML page, or the JSON of
//! `/ls/<path>`. A private pin the server cannot read, so its page and
//! listings are worked out by the client, as the browser does: the IPNS
//! record, the head, the version and each directory block on the path,
//! every one verified and decrypted here. Each sample starts from nothing.

use anyhow::{Context, Result, bail};
use clap::Parser;
use kunai_cli::Instance;
use kunai_core::cids::Cid;
use kunai_core::fetch::{self, Source};
use kunai_core::links::{self, Target};
use kunai_core::tree::{self, Access, Kind};
use kunai_core::verify;
use std::cell::Cell;
use std::time::{Duration, Instant};

#[derive(Parser)]
struct Args {
    /// The pin's link, with its key for a private pin.
    #[arg(long)]
    link: String,
    /// Directory to list, for `--what listing`.
    #[arg(long, default_value = "")]
    path: String,
    /// `page` or `listing`.
    #[arg(long)]
    what: String,
    #[arg(short, default_value_t = 200)]
    n: usize,
}

struct Counted<'a>(&'a Instance, &'a Cell<usize>);

impl Source for Counted<'_> {
    fn ipns(&self, pin: &kunai_core::pinid::PinId) -> kunai_core::Result<Vec<u8>> {
        self.1.set(self.1.get() + 1);
        self.0.ipns(pin)
    }
    fn block(&self, cid: &Cid) -> kunai_core::Result<Vec<u8>> {
        self.1.set(self.1.get() + 1);
        self.0.block(cid)
    }
}

fn main() -> Result<()> {
    let a = Args::parse();
    let link = links::parse(&a.link)?;
    let Target::Latest(pin) = &link.target else { bail!("give a pin's latest link") };
    let base = link.base.clone().context("the link names no instance")?;
    let inst = Instance::new(&base);
    let http = reqwest::blocking::Client::new();
    let requests = Cell::new(0);
    let get = |path: &str, accept: &str| -> Result<usize> {
        requests.set(requests.get() + 1);
        let r = http.get(format!("{base}{path}")).header("Accept", accept).send()?.error_for_status()?;
        Ok(r.bytes()?.len())
    };
    // Entries of a directory of a private pin, verified and decrypted.
    let private = |path: &str, key: &[u8; 32]| -> Result<usize> {
        let src = Counted(&inst, &requests);
        let (_, head, v) = fetch::latest(&src, pin, kunai_cli::now())?;
        let keys = |e: u64| verify::unwrap_content_key(&head, key, e);
        let access = Access::Private { pin: *pin.public(), keys: &keys };
        let root = v.tree.context("not a repository")?;
        let mut f = |c: &Cid| src.block(c);
        let mut node = tree::load_node(&access, &mut f, &root, v.enc.as_ref().map(|e| e.epoch))?;
        for s in tree::segments(path)? {
            let c = tree::lookup(&access, &mut f, &node, s)?.with_context(|| format!("{path}: no {s}"))?;
            if c.entry.kind != Kind::Dir {
                bail!("{path} is not a directory");
            }
            node = tree::load_node(&access, &mut f, &c.cid, c.entry.epoch)?;
        }
        Ok(tree::list_dir(&access, &mut f, &node)?.len())
    };
    let one = || -> Result<usize> {
        match (a.what.as_str(), &link.key) {
            ("page", None) => get(&format!("/p/{pin}"), "text/html"),
            ("page", Some(k)) => {
                get(&format!("/p/{pin}"), "text/html")?;
                private("", k)
            }
            ("listing", None) => get(&format!("/p/{pin}/ls/{}", links::encode_path(&a.path)), "application/json"),
            ("listing", Some(k)) => private(&a.path, k),
            (w, _) => bail!("--what {w}: page or listing"),
        }
    };
    // The first answers warm connections and caches; they are not counted.
    for _ in 0..5 {
        one()?;
    }
    requests.set(0);
    let mut t: Vec<Duration> = Vec::with_capacity(a.n);
    for _ in 0..a.n {
        let s = Instant::now();
        one()?;
        t.push(s.elapsed());
    }
    t.sort();
    let ms = |p: f64| t[((t.len() as f64 * p).ceil() as usize).clamp(1, t.len()) - 1].as_secs_f64() * 1000.0;
    println!(
        "{}",
        serde_json::json!({
            "samples": a.n, "p50_ms": ms(0.5), "p95_ms": ms(0.95), "min_ms": ms(0.0), "max_ms": ms(1.0),
            "requests_each": requests.get() as f64 / a.n as f64,
        })
    );
    Ok(())
}
