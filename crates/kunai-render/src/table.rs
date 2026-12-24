//! Data pins: CSV, TSV and JSON rows as a table.

/// More rows than this are shown as source only: a table of that size is
/// slow to lay out and to sort in a page.
pub const MAX_ROWS: usize = 10_000;
const MAX_COLS: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

impl Table {
    /// Whether every filled cell of a column is a number: such columns are
    /// aligned right and sorted by value.
    pub fn numeric(&self, col: usize) -> bool {
        let mut any = false;
        for r in &self.rows {
            let c = r[col].trim();
            if c.is_empty() {
                continue;
            }
            if !number(c) {
                return false;
            }
            any = true;
        }
        any
    }
}

/// `1`, `-2.50`, `1e9`, `1,480`: what the page can sort by value.
fn number(s: &str) -> bool {
    let plain = s.replace(',', "");
    let grouped = !s.contains(',') || {
        let whole = s.trim_start_matches('-').split('.').next().unwrap_or("");
        let parts: Vec<&str> = whole.split(',').collect();
        parts[0].len() <= 3 && !parts[0].is_empty() && parts[1..].iter().all(|p| p.len() == 3)
    };
    grouped && plain.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '.') && plain.parse::<f64>().is_ok_and(f64::is_finite)
}

/// The rows of a data file, by its name or its content: `.csv` and `.tsv`
/// with a header row, or a JSON array of objects. `None` when it is not
/// one, or is too large to show as a table.
pub fn parse(name: &str, lang: &str, text: &str) -> Option<Table> {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    let t = match ext.as_deref() {
        Some("csv") => csv(text, ',')?,
        Some("tsv") => csv(text, '\t')?,
        _ if lang == "json" => json(text)?,
        _ => return None,
    };
    (!t.rows.is_empty() && t.rows.len() <= MAX_ROWS && !t.columns.is_empty() && t.columns.len() <= MAX_COLS).then_some(t)
}

/// RFC 4180, with either line end. Rows must all have the header's length:
/// a file that does not is shown as text, not guessed at.
fn csv(text: &str, sep: char) -> Option<Table> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rows: Vec<Vec<String>> = vec![];
    let mut row = vec![];
    let mut cell = String::new();
    let mut it = text.chars().peekable();
    let mut quoted = false;
    let mut fresh = true; // at the start of a cell
    while let Some(c) = it.next() {
        if quoted {
            match c {
                '"' if it.peek() == Some(&'"') => {
                    cell.push('"');
                    it.next();
                }
                '"' => quoted = false,
                c => cell.push(c),
            }
            continue;
        }
        match c {
            '"' if fresh => quoted = true,
            '\r' if it.peek() == Some(&'\n') => continue,
            '\n' => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
                if rows.len() > MAX_ROWS + 1 {
                    return None;
                }
            }
            c if c == sep => row.push(std::mem::take(&mut cell)),
            c => cell.push(c),
        }
        fresh = c == '\n' || c == sep;
    }
    if quoted {
        return None;
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    rows.retain(|r| r.len() > 1 || !r[0].is_empty());
    let mut it = rows.into_iter();
    let columns = it.next()?;
    let rows: Vec<_> = it.collect();
    rows.iter().all(|r| r.len() == columns.len()).then_some(Table { columns, rows })
}

/// An object with its keys in the order they were written.
struct Row(Vec<(String, serde_json::Value)>);

impl<'de> serde::Deserialize<'de> for Row {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Row;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut m: A) -> Result<Row, A::Error> {
                let mut out = vec![];
                while let Some(kv) = m.next_entry()? {
                    out.push(kv);
                }
                Ok(Row(out))
            }
        }
        d.deserialize_map(V)
    }
}

/// A JSON array of objects whose values are not themselves nested. The
/// columns are the keys, in the order they first appear.
fn json(text: &str) -> Option<Table> {
    use serde_json::Value;
    let items: Vec<Row> = serde_json::from_str(text).ok()?;
    let mut columns: Vec<String> = vec![];
    for i in &items {
        for (k, _) in &i.0 {
            if !columns.contains(k) {
                columns.push(k.clone());
                if columns.len() > MAX_COLS {
                    return None;
                }
            }
        }
    }
    let cell = |v: Option<&Value>| match v {
        None | Some(Value::Null) => Some(String::new()),
        Some(Value::String(s)) => Some(s.clone()),
        Some(v @ (Value::Bool(_) | Value::Number(_))) => Some(v.to_string()),
        Some(_) => None,
    };
    let rows = items
        .iter()
        .map(|i| columns.iter().map(|c| cell(i.0.iter().find(|(k, _)| k == c).map(|(_, v)| v))).collect::<Option<Vec<_>>>())
        .collect::<Option<Vec<_>>>()?;
    Some(Table { columns, rows })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_tsv_and_json_rows() {
        let t = parse("b.csv", "text", "repo,files\r\n\"a, \"\"b\"\"\",\"1,480\"\ntokio,812\n").unwrap();
        assert_eq!(t.columns, ["repo", "files"]);
        assert_eq!(t.rows, [["a, \"b\"", "1,480"], ["tokio", "812"]]);
        assert!(!t.numeric(0) && t.numeric(1));
        assert_eq!(parse("b.tsv", "text", "a\tb\n1\t2").unwrap().rows, [["1", "2"]]);
        let j = parse("x", "json", r#"[{"z": 1, "a": "x"}, {"a": null, "b": true}]"#).unwrap();
        assert_eq!(
            (j.columns, j.rows),
            (vec!["z".into(), "a".into(), "b".into()], vec![vec!["1".to_string(), "x".into(), "".into()], vec!["".into(), "".into(), "true".into()]])
        );
    }

    #[test]
    fn what_is_not_rows_stays_text() {
        for (n, l, t) in [
            ("a.csv", "text", "a,b\n1\n"),
            ("a.csv", "text", "a,\"b\n"),
            ("a.csv", "text", "only,a,header\n"),
            ("a.json", "json", "{\"a\": 1}"),
            ("a.json", "json", "[1, 2]"),
            ("a.json", "json", "[{\"a\": {\"b\": 1}}]"),
            ("a.txt", "text", "a,b\n1,2\n"),
        ] {
            assert_eq!(parse(n, l, t), None, "{t}");
        }
        assert_eq!(parse("a.csv", "text", &format!("a\n{}", "1\n".repeat(MAX_ROWS + 1))), None);
    }
}
