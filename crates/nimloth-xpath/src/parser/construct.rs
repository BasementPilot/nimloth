//! Node constructors, string constructors and the expressions in braces
//! that only XQuery has (XQuery 3.1 §3.9, §3.10, §3.13, §3.21, §3.22).
//!
//! The text of direct constructors has no tokens. It is read from the
//! source, and the tokens go on after it.

use std::collections::HashSet;
use std::sync::Arc;

use nimloth_xdm::chars::{
    collapse_whitespace, is_ncname_char, is_ncname_start_char, is_xml_whitespace, trim_xml_whitespace,
};
use nimloth_xdm::{Error, QName, Result, Span, XmlVersion, namespaces};

use super::Parser;
use super::names::NameKind;
use crate::ast::query::{ConstructorName, Namespace, Part, QueryExpr, ValidationMode};
use crate::ast::{Expr, ExprKind};
use crate::lexer::{Sym, Tok};

/// Namespaces whose names are reserved (§4.18).
pub(super) const RESERVED_NAMESPACES: &[&str] = &[
    namespaces::XML,
    namespaces::XS,
    namespaces::XSI,
    namespaces::FN,
    namespaces::MATH,
    namespaces::MAP,
    namespaces::ARRAY,
    QUERY_NAMESPACE,
];

/// The namespace of unprefixed annotations and options.
pub(super) const QUERY_NAMESPACE: &str = "http://www.w3.org/2012/xquery";

pub(super) fn query(expr: QueryExpr, span: Span) -> Expr {
    Expr::new(ExprKind::Query(Box::new(expr)), span)
}

fn error(code: &str, message: impl Into<String>, start: usize, end: usize) -> Error {
    Error::new(code, message).with_span(Span::new(start, end))
}

/// The start tag of a direct element constructor.
struct StartTag {
    namespaces: Vec<Namespace>,
    attributes: Vec<(QName, Vec<Part>)>,
    /// Whether an expression was read before all declarations were known.
    early: bool,
}

/// Text of a constructor until something else follows.
struct Text {
    text: String,
    /// Whether it can be boundary whitespace: no references and no CDATA.
    plain: bool,
}

impl Text {
    fn new() -> Self {
        Self { text: String::new(), plain: true }
    }

    /// Ends the text; whitespace between tags only counts if `preserve`.
    fn finish(&mut self, parts: &mut Vec<Part>, preserve: bool) {
        let text = std::mem::replace(self, Self::new());
        let boundary = text.plain && !preserve && text.text.chars().all(is_xml_whitespace);
        if !text.text.is_empty() && !boundary {
            parts.push(Part::Text(Arc::from(text.text)));
        }
    }
}

