//! Just enough JSON to write results.

use std::fmt::{self, Display, Write};

pub enum Json {
    Bool(bool),
    Number(u64),
    Text(String),
    List(Vec<Json>),
    Object(Vec<(&'static str, Json)>),
}

impl Json {
    pub fn text(s: impl Into<String>) -> Json {
        Json::Text(s.into())
    }

    /// Addresses are written as text, because JSON numbers lose precision.
    pub fn address(a: u64) -> Json {
        Json::Text(format!("0x{a:x}"))
    }

    pub fn list<T>(items: impl IntoIterator<Item = T>, f: impl FnMut(T) -> Json) -> Json {
        Json::List(items.into_iter().map(f).collect())
    }

    fn write(&self, f: &mut fmt::Formatter, depth: usize) -> fmt::Result {
        let pad = "  ".repeat(depth + 1);
        let end = "  ".repeat(depth);
        match self {
            Json::Bool(b) => write!(f, "{b}"),
            Json::Number(n) => write!(f, "{n}"),
            Json::Text(s) => write_text(f, s),
            Json::List(items) if items.is_empty() => f.write_str("[]"),
            Json::List(items) => {
                f.write_str("[\n")?;
                for (i, item) in items.iter().enumerate() {
                    f.write_str(&pad)?;
                    item.write(f, depth + 1)?;
                    f.write_str(if i + 1 < items.len() { ",\n" } else { "\n" })?;
                }
                write!(f, "{end}]")
            }
            Json::Object(fields) => {
                f.write_str("{\n")?;
                for (i, (name, value)) in fields.iter().enumerate() {
                    write!(f, "{pad}\"{name}\": ")?;
                    value.write(f, depth + 1)?;
                    f.write_str(if i + 1 < fields.len() { ",\n" } else { "\n" })?;
                }
                write!(f, "{end}}}")
            }
        }
    }
}

fn write_text(f: &mut fmt::Formatter, s: &str) -> fmt::Result {
    f.write_char('"')?;
    for c in s.chars() {
        match c {
            '"' => f.write_str("\\\"")?,
            '\\' => f.write_str("\\\\")?,
            '\n' => f.write_str("\\n")?,
            '\t' => f.write_str("\\t")?,
            '\r' => f.write_str("\\r")?,
            c if c.is_control() => write!(f, "\\u{:04x}", c as u32)?,
            c => f.write_char(c)?,
        }
    }
    f.write_char('"')
}

impl Display for Json {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.write(f, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_text() {
        assert_eq!(Json::text("a\"\\\n\x01é").to_string(), r#""a\"\\\n\u0001é""#);
    }
}
