//! Inclusion of other documents and texts (XInclude 1.1).
//!
//! A document with `xi:include` elements is the source of a second one, in
//! which they are replaced. Nothing is included unless the host asks for it
//! ([`ParseOptions::xinclude`]), and what is comes from its resolver.
//!
//! Elements are copied with a list of open places instead of recursion. Only
//! a document that is included is processed on its own first, as pointers
//! refer to the result of its inclusions (§4.2); how many of these are in
//! progress is limited.

use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use nimloth_xdm::chars::{is_ncname, is_xml_char, is_xml11_char};
use nimloth_xdm::node::{Axis, AxisIter};
use nimloth_xdm::stack::{DEFAULT_STACK_BUDGET, StackGuard};
use nimloth_xdm::{
    AttributeType, Document, DocumentBuilder, Error, ErrorCategory, NimlothCode, Node, NodeKind, QName, Result,
    UnparsedEntity, WorkBudget, XmlVersion, namespaces, uri,
};

use crate::decode::{Undecodable, decode, decode_text};
use crate::options::ParseOptions;

mod pointer;
pub use pointer::find_by_pointer;

/// The namespace of `xi:include` and `xi:fallback`.
const XI: &str = "http://www.w3.org/2001/XInclude";
/// The namespace of attributes that included elements get without it (§4.3).
const LOCAL: &str = "http://www.w3.org/2001/XInclude/local-attributes";

/// What an included node counts for besides its text and name: the length of
/// the shortest markup.
const NODE_BYTES: usize = 4;

/// The namespaces in scope of an element.
type Scope = BTreeMap<Option<String>, String>;

fn wrong(message: impl Into<String>) -> Error {
    Error::nimloth(NimlothCode::InvalidInclusion, message)
}

/// Whether the document has something for XInclude to do.
fn concerns(document: &Document) -> bool {
    document.root().axis(Axis::Descendant).any(|node| is_xi(&node))
}

fn is_xi(node: &Node) -> bool {
    node.kind() == NodeKind::Element && node.name().is_some_and(|name| name.namespace() == Some(XI))
}

/// The document with everything that it includes. `version` is the version of
/// XML that it follows.
pub(crate) fn include(
    document: Document,
    version: XmlVersion,
    options: &ParseOptions,
    budget: &WorkBudget,
) -> Result<Document> {
    budget.spend_items(document.node_count())?;
    if !concerns(&document) {
        return Ok(document);
    }
    let options = options.clone().xinclude(false);
    let mut includer = Includer {
        options: &options,
        budget,
        version,
        guard: StackGuard::new(DEFAULT_STACK_BUDGET),
        known: HashMap::new(),
        active: document.base_uri().map(str::to_owned).into_iter().collect(),
        depth: 0,
        inclusions: 0,
        bytes: 0,
    };
    includer.process(&document)
}

/// What all inclusions of a document share.
struct Includer<'a> {
    options: &'a ParseOptions,
    budget: &'a WorkBudget,
    version: XmlVersion,
    guard: StackGuard,
    /// The documents that were included, after their own inclusions, or why
    /// there is none.
    known: HashMap<String, std::result::Result<Document, String>>,
    /// The locations of the documents whose inclusions are in progress.
    active: Vec<String>,
    /// How many documents include each other at the moment.
    depth: usize,
    inclusions: usize,
    /// The size of what was included.
    bytes: usize,
}

/// Where included nodes go (§4.7).
struct Place {
    /// The parent of the `xi:include` element.
    parent: Node,
    /// The attributes that included elements get.
    attributes: Vec<(QName, String)>,
    /// The value of `set-xml-id`.
    id: Option<String>,
    /// The namespaces in scope there, if there is no outer place.
    scope: Scope,
    /// Where these nodes go in turn, if the `xi:include` element is at the top
    /// level of what another one includes.
    outer: Option<Rc<Place>>,
}

impl Place {
    /// This place and those around it.
    fn all(&self) -> impl Iterator<Item = &Place> {
        std::iter::successors(Some(self), |place| place.outer.as_deref())
    }
}

/// The pointers within the same document that led to a node (§4.2.7).
struct Trail {
    pointer: String,
    before: Option<Rc<Trail>>,
}