impl Parser<'_> {
    /// Whether a computed constructor or `ordered`/`unordered` starts here.
    pub(super) fn at_constructor(&self) -> bool {
        let Tok::Name(name) = self.peek() else { return false };
        let brace = |tok: &Tok| *tok == Tok::Sym(Sym::LBrace);
        match name.as_str() {
            "document" | "text" | "comment" | "ordered" | "unordered" => brace(self.peek_at(1)),
            "element" | "attribute" => {
                brace(self.peek_at(1)) || (Self::is_eqname(self.peek_at(1)) && brace(self.peek_at(2)))
            }
            "processing-instruction" | "namespace" => {
                brace(self.peek_at(1)) || (matches!(self.peek_at(1), Tok::Name(_)) && brace(self.peek_at(2)))
            }
            _ => false,
        }
    }

    /// Whether `validate` or a pragma starts here.
    pub(super) fn at_value_expr(&self) -> bool {
        if self.at_sym(Sym::Pragma) {
            return true;
        }
        self.at_keyword("validate")
            && match self.peek_at(1) {
                Tok::Sym(Sym::LBrace) => true,
                Tok::Name(n) if n == "lax" || n == "strict" => *self.peek_at(2) == Tok::Sym(Sym::LBrace),
                Tok::Name(n) if n == "type" => Self::is_eqname(self.peek_at(2)),
                _ => false,
            }
    }

    /// `ValidateExpr | ExtensionExpr`
    #[inline(never)]
    pub(super) fn value_expr(&mut self) -> Result<Expr> {
        let start = self.span();
        if self.at_sym(Sym::Pragma) {
            return self.extension_expr();
        }
        self.advance();
        let how = match self.peek().clone() {
            Tok::Name(n) if n == "lax" => {
                self.advance();
                ValidationMode::Lax
            }
            Tok::Name(n) if n == "type" => {
                self.advance();
                let span = self.span();
                let name = self.eqname(NameKind::Element)?;
                match self.context.schema_type(&name) {
                    Some(ty) => ValidationMode::Type(ty),
                    None if self.lenient > 0 => ValidationMode::Lax,
                    None => {
                        return Err(Error::new("XQST0104", format!("there is no type {name}")).with_span(span));
                    }
                }
            }
            other => {
                if matches!(other, Tok::Name(_)) {
                    self.advance();
                }
                ValidationMode::Strict
            }
        };
        self.expect_sym(Sym::LBrace)?;
        let expr = self.expr()?;
        self.expect_sym(Sym::RBrace)?;
        Ok(query(QueryExpr::Validate { how, expr }, start.to(self.last_span())))
    }

    /// `ExtensionExpr ::= Pragma+ "{" Expr? "}"`: no pragma is known, so
    /// that the expression counts (§3.22).
    fn extension_expr(&mut self) -> Result<Expr> {
        let start = self.span();
        while self.at_sym(Sym::Pragma) {
            let open = self.span();
            let end = self.lexer.src[open.end..].find("#)").map(|i| open.end + i);
            let Some(end) = end else {
                return Err(error("XPST0003", "a pragma has no end", open.start, open.end));
            };
            let content = &self.lexer.src[open.end..end];
            self.budget.spend_text(content.len())?;
            if let Some(c) = content.chars().find(|c| !self.lexer.version.allows(*c)) {
                let message = format!("the character U+{:04X} is not allowed", u32::from(c));
                return Err(error("XPST0003", message, open.start, end));
            }
            // The name is a token; what follows it is not.
            self.resume(open.end);
            if !Self::is_eqname(self.peek()) {
                return Err(self.unexpected("the name of a pragma"));
            }
            let (token, span) = (self.peek().clone(), self.span());
            self.resolve_name(&token, NameKind::None, span)?;
            let after = self.lexer.src[span.end..].chars().next();
            if span.end > end || (span.end < end && !after.is_some_and(is_xml_whitespace)) {
                return Err(error("XPST0003", "expected whitespace after the name of a pragma", span.start, span.end));
            }
            self.last = Span::new(open.start, end + 2);
            self.resume(end + 2);
        }
        self.expect_sym(Sym::LBrace)?;
        if self.at_sym(Sym::RBrace) {
            let message = "the pragmas are unknown and there is no other expression";
            return Err(Error::new("XQST0079", message).with_span(start.to(self.span())));
        }
        let mut expr = self.expr()?;
        self.expect_sym(Sym::RBrace)?;
        expr.span = start.to(self.last_span());
        Ok(expr)
    }

    /// A computed constructor, `ordered { }` or `unordered { }`.
    #[inline(never)]
    pub(super) fn computed_constructor(&mut self) -> Result<Expr> {
        let start = self.span();
        let Tok::Name(keyword) = self.advance().tok else { return Err(self.unexpected("a constructor")) };
        let name = match keyword.as_str() {
            "element" => Some(self.constructor_name(NameKind::Element)?),
            "attribute" | "processing-instruction" | "namespace" => Some(self.constructor_name(NameKind::None)?),
            _ => None,
        };
        let value = self.enclosed_expr()?;
        let span = start.to(self.last_span());
        let expr = match (keyword.as_str(), name) {
            ("element", Some(name)) => QueryExpr::Element {
                name,
                namespaces: Vec::new(),
                attributes: Vec::new(),
                content: vec![Part::Enclosed(value)],
            },
            ("attribute", Some(name)) => QueryExpr::Attribute { name, value },
            ("processing-instruction", Some(name)) => QueryExpr::ProcessingInstruction { name, value },
            ("namespace", Some(prefix)) => QueryExpr::Namespace { prefix, uri: value },
            ("document", _) => QueryExpr::Document(value),
            ("text", _) => QueryExpr::Text(value),
            ("comment", _) => QueryExpr::Comment(value),
            // The order of results never changes here.
            _ => return Ok(Expr::new(value.kind, span)),
        };
        Ok(query(expr, span))
    }

    fn constructor_name(&mut self, kind: NameKind) -> Result<ConstructorName> {
        if Self::is_eqname(self.peek()) {
            return Ok(ConstructorName::Fixed(Box::new(self.eqname(kind)?)));
        }
        self.expect_sym(Sym::LBrace)?;
        let name = self.expr()?;
        self.expect_sym(Sym::RBrace)?;
        Ok(ConstructorName::Computed(Box::new(name)))
    }

    /// `` StringConstructor ::= "``[" StringConstructorContent "]``" ``
    #[inline(never)]
    pub(super) fn string_constructor(&mut self) -> Result<Expr> {
        let start = self.span();
        let mut at = start.end;
        let mut parts = Vec::new();
        loop {
            let rest = &self.lexer.src[at..];
            // Whatever comes first: looking for the end every time would read all of the rest.
            let stops = |i: &usize| rest.as_bytes()[*i..].starts_with(b"]``");
            let mut places = rest.match_indices(['`', ']']).map(|(i, _)| i);
            let Some(end) = places.find(|i| rest[*i..].starts_with("`{") || stops(i)) else {
                return Err(error("XPST0003", "a string constructor has no end", start.start, start.end));
            };
            let stop = stops(&end);
            let text = &rest[..end];
            self.budget.spend_text(text.len())?;
            if let Some((i, c)) = text.char_indices().find(|(_, c)| !self.lexer.version.allows(*c)) {
                let message = format!("the character U+{:04X} is not allowed", u32::from(c));
                return Err(error("XPST0003", message, at + i, at + i + c.len_utf8()));
            }
            if !text.is_empty() {
                parts.push(Part::Text(Arc::from(text)));
            }
            if stop {
                let span = Span::new(start.start, at + end + 3);
                self.last = span;
                self.resume(span.end);
                return Ok(query(QueryExpr::String(parts), span));
            }
            let (expr, end) = self.enclosed_at(at + end + 2)?;
            if !self.lexer.src[end..].starts_with('`') {
                return Err(error("XPST0003", "expected '}`'", end - 1, end));
            }
            parts.extend(expr.map(Part::Enclosed));
            at = end + 1;
        }
    }

    /// Reads an expression in the middle of text, from after `{` on. Returns
    /// it, if there is one, and the place after `}`.
    fn enclosed_at(&mut self, at: usize) -> Result<(Option<Expr>, usize)> {
        self.resume(at);
        let expr = if self.at_sym(Sym::RBrace) { None } else { Some(self.expr()?) };
        if !self.at_sym(Sym::RBrace) {
            return Err(self.unexpected("'}'"));
        }
        // The token is not consumed, as what follows is text.
        Ok((expr, self.span().end))
    }

    /// `DirectConstructor ::= DirElemConstructor | DirCommentConstructor | DirPIConstructor`
    #[inline(never)]
    pub(super) fn direct_constructor(&mut self) -> Result<Expr> {
        let start = self.span().start;
        let (expr, end) = self.direct(start)?;
        self.last = Span::new(start, end);
        self.resume(end);
        Ok(expr)
    }

    /// Reads a direct constructor from `<` on. Returns the place after it.
    fn direct(&mut self, start: usize) -> Result<(Expr, usize)> {
        self.enter()?;
        let rest = &self.lexer.src[start..];
        let result = if rest.starts_with("<!--") {
            self.direct_comment(start)
        } else if rest.starts_with("<?") {
            self.direct_instruction(start)
        } else {
            self.direct_element(start)
        };
        self.leave();
        result
    }

    fn direct_comment(&mut self, start: usize) -> Result<(Expr, usize)> {
        let from = start + 4;
        let Some(end) = self.lexer.src[from..].find("--").map(|i| from + i) else {
            return Err(error("XPST0003", "a comment has no end", start, from));
        };
        if !self.lexer.src[end..].starts_with("-->") {
            return Err(error("XPST0003", "a comment must not contain '--'", end, end + 2));
        }
        let text = self.literal(from, end)?;
        let span = Span::new(start, end + 3);
        Ok((query(QueryExpr::Comment(text), span), span.end))
    }

    /// Text in the source as a string literal.
    fn literal(&mut self, start: usize, end: usize) -> Result<Expr> {
        let text = &self.lexer.src[start..end];
        self.budget.spend_text(text.len())?;
        if let Some((i, c)) = text.char_indices().find(|(_, c)| !self.lexer.version.allows(*c)) {
            let message = format!("the character U+{:04X} is not allowed", u32::from(c));
            return Err(error("XPST0003", message, start + i, start + i + c.len_utf8()));
        }
        Ok(Expr::new(ExprKind::String(Arc::from(text)), Span::new(start, end)))
    }

    fn direct_instruction(&mut self, start: usize) -> Result<(Expr, usize)> {
        let name_start = start + 2;
        let name_end = self.name_end(name_start)?;
        let name = &self.lexer.src[name_start..name_end];
        if name.eq_ignore_ascii_case("xml") {
            return Err(error("XPST0003", "a processing instruction cannot have the name 'xml'", start, name_end));
        }
        let name = QName::local(name);
        let Some(end) = self.lexer.src[name_end..].find("?>").map(|i| name_end + i) else {
            return Err(error("XPST0003", "a processing instruction has no end", start, name_end));
        };
        let from = self.skip_space(name_end);
        if from == name_end && from < end {
            return Err(error("XPST0003", "expected whitespace", name_end, name_end + 1));
        }
        let value = self.literal(from.min(end), end)?;
        let span = Span::new(start, end + 2);
        let name = ConstructorName::Fixed(Box::new(name));
        Ok((query(QueryExpr::ProcessingInstruction { name, value }, span), span.end))
    }

    fn skip_space(&self, at: usize) -> usize {
        let rest = &self.lexer.src[at..];
        at + (rest.len() - rest.trim_start_matches(is_xml_whitespace).len())
    }

    /// The end of the NCName at a place.
    fn name_end(&self, at: usize) -> Result<usize> {
        let rest = &self.lexer.src[at..];
        match rest.chars().next() {
            Some(c) if is_ncname_start_char(c) => {
                Ok(at + rest.find(|c: char| !is_ncname_char(c)).unwrap_or(rest.len()))
            }
            Some(c) => Err(error("XPST0003", "expected a name", at, at + c.len_utf8())),
            None => Err(error("XPST0003", "expected a name", at, at)),
        }
    }

    /// Reads a QName. Returns its token and the place after it.
    fn raw_name(&self, at: usize) -> Result<(Tok, usize)> {
        let end = self.name_end(at)?;
        let first = self.lexer.src[at..end].to_owned();
        if !self.lexer.src[end..].starts_with(':') {
            return Ok((Tok::Name(first), end));
        }
        let local_end = self.name_end(end + 1)?;
        Ok((Tok::PrefixedName(first, self.lexer.src[end + 1..local_end].to_owned()), local_end))
    }

    fn direct_element(&mut self, start: usize) -> Result<(Expr, usize)> {
        let (tag, name_end) = self.raw_name(start + 1)?;
        let before = self.declared.len();
        // Declarations also count for the expressions before them in the
        // same tag. Such tags are read twice, those within them only once
        // more.
        let known = self.tags.get(&start).cloned();
        let first = known.is_none();
        self.declared.extend(known.into_iter().flatten());
        self.lenient += usize::from(first);
        let read = self.start_tag(name_end);
        self.lenient -= usize::from(first);
        let (mut read, mut end) = read?;
        if first {
            self.declared.extend(read.namespaces.iter().cloned());
            if read.early {
                self.tags.insert(start, read.namespaces.clone());
                (read, end) = self.start_tag(name_end)?;
            }
        }
        let name = self.resolve_name(&tag, NameKind::Element, Span::new(start + 1, name_end))?;
        let attributes = self.attribute_names(read.attributes, name_end)?;
        let mut content = Vec::new();
        if self.lexer.src[end..].starts_with("/>") {
            end += 2;
        } else {
            end = self.direct_content(end + 1, &mut content)?;
            let (closing, after) = self.raw_name(end + 2)?;
            if closing != tag {
                let text = &self.lexer.src[start + 1..name_end];
                return Err(error("XQST0118", format!("expected the end tag '</{text}>'"), end, after));
            }
            end = self.skip_space(after);
            if !self.lexer.src[end..].starts_with('>') {
                return Err(error("XPST0003", "expected '>'", end, end));
            }
            end += 1;
        }
        self.declared.truncate(before);
        let expr = QueryExpr::Element {
            name: ConstructorName::Fixed(Box::new(name)),
            namespaces: read.namespaces,
            attributes,
            content,
        };
        Ok((query(expr, Span::new(start, end)), end))
    }

    /// Resolves the names of attributes, which came as local names with
    /// prefixes.
    fn attribute_names(&self, attributes: Vec<(QName, Vec<Part>)>, at: usize) -> Result<Vec<(QName, Vec<Part>)>> {
        let span = Span::new(at, at);
        let mut out: Vec<(QName, Vec<Part>)> = Vec::with_capacity(attributes.len());
        for (name, parts) in attributes {
            let name = match name.prefix() {
                Some(prefix) => {
                    let token = Tok::PrefixedName(prefix.to_owned(), name.local_name().to_owned());
                    self.resolve_name(&token, NameKind::None, span)?
                }
                None => name,
            };
            if out.iter().any(|(other, _)| *other == name) {
                let message = format!("there are two attributes '{}'", name.lexical());
                return Err(Error::new("XQST0040", message).with_span(span));
            }
            out.push((name, parts));
        }
        Ok(out)
    }

    /// Reads a start tag after its name, up to `>` or `/>`.
    fn start_tag(&mut self, mut at: usize) -> Result<(StartTag, usize)> {
        let mut tag = StartTag { namespaces: Vec::new(), attributes: Vec::new(), early: false };
        let mut prefixes: HashSet<Option<Arc<str>>> = HashSet::new();
        loop {
            let next = self.skip_space(at);
            let rest = &self.lexer.src[next..];
            if rest.starts_with('>') || rest.starts_with("/>") {
                return Ok((tag, next));
            }
            if next == at {
                return Err(error("XPST0003", "expected whitespace, '>' or '/>'", at, at));
            }
            let (name, end) = self.raw_name(next)?;
            let equals = self.skip_space(end);
            if !self.lexer.src[equals..].starts_with('=') {
                return Err(error("XPST0003", "expected '='", equals, equals));
            }
            let (parts, after) = self.attribute_value(self.skip_space(equals + 1))?;
            self.budget.spend(1 + tag.attributes.len() as u64)?;
            let prefix = match &name {
                Tok::Name(n) if n == "xmlns" => Some(None),
                Tok::PrefixedName(p, local) if p == "xmlns" => Some(Some(Arc::<str>::from(local.as_str()))),
                _ => None,
            };
            if let Some(prefix) = prefix {
                let namespace = namespace_attribute(prefix, &parts, self.lexer.version)
                    .map_err(|e| e.with_span(Span::new(next, after)))?;
                if !prefixes.insert(namespace.0.clone()) {
                    let message = "two attributes declare the same namespace prefix";
                    return Err(error("XQST0071", message, next, after));
                }
                tag.namespaces.push(namespace);
            } else {
                tag.early |= parts.iter().any(|p| !matches!(p, Part::Text(_)));
                let name = match name {
                    // The namespace is only known after all declarations.
                    Tok::PrefixedName(prefix, local) => QName::with_prefix(Some(&prefix), Some("?"), &local),
                    Tok::Name(local) => QName::local(&local),
                    _ => return Err(error("XPST0003", "expected a name", next, end)),
                };
                tag.attributes.push((name, parts));
            }
            at = after;
        }
    }

    /// Reads the value of an attribute with its quotes.
    fn attribute_value(&mut self, start: usize) -> Result<(Vec<Part>, usize)> {
        let quote = match self.lexer.src[start..].chars().next() {
            Some(c @ ('"' | '\'')) => c,
            _ => return Err(error("XPST0003", "expected a quoted value", start, start)),
        };
        let mut at = start + 1;
        let mut parts = Vec::new();
        let mut text = String::new();
        loop {
            let mut chars = self.lexer.src[at..].chars();
            let (c, next) = (chars.next(), chars.next());
            let Some(c) = c else {
                return Err(error("XPST0003", "the value of an attribute has no end", start, start + 1));
            };
            match c {
                c if c == quote && next != Some(quote) => break,
                c if c == quote => {
                    text.push(c);
                    at += 1;
                }
                '{' | '}' if next == Some(c) => {
                    text.push(c);
                    at += 1;
                }
                '{' => {
                    if !text.is_empty() {
                        parts.push(Part::Text(Arc::from(std::mem::take(&mut text))));
                    }
                    let (expr, end) = self.enclosed_at(at + 1)?;
                    // Braces without expression also count as an expression.
                    let empty = || Expr::new(ExprKind::Sequence(Vec::new()), Span::new(at, end));
                    parts.push(Part::Enclosed(expr.unwrap_or_else(empty)));
                    at = end;
                    continue;
                }
                '}' => return Err(error("XPST0003", "'}' must be written as '}}'", at, at + 1)),
                '<' => return Err(error("XPST0003", "'<' is not allowed in attributes", at, at + 1)),
                '&' => {
                    let (c, end) = self.reference_at(at)?;
                    text.push(c);
                    at = end;
                    continue;
                }
                c if is_xml_whitespace(c) => text.push(' '),
                c if self.lexer.version.allows(c) => text.push(c),
                c => return Err(error("XPST0003", "a character is not allowed in XML", at, at + c.len_utf8())),
            }
            self.budget.spend_text(1)?;
            at += c.len_utf8();
        }
        if !text.is_empty() {
            parts.push(Part::Text(Arc::from(text)));
        }
        Ok((parts, at + 1))
    }

    fn reference_at(&mut self, at: usize) -> Result<(char, usize)> {
        self.lexer.restart(at);
        self.pos = 0;
        let c = self.lexer.reference()?;
        Ok((c, self.lexer.pos))
    }

    /// Reads the content of an element up to the `</` that ends it.
    fn direct_content(&mut self, mut at: usize, parts: &mut Vec<Part>) -> Result<usize> {
        let preserve = self.context.settings().preserve_space;
        let start = at;
        let mut text = Text::new();
        loop {
            let rest = &self.lexer.src[at..];
            let mut chars = rest.chars();
            let (c, next) = (chars.next(), chars.next());
            let Some(c) = c else {
                return Err(error("XPST0003", "an element has no end tag", start, at));
            };
            match c {
                '<' if next == Some('/') => {
                    text.finish(parts, preserve);
                    return Ok(at);
                }
                '<' if rest.starts_with("<![CDATA[") => {
                    let from = at + 9;
                    let Some(end) = self.lexer.src[from..].find("]]>").map(|i| from + i) else {
                        return Err(error("XPST0003", "a CDATA section has no end", at, from));
                    };
                    if let ExprKind::String(value) = self.literal(from, end)?.kind {
                        text.text.push_str(&value);
                    }
                    text.plain = false;
                    at = end + 3;
                }
                '<' => {
                    text.finish(parts, preserve);
                    let (expr, end) = self.direct(at)?;
                    parts.push(Part::Node(expr));
                    at = end;
                }
                '{' | '}' if next == Some(c) => {
                    text.text.push(c);
                    at += 2;
                }
                '{' => {
                    text.finish(parts, preserve);
                    let (expr, end) = self.enclosed_at(at + 1)?;
                    let empty = || Expr::new(ExprKind::Sequence(Vec::new()), Span::new(at, end));
                    parts.push(Part::Enclosed(expr.unwrap_or_else(empty)));
                    at = end;
                }
                '}' => return Err(error("XPST0003", "'}' must be written as '}}'", at, at + 1)),
                '&' => {
                    let (c, end) = self.reference_at(at)?;
                    text.text.push(c);
                    text.plain = false;
                    at = end;
                }
                _ => {
                    let end = rest.find(['<', '{', '}', '&']).unwrap_or(rest.len());
                    if let ExprKind::String(value) = self.literal(at, at + end)?.kind {
                        text.text.push_str(&value);
                    }
                    at += end;
                }
            }
        }
    }
}

