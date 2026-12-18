//! A JSON parser (RFC 7159) producing events, shared by `fn:parse-json`,
//! `fn:json-doc` and `fn:json-to-xml` (F&O 3.1 §17.5). It uses an
//! explicit stack, so deeply nested input cannot overflow the call stack.
//!
//! With the option `liberal` it also accepts what people write by hand:
//! comments (`//` and `/* */`), a comma after the last member, strings in
//! single quotes and keys without quotes.

use nimloth_xdm::chars::is_xml_char;
use nimloth_xdm::{Error, Result, XmlVersion};

/// One character of a JSON string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Unit {
    /// A character, and whether it was written as an escape sequence.
    Char(char, bool),
    /// An escape sequence for a code point that is not a character in the
    /// version of XML (including unpaired surrogates): the code point and the
    /// escape sequence as written.
    Invalid(u32, String),
}

/// A decoded JSON string.
pub(crate) type JsonString = Vec<Unit>;

/// A parse event.
#[derive(Debug)]
pub(crate) enum Event {
    StartObject,
    EndObject,
    StartArray,
    EndArray,
    Key(JsonString),
    String(JsonString),
    /// A number, as written.
    Number(String),
    Boolean(bool),
    Null,
}

fn syntax(message: impl Into<String>) -> Error {
    Error::new("FOJS0001", message.into())
}

/// Whether a character must be escaped in `escape` mode (§17.5.1).
pub(crate) fn is_special(c: char) -> bool {
    matches!(u32::from(c), 0..=0x1F | 0x7F..=0x9F) || c == '\\' || !is_xml_char(c)
}