/// What is the same for the nodes that are copied one after the other.
#[derive(Clone)]
struct Origin {
    /// Set for the top-level included items.
    place: Option<Rc<Place>>,
    trail: Option<Rc<Trail>>,
    /// Whether they are included, and count for the limits.
    included: bool,
    /// Whether they are in an `xi:fallback` element.
    fallback: bool,
}

/// Nodes that are to be copied.
struct Open {
    nodes: AxisIter,
    origin: Origin,
    /// Whether an element ends after them.
    element: bool,
}

/// What an `xi:include` element asks for.
struct Request {
    /// The reference; empty for the same document.
    href: String,
    kind: Kind,
    xpointer: Option<String>,
    fragid: Option<String>,
    encoding: Option<String>,
    fallback: Option<Node>,
}

enum Kind {
    Xml,
    Text,
    /// Another media type, which is not supported.
    Other(String),
}

/// What there is to include.
enum Found {
    /// Nodes, and whether they are from the same document.
    Nodes(AxisIter, bool),
    Text(String),
    /// A resource error and its reason (§3.2).
    Missing(String),
}

impl Includer<'_> {
    /// The document after its inclusions.
    fn process(&mut self, source: &Document) -> Result<Document> {
        let mut builder = DocumentBuilder::new();
        if let Some(uri) = source.document_uri() {
            builder.set_document_uri(uri);
        }
        if let Some(uri) = source.base_uri() {
            builder.set_base_uri(uri);
        }
        let mut job = Job { source, builder, entities: BTreeMap::new(), elements: 0, depth: 0 };
        job.take_entities(source)?;
        let origin = Origin { place: None, trail: None, included: false, fallback: false };
        let mut open = vec![Open { nodes: source.root().children(), origin, element: false }];
        while let Some(last) = open.last_mut() {
            let Some(node) = last.nodes.next() else {
                if last.element {
                    job.builder.end_element()?;
                    job.depth -= 1;
                }
                open.pop();
                continue;
            };
            let origin = last.origin.clone();
            if let Some(next) = self.node(&mut job, &node, origin)? {
                open.push(next);
            }
        }
        if job.elements != 1 {
            return Err(wrong("there must be one document element after the inclusions"));
        }
        job.builder.finish()
    }

    /// Copies a node, or includes what it stands for. The result are nodes
    /// that come before its next sibling.
    fn node(&mut self, job: &mut Job<'_>, node: &Node, origin: Origin) -> Result<Option<Open>> {
        self.budget.spend(1)?;
        if node.kind() != NodeKind::Element {
            self.leaf(job, node, &origin)?;
            return Ok(None);
        }
        if is_xi(node) {
            match node.name().map(QName::local_name).unwrap_or_default() {
                "include" => return self.inclusion(job, node, &origin),
                "fallback" => return Err(at(node, "xi:fallback must be a child of xi:include")),
                local if origin.fallback => {
                    return Err(at(node, &format!("xi:fallback cannot contain an element xi:{local}")));
                }
                _ => {}
            }
        }
        self.element(job, node, &origin)?;
        let origin = Origin { place: None, ..origin };
        Ok(Some(Open { nodes: node.children(), origin, element: true }))
    }

    fn leaf(&mut self, job: &mut Job<'_>, node: &Node, origin: &Origin) -> Result<()> {
        let text = node.string_value();
        let target = node.name().map(QName::local_name).unwrap_or_default();
        self.budget.spend_text(text.len())?;
        self.count(origin, text.len() + target.len())?;
        match node.kind() {
            NodeKind::Text => job.text(&text)?,
            NodeKind::Comment => job.builder.comment(&text)?,
            NodeKind::ProcessingInstruction => {
                job.builder.processing_instruction(target, &text)?;
                // Its base URI stays the same (§4.7.5).
                let moved = if origin.place.is_some() { node.base_uri_within(self.budget)? } else { None };
                if let Some(base) = moved.as_deref().or(node.entity_base_uri()) {
                    let copy = job.builder.last_node();
                    job.builder.set_node_base_uri(copy, base);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Counts what is included for the limits. Without them, documents that
    /// include each other several times would grow without end.
    fn count(&mut self, origin: &Origin, bytes: usize) -> Result<()> {
        if origin.included { self.add(bytes + NODE_BYTES) } else { Ok(()) }
    }

    fn add(&mut self, bytes: usize) -> Result<()> {
        self.bytes = self.bytes.saturating_add(bytes);
        if self.bytes > self.options.max_expanded_bytes {
            return Err(Error::limit(format!("inclusions exceed {} bytes", self.options.max_expanded_bytes)));
        }
        Ok(())
    }

    /// Opens the copy of an element, with its attributes.
    fn element(&mut self, job: &mut Job<'_>, node: &Node, origin: &Origin) -> Result<()> {
        if job.depth == 0 {
            job.elements += 1;
        }
        job.depth += 1;
        if job.depth > self.options.max_depth {
            return Err(Error::limit_of(
                nimloth_xdm::LimitKind::Depth,
                format!("element nesting exceeds {} levels", self.options.max_depth),
            ));
        }
        let name = node.name().cloned().unwrap_or_else(|| QName::local(""));
        let mut attributes = Vec::new();
        for attribute in node.attributes() {
            let Some(name) = attribute.name() else { continue };
            let ty = match (attribute.is_id(), attribute.is_idrefs()) {
                (true, _) => AttributeType::Id,
                (_, true) => AttributeType::Idrefs,
                _ => AttributeType::Untyped,
            };
            attributes.push((name.clone(), attribute.string_value(), ty));
        }
        let mut scope = Scope::new();
        let namespaces = match &origin.place {
            None => node.namespace_declarations(),
            Some(place) => {
                scope.extend(node.in_scope_namespaces());
                adapt(node, place, self.options.xinclude_fixup, &mut scope, &mut attributes, self.budget)?;
                self.budget.spend_items(scope.len())?;
                new_declarations(&scope, place.all().last().map(|outer| &outer.scope))
            }
        };
        let declared: usize = namespaces.iter().map(|(prefix, uri)| prefix.map_or(0, str::len) + uri.len()).sum();
        let values: usize = attributes.iter().map(|(name, value, _)| name.local_name().len() + value.len()).sum();
        let bytes = name.local_name().len() + declared + values;
        self.budget.spend_text(bytes)?;
        self.count(origin, bytes)?;
        job.builder.start_element(name, &namespaces)?;
        let copy = job.builder.last_node();
        // Without attributes, the base URI is that of an external entity.
        let moved = match (origin.place.is_some() && !self.options.xinclude_fixup, node.parent()) {
            (true, Some(parent)) => parent.base_uri_within(self.budget)?,
            _ => None,
        };
        if let Some(base) = node.entity_base_uri().or(moved.as_deref()) {
            job.builder.set_node_base_uri(copy, base);
        }
        if let Some(line) = node.line() {
            job.builder.set_line(copy, line);
        }
        for (name, value, ty) in attributes {
            job.builder.typed_attribute(name, &value, ty)?;
        }
        Ok(())
    }

    /// Finds out what replaces an `xi:include` element.
    fn inclusion(&mut self, job: &mut Job<'_>, element: &Node, origin: &Origin) -> Result<Option<Open>> {
        self.inclusions += 1;
        if self.inclusions > self.options.max_entity_expansions {
            return Err(Error::limit(format!("more than {} inclusions", self.options.max_entity_expansions)));
        }
        let request = request(element)?;
        let found = match &request.kind {
            Kind::Xml => self.xml(job, element, &request, origin)?,
            Kind::Text => self.text(job, element, &request)?,
            Kind::Other(media) => Found::Missing(format!("the media type '{media}' is not supported")),
        };
        let (nodes, trail, fallback) = match found {
            Found::Text(text) => {
                self.budget.spend_text(text.len())?;
                self.add(text.len())?;
                if !text.is_empty() {
                    job.text(&text)?;
                }
                return Ok(None);
            }
            Found::Nodes(nodes, true) => {
                let pointer = request.pointer().unwrap_or_default().to_owned();
                (nodes, Some(Rc::new(Trail { pointer, before: origin.trail.clone() })), origin.fallback)
            }
            Found::Nodes(nodes, false) => (nodes, None, false),
            Found::Missing(reason) => match &request.fallback {
                Some(fallback) => (fallback.children(), origin.trail.clone(), true),
                None => {
                    let what = if request.href.is_empty() { "a part of the document" } else { &request.href };
                    return Err(Error::nimloth(NimlothCode::Resource, format!("cannot include {what}: {reason}")));
                }
            },
        };
        let Some(parent) = element.parent() else { return Ok(None) };
        let scope = match origin.place {
            None => parent.in_scope_namespaces().into_iter().collect(),
            Some(_) => Scope::new(),
        };
        self.budget.spend_items(scope.len())?;
        let place = Place {
            parent,
            attributes: passed_attributes(element)?,
            id: element.attribute(None, "set-xml-id").map(|a| a.string_value()),
            scope,
            outer: origin.place.clone(),
        };
        let origin = Origin { place: Some(Rc::new(place)), trail, included: true, fallback };
        Ok(Some(Open { nodes, origin, element: false }))
    }

    /// Finds nodes to include (§4.2).
    fn xml(&mut self, job: &mut Job<'_>, element: &Node, request: &Request, origin: &Origin) -> Result<Found> {
        let location = match request.href.is_empty() {
            true => None,
            false => Some(location(element, &request.href, self.budget)?)
                .filter(|uri| Some(uri.as_str()) != job.source.base_uri()),
        };
        let pointer = request.pointer();
        let Some(location) = location else {
            let Some(pointer) = pointer else { return Err(at(element, "the document includes itself")) };
            let mut trail = origin.trail.as_deref();
            while let Some(step) = trail {
                self.budget.spend(1)?;
                if step.pointer == pointer {
                    return Err(at(element, &format!("'{pointer}' includes itself")));
                }
                trail = step.before.as_deref();
            }
            return self.point(job.source, pointer, true);
        };
        if self.active.contains(&location) {
            return Err(at(element, &format!("'{location}' includes itself")));
        }
        let document = match self.known.get(&location) {
            Some(known) => known.clone(),
            None => {
                let document = self.document(&location)?;
                self.known.insert(location, document.clone());
                document
            }
        };
        let document = match document {
            Ok(document) => document,
            Err(reason) => return Ok(Found::Missing(reason)),
        };
        let found = match pointer {
            Some(pointer) => self.point(&document, pointer, false)?,
            None => Found::Nodes(document.root().children(), false),
        };
        if matches!(found, Found::Nodes(..)) {
            job.take_entities(&document)?;
        }
        Ok(found)
    }

    fn point(&self, document: &Document, pointer: &str, same: bool) -> Result<Found> {
        Ok(match find_by_pointer(pointer, document, self.budget)? {
            Ok(None) => Found::Missing(format!("'{pointer}' identifies nothing")),
            Ok(Some(element)) => Found::Nodes(element.axis(Axis::SelfAxis), same),
            Err(reason) => Found::Missing(reason),
        })
    }

    /// Reads another document and does its inclusions.
    fn document(&mut self, location: &str) -> Result<std::result::Result<Document, String>> {
        let bytes = match self.load(location)? {
            Ok(bytes) => bytes,
            Err(reason) => return Ok(Err(reason)),
        };
        let text = match decode(&bytes) {
            Ok(text) => text,
            Err(e) if e.category() == ErrorCategory::Unsupported => return Ok(Err(e.message().to_owned())),
            Err(e) => return Err(within(location, e)),
        };
        drop(bytes);
        let options = self.options.clone().document_uri(location.to_owned()).base_uri(None::<String>);
        let document = crate::build(&text, &options, self.budget).map_err(|e| within(location, e))?;
        drop(text);
        if !concerns(&document) {
            return Ok(Ok(document));
        }
        let limit = self.options.max_entity_nesting;
        if self.depth >= limit || self.guard.exhausted() {
            return Err(Error::limit_of(
                nimloth_xdm::LimitKind::Depth,
                format!("inclusions are nested deeper than {} levels", limit.min(self.depth)),
            ));
        }
        self.depth += 1;
        self.active.push(location.to_owned());
        let result = self.process(&document);
        self.active.pop();
        self.depth -= 1;
        result.map(Ok)
    }

    /// The bytes of a resource, or why there are none (a resource error).
    fn load(&mut self, location: &str) -> Result<std::result::Result<Vec<u8>, String>> {
        let Some(resolver) = &self.options.resolver else {
            return Ok(Err("there is no resolver".to_owned()));
        };
        match resolver.load(location, None) {
            Ok(Some(bytes)) => {
                self.budget.spend_text(bytes.len())?;
                self.add(bytes.len())?;
                Ok(Ok(bytes))
            }
            Ok(None) => Ok(Err("the resolver does not provide it".to_owned())),
            Err(e) if e.category() == ErrorCategory::Limit => Err(e),
            Err(e) => Ok(Err(e.message().to_owned())),
        }
    }

    /// Finds text to include (§4.4).
    fn text(&mut self, job: &Job<'_>, element: &Node, request: &Request) -> Result<Found> {
        let location = match (request.href.is_empty(), job.source.base_uri()) {
            (false, _) => location(element, &request.href, self.budget)?,
            (true, Some(uri)) => uri.to_owned(),
            (true, None) => return Ok(Found::Missing("the location of the document is not known".to_owned())),
        };
        let bytes = match self.load(&location)? {
            Ok(bytes) => bytes,
            Err(reason) => return Ok(Found::Missing(reason)),
        };
        let (text, encoding) = match decode_text(&bytes, request.encoding.as_deref()) {
            Ok(decoded) => decoded,
            Err(e @ Undecodable::Unsupported(_)) => return Ok(Found::Missing(e.to_string())),
            Err(e) => return Err(at(element, &format!("'{location}': {e}"))),
        };
        let allowed = match self.version {
            XmlVersion::V1_0 => is_xml_char,
            XmlVersion::V1_1 => is_xml11_char,
        };
        if let Some(c) = text.chars().find(|c| !allowed(*c)) {
            let code = u32::from(c);
            return Err(at(element, &format!("'{location}' has the character U+{code:04X}, which XML does not allow")));
        }
        Ok(match request.fragid.as_deref().map(|id| pointer::text_range(&text, id, &encoding)) {
            None => Found::Text(text),
            Some(Ok(range)) => Found::Text(text.get(range).unwrap_or_default().to_owned()),
            Some(Err(reason)) => Found::Missing(reason),
        })
    }
}

impl Request {
    /// The pointer into an XML document: `xpointer` before `fragid` (§3.1.1).
    fn pointer(&self) -> Option<&str> {
        self.xpointer.as_deref().or(self.fragid.as_deref())
    }
}

/// One document during its inclusions.
struct Job<'a> {
    source: &'a Document,
    builder: DocumentBuilder,
    /// The unparsed entities of the result.
    entities: BTreeMap<String, UnparsedEntity>,
    /// The number of elements without parent.
    elements: usize,
    /// The number of open elements.
    depth: usize,
}

impl Job<'_> {
    fn text(&mut self, text: &str) -> Result<()> {
        if self.depth == 0 {
            return Err(wrong("there can be no text in place of the document element"));
        }
        self.builder.text(text);
        Ok(())
    }

    /// Adds the unparsed entities of a document (§4.7.1), and the names of
    /// those that it lacks. The data model does not say which attributes refer
    /// to them, so that all of them are taken.
    fn take_entities(&mut self, document: &Document) -> Result<()> {
        for name in document.unparsed_entities() {
            let Some(entity) = document.unparsed_entity(name) else { continue };
            match self.entities.get(name) {
                Some(known) if known == entity => {}
                Some(_) => return Err(wrong(format!("the documents declare different entities '{name}'"))),
                None => {
                    self.builder.unparsed_entity(name, entity.clone());
                    self.entities.insert(name.to_owned(), entity.clone());
                }
            }
        }
        for name in document.skipped_entities() {
            self.builder.skipped_entity(name);
        }
        Ok(())
    }
}

/// An error in an element.
fn at(element: &Node, message: &str) -> Error {
    wrong(match (element.base_uri(), element.line()) {
        (Some(uri), Some(line)) => format!("{message} (in {uri}, line {line})"),
        (Some(uri), None) => format!("{message} (in {uri})"),
        (None, Some(line)) => format!("{message} (line {line})"),
        (None, None) => message.to_owned(),
    })
}

/// An error in an included document.
fn within(location: &str, error: Error) -> Error {
    let place = error.location().map(|l| format!(", line {}, column {}", l.line, l.column)).unwrap_or_default();
    let message = format!("{} (in {location}{place})", error.message());
    match error.category() {
        ErrorCategory::Limit => error,
        ErrorCategory::Unsupported => Error::unsupported(message),
        _ if error.code().local_name() == NimlothCode::MalformedXml.local_name() => {
            Error::nimloth(NimlothCode::MalformedXml, message)
        }
        _ => error,
    }
}

/// Reads an `xi:include` element (§3.1).
fn request(element: &Node) -> Result<Request> {
    let attribute = |name: &str| element.attribute(None, name).map(|a| a.string_value());
    let mut fallback = None;
    for child in element.children().filter(is_xi) {
        let local = child.name().map(QName::local_name).unwrap_or_default();
        match (local, &fallback) {
            ("fallback", None) => fallback = Some(child),
            ("fallback", Some(_)) => return Err(at(element, "xi:include cannot have more than one xi:fallback")),
            _ => return Err(at(element, &format!("xi:include cannot contain an element xi:{local}"))),
        }
    }
    for name in ["accept", "accept-language"] {
        if attribute(name).is_some_and(|value| value.bytes().any(|b| !(0x20..=0x7E).contains(&b))) {
            return Err(at(element, &format!("invalid characters in the attribute '{name}'")));
        }
    }
    let href = attribute("href");
    if href.as_deref().is_some_and(|href| href.contains('#')) {
        return Err(at(element, "href cannot have a fragment identifier"));
    }
    let request = Request {
        href: href.as_deref().map(escape).unwrap_or_default(),
        kind: kind(attribute("parse").as_deref().unwrap_or("xml")),
        xpointer: attribute("xpointer"),
        fragid: attribute("fragid"),
        encoding: attribute("encoding"),
        fallback,
    };
    if !uri::is_valid_reference(&request.href) {
        return Err(at(element, &format!("'{}' is not a valid reference", request.href)));
    }
    match request.kind {
        Kind::Text if request.xpointer.is_some() => Err(at(element, "xpointer cannot be used for text")),
        Kind::Text if attribute("set-xml-id").is_some() => Err(at(element, "set-xml-id cannot be used for text")),
        Kind::Xml if href.is_none() && request.pointer().is_none() => {
            Err(at(element, "xi:include needs href, xpointer or fragid"))
        }
        _ => Ok(request),
    }
}

/// What to do with a media type (§3.1, `parse`).
fn kind(parse: &str) -> Kind {
    let media = parse.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    match media.as_str() {
        "xml" | "application/xml" | "text/xml" => Kind::Xml,
        "text" => Kind::Text,
        media if media.contains('/') && media.ends_with("+xml") => Kind::Xml,
        media if media.starts_with("text/") => Kind::Text,
        _ => Kind::Other(parse.to_owned()),
    }
}

/// Replaces the characters that cannot be in a reference (§4.1.1).
fn escape(href: &str) -> String {
    let mut out = String::with_capacity(href.len());
    for c in href.chars() {
        match c {
            '\0'..=' ' | '\u{7F}' | '<' | '>' | '"' | '{' | '}' | '|' | '\\' | '^' | '`' => {
                out.push_str(&format!("%{:02X}", u32::from(c)));
            }
            c => out.push(c),
        }
    }
    out
}

/// The absolute location, if there is a base URI (§4.1).
fn location(element: &Node, href: &str, budget: &WorkBudget) -> Result<String> {
    let base = element.base_uri_within(budget)?;
    Ok(base.and_then(|base| uri::resolve(&base, href)).unwrap_or_else(|| href.to_owned()))
}

/// The attributes of `xi:include` that included elements get (§4.3).
fn passed_attributes(element: &Node) -> Result<Vec<(QName, String)>> {
    let mut passed = Vec::new();
    for attribute in element.attributes() {
        let Some(name) = attribute.name() else { continue };
        let name = match name.namespace() {
            None | Some(namespaces::XML) => continue,
            Some(LOCAL) if name.local_name() == "xmlns" => {
                return Err(at(element, "there is no attribute 'xmlns'"));
            }
            Some(LOCAL) => QName::local(name.local_name()),
            Some(_) => name.clone(),
        };
        passed.push((name, attribute.string_value()));
    }
    Ok(passed)
}

/// The declarations that an included element needs (§4.7.4). Prefixes of the
/// parent stay in scope, as §4.7 permits; the default namespace does not.
fn new_declarations<'a>(scope: &'a Scope, outer: Option<&Scope>) -> Vec<(Option<&'a str>, &'a str)> {
    let known = |prefix: &Option<String>| outer.and_then(|outer| outer.get(prefix));
    let new = scope.iter().filter(|(prefix, uri)| prefix.as_deref() != Some("xml") && known(prefix) != Some(*uri));
    let mut declarations: Vec<_> = new.map(|(prefix, uri)| (prefix.as_deref(), uri.as_str())).collect();
    if !scope.contains_key(&None) && known(&None).is_some() {
        declarations.push((None, ""));
    }
    declarations
}

