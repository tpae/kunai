//! Publish many small pins for the measurements of docs/performance.md:
//!
//!   cargo run --release -p kunai-cli --example many-pins -- <instance> <first> <count>
//!   cargo run --release -p kunai-cli --example many-pins -- <instance> touch <count of pins> <how many>
//!
//! Each is a real pin, signed and encrypted. The list of pins is not
//! written: `kunai pins --rebuild` finds them. `touch` publishes a new
//! version of pins spread over all numbers and writes the list once.

use anyhow::{Result, bail};
use kunai_cli::{Instance, account, now, par};
use kunai_core::build::{Draft, prepare_publish};
use kunai_core::lang::meta_for;

const WORDS: [&str; 24] = [
    "atlas", "budget", "cedar", "deploy", "ember", "fjord", "garden", "harbor", "invoice", "juniper", "kernel", "ledger", "meadow", "notes",
    "orbit", "parser", "quartz", "report", "schema", "tides", "update", "vector", "window", "yarrow",
];
const KINDS: [(&str, &str); 5] = [("md", "markdown"), ("rs", "rust"), ("csv", "csv"), ("html", "html"), ("txt", "text")];

fn title(i: u64) -> (String, &'static str) {
    let (a, b) = (WORDS[(i % 24) as usize], WORDS[(i / 24 % 24) as usize]);
    let (ext, lang) = KINDS[(i % 5) as usize];
    (format!("{a}-{b}-{i:05}.{ext}"), lang)
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let seed = kunai_cli::load_seed(true)?;
    let inst = Instance::new(&args[0]);
    let one = |i: &u64, again: bool| -> Result<()> {
        let (name, lang) = title(*i);
        let text = format!("pin {i} of a measurement, {}\n", now());
        let meta = meta_for(lang, Some(name));
        let prev = if again { Some(kunai_cli::owned_state(&inst, &seed, &seed.pin_key(*i).pin_id())?.1) } else { None };
        let p = prepare_publish(&seed, *i, prev.as_ref(), &Draft { text: text.as_bytes(), meta, findings: vec![] }, now())?;
        match inst.publish(&p) {
            Ok(_) => Ok(()),
            Err(_) => bail!("pin {i} was not published"),
        }
    };
    let numbers: Vec<u64> = if args[1] == "touch" {
        let (all, n): (u64, u64) = (args[2].parse()?, args[3].parse()?);
        (0..n).map(|k| (k * 7919 + 13) % all).collect()
    } else {
        let (first, n): (u64, u64) = (args[1].parse()?, args[2].parse()?);
        (first..first + n).collect()
    };
    let again = args[1] == "touch";
    for some in numbers.chunks(256) {
        par::map(some, |i| one(i, again)).into_iter().collect::<Result<Vec<()>>>()?;
    }
    if again {
        for i in &numbers {
            account::note(&inst.base, &seed, *i)?;
        }
        if let (_, Some(e)) = account::sync(&inst, &seed, account::Look::Never)? {
            return Err(e);
        }
    }
    println!("{} pins", numbers.len());
    Ok(())
}
