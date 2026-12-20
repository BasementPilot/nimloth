//! Elements, attributes, namespaces and character data.

use std::borrow::Cow;
use std::collections::HashMap;

use nimloth_xdm::chars::{is_ncname, is_xml_whitespace};
use nimloth_xdm::{Error, QName, Result, namespaces};

use super::cursor::Cursor;
use super::validity::{Item, normalize_tokens};
use super::{AttributeKind, Parser, Place, predefined_entity};
use crate::decode::Version;
use crate::sink::AttributeRef;

/// How many names of a scope are remembered.
const MAX_KNOWN_NAMES: usize = 1024;

/// The raw name and the value of an attribute, from the text if it has them as they are.
pub(super) type RawAttribute<'s> = (Cow<'s, str>, Cow<'s, str>);

/// Finds names that come twice: by looking at all of them while they are few.
struct Distinct<T>(Option<std::collections::HashSet<T>>);

impl<T> Default for Distinct<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: Clone + Eq + std::hash::Hash> Distinct<T> {
    const FEW: usize = 16;

    /// Whether a name is not among those before.
    fn add<'a>(&mut self, name: &T, mut before: impl ExactSizeIterator<Item = &'a T>) -> bool
    where
        T: 'a,
    {
        if before.len() < Self::FEW {
            return before.all(|known| known != name);
        }
        self.0.get_or_insert_with(|| before.cloned().collect()).insert(name.clone())
    }
}

