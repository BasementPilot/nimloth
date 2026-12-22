//! Value templates (§5.6): text with expressions in curly brackets.

use nimloth_xdm::Result;

use crate::tree::error;

/// A part of a value template.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Text(String),
    Expression(String),
}

/// Whether the text is the same in an attribute value template and outside.
pub(crate) fn is_fixed(value: &str) -> bool {
    !value.contains(['{', '}'])
}

/// Divides a value template into its parts. Expressions end at the first
/// `}` that is not in a string literal, a comment, or nested brackets.
pub(crate) fn parse(value: &str) -> Result<Vec<Part>> {
    let mut parts = Vec::new();
    let mut text = String::new();
    let mut rest = value;
    while let Some(at) = rest.find(['{', '}']) {
        let (before, after) = rest.split_at(at);
        text.push_str(before);
        if after.starts_with("{{") || after.starts_with("}}") {
            text.push_str(&after[..1]);
            rest = &after[2..];
            continue;
        }
        if after.starts_with('}') {
            return Err(error("XTSE0370", format!("unmatched '}}' in '{value}'")));
        }
        let inner = &after[1..];
        let end = expression_end(inner).ok_or_else(|| error("XTSE0350", format!("unmatched '{{' in '{value}'")))?;
        if !text.is_empty() {
            parts.push(Part::Text(std::mem::take(&mut text)));
        }
        parts.push(Part::Expression(inner[..end].to_owned()));
        rest = &inner[end + 1..];
    }
    text.push_str(rest);
    if !text.is_empty() {
        parts.push(Part::Text(text));
    }
    Ok(parts)
}

/// Where the bracket that closes the expression at the start of `text` is.
fn expression_end(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0_usize;
    let mut comments = 0_usize;
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        let next = bytes.get(i + 1);
        match b {
            b'(' if next == Some(&b':') => {
                comments += 1;
                i += 1;
            }
            b':' if comments > 0 && next == Some(&b')') => {
                comments -= 1;
                i += 1;
            }
            _ if comments > 0 => {}
            // A URI in brackets can have quotes.
            b'Q' if next == Some(&b'{') => i += text.get(i..)?.find('}')?,
            b'"' | b'\'' => {
                // A doubled delimiter starts another literal, with the same
                // effect.
                i += 1 + text.get(i + 1..)?.find(char::from(b))?;
            }
            b'{' => depth += 1,
            b'}' if depth == 0 => return Some(i),
            b'}' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    None
}

/// Whether an expression has nothing but whitespace and comments: then its
/// value is empty (§5.6.2).
pub(crate) fn is_blank(expression: &str) -> bool {
    let mut rest = expression.trim_start();
    let mut depth = 0_usize;
    while !rest.is_empty() {
        if rest.starts_with("(:") {
            depth += 1;
            rest = &rest[2..];
        } else if depth > 0 && rest.starts_with(":)") {
            depth -= 1;
            rest = &rest[2..];
        } else if depth > 0 || rest.starts_with(char::is_whitespace) {
            let mut chars = rest.chars();
            chars.next();
            rest = chars.as_str();
        } else {
            return false;
        }
    }
    depth == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Part {
        Part::Text(s.to_owned())
    }

    fn expression(s: &str) -> Part {
        Part::Expression(s.to_owned())
    }

    #[test]
    fn parts() {
        assert_eq!(parse("a{b}c").unwrap(), [text("a"), expression("b"), text("c")]);
        assert_eq!(parse("a{{b}}c").unwrap(), [text("a{b}c")]);
        assert_eq!(parse("{'}'}").unwrap(), [expression("'}'")]);
        assert_eq!(parse("{map{1:2}}").unwrap(), [expression("map{1:2}")]);
        assert_eq!(parse("{a(:}:)}").unwrap(), [expression("a(:}:)")]);
        assert_eq!(parse("{'it''s }'}x").unwrap(), [expression("'it''s }'"), text("x")]);
        assert_eq!(parse("").unwrap(), []);
    }

    #[test]
    fn unmatched() {
        assert!(parse("a}").unwrap_err().is("XTSE0370"));
        assert!(parse("{a").unwrap_err().is("XTSE0350"));
        assert!(parse("{'a}").unwrap_err().is("XTSE0350"));
    }

    #[test]
    fn blank() {
        assert!(is_blank(" ") && is_blank(" (: a (: b :) :) ") && is_blank(""));
        assert!(!is_blank("(: a :) b") && !is_blank("(: a"));
    }
}
