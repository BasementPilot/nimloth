//! Reading the structure of XML that is being written, and so is often not well-formed.

use std::collections::HashMap;
use std::ops::Range;

/// An attribute in a start tag.
#[derive(Clone, Debug)]
pub(crate) struct Attribute {
    pub name: Range<usize>,
    /// Without the quotation marks.
    pub value: Range<usize>,
}

/// An element.
#[derive(Clone, Debug)]
pub(crate) struct Element {
    /// With the start tag.
    pub start: usize,
    pub name: Range<usize>,
    pub attributes: Vec<Attribute>,
    /// Where the content starts.
    pub content: usize,
    /// After the end tag, or where the element ends without one.
    pub end: usize,
    pub parent: Option<usize>,
}

/// What is at a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    /// In the name of a start tag.
    ElementName(usize),
    /// In the name of an end tag of this element.
    EndTag(usize),
    /// In a start tag, where an attribute can be.
    AttributeName(usize),
    /// In the value of an attribute.
    Value(usize, usize),
    /// In the content of an element, or outside of all.
    Content(Option<usize>),
    /// In a comment or the like.
    Other,
}

/// The elements of a document, in their order.
#[derive(Clone, Debug, Default)]
pub(crate) struct Scan {
    pub text: String,
    pub elements: Vec<Element>,
    /// Comments, processing instructions and the like.
    pub others: Vec<Range<usize>>,
    /// The text in CDATA sections.
    sections: Vec<Range<usize>>,
    /// The names in end tags, with their element.
    ends: Vec<(Range<usize>, usize)>,
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

/// The length of a document type declaration at the start of a text. Comments, processing instructions and
/// strings in its internal subset can have brackets.
fn end_of_doctype(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let after = |i: usize, end: &str| text.get(i..)?.find(end).map(|found| i + found + end.len());
    let mut pos = "<!".len();
    let mut in_subset = false;
    // Whether this is between `<` and `>`, where strings can be.
    let mut in_markup = true;
    while let Some(byte) = bytes.get(pos) {
        let rest = bytes.get(pos..).unwrap_or_default();
        pos = match byte {
            b'<' if rest.starts_with(b"<!--") => after(pos + 4, "-->")?,
            b'<' if rest.starts_with(b"<?") => after(pos, "?>")?,
            b'"' if in_markup => after(pos + 1, "\"")?,
            b'\'' if in_markup => after(pos + 1, "'")?,
            b'>' if !in_subset => return Some(pos + 1),
            _ => {
                match byte {
                    b'<' => in_markup = true,
                    b'>' => in_markup = false,
                    b'[' if !in_subset => (in_subset, in_markup) = (true, false),
                    b']' if !in_markup => (in_subset, in_markup) = (false, true),
                    _ => {}
                }
                pos + 1
            }
        };
    }
    None
}

impl Scan {
    pub fn new(text: &str) -> Scan {
        let mut scan = Scan { text: text.to_owned(), ..Scan::default() };
        let bytes = text.as_bytes();
        let mut open: Vec<usize> = Vec::new();
        // How many elements of each name are open, as most end tags without one would be looked for in all of them.
        let mut names: HashMap<&str, usize> = HashMap::new();
        let mut had_doctype = false;
        let mut pos = 0;
        while let Some(found) = text.get(pos..).and_then(|rest| rest.find('<')) {
            let start = pos + found;
            let rest = text.get(start..).unwrap_or_default();
            let until = |end: &str| rest.find(end).map_or(text.len(), |i| start + i + end.len());
            if rest.starts_with("<!--") {
                pos = until("-->");
                scan.others.push(start..pos);
            } else if rest.starts_with("<![CDATA[") {
                pos = until("]]>");
                let inner = start + "<![CDATA[".len();
                let end = if rest.contains("]]>") { pos - "]]>".len() } else { pos };
                scan.others.extend([start..inner, end..pos]);
                scan.sections.push(inner..end);
            } else if rest.starts_with("<?") {
                pos = until("?>");
                scan.others.push(start..pos);
            } else if rest.starts_with("<!") {
                // The internal subset of a DTD is in brackets.
                let bracket = rest.find('>').and_then(|end| rest.get(..end)?.find('['));
                // There is no more than one, and the search for its end can go through the whole text.
                let end = if !had_doctype && rest.starts_with("<!DOCTYPE") {
                    had_doctype = true;
                    end_of_doctype(rest)
                } else {
                    None
                };
                pos = match (end, bracket) {
                    (Some(length), _) => start + length,
                    // It is not complete.
                    (None, Some(_)) => until("]>").max(start + 2),
                    (None, None) => until(">"),
                };
                scan.others.push(start..pos);
            } else if rest.starts_with("</") {
                let end = name_end(text, start + 2);
                let name = text.get(start + 2..end).unwrap_or_default();
                let close = text.get(end..).map_or(end, |r| end + r.len() - r.trim_start().len());
                pos = if bytes.get(close) == Some(&b'>') { close + 1 } else { end };
                // Elements that are not closed end with those around them.
                let is_open = names.get(name).is_some_and(|count| *count > 0);
                let matching = if is_open { open.iter().rposition(|i| scan.name(*i) == name) } else { None };
                let index = matching.and_then(|i| open.get(i).copied()).or(open.last().copied());
                scan.ends.extend(index.map(|i| (start + 2..end, i)));
                if let Some(depth) = matching {
                    for (i, index) in open.drain(depth..).enumerate() {
                        if let Some(element) = scan.elements.get_mut(index) {
                            let name = text.get(element.name.clone()).unwrap_or_default();
                            names.entry(name).and_modify(|count| *count -= 1);
                            element.end = if i == 0 { pos } else { start };
                        }
                    }
                }
            } else {
                let (element, is_empty) = tag(text, start, open.last().copied());
                pos = element.content;
                if !is_empty {
                    *names.entry(text.get(element.name.clone()).unwrap_or_default()).or_default() += 1;
                    open.push(scan.elements.len());
                }
                scan.elements.push(element);
            }
        }
        for index in open {
            if let Some(element) = scan.elements.get_mut(index) {
                element.end = text.len();
            }
        }
        scan
    }

