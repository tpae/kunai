//! Pin text to sanitized HTML in the browser, exactly as the server renders
//! it. Used for an owner's pins, which only the browser can read, and for the
//! preview of a new pin.

use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub fn render(text: &str, lang: &str) -> String {
    kunai_render::render(text, lang)
}

/// A whole file as the page shows it: `[kind, html]`.
#[wasm_bindgen]
pub fn view(name: &str, lang: &str, text: &str) -> Vec<String> {
    let v = kunai_render::view(name, lang, text);
    vec![v.kind.as_str().into(), v.html]
}

/// The kind of a file by its name and language alone.
#[wasm_bindgen]
pub fn kind_of(name: &str, lang: &str) -> String {
    kunai_render::kind_of(name, lang).as_str().into()
}
