//! Pin text to sanitized HTML in the browser, as the server renders it,
//! without syntax highlighting (see DECISIONS.md). Used for browser-only
//! `#k=` links and for owners reading their own private pins.

use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub fn render(text: &str, lang: &str) -> String {
    kunai_render::render(text, lang)
}
