//! Reading and writing JSON, for the messages of editors.

use std::fmt::{self, Write};

/// How deep values can be in each other.
const MAX_DEPTH: usize = 128;

/// A JSON value.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Json {
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    List(Vec<Json>),
    Map(Vec<(String, Json)>),
}

impl Json {
    pub fn map<const N: usize>(entries: [(&str, Json); N]) -> Json {
        Json::Map(entries.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
    }

    /// The member `name` of an object, or `Null`.
    pub fn get(&self, name: &str) -> &Json {
        let found = match self {
            Json::Map(entries) => entries.iter().find(|(k, _)| k == name).map(|(_, v)| v),
            _ => None,
        };
        found.unwrap_or(&Json::Null)
    }

    /// The same for members of members, with `/` between the names.
    pub fn at(&self, path: &str) -> &Json {
        path.split('/').fold(self, Json::get)
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Json::Text(text) => Some(text),
            _ => None,
        }
    }

    pub fn list(&self) -> &[Json] {
        match self {
            Json::List(list) => list,
            _ => &[],
        }
    }

    pub fn flag(&self) -> bool {
        *self == Json::Bool(true)
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "lines and columns, which are clamped")]
    pub fn size(&self) -> Option<usize> {
        match self {
            Json::Number(number) if *number >= 0.0 => Some(*number as usize),
            _ => None,
        }
    }

    pub fn parse(text: &str) -> Option<Json> {
        let mut parser = Parser { text, pos: 0 };
        let value = parser.value(0)?;
        parser.space();
        (parser.pos == text.len()).then_some(value)
    }
}

impl From<&str> for Json {
    fn from(text: &str) -> Json {
        Json::Text(text.to_owned())
    }
}

impl From<String> for Json {
    fn from(text: String) -> Json {
        Json::Text(text)
    }
}

#[allow(clippy::cast_precision_loss, reason = "nothing is that large")]
impl From<usize> for Json {
    fn from(number: usize) -> Json {
        Json::Number(number as f64)
    }
}

impl fmt::Display for Json {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Json::Null => f.write_str("null"),
            Json::Bool(value) => write!(f, "{value}"),
            Json::Number(number) => write!(f, "{number}"),
            Json::Text(text) => string(text, f),
            Json::List(list) => {
                f.write_char('[')?;
                for (i, value) in list.iter().enumerate() {
                    if i > 0 {
                        f.write_char(',')?;
                    }
                    write!(f, "{value}")?;
                }
                f.write_char(']')
            }
            Json::Map(entries) => {
                f.write_char('{')?;
                for (i, (name, value)) in entries.iter().enumerate() {
                    if i > 0 {
                        f.write_char(',')?;
                    }
                    string(name, f)?;
                    write!(f, ":{value}")?;
                }
                f.write_char('}')
            }
        }
    }
}

fn string(text: &str, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_char('"')?;
    for c in text.chars() {
        match c {
            '"' => f.write_str("\\\"")?,
            '\\' => f.write_str("\\\\")?,
            '\n' => f.write_str("\\n")?,
            '\r' => f.write_str("\\r")?,
            '\t' => f.write_str("\\t")?,
            c if u32::from(c) < 0x20 => write!(f, "\\u{:04x}", u32::from(c))?,
            c => f.write_char(c)?,
        }
    }
    f.write_char('"')
}

struct Parser<'a> {
    text: &'a str,
    pos: usize,
}