    pub fn slice(&self, range: &Range<usize>) -> &str {
        self.text.get(range.clone()).unwrap_or_default()
    }

    /// The name of an element, as it is written.
    pub fn name(&self, element: usize) -> &str {
        self.elements.get(element).map_or("", |e| self.slice(&e.name))
    }

    /// The namespace and the local name.
    pub fn expanded(&self, element: usize) -> (String, &str) {
        let (prefix, local) = split(self.name(element));
        (self.namespace(Some(element), prefix).unwrap_or_default(), local)
    }

    /// The URI of a prefix where an element is; `""` is the default namespace.
    pub fn namespace(&self, element: Option<usize>, prefix: &str) -> Option<String> {
        let mut current = element;
        while let Some(element) = current.and_then(|i| self.elements.get(i)) {
            for attribute in &element.attributes {
                let declared = match self.slice(&attribute.name) {
                    "xmlns" => "",
                    name => match name.strip_prefix("xmlns:") {
                        Some(declared) => declared,
                        None => continue,
                    },
                };
                if declared == prefix {
                    return Some(unescape(self.slice(&attribute.value)).0);
                }
            }
            current = element.parent;
        }
        None
    }

    /// The prefixes that are declared where an element is.
    pub fn prefixes(&self, element: Option<usize>) -> Vec<(String, String)> {
        let mut found: Vec<(String, String)> = Vec::new();
        let mut current = element;
        while let Some(element) = current.and_then(|i| self.elements.get(i)) {
            for attribute in &element.attributes {
                if let Some(prefix) = self.slice(&attribute.name).strip_prefix("xmlns:") {
                    if !found.iter().any(|(known, _)| known == prefix) {
                        found.push((prefix.to_owned(), unescape(self.slice(&attribute.value)).0));
                    }
                }
            }
            current = element.parent;
        }
        found
    }

    pub fn attribute(&self, element: usize, name: &str) -> Option<&Attribute> {
        let element = self.elements.get(element)?;
        element.attributes.iter().find(|a| self.slice(&a.name) == name)
    }

    /// The value of an attribute, with what references stand for.
    pub fn value(&self, element: usize, name: &str) -> Option<String> {
        self.attribute(element, name).map(|a| unescape(self.slice(&a.value)).0)
    }

    pub fn children(&self, parent: Option<usize>) -> impl Iterator<Item = usize> + '_ {
        let first = parent.map_or(0, |p| p + 1);
        let end = parent.and_then(|p| self.elements.get(p)).map_or(usize::MAX, |p| p.end);
        let inside = self.elements.iter().enumerate().skip(first).take_while(move |(_, e)| e.start < end);
        inside.filter(move |(_, e)| e.parent == parent).map(|(i, _)| i)
    }

    /// The outermost element.
    pub fn root(&self) -> Option<usize> {
        (!self.elements.is_empty()).then_some(0)
    }

