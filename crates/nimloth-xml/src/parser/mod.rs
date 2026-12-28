//! The parser proper, for XML 1.0 and 1.1.
//!
//! Parsing is iterative over the element structure (no recursion per
//! element), so deep documents cannot overflow the stack; only entity
//! expansion recurses, bounded by `ParseOptions::max_entity_nesting`.

mod content;
mod content_model;
mod cursor;
mod dtd;
mod pull;
mod validity;

use std::collections::HashMap;
use std::sync::Arc;

use nimloth_xdm::chars::{is_xml_char, is_xml_whitespace, is_xml11_char};
use nimloth_xdm::{AttributeType, Error, Location, NimlothCode, QName, Result, WorkBudget, namespaces};

use crate::decode::{self, Version};
use crate::options::ParseOptions;
use crate::sink::Sink;
use cursor::{Cursor, Origin};
pub use pull::{DocumentReader, Reopen};
pub use validity::DtdViolation;
use validity::Validity;

/// An entity declaration.
#[derive(Clone)]
pub(crate) struct Entity {
    content: EntityContent,
    /// Whether the declaration is in the external subset or in an external
    /// parameter entity.
    external_markup: bool,
}

#[derive(Clone)]
pub(crate) enum EntityContent {
    Internal(Arc<str>),
    Parsed(ExternalId),
    Unparsed,
    /// The value refers to a parameter entity that was not read.
    Unknown,
}

/// The identifiers of an external entity.
#[derive(Clone)]
pub(crate) struct ExternalId {
    /// The system identifier, resolved if possible.
    uri: Arc<str>,
    public: Option<Arc<str>>,
}

/// The replacement text of an entity.
#[derive(Clone)]
pub(crate) struct Expansion {
    text: Arc<str>,
    origin: Origin,
}

impl Expansion {
    fn cursor(&self) -> Cursor<'_> {
        Cursor::new(&self.text, self.origin.clone())
    }

    /// The URI if this is an external entity.
    fn uri(&self) -> Option<Arc<str>> {
        match &self.origin {
            Origin::External { uri, .. } => Some(Arc::clone(uri)),
            _ => None,
        }
    }
}

/// Where the parser is inside of external entities.
#[derive(Clone)]
pub(crate) struct Place {
    /// The URI that relative system identifiers are resolved against.
    base: Option<Arc<str>>,
    /// Whether this is the external DTD subset or an external parameter
    /// entity (also within internal ones that these refer to).
    external_markup: bool,
    /// The number of elements open around the innermost external general
    /// entity.
    entity_floor: Option<usize>,
}

/// `AttType` (§3.3.1).
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum AttributeKind {
    Cdata,
    Id,
    Idref,
    Idrefs,
    Entity,
    Entities,
    Nmtoken,
    Nmtokens,
    Notation(Vec<String>),
    Enumeration(Vec<String>),
}

impl AttributeKind {
    /// What the data model needs to know.
    fn attribute_type(&self) -> AttributeType {
        match self {
            AttributeKind::Cdata => AttributeType::Untyped,
            AttributeKind::Id => AttributeType::Id,
            AttributeKind::Idref | AttributeKind::Idrefs => AttributeType::Idrefs,
            _ => AttributeType::Other,
        }
    }
}

/// `DefaultDecl` (§3.3.2).
#[derive(Clone)]
pub(crate) enum Presence {
    Required,
    Implied,
    Fixed(String),
    Default(String),
}

impl Presence {
    fn value(&self) -> Option<&String> {
        match self {
            Presence::Fixed(value) | Presence::Default(value) => Some(value),
            Presence::Required | Presence::Implied => None,
        }
    }
}

/// The binding declaration of an attribute.
#[derive(Clone)]
pub(crate) struct AttributeDeclaration {
    name: String,
    kind: AttributeKind,
    presence: Presence,
    /// Whether the declaration is in external markup (§2.9).
    external: bool,
}