impl Parser<'_> {
    fn rest(&self) -> &str {
        self.text.get(self.pos..).unwrap_or_default()
    }

    fn space(&mut self) {
        let rest = self.rest();
        self.pos += rest.len() - rest.trim_start_matches([' ', '\t', '\n', '\r']).len();
    }

    fn take(&mut self, token: &str) -> Option<()> {
        let found = self.rest().starts_with(token);
        self.pos += if found { token.len() } else { 0 };
        found.then_some(())
    }

    fn value(&mut self, depth: usize) -> Option<Json> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.space();
        match self.rest().bytes().next()? {
            b'{' => self.map(depth),
            b'[' => self.sequence(depth),
            b'"' => self.string().map(Json::Text),
            b't' => self.take("true").map(|()| Json::Bool(true)),
            b'f' => self.take("false").map(|()| Json::Bool(false)),
            b'n' => self.take("null").map(|()| Json::Null),
            _ => {
                let rest = self.rest();
                let end = rest.find(|c: char| !matches!(c, '0'..='9' | '+' | '-' | '.' | 'e' | 'E'));
                let number = rest.get(..end.unwrap_or(rest.len()))?;
                let value = number.parse().ok()?;
                self.pos += number.len();
                Some(Json::Number(value))
            }
        }
    }

    fn map(&mut self, depth: usize) -> Option<Json> {
        self.take("{")?;
        let mut entries = Vec::new();
        self.space();
        if self.take("}").is_some() {
            return Some(Json::Map(entries));
        }
        loop {
            self.space();
            let name = self.string()?;
            self.space();
            self.take(":")?;
            entries.push((name, self.value(depth + 1)?));
            self.space();
            if self.take(",").is_none() {
                return self.take("}").map(|()| Json::Map(entries));
            }
        }
    }

    fn sequence(&mut self, depth: usize) -> Option<Json> {
        self.take("[")?;
        let mut list = Vec::new();
        self.space();
        if self.take("]").is_some() {
            return Some(Json::List(list));
        }
        loop {
            list.push(self.value(depth + 1)?);
            self.space();
            if self.take(",").is_none() {
                return self.take("]").map(|()| Json::List(list));
            }
        }
    }

    fn string(&mut self) -> Option<String> {
        self.take("\"")?;
        let mut out = String::new();
        loop {
            let rest = self.rest();
            let end = rest.find(['"', '\\'])?;
            out.push_str(rest.get(..end)?);
            self.pos += end;
            if self.take("\"").is_some() {
                return Some(out);
            }
            self.take("\\")?;
            let escape = self.rest().chars().next()?;
            self.pos += escape.len_utf8();
            out.push(match escape {
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                'b' => '\u{8}',
                'f' => '\u{C}',
                'u' => self.escaped()?,
                other => other,
            });
        }
    }

    /// The character after `\u`. Halves of characters that stand alone are replaced.
    fn escaped(&mut self) -> Option<char> {
        let first = self.unit()?;
        if (0xD800..0xDC00).contains(&first) {
            let before = self.pos;
            if self.take("\\u").is_some() {
                let second = self.unit()?;
                if (0xDC00..0xE000).contains(&second) {
                    return char::from_u32(0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00));
                }
                self.pos = before;
            }
        }
        Some(char::from_u32(first).unwrap_or(char::REPLACEMENT_CHARACTER))
    }

    fn unit(&mut self) -> Option<u32> {
        let digits = self.rest().get(..4).filter(|d| d.bytes().all(|b| b.is_ascii_hexdigit()))?;
        let unit = u32::from_str_radix(digits, 16).ok()?;
        self.pos += 4;
        Some(unit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values() {
        let text = r#" {"a":[1,-2.5e1,true,null,"x\n\"\u00e4\ud83d\ude00\\"],"b":{}} "#;
        let value = Json::parse(text).unwrap();
        assert_eq!(value.get("a").list()[4], Json::from("x\n\"\u{E4}\u{1F600}\\"));
        assert_eq!(Json::parse(&value.to_string()), Some(value.clone()));
        assert_eq!((value.at("b/c").clone(), value.get("a").list()[0].size()), (Json::Null, Some(1)));
        assert_eq!(Json::parse(r#""\ud800x""#), Some(Json::from("\u{FFFD}x")));
        for bad in ["", "{", "[1,]", "1 2", "\"a", "{\"a\" 1}", "tru", "\"\\u12\"", &"[".repeat(500)] {
            assert_eq!(Json::parse(bad), None, "{bad}");
        }
    }
}
