use kunai_render::{Kind, kind_of, render, view};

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
        let numbers = regex_lite::Regex::new(r#"<span class="no"[^>]*>\d+</span>"#).unwrap().replace_all(&h, "").into_owned();
        let stripped = regex_lite::Regex::new(r"<[^>]*>").unwrap().replace_all(&numbers, "");
        assert_eq!(stripped.trim_end(), kunai_render::escape(t), "{lang}");
    }
}

#[test]
fn fenced_code_is_escaped_and_highlighted() {
    let h = render("```rust\nfn main() { let x = \"<b>\"; }\n```\n", "markdown");
    assert!(!h.contains("<b>"), "{h}");
    assert!(h.contains("<span class=\"hl-k\">fn</span>"), "{h}");
}

#[test]
fn code_is_numbered_lines_with_marks() {
    let h = render("fn main() {}\n// end\n", "rust");
    assert_eq!(h.matches("class=\"ln\"").count(), 2, "{h}");
    assert!(h.contains("aria-hidden=\"true\">2</span><code><span class=\"hl-c\">// end</span></code>"), "{h}");
    assert!(h.contains("<span class=\"hl-k\">fn</span> main"), "{h}");
    // Too large: plain but still escaped.
    let big = "<x>\n".repeat(kunai_render::MAX_HIGHLIGHT / 4 + 1);
    let h = render(&big, "rust");
    assert!(!h.contains("hl-") && h.contains("&lt;x&gt;"));
}

#[test]
fn rows_get_a_table_with_the_source_beside_it() {
    let v = view("b.csv", "text", "repo,files\n<b>,214\ntokio,812\n");
    assert_eq!(v.kind, Kind::Data);
    assert!(v.html.contains("<th scope=\"row\">&lt;b&gt;</th><td class=\"num\">214</td>"), "{}", v.html);
    assert!(v.html.contains("as-source\" hidden") && v.html.contains("repo,files"), "{}", v.html);
    // Not rows after all: the text, as it is.
    let v = view("b.csv", "text", "a,b\n1\n");
    assert!(v.kind == Kind::Data && !v.html.contains("<table"), "{}", v.html);
}

#[test]
fn html_is_shown_as_source() {
    let v = view("counter.html", "html", "<script>alert(1)</script>");
    assert_eq!(v.kind, Kind::Html);
    assert!(!v.html.contains("<script") && v.html.contains("&lt;script"), "{}", v.html);
    assert_eq!(kind_of("a.rs", "rust"), Kind::Code);
    assert_eq!(kind_of("notes", "markdown"), Kind::Text);
}
