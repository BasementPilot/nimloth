//! Pointers into documents (XPointer Framework with the scheme `element()`)
//! and into texts (RFC 5147).

use std::ops::Range;

use nimloth_xdm::chars::{is_qname, is_xml_whitespace};

use super::{Document, Node, NodeKind, Result, WorkBudget, is_ncname};

/// The element that a pointer of the XPointer Framework identifies in a document:
/// an ID, or parts with the scheme `element()`. Parts of other schemes are
/// passed over.
///
/// The inner result is an error if `pointer` is not a pointer.
///
/// # Errors
///
/// When the steps of `budget` are used up.
pub fn find_by_pointer(
    pointer: &str,
    document: &Document,
    budget: &WorkBudget,
) -> Result<std::result::Result<Option<Node>, String>> {
    if is_ncname(pointer) {
        return Ok(Ok(document.element_with_id(pointer)));
    }
    let Some(parts) = parts(pointer) else {
        return Ok(Err(format!("'{pointer}' is not a pointer")));
    };
    // The first part that identifies something counts (§3.3). Those of other
    // schemes are passed over; `xmlns()` is of no use to `element()`.
    for (_, data) in parts.iter().filter(|(scheme, _)| *scheme == "element") {
        let Some((id, steps)) = element_scheme(data) else {
            return Ok(Err(format!("'element({data})' is not a pointer")));
        };
        if let Some(element) = follow(document, id, &steps, budget)? {
            return Ok(Ok(Some(element)));
        }
    }
    Ok(Ok(None))
}

/// The parts of a scheme-based pointer with their data (§3.1).
fn parts(pointer: &str) -> Option<Vec<(&str, String)>> {
    let mut parts = Vec::new();
    let mut rest = pointer;
    while !rest.is_empty() {
        let (scheme, after) = rest.split_once('(')?;
        if !is_qname(scheme) {
            return None;
        }
        let mut data = String::new();
        let mut open = 1_usize;
        let mut chars = after.char_indices();
        let end = loop {
            match chars.next()? {
                (_, '^') => match chars.next()? {
                    (_, c @ ('(' | ')' | '^')) => data.push(c),
                    _ => return None,
                },
                (i, ')') if open == 1 => break i,
                (_, c) => {
                    match c {
                        '(' => open += 1,
                        ')' => open -= 1,
                        _ => {}
                    }
                    data.push(c);
                }
            }
        };
        parts.push((scheme, data));
        let next = &after[end + 1..];
        rest = next.trim_start_matches(is_xml_whitespace);
        // White space is only there between parts.
        if rest.is_empty() && !next.is_empty() {
            return None;
        }
    }
    (!parts.is_empty()).then_some(parts)
}

/// The ID and the child sequence of `element()`.
fn element_scheme(data: &str) -> Option<(Option<&str>, Vec<usize>)> {
    let (id, sequence) = match data.split_once('/') {
        Some((id, sequence)) => (id, sequence.split('/').collect()),
        None => (data, Vec::new()),
    };
    let sequence_alone = id.is_empty() && !sequence.is_empty();
    if !sequence_alone && !is_ncname(id) {
        return None;
    }
    let step = |step: &str| {
        let valid = step.bytes().all(|b| b.is_ascii_digit()) && !step.is_empty() && !step.starts_with('0');
        // No element has as many children as those that are too large.
        valid.then(|| step.parse().unwrap_or(usize::MAX))
    };
    let steps = sequence.into_iter().map(step).collect::<Option<Vec<usize>>>()?;
    Some((Some(id).filter(|id| !id.is_empty()), steps))
}

fn follow(document: &Document, id: Option<&str>, steps: &[usize], budget: &WorkBudget) -> Result<Option<Node>> {
    let mut node = match id {
        Some(id) => match document.element_with_id(id) {
            Some(element) => element,
            None => return Ok(None),
        },
        None => document.root(),
    };
    for &step in steps {
        let mut left = step;
        let mut children = node.children();
        node = loop {
            budget.spend(1)?;
            let Some(child) = children.next() else { return Ok(None) };
            if child.kind() == NodeKind::Element {
                left -= 1;
                if left == 0 {
                    break child;
                }
            }
        };
    }
    Ok(Some(node))
}

/// The range of `text` that a fragment identifier of RFC 5147 stands for.
/// One with a wrong syntax is ignored (§4.4), so that all of the text is
/// meant. It is an error if the text is not as long as the identifier says.
pub(super) fn text_range(text: &str, id: &str, encoding: &str) -> std::result::Result<Range<usize>, String> {
    let Some(fragment) = text_fragment(id, encoding) else { return Ok(0..text.len()) };
    if fragment.length.is_some_and(|length| length != units(text).count()) {
        return Err(format!("the text is not as long as '{id}' says, so it has changed"));
    }
    // The offsets at which characters or lines begin. Positions beyond them
    // mean the end (§4.2).
    let (from, to) = (fragment.from, fragment.to);
    let mut starts: Box<dyn Iterator<Item = usize>> = if fragment.lines {
        let ends = units(text).filter(|unit| text[unit.clone()].starts_with(['\r', '\n'])).map(|unit| unit.end);
        Box::new(std::iter::once(0).chain(ends))
    } else {
        Box::new(units(text).map(|unit| unit.start))
    };
    let start = starts.nth(from).unwrap_or(text.len());
    let end = match to {
        None => text.len(),
        Some(to) if to == from => start,
        Some(to) => starts.nth(to - from - 1).unwrap_or(text.len()),
    };
    Ok(start..end)
}

