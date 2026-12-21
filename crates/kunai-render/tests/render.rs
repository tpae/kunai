use kunai_render::render;

#[test]
fn markdown_is_sanitized() {
    let evil = "# Hi\n\n<script>alert(1)</script>\n\n<img src=x onerror=alert(1)>\n\n[x](javascript:alert(1))\n\n<a href=\"/\" class=\"nav\" onclick=\"x()\">a</a>\n\n<span class=\"hl-keyword evil\" style=\"color:red\">k</span>\n";
    let h = render(evil, "markdown");
    assert!(h.contains("<h1>Hi</h1>"), "{h}");
    for bad in ["<script", "onerror", "javascript:", "onclick", "class=\"nav\"", "evil", "style=", "<img"] {
        assert!(!h.contains(bad), "{bad} survived: {h}");
    }
    assert!(h.contains("class=\"hl-keyword\""), "{h}");
}

#[test]
fn images_become_links() {
    let h = render("![tracker](https://example.com/p.gif)", "markdown");
    assert!(!h.contains("<img"), "{h}");
    assert!(h.contains("href=\"https://example.com/p.gif\""), "{h}");
    assert!(h.contains("noreferrer"), "{h}");
}

#[test]
fn plain_and_code_escape() {
    let t = "</pre><script>alert(1)</script>";
    for lang in ["text", "rust", "python", "nonsense", "json"] {
        let h = render(t, lang);
        assert!(!h.contains("<script") && !h.contains("</pre><"), "{lang}: {h}");
        // Removing the markup we add gives back exactly the escaped input.
        let stripped = regex_lite::Regex::new(r"<[^>]*>").unwrap().replace_all(&h, "");
        assert_eq!(stripped, kunai_render::escape(t), "{lang}");
    }
}

#[test]
fn fenced_code_is_escaped_and_highlighted() {
    let h = render("```rust\nfn main() { let x = \"<b>\"; }\n```\n", "markdown");
    assert!(!h.contains("<b>"), "{h}");
    #[cfg(feature = "highlight")]
    assert!(h.contains("hl-"), "{h}");
}

#[cfg(feature = "highlight")]
#[test]
fn highlighting_and_css() {
    let h = render("fn main() {}\n", "rust");
    assert!(h.contains("<span class=\"hl-"), "{h}");
    assert!(kunai_render::highlight_css().contains(".hl-"));
    // Too large: plain but still escaped.
    let big = "<x>\n".repeat(kunai_render::MAX_HIGHLIGHT / 4 + 1);
    let h = render(&big, "rust");
    assert!(!h.contains("<span") && h.contains("&lt;x&gt;"));
}