impl Parser<'_> {
    /// Parses one element including its content.
    pub(super) fn element_tree(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        let base = self.s.open.len();
        self.start_tag(c)?;
        while self.s.open.len() > base {
            self.item_in_element(c)?;
        }
        Ok(())
    }

    /// Parses one item of the content of the document element.
    pub(super) fn item_in_element(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        if c.at_end() {
            let name = self.s.open.last().unwrap_or_default();
            return Err(self.error(c, format!("element <{name}> is not closed")));
        }
        self.content_item(c)
    }

    /// Parses one item of element content.
    fn content_item(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        let start = c.pos;
        self.parse_item(c)?;
        self.charge(c, start)
    }

    fn parse_item(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        let mut next = c.rest().bytes();
        let (first, second) = (next.next(), next.next());
        if first != Some(b'<') {
            return if c.eat("&") { self.content_reference(c) } else { self.char_data(c) };
        }
        if second != Some(b'!') || !c.starts_with("<![CDATA[") {
            self.s.pending_space.clear();
            self.s.in_text = false;
        }
        if second == Some(b'/') {
            self.end_tag(c)
        } else if !matches!(second, Some(b'!' | b'?')) {
            self.start_tag(c)
        } else if c.starts_with("<!--") {
            let text = self.comment(c)?;
            self.validate_item(c, Item::Other, "");
            self.sink.comment(&text)
        } else if c.starts_with("<![CDATA[") {
            c.eat("<![CDATA[");
            let text = c.until("]]>").ok_or_else(|| self.error(c, "unterminated CDATA section"))?;
            c.eat("]]>");
            self.validate_item(c, Item::Data, text);
            self.text(text)
        } else if c.starts_with("<?") {
            let (target, data) = self.processing_instruction(c)?;
            self.announce_entity()?;
            self.validate_item(c, Item::Other, "");
            self.sink.processing_instruction(&target, &data)
        } else {
            Err(self.error(c, "unexpected markup declaration in content"))
        }
    }

    /// Tells the sink the base URI of a node at the top of an external
    /// entity.
    fn announce_entity(&mut self) -> Result<()> {
        match &self.s.place.base {
            Some(uri) if self.s.place.entity_floor == Some(self.s.open.len()) => self.sink.entity_base_uri(uri),
            _ => Ok(()),
        }
    }

    /// Tells the sink the line of an element.
    fn announce_line(&mut self, start: Option<usize>) {
        if !self.options.line_numbers {
            return;
        }
        // Positions only grow.
        if let Some(position) = start.or(self.s.reference_position) {
            let (last, line) = self.s.line;
            let passed = self.main_text.get(last..position).unwrap_or_default();
            let line = line + passed.bytes().filter(|b| *b == b'\n').count() as u32;
            self.s.line = (position.max(last), line);
            self.sink.line(line);
        }
    }

    fn char_data(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        let rest = c.rest();
        let end = rest.bytes().position(|b| matches!(b, b'<' | b'&')).unwrap_or(rest.len());
        let text = &rest[..end];
        if let Some(i) = text.as_bytes().contains(&b']').then(|| text.find("]]>")).flatten() {
            c.pos += i;
            return Err(self.error(c, "']]>' is not allowed in character data"));
        }
        self.validate_item(c, Item::Text, text);
        c.pos += end;
        if !self.s.in_text
            && !self.s.element_content.is_empty()
            && text.chars().all(is_xml_whitespace)
            && self.s.open.last().is_some_and(|name| self.s.element_content.get(name) == Some(&true))
        {
            // A text node is left out only as a whole.
            self.s.pending_space.push_str(text);
            return Ok(());
        }
        self.text(text)
    }

    /// Passes on text, with the white space before it.
    fn text(&mut self, text: &str) -> Result<()> {
        self.s.in_text = true;
        if !self.s.pending_space.is_empty() {
            let space = std::mem::take(&mut self.s.pending_space);
            self.sink.text(&space)?;
        }
        self.sink.text(text)
    }

    /// A reference in content, after the `&`.
    fn content_reference(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        if c.eat("#") {
            let ch = self.char_reference(c)?;
            let mut buf = [0u8; 4];
            self.validate_item(c, Item::Data, "");
            return self.text(ch.encode_utf8(&mut buf));
        }
        let name = self.entity_name(c)?;
        if let Some(text) = predefined_entity(name) {
            self.validate_item(c, Item::Data, text);
            return self.text(text);
        }
        self.validate_item(c, Item::Other, "");
        let expansion = self.begin_expansion(c, name, false)?;
        let saved_floor = self.s.floor;
        self.s.floor = self.s.open.len();
        let saved_place = expansion.uri().map(|uri| {
            let place = Place { base: Some(uri), entity_floor: Some(self.s.floor), external_markup: false };
            std::mem::replace(&mut self.s.place, place)
        });
        let mut inner = expansion.cursor();
        let result = (|| {
            while !inner.at_end() {
                self.content_item(&mut inner)?;
            }
            if self.s.open.len() != self.s.floor {
                return Err(self.error(&inner, format!("the replacement text of entity '{name}' is not balanced")));
            }
            Ok(())
        })();
        self.s.floor = saved_floor;
        if let Some(place) = saved_place {
            self.s.place = place;
        }
        self.end_expansion();
        result
    }

    fn end_tag(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        let start = c.pos;
        c.eat("</");
        let name = c.name().ok_or_else(|| self.error(c, "expected an element name in the end tag"))?;
        c.skip_ws();
        if !c.eat(">") {
            return Err(self.error(c, "expected '>' at the end of the end tag"));
        }
        if self.s.open.len() <= self.s.floor {
            return Err(self.error(c, format!("end tag </{name}> does not match an element opened in the same entity")));
        }
        match self.s.open.last() {
            Some(open) if open == name => {}
            Some(open) => {
                let message = format!("end tag </{name}> does not match start tag <{open}>");
                return Err(self.error(c, message));
            }
            None => return Err(self.error(c, format!("unexpected end tag </{name}>"))),
        }
        let end = std::mem::replace(&mut c.pos, start);
        self.validate_end(c);
        c.pos = end;
        self.s.open.pop();
        self.pop_scope();
        self.sink.end_element()
    }

    pub(super) fn start_tag<'s>(&mut self, c: &mut Cursor<'s>) -> Result<()> {
        let start = c.pos;
        c.eat("<");
        let name = c.name().ok_or_else(|| self.error(c, "expected an element name"))?;
        let mut raw: Vec<RawAttribute<'s>> = Vec::new();
        let mut names = Distinct::default();
        let empty = loop {
            let had_ws = c.skip_ws();
            if c.eat("/>") {
                break true;
            }
            if c.eat(">") {
                break false;
            }
            if !had_ws {
                return Err(self.error(c, "expected whitespace, '>' or '/>' in the start tag"));
            }
            let attribute = c.name().ok_or_else(|| self.error(c, "expected an attribute name"))?;
            let attribute = Cow::Borrowed(attribute);
            c.skip_ws();
            if !c.eat("=") {
                return Err(self.error(c, format!("expected '=' after attribute '{attribute}'")));
            }
            c.skip_ws();
            let value = self.attribute_value(c)?;
            if !names.add(&attribute, raw.iter().map(|(name, _)| name)) {
                return Err(self.error(c, format!("duplicate attribute '{attribute}'")));
            }
            self.budget.spend(1)?;
            raw.push((attribute, value));
        };
        let specified = raw.len();
        let given = if self.s.standalone && self.validates() { raw.clone() } else { Vec::new() };
        self.apply_attribute_defaults(name, &mut raw)?;
        // Violations are at the start of the tag.
        let end = std::mem::replace(&mut c.pos, start);
        self.validate_start(c, name)?;
        self.validate_attributes(c, name, &raw, specified, &given)?;
        c.pos = end;
        if self.s.open.len() >= self.options.max_depth {
            return Err(Error::limit_of(
                nimloth_xdm::LimitKind::Depth,
                format!("element nesting exceeds {} levels", self.options.max_depth),
            ));
        }
        self.namespaces_and_emit(c, start, name, raw)?;
        if empty {
            self.validate_end(c);
            self.pop_scope();
            self.sink.end_element()
        } else {
            self.s.open.push(name);
            Ok(())
        }
    }

    /// Applies namespace declarations, resolves names and emits the start
    /// event (Namespaces in XML 1.0 §3–§6).
    fn namespaces_and_emit(
        &mut self,
        c: &Cursor<'_>,
        start: usize,
        name: &str,
        raw: Vec<RawAttribute<'_>>,
    ) -> Result<()> {
        let is_declaration =
            |name: &str| name.strip_prefix("xmlns").is_some_and(|n| n.is_empty() || n.starts_with(':'));
        let mut declarations: Vec<(Option<String>, String)> = Vec::new();
        for (attribute, value) in raw.iter().filter(|(name, _)| is_declaration(name)) {
            if attribute == "xmlns" {
                if *value == namespaces::XML || *value == namespaces::XMLNS {
                    return Err(self.error(c, format!("the namespace '{value}' cannot be the default namespace")));
                }
                declarations.push((None, value.to_string()));
            } else if let Some(prefix) = attribute.strip_prefix("xmlns:") {
                if !is_ncname(prefix) {
                    return Err(self.error(c, format!("invalid namespace prefix '{prefix}'")));
                }
                if prefix == "xmlns" {
                    return Err(self.error(c, "the prefix 'xmlns' cannot be declared"));
                }
                if (prefix == "xml") != (*value == namespaces::XML) || *value == namespaces::XMLNS {
                    return Err(self.error(c, format!("illegal namespace binding {prefix}={value}")));
                }
                // Namespaces in XML 1.1 §5 allows that.
                if value.is_empty() && self.s.version == Version::V1_0 {
                    return Err(self.error(c, format!("the prefix '{prefix}' cannot be undeclared")));
                }
                if prefix != "xml" {
                    declarations.push((Some(prefix.to_owned()), value.to_string()));
                }
            }
        }
        self.push_scope(&declarations);
        let element = self.resolve(c, name, true)?;
        let mut resolved: Vec<AttributeRef<'_>> = Vec::with_capacity(raw.len());
        let mut raw_names: Vec<Cow<'_, str>> = Vec::new();
        // Distinct prefixes can be bound to the same namespace.
        let mut names = Distinct::default();
        for (attribute, value) in raw.into_iter().filter(|(name, _)| !is_declaration(name)) {
            let qname = self.resolve(c, &attribute, false)?;
            if !names.add(&qname, resolved.iter().map(|known| &known.name)) {
                return Err(self.error(c, format!("duplicate attribute {}", qname.eqname())));
            }
            resolved.push(AttributeRef { name: qname, value, ty: nimloth_xdm::AttributeType::default() });
            if !self.s.attributes.is_empty() {
                raw_names.push(attribute);
            }
        }
        if let Some(declared) = self.s.attributes.get(name) {
            let types: HashMap<&str, _> = declared.iter().map(|d| (d.name.as_str(), d.kind.attribute_type())).collect();
            for (attribute, name) in resolved.iter_mut().zip(&raw_names) {
                attribute.ty = types.get(&**name).copied().unwrap_or_default();
            }
        }
        let decls: Vec<(Option<&str>, &str)> = declarations.iter().map(|(p, u)| (p.as_deref(), u.as_str())).collect();
        self.announce_entity()?;
        self.announce_line(c.is_main().then_some(start));
        self.sink.start_borrowed(element, &decls, resolved)
    }

    /// The name that a raw name stands for. Those of the current scope are
    /// remembered, as documents have the same names again and again.
    fn resolve(&mut self, c: &Cursor<'_>, name: &str, is_element: bool) -> Result<QName> {
        let known = if is_element { &self.s.element_names } else { &self.s.attribute_names };
        if let Some(known) = known.get(name) {
            return Ok(known.clone());
        }
        let resolved = self.resolve_new(c, name, is_element)?;
        let known = if is_element { &mut self.s.element_names } else { &mut self.s.attribute_names };
        if known.len() < MAX_KNOWN_NAMES && name.len() < 256 {
            known.insert(name.to_owned(), resolved.clone());
        }
        Ok(resolved)
    }

    fn resolve_new(&self, c: &Cursor<'_>, name: &str, is_element: bool) -> Result<QName> {
        match name.split_once(':') {
            Some((prefix, local)) => {
                if !is_ncname(prefix) || !is_ncname(local) {
                    return Err(self.error(c, format!("'{name}' is not a valid qualified name")));
                }
                let uri = self
                    .lookup_prefix(Some(prefix))
                    .filter(|uri| !uri.is_empty())
                    .ok_or_else(|| self.error(c, format!("namespace prefix '{prefix}' is not declared")))?;
                Ok(QName::with_prefix(Some(prefix), Some(uri), local))
            }
            None => {
                if !is_ncname(name) {
                    return Err(self.error(c, format!("'{name}' is not a valid name")));
                }
                let uri = if is_element { self.lookup_prefix(None).filter(|u| !u.is_empty()) } else { None };
                Ok(QName::new(uri, name))
            }
        }
    }

    /// `AttValue`, with references expanded and whitespace normalized
    /// (XML 1.0 §3.3.3).
    pub(super) fn attribute_value<'s>(&mut self, c: &mut Cursor<'s>) -> Result<Cow<'s, str>> {
        let quote = match c.peek() {
            Some(q @ ('"' | '\'')) => q,
            _ => return Err(self.error(c, "expected a quoted attribute value")),
        };
        c.bump();
        // Most values have nothing but text.
        let special = |b: u8| matches!(b, b'"' | b'\'' | b'<' | b'&' | b'\t' | b'\r' | b'\n');
        let rest = c.rest();
        let plain = rest.bytes().position(special).unwrap_or(rest.len());
        let (start, after) = (rest.get(..plain).unwrap_or_default(), rest.get(plain..).unwrap_or_default());
        c.pos += plain;
        if after.starts_with(quote) {
            c.bump();
            return Ok(Cow::Borrowed(start));
        }
        let mut value = start.to_owned();
        loop {
            match c.peek() {
                None => return Err(self.error(c, "unterminated attribute value")),
                Some(q) if q == quote => {
                    c.bump();
                    return Ok(Cow::Owned(value));
                }
                Some(_) => {
                    let rest = c.rest();
                    let plain = rest.bytes().position(special).unwrap_or(rest.len());
                    if plain > 0 {
                        value.push_str(rest.get(..plain).unwrap_or_default());
                        c.pos += plain;
                    } else {
                        self.attribute_text_item(c, &mut value)?;
                    }
                }
            }
        }
    }

    fn attribute_text_item(&mut self, c: &mut Cursor<'_>, value: &mut String) -> Result<()> {
        match c.bump() {
            Some('<') => Err(self.error(c, "'<' is not allowed in attribute values")),
            Some('&') => {
                if c.eat("#") {
                    value.push(self.char_reference(c)?);
                    return Ok(());
                }
                let name = self.entity_name(c)?;
                if let Some(text) = predefined_entity(name) {
                    value.push_str(text);
                    return Ok(());
                }
                let expansion = self.begin_expansion(c, name, true)?;
                let mut inner = expansion.cursor();
                let result = (|| {
                    while !inner.at_end() {
                        self.attribute_text_item(&mut inner, value)?;
                    }
                    Ok(())
                })();
                self.end_expansion();
                result
            }
            Some(ch) if is_xml_whitespace(ch) => {
                value.push(' ');
                Ok(())
            }
            Some(ch) => {
                value.push(ch);
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// Adds defaulted attributes and normalizes non-CDATA values according
    /// to the DTD.
    ///
    /// A short document can have many elements with long defaults, so what
    /// they add may only be so many times as long as the document, beyond
    /// the limit for entities.
    fn apply_attribute_defaults(&mut self, element: &str, attributes: &mut Vec<RawAttribute<'_>>) -> Result<()> {
        const MAX_FACTOR: usize = 64;
        /// What an attribute needs besides its name and value.
        const OVERHEAD: usize = 32;
        let Some(declared) = self.s.attributes.get(element) else {
            return Ok(());
        };
        self.budget.spend_items(declared.len())?;
        let allowed = self
            .options
            .max_expanded_bytes
            .saturating_add((self.s.parsed + self.main_text.len()).saturating_mul(MAX_FACTOR));
        let present: HashMap<String, usize> =
            attributes.iter().enumerate().map(|(i, (n, _))| (n.to_string(), i)).collect();
        for def in declared {
            let cdata = def.kind == AttributeKind::Cdata;
            match present.get(&def.name).and_then(|i| attributes.get_mut(*i)) {
                Some((_, value)) if !cdata => *value = Cow::Owned(normalize_tokens(value)),
                Some(_) => {}
                None => {
                    if let Some(default) = def.presence.value() {
                        self.s.defaulted_bytes += def.name.len() + default.len() + OVERHEAD;
                        if self.s.defaulted_bytes > allowed {
                            return Err(Error::limit("the default values of attributes are too large"));
                        }
                        self.budget.spend_text(default.len())?;
                        let value = if cdata { default.clone() } else { normalize_tokens(default) };
                        attributes.push((Cow::Owned(def.name.clone()), Cow::Owned(value)));
                    }
                }
            }
        }
        Ok(())
    }
}
