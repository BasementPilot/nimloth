//! What the text of queries and expressions declares, as far as one can see it without a parser: the text is often not
//! complete.

use std::ops::Range;

use super::scan::unescape;
use super::text::{is_name_char, name_length};

/// A function or variable that a module declares.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Declaration {
    pub is_function: bool,
    /// With the semicolon at its end, or up to the next declaration if there is none.
    pub range: Range<usize>,
    pub name: Range<usize>,
    /// From the name to the body or value.
    pub head: Range<usize>,
    /// The names of the parameters, without `$`.
    pub params: Vec<Range<usize>>,
}

/// How long the literal is that starts with a quotation mark. It is only taken for one if it ends in the same line:
/// text in elements can have such characters as well.
fn literal_length(bytes: &[u8]) -> Option<usize> {
    let quote = bytes.first().filter(|b| matches!(b, b'"' | b'\''))?;
    let end = bytes.iter().skip(1).position(|b| b == quote || *b == b'\n')? + 1;
    (bytes.get(end) == Some(quote)).then_some(end + 1)
}

/// The same text with spaces in the place of comments.
fn without_comments(text: &str) -> String {
    let mut bytes = text.as_bytes().to_vec();
    let mut depth = 0_usize;
    let mut pos = 0;
    while pos < bytes.len() {
        if depth == 0 {
            if let Some(length) = bytes.get(pos..).and_then(literal_length) {
                pos += length;
                continue;
            }
        }
        let pair = bytes.get(pos..pos + 2);
        let step = if pair == Some(b"(:") {
            depth += 1;
            2
        } else if pair == Some(b":)") && depth > 0 {
            depth -= 1;
            if let Some(end) = bytes.get_mut(pos..pos + 2) {
                end.fill(b' ');
            }
            pos += 2;
            continue;
        } else {
            1
        };
        if depth > 0 {
            bytes.iter_mut().skip(pos).take(step).filter(|b| **b != b'\n').for_each(|b| *b = b' ');
        }
        pos += step;
    }
    // Comments begin and end between characters.
    String::from_utf8(bytes).unwrap_or_else(|_| text.to_owned())
}

/// Words and other characters, without white space.
struct Tokens<'a> {
    text: &'a str,
    pos: usize,
}

impl<'a> Tokens<'a> {
    fn next(&mut self) -> Option<(Range<usize>, &'a str)> {
        let rest = self.text.get(self.pos..)?;
        let start = self.pos + rest.len() - rest.trim_start().len();
        let rest = self.text.get(start..)?;
        let length = match rest.chars().next()? {
            quote @ ('"' | '\'') => {
                let mut end = 0;
                // Two of them stand for one that belongs to the text.
                while let Some(inner) = rest.get(end..).and_then(|r| r.strip_prefix(quote)) {
                    end = inner.find(quote).map_or(rest.len(), |i| end + i + 2);
                }
                end
            }
            _ => name_length(rest),
        };
        self.pos = start + length;
        Some((start..self.pos, rest.get(..length)?))
    }
}

/// The value of a string literal or URI, with what references stand for.
fn literal(token: &str) -> Option<String> {
    let quote = token.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let inner = token.strip_prefix(quote)?;
    let inner = inner.strip_suffix(quote).unwrap_or(inner);
    Some(unescape(&inner.replace(&format!("{quote}{quote}"), &quote.to_string())).0)
}

/// Where words are in a text.
fn words<'a>(text: &'a str, word: &'a str) -> impl Iterator<Item = usize> + 'a {
    let is_whole = move |start: &usize| {
        let after = text.get(start + word.len()..).unwrap_or_default();
        // It is something else in a string.
        !text.get(..*start).unwrap_or_default().ends_with(is_name_char) && after.starts_with(char::is_whitespace)
    };
    text.match_indices(word).map(|(start, _)| start).filter(is_whole)
}

/// The locations after `at` in `import module`.
pub(crate) fn module_locations(text: &str) -> Vec<String> {
    locations(text, "module")
}

