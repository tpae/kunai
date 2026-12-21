//! Push: milestone B.

use crate::Options;
use crate::fetch::Session;

/// Push each `[+]<src>:<dst>` spec; one result per destination.
pub fn push(_s: &mut Session, _opts: &Options, specs: &[String]) -> Vec<(String, Result<(), String>)> {
    specs
        .iter()
        .map(|spec| {
            let dst = spec.split_once(':').map_or(spec.as_str(), |(_, d)| d).to_string();
            (dst, Err("push is not implemented yet".to_string()))
        })
        .collect()
}
