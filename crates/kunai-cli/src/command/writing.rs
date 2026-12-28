//! Publishing, updating and claiming.

use super::*;

/// Publish one text as a pin of its own.
#[expect(clippy::too_many_arguments, reason = "the options of one command")]
pub fn publish_text(
    instance: &str,
    json: bool,
    file: &str,
    title: Option<String>,
    lang: Option<String>,
    account: Option<bool>,
    no_compress: bool,
    life: Option<Option<u64>>,
    allow_secrets: bool,
    made: &Made,
) -> Result<()> {
    let text = read_input(file)?;
    let found = scan_text(&text);
    let lang = lang.unwrap_or_else(|| guess(&String::from_utf8_lossy(&text)).to_string());
    let seed = load_seed(true)?;
    let mut inst = Instance::new(instance).with_fresh(fresh(false));
    inst.plain |= no_compress;
    inst.with = made.with(&inst)?;
    let account = Linking::of(account);
    let p = publish_new_in(&inst, &seed, &text, meta_for(&lang, title), &found, account)?;
    let pin = kunai_core::pinid::PinId::parse(&p.pin)?;
    account::pin_changed(&inst.base, &seed, &pin);
    let link = life.map(|l| share_new(&inst, &seed, &p, l, allow_secrets)).transpose()?;
    print_published(json, &p, &inst, &seed, &p, link)
}

/// Publish one text as the next version of a pin.
#[expect(clippy::too_many_arguments, reason = "the options of one command")]
pub fn update_text(
    instance: &str,
    json: bool,
    link: &str,
    file: &str,
    title: Option<String>,
    lang: Option<String>,
    accept_rollback: bool,
    made: &Made,
) -> Result<()> {
    let text = read_input(file)?;
    let (l, inst) = parse_link(link, instance)?;
    let mut inst = inst.with_fresh(fresh(accept_rollback));
    let seed = load_seed(false)?;
    let pin = own_pin(&inst, &l)?;
    account::not_account(&seed, &pin)?;
    inst.with = made.with(&inst)?;
    let found = scan_text(&text);
    let meta = (title.is_some() || lang.is_some()).then(|| meta_for(lang.as_deref().unwrap_or_else(|| guess(&String::from_utf8_lossy(&text))), title));
    let p = update(&inst, &seed, &pin, &text, meta, &found)?;
    account::pin_changed(&inst.base, &seed, &pin);
    print(json, &p, |p| println!("{}", p.permanent))?;
    p.say_kept();
    Ok(())
}

/// Rollback memory for this machine (`seen.json`), accepting a rollback only when asked.
pub fn fresh(accept: bool) -> Fresh {
    Fresh::new(SeenSeqs::default_store(), accept)
}

/// Say what the scan found. The pin is published anyway: nobody else can
/// open it, and what was found is kept in the owner's note, so that making
/// a share link asks again.
pub fn warn(found: &[Finding], name: &str) {
    for f in found {
        let path = if f.path.is_empty() { name } else { &f.path };
        eprintln!("warning: {path}:{} looks like a {}", f.line, f.kind);
    }
    if !found.is_empty() {
        eprintln!("only you can open this pin, so it is published; a share link that reaches this needs --allow-secrets");
    }
}

/// Print what was published: its address, or the link made for it.
pub fn print_published<T: serde::Serialize>(
    json: bool,
    v: &T,
    inst: &Instance,
    seed: &kunai_core::keys::Seed,
    p: &Published,
    link: Option<share::NewLink>,
) -> Result<()> {
    let address = &p.address;
    let mut j = serde_json::to_value(v)?;
    if let Some(l) = &link {
        j["share"] = serde_json::to_value(l)?;
    }
    print(json, &j, |_| println!("{}", link.as_ref().map_or(address, |l| &l.link)))?;
    p.say_kept();
    if link.is_some() {
        pass_on();
        let (me, version, pin) = (seed.clone(), kunai_core::cids::parse(&p.version)?, kunai_core::pinid::PinId::parse(&p.pin)?);
        stamp::after_share(inst, seed, move |_| Reader::owner(&me, &pin, Which::Version(version)));
    }
    Ok(())
}

pub fn scan_text(text: &[u8]) -> Vec<Finding> {
    let f = findings("", &kunai_core::scan::scan(&String::from_utf8_lossy(text)));
    warn(&f, "line");
    f
}

/// What `kunai publish` and `kunai update` make a folder of: a directory,
/// or one file that cannot be a pin of one text.
pub fn folder(file: &str, take: &Take) -> Result<Option<Files>> {
    let path = std::path::Path::new(file);
    if !path.is_dir() {
        return if file == "-" { Ok(None) } else { dir::lone_file(path) };
    }
    let (files, notes) = dir::read_dir(path, take.keep())?;
    for n in &notes {
        eprintln!("{n}");
    }
    Ok(Some(files))
}

pub type Files = std::collections::BTreeMap<String, repo::FileNode>;

