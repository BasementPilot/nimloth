//! A position within some input text.

use pegnix_xdm::chars::{is_name_char, is_name_start_char, is_xml_whitespace};

/// A cursor over the main document or over entity replacement text.
pub(crate) struct Cursor<'s> {
    pub text: &'s str,
    pub pos: usize,
    /// Whether this is the main document (positions map to line/column).
    pub is_main: bool,
}

impl<'s> Cursor<'s> {
    pub fn new(text: &'s str, is_main: bool) -> Self {
        Self { text, pos: 0, is_main }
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
        while self.peek().is_some_and(is_xml_whitespace) {
            self.pos += 1;
        }
        self.pos > start
    }

    /// Consumes an XML `Name`, if one starts here.
    pub fn name(&mut self) -> Option<&'s str> {
        let start = self.pos;
        match self.peek() {
            Some(c) if is_name_start_char(c) => self.pos += c.len_utf8(),
            _ => return None,
        }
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
