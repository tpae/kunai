//! Opening a pin for reading: with the seed that made it, or with a share
//! link. A share link's token stays on this machine: the instance is asked
//! for the wrapped key by lookup ID, and the key is unwrapped here.

use crate::{Instance, index_of, load_seed, now};
use anyhow::{Result, anyhow, bail};
use kunai_core::access::Access;
use kunai_core::fetch::{self, Source, Which};
use kunai_core::grant::Token;
use kunai_core::keys::Seed;
use kunai_core::links::{Link, Target};
use kunai_core::pinid::PinId;
use kunai_core::records::Signed;

/// What opens a pin, and which version of it.
#[derive(Clone, Debug)]
pub struct Reader {
    pub pin: PinId,
    pub which: Which,
    pub access: Access,
    /// The lookup ID of the share link, for what the instance gives to those
    /// who have one.
    pub link: Option<[u8; 32]>,
}

pub const PRIVATE: &str = "this pin is private. Its owner can create a share link for it.";
pub const DEAD_LINK: &str = "this link does not work: it may have expired or been turned off, or it was not copied letter for letter";

impl Reader {
    /// A pin this seed made.
    pub fn owner(seed: &Seed, pin: &PinId, which: Which) -> Result<Self> {
        let index = index_of(seed, pin)?;
        Ok(Reader { pin: *pin, which, access: Access::Owner { seed: seed.clone(), index }, link: None })
    }

    /// A share link, and the version number after it.
    pub fn shared(inst: &Instance, token: &Token, n: Option<u64>) -> Result<Self> {
        let g = inst.grant(token)?;
        let access = g.open(&token.wrap())?;
        let which = match (g.version, n) {
            (Some(v), n) => {
                if let Some(n) = n {
                    let only = kunai_core::verify::verify_version(&g.pin_id()?, &v, &inst.block(&v)?)?.n;
                    if only != n {
                        bail!("this link is for version {only} only");
                    }
                }
                Which::Version(v)
            }
            // Its number `n`, and not one of a branch it does not follow.
            (None, Some(n)) => {
                let tip = fetch::at(inst, &g.pin_id()?, access.follows(), now())?;
                Which::Version(fetch::behind(inst, &g.pin_id()?, (tip.cid, tip.version), n)?.0)
            }
            (None, None) => access.follows(),
        };
        Ok(Reader { pin: g.pin_id()?, which, access, link: Some(token.lookup()) })
    }

    pub fn at(&self, which: Which) -> Self {
        Reader { which, ..self.clone() }
    }
}

/// Which version an address names.
pub fn which_of(t: &Target) -> Which {
    match t {
        Target::Latest(_) | Target::Share(_, None) => Which::Latest,
        Target::Number(_, n) | Target::Share(_, Some(n)) => Which::Number(*n),
        Target::Version(c) => Which::Version(*c),
    }
}

/// Open what `link` names: a share link with its token, a pin's own address
/// with this machine's seed.
pub fn open(inst: &Instance, link: &Link) -> Result<Reader> {
    open_with(inst, link, inst)
}

/// [`open`], reading records from `src` (an IPFS gateway, say). A share
/// link's grant is on its instance all the same.
pub fn open_with(inst: &Instance, link: &Link, src: &dyn Source) -> Result<Reader> {
    if let Target::Share(t, n) = &link.target {
        return Reader::shared(inst, t, *n);
    }
    let seed = load_seed(false).map_err(|_| anyhow!("{PRIVATE}"))?;
    let pin = crate::pin_of(&link.target, src)?;
    crate::account::learn(inst, &seed, &pin);
    open_own(&seed, &pin, which_of(&link.target))
}

pub fn open_own(seed: &Seed, pin: &PinId, which: Which) -> Result<Reader> {
    Reader::owner(seed, pin, which).map_err(|_| anyhow!("{PRIVATE} (It was not made with the key on this machine.)"))
}

/// The pin an address names; for things only an owner does.
pub fn own_pin(inst: &Instance, link: &Link) -> Result<PinId> {
    if matches!(link.target, Target::Share(..)) {
        bail!("this needs the pin's own address or ID, not a share link");
    }
    let pin = crate::pin_of(&link.target, inst)?;
    if let Ok(seed) = load_seed(false) {
        crate::account::learn(inst, &seed, &pin);
    }
    Ok(pin)
}
