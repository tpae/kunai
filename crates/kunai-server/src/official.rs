//! Official pins: the pins an instance's operator names as its own
//! (`KUNAI_OFFICIAL`, a TOML file), such as a welcome page, a CLI guide and
//! an About page. They carry a badge and are listed for signed-out visitors.
//!
//! The file is the only source of the badge. Nothing in a pin, in its title
//! or in a request can ask for one. The pins themselves are ordinary pins,
//! signed by a key the operator holds, which the server never has. The file
//! names a share link with no end for each, and visitors read them by it.

use crate::config::Config;
use crate::state::AppState;
use anyhow::{Context, Result, bail};
use kunai_core::grant::Token;
use kunai_core::links::{self, Target};
use serde::Deserialize;

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Official {
    /// `welcome`, `cli` or `about`: also answers at `/welcome` and so on.
    /// Any other pin leaves it out.
    #[serde(default)]
    pub slug: Option<String>,
    /// The name in the list.
    pub name: String,
    pub pin: String,
    /// A share link for the whole pin, on this instance, with no end.
    pub link: String,
    #[serde(default = "author")]
    pub author: String,
}

impl Official {
    fn token(&self) -> Option<Token> {
        match links::parse(&self.link).ok()?.target {
            Target::Share(t, None) => Some(t),
            _ => None,
        }
    }

    /// `/s/<token>` on this instance.
    pub fn href(&self) -> String {
        // `load` refuses a file where a link has no token.
        self.token().map_or_else(|| "/".into(), |t| format!("/s/{}", t.text()))
    }

    /// Whether the link still opens the pin.
    pub fn works(&self, s: &AppState) -> bool {
        self.token().is_some_and(|t| crate::grants::is_live(s, &t.lookup(), &self.pin))
    }
}

fn author() -> String {
    "Kunai".into()
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(deny_unknown_fields)]
pub struct Officials {
    #[serde(default, rename = "pin")]
    pub pins: Vec<Official>,
}

/// The pages of the app that an official pin can take over, with their text
/// in this build.
pub const GUIDES: [(&str, &str, &str); 3] = [
    ("welcome", "welcome.md", include_str!("../../../docs/official/welcome.md")),
    ("cli", "cli.md", include_str!("../../../docs/official/cli.md")),
    ("about", "about.md", include_str!("../../../docs/official/about.md")),
];

impl Officials {
    pub fn load(path: Option<&str>) -> Result<Self> {
        let Some(p) = path else { return Ok(Self::default()) };
        let text = std::fs::read_to_string(p).with_context(|| format!("reading official pins {p}"))?;
        let o: Self = toml::from_str(&text).with_context(|| format!("parsing official pins {p}"))?;
        for (i, x) in o.pins.iter().enumerate() {
            let id = kunai_core::pinid::PinId::parse(&x.pin).with_context(|| format!("{p}: {:?}", x.name))?;
            if id.to_string() != x.pin {
                bail!("{p}: {:?}: write the pin ID as {id}", x.name);
            }
            if x.token().is_none() {
                bail!("{p}: {:?}: link is a share link, https://<this instance>/s/<token>: make one with kunai share <pin> --expires never", x.name);
            }
            if let Some(s) = &x.slug {
                if !GUIDES.iter().any(|(g, ..)| g == s) {
                    bail!("{p}: {:?}: slug is welcome, cli or about, not {s:?}", x.name);
                }
                if o.pins.iter().take(i).any(|y| y.slug.as_ref() == Some(s)) {
                    bail!("{p}: two pins have the slug {s:?}");
                }
            }
        }
        Ok(o)
    }

    /// The entry of a pin, when the operator named it.
    pub fn of(&self, pin: &str) -> Option<&Official> {
        self.pins.iter().find(|p| p.pin == pin)
    }

    pub fn by_slug(&self, slug: &str) -> Option<&Official> {
        self.pins.iter().find(|p| p.slug.as_deref() == Some(slug))
    }
}

/// A guide of this build with the instance's own address, install command,
/// contact and plan filled in: `(name, markdown)`.
pub fn builtin(s: &AppState, slug: &str) -> Option<(&'static str, String)> {
    let (_, name, text) = GUIDES.iter().find(|(g, ..)| *g == slug)?;
    Some((name, fill(text, &s.cfg, &s.plans)))
}

pub fn fill(text: &str, cfg: &Config, plans: &crate::plans::Plans) -> String {
    let (_, plan) = plans.resolve(None);
    let free = match plan.live_bytes_per_pin {
        Some(n) => format!("Free up to {} a pin, all its versions together.", crate::plans::human(n)),
        None => "Free.".into(),
    };
    let contact = match &cfg.contact_email {
        Some(m) => format!("Write to {m}."),
        None => "This instance has not set an address for reports.".into(),
    };
    text.replace("{{INSTALL}}", &cfg.install_command)
        .replace("{{URL}}", cfg.public_url.trim_end_matches('/'))
        .replace("{{CLONE}}", &clone_base(&cfg.public_url))
        .replace("{{FREE}}", &free)
        .replace("{{CONTACT}}", &contact)
        .replace("{{BUILD}}", crate::assets::build_id())
}

