//! Which files of a folder the browser leaves out unless they are ticked:
//! the rules are `kunai_core::pick`, as in the CLI.

use kunai_core::pick::Picker;
use wasm_bindgen::prelude::*;

/// `{at, why}` for each path left out, null for the others. `ignore_paths`
/// and `ignore_texts` are every `.gitignore` in the folder.
#[wasm_bindgen]
pub fn left_out(paths: Vec<String>, ignore_paths: Vec<String>, ignore_texts: Vec<String>) -> Result<JsValue, JsError> {
    let p = Picker::new(&ignore_paths.into_iter().zip(ignore_texts).collect::<Vec<_>>());
    let out: Vec<_> = paths.iter().map(|x| p.skip(x)).collect();
    serde::Serialize::serialize(&out, &serde_wasm_bindgen::Serializer::json_compatible()).map_err(|e| JsError::new(&e.to_string()))
}