/// The characters of a text. Every line ending is one (§4.1).
fn units(text: &str) -> impl Iterator<Item = Range<usize>> {
    let mut chars = text.char_indices().peekable();
    std::iter::from_fn(move || {
        let (start, c) = chars.next()?;
        let mut end = start + c.len_utf8();
        if c == '\r' && chars.next_if(|(_, next)| *next == '\n').is_some() {
            end += 1;
        }
        Some(start..end)
    })
}

#[derive(Debug, PartialEq)]
struct TextFragment {
    /// Whether the positions are those of lines.
    lines: bool,
    from: usize,
    to: Option<usize>,
    /// The length that the text must have.
    length: Option<usize>,
}

fn text_fragment(id: &str, encoding: &str) -> Option<TextFragment> {
    let mut parts = id.split(';');
    let first = parts.next()?;
    let (lines, range) = match (first.strip_prefix("char="), first.strip_prefix("line=")) {
        (Some(range), _) => (false, range),
        (_, Some(range)) => (true, range),
        _ => return None,
    };
    let (from, to) = match range.split_once(',') {
        None => (number(range)?, Some(number(range)?)),
        Some(("", to)) => (0, Some(number(to)?)),
        Some((from, "")) => (number(from)?, None),
        Some((from, to)) => (number(from)?, Some(number(to)?)),
    };
    if to.is_some_and(|to| to < from) {
        return None;
    }
    let mut length = None;
    for check in parts {
        let (name, value) = check.split_once('=')?;
        let (value, charset) = match value.split_once(',') {
            Some((value, charset)) => (value, Some(charset)),
            None => (value, None),
        };
        match name {
            "length" => {
                let value = number(value)?;
                // It depends on the encoding (§3.1).
                if charset.is_none_or(|charset| charset.eq_ignore_ascii_case(encoding)) {
                    length = Some(value);
                }
            }
            // Clients need not check it (§4.3).
            "md5" if value.len() != 32 || !value.bytes().all(|b| b.is_ascii_hexdigit()) => return None,
            _ => {}
        }
    }
    Some(TextFragment { lines, from, to, length })
}

fn number(digits: &str) -> Option<usize> {
    let valid = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    valid.then(|| digits.parse().unwrap_or(usize::MAX))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn fragments_of_texts() {
        let text = "one\r\ntwo\nthree";
        let range = |id: &str| text_range(text, id, "UTF-8").map(|range| &text[range]);
        for (id, expected) in [
            ("char=0,3", "one"),
            ("char=3,5", "\r\nt"),
            ("char=,1", "o"),
            ("char=8,", "three"),
            ("char=2", ""),
            ("char=99", ""),
            ("char=9,99999999999999999999999", "hree"),
            ("line=0,1", "one\r\n"),
            ("line=,2", "one\r\ntwo\n"),
            ("line=1,", "two\nthree"),
            ("line=2,3", "three"),
            ("line=3,4", ""),
            ("line=1", ""),
            ("char=0,3;length=13", "one"),
            ("char=0,3;length=13,utf-8", "one"),
            // The length is for another encoding.
            ("char=0,3;length=99,UTF-16", "one"),
            ("char=0,3;md5=d41d8cd98f00b204e9800998ecf8427e", "one"),
            ("char=0,3;sha1=x", "one"),
            // Syntax errors.
            ("char=3,1", text),
            ("char=", text),
            ("char=,", text),
            ("char=-1", text),
            ("word=1", text),
            ("char=0,3;length=x", text),
            ("char=0,3;md5=1", text),
            ("char=0,3;", text),
            ("", text),
        ] {
            assert_eq!(range(id).unwrap(), expected, "{id}");
        }
        assert!(range("char=0,3;length=12").is_err());
        assert_eq!(text_range("a\n", "line=1,2", "UTF-8").unwrap(), 2..2);
        assert_eq!(text_range("", "line=0,1", "UTF-8").unwrap(), 0..0);
    }

    #[test]
    fn parts_of_pointers() {
        let names = |p: &str| parts(p).map(|p| p.into_iter().map(|(s, d)| format!("{s}:{d}")).collect::<Vec<_>>());
        assert_eq!(names("element(/1)").unwrap(), ["element:/1"]);
        assert_eq!(names("x(a(b)c) y:z(^(^)^^)").unwrap(), ["x:a(b)c", "y:z:()^"]);
        assert_eq!(names("a()b()").unwrap(), ["a:", "b:"]);
        for wrong in ["", "a", "a(", "a(b", "a(^b)", "a() ", "1()", "a()b", "(b)", "a((b)"] {
            assert_eq!(names(wrong), None, "{wrong}");
        }
        assert_eq!(element_scheme("a/2/3"), Some((Some("a"), vec![2, 3])));
        assert_eq!(element_scheme("a"), Some((Some("a"), vec![])));
        assert_eq!(element_scheme("/1"), Some((None, vec![1])));
        for wrong in ["", "/", "/0", "/1/", "a/", "/a", "/01", "/+1", "1/1", "/1 "] {
            assert_eq!(element_scheme(wrong), None, "{wrong}");
        }
    }
}
