//! Making, showing and ending share links.

use super::*;

/// By the link alone, or by the pin and what names the link in its list.
pub fn unshare_cmd(json: bool, instance: &str, pin: Option<&str>, link: Option<&str>) -> Result<()> {
    let first = pin.map(|p| if p == "-" { given::one(Some(p)) } else { Ok(given::argument(p)) }).transpose()?;
    let (pin, link) = match (first, link) {
        (Some(p), None) if given::is_share_link(&p) => (None, p),
        (Some(p), None) => (Some(p), given::one(None).context("give the link itself, or the pin and the link's ID")?),
        (p, l) => (p, given::one(l)?),
    };
    let r = match pin {
        Some(pin) => {
            let (l, inst) = parse_link(&pin, instance)?;
            let pin = own_pin(&inst, &l)?;
            let seed = load_seed(false)?;
            let r = share::find(&share::list(&inst, &seed, &pin)?.0, &link)?;
            share::revoke(&inst, &seed, &pin, &kunai_core::cids::parse(&r.id)?)?;
            r
        }
        None => {
            let (l, inst) = parse_link(&link, instance)?;
            share::revoke_link(&inst, &load_seed(false)?, &l)?
        }
    };
    print(json, &serde_json::json!({ "revoked": r.id }), |_| println!("revoked {}: that link no longer opens {}", r.short, covers(&r.path)))
}

/// Seconds in `10m`, `1h`, `7d`.
pub fn span(s: &str) -> Option<u64> {
    let (n, unit) = s.split_at_checked(s.len().checked_sub(1)?)?;
    let unit = match unit {
        "m" => 60,
        "h" => 3600,
        "d" => 86_400,
        _ => return None,
    };
    n.bytes().all(|b| b.is_ascii_digit()).then_some(n)?.parse::<u64>().ok().filter(|n| (1..=36_500).contains(n)).map(|n| n * unit)
}

/// Seconds in `30s` too, or in a bare number.
pub fn seconds(s: &str) -> Option<u64> {
    s.strip_suffix('s').unwrap_or(s).parse().ok().or_else(|| span(s))
}

/// `--expires` and `--share`: seconds from now, or None for `never`.
pub fn lifetime(s: &str) -> Result<Option<u64>> {
    if s == "never" {
        return Ok(None);
    }
    span(s).map(Some).with_context(|| format!("{s:?} is not a time a link can end after: give 1h, 7d or never"))
}

pub fn plural(n: u64, unit: &str) -> String {
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

/// About how long `secs` is.
pub fn human_span(secs: u64) -> String {
    match secs {
        0..60 => "less than a minute".into(),
        60..3600 => plural(secs / 60, "minute"),
        3600..86_400 => plural(secs / 3600, "hour"),
        _ => plural(secs / 86_400, "day"),
    }
}

pub fn covers(path: &str) -> &str {
    if path.is_empty() { "the whole pin" } else { path }
}

/// Make a link unless it reaches something the scans found, and say on
/// stderr what it is.
pub fn share_cmd(
    inst: &Instance,
    seed: &kunai_core::keys::Seed,
    pin: &kunai_core::pinid::PinId,
    ask: &share::Ask,
    allow_secrets: bool,
) -> Result<share::NewLink> {
    let found = share::findings(inst, seed, pin, ask)?;
    let found = reached(&found, ask.path.trim_matches('/'), ask.version);
    if !found.is_empty() && !allow_secrets {
        for f in &found {
            let path = if f.path.is_empty() { "line" } else { &f.path };
            eprintln!("warning: {path}:{} looked like a {} in version {}", f.line, f.kind, f.n);
        }
        bail!("this link would show possible secrets to whoever has it, in older versions too; --allow-secrets makes it anyway");
    }
    let l = share::create(inst, seed, pin, ask)?;
    let ends = match l.expires {
        Some(e) => format!("ends in {}", human_span(e.saturating_sub(now()) + 30)),
        None => "has no end".into(),
    };
    let window = l.window.map(|w| format!(", or {} after it is first used", human_span(w))).unwrap_or_default();
    eprintln!("this link shows {} and {ends}{window}. ID {}", covers(&l.path), l.short);
    Ok(l)
}

/// The last thing that is said of a new link. A model takes what a command
/// printed, and what it wrote between two commands, for something that its
/// reader saw (D392).
pub fn pass_on() {
    eprintln!(
        "Pass the link on: put it in the message that ends your turn, also if you wrote it between two commands before. Whoever you work for may see neither that nor what this command printed, and it cannot be shown again."
    );
}

/// A link for a pin just published. The pin is there whatever happens now.
pub fn share_new(inst: &Instance, seed: &kunai_core::keys::Seed, p: &Published, life: Option<u64>, allow_secrets: bool) -> Result<share::NewLink> {
    let pin = kunai_core::pinid::PinId::parse(&p.pin)?;
    let ask = share::Ask { expires: life.map(|s| now() + s), ..Default::default() };
    share_cmd(inst, seed, &pin, &ask, allow_secrets).with_context(|| format!("published {}, but made no link", p.address))
}

pub fn list_names(json: bool, rows: &Vec<names::Row>) -> Result<()> {
    print(json, rows, |rows| {
        for r in rows {
            let star = if r.default { "*" } else { " " };
            println!("{star} {}\t{}\tv{}\t{}", shown(&r.name), &r.commit[..12], r.n, shown(r.title.as_deref().unwrap_or("")));
        }
    })
}
