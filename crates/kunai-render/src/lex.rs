//! A small lexer that marks keywords, strings and comments, line by line.
//!
//! The app shows code in the text's own greys: keywords bold, comments
//! italic, strings a shade lighter. That needs three classes, not a grammar
//! per language, so the same code runs on the server and in the browser (for
//! an owner's pins, which only the browser can read) and gives the same page.
//! It is a display aid: a line it misreads is still shown whole and escaped.

/// What a piece of a line is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    Plain,
    Keyword,
    Comment,
    Str,
}

struct Lang {
    line: &'static [&'static str],
    block: &'static [(&'static str, &'static str)],
    /// String delimiters: (open, close, may span lines).
    strings: &'static [(&'static str, &'static str, bool)],
    words: &'static str,
    /// Keywords in any case (SQL).
    fold: bool,
}

const C_BLOCK: &[(&str, &str)] = &[("/*", "*/")];
const DQ: (&str, &str, bool) = ("\"", "\"", false);
const SQ: (&str, &str, bool) = ("'", "'", false);

fn lang(name: &str) -> Option<Lang> {
    let l = |line, block, strings, words| Some(Lang { line, block, strings, words, fold: false });
    match name {
        "rust" | "rs" => l(
            &["//"],
            C_BLOCK,
            &[("r#\"", "\"#", true), ("\"", "\"", true)],
            "as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while",
        ),
        "javascript" | "js" | "jsx" | "mjs" | "typescript" | "ts" | "tsx" => l(
            &["//"],
            C_BLOCK,
            &[("`", "`", true), DQ, SQ],
            "abstract as async await break case catch class const continue debugger default delete do else enum export extends false finally for from function get if implements import in instanceof interface let new null of private protected public readonly return set static super switch this throw true try type typeof undefined var void while yield",
        ),
        "python" | "py" => l(
            &["#"],
            &[],
            &[("\"\"\"", "\"\"\"", true), ("'''", "'''", true), DQ, SQ],
            "and as assert async await break class continue def del elif else except False finally for from global if import in is lambda None nonlocal not or pass raise return self True try while with yield",
        ),
        "go" => l(
            &["//"],
            C_BLOCK,
            &[("`", "`", true), DQ, SQ],
            "break case chan const continue default defer else fallthrough false for func go goto if import interface map nil package range return select struct switch true type var",
        ),
        "c" | "h" | "cpp" | "c++" | "cc" => l(
            &["//"],
            C_BLOCK,
            &[DQ, SQ],
            "auto bool break case catch char class const constexpr continue default delete do double else enum extern false float for friend goto if inline int long namespace new nullptr operator private protected public return short signed sizeof static struct switch template this throw true try typedef typename union unsigned using virtual void volatile while #include #define #if #ifdef #ifndef #else #endif #pragma",
        ),
        "java" | "kotlin" | "swift" => l(
            &["//"],
            C_BLOCK,
            &[("\"\"\"", "\"\"\"", true), DQ, SQ],
            "abstract as boolean break byte case catch char class const continue default do double else enum extends false final finally float for fun func guard if implements import in init instanceof int interface internal is let long nil null new object override package private protected public return self short static struct super switch this throw throws true try val var void when while",
        ),
        "ruby" | "rb" => l(
            &["#"],
            &[],
            &[DQ, SQ],
            "alias and begin break case class def do else elsif end ensure false for if in module next nil not or redo require rescue retry return self super then true undef unless until when while yield",
        ),
        "shell" | "sh" | "bash" | "zsh" | "console" => l(
            &["#"],
            &[],
            &[("\"", "\"", true), ("'", "'", true)],
            "case do done elif else esac exit export fi for function if in local return set then until while",
        ),
        "sql" => Some(Lang {
            line: &["--"],
            block: C_BLOCK,
            strings: &[SQ, DQ],
            words: "add all alter and as asc begin between by case check commit constraint create default delete desc distinct drop else end exists foreign from full group having in index inner insert into is join key left like limit not null on or order outer primary references right rollback select set table then union unique update values view when where with",
            fold: true,
        }),
        "json" => l(&[], &[], &[DQ], "true false null"),
        "yaml" | "yml" => l(&["#"], &[], &[DQ, SQ], "true false null"),
        "toml" => l(&["#"], &[], &[("\"\"\"", "\"\"\"", true), DQ, SQ], "true false"),
        "css" => l(&[], C_BLOCK, &[DQ, SQ], "@media @import @keyframes @font-face @supports !important"),
        _ => None,
    }
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The pieces of every line of `text`, without line ends. `None` when the
/// language is not one the lexer knows.
pub fn lines<'a>(text: &'a str, name: &str) -> Option<Vec<Vec<(Class, &'a str)>>> {
    let list = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l));
    match name {
        "diff" | "patch" => return Some(list.map(diff_line).collect()),
        "html" | "xml" | "svg" => return Some(markup(text)),
        _ => {}
    }
    let l = lang(name)?;
    let words: std::collections::HashSet<&str> = l.words.split(' ').collect();
    // The delimiter that ends a comment or string still open from the line above.
    let mut open: Option<(&'static str, Class)> = None;
    Some(
        list.map(|line| {
            let mut out: Vec<(Class, &str)> = vec![];
            let mut i = 0;
            let mut plain = 0;
            let mut prev: Option<char> = None;
            if let Some((end, class)) = open {
                match find_end(line, 0, end, class) {
                    Some(e) => {
                        out.push((class, &line[..e]));
                        (i, plain, open) = (e, e, None);
                    }
                    None => {
                        return if line.is_empty() { out } else { vec![(class, line)] };
                    }
                }
            }
            'scan: while i < line.len() {
                let rest = &line[i..];
                let c = rest.chars().next().unwrap();
                // `#` starts a comment only at a word's start: `a#b` is not one.
                let starts = |d: &str| rest.starts_with(d) && (d != "#" || prev.is_none_or(char::is_whitespace));
                if l.line.iter().any(|d| starts(d)) {
                    push(&mut out, Class::Plain, &line[plain..i]);
                    out.push((Class::Comment, rest));
                    plain = line.len();
                    break;
                }
                let blocks = l.block.iter().map(|(o, e)| (*o, *e, true, Class::Comment));
                let strings = l.strings.iter().map(|(o, e, m)| (*o, *e, *m, Class::Str));
                for (o, e, multi, class) in blocks.chain(strings) {
                    if !rest.starts_with(o) {
                        continue;
                    }
                    let end = find_end(line, i + o.len(), e, class);
                    if end.is_none() && !multi {
                        break; // An apostrophe, or a lifetime: plain text.
                    }
                    push(&mut out, Class::Plain, &line[plain..i]);
                    let to = end.unwrap_or(line.len());
                    out.push((class, &line[i..to]));
                    if end.is_none() {
                        open = Some((e, class));
                    }
                    (i, plain, prev) = (to, to, Some('"'));
                    continue 'scan;
                }
                if (word_char(c) || "#@!".contains(c)) && !prev.is_some_and(word_char) {
                    let n = c.len_utf8() + rest[c.len_utf8()..].find(|c: char| !word_char(c) && c != '-').unwrap_or(rest.len() - c.len_utf8());
                    let n = if word_char(c) { rest.find(|c: char| !word_char(c)).unwrap_or(rest.len()) } else { n };
                    let w = &rest[..n];
                    if words.contains(w) || (l.fold && words.contains(w.to_ascii_lowercase().as_str())) {
                        push(&mut out, Class::Plain, &line[plain..i]);
                        out.push((Class::Keyword, w));
                        plain = i + n;
                    }
                    prev = w.chars().last();
                    i += n;
                    continue;
                }
                prev = Some(c);
                i += c.len_utf8();
            }
            push(&mut out, Class::Plain, &line[plain.min(line.len())..]);
            out
        })
        .collect(),
    )
}

