//! Plans: per-instance limits on what a pin (or an account's pins) may
//! store and upload. They are instance policy, read from a TOML file
//! (`KUNAI_PLANS`); without one the built-in `free` and `pro` plans apply.
//! Every limit is optional: a plan that leaves one out has no such limit.
//! See docs/plans.md.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    /// Largest single file, in bytes.
    #[serde(default, deserialize_with = "size")]
    pub file_size: Option<u64>,
    /// Most files (including symlinks) in one version.
    #[serde(default)]
    pub files_per_version: Option<u64>,
    /// Most bytes in one version (every file counted where it appears).
    #[serde(default, deserialize_with = "size")]
    pub bytes_per_version: Option<u64>,
    /// Most bytes one pin keeps stored, all versions together, each block once.
    #[serde(default, deserialize_with = "size")]
    pub live_bytes_per_pin: Option<u64>,
    /// Most bytes all pins linked to one account keep stored.
    #[serde(default, deserialize_with = "size")]
    pub live_bytes_per_account: Option<u64>,
    /// Upload budget per pin: bytes that may be staged at once (burst) and
    /// regained per hour.
    #[serde(default, deserialize_with = "size")]
    pub upload_burst: Option<u64>,
    #[serde(default, deserialize_with = "size")]
    pub upload_per_hour: Option<u64>,
    /// Most live share links per pin.
    #[serde(default)]
    pub grants_per_pin: Option<u64>,
    /// Most branches, tags and other names per pin.
    #[serde(default)]
    pub names_per_pin: Option<u64>,
    /// Most content a fork may hold, each file once. The instance is not told
    /// which pins are forks: the client that makes one keeps to this.
    #[serde(default, deserialize_with = "size")]
    pub fork_size: Option<u64>,
    /// Most versions one pin keeps, on all branches and on none.
    #[serde(default)]
    pub versions_per_pin: Option<u64>,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Plans {
    /// The plan of unlinked pins and of accounts no operator assigned.
    pub default: String,
    pub plans: BTreeMap<String, Plan>,
    #[serde(default)]
    pub accounts: Accounts,
    #[serde(default)]
    pub unclaimed: Unclaimed,
}

/// Whether publishing takes an account.
#[derive(Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Accounts {
    #[default]
    Optional,
    /// Only pins linked to an account take new versions. Any key can be an
    /// account, so this gives the operator something to limit and block, and
    /// keeps nobody out.
    Required,
    /// Only pins linked to an account the operator gave a plan.
    Listed,
}

/// Limits on pins that are linked to no account, on top of the default plan
/// (D247). Each has a default; `"unlimited"` lifts it.
#[derive(Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields, default)]
pub struct Unclaimed {
    /// New pins from one address.
    #[serde(deserialize_with = "limit")]
    pub pins_per_address_per_day: Option<u64>,
    /// Bytes uploaded from one address for such pins.
    #[serde(deserialize_with = "limit")]
    pub bytes_per_address_per_day: Option<u64>,
    /// What all such pins may store together.
    #[serde(deserialize_with = "limit")]
    pub total_bytes: Option<u64>,
    /// Days after its last version when a pin that nobody ever opened through
    /// a share link is removed.
    #[serde(deserialize_with = "limit")]
    pub unopened_days: Option<u64>,
    /// Accounts one address may start. Without this limit, a new key for each
    /// pin would lift all those above.
    #[serde(deserialize_with = "limit")]
    pub accounts_per_address_per_day: Option<u64>,
}

impl Default for Unclaimed {
    fn default() -> Self {
        Unclaimed {
            pins_per_address_per_day: Some(100),
            bytes_per_address_per_day: Some(GIB),
            total_bytes: Some(50 * GIB),
            unopened_days: Some(90),
            accounts_per_address_per_day: Some(20),
        }
    }
}

/// A number or a size, or `"unlimited"`.
fn limit<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<u64>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum V {
        N(u64),
        S(String),
    }
    match V::deserialize(d)? {
        V::N(n) => Ok(Some(n)),
        V::S(s) if s == "unlimited" => Ok(None),
        V::S(s) => parse_size(&s).map(Some).map_err(serde::de::Error::custom),
    }
}

/// Sizes in the file: a number of bytes, or a string such as `"25 MiB"`.
fn size<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<u64>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum V {
        N(u64),
        S(String),
    }
    match Option::<V>::deserialize(d)? {
        None => Ok(None),
        Some(V::N(n)) => Ok(Some(n)),
        Some(V::S(s)) => parse_size(&s).map(Some).map_err(serde::de::Error::custom),
    }
}

pub fn parse_size(s: &str) -> Result<u64> {
    let s = s.trim();
    let split = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let (n, unit) = s.split_at(split);
    let n: u64 = n.parse().with_context(|| format!("bad size {s:?}"))?;
    let mult = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "kib" => 1 << 10,
        "mib" => MIB,
        "gib" => GIB,
        "tib" => 1 << 40,
        _ => bail!("bad size unit in {s:?} (use B, KiB, MiB, GiB or TiB)"),
    };
    n.checked_mul(mult).with_context(|| format!("size {s:?} is too large"))
}

