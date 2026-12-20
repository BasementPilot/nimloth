//! What the text of queries and expressions declares, as far as one can see it without a parser: the text is often not
//! complete.

use std::ops::Range;

use super::text::{is_name_char, name_length};

/// A function or variable that a module declares.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Declaration {
    pub is_function: bool,
    /// Up to the next declaration.
    pub range: Range<usize>,
    pub name: Range<usize>,
    /// From the name to the body or value.
    pub head: Range<usize>,
    /// The names of the parameters, without `$`.
    pub params: Vec<Range<usize>>,
}

/// The same text with spaces in the place of comments.
fn without_comments(text: &str) -> String {
    let mut bytes = text.as_bytes().to_vec();
    let mut depth = 0_usize;
    let mut pos = 0;
    while pos < bytes.len() {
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
            quote @ ('"' | '\'') => rest.get(1..)?.find(quote).map_or(rest.len(), |i| i + 2),
            _ => name_length(rest),
        };
        self.pos = start + length;
        Some((start..self.pos, rest.get(..length)?))
    }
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
    Some(uri.trim_matches(['"', '\'']).to_owned())
}

/// The prefixes that a module declares, with their namespaces.
pub(crate) fn prefixes(text: &str) -> Vec<(String, String)> {
    let clean = without_comments(text);
    let mut found = Vec::new();
    for (start, _) in clean.match_indices("namespace") {
        let mut tokens = Tokens { text: &clean, pos: start };
        let parts: Vec<&str> = std::iter::from_fn(|| tokens.next().map(|t| t.1)).take(4).collect();
        if let ["namespace", prefix, "=", uri] = parts.as_slice() {
            if uri.starts_with(['"', '\'']) {
                found.push(((*prefix).to_owned(), uri.trim_matches(['"', '\'']).to_owned()));
            }
        }
    }
    found
}

/// The functions and variables that a module declares.
pub(crate) fn declarations(text: &str) -> Vec<Declaration> {
    let clean = without_comments(text);
    let is_word = |start: usize| !clean.get(..start).unwrap_or_default().ends_with(is_name_char);
    let starts: Vec<usize> = clean.match_indices("declare ").map(|(i, _)| i).filter(|i| is_word(*i)).collect();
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
    let colon = text.get(name.clone())?.trim_end_matches(':').len();
    let name = name.start..name.start + colon;
    Some(Declaration { is_function, range, head: name.start..head.max(name.end), name, params })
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