/// The escape sequence for a special character.
pub(crate) fn escape_sequence(code: u32) -> String {
    match code {
        0x08 => "\\b".to_owned(),
        0x0C => "\\f".to_owned(),
        0x0A => "\\n".to_owned(),
        0x0D => "\\r".to_owned(),
        0x09 => "\\t".to_owned(),
        0x5C => "\\\\".to_owned(),
        c => format!("\\u{c:04X}"),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Container {
    Object,
    Array,
}

struct Parser<'a> {
    chars: Vec<char>,
    pos: usize,
    liberal: bool,
    version: XmlVersion,
    sink: &'a mut dyn FnMut(Event) -> Result<()>,
}

impl Parser<'_> {
    fn skip_whitespace(&mut self) {
        loop {
            match self.chars.get(self.pos) {
                Some(' ' | '\t' | '\n' | '\r') => self.pos += 1,
                Some('/') if self.liberal => match self.comment_end() {
                    Some(end) => self.pos = end,
                    None => return,
                },
                _ => return,
            }
        }
    }

    /// The position after the comment that starts here; `None` if there is
    /// none or it does not end.
    fn comment_end(&self) -> Option<usize> {
        let start = self.pos + 2;
        let text = self.chars.get(start..)?;
        match self.chars.get(self.pos + 1)? {
            '/' => Some(start + text.iter().position(|c| matches!(c, '\n' | '\r')).unwrap_or(text.len())),
            '*' => text.windows(2).position(|w| w == ['*', '/']).map(|i| start + i + 2),
            _ => None,
        }
    }

    /// Whether `c` starts a string.
    fn is_quote(&self, c: char) -> bool {
        c == '"' || self.liberal && c == '\''
    }

    fn expect_literal(&mut self, word: &str) -> Result<()> {
        for expected in word.chars() {
            if self.chars.get(self.pos) != Some(&expected) {
                return Err(syntax("invalid JSON literal"));
            }
            self.pos += 1;
        }
        Ok(())
    }

    fn hex4(&mut self) -> Result<u16> {
        let mut v: u16 = 0;
        for _ in 0..4 {
            let d = self
                .chars
                .get(self.pos)
                .and_then(|c| c.to_digit(16))
                .ok_or_else(|| syntax("invalid \\u escape in a JSON string"))?;
            v = v * 16 + d as u16;
            self.pos += 1;
        }
        Ok(v)
    }

    /// A string whose opening `quote` has been consumed.
    fn string(&mut self, quote: char) -> Result<JsonString> {
        let mut out = Vec::new();
        loop {
            let c = *self.chars.get(self.pos).ok_or_else(|| syntax("unterminated JSON string"))?;
            self.pos += 1;
            match c {
                c if c == quote => return Ok(out),
                '\\' => {
                    let escape_start = self.pos - 1;
                    let e = *self.chars.get(self.pos).ok_or_else(|| syntax("unterminated JSON string"))?;
                    self.pos += 1;
                    let ch = match e {
                        '"' => '"',
                        '\'' if self.liberal => '\'',
                        '\\' => '\\',
                        '/' => '/',
                        'b' => '\u{8}',
                        'f' => '\u{C}',
                        'n' => '\n',
                        'r' => '\r',
                        't' => '\t',
                        'u' => {
                            let unit = self.hex4()?;
                            if (0xD800..0xDC00).contains(&unit) {
                                // A high surrogate: combine with a following low one.
                                if self.chars.get(self.pos) == Some(&'\\') && self.chars.get(self.pos + 1) == Some(&'u')
                                {
                                    let save = self.pos;
                                    self.pos += 2;
                                    let low = self.hex4()?;
                                    if (0xDC00..0xE000).contains(&low) {
                                        let cp =
                                            0x10000 + ((u32::from(unit) - 0xD800) << 10) + (u32::from(low) - 0xDC00);
                                        out.push(Unit::Char(char::from_u32(cp).unwrap_or('\u{FFFD}'), true));
                                        continue;
                                    }
                                    self.pos = save;
                                }
                                let written: String = self.chars[escape_start..self.pos].iter().collect();
                                out.push(Unit::Invalid(u32::from(unit), written));
                                continue;
                            }
                            match char::from_u32(u32::from(unit)) {
                                Some(c) => c,
                                None => {
                                    let written: String = self.chars[escape_start..self.pos].iter().collect();
                                    out.push(Unit::Invalid(u32::from(unit), written));
                                    continue;
                                }
                            }
                        }
                        other => return Err(syntax(format!("invalid escape '\\{other}' in a JSON string"))),
                    };
                    if self.version.allows(ch) {
                        out.push(Unit::Char(ch, true));
                    } else {
                        let written: String = self.chars[escape_start..self.pos].iter().collect();
                        out.push(Unit::Invalid(u32::from(ch), written));
                    }
                }
                c if u32::from(c) < 0x20 => return Err(syntax("unescaped control character in a JSON string")),
                c => out.push(Unit::Char(c, false)),
            }
        }
    }

    fn number(&mut self) -> Result<String> {
        let start = self.pos;
        let digit = |p: &Parser<'_>| p.chars.get(p.pos).is_some_and(char::is_ascii_digit);
        if self.chars.get(self.pos) == Some(&'-') {
            self.pos += 1;
        }
        match self.chars.get(self.pos) {
            Some('0') => self.pos += 1,
            Some('1'..='9') => {
                while digit(self) {
                    self.pos += 1;
                }
            }
            _ => return Err(syntax("invalid JSON number")),
        }
        if self.chars.get(self.pos) == Some(&'.') {
            self.pos += 1;
            if !digit(self) {
                return Err(syntax("invalid JSON number"));
            }
            while digit(self) {
                self.pos += 1;
            }
        }
        if matches!(self.chars.get(self.pos), Some('e' | 'E')) {
            self.pos += 1;
            if matches!(self.chars.get(self.pos), Some('+' | '-')) {
                self.pos += 1;
            }
            if !digit(self) {
                return Err(syntax("invalid JSON number"));
            }
            while digit(self) {
                self.pos += 1;
            }
        }
        Ok(self.chars[start..self.pos].iter().collect())
    }

    /// Parses one value; containers push onto `stack`.
    fn value(&mut self, stack: &mut Vec<Container>) -> Result<()> {
        self.skip_whitespace();
        let c = *self.chars.get(self.pos).ok_or_else(|| syntax("unexpected end of JSON input"))?;
        match c {
            '{' => {
                self.pos += 1;
                stack.push(Container::Object);
                (self.sink)(Event::StartObject)
            }
            '[' => {
                self.pos += 1;
                stack.push(Container::Array);
                (self.sink)(Event::StartArray)
            }
            c if self.is_quote(c) => {
                self.pos += 1;
                let s = self.string(c)?;
                (self.sink)(Event::String(s))
            }
            't' => {
                self.expect_literal("true")?;
                (self.sink)(Event::Boolean(true))
            }
            'f' => {
                self.expect_literal("false")?;
                (self.sink)(Event::Boolean(false))
            }
            'n' => {
                self.expect_literal("null")?;
                (self.sink)(Event::Null)
            }
            '-' | '0'..='9' => {
                let n = self.number()?;
                (self.sink)(Event::Number(n))
            }
            other => Err(syntax(format!("unexpected character '{other}' in JSON input"))),
        }
    }

    fn key(&mut self) -> Result<()> {
        self.skip_whitespace();
        let key = match self.chars.get(self.pos).copied() {
            Some(c) if self.is_quote(c) => {
                self.pos += 1;
                self.string(c)?
            }
            Some(c) if self.liberal && is_name_start(c) => self.name(),
            _ => return Err(syntax("expected a string key in a JSON object")),
        };
        self.skip_whitespace();
        if self.chars.get(self.pos) != Some(&':') {
            return Err(syntax("expected ':' after a key in a JSON object"));
        }
        self.pos += 1;
        (self.sink)(Event::Key(key))
    }

    /// A key without quotes.
    fn name(&mut self) -> JsonString {
        let rest = self.chars.get(self.pos..).unwrap_or_default();
        let name: JsonString = rest
            .iter()
            .take_while(|c| is_name_start(**c) || c.is_alphanumeric())
            .map(|c| Unit::Char(*c, false))
            .collect();
        self.pos += name.len();
        name
    }

    fn document(&mut self) -> Result<()> {
        let mut stack: Vec<Container> = Vec::new();
        self.value(&mut stack)?;
        // Whether the container just opened is still empty.
        let mut fresh = !stack.is_empty();
        while let Some(top) = stack.last().copied() {
            self.skip_whitespace();
            let close = if top == Container::Object { '}' } else { ']' };
            let c = self.chars.get(self.pos).copied();
            if c == Some(close) {
                self.pos += 1;
                stack.pop();
                (self.sink)(if top == Container::Object { Event::EndObject } else { Event::EndArray })?;
                fresh = false;
                continue;
            }
            if !fresh {
                if c != Some(',') {
                    return Err(syntax(format!("expected ',' or '{close}' in JSON input")));
                }
                self.pos += 1;
                if self.liberal {
                    self.skip_whitespace();
                    if self.chars.get(self.pos) == Some(&close) {
                        // A comma after the last member.
                        continue;
                    }
                }
            }
            if top == Container::Object {
                self.key()?;
            }
            let depth = stack.len();
            self.value(&mut stack)?;
            fresh = stack.len() > depth;
        }
        self.skip_whitespace();
        if self.pos < self.chars.len() {
            return Err(syntax("unexpected content after the JSON value"));
        }
        Ok(())
    }
}