/// A namespace declaration attribute (§3.9.1.2). In XML 1.1 it can also
/// undeclare a prefix.
fn namespace_attribute(prefix: Option<Arc<str>>, parts: &[Part], version: XmlVersion) -> Result<Namespace> {
    let uri = match parts {
        [] => String::new(),
        [Part::Text(text)] => collapse_whitespace(trim_xml_whitespace(text)),
        _ => return Err(Error::new("XQST0022", "a namespace declaration must not contain an expression")),
    };
    check_binding(prefix.as_deref(), &uri)?;
    if prefix.is_some() && uri.is_empty() && version == XmlVersion::V1_0 {
        return Err(Error::new("XQST0085", "only XML 1.1 can undeclare a prefix"));
    }
    Ok((prefix, Arc::from(uri)))
}

/// Checks that a declaration leaves the prefixes `xml` and `xmlns` and their
/// namespaces as they are.
pub(super) fn check_binding(prefix: Option<&str>, uri: &str) -> Result<()> {
    let fits = match prefix {
        Some("xmlns") => false,
        Some("xml") => uri == namespaces::XML,
        _ => uri != namespaces::XML && uri != namespaces::XMLNS,
    };
    if fits {
        Ok(())
    } else {
        Err(Error::new("XQST0070", "the prefixes 'xml' and 'xmlns' cannot be declared otherwise"))
    }
}
