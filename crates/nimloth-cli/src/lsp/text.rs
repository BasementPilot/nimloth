//! Texts of documents and places in them. Editors count lines from 0 and characters in units of UTF-16.

use std::ops::Range;

use super::json::Json;

/// The text of a document with the starts of its lines.
#[derive(Clone, Debug)]
pub(crate) struct Text {
    text: String,
    lines: Vec<usize>,
}

impl Text {
    pub fn new(text: String) -> Text {
        let ends = text.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i + 1);
        let lines = std::iter::once(0).chain(ends).collect();
        Text { text, lines }
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The text of a line without its end, counted from 0, and where it starts.
    fn line(&self, line: usize) -> (usize, &str) {
        let start = self.lines.get(line).copied().unwrap_or(self.text.len());
        let end = self.lines.get(line + 1).copied().unwrap_or(self.text.len());
        (start, self.text.get(start..end).unwrap_or_default().trim_end_matches(['\n', '\r']))
    }

    /// The offset of a place that an editor names.
    pub fn offset(&self, position: &Json) -> usize {
        let (start, text) = self.line(position.get("line").size().unwrap_or(0));
        let mut units = position.get("character").size().unwrap_or(0);
        for (i, c) in text.char_indices() {
            if units < c.len_utf16() {
                return start + i;
            }
            units -= c.len_utf16();
        }
        start + text.len()
    }

    /// The number of the line, from 0.
    pub fn line_of(&self, offset: usize) -> usize {
        self.lines.partition_point(|start| *start <= offset).saturating_sub(1)
    }

    fn position(&self, offset: usize) -> Json {
        let line = self.line_of(offset);
        let start = self.lines.get(line).copied().unwrap_or(0);
        let before = self.text.get(start..offset).unwrap_or_default();
        Json::map([("line", line.into()), ("character", before.encode_utf16().count().into())])
    }

    pub fn range(&self, range: &Range<usize>) -> Json {
        Json::map([("start", self.position(range.start)), ("end", self.position(range.end))])
    }

    /// The line `line`, counted from 1, without the white space around it.
    pub fn whole_line(&self, line: usize) -> Range<usize> {
        let (start, text) = self.line(line.saturating_sub(1));
        let indent = text.len() - text.trim_start().len();
        start + indent..start + text.trim_end().len().max(indent)
    }

    /// The word at a place, counted from 1 and with columns in characters.
    pub fn word(&self, line: usize, column: usize) -> Range<usize> {
        let (start, text) = self.line(line.saturating_sub(1));
        let from = text.char_indices().nth(column.saturating_sub(1)).map_or(text.len(), |(i, _)| i);
        start + from..start + from + word_length(text.get(from..).unwrap_or_default())
    }
}

/// How long the name at the start is, or one character.
pub(crate) fn name_length(text: &str) -> usize {
    let end = text.find(|c: char| !is_name_char(c)).unwrap_or(text.len());
    if end == 0 { text.chars().next().map_or(0, char::len_utf8) } else { end }
}

/// The same with the `$` of variables.
pub(crate) fn word_length(text: &str) -> usize {
    match text.strip_prefix('$').filter(|name| name.starts_with(is_name_char)) {
        Some(name) => 1 + name_length(name),
        None => name_length(text),
    }
}

/// Whether a character can be in names with prefixes.
pub(crate) fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ':')
}

/// The name around a place.
pub(crate) fn name_at(text: &str, offset: usize) -> Range<usize> {
    let before = text.get(..offset).unwrap_or_default();
    let start = before.trim_end_matches(is_name_char).len();
    let after = text.get(offset..).unwrap_or_default();
    start..offset + after.len() - after.trim_start_matches(is_name_char).len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places() {
        let text = Text::new("a\r\n\u{1F600}b c\n".to_owned());
        let place = |line: usize, character: usize| Json::map([("line", line.into()), ("character", character.into())]);
        assert_eq!(text.offset(&place(1, 2)), 7);
        assert_eq!(text.position(7), place(1, 2));
        assert_eq!(text.offset(&place(0, 9)), 1);
        assert_eq!(text.offset(&place(9, 9)), text.as_str().len());
        assert_eq!(text.word(2, 2), 7..8);
        assert_eq!(text.word(2, 4), 9..10);
        assert_eq!(text.whole_line(2), 3..10);
        assert_eq!(name_at("f($a:bc)", 5), 3..7);
    }
}