/// The declared attributes of an element type. An element must not cost time for each of them.
#[derive(Clone, Default)]
pub(crate) struct AttributeList {
    all: Vec<AttributeDeclaration>,
    by_name: HashMap<String, usize>,
    /// Those that are not `#IMPLIED`, which matter if an element does not have them.
    needed: Vec<usize>,
}

impl AttributeList {
    fn add(&mut self, declaration: AttributeDeclaration) {
        let index = self.all.len();
        self.by_name.insert(declaration.name.clone(), index);
        if !matches!(declaration.presence, Presence::Implied) {
            self.needed.push(index);
        }
        self.all.push(declaration);
    }

    fn get(&self, name: &str) -> Option<&AttributeDeclaration> {
        self.all.get(*self.by_name.get(name)?)
    }

    fn needed(&self) -> impl Iterator<Item = &AttributeDeclaration> {
        self.needed.iter().filter_map(|index| self.all.get(*index))
    }
}

pub(crate) struct Parser<'a> {
    options: &'a ParseOptions,
    sink: &'a mut dyn Sink,
    budget: &'a WorkBudget,
    /// The text of the document, or the piece of it that is in memory.
    main_text: &'a str,
    /// Where that starts.
    main_start: Location,
    s: &'a mut State,
}

/// The raw names of the open elements, in one piece of memory.
#[derive(Clone, Default)]
pub(crate) struct OpenNames {
    text: String,
    /// Where each name starts.
    starts: Vec<usize>,
}

impl OpenNames {
    fn len(&self) -> usize {
        self.starts.len()
    }

    fn is_empty(&self) -> bool {
        self.starts.is_empty()
    }

    fn last(&self) -> Option<&str> {
        self.text.get(*self.starts.last()?..)
    }

    fn push(&mut self, name: &str) {
        self.starts.push(self.text.len());
        self.text.push_str(name);
    }

    fn pop(&mut self) {
        if let Some(start) = self.starts.pop() {
            self.text.truncate(start);
        }
    }
}

/// What the parser knows between two items of the text.
#[derive(Clone)]
pub(crate) struct State {
    /// The size of what was parsed and is not in memory any more.
    parsed: usize,
    /// The version of the document, whose rules count for all entities.
    version: Version,
    entities: HashMap<String, Entity>,
    parameter_entities: HashMap<String, Entity>,
    /// External entities by URI; `None` for those that stay unread.
    loaded: HashMap<Arc<str>, Option<Expansion>>,
    place: Place,
    standalone: bool,
    /// The declared attributes of each element type.
    attributes: HashMap<String, AttributeList>,
    declared_attributes: std::collections::HashSet<(String, String)>,
    /// Prefixes declared by each open element (for scope exit).
    scopes: Vec<Vec<Option<String>>>,
    /// Current binding stack per prefix (`None` = default namespace).
    bindings: HashMap<Option<String>, Vec<String>>,
    /// What names of elements and attributes stand for with these bindings.
    element_names: HashMap<String, QName>,
    attribute_names: HashMap<String, QName>,
    /// Whether the DTD has an external subset or parameter-entity
    /// references. Then undeclared entities are not a well-formedness error
    /// (XML 1.0 §4.1, WFC: Entity Declared).
    external_declarations: bool,
    /// Whether a part of the DTD was not read.
    unread: bool,
    /// Whether the rest of the DTD must be ignored, since declarations in an
    /// unread parameter entity could precede it (§5.1).
    ignoring: bool,
    /// Raw names of the open elements.
    open: OpenNames,
    /// Elements below this depth may not be closed (inside an entity).
    floor: usize,
    entity_stack: Vec<String>,
    expansions: usize,
    expanded_bytes: usize,
    /// The size of the attributes that were added as defaults.
    defaulted_bytes: usize,
    /// Position in the main document of the outermost entity reference
    /// being expanded, for error locations.
    reference_position: Option<usize>,
    /// A position in the main document and its line.
    line: (usize, u32),
    /// The position of the last error or violation, and where that is.
    located: std::cell::Cell<(usize, Location)>,
    /// What is checked besides well-formedness, if anything.
    validity: Option<Box<Validity>>,
    /// Whether the declared elements contain only elements, if white space in
    /// them is left out.
    element_content: HashMap<String, bool>,
    /// White space there that is only kept if other text follows.
    pending_space: String,
    /// Whether the last item was text.
    in_text: bool,
}

