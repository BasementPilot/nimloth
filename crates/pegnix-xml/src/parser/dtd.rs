//! Document type declarations (XML 1.0 §2.8, §4.2).
//!
//! Supported: general and parameter entities, the external subset,
//! conditional sections, attribute-list declarations (default values and
//! value normalization), and element and notation declarations, which only
//! matter for validation (`validity.rs`). External entities are read through the resolver of the
//! options; what it does not provide stays unread, and then the rules of
//! §5.1 for non-validating processors apply.

use std::rc::Rc;

use pegnix_xdm::chars::{is_name_start_char, is_ncname, is_nmtoken, trim_xml_whitespace};
use pegnix_xdm::{Error, Result};

use super::content_model::{Content, Fragment, ModelBuilder, Occurrence};
use super::cursor::{Cursor, Origin};
use super::{
    AttributeDeclaration, AttributeKind, Entity, EntityContent, Expansion, ExternalId, Parser, Place, Presence,
    predefined_entity,
};

impl Parser<'_> {
    /// `doctypedecl ::= '<!DOCTYPE' S Name (S ExternalID)? S? ('[' intSubset ']' S?)? '>'`
    pub(super) fn doctype(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        c.eat("<!DOCTYPE");
        if !c.skip_ws() {
            return Err(self.error(c, "expected whitespace after <!DOCTYPE"));
        }
        let root = c.name().ok_or_else(|| self.error(c, "expected the document type name"))?;
        self.declare_root(root);
        let had_ws = c.skip_ws();
        let mut subset = None;
        if had_ws && (c.starts_with("SYSTEM") || c.starts_with("PUBLIC")) {
            subset = Some(self.external_id(c)?);
            self.external_declarations = true;
            c.skip_ws();
        }
        if c.eat("[") {
            self.declarations(c)?;
            if !c.eat("]") {
                return Err(self.error(c, "expected ']' at the end of the internal subset"));
            }
            c.skip_ws();
        }
        if !c.eat(">") {
            return Err(self.error(c, "expected '>' at the end of the document type declaration"));
        }
        // The external subset comes after the internal one, so that the
        // latter takes precedence (§2.8).
        if let Some(id) = subset {
            self.external_subset(c, &id)?;
        }
        self.check_dtd(c);
        Ok(())
    }

    fn external_subset(&mut self, c: &Cursor<'_>, id: &ExternalId) -> Result<()> {
        match self.load(id)? {
            Some(expansion) => {
                let expansion = self.enter(c, "the external DTD subset", expansion)?;
                let result = self.included_declarations(&expansion);
                self.end_expansion();
                result
            }
            None => {
                self.unread = true;
                Ok(())
            }
        }
    }

    /// Reads the declarations of an entity.
    fn included_declarations(&mut self, expansion: &Expansion) -> Result<()> {
        let saved = self.enter_markup(expansion);
        let result = self.declarations(&mut expansion.cursor());
        self.place = saved;
        result
    }

    /// Enters an entity of the DTD; returns the previous place.
    fn enter_markup(&mut self, expansion: &Expansion) -> Place {
        let place = match expansion.uri() {
            Some(uri) => Place { base: Some(uri), external_markup: true, entity_floor: None },
            None => self.place.clone(),
        };
        std::mem::replace(&mut self.place, place)
    }

    /// Starts the expansion of a parameter entity after `%`. `None` if it
    /// stays unread; then later declarations do not count.
    fn parameter_reference(&mut self, c: &mut Cursor<'_>) -> Result<Option<Expansion>> {
        let name = self.entity_name(c)?;
        self.external_declarations = true;
        if self.validates() && !self.parameter_entities.contains_key(name) {
            self.violation(c, "Entity Declared", format!("the parameter entity '{name}' is not declared"));
            let nothing = Expansion { text: Rc::from(""), origin: Origin::Internal };
            return self.enter(c, &format!("%{name}"), nothing).map(Some);
        }
        let expansion = match self.parameter_entities.get(name).map(|e| e.content.clone()) {
            Some(EntityContent::Internal(text)) => Some(Expansion { text, origin: Origin::Internal }),
            Some(EntityContent::Parsed(id)) => self.load(&id)?,
            // Missing declarations are not a well-formedness error (VC:
            // Entity Declared).
            Some(EntityContent::Unparsed | EntityContent::Unknown) | None => None,
        };
        match expansion {
            // `%` separates the names from those of general entities.
            Some(e) => self.enter(c, &format!("%{name}"), e).map(Some),
            None => {
                self.unread = true;
                self.ignoring = !self.standalone;
                Ok(None)
            }
        }
    }

    /// `ExternalID ::= 'SYSTEM' S SystemLiteral | 'PUBLIC' S PubidLiteral S SystemLiteral`
    fn external_id(&mut self, c: &mut Cursor<'_>) -> Result<ExternalId> {
        let public = c.eat("PUBLIC");
        if !public && !c.eat("SYSTEM") {
            return Err(self.error(c, "expected SYSTEM or PUBLIC"));
        }
        if !c.skip_ws() {
            return Err(self.error(c, "expected whitespace in external identifier"));
        }
        let mut public_id = None;
        if public {
            let id = self.public_id(c)?;
            if !c.skip_ws() {
                return Err(self.error(c, "expected a system literal"));
            }
            public_id = Some(id);
        }
        let system = self.quoted(c)?;
        let resolved = self.place.base.as_deref().and_then(|base| pegnix_xdm::uri::resolve(base, system));
        Ok(ExternalId { uri: resolved.map_or_else(|| Rc::from(system), Rc::from), public: public_id })
    }

    /// `PubidLiteral`, with normalized white space (§4.2.2).
    fn public_id(&mut self, c: &mut Cursor<'_>) -> Result<Rc<str>> {
        let id = self.quoted(c)?;
        if !id.chars().all(|ch| ch.is_ascii_alphanumeric() || " \r\n-'()+,./:=?;!*#@$_%".contains(ch)) {
            return Err(self.error(c, "invalid character in public identifier"));
        }
        let words: Vec<&str> = id.split_ascii_whitespace().collect();
        Ok(Rc::from(words.join(" ")))
    }

    /// A name without colon, as Namespaces in XML §7 requires for entities
    /// and notations.
    fn nc_name<'s>(&self, c: &mut Cursor<'s>, what: &str) -> Result<&'s str> {
        let name = c.name().ok_or_else(|| self.error(c, format!("expected the name of {what}")))?;
        if name.contains(':') {
            return Err(self.error(c, format!("the name of {what} must not contain ':'")));
        }
        Ok(name)
    }

    /// `intSubset` up to its `]`, or the declarations of a whole entity
    /// (`extSubsetDecl`).
    fn declarations(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        // `INCLUDE` sections that are open.
        let mut sections = 0_usize;
        let mut start = c.pos;
        loop {
            c.skip_ws();
            // For the previous declaration.
            self.charge(c, start)?;
            start = c.pos;
            if c.at_end() {
                return match (c.is_main(), sections) {
                    (true, _) => Err(self.error(c, "unterminated internal subset")),
                    (false, 0) => Ok(()),
                    (false, _) => Err(self.error(c, "unterminated conditional section")),
                };
            }
            if c.is_main() && c.starts_with("]") {
                return Ok(());
            }
            if sections > 0 && c.eat("]]>") {
                sections -= 1;
            } else if c.eat("%") {
                if let Some(expansion) = self.parameter_reference(c)? {
                    let result = self.included_declarations(&expansion);
                    self.end_expansion();
                    result?;
                }
            } else if c.starts_with("<!--") {
                self.comment(c)?;
            } else if c.starts_with("<?") {
                self.processing_instruction(c)?;
            } else if c.starts_with("<![") && self.place.external_markup {
                sections += usize::from(self.conditional_section(c)?);
            } else if ["<!ENTITY", "<!ATTLIST", "<!ELEMENT", "<!NOTATION"].iter().any(|d| c.starts_with(d)) {
                if self.place.external_markup && has_parameter_references(c) {
                    self.expanded_declaration(c)?;
                } else {
                    self.declaration(c)?;
                }
            } else {
                return Err(self.error(c, "invalid markup in the document type declaration"));
            }
        }
    }

    fn declaration(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        if c.starts_with("<!ENTITY") {
            self.entity_declaration(c)
        } else if c.starts_with("<!ATTLIST") {
            self.attlist_declaration(c)
        } else if c.starts_with("<!ELEMENT") {
            self.element_declaration(c)
        } else {
            self.notation_declaration(c)
        }
    }

    /// `includeSect` or `ignoreSect` (§3.4). Skips the latter; returns
    /// whether an `INCLUDE` section was opened.
    fn conditional_section(&mut self, c: &mut Cursor<'_>) -> Result<bool> {
        c.eat("<![");
        c.skip_ws();
        // The bracket in the entity is only a validity error (VC: Proper
        // Conditional Section/PE Nesting).
        let mut bracket = false;
        let keyword = if c.eat("%") {
            match self.parameter_reference(c)? {
                Some(expansion) => {
                    self.end_expansion();
                    let text = match expansion.text.split_once('[') {
                        Some((keyword, rest)) => {
                            if !trim_xml_whitespace(rest).is_empty() {
                                let message = "a conditional section starts in a parameter entity and ends outside";
                                return Err(Error::unsupported(message));
                            }
                            bracket = true;
                            let message = "a conditional section starts in a parameter entity and ends outside";
                            self.violation(c, "Proper Conditional Section/PE Nesting", message.to_owned());
                            keyword
                        }
                        None => &expansion.text,
                    };
                    trim_xml_whitespace(text).to_owned()
                }
                // What it would include does not count anyway.
                None => "IGNORE".to_owned(),
            }
        } else {
            c.name().unwrap_or_default().to_owned()
        };
        c.skip_ws();
        if !(bracket || c.eat("[")) || !matches!(keyword.as_str(), "INCLUDE" | "IGNORE") {
            return Err(self.error(c, "expected 'INCLUDE [' or 'IGNORE ['"));
        }
        if keyword == "INCLUDE" {
            return Ok(true);
        }
        let mut depth = 1_usize;
        while depth > 0 {
            let next = c.rest().find(['<', ']']).ok_or_else(|| self.error(c, "unterminated conditional section"))?;
            c.pos += next;
            if c.eat("<![") {
                depth += 1;
            } else if c.eat("]]>") {
                depth -= 1;
            } else {
                c.pos += 1;
            }
        }
        Ok(false)
    }

    /// A declaration with parameter-entity references, which are replaced
    /// first, except in literals (§4.4.8).
    fn expanded_declaration(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        let mut expansion = ExpandedDeclaration { text: String::new(), quote: None, complete: true, ended: false };
        self.expand_parameters(c, &mut expansion)?;
        if !expansion.ended {
            return Err(self.error(c, "unterminated declaration"));
        }
        if !expansion.complete {
            // It depends on an unread entity.
            return Ok(());
        }
        let origin = match &self.place.base {
            Some(uri) => Origin::Expanded(Rc::clone(uri)),
            None => Origin::Internal,
        };
        let mut expanded = Cursor::new(&expansion.text, origin);
        self.declaration(&mut expanded)?;
        expanded.skip_ws();
        if expanded.at_end() { Ok(()) } else { Err(self.error(&expanded, "unexpected text in a declaration")) }
    }

    /// Copies `c` to `out`, up to the end of the declaration or of the text.
    fn expand_parameters(&mut self, c: &mut Cursor<'_>, out: &mut ExpandedDeclaration) -> Result<()> {
        while let Some(ch) = c.bump() {
            match ch {
                '%' if out.quote.is_none() && c.peek().is_some_and(is_name_start_char) => {
                    out.text.push(' ');
                    let start = out.text.len();
                    match self.parameter_reference(c)? {
                        Some(expansion) => {
                            let saved = self.enter_markup(&expansion);
                            let mut inner = expansion.cursor();
                            let result = self.expand_parameters(&mut inner, out);
                            self.place = saved;
                            self.end_expansion();
                            result?;
                            if out.text.starts_with("<!ELEMENT")
                                && !is_balanced(out.text.get(start..).unwrap_or_default())
                            {
                                let message =
                                    "a group starts or ends in a parameter entity, but is not in it as a whole";
                                self.violation(c, "Proper Group/PE Nesting", message.to_owned());
                            }
                            if out.ended {
                                // The declaration ends in the entity, which
                                // is only a validity error (VC: Proper
                                // Declaration/PE Nesting).
                                let message = "a declaration ends in a parameter entity, but starts outside";
                                self.violation(c, "Proper Declaration/PE Nesting", message.to_owned());
                                inner.skip_ws();
                                if !inner.at_end() {
                                    let message = "a parameter entity with the end of a declaration and more";
                                    return Err(Error::unsupported(message));
                                }
                                return Ok(());
                            }
                        }
                        None => out.complete = false,
                    }
                    out.text.push(' ');
                    continue;
                }
                '"' | '\'' if out.quote.is_none() => out.quote = Some(ch),
                _ if out.quote == Some(ch) => out.quote = None,
                '>' if out.quote.is_none() => {
                    out.text.push(ch);
                    out.ended = true;
                    return Ok(());
                }
                _ => {}
            }
            out.text.push(ch);
        }
        Ok(())
    }

    fn require_ws(&self, c: &mut Cursor<'_>) -> Result<()> {
        if c.skip_ws() { Ok(()) } else { Err(self.error(c, "expected whitespace in declaration")) }
    }

    /// `EntityDecl ::= GEDecl | PEDecl`
    fn entity_declaration(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        c.eat("<!ENTITY");
        let ignored = self.ignoring;
        self.require_ws(c)?;
        let parameter = c.eat("%");
        if parameter {
            self.require_ws(c)?;
        }
        let name = self.nc_name(c, "an entity")?.to_owned();
        self.require_ws(c)?;
        let content = if c.starts_with("\"") || c.starts_with("'") {
            self.entity_value(c)?
        } else {
            let id = self.external_id(c)?;
            let had_ws = c.skip_ws();
            if had_ws && c.eat("NDATA") {
                if parameter {
                    return Err(self.error(c, "parameter entities cannot be unparsed"));
                }
                self.require_ws(c)?;
                let notation = self.nc_name(c, "a notation")?;
                self.use_notation(c, "Notation Declared", notation);
                EntityContent::Unparsed
            } else {
                EntityContent::Parsed(id)
            }
        };
        c.skip_ws();
        if !c.eat(">") {
            return Err(self.error(c, "expected '>' at the end of the entity declaration"));
        }
        if ignored {
            return Ok(());
        }
        // The first declaration is binding (§4.2); predefined entities keep
        // their built-in meaning.
        let entity = Entity { content, external_markup: self.place.external_markup };
        if parameter {
            self.parameter_entities.entry(name).or_insert(entity);
        } else if predefined_entity(&name).is_none() && !self.entities.contains_key(&name) {
            if matches!(entity.content, EntityContent::Unparsed) {
                self.sink.unparsed_entity(&name)?;
            }
            self.entities.insert(name, entity);
        }
        Ok(())
    }

    /// `EntityValue`: character references and parameter entities are
    /// expanded at declaration time; general entity references are kept for
    /// expansion at use (§4.4).
    fn entity_value(&mut self, c: &mut Cursor<'_>) -> Result<EntityContent> {
        let quote = c.bump();
        let mut value = String::new();
        let complete = self.entity_text(c, &mut value, quote)?;
        Ok(if complete { EntityContent::Internal(Rc::from(value)) } else { EntityContent::Unknown })
    }

    /// Reads up to `quote` or, in a parameter entity within the value, up
    /// to the end: quotes are data there (§4.4.5). Returns whether all
    /// references were replaced.
    fn entity_text(&mut self, c: &mut Cursor<'_>, value: &mut String, quote: Option<char>) -> Result<bool> {
        let mut complete = true;
        loop {
            match c.bump() {
                ch if ch == quote => return Ok(complete),
                None => return Err(self.error(c, "unterminated entity value")),
                Some('%') if !self.place.external_markup => {
                    let message = "'%' is not allowed in entity values of the internal subset";
                    return Err(self.error(c, message));
                }
                Some('%') => match self.parameter_reference(c)? {
                    Some(expansion) => {
                        let saved = self.enter_markup(&expansion);
                        let result = self.entity_text(&mut expansion.cursor(), value, None);
                        self.place = saved;
                        self.end_expansion();
                        complete &= result?;
                    }
                    None => complete = false,
                },
                Some('&') => {
                    if c.eat("#") {
                        value.push(self.char_reference(c)?);
                    } else {
                        let name = self.entity_name(c)?;
                        value.push('&');
                        value.push_str(name);
                        value.push(';');
                    }
                }
                Some(ch) => value.push(ch),
            }
        }
    }

    /// `AttlistDecl ::= '<!ATTLIST' S Name AttDef* S? '>'`
    fn attlist_declaration(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        c.eat("<!ATTLIST");
        self.require_ws(c)?;
        let element = c.name().ok_or_else(|| self.error(c, "expected an element name"))?.to_owned();
        loop {
            let had_ws = c.skip_ws();
            if c.eat(">") {
                return Ok(());
            }
            if !had_ws {
                return Err(self.error(c, "expected whitespace in attribute-list declaration"));
            }
            let name = c.name().ok_or_else(|| self.error(c, "expected an attribute name"))?.to_owned();
            self.require_ws(c)?;
            let kind = self.attribute_type(c)?;
            self.require_ws(c)?;
            let presence = if c.eat("#REQUIRED") {
                Presence::Required
            } else if c.eat("#IMPLIED") {
                Presence::Implied
            } else if c.eat("#FIXED") {
                self.require_ws(c)?;
                Presence::Fixed(self.attribute_value(c)?)
            } else {
                Presence::Default(self.attribute_value(c)?)
            };
            // The first declaration of an attribute is binding (XML §3.3).
            if !self.ignoring && self.declared_attributes.insert((element.clone(), name.clone())) {
                let external = self.place.external_markup;
                let declaration = AttributeDeclaration { name, kind, presence, external };
                self.check_attribute_declaration(c, &element, &declaration);
                self.attributes.entry(element.clone()).or_default().push(declaration);
            }
        }
    }

    /// Parses an `AttType`.
    fn attribute_type(&mut self, c: &mut Cursor<'_>) -> Result<AttributeKind> {
        for (keyword, kind) in [
            ("CDATA", AttributeKind::Cdata),
            ("IDREFS", AttributeKind::Idrefs),
            ("IDREF", AttributeKind::Idref),
            ("ID", AttributeKind::Id),
            ("ENTITY", AttributeKind::Entity),
            ("ENTITIES", AttributeKind::Entities),
            ("NMTOKENS", AttributeKind::Nmtokens),
            ("NMTOKEN", AttributeKind::Nmtoken),
        ] {
            if c.eat(keyword) {
                return Ok(kind);
            }
        }
        let notation = c.eat("NOTATION");
        if notation {
            self.require_ws(c)?;
        }
        if !c.eat("(") {
            return Err(self.error(c, "invalid attribute type"));
        }
        let list = c.until(")").ok_or_else(|| self.error(c, "unterminated enumeration"))?;
        c.eat(")");
        let valid = |t: &str| if notation { is_ncname(t) } else { is_nmtoken(t) };
        let values: Vec<String> = list.split('|').map(|t| trim_xml_whitespace(t).to_owned()).collect();
        if !values.iter().all(|t| valid(t)) {
            return Err(self.error(c, "invalid enumerated attribute type"));
        }
        Ok(if notation { AttributeKind::Notation(values) } else { AttributeKind::Enumeration(values) })
    }

    /// `NotationDecl ::= '<!NOTATION' S Name S (ExternalID | PublicID) S? '>'`
    fn notation_declaration(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        c.eat("<!NOTATION");
        self.require_ws(c)?;
        let name = self.nc_name(c, "a notation")?;
        self.declare_notation(c, name);
        self.require_ws(c)?;
        if c.eat("PUBLIC") {
            self.require_ws(c)?;
            self.public_id(c)?;
            if c.skip_ws() && !c.starts_with(">") {
                self.quoted(c)?;
            }
        } else {
            self.external_id(c)?;
        }
        self.end_declaration(c)
    }

    fn end_declaration(&self, c: &mut Cursor<'_>) -> Result<()> {
        c.skip_ws();
        if c.eat(">") { Ok(()) } else { Err(self.error(c, "expected '>' at the end of the declaration")) }
    }

    /// `elementdecl ::= '<!ELEMENT' S Name S contentspec S? '>'`
    fn element_declaration(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        c.eat("<!ELEMENT");
        self.require_ws(c)?;
        let name = c.name().ok_or_else(|| self.error(c, "expected an element name"))?;
        self.require_ws(c)?;
        let content = if c.starts_with("(") {
            self.content_model(c)?
        } else if c.eat("EMPTY") {
            Content::Empty
        } else if c.eat("ANY") {
            Content::Any
        } else {
            return Err(self.error(c, "expected EMPTY, ANY or a content model"));
        };
        self.end_declaration(c)?;
        self.declare_element(c, name, content);
        Ok(())
    }

    /// `Mixed` or `children` (§3.2.1, §3.2.2).
    fn content_model(&self, c: &mut Cursor<'_>) -> Result<Content> {
        c.eat("(");
        c.skip_ws();
        if c.eat("#PCDATA") { self.mixed_model(c) } else { self.element_model(c) }
    }

    /// The rest of `Mixed` after `#PCDATA`.
    fn mixed_model(&self, c: &mut Cursor<'_>) -> Result<Content> {
        let mut names = Vec::new();
        loop {
            c.skip_ws();
            if c.eat(")") {
                return match c.eat("*") || names.is_empty() {
                    true => Ok(Content::Mixed(names)),
                    false => Err(self.error(c, "expected '*' after a mixed content model with elements")),
                };
            }
            if !c.eat("|") {
                return Err(self.error(c, "expected '|' or ')' in the mixed content model"));
            }
            c.skip_ws();
            let name = c.name().ok_or_else(|| self.error(c, "expected an element name in the mixed content model"))?;
            names.push(name.to_owned());
        }
    }

    /// The rest of `children` after the first parenthesis.
    fn element_model(&self, c: &mut Cursor<'_>) -> Result<Content> {
        /// An open group with its separator.
        #[derive(Default)]
        struct Group {
            members: Vec<Fragment>,
            separator: Option<char>,
        }
        let mut builder = ModelBuilder::default();
        let mut groups: Vec<Group> = vec![Group::default()];
        loop {
            c.skip_ws();
            if c.eat("(") {
                groups.push(Group::default());
                continue;
            }
            let name = c.name().ok_or_else(|| self.error(c, "expected an element name or '(' in the content model"))?;
            let mut particle = builder.element(name);
            loop {
                // The end of a particle.
                let occurrence = match c.peek() {
                    Some('?') => Occurrence::Optional,
                    Some('*') => Occurrence::ZeroOrMore,
                    Some('+') => Occurrence::OneOrMore,
                    _ => Occurrence::Once,
                };
                if occurrence != Occurrence::Once {
                    c.bump();
                }
                particle = builder.occurring(particle, occurrence);
                let Some(group) = groups.last_mut() else { return Ok(Content::Children(builder.finish(particle))) };
                group.members.push(particle);
                c.skip_ws();
                if c.eat(")") {
                    particle = builder.group(&group.members, group.separator == Some('|'));
                    groups.pop();
                    continue;
                }
                let next = c.peek().filter(|ch| matches!(ch, '|' | ','));
                if next.is_none() || group.separator.is_some_and(|s| Some(s) != next) {
                    return Err(self.error(c, "expected the separator of the group or ')' in the content model"));
                }
                group.separator = next;
                c.bump();
                break;
            }
        }
    }
}

/// Whether every parenthesis has its partner in the text.
fn is_balanced(text: &str) -> bool {
    let mut open = 0_usize;
    for c in text.chars() {
        match c {
            '(' => open += 1,
            ')' if open == 0 => return false,
            ')' => open -= 1,
            _ => {}
        }
    }
    open == 0
}

/// The text of a declaration after the replacement of parameter entities.
struct ExpandedDeclaration {
    text: String,
    /// The quote of the literal that the text ends in.
    quote: Option<char>,
    /// Whether all references were replaced.
    complete: bool,
    /// Whether the end of the declaration was copied.
    ended: bool,
}

/// Whether the declaration at the cursor contains a `%` that starts a
/// reference.
fn has_parameter_references(c: &Cursor<'_>) -> bool {
    let mut quote = None;
    let mut characters = c.rest().chars().peekable();
    while let Some(ch) = characters.next() {
        match ch {
            '%' if characters.peek().copied().is_some_and(is_name_start_char) => return true,
            '"' | '\'' if quote.is_none() => quote = Some(ch),
            _ if quote == Some(ch) => quote = None,
            '>' if quote.is_none() => return false,
            _ => {}
        }
    }
    false
}
