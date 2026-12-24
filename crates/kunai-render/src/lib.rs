//! Pin text to HTML that is safe to put in a page.
//!
//! * `markdown`: pulldown-cmark, then ammonia. Images become links, because
//!   loading a third-party image would tell its host who is reading.
//! * any other language: numbered lines, with keywords, strings and
//!   comments marked (see [`lex`]).
//! * `text`: an escaped `<pre>`.
//! * CSV, TSV and JSON rows: a table, and the source beside it.
//!
//! Marks are the classes `hl-k`, `hl-s` and `hl-c`. ammonia keeps only `hl-`
//! classes, so a pin cannot borrow the page's own classes.

pub mod lex;
pub mod table;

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

/// How a file is shown.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Text,
    Code,
    Html,
    Data,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Code => "code",
            Kind::Html => "html",
            Kind::Data => "data",
        }
    }
}

/// The kind of a file by its name and language, without reading it: what a
/// list of pins shows. A JSON file counts as code here; [`view`] finds out
/// whether it holds rows.
pub fn kind_of(name: &str, lang: &str) -> Kind {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match (ext.as_str(), lang) {
        ("csv" | "tsv", _) => Kind::Data,
        (_, "html") => Kind::Html,
        (_, "markdown" | "text" | "") => Kind::Text,
        _ => Kind::Code,
    }
}

pub struct View {
    pub kind: Kind,
    pub html: String,
}

/// A whole file as the page shows it: HTML is shown as source and never
/// run; rows get a table with the source behind a button.
pub fn view(name: &str, lang: &str, text: &str) -> View {
    if let Some(t) = table::parse(name, lang, text) {
        let source = code_lines(text, lang);
        let html = format!(
            "<div class=\"seg view-as\" role=\"group\" aria-label=\"View\"><button type=\"button\" data-show=\"table\" aria-pressed=\"true\">Table</button><button type=\"button\" data-show=\"source\" aria-pressed=\"false\">Source</button></div><div class=\"as-table\">{}</div><div class=\"as-source\" hidden>{source}</div>",
            table_html(&t)
        );
        return View { kind: Kind::Data, html };
    }
    let kind = kind_of(name, lang);
    View { kind, html: if kind == Kind::Data { code_lines(text, lang) } else { render(text, lang) } }
}

/// Render `text` written in `lang` (one of `kunai_core::lang::LANGS`).
pub fn render(text: &str, lang: &str) -> String {
    match lang {
        "markdown" => format!("<div class=\"doc\">{}</div>", markdown(text)),
        "text" | "" => format!("<pre class=\"plain\">{}</pre>", escape(text)),
        l => code_lines(text, l),
    }
}

/// Lines as an editor counts them: a last line end does not start another.
pub fn line_count(text: &str) -> usize {
    text.strip_suffix('\n').unwrap_or(text).split('\n').count()
}

/// Numbered lines of code.
pub fn code_lines(text: &str, lang: &str) -> String {
    let body = text.strip_suffix('\n').unwrap_or(text);
    let marked = if text.len() > MAX_HIGHLIGHT { None } else { lex::lines(body, lang) };
    let mut o = String::with_capacity(text.len() * 2);
    o.push_str("<div class=\"lines\" data-lang=\"");
    o.push_str(&escape(lang));
    o.push_str("\"><div>");
    for (i, line) in body.split('\n').enumerate() {
        o.push_str(&format!("<div class=\"ln\"><span class=\"no\" aria-hidden=\"true\">{}</span><code>", i + 1));
        match &marked {
            Some(m) => marks(&mut o, &m[i]),
            None => o.push_str(&escape(line.strip_suffix('\r').unwrap_or(line))),
        }
        o.push_str("</code></div>\n");
    }
    o.push_str("</div></div>");
    o
}

fn marks(o: &mut String, line: &[(lex::Class, &str)]) {
    for (c, s) in line {
        let class = match c {
            lex::Class::Plain => {
                o.push_str(&escape(s));
                continue;
            }
            lex::Class::Keyword => "hl-k",
            lex::Class::Comment => "hl-c",
            lex::Class::Str => "hl-s",
        };
        o.push_str(&format!("<span class=\"{class}\">{}</span>", escape(s)));
    }
}

/// The table of a data pin. The header buttons sort in the browser.
fn table_html(t: &table::Table) -> String {
    let num: Vec<bool> = (0..t.columns.len()).map(|c| t.numeric(c)).collect();
    let mut o = String::from("<table class=\"rows\"><thead><tr>");
    for (c, n) in t.columns.iter().zip(&num) {
        let class = if *n { " class=\"num\"" } else { "" };
        o.push_str(&format!("<th scope=\"col\"{class}><button type=\"button\">{} <span class=\"dir\" aria-hidden=\"true\"></span></button></th>", escape(c)));
    }
    o.push_str("</tr></thead><tbody>\n");
    for r in &t.rows {
        o.push_str("<tr>");
        for (i, c) in r.iter().enumerate() {
            let class = if num[i] { " class=\"num\"" } else { "" };
            let (open, close) = if i == 0 { ("th scope=\"row\"", "th") } else { ("td", "td") };
            o.push_str(&format!("<{open}{class}>{}</{close}>", escape(c)));
        }
        o.push_str("</tr>\n");
    }
    o.push_str("</tbody></table>");
    o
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
            Event::Start(Tag::Image { link_type, dest_url, title, id }) => out.push(Event::Start(Tag::Link { link_type, dest_url, title, id })),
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
        // Task lists: a box that says its state and does nothing.
        .add_tags(&["input"])
        .add_tag_attributes("input", &["checked", "disabled"])
        .add_tag_attribute_values("input", "type", &["checkbox"])
        .set_tag_attribute_value("input", "disabled", "")
        .attribute_filter(|_el, attr, value| {
            if attr != "class" {
                return Some(value.into());
            }
            let kept: Vec<&str> = value.split_whitespace().filter(|c| c.starts_with("hl-") || *c == "code").collect();
            if kept.is_empty() { None } else { Some(kept.join(" ").into()) }
        });
    b
}

/// The inside of a fenced code block.
fn code(text: &str, lang: &str) -> String {
    let marked = if text.len() > MAX_HIGHLIGHT { None } else { lex::lines(text, lang) };
    let Some(lines) = marked else { return escape(text) };
    let mut o = String::with_capacity(text.len() * 2);
    for (i, l) in lines.iter().enumerate() {
        if i > 0 {
            o.push('\n');
        }
        marks(&mut o, l);
    }
    o
}
