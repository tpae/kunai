//! What each command of `kunai` does.

mod args;
mod reading;
mod sharing;
mod writing;

pub use args::*;
pub use reading::*;
pub use sharing::*;
pub use writing::*;

use crate::{print, read_input};
use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use kunai_cli::names::Named;
use kunai_cli::*;
use kunai_core::build::{findings, reached};
use kunai_core::fetch::{Source, Which};
use kunai_core::lang::{guess, meta_for};
use kunai_core::records::Finding;
use kunai_core::util::shown;
