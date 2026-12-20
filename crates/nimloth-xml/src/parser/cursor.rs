//! A position within some input text.

use std::sync::Arc;

use nimloth_xdm::chars::{is_name_char, is_name_start_char};

/// Where the text of a cursor comes from, for error messages.
#[derive(Clone)]
pub(crate) enum Origin {
    /// The document entity.
    Main,
    /// The replacement text of an internal entity.
    Internal,
    /// An external entity after its text declaration.
    External { uri: Arc<str>, skipped_lines: usize },
    /// A declaration of an external entity after the expansion of
    /// parameter entities.
    Expanded(Arc<str>),
}

/// A cursor over the main document or over entity replacement text.
pub(crate) struct Cursor<'s> {
    pub text: &'s str,
    pub pos: usize,
    pub origin: Origin,
}

impl<'s> Cursor<'s> {
    pub fn new(text: &'s str, origin: Origin) -> Self {
        Self { text, pos: 0, origin }
    }

    /// Whether this is the main document (positions map to line/column).
    pub fn is_main(&self) -> bool {
        matches!(self.origin, Origin::Main)
    }

    pub fn rest(&self) -> &'s str {
        &self.text[self.pos..]
    }

    pub fn at_end(&self) -> bool {
        self.pos >= self.text.len()
    }

    pub fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    pub fn starts_with(&self, s: &str) -> bool {
        self.rest().starts_with(s)
    }

    pub fn eat(&mut self, s: &str) -> bool {
        if self.starts_with(s) {
            self.pos += s.len();
            true
        } else {
            false
        }
    }

    pub fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    /// Skips XML whitespace; returns whether any was skipped.
    pub fn skip_ws(&mut self) -> bool {
        let start = self.pos;
        let is_space = |b: &u8| matches!(b, b' ' | b'\t' | b'\r' | b'\n');
        self.pos += self.rest().bytes().take_while(is_space).count();
        self.pos > start
    }

    /// Consumes an XML `Name`, if one starts here.
    pub fn name(&mut self) -> Option<&'s str> {
        let start = self.pos;
        match self.rest().as_bytes().first() {
            Some(b'a'..=b'z' | b'A'..=b'Z' | b'_' | b':') => self.pos += 1,
            _ => match self.peek() {
                Some(c) if is_name_start_char(c) => self.pos += c.len_utf8(),
                _ => return None,
            },
        }
        let ascii = |b: u8| matches!(b, b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b':');
        let rest = self.rest();
        self.pos += rest.bytes().position(|b| !ascii(b)).unwrap_or(rest.len());
        while let Some(c) = self.peek() {
            if is_name_char(c) {
                self.pos += c.len_utf8();
            } else {
                break;
            }
        }
        Some(&self.text[start..self.pos])
    }

    /// Consumes text up to (not including) `delimiter`.
    pub fn until(&mut self, delimiter: &str) -> Option<&'s str> {
        let i = self.rest().find(delimiter)?;
        let s = &self.rest()[..i];
        self.pos += i;
        Some(s)
    }
}