    /// The element and those around it, from the inside.
    pub fn around(&self, element: Option<usize>) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(element, |i| self.elements.get(*i).and_then(|e| e.parent))
    }

    /// The contents of processing instructions with this target.
    pub fn instructions(&self, target: &str) -> Vec<&str> {
        let inner = self.others.iter().filter_map(|range| self.slice(range).strip_prefix("<?"));
        inner
            .filter_map(|i| i.strip_prefix(target)?.strip_suffix("?>"))
            .filter(|i| i.starts_with([' ', '\n', '\r', '\t']))
            .collect()
    }

    /// The text around an offset in the content of an element: from the end of the child before it to the next markup.
    pub fn text_around(&self, element: usize, offset: usize) -> Range<usize> {
        let inner = self.children(Some(element)).filter_map(|i| self.elements.get(i)).map(|e| e.end);
        let start = inner.filter(|end| *end <= offset).max();
        let start = start.or(self.elements.get(element).map(|e| e.content)).unwrap_or(offset);
        let section = self.sections.iter().find(|s| s.start <= offset && offset <= s.end);
        let rest = self.text.get(offset..).unwrap_or_default();
        start..section.map_or_else(|| rest.find('<').map_or(self.text.len(), |i| offset + i), |s| s.end)
    }

    /// What is at an offset.
    pub fn place(&self, offset: usize) -> Place {
        if self.others.iter().any(|r| r.start < offset && offset < r.end) {
            return Place::Other;
        }
        if let Some((_, element)) = self.ends.iter().find(|(r, _)| r.start <= offset && offset <= r.end) {
            return Place::EndTag(*element);
        }
        let count = self.elements.partition_point(|e| e.start < offset);
        let Some(last) = count.checked_sub(1) else { return Place::Content(None) };
        // Without `>` the tag ends where the next begins.
        let is_inside = |e: &&Element| {
            offset < e.content || offset == e.content && !self.slice(&(e.start..e.content)).ends_with('>')
        };
        if let Some(element) = self.elements.get(last).filter(is_inside) {
            if offset <= element.name.end {
                return Place::ElementName(last);
            }
            let is_inside =
                |a: &Attribute| a.value.start <= offset && offset <= a.value.end && a.value.start > a.name.end;
            return match element.attributes.iter().position(is_inside) {
                Some(attribute) => Place::Value(last, attribute),
                None => Place::AttributeName(last),
            };
        }
        Place::Content(self.around(Some(last)).find(|i| self.elements.get(*i).is_some_and(|e| offset < e.end)))
    }
}

/// The prefix, or `""`, and the local name.
pub(crate) fn split(name: &str) -> (&str, &str) {
    name.split_once(':').unwrap_or(("", name))
}

fn name_end(text: &str, start: usize) -> usize {
    let rest = text.get(start..).unwrap_or_default();
    start + rest.find(|c: char| !nimloth::editor::is_name_char(c)).unwrap_or(rest.len())
}

/// The start tag at `start`, and whether the element is empty. A tag that is not complete ends where the next begins.
fn tag(text: &str, start: usize, parent: Option<usize>) -> (Element, bool) {
    let bytes = text.as_bytes();
    let name = start + 1..name_end(text, start + 1);
    let mut pos = name.end;
    let mut attributes = Vec::new();
    let is_empty = loop {
        match bytes.get(pos) {
            None | Some(b'<') => break false,
            Some(b'>') => {
                pos += 1;
                break false;
            }
            Some(b'/') if bytes.get(pos + 1) == Some(&b'>') => {
                pos += 2;
                break true;
            }
            Some(_) => {}
        }
        let end = name_end(text, pos);
        if end == pos {
            pos += text.get(pos..).and_then(|r| r.chars().next()).map_or(1, char::len_utf8);
            continue;
        }
        let name = pos..end;
        let skip = |mut p: usize| {
            while bytes.get(p).copied().is_some_and(is_space) {
                p += 1;
            }
            p
        };
        pos = end;
        let equals = skip(end);
        let mut value = end..end;
        if bytes.get(equals) == Some(&b'=') {
            let open = skip(equals + 1);
            pos = equals + 1;
            if let Some(quote @ (b'"' | b'\'')) = bytes.get(open).copied() {
                let rest = text.get(open + 1..).unwrap_or_default();
                // Without the second mark, the value ends with the line or the tag.
                let close = rest.find([char::from(quote), '<']).filter(|i| rest.as_bytes().get(*i) == Some(&quote));
                let close = close.unwrap_or_else(|| rest.find(['\n', '<', '>']).unwrap_or(rest.len()));
                value = open + 1..open + 1 + close;
                pos = value.end + usize::from(bytes.get(value.end) == Some(&quote));
            }
        }
        attributes.push(Attribute { name, value });
    };
    (Element { start, name, attributes, content: pos, end: pos, parent }, is_empty)
}