fn push<'a>(out: &mut Vec<(Class, &'a str)>, c: Class, s: &'a str) {
    if !s.is_empty() {
        out.push((c, s));
    }
}

/// Where the string or comment ends (after its delimiter). Backslashes
/// escape inside strings.
fn find_end(line: &str, from: usize, end: &str, class: Class) -> Option<usize> {
    let mut i = from;
    while i < line.len() {
        if class == Class::Str && line.as_bytes()[i] == b'\\' {
            i += 1;
            i += line[i..].chars().next().map_or(0, char::len_utf8);
            continue;
        }
        if line[i..].starts_with(end) {
            return Some(i + end.len());
        }
        i += line[i..].chars().next().unwrap().len_utf8();
    }
    None
}

fn diff_line(line: &str) -> Vec<(Class, &str)> {
    let class = match line.as_bytes().first() {
        None => return vec![],
        Some(b'+') => Class::Keyword,
        Some(b'-') => Class::Comment,
        Some(b'@') => Class::Str,
        _ => Class::Plain,
    };
    vec![(class, line)]
}

/// HTML and XML: tags are keywords, attribute values strings.
fn markup(text: &str) -> Vec<Vec<(Class, &str)>> {
    #[derive(PartialEq)]
    enum In {
        Text,
        Tag,
        Attrs,
        Value(char),
        Comment,
    }
    let mut at = In::Text;
    text.split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .map(|line| {
            let mut out = vec![];
            let mut from = 0;
            let mut i = 0;
            let class = |s: &In| match s {
                In::Text | In::Attrs => Class::Plain,
                In::Tag => Class::Keyword,
                In::Value(_) => Class::Str,
                In::Comment => Class::Comment,
            };
            while i < line.len() {
                let rest = &line[i..];
                let c = rest.chars().next().unwrap();
                // (the next state, whether `c` belongs to the current piece)
                let next = match at {
                    In::Text if rest.starts_with("<!--") => Some((In::Comment, false)),
                    In::Text if c == '<' && rest[1..].starts_with(|c: char| c.is_ascii_alphabetic() || "/!?".contains(c)) => Some((In::Tag, false)),
                    In::Tag if c == '>' => Some((In::Text, true)),
                    In::Tag if c.is_whitespace() && !line[from..i].starts_with("<!") => Some((In::Attrs, false)),
                    In::Attrs if c == '"' || c == '\'' => Some((In::Value(c), false)),
                    In::Attrs if c == '>' => {
                        push(&mut out, Class::Plain, &line[from..i]);
                        out.push((Class::Keyword, &line[i..i + 1]));
                        from = i + 1;
                        i += 1;
                        at = In::Text;
                        continue;
                    }
                    In::Value(q) if c == q => Some((In::Attrs, true)),
                    In::Comment if rest.starts_with("-->") => {
                        out.push((Class::Comment, &line[from..i + 3]));
                        i += 3;
                        from = i;
                        at = In::Text;
                        continue;
                    }
                    _ => None,
                };
                let step = c.len_utf8();
                if let Some((state, included)) = next {
                    let to = if included { i + step } else { i };
                    push(&mut out, class(&at), &line[from..to]);
                    from = to;
                    at = state;
                }
                i += step;
            }
            push(&mut out, class(&at), &line[from..]);
            out
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(text: &str, lang: &str) -> String {
        lines(text, lang)
            .unwrap()
            .iter()
            .map(|l| {
                l.iter()
                    .map(|(c, s)| match c {
                        Class::Plain => s.to_string(),
                        Class::Keyword => format!("[k {s}]"),
                        Class::Comment => format!("[c {s}]"),
                        Class::Str => format!("[s {s}]"),
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn marks_what_the_canvas_marks() {
        assert_eq!(show("let key = seed.derive(\"a \\\" b\"); // note", "rust"), "[k let] key = seed.derive([s \"a \\\" b\"]); [c // note]");
        assert_eq!(show("/* a\nb */ fn x<'a>() {}", "rust"), "[c /* a]\n[c b */] [k fn] x<'a>() {}");
        assert_eq!(
            show("def f():\n  \"\"\"doc\n  more\"\"\"\n  return x # y", "python"),
            "[k def] f():\n  [s \"\"\"doc]\n[s   more\"\"\"]\n  [k return] x [c # y]"
        );
        assert_eq!(show("SELECT a from t -- all", "sql"), "[k SELECT] a [k from] t [c -- all]");
        assert_eq!(show("<!doctype html>\n<p id=\"n\">0</p>", "html"), "[k <!doctype html>]\n[k <p] id=[s \"n\"][k >]0[k </p>]");
        assert_eq!(show("+a\n-b\n c", "diff"), "[k +a]\n[c -b]\n c");
        assert_eq!(show("#include <x>\nletter let_x", "c"), "[k #include] <x>\nletter let_x");
        assert!(lines("x", "text").is_none());
    }

    #[test]
    fn nothing_is_lost() {
        let odd = "a\r\n\"é\\\n'ü' /* 世\n界 */ <a b='c\n>d<!-- e\n--> ` \\";
        for l in ["rust", "js", "python", "go", "c", "java", "ruby", "sh", "sql", "json", "yaml", "toml", "css", "html", "diff"] {
            let back: Vec<String> = lines(odd, l).unwrap().iter().map(|l| l.iter().map(|(_, s)| *s).collect()).collect();
            assert_eq!(back.join("\n"), odd.replace("\r\n", "\n"), "{l}");
        }
    }
}