/// Bytes in the plain units docs and errors use.
pub fn human(n: u64) -> String {
    if n >= 1024 * GIB && n.is_multiple_of(1024 * GIB) {
        format!("{} TiB", n / (1024 * GIB))
    } else if n >= GIB && (n as u128 * 10).is_multiple_of(GIB as u128) {
        format!("{} GiB", trim(n as f64 / GIB as f64))
    } else if n >= MIB {
        format!("{} MiB", trim(n as f64 / MIB as f64))
    } else if n >= 1024 {
        format!("{} KiB", trim(n as f64 / 1024.0))
    } else {
        format!("{n} bytes")
    }
}

fn trim(x: f64) -> String {
    let s = format!("{x:.1}");
    s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
}

impl Default for Plans {
    /// The shipped plans (docs/plans.md).
    fn default() -> Self {
        let free = Plan {
            file_size: Some(25 * MIB),
            files_per_version: Some(10_000),
            bytes_per_version: Some(100 * MIB),
            live_bytes_per_pin: Some(250 * MIB),
            live_bytes_per_account: Some(GIB),
            upload_burst: Some(250 * MIB),
            upload_per_hour: Some(100 * MIB),
            grants_per_pin: Some(25),
            names_per_pin: Some(1_000),
            versions_per_pin: Some(10_000),
            fork_size: None,
        };
        let pro = Plan {
            file_size: Some(100 * MIB),
            files_per_version: Some(50_000),
            bytes_per_version: Some(GIB),
            live_bytes_per_pin: Some(5 * GIB),
            live_bytes_per_account: Some(50 * GIB),
            upload_burst: Some(5 * GIB),
            upload_per_hour: Some(2 * GIB),
            grants_per_pin: Some(500),
            names_per_pin: Some(5_000),
            versions_per_pin: Some(200_000),
            fork_size: None,
        };
        Plans {
            default: "free".into(),
            plans: BTreeMap::from([("free".into(), free), ("pro".into(), pro)]),
            accounts: Accounts::Optional,
            unclaimed: Unclaimed::default(),
        }
    }
}

impl Plans {
    pub fn load(path: Option<&str>) -> Result<Self> {
        let Some(p) = path else { return Ok(Plans::default()) };
        let text = std::fs::read_to_string(p).with_context(|| format!("reading plans file {p}"))?;
        let plans: Plans = toml::from_str(&text).with_context(|| format!("parsing plans file {p}"))?;
        if !plans.plans.contains_key(&plans.default) {
            bail!("plans file {p}: the default plan {:?} is not defined", plans.default);
        }
        Ok(plans)
    }

    pub fn get(&self, name: &str) -> Option<&Plan> {
        self.plans.get(name)
    }

    /// A plan by name, falling back to the default for a name that is no
    /// longer defined (an operator removed it from the file).
    #[expect(clippy::indexing_slicing, reason = "`load` refuses a file without its default plan; no plan would mean no limits")]
    pub fn resolve(&self, name: Option<&str>) -> (String, Plan) {
        match name.and_then(|n| self.plans.get(n).map(|p| (n.to_string(), p.clone()))) {
            Some(x) => x,
            None => (self.default.clone(), self.plans[&self.default].clone()),
        }
    }
}

/// The limits of a plan as JSON, for the usage endpoint and errors.
pub fn limits_json(p: &Plan) -> serde_json::Value {
    serde_json::to_value(p).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sizes_and_files() {
        assert_eq!(parse_size("25 MiB").unwrap(), 25 * MIB);
        assert_eq!(parse_size("1GiB").unwrap(), GIB);
        assert_eq!(parse_size("100").unwrap(), 100);
        assert!(parse_size("1 MB").is_err());
        let p: Plans = toml::from_str(
            r#"default = "open"
               [plans.open]
               [plans.small]
               file_size = "1 MiB"
               files_per_version = 10
            "#,
        )
        .unwrap();
        assert_eq!(p.get("open").unwrap(), &Plan::default(), "no limits at all");
        assert_eq!(p.get("small").unwrap().file_size, Some(MIB));
        assert!(toml::from_str::<Plans>("default = \"x\"\n[plans.x]\nbogus = 1\n").is_err());
        assert_eq!((p.accounts, &p.unclaimed), (Accounts::Optional, &Unclaimed::default()), "a file that says nothing gets the defaults");
        let p: Plans = toml::from_str(
            "default = \"x\"\naccounts = \"listed\"\n[plans.x]\n[unclaimed]\npins_per_address_per_day = 3\ntotal_bytes = \"2 GiB\"\nunopened_days = \"unlimited\"\n",
        )
        .unwrap();
        assert_eq!(p.accounts, Accounts::Listed);
        assert_eq!(p.unclaimed, Unclaimed { pins_per_address_per_day: Some(3), total_bytes: Some(2 * GIB), unopened_days: None, ..Unclaimed::default() });
        assert!(toml::from_str::<Plans>("default = \"x\"\n[plans.x]\n[unclaimed]\npins = 1\n").is_err());
        assert_eq!(human(250 * MIB), "250 MiB");
        assert_eq!(human(5 * GIB), "5 GiB");
        assert_eq!((human(1024 * GIB), human(1536 * GIB)), ("1 TiB".into(), "1536 GiB".into()));
    }
}
