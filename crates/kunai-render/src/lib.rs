//! Pin text to HTML that is safe to put in a page.
//!
//! * `markdown`: pulldown-cmark, then ammonia. Images become links, because
//!   loading a third-party image would tell its host who is reading.
//! * any other language: one `<pre>` block, highlighted when the
//!   `highlight` feature is on and the text is small enough.
//! * `text`: an escaped `<pre>`.
//!
//! Highlighting emits classes prefixed `hl-`; [`highlight_css`] gives the
//! matching style sheet. ammonia keeps only `hl-` classes, so a pin cannot
//! borrow the page's own classes.

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

/// Above this size code is shown without highlighting, to bound render time.
pub const MAX_HIGHLIGHT: usize = 256 * 1024;

pub fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + s.len() / 16);
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            _ => o.push(c),
        }
    }
    o
}

/// Render `text` written in `lang` (one of `kunai_core::lang::LANGS`).
pub fn render(text: &str, lang: &str) -> String {
    match lang {
        "markdown" => markdown(text),
        "text" | "" => format!("<pre class=\"plain\">{}</pre>", escape(text)),
        l => format!("<pre class=\"code hl-code\"><code>{}</code></pre>", code(text, l)),
    }
}

fn markdown(text: &str) -> String {
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_FOOTNOTES;
    let mut out = Vec::new();
    let mut in_code: Option<String> = None;
    let mut buf = String::new();
    for ev in Parser::new_ext(text, opts) {
        match ev {
            Event::Start(Tag::CodeBlock(kind)) => {
                let info = match kind {
                    CodeBlockKind::Fenced(i) => i.split_whitespace().next().unwrap_or("").to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                in_code = Some(info);
                buf.clear();
            }
            Event::End(TagEnd::CodeBlock) => {
                let info = in_code.take().unwrap_or_default();
                let body = if info.is_empty() { escape(&buf) } else { code(&buf, &info) };
                out.push(Event::Html(format!("<pre class=\"code hl-code\"><code>{body}</code></pre>\n").into()));
            }
            Event::Text(t) if in_code.is_some() => buf.push_str(&t),
            // Never load images from elsewhere: show them as links.
            Event::Start(Tag::Image { link_type, dest_url, title, id }) => {
                out.push(Event::Start(Tag::Link { link_type, dest_url, title, id }))
            }
            Event::End(TagEnd::Image) => out.push(Event::End(TagEnd::Link)),
            e => out.push(e),
        }
    }
    let mut html = String::new();
    pulldown_cmark::html::push_html(&mut html, out.into_iter());
    sanitizer().clean(&html).to_string()
}

fn sanitizer() -> ammonia::Builder<'static> {
    let mut b = ammonia::Builder::default();
    // Raw HTML images would load from a third party, like Markdown ones.
    b.rm_tags(&["img"]);
    b.add_tag_attributes("span", &["class"])
        .add_tag_attributes("code", &["class"])
        .add_tag_attributes("pre", &["class"])
        .attribute_filter(|_el, attr, value| {
            if attr != "class" {
                return Some(value.into());
            }
            let kept: Vec<&str> = value.split_whitespace().filter(|c| c.starts_with("hl-") || *c == "code").collect();
            if kept.is_empty() { None } else { Some(kept.join(" ").into()) }
        });
    b
}

#[cfg(feature = "highlight")]
mod hl {
    use std::sync::OnceLock;
    use syntect::html::{ClassStyle, ClassedHTMLGenerator, css_for_theme_with_class_style};
    use syntect::parsing::SyntaxSet;
    use syntect::util::LinesWithEndings;

    pub const STYLE: ClassStyle = ClassStyle::SpacedPrefixed { prefix: "hl-" };

    fn set() -> &'static SyntaxSet {
        static S: OnceLock<SyntaxSet> = OnceLock::new();
        S.get_or_init(SyntaxSet::load_defaults_newlines)
    }

    /// kunai language names and common fence names to syntect tokens.
    fn token(lang: &str) -> &str {
        match lang {
            "typescript" | "ts" | "tsx" | "jsx" => "js",
            "shell" | "bash" | "zsh" | "console" => "sh",
            "python" => "py",
            "rust" => "rs",
            "ruby" => "rb",
            "javascript" => "js",
            other => other,
        }
    }

    pub fn code(text: &str, lang: &str) -> Option<String> {
        if text.len() > super::MAX_HIGHLIGHT {
            return None;
        }
        let ss = set();
        let syntax = ss.find_syntax_by_token(token(lang))?;
        let mut g = ClassedHTMLGenerator::new_with_class_style(syntax, ss, STYLE);
        for line in LinesWithEndings::from(text) {
            g.parse_html_for_line_which_includes_newline(line).ok()?;
        }
        Some(g.finalize())
    }

    pub fn css() -> String {
        let ts = syntect::highlighting::ThemeSet::load_defaults();
        css_for_theme_with_class_style(&ts.themes["InspiredGitHub"], STYLE).unwrap_or_default()
    }
}

fn code(text: &str, _lang: &str) -> String {
    #[cfg(feature = "highlight")]
    if let Some(h) = hl::code(text, _lang) {
        return h;
    }
    escape(text)
}

/// Style sheet for highlighted code. Empty without the `highlight` feature.
pub fn highlight_css() -> String {
    #[cfg(feature = "highlight")]
    return hl::css();
    #[cfg(not(feature = "highlight"))]
    String::new()
}