fn is_name_start(c: char) -> bool {
    c.is_alphabetic() || matches!(c, '_' | '$')
}

/// Parses `text`, sending events to `sink`; `liberal` allows extensions.
/// `version` says which characters strings can have.
pub(crate) fn parse(
    text: &str,
    liberal: bool,
    version: XmlVersion,
    sink: &mut dyn FnMut(Event) -> Result<()>,
) -> Result<()> {
    // A leading byte order mark is ignored.
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut parser = Parser { chars: text.chars().collect(), pos: 0, liberal, version, sink };
    parser.document().map_err(|e| {
        // Syntax errors say where in the JSON text they are.
        if e.is("FOJS0001") { syntax(format!("{} (JSON character {})", e.message(), parser.pos + 1)) } else { e }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(text: &str) -> Result<Vec<String>> {
        let mut out = Vec::new();
        parse(text, false, XmlVersion::V1_0, &mut |e| {
            out.push(format!("{e:?}"));
            Ok(())
        })?;
        Ok(out)
    }

    #[test]
    fn parses() {
        assert_eq!(events("[1, {\"a\": true}, null]").unwrap().len(), 8);
        assert_eq!(events("{}").unwrap().len(), 2);
        assert_eq!(events("[]").unwrap().len(), 2);
        assert_eq!(events(" 12.5e-3 ").unwrap(), vec!["Number(\"12.5e-3\")"]);
        let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
        assert_eq!(events(&deep).unwrap().len(), 200_000);
        for bad in
            ["", "[1,]", "{\"a\" 1}", "[1 2]", "01", "1.", "-", "\"a", "[\"\\x\"]", "{1:2}", "[1]]", "tru", "{,}"]
        {
            assert!(events(bad).unwrap_err().is("FOJS0001"), "{bad}");
        }
    }

    #[test]
    fn surrogates() {
        let mut units = Vec::new();
        parse("\"\\uD83D\\uDE00\\uD800x\"", false, XmlVersion::V1_0, &mut |e| {
            if let Event::String(s) = e {
                units = s;
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(
            units,
            vec![Unit::Char('\u{1F600}', true), Unit::Invalid(0xD800, "\\uD800".to_owned()), Unit::Char('x', false)]
        );
    }
}