/// Replaces references as in a value of an attribute. The second part has the offset of every byte of the result, and
/// that of its end.
pub(crate) fn unescape(raw: &str) -> (String, Vec<usize>) {
    let mut out = String::with_capacity(raw.len());
    let mut offsets = Vec::with_capacity(raw.len() + 1);
    let mut pos = 0;
    while let Some(c) = raw.get(pos..).and_then(|r| r.chars().next()) {
        let (replaced, length) = match c {
            '&' => reference(raw.get(pos..).unwrap_or_default()).unwrap_or((c, 1)),
            '\r' if raw.as_bytes().get(pos + 1) == Some(&b'\n') => (' ', 2),
            '\n' | '\t' | '\r' => (' ', 1),
            c => (c, c.len_utf8()),
        };
        out.push(replaced);
        offsets.resize(out.len(), pos);
        pos += length;
    }
    offsets.push(raw.len());
    (out, offsets)
}

fn reference(text: &str) -> Option<(char, usize)> {
    let end = text.bytes().take(12).position(|b| b == b';')?;
    let name = text.get(1..end)?;
    let c = match name {
        "lt" => '<',
        "gt" => '>',
        "amp" => '&',
        "quot" => '"',
        "apos" => '\'',
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix('x') {
                Some(digits) => u32::from_str_radix(digits, 16),
                None => number.parse(),
            };
            char::from_u32(code.ok()?)?
        }
    };
    Some((c, end + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_documents() {
        let text = "<?x y?><a xmlns='u' xmlns:p=\"v\"><!-- <c> --><p:b k='1 &lt; 2'/>t<b><![CDATA[<z>]]></b></a>";
        let scan = Scan::new(text);
        assert_eq!((0..3).map(|i| scan.name(i)).collect::<Vec<_>>(), ["a", "p:b", "b"]);
        assert_eq!(scan.expanded(1), ("v".to_owned(), "b"));
        assert_eq!(scan.expanded(2), ("u".to_owned(), "b"));
        assert_eq!(scan.value(1, "k").as_deref(), Some("1 < 2"));
        assert_eq!(scan.children(Some(0)).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(scan.elements[0].end, text.len());
        assert_eq!(scan.instructions("x"), [" y"]);
        let place = |part: &str| scan.place(text.find(part).unwrap() + 1);
        assert_eq!(place("p:b k"), Place::ElementName(1));
        assert_eq!(place("1 &"), Place::Value(1, 0));
        assert_eq!(place(" k="), Place::AttributeName(1));
        assert_eq!(place("t<b"), Place::Content(Some(0)));
        assert_eq!(place("<c>"), Place::Other);
        assert_eq!(scan.place(text.len() - 1), Place::EndTag(0));
    }

    #[test]
    fn documents_that_are_being_written() {
        let scan = Scan::new("<a><b x='1><c/></b><d y=\n<e></a>");
        let names: Vec<_> = (0..scan.elements.len()).map(|i| scan.name(i)).collect();
        assert_eq!(names, ["a", "b", "c", "d", "e"]);
        assert_eq!(scan.elements[2].parent, Some(1));
        assert_eq!(scan.elements[4].parent, Some(3));
        assert_eq!(scan.place(scan.text.find('1').unwrap()), Place::Value(1, 0));
        let text = "<a><";
        assert_eq!(Scan::new(text).place(text.len()), Place::ElementName(1));
        let text = "<a><b c='";
        assert_eq!(Scan::new(text).place(text.len()), Place::Value(1, 0));
        let text = "<a><b>x</";
        assert_eq!(Scan::new(text).place(text.len()), Place::EndTag(1));
        for end in 0..60 {
            let text = "<!DOCTYPE a [<!ENTITY b 'c'>]><a b='\u{E4}' c=\"x&#x41;&amp;\">\u{1F600}<!--";
            let Some(part) = text.get(..end) else { continue };
            let scan = Scan::new(part);
            (0..=end).for_each(|i| _ = scan.place(i));
        }
    }

    #[test]
    fn references_and_their_places() {
        let (text, offsets) = unescape("a &lt; &#x62;\r\nc &x");
        assert_eq!(text, "a < b c &x");
        assert_eq!(offsets, [0, 1, 2, 6, 7, 13, 15, 16, 17, 18, 19]);
    }
}