/// Parses a document. With `max_violations` it is also checked against its
/// DTD, and the result are so many violations at most.
pub(crate) fn parse(
    text: &str,
    version: Version,
    options: &ParseOptions,
    sink: &mut dyn Sink,
    budget: &WorkBudget,
    max_violations: Option<usize>,
) -> Result<Vec<DtdViolation>> {
    let mut state =
        State { version, validity: max_violations.map(|n| Box::new(Validity::new(n))), ..State::new(options) };
    let main_start = Location { line: 1, column: 1 };
    let mut parser = Parser { options, sink, budget, main_text: text, main_start, s: &mut state };
    let mut c = Cursor::new(text, Origin::Main);
    parser.prolog(&mut c)?;
    parser.element_tree(&mut c)?;
    parser.epilog(&mut c)?;
    Ok(parser.finish_validation())
}

impl State {
    pub(crate) fn new(options: &ParseOptions) -> Self {
        Self {
            parsed: 0,
            version: Version::V1_0,
            entities: HashMap::new(),
            parameter_entities: HashMap::new(),
            loaded: HashMap::new(),
            place: Place {
                base: options.base_uri.as_deref().or(options.document_uri.as_deref()).map(Arc::from),
                external_markup: false,
                entity_floor: None,
            },
            standalone: false,
            attributes: HashMap::new(),
            declared_attributes: std::collections::HashSet::new(),
            scopes: Vec::new(),
            bindings: HashMap::new(),
            element_names: HashMap::new(),
            attribute_names: HashMap::new(),
            external_declarations: false,
            unread: false,
            ignoring: false,
            open: OpenNames::default(),
            floor: 0,
            entity_stack: Vec::new(),
            expansions: 0,
            expanded_bytes: 0,
            defaulted_bytes: 0,
            reference_position: None,
            line: (0, 1),
            located: std::cell::Cell::new((0, Location { line: 1, column: 1 })),
            validity: None,
            element_content: HashMap::new(),
            pending_space: String::new(),
            in_text: false,
        }
    }

    /// Whether no element is open.
    pub(crate) fn is_outside(&self) -> bool {
        self.open.is_empty()
    }

    /// So much of the text is not in memory any more. `line` is that where the
    /// rest starts.
    pub(crate) fn move_by(&mut self, length: usize, line: u32) {
        self.parsed = self.parsed.saturating_add(length);
        self.line = (0, line);
        self.located.set((0, Location { line: 1, column: 1 }));
    }
}

