//! Document type declarations (XML 1.0 §2.8, §4.2).
//!
//! Supported: general and parameter entities, the external subset,
//! conditional sections, attribute-list declarations (default values and
//! value normalization), and element and notation declarations, which only
//! matter for validation (`validity.rs`). External entities are read through
//! the resolver of the options; what it does not provide stays unread, and
//! then the rules of §5.1 for non-validating processors apply.

use std::sync::Arc;

use nimloth_xdm::chars::{
    is_name_char, is_name_start_char, is_ncname, is_nmtoken, is_public_id_char, is_xml_whitespace, trim_xml_whitespace,
};
use nimloth_xdm::{Result, UnparsedEntity};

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
            self.s.external_declarations = true;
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
                self.s.unread = true;
                Ok(())
            }
        }
    }

    /// Reads the declarations of an entity.
    fn included_declarations(&mut self, expansion: &Expansion) -> Result<()> {
        let saved = self.enter_markup(expansion);
        let result = self.declarations(&mut expansion.cursor());
        self.s.place = saved;
        result
    }

    /// Whether what is read is in the external subset or in a parameter entity, also an internal one: that is what
    /// `standalone` is about (XML §2.9, §4.1).
    pub(super) fn in_external_markup(&self) -> bool {
        self.s.place.external_markup || self.s.entity_stack.iter().any(|name| name.starts_with('%'))
    }

    /// Enters an entity of the DTD; returns the previous place.
    fn enter_markup(&mut self, expansion: &Expansion) -> Place {
        let place = match expansion.uri() {
            Some(uri) => Place { base: Some(uri), external_markup: true, entity_floor: None },
            None => self.s.place.clone(),
        };
        std::mem::replace(&mut self.s.place, place)
    }

    /// Starts the expansion of a parameter entity after `%`. `None` if it
    /// stays unread; then later declarations do not count.
    fn parameter_reference(&mut self, c: &mut Cursor<'_>) -> Result<Option<Expansion>> {
        let name = self.entity_name(c)?;
        self.s.external_declarations = true;
        if self.validates() && !self.s.parameter_entities.contains_key(name) {
            self.violation(c, "Entity Declared", format!("the parameter entity '{name}' is not declared"));
            let nothing = Expansion { text: Arc::from(""), origin: Origin::Internal };
            return self.enter(c, &format!("%{name}"), nothing).map(Some);
        }
        let expansion = match self.s.parameter_entities.get(name).map(|e| e.content.clone()) {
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
                self.s.unread = true;
                self.s.ignoring = !self.s.standalone;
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
        let resolved = self.s.place.base.as_deref().and_then(|base| nimloth_xdm::uri::resolve(base, system));
        Ok(ExternalId { uri: resolved.map_or_else(|| Arc::from(system), Arc::from), public: public_id })
    }

    /// `PubidLiteral`, with normalized white space (§4.2.2).
    fn public_id(&mut self, c: &mut Cursor<'_>) -> Result<Arc<str>> {
        let id = self.quoted(c)?;
        if !id.chars().all(is_public_id_char) {
            return Err(self.error(c, "invalid character in public identifier"));
        }
        let words: Vec<&str> = id.split_ascii_whitespace().collect();
        Ok(Arc::from(words.join(" ")))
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
        let mut markup = Markup::default();
        let mut start = c.pos;
        loop {
            c.skip_ws();
            // For the previous declaration.
            self.charge(c, start)?;
            start = c.pos;
            if c.at_end() {
                return match (c.is_main(), markup.sections.is_empty()) {
                    (true, _) => Err(self.error(c, "unterminated internal subset")),
                    (false, true) => Ok(()),
                    (false, false) => Err(self.error(c, "unterminated conditional section")),
                };
            }
            if c.is_main() && c.starts_with("]") {
                return Ok(());
            }
            self.markup(c, &mut markup, 0)?;
            match markup.state {
                State::Between => {}
                State::Declaration => return Err(self.error(c, "unterminated declaration")),
                State::Section | State::Ignored(_) => {
                    return Err(self.error(c, "unterminated conditional section"));
                }
            }
        }
    }

    /// Reads what starts at `c`, as far as it is in this text. `entity`
    /// numbers the text among those of [`Markup`].
    fn markup(&mut self, c: &mut Cursor<'_>, m: &mut Markup, entity: usize) -> Result<()> {
        if !m.sections.is_empty() && c.eat("]]>") {
            if m.sections.pop() != Some(entity) {
                self.improper_section(c);
            }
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
        } else if c.starts_with("<![") && self.s.place.external_markup {
            c.eat("<![");
            m.begin(State::Section, entity, &self.s.place);
            self.expand(c, m, entity)?;
        } else if ["<!ENTITY", "<!ATTLIST", "<!ELEMENT", "<!NOTATION"].iter().any(|d| c.starts_with(d)) {
            if self.s.place.external_markup && !is_whole_declaration(c) {
                m.begin(State::Declaration, entity, &self.s.place);
                self.expand(c, m, entity)?;
            } else {
                self.declaration(c)?;
            }
        } else {
            return Err(self.error(c, "invalid markup in the document type declaration"));
        }
        Ok(())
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

    /// Continues the declaration or conditional section (§3.4) of `m`, up to
    /// its end or that of the text. References to parameter entities are
    /// replaced first, except in literals (§4.4.8).
    fn expand(&mut self, c: &mut Cursor<'_>, m: &mut Markup, entity: usize) -> Result<()> {
        loop {
            match m.state {
                State::Between => return Ok(()),
                State::Ignored(depth) => {
                    let Some(next) = c.rest().find(['<', ']']) else {
                        c.pos = c.text.len();
                        return Ok(());
                    };
                    c.pos += next;
                    if c.eat("<![") {
                        m.state = State::Ignored(depth + 1);
                    } else if !c.eat("]]>") {
                        c.pos += 1;
                    } else if depth > 1 {
                        m.state = State::Ignored(depth - 1);
                    } else {
                        m.state = State::Between;
                        if m.start != entity {
                            self.improper_section(c);
                        }
                    }
                }
                State::Section => match c.bump() {
                    None => return Ok(()),
                    Some('%') => self.expand_reference(c, m)?,
                    Some('[') => self.open_section(c, m, entity)?,
                    Some(ch) if is_name_char(ch) || is_xml_whitespace(ch) => m.text.push(ch),
                    Some(_) => return Err(self.error(c, "expected 'INCLUDE [' or 'IGNORE ['")),
                },
                State::Declaration => match c.bump() {
                    None => return Ok(()),
                    Some('%') if m.quote.is_none() && c.peek().is_some_and(is_name_start_char) => {
                        self.expand_reference(c, m)?;
                    }
                    Some(ch) => {
                        m.text.push(ch);
                        match m.quote {
                            None if ch == '>' => self.end_expanded(c, m, entity)?,
                            None if matches!(ch, '"' | '\'') => m.quote = Some(ch),
                            Some(quote) if quote == ch => m.quote = None,
                            _ => {}
                        }
                    }
                },
            }
        }
    }

    /// A reference after `%` within a declaration or the beginning of a
    /// conditional section. The entity may contain the end of it, and more
    /// after that, even the beginning of something that ends outside. All
    /// that is only a validity error.
    fn expand_reference(&mut self, c: &mut Cursor<'_>, m: &mut Markup) -> Result<()> {
        m.text.push(' ');
        let start = m.text.len();
        m.reference = start;
        let Some(expansion) = self.parameter_reference(c)? else {
            m.text.push(' ');
            m.complete = false;
            return Ok(());
        };
        let begun = m.begun;
        let saved = self.enter_markup(&expansion);
        m.entities += 1;
        let result = self.expand_entity(&mut expansion.cursor(), m, m.entities);
        self.s.place = saved;
        self.end_expansion();
        result?;
        if m.begun == begun && m.state == State::Declaration {
            self.check_groups(c, m, start);
        }
        m.text.push(' ');
        Ok(())
    }

    /// All of an entity that is referred to within markup.
    fn expand_entity(&mut self, c: &mut Cursor<'_>, m: &mut Markup, entity: usize) -> Result<()> {
        loop {
            if m.state != State::Between {
                self.expand(c, m, entity)?;
            }
            // Outside of declarations, white space may also be at the end.
            if m.state == State::Between {
                c.skip_ws();
            }
            if c.at_end() {
                return Ok(());
            }
            self.markup(c, m, entity)?;
        }
    }

    /// The `[` after the keyword of a conditional section.
    fn open_section(&mut self, c: &mut Cursor<'_>, m: &mut Markup, entity: usize) -> Result<()> {
        if m.start != entity {
            self.improper_section(c);
        }
        match trim_xml_whitespace(&m.text) {
            "INCLUDE" => {
                m.sections.push(m.start);
                m.state = State::Between;
            }
            "IGNORE" => m.state = State::Ignored(1),
            // What it would include does not count anyway.
            "" if !m.complete => m.state = State::Ignored(1),
            _ => return Err(self.error(c, "expected 'INCLUDE [' or 'IGNORE ['")),
        }
        Ok(())
    }

    fn improper_section(&mut self, c: &Cursor<'_>) {
        let message = "a conditional section starts or ends in a parameter entity, but is not in it as a whole";
        self.violation(c, "Proper Conditional Section/PE Nesting", message.to_owned());
    }

    /// VC: Proper Group/PE Nesting, for the text from `start`.
    fn check_groups(&mut self, c: &Cursor<'_>, m: &Markup, start: usize) {
        if m.text.starts_with("<!ELEMENT") && !is_balanced(m.text.get(start..).unwrap_or_default()) {
            let message = "a group starts or ends in a parameter entity, but is not in it as a whole";
            self.violation(c, "Proper Group/PE Nesting", message.to_owned());
        }
    }

    /// The end of a declaration, after its `>`.
    fn end_expanded(&mut self, c: &Cursor<'_>, m: &mut Markup, entity: usize) -> Result<()> {
        if m.start != entity {
            self.check_groups(c, m, m.reference);
            let message = "a declaration starts or ends in a parameter entity, but is not in it as a whole";
            self.violation(c, "Proper Declaration/PE Nesting", message.to_owned());
        }
        m.state = State::Between;
        // Otherwise it depends on an unread entity.
        if let Some(place) = m.place.take().filter(|_| m.complete) {
            let origin = match &place.base {
                Some(uri) => Origin::Expanded(Arc::clone(uri)),
                None => Origin::Internal,
            };
            let saved = std::mem::replace(&mut self.s.place, place);
            let mut expanded = Cursor::new(&m.text, origin);
            self.declaration(&mut expanded)?;
            self.s.place = saved;
            expanded.skip_ws();
            if !expanded.at_end() {
                return Err(self.error(&expanded, "unexpected text in a declaration"));
            }
        }
        Ok(())
    }

    fn require_ws(&self, c: &mut Cursor<'_>) -> Result<()> {
        if c.skip_ws() { Ok(()) } else { Err(self.error(c, "expected whitespace in declaration")) }
    }

    /// `EntityDecl ::= GEDecl | PEDecl`
    fn entity_declaration(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        c.eat("<!ENTITY");
        let ignored = self.s.ignoring;
        self.require_ws(c)?;
        let parameter = c.eat("%");
        if parameter {
            self.require_ws(c)?;
        }
        let name = self.nc_name(c, "an entity")?.to_owned();
        self.require_ws(c)?;
        let mut unparsed = None;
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
                unparsed = Some(UnparsedEntity {
                    system_id: id.uri.to_string(),
                    public_id: id.public.as_deref().map(str::to_owned),
                });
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
        let entity = Entity { content, external_markup: self.in_external_markup() };
        let known = if parameter { self.s.parameter_entities.get_mut(&name) } else { self.s.entities.get_mut(&name) };
        if let Some(known) = known {
            // For standalone documents it is enough that one of them is not in external markup (§4.1).
            known.external_markup &= entity.external_markup;
        } else if parameter {
            self.s.parameter_entities.insert(name, entity);
        } else if predefined_entity(&name).is_none() {
            if let Some(unparsed) = unparsed {
                self.sink.unparsed_entity(&name, unparsed)?;
            }
            self.s.entities.insert(name, entity);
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
        Ok(if complete { EntityContent::Internal(Arc::from(value)) } else { EntityContent::Unknown })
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
                Some('%') if !self.s.place.external_markup => {
                    let message = "'%' is not allowed in entity values of the internal subset";
                    return Err(self.error(c, message));
                }
                Some('%') => match self.parameter_reference(c)? {
                    Some(expansion) => {
                        let saved = self.enter_markup(&expansion);
                        let result = self.entity_text(&mut expansion.cursor(), value, None);
                        self.s.place = saved;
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
                Presence::Fixed(self.default_value(c)?)
            } else {
                Presence::Default(self.default_value(c)?)
            };
            // The first declaration of an attribute is binding (XML §3.3).
            if !self.s.ignoring && self.s.declared_attributes.insert((element.clone(), name.clone())) {
                let external = self.in_external_markup();
                let declaration = AttributeDeclaration { name, kind, presence, external };
                self.check_attribute_declaration(c, &element, &declaration);
                self.s.attributes.entry(element.clone()).or_default().add(declaration);
            }
        }
    }

    /// The default value of an attribute. If the declaration does not count (XML §5.1), only the form of the value
    /// matters, as nobody knows what the entities in it are.
    fn default_value(&mut self, c: &mut Cursor<'_>) -> Result<String> {
        if !self.s.ignoring {
            return Ok(self.attribute_value(c)?.into_owned());
        }
        let Some(quote) = c.peek().filter(|q| matches!(q, '"' | '\'')) else {
            return Err(self.error(c, "expected a quoted attribute value"));
        };
        c.bump();
        loop {
            match c.bump() {
                None => return Err(self.error(c, "unterminated attribute value")),
                Some('<') => return Err(self.error(c, "'<' is not allowed in attribute values")),
                Some('&') if c.eat("#") => {
                    self.char_reference(c)?;
                }
                Some('&') => {
                    self.entity_name(c)?;
                }
                Some(ch) if ch == quote => return Ok(String::new()),
                Some(_) => {}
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
        if self.options.skip_element_whitespace && !self.s.ignoring {
            let only_elements = matches!(content, Content::Children(_));
            self.s.element_content.entry(name.to_owned()).or_insert(only_elements);
        }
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

/// What is open in declarations with references to parameter entities.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum State {
    /// Nothing but `INCLUDE` sections.
    #[default]
    Between,
    Declaration,
    /// A conditional section before its `[`.
    Section,
    /// `IGNORE` sections, with their number.
    Ignored(usize),
}

/// The state while reading declarations, across the parameter entities that
/// are referred to within markup. Each such entity has a number; that of the
/// text with the first reference is 0.
#[derive(Default)]
struct Markup {
    state: State,
    /// Where the open markup starts.
    start: usize,
    place: Option<Place>,
    /// Its text after the replacement of parameter entities.
    text: String,
    /// The quote of the literal that the text ends in.
    quote: Option<char>,
    /// Whether all references were replaced.
    complete: bool,
    /// Where the last entity starts in the text.
    reference: usize,
    /// The `INCLUDE` sections that are open, with where they start.
    sections: Vec<usize>,
    /// How many entities, declarations and sections there were.
    entities: usize,
    begun: usize,
}

impl Markup {
    fn begin(&mut self, state: State, entity: usize, place: &Place) {
        self.state = state;
        self.start = entity;
        self.place = Some(place.clone());
        self.text.clear();
        self.quote = None;
        self.complete = true;
        self.reference = 0;
        self.begun += 1;
    }
}

/// Whether the declaration at the cursor ends in this text and has no
/// references to parameter entities.
fn is_whole_declaration(c: &Cursor<'_>) -> bool {
    let mut quote = None;
    let mut characters = c.rest().chars().peekable();
    while let Some(ch) = characters.next() {
        match ch {
            '%' if characters.peek().copied().is_some_and(is_name_start_char) => return false,
            '"' | '\'' if quote.is_none() => quote = Some(ch),
            _ if quote == Some(ch) => quote = None,
            '>' if quote.is_none() => return true,
            _ => {}
        }
    }
    false
}
