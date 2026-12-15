//! The XML 1.0 parser proper.
//!
//! Parsing is iterative over the element structure (no recursion per
//! element), so deep documents cannot overflow the stack; only entity
//! expansion recurses, bounded by `ParseOptions::max_entity_nesting`.

mod content;
mod cursor;
mod dtd;

use std::collections::HashMap;
use std::rc::Rc;

use pegnix_xdm::chars::is_xml_char;
use pegnix_xdm::{Error, Location, PegnixCode, Result, namespaces};

use crate::options::ParseOptions;
use crate::sink::Sink;
use cursor::Cursor;

pub(crate) enum Entity {
    Internal(Rc<str>),
    External { unparsed: bool },
}

pub(crate) struct AttributeDefault {
    name: String,
    cdata: bool,
    ty: pegnix_xdm::AttributeType,
    default: Option<String>,
}

pub(crate) struct Parser<'a> {
    options: &'a ParseOptions,
    sink: &'a mut dyn Sink,
    main_text: &'a str,
    entities: HashMap<String, Entity>,
    attribute_defaults: HashMap<String, Vec<AttributeDefault>>,
    declared_attributes: std::collections::HashSet<(String, String)>,
    /// Prefixes declared by each open element (for scope exit).
    scopes: Vec<Vec<Option<String>>>,
    /// Current binding stack per prefix (`None` = default namespace).
    bindings: HashMap<Option<String>, Vec<String>>,
    /// Whether the DTD has an external subset or parameter-entity
    /// references, in which case undeclared entities are not a
    /// well-formedness error (XML 1.0 §4.1, WFC: Entity Declared).
    external_declarations: bool,
    /// Raw names of the open elements.
    open: Vec<String>,
    /// Elements below this depth may not be closed (inside an entity).
    floor: usize,
    entity_stack: Vec<String>,
    expansions: usize,
    expanded_bytes: usize,
    /// Position in the main document of the outermost entity reference
    /// being expanded, for error locations.
    reference_position: Option<usize>,
}

pub(crate) fn parse(text: &str, options: &ParseOptions, sink: &mut dyn Sink) -> Result<()> {
    let mut parser = Parser {
        options,
        sink,
        main_text: text,
        entities: HashMap::new(),
        attribute_defaults: HashMap::new(),
        declared_attributes: std::collections::HashSet::new(),
        scopes: Vec::new(),
        bindings: HashMap::new(),
        external_declarations: false,
        open: Vec::new(),
        floor: 0,
        entity_stack: Vec::new(),
        expansions: 0,
        expanded_bytes: 0,
        reference_position: None,
    };
    let mut c = Cursor::new(text, true);
    parser.document(&mut c)
}