impl Parser<'_> {
    /// Takes the steps for one item of the text, which started at `start`.
    pub(crate) fn charge(&self, c: &Cursor<'_>, start: usize) -> Result<()> {
        self.budget.spend(1)?;
        self.budget.spend_text(c.pos.saturating_sub(start))
    }

    /// The line and column of a position in the main document. It counts from the last one on, as there can be many.
    fn locate(&self, position: usize) -> Location {
        let (from, start) = self.s.located.get();
        let (from, start) = if from <= position { (from, start) } else { (0, Location { line: 1, column: 1 }) };
        let Some(text) = self.main_text.get(from..position) else {
            return nimloth_xdm::Span::new(position, position).location(self.main_text);
        };
        let found = match text.rfind('\n') {
            Some(end) => Location {
                line: start.line + text.matches('\n').count(),
                column: text.get(end + 1..).unwrap_or_default().chars().count() + 1,
            },
            None => Location { line: start.line, column: start.column + text.chars().count() },
        };
        self.s.located.set((position, found));
        found
    }

    pub(crate) fn error(&self, c: &Cursor<'_>, message: impl Into<String>) -> Error {
        self.error_of(NimlothCode::MalformedXml, c, message)
    }

    /// The same with another code.
    fn error_of(&self, code: NimlothCode, c: &Cursor<'_>, message: impl Into<String>) -> Error {
        let position = if c.is_main() { Some(c.pos) } else { self.s.reference_position };
        let mut message = message.into();
        match &c.origin {
            Origin::External { uri, skipped_lines } => {
                let Location { line, column } = nimloth_xdm::Span::new(c.pos, c.pos).location(c.text);
                message.push_str(&format!(" (in '{uri}', line {}, column {column})", line + skipped_lines));
            }
            Origin::Expanded(uri) => message.push_str(&format!(" (in '{uri}')")),
            Origin::Main | Origin::Internal => {}
        }
        let error = Error::nimloth(code, message);
        match position {
            Some(p) => {
                let Location { line, column } = self.locate(p);
                let before = if line == 1 { self.main_start.column - 1 } else { 0 };
                error.with_location(Location { line: line + self.main_start.line - 1, column: column + before })
            }
            None => error,
        }
    }

    /// The part of `document ::= prolog element Misc*` before the element.
    fn prolog(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        if c.starts_with("<?xml") && c.rest()[5..].starts_with(|ch: char| ch.is_ascii_whitespace()) {
            self.xml_declaration(c, false)?;
        }
        self.misc(c)?;
        if c.starts_with("<!DOCTYPE") {
            self.doctype(c)?;
            self.misc(c)?;
        } else {
            self.missing_declaration(c);
        }
        if !c.starts_with("<") || c.starts_with("</") || c.starts_with("<!") || c.starts_with("<?") {
            return Err(self.error(c, "expected the document element"));
        }
        Ok(())
    }

    /// The part after the element.
    fn epilog(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        self.misc(c)?;
        if !c.at_end() {
            return Err(self.error(c, "unexpected content after the document element"));
        }
        Ok(())
    }

    /// `Misc ::= Comment | PI | S`, emitting comments and PIs.
    fn misc(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        loop {
            let start = c.pos;
            c.skip_ws();
            self.charge(c, start)?;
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

    /// `XMLDecl ::= '<?xml' VersionInfo EncodingDecl? SDDecl? S? '?>'`, or
    /// `TextDecl ::= '<?xml' VersionInfo? EncodingDecl S? '?>'`
    fn xml_declaration(&mut self, c: &mut Cursor<'_>, text_declaration: bool) -> Result<()> {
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
                "standalone" if !text_declaration => {
                    self.s.standalone = value == "yes";
                    (2, value == "yes" || value == "no")
                }
                _ => return Err(self.error(c, format!("unexpected '{name}' in the XML declaration"))),
            };
            if !valid || rank < order || (rank == 0 && order > 0) || (rank > 0 && !seen_version && !text_declaration) {
                return Err(self.error(c, format!("invalid {name} in the XML declaration")));
            }
            order = rank + 1;
        }
        if text_declaration {
            if order < 2 {
                return Err(self.error(c, "the text declaration requires an encoding"));
            }
        } else if !seen_version {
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

    /// Whether a character may be in the document, as a reference at least.
    fn allows(&self, ch: char) -> bool {
        match self.s.version {
            Version::V1_0 => is_xml_char(ch),
            Version::V1_1 => is_xml11_char(ch),
        }
    }

    /// Parses a character reference after `&#`, returning the character.
    pub(crate) fn char_reference(&self, c: &mut Cursor<'_>) -> Result<char> {
        let hex = c.eat("x");
        let digits = c.until(";").ok_or_else(|| self.error(c, "unterminated character reference"))?;
        c.eat(";");
        let valid_digits =
            !digits.is_empty() && digits.bytes().all(|b| if hex { b.is_ascii_hexdigit() } else { b.is_ascii_digit() });
        let value = if valid_digits { u32::from_str_radix(digits, if hex { 16 } else { 10 }).ok() } else { None };
        value.and_then(char::from_u32).filter(|ch| self.allows(*ch)).ok_or_else(|| {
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

    /// Starts the expansion of a general entity.
    pub(crate) fn begin_expansion(&mut self, c: &Cursor<'_>, name: &str, in_attribute: bool) -> Result<Expansion> {
        // What standalone documents say about references does not hold in the DTD itself (§4.1).
        let standalone = self.s.standalone && !self.in_external_markup();
        let declaration = self.s.entities.get(name).filter(|e| !(standalone && e.external_markup)).cloned();
        match declaration.map(|e| e.content) {
            Some(EntityContent::Internal(text)) => self.enter(c, name, Expansion { text, origin: Origin::Internal }),
            Some(EntityContent::Unparsed) => Err(self.error(c, format!("reference to unparsed entity '{name}'"))),
            Some(EntityContent::Parsed(_)) if in_attribute => {
                Err(self.error(c, format!("reference to external entity '{name}' in an attribute value")))
            }
            Some(EntityContent::Parsed(id)) => match self.load(&id)? {
                Some(expansion) => self.enter(c, name, expansion),
                None => self.unknown(c, name, || {
                    format!("external entity '{name}' at '{}' is not loaded: that takes a resolver", id.uri)
                }),
            },
            Some(EntityContent::Unknown) => self.unknown(c, name, || {
                format!("the value of entity '{name}' refers to an external entity that is not loaded")
            }),
            None if self.s.unread && !standalone => self.unknown(c, name, || {
                format!(
                    "entity '{name}' is not declared, or in a part of the DTD that is not loaded: that takes a resolver"
                )
            }),
            None if self.s.external_declarations && !standalone && self.validates() => {
                self.violation(c, "Entity Declared", format!("the entity '{name}' is not declared"));
                self.enter(c, name, Expansion { text: Arc::from(""), origin: Origin::Internal })
            }
            None if self.s.external_declarations && !standalone => self.unknown(c, name, || {
                format!(
                    "entity '{name}' is not declared: the document is not valid, and there is no text for the reference"
                )
            }),
            None => Err(self.error(c, format!("undeclared entity '{name}'"))),
        }
    }

    /// A reference that has no text, which is no error of the document
    /// (§4.1, §4.4.3).
    fn unknown(&mut self, c: &Cursor<'_>, name: &str, reason: impl FnOnce() -> String) -> Result<Expansion> {
        if !self.options.skip_unknown_entities {
            return Err(self.error_of(NimlothCode::Unsupported, c, reason()));
        }
        self.sink.skipped_entity(name)?;
        self.enter(c, name, Expansion { text: Arc::from(""), origin: Origin::Internal })
    }

    /// Records an entity expansion against the configured limits and
    /// checks for recursion.
    pub(crate) fn enter(&mut self, c: &Cursor<'_>, name: &str, expansion: Expansion) -> Result<Expansion> {
        if self.s.entity_stack.iter().any(|e| e == name) {
            return Err(self.error(c, format!("recursive reference to entity '{name}'")));
        }
        if self.s.entity_stack.len() >= self.options.max_entity_nesting {
            return Err(Error::limit_of(nimloth_xdm::LimitKind::Depth, "entity references are nested too deeply"));
        }
        self.budget.spend(1)?;
        self.budget.spend_text(expansion.text.len())?;
        self.s.expansions += 1;
        self.s.expanded_bytes += expansion.text.len();
        if self.s.expansions > self.options.max_entity_expansions
            || self.s.expanded_bytes > self.options.max_expanded_bytes
        {
            return Err(Error::limit("entity expansion limit exceeded"));
        }
        if c.is_main() {
            self.s.reference_position = Some(c.pos);
        }
        self.s.entity_stack.push(name.to_owned());
        Ok(expansion)
    }

    /// Reads an external entity, once per URI. `None` if it stays unread.
    pub(crate) fn load(&mut self, id: &ExternalId) -> Result<Option<Expansion>> {
        let loaded = self.load_if_available(id)?;
        if loaded.is_none() && self.validates() {
            // §5.1: validating processors read everything.
            let message = format!("'{}' is not loaded, and validation needs it: that takes a resolver", id.uri);
            return Err(Error::unsupported(message));
        }
        Ok(loaded)
    }

    fn load_if_available(&mut self, id: &ExternalId) -> Result<Option<Expansion>> {
        let Some(resolver) = &self.options.resolver else { return Ok(None) };
        if let Some(known) = self.s.loaded.get(&id.uri) {
            return Ok(known.clone());
        }
        let loaded = match resolver.load(&id.uri, id.public.as_deref())? {
            Some(bytes) if bytes.len() > self.options.max_expanded_bytes => {
                return Err(Error::limit("entity expansion limit exceeded"));
            }
            Some(bytes) => {
                self.budget.spend_text(bytes.len())?;
                Some(self.external_text(&bytes, &id.uri)?)
            }
            None => None,
        };
        self.s.loaded.insert(Arc::clone(&id.uri), loaded.clone());
        Ok(loaded)
    }

    /// `extParsedEnt ::= TextDecl? content` (§4.3.2); the same for DTDs.
    fn external_text(&mut self, bytes: &[u8], uri: &Arc<str>) -> Result<Expansion> {
        let prepared = decode::decode(bytes).and_then(|t| decode::prepare(&t, Some(self.s.version)));
        let (text, _) = prepared.map_err(|e| {
            let position = e.location().map(|l| format!(", line {}, column {}", l.line, l.column)).unwrap_or_default();
            let message = format!("{} (in '{uri}'{position})", e.message());
            match e.code().local_name() {
                "NMLT0002" => Error::unsupported(message),
                _ => Error::nimloth(NimlothCode::MalformedXml, message),
            }
        })?;
        let mut c = Cursor::new(&text, Origin::External { uri: Arc::clone(uri), skipped_lines: 0 });
        if c.starts_with("<?xml") && c.rest()[5..].starts_with(is_xml_whitespace) {
            self.xml_declaration(&mut c, true)?;
        }
        let skipped_lines = text[..c.pos].matches('\n').count();
        Ok(Expansion { text: Arc::from(c.rest()), origin: Origin::External { uri: Arc::clone(uri), skipped_lines } })
    }

    pub(crate) fn end_expansion(&mut self) {
        self.s.entity_stack.pop();
        if self.s.entity_stack.is_empty() {
            self.s.reference_position = None;
        }
    }

    /// Resolves a prefix against the open namespace scopes.
    pub(crate) fn lookup_prefix(&self, prefix: Option<&str>) -> Option<&str> {
        if prefix == Some("xml") {
            return Some(namespaces::XML);
        }
        self.s.bindings.get(&prefix.map(str::to_owned)).and_then(|stack| stack.last()).map(String::as_str)
    }

    /// Opens a namespace scope with the given declarations.
    pub(crate) fn push_scope(&mut self, declarations: &[(Option<String>, String)]) {
        let mut prefixes = Vec::with_capacity(declarations.len());
        if !declarations.is_empty() {
            self.forget_names();
        }
        for (prefix, uri) in declarations {
            self.s.bindings.entry(prefix.clone()).or_default().push(uri.clone());
            prefixes.push(prefix.clone());
        }
        self.s.scopes.push(prefixes);
    }

    /// Closes the innermost namespace scope.
    pub(crate) fn pop_scope(&mut self) {
        let prefixes = self.s.scopes.pop().unwrap_or_default();
        if !prefixes.is_empty() {
            self.forget_names();
        }
        for prefix in prefixes {
            if let Some(stack) = self.s.bindings.get_mut(&prefix) {
                stack.pop();
            }
        }
    }

    /// Other bindings count from here on.
    fn forget_names(&mut self) {
        self.s.element_names.clear();
        self.s.attribute_names.clear();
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
