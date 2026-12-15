//! Document type declarations (XML 1.0 §2.8, §4.2).
//!
//! Supported: internal general entities, attribute-list declarations
//! (default values and value normalization), and syntactic skipping of
//! element and notation declarations. External DTD subsets and external
//! entities are recognized but never loaded. Parameter-entity references
//! are not supported and raise `pgnx:PGNX0002`.

use std::rc::Rc;

use pegnix_xdm::chars::is_nmtoken;
use pegnix_xdm::{Error, Result};

use super::cursor::Cursor;
use super::{AttributeDefault, Entity, Parser, predefined_entity};

impl Parser<'_> {
    /// `doctypedecl ::= '<!DOCTYPE' S Name (S ExternalID)? S? ('[' intSubset ']' S?)? '>'`
    pub(super) fn doctype(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        c.eat("<!DOCTYPE");
        if !c.skip_ws() {
            return Err(self.error(c, "expected whitespace after <!DOCTYPE"));
        }
        c.name().ok_or_else(|| self.error(c, "expected the document type name"))?;
        let had_ws = c.skip_ws();
        if had_ws && (c.starts_with("SYSTEM") || c.starts_with("PUBLIC")) {
            self.external_id(c)?;
            self.external_declarations = true;
            c.skip_ws();
        }
        if c.eat("[") {
            self.internal_subset(c)?;
            if !c.eat("]") {
                return Err(self.error(c, "expected ']' at the end of the internal subset"));
            }
            c.skip_ws();
        }
        if !c.eat(">") {
            return Err(self.error(c, "expected '>' at the end of the document type declaration"));
        }
        Ok(())
    }

    /// `ExternalID ::= 'SYSTEM' S SystemLiteral | 'PUBLIC' S PubidLiteral S SystemLiteral`
    fn external_id(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        let public = c.eat("PUBLIC");
        if !public && !c.eat("SYSTEM") {
            return Err(self.error(c, "expected SYSTEM or PUBLIC"));
        }
        if !c.skip_ws() {
            return Err(self.error(c, "expected whitespace in external identifier"));
        }
        if public {
            let id = self.quoted(c)?;
            let valid = id.chars().all(|ch| ch.is_ascii_alphanumeric() || " \r\n-'()+,./:=?;!*#@$_%".contains(ch));
            if !valid {
                return Err(self.error(c, "invalid character in public identifier"));
            }
            if !c.skip_ws() {
                return Err(self.error(c, "expected a system literal"));
            }
        }
        self.quoted(c)?;
        Ok(())
    }

    fn internal_subset(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        loop {
            c.skip_ws();
            if c.starts_with("]") {
                return Ok(());
            }
            if c.at_end() {
                return Err(self.error(c, "unterminated internal subset"));
            }
            if c.starts_with("%") {
                return Err(Error::unsupported("parameter-entity references are not supported"));
            } else if c.starts_with("<!ENTITY") {
                self.entity_declaration(c)?;
            } else if c.starts_with("<!ATTLIST") {
                self.attlist_declaration(c)?;
            } else if c.starts_with("<!ELEMENT") || c.starts_with("<!NOTATION") {
                self.skip_declaration(c)?;
            } else if c.starts_with("<!--") {
                self.comment(c)?;
            } else if c.starts_with("<?") {
                self.processing_instruction(c)?;
            } else {
                return Err(self.error(c, "invalid markup in the internal subset"));
            }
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
        let entity = if c.starts_with("\"") || c.starts_with("'") {
            Entity::Internal(Rc::from(self.entity_value(c)?))
        } else {
            self.external_id(c)?;
            let had_ws = c.skip_ws();
            let unparsed = had_ws && c.eat("NDATA");
            if unparsed {
                if parameter {
                    return Err(self.error(c, "parameter entities cannot be unparsed"));
                }
                self.require_ws(c)?;
                c.name().ok_or_else(|| self.error(c, "expected a notation name"))?;
            }
            Entity::External { unparsed }
        };
        c.skip_ws();
        if !c.eat(">") {
            return Err(self.error(c, "expected '>' at the end of the entity declaration"));
        }
        // The first declaration is binding (§4.2); predefined entities keep
        // their built-in meaning; parameter entities are not used.
        if !parameter && predefined_entity(&name).is_none() && !self.entities.contains_key(&name) {
            if matches!(entity, Entity::External { unparsed: true }) {
                self.sink.unparsed_entity(&name)?;
            }
            self.entities.insert(name, entity);
        }
        Ok(())
    }

    /// `EntityValue`: character references are expanded at declaration
    /// time; general entity references are kept for expansion at use.
    fn entity_value(&mut self, c: &mut Cursor<'_>) -> Result<String> {
        let quote = c.bump().unwrap_or('"');
        let mut value = String::new();
        loop {
            match c.peek() {
                None => return Err(self.error(c, "unterminated entity value")),
                Some(q) if q == quote => {
                    c.bump();
                    return Ok(value);
                }
                Some('%') => return Err(Error::unsupported("parameter-entity references are not supported")),
                Some('&') => {
                    c.bump();
                    if c.eat("#") {
                        value.push(self.char_reference(c)?);
                    } else {
                        let name = self.entity_name(c)?;
                        value.push('&');
                        value.push_str(name);
                        value.push(';');
                    }
                }
                Some(ch) => {
                    c.bump();
                    value.push(ch);
                }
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
        if !list.split('|').all(|t| is_nmtoken(pegnix_xdm::chars::trim_xml_whitespace(t))) {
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