/// The locations after `at` in `import schema`.
pub(crate) fn schema_locations(text: &str) -> Vec<String> {
    locations(text, "schema")
}

fn locations(text: &str, kind: &str) -> Vec<String> {
    let clean = without_comments(text);
    let mut found = Vec::new();
    for start in words(&clean, "import") {
        let mut tokens = Tokens { text: &clean, pos: start + "import".len() };
        let mut next = || tokens.next().map(|(_, token)| token);
        if next() != Some(kind) {
            continue;
        }
        let mut token = next();
        if token == Some("namespace") {
            // The prefix and `=`.
            next();
            next();
            token = next();
        } else if kind == "schema" && token == Some("default") {
            // `element namespace`
            next();
            next();
            token = next();
        }
        if token.and_then(literal).is_none() || next() != Some("at") {
            continue;
        }
        while let Some(location) = next().and_then(literal) {
            found.push(location.trim().to_owned());
            if next() != Some(",") {
                break;
            }
        }
    }
    found
}

/// The namespace of a library module, or `None` for a query.
pub(crate) fn library_namespace(text: &str) -> Option<String> {
    let clean = without_comments(text);
    let mut tokens = Tokens { text: &clean, pos: 0 };
    let mut token = tokens.next()?.1;
    if token == "xquery" {
        while token != ";" {
            token = tokens.next()?.1;
        }
        token = tokens.next()?.1;
    }
    if token != "module" || tokens.next()?.1 != "namespace" {
        return None;
    }
    tokens.next()?;
    let uri = (tokens.next()?.1 == "=").then(|| tokens.next())??.1;
    literal(uri)
}

/// The prefixes that a module declares, with their namespaces.
pub(crate) fn prefixes(text: &str) -> Vec<(String, String)> {
    let clean = without_comments(text);
    let mut found = Vec::new();
    for (start, _) in clean.match_indices("namespace") {
        let mut tokens = Tokens { text: &clean, pos: start };
        let parts: Vec<&str> = std::iter::from_fn(|| tokens.next().map(|t| t.1)).take(4).collect();
        if let ["namespace", prefix, "=", uri] = parts.as_slice() {
            found.extend(literal(uri).map(|uri| ((*prefix).to_owned(), uri)));
        }
    }
    found
}

/// The functions and variables that a module declares.
pub(crate) fn declarations(text: &str) -> Vec<Declaration> {
    let clean = without_comments(text);
    let starts: Vec<usize> = words(&clean, "declare").collect();
    let mut found = Vec::new();
    for (i, start) in starts.iter().enumerate() {
        let end = starts.get(i + 1).copied().unwrap_or(clean.len());
        let inside = clean.get(..end).unwrap_or_default();
        let range = *start..inside.trim_end().len();
        found.extend(declaration(inside, range));
    }
    found
}

fn declaration(text: &str, range: Range<usize>) -> Option<Declaration> {
    let mut tokens = Tokens { text, pos: range.start + "declare".len() };
    let is_function = loop {
        match tokens.next()?.1 {
            "function" => break true,
            "variable" => break false,
            // Annotations, which can have arguments.
            "%" => _ = tokens.next()?,
            "(" => while tokens.next()?.1 != ")" {},
            "updating" | "private" | "public" => {}
            _ => return None,
        }
    };
    if !is_function && tokens.next()?.1 != "$" {
        return None;
    }
    let name = tokens.next()?.0;
    let mut params = Vec::new();
    let mut depth = 0_usize;
    let mut head = name.end;
    while let Some((place, token)) = tokens.next() {
        match token {
            "(" => depth += 1,
            ")" => depth = depth.saturating_sub(1),
            "$" if depth == 1 => params.extend(tokens.next().map(|t| t.0)),
            "{" | ";" | "external" if depth == 0 => break,
            // `:=` after a name without space is a part of it.
            ":=" | ":" | "=" if depth == 0 => break,
            _ => {}
        }
        head = place.end;
    }
    let range = range.start..end_of_declaration(text, head).unwrap_or(range.end);
    let colon = text.get(name.clone())?.trim_end_matches(':').len();
    let name = name.start..name.start + colon;
    Some(Declaration { is_function, range, head: name.start..head.max(name.end), name, params })
}

