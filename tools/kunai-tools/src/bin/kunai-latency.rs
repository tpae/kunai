//! Time many requests for a repository page or a directory listing, one
//! after another over a kept-alive connection, and print percentiles.
//!
//! For a share link the server answers: the HTML page, or the JSON of
//! `/ls/<path>`. At a pin's own address the server can read nothing, so the
//! page and listings are worked out by its owner's client, as the browser
//! does: the IPNS record, the head, the version and each directory block on
//! the path, every one verified and decrypted here. Each sample starts from
//! nothing.

use anyhow::{Context, Result, bail};
use clap::Parser;
use kunai_cli::Instance;
use kunai_core::access::Access;
use kunai_core::cids::Cid;
use kunai_core::fetch::{self, Source};
use kunai_core::links::{self, Target};
use kunai_core::tree::{self, Kind};
use std::cell::Cell;
use std::time::{Duration, Instant};

#[derive(Parser)]
struct Args {
    /// A share link, or the address of a pin that this machine's seed made.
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
    let base = link.base.clone().context("the link names no instance")?;
    let inst = Instance::new(&base);
    let http = reqwest::blocking::Client::new();
    let requests = Cell::new(0);
    let get = |path: &str, accept: &str| -> Result<usize> {
        requests.set(requests.get() + 1);
        let r = http.get(format!("{base}{path}")).header("Accept", accept).send()?.error_for_status()?;
        Ok(r.bytes()?.len())
    };
    let shared = match &link.target {
        Target::Share(t, None) => Some(format!("/s/{}", t.text())),
        _ => None,
    };
    let own = match &link.target {
        Target::Latest(pin) => {
            let seed = kunai_cli::load_seed(false)?;
            Some((*pin, Access::Owner { index: kunai_cli::index_of(&seed, pin)?, seed }))
        }
        _ => None,
    };
    // Entries of a directory of an own pin, verified and decrypted.
    let owner = |path: &str| -> Result<usize> {
        let (pin, access) = own.as_ref().context("give a share link or a pin's own address")?;
        let src = Counted(&inst, &requests);
        let (_, _, v) = fetch::latest(&src, pin, kunai_cli::now())?;
        let mut f = |c: &Cid| src.block(c);
        let at = access.find(&mut f, &v, path)?.with_context(|| format!("no {path}"))?;
        if at.child.entry.kind != Kind::Dir {
            bail!("{path} is not a directory");
        }
        let node = tree::load_node(&mut f, &at.child.cid, &at.child.key)?;
        Ok(tree::list_dir(&mut f, &node)?.len())
    };
    let one = || -> Result<usize> {
        match (a.what.as_str(), &shared) {
            ("page", Some(l)) => get(l, "text/html"),
            ("page", None) => {
                let (pin, _) = own.as_ref().context("give a share link or a pin's own address")?;
                // The same empty page for every pin, with 403.
                requests.set(requests.get() + 1);
                http.get(format!("{base}/p/{pin}")).header("Accept", "text/html").send()?.bytes()?;
                owner("")
            }
            ("listing", Some(l)) => get(&format!("{l}/ls/{}", links::encode_path(&a.path)), "application/json"),
            ("listing", None) => owner(&a.path),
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