type Attributes = Vec<(QName, String, AttributeType)>;

/// Changes the attributes and namespaces of a top-level included element.
fn adapt(
    node: &Node,
    place: &Place,
    fixup: bool,
    scope: &mut Scope,
    attributes: &mut Attributes,
    budget: &WorkBudget,
) -> Result<()> {
    let xml = |local: &str| QName::with_prefix(Some("xml"), Some(namespaces::XML), local);
    let base = node.base_uri_within(budget)?;
    let own_language = language(node, budget)?;
    for place in place.all() {
        for (name, value) in &place.attributes {
            set(attributes, bound(name, scope), value.clone());
        }
        match place.id.as_deref() {
            Some("") => attributes.retain(|(name, ..)| *name != xml("id")),
            Some(id) => set(attributes, xml("id"), id.to_owned()),
            None => {}
        }
        if !fixup {
            continue;
        }
        // §4.7.5
        if let Some(base) = &base {
            let parent = place.parent.base_uri_within(budget)?;
            let outer = node.entity_base_uri().map(str::to_owned).or_else(|| parent.clone());
            let own = attributes.iter().find(|(name, ..)| *name == xml("base")).map(|(_, value, _)| value.as_str());
            let stays = match (own, &outer) {
                (Some(own), Some(outer)) => uri::resolve(outer, own).as_ref() == Some(base),
                (Some(own), None) => own == base,
                (None, _) => parent.as_ref() == Some(base),
            };
            if !stays {
                set(attributes, xml("base"), base.clone());
            }
        }
        // §4.7.6
        if !own_language.eq_ignore_ascii_case(&language(&place.parent, budget)?) {
            set(attributes, xml("lang"), own_language.clone());
        }
    }
    Ok(())
}