/// Where the semicolon ends that is not in parentheses or braces.
fn end_of_declaration(text: &str, start: usize) -> Option<usize> {
    let mut tokens = Tokens { text, pos: start };
    let mut depth = 0_usize;
    loop {
        let (range, token) = tokens.next()?;
        match token {
            "(" | "{" | "[" => depth += 1,
            ")" | "}" | "]" => depth = depth.saturating_sub(1),
            ";" if depth == 0 => return Some(range.end),
            _ => {}
        }
    }
}

/// The part of a module with an offset that can bind variables for it: a declaration, or what comes after them.
pub(crate) fn part_at(text: &str, offset: usize) -> usize {
    let mut start = 0;
    for declaration in declarations(text) {
        if declaration.range.contains(&offset) {
            return declaration.range.start;
        }
        if declaration.range.end <= offset {
            start = start.max(declaration.range.end);
        }
    }
    start
}

/// The variables that an expression binds itself, with `let`, `for` and the like.
pub(crate) fn bindings(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    for (dollar, _) in text.match_indices('$') {
        let rest = text.get(dollar + 1..).unwrap_or_default();
        let length = rest.find(|c| !is_name_char(c)).unwrap_or(rest.len());
        let name = rest.get(..length).unwrap_or_default().trim_end_matches(':');
        let after = rest.get(name.len()..).unwrap_or_default().trim_start();
        let before = text.get(..dollar).unwrap_or_default().trim_end();
        let word = |word: &str| after.strip_prefix(word).is_some_and(|r| !r.starts_with(is_name_char));
        let is_declared = before.ends_with(['(', ',']) || ["let", "for"].iter().any(|w| before.ends_with(w));
        if !name.is_empty() && (after.starts_with(":=") || word("in") || is_declared && word("as")) {
            found.push(dollar + 1..dollar + 1 + name.len());
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modules() {
        let text = "xquery version '3.1'; (: a (: b :) module :)\nmodule namespace m = \"urn:m\";\n\
                    import module namespace n=\"urn:n\" at 'n.xqm';";
        assert_eq!(library_namespace(text).as_deref(), Some("urn:m"));
        assert_eq!(library_namespace("declare namespace a = 'b'; 1"), None);
        assert_eq!(library_namespace("(: \u{E4}"), None);
        assert_eq!(prefixes(text), [("m".into(), "urn:m".into()), ("n".into(), "urn:n".into())]);
    }

    #[test]
    fn what_modules_declare() {
        let text = "declare variable $m:a := 1;\n(: declare variable $no := 1; :)\n\
                    declare %private %an:x('declare') function m:f($x as xs:string, $y) as item()* { $x };\n\
                    declare variable $b external; declare function m:g(";
        let found = declarations(text);
        let names: Vec<_> = found.iter().map(|d| (d.is_function, &text[d.name.clone()])).collect();
        assert_eq!(names, [(false, "m:a"), (true, "m:f"), (false, "b"), (true, "m:g")]);
        assert_eq!(&text[found[1].head.clone()], "m:f($x as xs:string, $y) as item()*");
        assert_eq!(found[1].params.iter().map(|p| &text[p.clone()]).collect::<Vec<_>>(), ["x", "y"]);
        (0..text.len()).for_each(|end| _ = declarations(&text[..end]));
    }

    #[test]
    fn what_expressions_bind() {
        let text = "for $a in 1, $b as xs:int in 2 let $c:= $d return function($e as item()) { $a treat as x }";
        assert_eq!(bindings(text).iter().map(|r| &text[r.clone()]).collect::<Vec<_>>(), ["a", "b", "c", "e"]);
    }
}
