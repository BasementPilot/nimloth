//! The validity constraints of XML 1.0 (and 1.1), checked while parsing
//! (ADR 0020). Nothing here does anything unless the caller asked for it.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

use nimloth_xdm::chars::{is_name, is_nmtoken, is_xml_whitespace};
use nimloth_xdm::{Location, Result, Span};

use super::content::RawAttribute;
use super::content_model::{Content, Position};
use super::cursor::{Cursor, Origin};
use super::{AttributeDeclaration, AttributeKind, EntityContent, Parser, Presence};

/// A violation of a validity constraint of XML.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DtdViolation {
    /// The name of the constraint in the specification, such as
    /// `Element Valid`. Besides those of XML there are `Document Type
    /// Declaration` if it is missing, `White Space Handling` for the type of
    /// `xml:space`, and `Namespace Validity` (Namespaces in XML §7).
    pub constraint: &'static str,
    /// What is wrong.
    pub message: String,
    /// Where it is in the document. What comes from an entity has the place
    /// of the reference, and the message says more.
    pub location: Option<Location>,
}

impl fmt::Display for DtdViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.constraint, self.message)?;
        match self.location {
            Some(Location { line, column }) => write!(f, " (line {line}, column {column})"),
            None => Ok(()),
        }
    }
}

#[derive(Clone)]
struct ElementDeclaration {
    name: String,
    content: Content,
    /// Whether the declaration is in external markup (§2.9).
    external: bool,
}

/// The content of an open element so far.
#[derive(Clone)]
struct Open {
    /// Index of the declaration, if there is one.
    declaration: Option<usize>,
    position: Position,
    /// Whether something was wrong, so that what follows says nothing.
    failed: bool,
}

/// A name that something must have, which may come later.
#[derive(Clone)]
struct Reference {
    name: String,
    constraint: &'static str,
    /// Position in the main document.
    position: Option<usize>,
    /// The external entity that the reference is in.
    uri: Option<Arc<str>>,
}

#[derive(Clone)]
pub(crate) struct Validity {
    max_violations: usize,
    violations: Vec<DtdViolation>,
    /// The name in the document type declaration.
    root: Option<String>,
    elements: Vec<ElementDeclaration>,
    element_names: HashMap<String, usize>,
    notations: HashSet<String>,
    /// Notations that unparsed entities and attributes refer to.
    used_notations: Vec<Reference>,
    open: Vec<Open>,
    ids: HashSet<String>,
    /// References to IDs that did not occur yet.
    references: Vec<Reference>,
    /// Whether there is no DTD, and so nothing to check.
    without_dtd: bool,
}

impl Validity {
    pub fn new(max_violations: usize) -> Self {
        Self {
            max_violations: max_violations.max(1),
            violations: Vec::new(),
            root: None,
            elements: Vec::new(),
            element_names: HashMap::new(),
            notations: HashSet::new(),
            used_notations: Vec::new(),
            open: Vec::new(),
            ids: HashSet::new(),
            references: Vec::new(),
            without_dtd: false,
        }
    }
}

/// What an element contains besides elements.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Item {
    /// Text that stands for itself.
    Text,
    /// A CDATA section, or a reference to a character.
    Data,
    /// A comment, a processing instruction or a reference to an entity.
    Other,
}

/// The value of an attribute with a tokenized type (§3.3.3).
pub(super) fn normalize_tokens(value: &str) -> String {
    value.split(' ').filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
}

/// Whether a normalized value has the syntax of the type (VC: Attribute
/// Default Value Syntactically Correct).
fn is_correct(kind: &AttributeKind, value: &str) -> bool {
    match kind {
        AttributeKind::Cdata => true,
        AttributeKind::Id | AttributeKind::Idref | AttributeKind::Entity => is_name(value),
        AttributeKind::Idrefs | AttributeKind::Entities => value.split(' ').all(is_name),
        AttributeKind::Nmtoken => is_nmtoken(value),
        AttributeKind::Nmtokens => value.split(' ').all(is_nmtoken),
        AttributeKind::Notation(names) | AttributeKind::Enumeration(names) => names.iter().any(|n| n == value),
    }
}