/// The language of an element, empty if it has none.
fn language(node: &Node, budget: &WorkBudget) -> Result<String> {
    let mut current = Some(node.clone());
    let mut visited = 0_usize;
    while let Some(node) = current {
        visited += 1;
        if visited % 32 == 0 {
            budget.spend(1)?;
        }
        if let Some(language) = node.attribute(Some(namespaces::XML), "lang") {
            return Ok(language.string_value());
        }
        current = node.parent();
    }
    Ok(String::new())
}

fn set(attributes: &mut Attributes, name: QName, value: String) {
    match attributes.iter_mut().find(|(known, ..)| *known == name) {
        Some((_, known, _)) => *known = value,
        None => attributes.push((name, value, AttributeType::Untyped)),
    }
}

/// The name of an attribute with a prefix that stands for its namespace
/// where the element is.
fn bound(name: &QName, scope: &mut Scope) -> QName {
    let Some(uri) = name.namespace() else { return name.clone() };
    let wanted = name.prefix().unwrap_or("ns").to_owned();
    let known = match scope.get(&Some(wanted.clone())) {
        Some(known) if known == uri => Some(wanted.clone()),
        Some(_) => scope.iter().find(|(prefix, known)| prefix.is_some() && *known == uri).and_then(|(p, _)| p.clone()),
        None => None,
    };
    let prefix = known.unwrap_or_else(|| {
        let mut prefix = wanted.clone();
        let mut number = 0_usize;
        while scope.contains_key(&Some(prefix.clone())) {
            number += 1;
            prefix = format!("{wanted}{number}");
        }
        scope.insert(Some(prefix.clone()), uri.to_owned());
        prefix
    });
    QName::with_prefix(Some(&prefix), Some(uri), name.local_name())
}
