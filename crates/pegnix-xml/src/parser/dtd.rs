//! Document type declarations (XML 1.0 §2.8, §4.2).
//!
//! Supported: general and parameter entities, the external subset,
//! conditional sections, attribute-list declarations (default values and
//! value normalization), and syntactic skipping of element and notation
//! declarations. External entities are read through the resolver of the
//! options; what it does not provide stays unread, and then the rules of
//! §5.1 for non-validating processors apply.

use std::rc::Rc;

use pegnix_xdm::chars::{is_name_start_char, is_nmtoken, trim_xml_whitespace};
use pegnix_xdm::{Error, Result};

use super::cursor::{Cursor, Origin};
use super::{AttributeDefault, Entity, EntityContent, Expansion, ExternalId, Parser, Place, predefined_entity};

impl Parser<'_> {
    /// `doctypedecl ::= '<!DOCTYPE' S Name (S ExternalID)? S? ('[' intSubset ']' S?)? '>'`
    pub(super) fn doctype(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        c.eat("<!DOCTYPE");
        if !c.skip_ws() {
            return Err(self.error(c, "expected whitespace after <!DOCTYPE"));
        }
        c.name().ok_or_else(|| self.error(c, "expected the document type name"))?;
        let had_ws = c.skip_ws();
        let mut subset = None;
        if had_ws && (c.starts_with("SYSTEM") || c.starts_with("PUBLIC")) {
            subset = Some(self.external_id(c)?);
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
        match subset {
            Some(id) => self.external_subset(c, &id),
            None => Ok(()),
        }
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
            let id = self.quoted(c)?;
            let valid = id.chars().all(|ch| ch.is_ascii_alphanumeric() || " \r\n-'()+,./:=?;!*#@$_%".contains(ch));
            if !valid {
                return Err(self.error(c, "invalid character in public identifier"));
            }
            if !c.skip_ws() {
                return Err(self.error(c, "expected a system literal"));
            }
            // White space is normalized before matching (§4.2.2).
            let words: Vec<&str> = id.split_ascii_whitespace().collect();
            public_id = Some(Rc::from(words.join(" ")));
        }
        let system = self.quoted(c)?;
        let resolved = self.place.base.as_deref().and_then(|base| pegnix_xdm::uri::resolve(base, system));
        Ok(ExternalId { uri: resolved.map_or_else(|| Rc::from(system), Rc::from), public: public_id })
    }

    /// `intSubset` up to its `]`, or the declarations of a whole entity
    /// (`extSubsetDecl`).
    fn declarations(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        // `INCLUDE` sections that are open.
        let mut sections = 0_usize;
        loop {
            c.skip_ws();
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
        if !self.ignoring && c.starts_with("<!ENTITY") {
            self.entity_declaration(c)
        } else if !self.ignoring && c.starts_with("<!ATTLIST") {
            self.attlist_declaration(c)
        } else {
            self.skip_declaration(c)
        }
    }

    /// `includeSect` or `ignoreSect` (§3.4). Skips the latter; returns
    /// whether an `INCLUDE` section was opened.
    fn conditional_section(&mut self, c: &mut Cursor<'_>) -> Result<bool> {
        c.eat("<![");
        c.skip_ws();
        let keyword = if c.eat("%") {
            match self.parameter_reference(c)? {
                Some(expansion) => {
                    self.end_expansion();
                    trim_xml_whitespace(&expansion.text).to_owned()
                }
                // What it would include does not count anyway.
                None => "IGNORE".to_owned(),
            }
        } else {
            c.name().unwrap_or_default().to_owned()
        };
        c.skip_ws();
        if !c.eat("[") || !matches!(keyword.as_str(), "INCLUDE" | "IGNORE") {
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
        let mut text = String::new();
        if !self.expand_parameters(c, &mut text, &mut None, true)? {
            // It depends on an unread entity.
            return Ok(());
        }
        let origin = match &self.place.base {
            Some(uri) => Origin::Expanded(Rc::clone(uri)),
            None => Origin::Internal,
        };
        let mut expanded = Cursor::new(&text, origin);
        self.declaration(&mut expanded)?;
        if expanded.at_end() { Ok(()) } else { Err(self.error(&expanded, "unexpected text in a declaration")) }
    }

    /// Copies `c` to `out`, up to the end of the declaration or, within
    /// entities, of the text. Returns whether all references were replaced.
    fn expand_parameters(
        &mut self,
        c: &mut Cursor<'_>,
        out: &mut String,
        quote: &mut Option<char>,
        outermost: bool,
    ) -> Result<bool> {
        let mut complete = true;
        loop {
            let Some(ch) = c.bump() else {
                return if outermost { Err(self.error(c, "unterminated declaration")) } else { Ok(complete) };
            };
            match ch {
                '%' if quote.is_none() && c.peek().is_some_and(is_name_start_char) => {
                    out.push(' ');
                    match self.parameter_reference(c)? {
                        Some(expansion) => {
                            let saved = self.enter_markup(&expansion);
                            let result = self.expand_parameters(&mut expansion.cursor(), out, quote, false);
                            self.place = saved;
                            self.end_expansion();
                            complete &= result?;
                        }
                        None => complete = false,
                    }
                    out.push(' ');
                    continue;
                }
                '"' | '\'' if quote.is_none() => *quote = Some(ch),
                _ if *quote == Some(ch) => *quote = None,
                '>' if quote.is_none() => {
                    if !outermost {
                        // Only a validity error, but hardly useful.
                        return Err(Error::unsupported("a declaration ends in a parameter entity that it refers to"));
                    }
                    out.push(ch);
                    return Ok(complete);
                }
                _ => {}
            }
            out.push(ch);
        }
    }

    fn require_ws(&self, c: &mut Cursor<'_>) -> Result<()> {
        if c.skip_ws() { Ok(()) } else { Err(self.error(c, "expected whitespace in declaration")) }
    }

    /// `EntityDecl ::= GEDecl | PEDecl`
    fn entity_declaration(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        c.eat("<!ENTITY");
        self.require_ws(c)?;
        let parameter = c.eat("%");
        if parameter {
            self.require_ws(c)?;
        }
        let name = c.name().ok_or_else(|| self.error(c, "expected an entity name"))?.to_owned();
        if name.contains(':') {
            return Err(self.error(c, "entity names must not contain ':'"));
        }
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
                c.name().ok_or_else(|| self.error(c, "expected a notation name"))?;
                EntityContent::Unparsed
            } else {
                EntityContent::Parsed(id)
            }
        };
        c.skip_ws();
        if !c.eat(">") {
            return Err(self.error(c, "expected '>' at the end of the entity declaration"));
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
            let ty = self.attribute_type(c)?;
            let cdata = ty == pegnix_xdm::AttributeType::Untyped;
            self.require_ws(c)?;
            let default = if c.eat("#REQUIRED") || c.eat("#IMPLIED") {
                None
            } else {
                if c.eat("#FIXED") {
                    self.require_ws(c)?;
                }
                Some(self.attribute_value(c)?)
            };
            // The first declaration of an attribute is binding (XML §3.3).
            if self.declared_attributes.insert((element.clone(), name.clone())) {
                let defs = self.attribute_defaults.entry(element.clone()).or_default();
                defs.push(AttributeDefault { name, cdata, ty, default });
            }
        }
    }

    /// Parses an `AttType` (`Untyped` stands for `CDATA`).
    fn attribute_type(&mut self, c: &mut Cursor<'_>) -> Result<pegnix_xdm::AttributeType> {
        use pegnix_xdm::AttributeType;
        if c.eat("CDATA") {
            return Ok(AttributeType::Untyped);
        }
        for (keyword, ty) in [
            ("IDREFS", AttributeType::Idrefs),
            ("IDREF", AttributeType::Idrefs),
            ("ID", AttributeType::Id),
            ("ENTITY", AttributeType::Other),
            ("ENTITIES", AttributeType::Other),
            ("NMTOKENS", AttributeType::Other),
            ("NMTOKEN", AttributeType::Other),
        ] {
            if c.eat(keyword) {
                return Ok(ty);
            }
        }
        if c.eat("NOTATION") {
            self.require_ws(c)?;
        }
        if !c.eat("(") {
            return Err(self.error(c, "invalid attribute type"));
        }
        let list = c.until(")").ok_or_else(|| self.error(c, "unterminated enumeration"))?;
        c.eat(")");
        if !list.split('|').all(|t| is_nmtoken(trim_xml_whitespace(t))) {
            return Err(self.error(c, "invalid enumerated attribute type"));
        }
        Ok(AttributeType::Other)
    }

    /// Skips an element or notation declaration, honoring quoted literals.
    fn skip_declaration(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        loop {
            match c.bump() {
                None => return Err(self.error(c, "unterminated declaration")),
                Some('>') => return Ok(()),
                Some(q @ ('"' | '\'')) => {
                    let mut buf = [0u8; 4];
                    c.until(q.encode_utf8(&mut buf)).ok_or_else(|| self.error(c, "unterminated literal"))?;
                    c.bump();
                }
                Some(_) => {}
            }
        }
    }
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
