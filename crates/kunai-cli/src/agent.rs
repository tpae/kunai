//! `kunai key agent` and `--agent`: a seed for each agent, derived from the
//! owner's by the agent's name (docs/protocol.md, "Agent seeds").

use crate::account;
use crate::{Fresh, Instance, SeenSeqs, owner_seed, write_secret};
use anyhow::{Context, Result, bail};
use kunai_core::keys::agent_name;
use kunai_core::util::shown;
use serde::Serialize;
use std::path::PathBuf;

#[derive(Debug, Serialize)]
pub struct Agent {
    pub agent: String,
    /// When it first got its seed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
    /// Where its seed was written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<PathBuf>,
    /// The seed itself, with `--print`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<String>,
}

fn at(base: &str) -> Instance {
    Instance::new(base).with_fresh(Fresh::new(SeenSeqs::default_store(), false))
}

/// The agents in the account pin of the key in use.
pub fn list(base: &str) -> Result<Vec<Agent>> {
    let (inst, seed) = (at(base), crate::load_seed(false)?);
    let agents = account::agents(&inst, &seed)?;
    Ok(agents.into_iter().map(|a| Agent { agent: a.name, since: Some(a.at), file: None, seed: None }).collect())
}

/// The seed of the agent `name`, into a file or, asked for by name, to be
/// printed. The name goes to the account pin first: without it the owner may
/// not find the agent's pins again.
pub fn make(base: &str, name: &str, file: Option<PathBuf>, print: bool) -> Result<Agent> {
    agent_name(name)?;
    let seed = crate::load_seed(false)?;
    if let Some(f) = &file
        && f.symlink_metadata().is_ok()
    {
        bail!("{} exists, and a key never goes over a file", f.display());
    }
    account::add_agent(&at(base), &seed, name).context("no seed was made, because its agent's name could not be kept in your account")?;
    let theirs = seed.agent(name)?.to_agent_text();
    if let Some(f) = &file {
        write_secret(f, &theirs)?;
    }
    Ok(Agent { agent: name.into(), since: None, file, seed: print.then_some(theirs) })
}

/// What its owner has to know, once.
pub fn say(a: &Agent) {
    if let Some(f) = &a.file {
        eprintln!(
            "the seed of {} is in {}. Give it to the agent as the file `seed` in a directory of its own, which KUNAI_CONFIG_DIR names.",
            a.agent,
            f.display()
        );
    }
    eprintln!(
        "Its pins are linked to an account of its own, so that the instance keeps them; `--account=false` publishes one without.\n\
         It opens and changes the pins that this agent makes, and none of yours. You open them with `--agent {0}`; `kunai pins --agent {0}` lists them.\n\
         This cannot be taken back for pins the agent already made: whoever has the seed keeps it. You can re-key those pins\n\
         (`kunai --agent {0} rekey <pin>`), which shuts out who has their links but not who has the seed, and stop handing the seed out.",
        a.agent
    );
}

/// Before anything is done with `--agent`: a name that nobody gave would open
/// an account of nobody's.
pub fn known(base: &str, name: &str) -> Result<()> {
    agent_name(name)?;
    let (inst, seed) = (at(base), owner_seed(false)?);
    if account::knows_agent(&inst, &seed, name) {
        return Ok(());
    }
    let all: Vec<String> = account::agents(&inst, &seed)?.into_iter().map(|a| shown(&a.name)).collect();
    if all.iter().any(|a| a == name) {
        return Ok(());
    }
    let there = if all.is_empty() { "it has none".into() } else { format!("it has {}", all.join(", ")) };
    bail!("your account on {} has no agent named {name}: {there}. `kunai key agent {name} <file>` adds one", inst.base)
}