fn constraint_of(kind: &AttributeKind) -> &'static str {
    match kind {
        AttributeKind::Cdata => "Attribute Value Type",
        AttributeKind::Id => "ID",
        AttributeKind::Idref | AttributeKind::Idrefs => "IDREF",
        AttributeKind::Entity | AttributeKind::Entities => "Entity Name",
        AttributeKind::Nmtoken | AttributeKind::Nmtokens => "Name Token",
        AttributeKind::Notation(_) => "Notation Attributes",
        AttributeKind::Enumeration(_) => "Enumeration",
    }
}

/// Messages have names and values from the document, which can be long.
fn shortened(mut message: String) -> String {
    const MAX: usize = 500;
    if let Some((end, _)) = message.char_indices().nth(MAX) {
        message.truncate(end);
        message.push_str("...");
    }
    message
}

/// The first value that occurs twice.
fn duplicate(values: &[String]) -> Option<&String> {
    let mut seen = HashSet::new();
    values.iter().find(|v| !seen.insert(v.as_str()))
}

impl Parser<'_> {
    /// Whether to check validity constraints.
    pub(super) fn validates(&self) -> bool {
        self.s.validity.as_ref().is_some_and(|v| !v.without_dtd)
    }

    pub(super) fn violation(&mut self, c: &Cursor<'_>, constraint: &'static str, message: String) {
        // Finding the place takes time, so that it is only done for those
        // that are reported.
        if !self.s.validity.as_ref().is_some_and(|v| !v.without_dtd && v.violations.len() < v.max_violations) {
            return;
        }
        let error = self.error(c, shortened(message));
        let violation = DtdViolation { constraint, message: error.message().to_owned(), location: error.location() };
        if let Some(v) = &mut self.s.validity {
            v.violations.push(violation);
        }
    }

    fn reference(&self, c: &Cursor<'_>, constraint: &'static str, name: &str) -> Reference {
        let uri = match &c.origin {
            Origin::External { uri, .. } | Origin::Expanded(uri) => Some(Arc::clone(uri)),
            Origin::Main | Origin::Internal => None,
        };
        let position = if c.is_main() { Some(c.pos) } else { self.s.reference_position };
        Reference { name: name.to_owned(), constraint, position, uri }
    }

    fn unresolved(&mut self, reference: &Reference, mut message: String) {
        let text = self.main_text;
        let Some(v) = self.s.validity.as_mut().filter(|v| v.violations.len() < v.max_violations) else { return };
        if let Some(uri) = &reference.uri {
            message.push_str(&format!(" (in '{uri}')"));
        }
        let message = shortened(message);
        let location = reference.position.map(|p| Span::new(p, p).location(text));
        v.violations.push(DtdViolation { constraint: reference.constraint, message, location });
    }

    /// A document without DTD is not valid (§2.8), and there is nothing
    /// else to check.
    pub(super) fn missing_declaration(&mut self, c: &Cursor<'_>) {
        self.violation(c, "Document Type Declaration", "the document has no document type declaration".to_owned());
        if let Some(v) = &mut self.s.validity {
            v.without_dtd = true;
        }
    }

    pub(super) fn declare_root(&mut self, name: &str) {
        if let Some(v) = &mut self.s.validity {
            v.root = Some(name.to_owned());
        }
    }

    pub(super) fn declare_element(&mut self, c: &Cursor<'_>, name: &str, content: Content) {
        let external = self.s.place.external_markup;
        let Some(v) = &mut self.s.validity else { return };
        if v.element_names.contains_key(name) {
            let message = format!("the element type '{name}' is declared twice");
            return self.violation(c, "Unique Element Type Declaration", message);
        }
        let twice = match &content {
            Content::Mixed(names) => duplicate(names).cloned(),
            _ => None,
        };
        v.element_names.insert(name.to_owned(), v.elements.len());
        v.elements.push(ElementDeclaration { name: name.to_owned(), content, external });
        if let Some(twice) = twice {
            let message = format!("'{twice}' occurs twice in the content model of '{name}'");
            self.violation(c, "No Duplicate Types", message);
        }
    }

    pub(super) fn declare_notation(&mut self, c: &Cursor<'_>, name: &str) {
        let Some(v) = &mut self.s.validity else { return };
        if !v.notations.insert(name.to_owned()) {
            self.violation(c, "Unique Notation Name", format!("the notation '{name}' is declared twice"));
        }
    }

    /// Notes that a declaration refers to a notation, which may be declared
    /// later.
    pub(super) fn use_notation(&mut self, c: &Cursor<'_>, constraint: &'static str, name: &str) {
        if self.validates() {
            let reference = self.reference(c, constraint, name);
            if let Some(v) = &mut self.s.validity {
                v.used_notations.push(reference);
            }
        }
    }

    /// Checks the declaration of an attribute, which is the first one.
    pub(super) fn check_attribute_declaration(
        &mut self,
        c: &Cursor<'_>,
        element: &str,
        declaration: &AttributeDeclaration,
    ) {
        if !self.validates() {
            return;
        }
        let AttributeDeclaration { name, kind, presence, .. } = declaration;
        let mut found: Vec<(&'static str, String)> = Vec::new();
        if let AttributeKind::Id = kind {
            if self.has_attribute_of(element, |k| matches!(k, AttributeKind::Id)) {
                found.push(("One ID per Element Type", format!("'{element}' has several attributes of type ID")));
            }
            if presence.value().is_some() {
                found.push(("ID Attribute Default", format!("the ID attribute '{name}' has a default value")));
            }
        }
        if let AttributeKind::Notation(names) = kind {
            if self.has_attribute_of(element, |k| matches!(k, AttributeKind::Notation(_))) {
                let message = format!("'{element}' has several attributes of type NOTATION");
                found.push(("One Notation Per Element Type", message));
            }
            for notation in names {
                self.use_notation(c, "Notation Attributes", notation);
            }
        }
        if let AttributeKind::Notation(names) | AttributeKind::Enumeration(names) = kind {
            if let Some(twice) = duplicate(names) {
                let message = format!("'{twice}' occurs twice in the type of the attribute '{name}'");
                found.push(("No Duplicate Tokens", message));
            }
        }
        if let Some(value) = presence.value() {
            if *kind != AttributeKind::Cdata && !is_correct(kind, &normalize_tokens(value)) {
                let message = format!("'{value}' is no value for the attribute '{name}' of '{element}'");
                found.push(("Attribute Default Value Syntactically Correct", message));
            }
        }
        // §2.10, where it is not called a validity constraint.
        let preserves = |names: &[String]| names.iter().all(|n| n == "default" || n == "preserve");
        if name == "xml:space" && !matches!(kind, AttributeKind::Enumeration(names) if preserves(names)) {
            let message = "the type of xml:space must consist of 'default' and 'preserve'".to_owned();
            found.push(("White Space Handling", message));
        }
        for (constraint, message) in found {
            self.violation(c, constraint, message);
        }
    }

    /// Whether an attribute with such a type is declared for an element. The
    /// last ones come first, so that many questions do not take long.
    fn has_attribute_of(&self, element: &str, kind: fn(&AttributeKind) -> bool) -> bool {
        self.s.attributes.get(element).is_some_and(|declared| declared.iter().rev().any(|a| kind(&a.kind)))
    }

    /// Checks what needs the whole DTD.
    pub(super) fn check_dtd(&mut self, c: &Cursor<'_>) {
        let Some(v) = &mut self.s.validity else { return };
        let used = std::mem::take(&mut v.used_notations);
        let missing: Vec<Reference> = used.into_iter().filter(|r| !v.notations.contains(&r.name)).collect();
        let is_empty = |e: &&ElementDeclaration| matches!(e.content, Content::Empty);
        let empty: Vec<String> = v.elements.iter().filter(is_empty).map(|e| e.name.clone()).collect();
        for reference in missing {
            let message = format!("the notation '{}' is not declared", reference.name);
            self.unresolved(&reference, message);
        }
        for name in empty {
            if self.has_attribute_of(&name, |k| matches!(k, AttributeKind::Notation(_))) {
                let message = format!("the element type '{name}' is EMPTY and has an attribute of type NOTATION");
                self.violation(c, "No Notation on Empty Element", message);
            }
        }
    }

    /// Checks the start of an element and its place in the parent.
    pub(super) fn validate_start(&mut self, c: &Cursor<'_>, name: &str) -> Result<()> {
        if !self.validates() {
            return Ok(());
        }
        let budget = self.budget;
        let Some(v) = &mut self.s.validity else { return Ok(()) };
        let mut found: Vec<(&'static str, String)> = Vec::new();
        if v.open.is_empty() && v.root.as_deref() != Some(name) {
            let root = v.root.as_deref().unwrap_or_default();
            let message = format!("the document element is <{name}>, but the document type is '{root}'");
            found.push(("Root Element Type", message));
        }
        if let Some(parent) = v.open.last_mut().filter(|o| !o.failed) {
            if let Some(declaration) = parent.declaration.and_then(|d| v.elements.get_mut(d)) {
                let parent_name = &declaration.name;
                let problem = match &mut declaration.content {
                    Content::Any => None,
                    Content::Empty => Some(format!("<{parent_name}> must be empty, but contains <{name}>")),
                    Content::Mixed(names) => {
                        budget.spend_items(names.len() / 16)?;
                        let allowed = names.iter().any(|n| n == name);
                        (!allowed).then(|| format!("<{name}> is not allowed in <{parent_name}>"))
                    }
                    Content::Children(model) => {
                        let next = model.advance(&parent.position, name, budget)?;
                        let problem = matches!(next, Position::Nowhere).then(|| {
                            let expected = model.expected(&parent.position);
                            format!("<{name}> is not allowed here in <{parent_name}>; expected {expected}")
                        });
                        parent.position = next;
                        problem
                    }
                };
                if let Some(message) = problem {
                    parent.failed = !matches!(declaration.content, Content::Mixed(_));
                    found.push(("Element Valid", message));
                }
            }
        }
        let declaration = v.element_names.get(name).copied();
        if declaration.is_none() {
            found.push(("Element Valid", format!("the element type '{name}' is not declared")));
        }
        let position = match declaration.and_then(|d| v.elements.get_mut(d)).map(|e| &mut e.content) {
            Some(Content::Children(model)) => model.start(budget)?,
            _ => Position::Nowhere,
        };
        v.open.push(Open { declaration, position, failed: false });
        for (constraint, message) in found {
            self.violation(c, constraint, message);
        }
        Ok(())
    }

    pub(super) fn validate_end(&mut self, c: &Cursor<'_>) {
        let Some(v) = &mut self.s.validity else { return };
        let Some(open) = v.open.pop().filter(|o| !o.failed) else { return };
        let Some(declaration) = open.declaration.and_then(|d| v.elements.get(d)) else { return };
        if let Content::Children(model) = &declaration.content {
            if !model.is_complete(&open.position) {
                let expected = model.expected(&open.position);
                let message = format!("<{}> is not complete; expected {expected}", declaration.name);
                self.violation(c, "Element Valid", message);
            }
        }
    }

    /// Checks content that is no element.
    pub(super) fn validate_item(&mut self, c: &Cursor<'_>, item: Item, text: &str) {
        let Some(v) = &mut self.s.validity else { return };
        let Some(open) = v.open.last_mut().filter(|o| !o.failed) else { return };
        let Some(declaration) = open.declaration.and_then(|d| v.elements.get(d)) else { return };
        let name = &declaration.name;
        let (constraint, message) = match &declaration.content {
            Content::Empty => ("Element Valid", format!("<{name}> must be empty")),
            Content::Children(_) if item == Item::Other => return,
            Content::Children(_) if item == Item::Data || !text.chars().all(is_xml_whitespace) => {
                ("Element Valid", format!("<{name}> must only contain elements, but has text"))
            }
            Content::Children(_) if declaration.external && self.s.standalone => {
                let message = format!(
                    "the element content of <{name}> is declared externally, so a standalone document cannot have white space in it"
                );
                ("Standalone Document Declaration", message)
            }
            _ => return,
        };
        open.failed = true;
        self.violation(c, constraint, message);
    }

    /// Checks the attributes of an element after the defaults were added.
    /// The first `specified` ones were there before, with the values `given`
    /// (only for standalone documents).
    pub(super) fn validate_attributes(
        &mut self,
        c: &Cursor<'_>,
        element: &str,
        attributes: &[RawAttribute<'_>],
        specified: usize,
        given: &[RawAttribute<'_>],
    ) -> Result<()> {
        if !self.validates() {
            return Ok(());
        }
        let is_known = self.s.validity.as_ref().is_some_and(|v| v.element_names.contains_key(element));
        let declared: &[AttributeDeclaration] = self.s.attributes.get(element).map_or(&[], Vec::as_slice);
        let by_name: HashMap<&str, &AttributeDeclaration> = declared.iter().map(|d| (d.name.as_str(), d)).collect();
        self.budget.spend_items(declared.len() + attributes.len())?;
        let mut found: Vec<(&'static str, String)> = Vec::new();
        let mut ids: Vec<String> = Vec::new();
        let mut references: Vec<String> = Vec::new();
        for (i, (name, value)) in attributes.iter().enumerate() {
            let Some(declaration) = by_name.get(&**name) else {
                // There is nothing to say if the element type is not
                // declared either.
                if is_known {
                    let message = format!("the attribute '{name}' of <{element}> is not declared");
                    found.push(("Attribute Value Type", message));
                }
                continue;
            };
            if is_correct(&declaration.kind, value) {
                let nc_names = match declaration.kind {
                    AttributeKind::Cdata | AttributeKind::Enumeration(_) => true,
                    AttributeKind::Nmtoken | AttributeKind::Nmtokens => true,
                    _ => !value.contains(':'),
                };
                if !nc_names {
                    let message = format!("the value of the attribute '{name}' of <{element}> contains a colon");
                    found.push(("Namespace Validity", message));
                }
                match declaration.kind {
                    AttributeKind::Id => ids.push(value.to_string()),
                    AttributeKind::Idref | AttributeKind::Idrefs => {
                        references.extend(value.split(' ').map(str::to_owned));
                    }
                    AttributeKind::Entity | AttributeKind::Entities => {
                        for entity in value.split(' ').filter(|e| !self.is_unparsed(e)) {
                            found.push(("Entity Name", format!("there is no unparsed entity '{entity}'")));
                        }
                    }
                    _ => {}
                }
            } else {
                let message = format!("'{value}' is no value for the attribute '{name}' of <{element}>");
                found.push((constraint_of(&declaration.kind), message));
            }
            if let Some(message) = wrong_fixed_value(element, declaration, value) {
                found.push(("Fixed Attribute Default", message));
            }
            if self.s.standalone && declaration.external {
                let problem = match given.get(i) {
                    _ if i >= specified => "gets a default value",
                    Some((_, before)) if before != value => "is normalized",
                    _ => continue,
                };
                let message = format!(
                    "the attribute '{name}' of <{element}> {problem} by an external declaration, but the document is standalone"
                );
                found.push(("Standalone Document Declaration", message));
            }
        }
        let present: HashSet<&str> = attributes.iter().map(|(n, _)| &**n).collect();
        for declaration in declared.iter().filter(|d| matches!(d.presence, Presence::Required)) {
            if !present.contains(declaration.name.as_str()) {
                let message = format!("<{element}> has no attribute '{}'", declaration.name);
                found.push(("Required Attribute", message));
            }
        }
        for (constraint, message) in found {
            self.violation(c, constraint, message);
        }
        self.record_ids(c, ids, references);
        Ok(())
    }

    fn is_unparsed(&self, entity: &str) -> bool {
        self.s.entities.get(entity).is_some_and(|e| matches!(e.content, EntityContent::Unparsed))
    }

    fn record_ids(&mut self, c: &Cursor<'_>, ids: Vec<String>, references: Vec<String>) {
        for id in ids {
            let Some(v) = &mut self.s.validity else { return };
            if v.ids.contains(&id) {
                self.violation(c, "ID", format!("the ID '{id}' occurs twice"));
            } else {
                v.ids.insert(id);
            }
        }
        for id in references {
            let reference = self.reference(c, "IDREF", &id);
            let Some(v) = &mut self.s.validity else { return };
            if !v.ids.contains(&id) {
                v.references.push(reference);
            }
        }
    }

    /// Checks what needs the whole document, and returns all violations.
    pub(super) fn finish_validation(&mut self) -> Vec<DtdViolation> {
        let Some(v) = &mut self.s.validity else { return Vec::new() };
        for reference in std::mem::take(&mut v.references) {
            if self.s.validity.as_ref().is_some_and(|v| !v.ids.contains(&reference.name)) {
                let message = format!("no element has the ID '{}'", reference.name);
                self.unresolved(&reference, message);
            }
        }
        self.s.validity.take().map(|v| v.violations).unwrap_or_default()
    }
}

/// VC: Fixed Attribute Default.
fn wrong_fixed_value(element: &str, declaration: &AttributeDeclaration, value: &str) -> Option<String> {
    let Presence::Fixed(fixed) = &declaration.presence else { return None };
    let fixed = if declaration.kind == AttributeKind::Cdata { fixed.clone() } else { normalize_tokens(fixed) };
    let message = || format!("the attribute '{}' of <{element}> must have the value '{fixed}'", declaration.name);
    (value != fixed).then(message)
}