/// Whether the pin holds this one file and no other.
pub fn holds_only(src: &mut kunai_core::tree::Fetch, root: Option<kunai_core::cids::Cid>, key: &kunai_core::keys::NodeKey, name: &str) -> Result<bool> {
    let Some(root) = root else { return Ok(false) };
    let node = kunai_core::tree::load_node(src, &root, key)?;
    let kids = kunai_core::tree::list_dir(src, &node)?;
    Ok(matches!(&kids[..], [c] if c.entry.name == name))
}

pub fn scan_repo(files: &Files) -> Result<Vec<Finding>> {
    let f: Vec<Finding> = dir::scan_files(files)?.into_iter().map(|(path, line, kind)| Finding { n: 0, path, line: line as u64, kind }).collect();
    warn(&f, "");
    Ok(f)
}

pub fn report_upload(p: &repo::TreePublished) {
    eprintln!(
        "{} files, {}; uploaded {} new blocks ({}), {} already on the instance",
        p.summary.files,
        repo::human(p.summary.bytes),
        p.sent.blocks,
        repo::human(p.sent.bytes),
        p.sent.skipped
    );
}

pub fn claim_cmd(instance: &str, json: bool, link: &str, op: &str) -> Result<()> {
    let (l, inst) = parse_link(link, instance)?;
    let seed = load_seed(false)?;
    let pin = own_pin(&inst, &l)?;
    account::not_account(&seed, &pin)?;
    let v = repo::claim(&inst, &seed, &pin, op)?;
    print(json, &v, |v| {
        if v["linked"] == true {
            println!("{pin} is linked to your account on {} ({} plan)", inst.base, v["plan"].as_str().unwrap_or("?"));
        } else {
            println!("{pin} is no longer linked to your account on {} ({} plan)", inst.base, v["plan"].as_str().unwrap_or("?"));
        }
    })
}

/// A pin this key made, by its ID or address.
pub fn mine(pin: &str, instance: &str) -> Result<(Instance, kunai_core::keys::Seed, kunai_core::pinid::PinId)> {
    let (l, inst) = parse_link(pin, instance)?;
    let inst = inst.with_fresh(fresh(false));
    let seed = load_seed(false)?;
    let pin = own_pin(&inst, &l)?;
    account::not_account(&seed, &pin)?;
    Ok((inst, seed, pin))
}

/// List what no name leads to, ask, and remove it.
pub fn prune_cmd(json: bool, instance: &str, pin: &str, yes: bool) -> Result<()> {
    let (inst, seed, pin) = mine(pin, instance)?;
    let found = names::unreached(&inst, &seed, &pin)?;
    // With --json only the result goes to stdout.
    for u in &found {
        let line = format!("v{}\t{}\t{}\t{}", u.n, &u.commit[..12], &kunai_core::util::rfc3339(u.created)[..10], shown(u.title.as_deref().unwrap_or("")));
        if json { eprintln!("{line}") } else { println!("{line}") }
    }
    if found.is_empty() {
        eprintln!("every version is reached by a branch or a tag; there is nothing to remove");
    } else if !yes {
        eprint!("Remove {} for good? Links to exactly one of them end. [y/N] ", plural(found.len() as u64, "version"));
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer)?;
        if !matches!(answer.trim(), "y" | "Y" | "yes") {
            bail!("nothing was removed");
        }
    }
    let n = if found.is_empty() { 0 } else { names::prune(&inst, &seed, &pin, &found)? };
    print(json, &serde_json::json!({ "pin": pin.to_string(), "pruned": n, "versions": found }), |_| {
        if n > 0 {
            println!("removed {} from {}", plural(n, "version"), inst.base);
            eprintln!("Copies that other IPFS nodes already fetched are outside this instance's control.");
        }
    })
}

/// Plan, limits and usage in plain text.
pub fn print_usage(base: &str, u: &serde_json::Value) {
    let lim = |k: &str, size: bool| match u["limits"][k].as_u64() {
        None => "no limit".to_string(),
        Some(n) if size => repo::human(n),
        Some(n) => n.to_string(),
    };
    println!("{} on {base}", u["id"].as_str().unwrap_or("?"));
    println!("  plan     {}", u["plan"].as_str().unwrap_or("?"));
    if let Some(p) = u["account_pin"].as_str() {
        println!("  list     kept in your account pin, {p}; `kunai pins` shows it");
    }
    if u["kind"] == "account" {
        println!(
            "  stored   {} in {} linked pins (limit {})",
            repo::human(u["usage"]["bytes"].as_u64().unwrap_or(0)),
            u["usage"]["pins"],
            lim("live_bytes_per_account", true)
        );
    } else {
        println!("  stored   {} (limit {} per pin)", repo::human(u["usage"]["bytes"].as_u64().unwrap_or(0)), lim("live_bytes_per_pin", true));
    }
    println!(
        "  limits   files up to {}, {} files and {} per version, {} per pin, {} per account",
        lim("file_size", true),
        lim("files_per_version", false),
        lim("bytes_per_version", true),
        lim("live_bytes_per_pin", true),
        lim("live_bytes_per_account", true)
    );
    if u["read_only"] == true {
        println!("  over     {}: no new versions until under the limit (reads, unpins and share links still work)", u["over"]);
    }
}