impl Parser<'_> {
    pub(crate) fn error(&self, c: &Cursor<'_>, message: impl Into<String>) -> Error {
        let position = if c.is_main { Some(c.pos) } else { self.reference_position };
        let error = Error::pegnix(PegnixCode::MalformedXml, message);
        match position {
            Some(p) => {
                let span = pegnix_xdm::Span::new(p, p);
                let Location { line, column } = span.location(self.main_text);
                error.with_location(Location { line, column })
            }
            None => error,
        }
    }

    /// `document ::= prolog element Misc*`
    fn document(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        if c.starts_with("<?xml") && c.rest()[5..].starts_with(|ch: char| ch.is_ascii_whitespace()) {
            self.xml_declaration(c)?;
        }
        self.misc(c)?;
        if c.starts_with("<!DOCTYPE") {
            self.doctype(c)?;
            self.misc(c)?;
        }
        if !c.starts_with("<") || c.starts_with("</") || c.starts_with("<!") || c.starts_with("<?") {
            return Err(self.error(c, "expected the document element"));
        }
        self.element_tree(c)?;
        self.misc(c)?;
        if !c.at_end() {
            return Err(self.error(c, "unexpected content after the document element"));
        }
        Ok(())
    }

    /// `Misc ::= Comment | PI | S`, emitting comments and PIs.
    fn misc(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        loop {
            c.skip_ws();
            if c.starts_with("<!--") {
                let text = self.comment(c)?;
                self.sink.comment(&text)?;
            } else if c.starts_with("<?") {
                let (target, data) = self.processing_instruction(c)?;
                self.sink.processing_instruction(&target, &data)?;
            } else {
                return Ok(());
            }
        }
    }

    fn quoted<'s>(&self, c: &mut Cursor<'s>) -> Result<&'s str> {
        let quote = match c.peek() {
            Some(q @ ('"' | '\'')) => q,
            _ => return Err(self.error(c, "expected a quoted value")),
        };
        c.bump();
        let mut buf = [0u8; 4];
        let value = c.until(quote.encode_utf8(&mut buf)).ok_or_else(|| self.error(c, "unterminated quoted value"))?;
        c.bump();
        Ok(value)
    }

    /// `XMLDecl ::= '<?xml' VersionInfo EncodingDecl? SDDecl? S? '?>'`
    fn xml_declaration(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        c.eat("<?xml");
        let mut seen_version = false;
        let mut order = 0;
        loop {
            let had_ws = c.skip_ws();
            if c.eat("?>") {
                break;
            }
            if !had_ws {
                return Err(self.error(c, "malformed XML declaration"));
            }
            let name = c.name().ok_or_else(|| self.error(c, "malformed XML declaration"))?;
            c.skip_ws();
            if !c.eat("=") {
                return Err(self.error(c, "expected '=' in the XML declaration"));
            }
            c.skip_ws();
            let value = self.quoted(c)?;
            let (rank, valid) = match name {
                "version" => {
                    seen_version = true;
                    let digits = value.strip_prefix("1.");
                    (0, digits.is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())))
                }
                "encoding" => (
                    1,
                    value.starts_with(|ch: char| ch.is_ascii_alphabetic())
                        && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')),
                ),
                "standalone" => (2, value == "yes" || value == "no"),
                _ => return Err(self.error(c, format!("unexpected '{name}' in the XML declaration"))),
            };
            if !valid || rank < order || (rank == 0 && order > 0) || (rank > 0 && !seen_version) {
                return Err(self.error(c, format!("invalid {name} in the XML declaration")));
            }
            order = rank + 1;
        }
        if !seen_version {
            return Err(self.error(c, "the XML declaration requires a version"));
        }
        Ok(())
    }

    /// `Comment ::= '<!--' ((Char - '-') | ('-' (Char - '-')))* '-->'`
    pub(crate) fn comment(&self, c: &mut Cursor<'_>) -> Result<String> {
        c.eat("<!--");
        let body = c.until("--").ok_or_else(|| self.error(c, "unterminated comment"))?;
        if !c.eat("-->") {
            return Err(self.error(c, "'--' is not allowed inside a comment"));
        }
        Ok(body.to_owned())
    }

    /// `PI ::= '<?' PITarget (S (Char* - (Char* '?>' Char*)))? '?>'`
    pub(crate) fn processing_instruction(&self, c: &mut Cursor<'_>) -> Result<(String, String)> {
        c.eat("<?");
        let target = c.name().ok_or_else(|| self.error(c, "expected a processing-instruction target"))?;
        if target.eq_ignore_ascii_case("xml") {
            return Err(self.error(c, "the processing-instruction target 'xml' is reserved"));
        }
        if target.contains(':') {
            return Err(self.error(c, "processing-instruction targets must not contain ':'"));
        }
        if c.eat("?>") {
            return Ok((target.to_owned(), String::new()));
        }
        if !c.skip_ws() {
            return Err(self.error(c, "expected whitespace after the processing-instruction target"));
        }
        let data = c.until("?>").ok_or_else(|| self.error(c, "unterminated processing instruction"))?;
        c.eat("?>");
        Ok((target.to_owned(), data.to_owned()))
    }

    /// Parses a character reference after `&#`, returning the character.
    pub(crate) fn char_reference(&self, c: &mut Cursor<'_>) -> Result<char> {
        let hex = c.eat("x");
        let digits = c.until(";").ok_or_else(|| self.error(c, "unterminated character reference"))?;
        c.eat(";");
        let valid_digits =
            !digits.is_empty() && digits.bytes().all(|b| if hex { b.is_ascii_hexdigit() } else { b.is_ascii_digit() });
        let value = if valid_digits { u32::from_str_radix(digits, if hex { 16 } else { 10 }).ok() } else { None };
        value.and_then(char::from_u32).filter(|ch| is_xml_char(*ch)).ok_or_else(|| {
            self.error(c, format!("invalid character reference '&#{}{digits};'", if hex { "x" } else { "" }))
        })
    }

    /// Parses an entity name after `&` up to `;`.
    pub(crate) fn entity_name<'s>(&self, c: &mut Cursor<'s>) -> Result<&'s str> {
        let name = c.name().ok_or_else(|| self.error(c, "malformed entity reference"))?;
        if !c.eat(";") {
            return Err(self.error(c, "entity reference must end with ';'"));
        }
        Ok(name)
    }

    /// Records an entity expansion against the configured limits and
    /// checks for recursion. Returns the replacement text.
    pub(crate) fn begin_expansion(&mut self, c: &Cursor<'_>, name: &str) -> Result<Rc<str>> {
        let text = match self.entities.get(name) {
            Some(Entity::Internal(text)) => text.clone(),
            Some(Entity::External { unparsed: true }) => {
                return Err(self.error(c, format!("reference to unparsed entity '{name}'")));
            }
            Some(Entity::External { unparsed: false }) => {
                return Err(Error::unsupported(format!(
                    "external entity '{name}' is not loaded (external entities are disabled)"
                )));
            }
            None if self.external_declarations => {
                return Err(Error::unsupported(format!(
                    "entity '{name}' is not declared in the internal subset; external DTD subsets are not loaded"
                )));
            }
            None => return Err(self.error(c, format!("undeclared entity '{name}'"))),
        };
        if self.entity_stack.iter().any(|e| e == name) {
            return Err(self.error(c, format!("recursive reference to entity '{name}'")));
        }
        if self.entity_stack.len() >= self.options.max_entity_nesting {
            return Err(Error::limit("entity references are nested too deeply"));
        }
        self.expansions += 1;
        self.expanded_bytes += text.len();
        if self.expansions > self.options.max_entity_expansions || self.expanded_bytes > self.options.max_expanded_bytes
        {
            return Err(Error::limit("entity expansion limit exceeded"));
        }
        if c.is_main {
            self.reference_position = Some(c.pos);
        }
        self.entity_stack.push(name.to_owned());
        Ok(text)
    }

    pub(crate) fn end_expansion(&mut self) {
        self.entity_stack.pop();
        if self.entity_stack.is_empty() {
            self.reference_position = None;
        }
    }

    /// Resolves a prefix against the open namespace scopes.
    pub(crate) fn lookup_prefix(&self, prefix: Option<&str>) -> Option<&str> {
        if prefix == Some("xml") {
            return Some(namespaces::XML);
        }
        self.bindings.get(&prefix.map(str::to_owned)).and_then(|stack| stack.last()).map(String::as_str)
    }

    /// Opens a namespace scope with the given declarations.
    pub(crate) fn push_scope(&mut self, declarations: &[(Option<String>, String)]) {
        let mut prefixes = Vec::with_capacity(declarations.len());
        for (prefix, uri) in declarations {
            self.bindings.entry(prefix.clone()).or_default().push(uri.clone());
            prefixes.push(prefix.clone());
        }
        self.scopes.push(prefixes);
    }

    /// Closes the innermost namespace scope.
    pub(crate) fn pop_scope(&mut self) {
        for prefix in self.scopes.pop().unwrap_or_default() {
            if let Some(stack) = self.bindings.get_mut(&prefix) {
                stack.pop();
            }
        }
    }
}

/// The five predefined entities (XML 1.0 §4.6).
pub(crate) fn predefined_entity(name: &str) -> Option<&'static str> {
    Some(match name {
        "lt" => "<",
        "gt" => ">",
        "amp" => "&",
        "apos" => "'",
        "quot" => "\"",
        _ => return None,
    })
}