/// What a git address on this instance starts with: `kunai://<host>`, which
/// means HTTPS except on a loopback host; anything else names its scheme.
pub fn clone_base(public_url: &str) -> String {
    let url = public_url.trim_end_matches('/');
    let (scheme, host) = url.split_once("://").unwrap_or(("https", url));
    let name = host.rsplit_once(':').map_or(host, |(h, p)| if p.chars().all(|c| c.is_ascii_digit()) { h } else { host });
    let loopback = name == "localhost" || name.starts_with("127.") || name == "[::1]";
    if (scheme == "https") != loopback { format!("kunai://{host}") } else { format!("kunai::{url}") }
}

/// `kunai-server guides <dir>`: write the guides, filled in for this
/// instance, for `scripts/official-pins.sh` to publish.
pub fn write_guides(cfg: &Config, dir: &str) -> Result<()> {
    let plans = crate::plans::Plans::load(cfg.plans.as_deref())?;
    std::fs::create_dir_all(dir)?;
    for (_, name, text) in GUIDES {
        std::fs::write(format!("{dir}/{name}"), fill(text, cfg, &plans))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clone_addresses_are_ones_the_git_helper_reads_back() {
        for (url, base) in [
            ("https://kunai.io", "kunai://kunai.io"),
            ("https://kunai.io:8443/", "kunai://kunai.io:8443"),
            ("http://127.0.0.1:8080", "kunai://127.0.0.1:8080"),
            ("http://localhost", "kunai://localhost"),
            ("http://pins.lan", "kunai::http://pins.lan"),
            ("https://localhost", "kunai::https://localhost"),
        ] {
            assert_eq!(clone_base(url), base);
            let pin = "k51qzi5uqu5dgutdk6i1ynyzgkqngpha5xpgia3a5qqp4jsh0u4csozksxel2r";
            let git = format!("{base}/{pin}");
            let u = kunai_cli::remote_helper::remote::parse_url(git.strip_prefix("kunai::").unwrap_or(&git)).unwrap();
            assert_eq!(u.base, url.trim_end_matches('/'));
        }
    }

    #[test]
    fn the_file_is_checked() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("o.toml");
        let p = p.to_str().unwrap();
        let pin = "k51qzi5uqu5dgutdk6i1ynyzgkqngpha5xpgia3a5qqp4jsh0u4csozksxel2r";
        let write = |t: &str| std::fs::write(p, t).unwrap();
        let token = "A".repeat(43);
        let link = format!("link = \"https://pins.example/s/{token}\"\n");
        write(&format!("[[pin]]\nslug = \"cli\"\nname = \"cli.md\"\npin = \"{pin}\"\n{link}"));
        let o = Officials::load(Some(p)).unwrap();
        assert!(o.of(pin).is_some_and(|x| x.author == "Kunai") && o.by_slug("cli").is_some() && o.by_slug("about").is_none());
        assert_eq!(o.by_slug("cli").unwrap().href(), format!("/s/{token}"));
        let refused = |t: String, why: &str| {
            write(&t);
            let e = format!("{:#}", Officials::load(Some(p)).expect_err("refused"));
            assert!(e.contains(why), "{e}");
        };
        refused(format!("[[pin]]\nname = \"x\"\npin = \"nope\"\n{link}"), "pin id");
        refused(format!("[[pin]]\nslug = \"api\"\nname = \"x\"\npin = \"{pin}\"\n{link}"), "api");
        refused(format!("[[pin]]\nname = \"x\"\npin = \"{pin}\"\n"), "link");
        refused(format!("[[pin]]\nname = \"x\"\npin = \"{pin}\"\nlink = \"https://pins.example/p/{pin}\"\n"), "kunai share");
        assert!(Officials::load(None).unwrap().pins.is_empty());
    }

    #[test]
    fn guides_are_filled_in() {
        let mut cfg = Config::for_tests("/tmp", None);
        cfg.public_url = "https://pins.example".into();
        cfg.contact_email = Some("abuse@pins.example".into());
        let plans = crate::plans::Plans::default();
        for (_, _, t) in GUIDES {
            let t = fill(t, &cfg, &plans);
            assert!(!t.contains("{{"), "{t}");
        }
        assert!(fill(GUIDES[1].2, &cfg, &plans).contains(&format!("$ {}\n", cfg.install_command)));
        assert!(fill(GUIDES[2].2, &cfg, &plans).contains("abuse@pins.example"));
        assert!(fill(GUIDES[0].2, &cfg, &plans).contains("kunai --instance https://pins.example share <pin>"));
        assert!(fill(GUIDES[1].2, &cfg, &plans).contains("git clone kunai://pins.example/"));
    }
}
