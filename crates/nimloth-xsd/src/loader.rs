//! Assembling schema documents: include, import, redefine, override and
//! conditional inclusion (XSD 1.1 Part 1 §4.2).

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use nimloth_xdm::atomic::Decimal;
use nimloth_xdm::chars::collapse_whitespace;
use nimloth_xdm::node::Axis;
use nimloth_xdm::{Document, DocumentBuilder, Error, Node, NodeKind, QName, Result, WorkBudget, namespaces, uri};
use nimloth_xml::serialize_node;

use crate::model::Derivations;
use crate::syntax::{check_document, is_schema_element, local, schema_children, schema_error};

/// Where schema documents come from.
pub(crate) trait Source {
    /// The document at the absolute URI `uri`; `None` if there is none.
    fn load(&self, uri: &str) -> Option<Result<Document>>;
    /// A document supplied by the host for `namespace`.
    fn for_namespace(&self, namespace: Option<&str>) -> Option<Document>;
    /// Whether there will be one for `namespace` when all others have been read.
    fn has_fallback(&self, namespace: Option<&str>) -> bool;
}

/// The properties of a schema document that apply to its components.
pub(crate) struct SchemaDocument {
    pub root: Node,
    /// The `defaultOpenContent` element.
    pub default_open_content: Option<Node>,
    pub namespace: Option<String>,
    /// Whether unprefixed references mean the namespace of the including
    /// document (a "chameleon" include).
    pub chameleon: bool,
    pub elements_qualified: bool,
    pub attributes_qualified: bool,
    pub block_default: Derivations,
    pub final_default: Derivations,
    /// Namespaces that may be referred to.
    pub visible: HashSet<Option<String>>,
    /// The documents it includes, redefines or overrides.
    parts: Vec<usize>,
}

/// The kinds of global components. Names are unique within a kind.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ComponentKind {
    /// A simple or complex type.
    Type,
    /// An element declaration.
    Element,
    /// An attribute declaration.
    Attribute,
    /// A model group (`xs:group`).
    Group,
    /// An attribute group.
    AttributeGroup,
    /// A notation.
    Notation,
}

impl ComponentKind {
    pub(crate) fn of(element: &str) -> Option<ComponentKind> {
        Some(match element {
            "simpleType" | "complexType" => ComponentKind::Type,
            "element" => ComponentKind::Element,
            "attribute" => ComponentKind::Attribute,
            "group" => ComponentKind::Group,
            "attributeGroup" => ComponentKind::AttributeGroup,
            "notation" => ComponentKind::Notation,
            _ => return None,
        })
    }

    pub(crate) fn describe(self) -> &'static str {
        match self {
            ComponentKind::Type => "type",
            ComponentKind::Element => "element",
            ComponentKind::Attribute => "attribute",
            ComponentKind::Group => "model group",
            ComponentKind::AttributeGroup => "attribute group",
            ComponentKind::Notation => "notation",
        }
    }
}

/// The definition of a global component.
#[derive(Clone)]
pub(crate) struct Definition {
    pub node: Node,
    /// Index of the document whose defaults apply.
    pub document: usize,
    /// The definition this one redefines (`xs:redefine`).
    pub redefines: Option<Box<Definition>>,
}

/// A replacement given by `xs:override`.
#[derive(Clone)]
struct Override {
    space: ComponentKind,
    name: String,
    node: Node,
    /// The namespaces that the overriding document imports.
    visible: Rc<HashSet<Option<String>>>,
}

pub(crate) struct Loader<'a> {
    /// Where reading and building take their steps from.
    pub budget: &'a WorkBudget,
    pub documents: Vec<SchemaDocument>,
    pub definitions: HashMap<(ComponentKind, QName), Definition>,
    /// Names in definition order, for deterministic results.
    pub order: Vec<(ComponentKind, QName)>,
    /// Schema locations that could not be resolved, for error messages.
    pub unresolved: Vec<String>,
    /// Locations in documents to be validated that lead to no schema document.
    pub missing: Vec<Error>,
    /// The index of each document that was read.
    loaded: HashMap<String, usize>,
    /// Which documents those are.
    read: HashSet<String>,
    /// How many nodes come from documents that were read before.
    copied: usize,
    /// Whether some document imports the namespace of XML Schema.
    imports_schemas: bool,
    /// The same for the namespace of the functions, for which there was no document yet.
    pub(crate) imports_functions: bool,
    /// Documents from files by location in lower case.
    files: HashMap<String, Vec<Document>>,
    /// Where documents come from that do not say it themselves, by their tree.
    located: HashMap<u64, String>,
    /// Overrides that replaced something.
    used: HashSet<Node>,
    depth: usize,
}

const MAX_NESTING: usize = 200;
/// How many nodes can come from documents that are read again with other overrides or another namespace. Documents that
/// override each other twice lead to exponentially many.
const MAX_COPIED: usize = 2_000_000;
/// What a copy takes beside its nodes.
const NODES_PER_COPY: usize = 400;

pub(crate) fn attribute(node: &Node, name: &str) -> Option<String> {
    node.attribute(None, name).map(|a| a.string_value())
}

/// An attribute whose value is whitespace-collapsed.
pub(crate) fn token(node: &Node, name: &str) -> Option<String> {
    attribute(node, name).map(|v| collapse_whitespace(&v))
}

/// A `block` or `final` attribute value; `all` is the meaning of `#all`.
pub(crate) fn derivations(text: &str, all: Derivations) -> Derivations {
    if text == "#all" {
        return all;
    }
    let mut out = Derivations::NONE;
    for word in text.split(' ') {
        out = out.union(match word {
            "extension" => Derivations::EXTENSION,
            "restriction" => Derivations::RESTRICTION,
            "substitution" => Derivations::SUBSTITUTION,
            "list" => Derivations::LIST,
            "union" => Derivations::UNION,
            _ => Derivations::NONE,
        });
    }
    out
}

/// Conditional inclusion (§4.2.2): removes the elements whose `vc:`
/// attributes exclude this processor, which supports version 1.1, the
/// built-in types and the facets of the specification.
fn apply_version_control(document: &Document) -> Result<Document> {
    let has_conditions = document
        .root()
        .axis(Axis::Descendant)
        .any(|n| n.attributes().any(|a| a.name().is_some_and(|q| q.namespace() == Some(VERSIONING))));
    if !has_conditions {
        return Ok(document.clone());
    }
    let mut builder = DocumentBuilder::new();
    if let Some(uri) = document.document_uri() {
        builder.set_document_uri(uri);
    }
    if let Some(uri) = document.base_uri() {
        builder.set_base_uri(uri);
    }
    enum Event {
        Enter(Node),
        Leave,
    }
    let mut pending: Vec<Event> = document.root().children().map(Event::Enter).collect();
    pending.reverse();
    while let Some(event) = pending.pop() {
        let node = match event {
            Event::Leave => {
                builder.end_element()?;
                continue;
            }
            Event::Enter(node) => node,
        };
        match node.kind() {
            NodeKind::Element => {
                if !is_included(&node)? {
                    // An excluded document element leaves an empty schema.
                    if node.parent().is_some_and(|p| p.kind() == NodeKind::Document) {
                        let name = node.name().cloned().unwrap_or_else(|| QName::local("schema"));
                        builder.start_element(name, &node.namespace_declarations())?;
                        keep_place(&mut builder, &node);
                        if let Some(target) = attribute(&node, "targetNamespace") {
                            builder.attribute(QName::local("targetNamespace"), &target)?;
                        }
                        builder.end_element()?;
                    }
                    continue;
                }
                let Some(name) = node.name() else { continue };
                builder.start_element(name.clone(), &node.namespace_declarations())?;
                keep_place(&mut builder, &node);
                for a in node.attributes() {
                    if let Some(name) = a.name() {
                        builder.attribute(name.clone(), &a.string_value())?;
                    }
                }
                pending.push(Event::Leave);
                let mut children: Vec<Event> = node.children().map(Event::Enter).collect();
                children.reverse();
                pending.extend(children);
            }
            NodeKind::Text => builder.text(&node.string_value()),
            _ => {}
        }
    }
    builder.finish()
}

/// The element that was just started comes from the same place as `node`: relative URIs of an
/// external entity and the lines in messages depend on that.
fn keep_place(builder: &mut DocumentBuilder, node: &Node) {
    let element = builder.last_node();
    if let Some(uri) = node.entity_base_uri() {
        builder.set_node_base_uri(element, uri);
    }
    if let Some(line) = node.line() {
        builder.set_line(element, line);
    }
}

const VERSIONING: &str = "http://www.w3.org/2007/XMLSchema-versioning";

fn is_included(node: &Node) -> Result<bool> {
    let get = |name: &str| node.attribute(Some(VERSIONING), name).map(|a| collapse_whitespace(&a.string_value()));
    let version = Decimal::from_parts(11, 1);
    let decimal = |name: &str| -> Result<Option<Decimal>> {
        get(name)
            .map(|v| {
                Decimal::parse(&v)
                    .map_err(|_| schema_error("src-cip", format!("vc:{name} '{v}' is not a decimal number"), node))
            })
            .transpose()
    };
    if decimal("minVersion")?.is_some_and(|v| v > version) || decimal("maxVersion")?.is_some_and(|v| v <= version) {
        return Ok(false);
    }
    let names = |name: &str| -> Result<Option<Vec<QName>>> {
        let Some(value) = get(name) else { return Ok(None) };
        let mut out = Vec::new();
        for word in value.split(' ').filter(|w| !w.is_empty()) {
            if !nimloth_xdm::chars::is_qname(word) {
                return Err(schema_error("src-cip", format!("vc:{name}: '{word}' is not a QName"), node));
            }
            let (prefix, local) = word.split_once(':').map_or((None, word), |(p, l)| (Some(p), l));
            let uri = node.lookup_namespace(prefix);
            if prefix.is_some() && uri.is_none() {
                return Err(schema_error("src-cip", format!("vc:{name}: undeclared prefix in '{word}'"), node));
            }
            out.push(QName::new(uri.as_deref(), local));
        }
        Ok(Some(out))
    };
    let is_type = |q: &QName| {
        q.namespace() == Some(namespaces::XS)
            && nimloth_xdm::SchemaType::builtin(q.local_name()).is_some()
            && q.local_name() != "untyped"
            && q.local_name() != "untypedAtomic"
            || q.is(Some(namespaces::XS), "error")
    };
    let is_facet = |q: &QName| {
        const FACETS: &[&str] = &[
            "length",
            "minLength",
            "maxLength",
            "pattern",
            "enumeration",
            "whiteSpace",
            "maxInclusive",
            "maxExclusive",
            "minInclusive",
            "minExclusive",
            "totalDigits",
            "fractionDigits",
            "assertion",
            "explicitTimezone",
        ];
        q.namespace() == Some(namespaces::XS) && FACETS.contains(&q.local_name())
    };
    Ok(names("typeAvailable")?.is_none_or(|v| v.iter().all(is_type))
        && names("typeUnavailable")?.is_none_or(|v| !v.iter().all(is_type))
        && names("facetAvailable")?.is_none_or(|v| v.iter().all(is_facet))
        && names("facetUnavailable")?.is_none_or(|v| !v.iter().all(is_facet)))
}

impl<'a> Loader<'a> {
    pub(crate) fn new(budget: &'a WorkBudget) -> Self {
        Loader {
            budget,
            documents: Vec::new(),
            definitions: HashMap::new(),
            order: Vec::new(),
            unresolved: Vec::new(),
            missing: Vec::new(),
            loaded: HashMap::new(),
            read: HashSet::new(),
            copied: 0,
            imports_schemas: false,
            imports_functions: false,
            files: HashMap::new(),
            located: HashMap::new(),
            used: HashSet::new(),
            depth: 0,
        }
    }

    /// Adds a schema document and everything it refers to.
    pub(crate) fn add(&mut self, source: &dyn Source, document: &Document) -> Result<()> {
        self.load(source, document, None, &[]).map(|_| ())
    }

    /// The same if there is no document for its target namespace.
    pub(crate) fn add_fallback(&mut self, source: &dyn Source, document: &Document) -> Result<()> {
        let root = document.root().children().find(|n| n.kind() == NodeKind::Element);
        let namespace = root.and_then(|root| attribute(&root, "targetNamespace"));
        if self.documents.iter().any(|d| d.namespace == namespace) { Ok(()) } else { self.add(source, document) }
    }

    /// Adds the schema documents that `xsi:schemaLocation` and
    /// `xsi:noNamespaceSchemaLocation` in `instances` name (§4.3.2), except
    /// for the namespaces of the documents that are there already.
    pub(crate) fn add_located(&mut self, source: &dyn Source, instances: &[Document]) -> Result<()> {
        let known: HashSet<Option<String>> = self.documents.iter().map(|d| d.namespace.clone()).collect();
        // Every element can repeat the same locations.
        let mut seen = HashSet::new();
        for instance in instances {
            self.budget.spend_items(instance.node_count())?;
            for element in instance.root().axis(Axis::Descendant).filter(|n| n.kind() == NodeKind::Element) {
                for (namespace, location) in located(&element)? {
                    self.budget.spend(1)?;
                    if known.contains(&namespace)
                        || !seen.insert((namespace.clone(), element.base_uri(), location.clone()))
                        || self.load_namespace(source, &element, &namespace, Some(&location))?
                    {
                        continue;
                    }
                    let shown = namespace.map_or_else(|| "no namespace".to_owned(), |uri| format!("'{uri}'"));
                    let message = format!("there is no schema document '{location}' for {shown}");
                    self.missing.push(schema_error("src-resolve", message, &element));
                }
            }
        }
        Ok(())
    }

    /// Whether a document imports the namespace of XML Schema, but none
    /// defines its components. A document for it can come with any import,
    /// so this is known only in the end.
    pub(crate) fn needs_schemas_document(&self) -> bool {
        let namespace = Some(namespaces::XS.to_owned());
        self.imports_schemas && !self.documents.iter().any(|d| d.namespace == namespace)
    }

    /// `including`: the target namespace of the document that includes this
    /// one (`Some(None)` if it has none). Returns the index of the document.
    fn load(
        &mut self,
        source: &dyn Source,
        document: &Document,
        including: Option<Option<&str>>,
        overrides: &[Override],
    ) -> Result<usize> {
        let Some(root) = document.root().children().find(|n| n.kind() == NodeKind::Element) else {
            return Err(schema_error("src-resolve", "the document is empty", &document.root()));
        };
        if !is_schema_element(&root, "schema") {
            let name = root.name().map(QName::readable).unwrap_or_default();
            return Err(schema_error("src-resolve", format!("{name} is not an xs:schema element"), &root));
        }
        let own_namespace = attribute(&root, "targetNamespace");
        if own_namespace.as_deref() == Some("") {
            return Err(schema_error("sch-props-correct", "targetNamespace must not be empty", &root));
        }
        if let (Some(own), Some(including)) = (&own_namespace, including) {
            if including != Some(own.as_str()) {
                let message =
                    format!("the included schema has the target namespace {own}, not that of the including one");
                return Err(schema_error("src-include.2.1", message, &root));
            }
        }
        let chameleon = own_namespace.is_none() && including.is_some_and(|n| n.is_some());
        let namespace = own_namespace.or_else(|| including.flatten().map(str::to_owned));

        self.budget.spend(1)?;
        self.budget.spend_items(overrides.len())?;
        // The same document with the same namespace and overrides is read once.
        let identity = self.identity(document)?.unwrap_or_else(|| format!("{:?}", root.identity()));
        let mut overriding: Vec<String> = overrides.iter().map(|o| format!("{:?}", o.node.identity())).collect();
        // There is one for each component, so their order does not matter.
        overriding.sort_unstable();
        let index = self.documents.len();
        match self.loaded.entry(format!("{identity} {namespace:?} {overriding:?}")) {
            Entry::Occupied(known) => return Ok(*known.get()),
            Entry::Vacant(entry) => _ = entry.insert(index),
        }
        if !self.read.insert(identity) {
            self.copied = self.copied.saturating_add(document.node_count()).saturating_add(NODES_PER_COPY);
            if self.copied > MAX_COPIED {
                let message = "schema documents are read too often, each time with other overrides or namespaces";
                return Err(Error::limit(message));
            }
        }
        self.depth += 1;
        if self.depth > MAX_NESTING {
            return Err(Error::limit_of(
                nimloth_xdm::LimitKind::Depth,
                format!("schema documents are nested more than {MAX_NESTING} levels deep"),
            ));
        }
        // Several passes look at every node.
        self.budget.spend_items(document.node_count().saturating_mul(4))?;
        let included = apply_version_control(document)?;
        if let Some(uri) = self.located.get(&document.root().identity().0).cloned() {
            // This can be a copy.
            self.located.insert(included.root().identity().0, uri);
        }
        let Some(root) = included.root().children().find(|n| n.kind() == NodeKind::Element) else {
            return Ok(index);
        };
        check_document(&root)?;
        let qualified = |name: &str| token(&root, name).as_deref() == Some("qualified");
        let set = |name: &str, all| token(&root, name).map_or(Derivations::NONE, |v| derivations(&v, all));
        let mut visible = HashSet::from([namespace.clone(), Some(namespaces::XS.to_owned())]);
        for import in schema_children(&root).iter().filter(|c| is_schema_element(c, "import")) {
            visible.insert(attribute(import, "namespace"));
        }
        self.documents.push(SchemaDocument {
            namespace: namespace.clone(),
            chameleon,
            elements_qualified: qualified("elementFormDefault"),
            attributes_qualified: qualified("attributeFormDefault"),
            block_default: set(
                "blockDefault",
                Derivations::EXTENSION.union(Derivations::RESTRICTION).union(Derivations::SUBSTITUTION),
            ),
            final_default: set(
                "finalDefault",
                Derivations::EXTENSION
                    .union(Derivations::RESTRICTION)
                    .union(Derivations::LIST)
                    .union(Derivations::UNION),
            ),
            visible,
            root: root.clone(),
            default_open_content: schema_children(&root)
                .into_iter()
                .find(|c| is_schema_element(c, "defaultOpenContent")),
            parts: Vec::new(),
        });
        for child in schema_children(&root) {
            match local(&child).as_str() {
                "include" => self.include(source, &child, &namespace, index, overrides)?,
                "import" => self.import(source, &child, &namespace)?,
                "redefine" => self.redefine(source, &child, &namespace, index, overrides)?,
                "override" => self.override_schema(source, &child, &namespace, index, overrides)?,
                element => {
                    if let Some(space) = ComponentKind::of(element) {
                        self.define(space, &child, &namespace, index, overrides)?;
                    }
                }
            }
        }
        self.depth -= 1;
        Ok(index)
    }

    /// The location of a document. Where file names are not case sensitive
    /// several locations lead to the same file, so one that only differs
    /// in case and has the same content counts as the same.
    fn identity(&mut self, document: &Document) -> Result<Option<String>> {
        let known = || self.located.get(&document.root().identity().0).cloned();
        let Some(uri) = location(document).or_else(known) else { return Ok(None) };
        if nimloth_xdm::uri::after_file_scheme(&uri).is_none() {
            return Ok(Some(uri));
        }
        let known = self.files.entry(uri.to_ascii_lowercase()).or_default();
        let same = |d: &&Document| {
            location(d).as_ref() == Some(&uri)
                || (d.node_count() == document.node_count()
                    && serialize_node(&d.root()) == serialize_node(&document.root()))
        };
        if known.iter().any(|d| location(d).as_ref() != Some(&uri)) {
            self.budget.spend_items(known.len().saturating_mul(document.node_count()))?;
        }
        if let Some(uri) = known.iter().find(same).and_then(location) {
            return Ok(Some(uri));
        }
        known.push(document.clone());
        Ok(Some(uri))
    }

    fn define(
        &mut self,
        space: ComponentKind,
        node: &Node,
        namespace: &Option<String>,
        document: usize,
        overrides: &[Override],
    ) -> Result<()> {
        self.budget.spend_items(overrides.len())?;
        let name = token(node, "name").unwrap_or_default();
        let (mut node, mut document) = (node.clone(), document);
        if let Some(o) = overrides.iter().find(|o| o.space == space && o.name == name) {
            self.used.insert(o.node.clone());
            node = o.node.clone();
            document = self.overridden(document, &o.visible);
        }
        let name = QName::new(namespace.as_deref(), &name);
        let key = (space, name.clone());
        if let Some(existing) = self.definitions.get(&key) {
            if same_definition(&existing.node, &node, &self.located) {
                return Ok(());
            }
            let message = format!("the {} {} is defined twice", space.describe(), name.readable());
            return Err(schema_error("sch-props-correct.2", message, &node));
        }
        self.definitions.insert(key.clone(), Definition { node, document, redefines: None });
        self.order.push(key);
        Ok(())
    }

    /// The document whose properties apply to a replaced definition: the
    /// overridden one, with the imports of the overriding one (W3C bug
    /// 17574: without those, the replacement could not use them).
    fn overridden(&mut self, document: usize, imports: &HashSet<Option<String>>) -> usize {
        let Some(d) = self.documents.get(document) else { return document };
        if imports.is_subset(&d.visible) {
            return document;
        }
        let copy = SchemaDocument {
            root: d.root.clone(),
            default_open_content: d.default_open_content.clone(),
            namespace: d.namespace.clone(),
            visible: d.visible.union(imports).cloned().collect(),
            parts: vec![document],
            ..*d
        };
        self.documents.push(copy);
        self.documents.len() - 1
    }

    /// Whether the document `part` is `whole` or belongs to it through
    /// include, redefine and override.
    fn is_part_of(&self, part: usize, whole: usize) -> bool {
        let mut seen = HashSet::from([whole]);
        let mut pending = vec![whole];
        while let Some(index) = pending.pop() {
            if index == part {
                return true;
            }
            let parts = self.documents.get(index).map_or(&[][..], |d| &d.parts);
            pending.extend(parts.iter().filter(|p| seen.insert(**p)));
        }
        false
    }

    /// Reads a document that is part of the one at `index`.
    fn load_part(
        &mut self,
        source: &dyn Source,
        document: &Document,
        namespace: &Option<String>,
        index: usize,
        overrides: &[Override],
    ) -> Result<usize> {
        let part = self.load(source, document, Some(namespace.as_deref()), overrides)?;
        if let Some(d) = self.documents.get_mut(index) {
            d.parts.push(part);
        }
        Ok(part)
    }

    fn resolve(&mut self, source: &dyn Source, node: &Node, location: &str) -> Option<Result<Document>> {
        let own = self.located.get(&node.identity().0);
        let base = match (node.base_uri(), own) {
            // `xml:base` in a document without a URI is relative to where it comes from.
            (Some(base), Some(own)) if !uri::is_absolute(&base) => uri::resolve(own, &base).or(Some(base)),
            (base, own) => base.or_else(|| own.cloned()),
        };
        let uri = match base {
            Some(base) => uri::resolve(&base, location).unwrap_or_else(|| location.to_owned()),
            None => location.to_owned(),
        };
        let found = source.load(&uri).map(|document| document.map_err(|e| e.in_document(&uri)));
        match &found {
            // What a resolver has parsed itself need not have a URI.
            Some(Ok(document)) if document.document_uri().is_none() => {
                self.located.insert(document.root().identity().0, uri);
            }
            None => self.unresolved.push(uri),
            _ => {}
        }
        found
    }

    fn include(
        &mut self,
        source: &dyn Source,
        node: &Node,
        namespace: &Option<String>,
        index: usize,
        overrides: &[Override],
    ) -> Result<()> {
        let location = token(node, "schemaLocation").unwrap_or_default();
        match self.resolve(source, node, &location) {
            Some(document) => self.load_part(source, &document?, namespace, index, overrides).map(|_| ()),
            // §4.2.3: it is not an error if the location does not resolve.
            None => Ok(()),
        }
    }

    fn import(&mut self, source: &dyn Source, node: &Node, namespace: &Option<String>) -> Result<()> {
        let imported = attribute(node, "namespace");
        if imported.as_deref() == Some("") {
            return Err(schema_error("src-import.1", "the empty string is not a namespace name", node));
        }
        if imported == *namespace {
            let message = match &imported {
                Some(n) => format!("a schema cannot import its own target namespace {n}"),
                None => "a schema without target namespace must import a namespace".to_owned(),
            };
            return Err(schema_error("src-import.1", message, node));
        }
        self.load_namespace(source, node, &imported, token(node, "schemaLocation").as_deref()).map(|_| ())
    }

    /// Reads a document for the namespace `imported`, if there is one.
    /// Tells whether there is a document.
    fn load_namespace(
        &mut self,
        source: &dyn Source,
        node: &Node,
        imported: &Option<String>,
        location: Option<&str>,
    ) -> Result<bool> {
        let mut document = location.and_then(|l| self.resolve(source, node, l)).transpose()?;
        if document.is_none() {
            document = source.for_namespace(imported.as_deref());
        }
        self.imports_schemas |= imported.as_deref() == Some(namespaces::XS);
        let Some(document) = document else {
            // Another document can still bring its own one.
            self.imports_functions |= imported.as_deref() == Some(namespaces::FN);
            return Ok(source.has_fallback(imported.as_deref()));
        };
        if let Some(root) = document.root().children().find(|n| n.kind() == NodeKind::Element) {
            let found = attribute(&root, "targetNamespace");
            if is_schema_element(&root, "schema") && found != *imported {
                let show = |n: &Option<String>| n.clone().unwrap_or_else(|| "no namespace".to_owned());
                let message = format!("the imported schema is for {}, not {}", show(&found), show(imported));
                return Err(schema_error("src-import.3", message, node));
            }
        }
        self.load(source, &document, None, &[]).map(|_| true)
    }

    fn redefine(
        &mut self,
        source: &dyn Source,
        node: &Node,
        namespace: &Option<String>,
        index: usize,
        overrides: &[Override],
    ) -> Result<()> {
        let location = token(node, "schemaLocation").unwrap_or_default();
        let children = schema_children(node);
        let redefined = match self.resolve(source, node, &location) {
            // Overrides replace what is in xs:redefine, but do not reach the redefined document (§4.2.5,
            // Appendix F.2).
            Some(document) => self.load_part(source, &document?, namespace, index, &[])?,
            None if children.is_empty() => return Ok(()),
            None => {
                let message = format!("the redefined schema {location} cannot be found");
                return Err(schema_error("src-redefine.2", message, node));
            }
        };
        for child in children {
            let Some(space) = ComponentKind::of(&local(&child)) else { continue };
            let name = token(&child, "name").unwrap_or_default();
            self.budget.spend_items(overrides.len())?;
            let (mut child, mut place) = (child, index);
            if let Some(o) = overrides.iter().find(|o| o.space == space && o.name == name) {
                self.used.insert(o.node.clone());
                child = o.node.clone();
                place = self.overridden(index, &o.visible);
            }
            let name = QName::new(namespace.as_deref(), &name);
            let Some(previous) = self.definitions.get(&(space, name.clone())) else {
                let (kind, name) = (space.describe(), name.readable());
                // It can be there, but is not read yet.
                let circular = self.documents.get(redefined).is_some_and(|d| {
                    let defines = |c: &Node| {
                        ComponentKind::of(&local(c)) == Some(space) && token(c, "name") == token(&child, "name")
                    };
                    schema_children(&d.root).iter().any(defines)
                });
                let message = match circular {
                    true => format!("the {kind} {name} is in a schema that redefines this one, which is circular"),
                    false => format!("there is no {kind} {name} to redefine"),
                };
                return Err(schema_error("src-redefine", message, &child));
            };
            if same_definition(&previous.node, &child, &self.located) {
                continue;
            }
            // Only definitions of the redefined schema can be replaced, not
            // another redefinition of them.
            if !self.is_part_of(previous.document, redefined) {
                let message = format!("the {} {} is redefined twice", space.describe(), name.readable());
                return Err(schema_error("sch-props-correct.2", message, &child));
            }
            if local(&previous.node) != local(&child) {
                let message = format!("{} is redefined as a different kind of component", name.readable());
                return Err(schema_error("src-redefine", message, &child));
            }
            let redefines = Some(Box::new(previous.clone()));
            self.definitions.insert((space, name), Definition { node: child, document: place, redefines });
        }
        Ok(())
    }

    fn override_schema(
        &mut self,
        source: &dyn Source,
        node: &Node,
        namespace: &Option<String>,
        index: usize,
        outer: &[Override],
    ) -> Result<()> {
        // Overrides of this document apply to its own replacements too and
        // take precedence over them (§4.2.5, Appendix F.2).
        let mut overrides: Vec<Override> = outer.to_vec();
        let visible = Rc::new(self.documents.get(index).map(|d| d.visible.clone()).unwrap_or_default());
        let mut own: HashSet<(ComponentKind, String)> = HashSet::new();
        for child in schema_children(node) {
            let Some(space) = ComponentKind::of(&local(&child)) else { continue };
            let name = token(&child, "name").unwrap_or_default();
            if !own.insert((space, name.clone())) {
                let message = format!("the {} {name} is overridden twice", space.describe());
                return Err(schema_error("sch-props-correct.2", message, &child));
            }
            if !outer.iter().any(|o| o.space == space && o.name == name) {
                overrides.push(Override { space, name, node: child, visible: Rc::clone(&visible) });
            }
        }
        let location = token(node, "schemaLocation").unwrap_or_default();
        match self.resolve(source, node, &location) {
            Some(document) => self.load_part(source, &document?, namespace, index, &overrides).map(|_| ()),
            None if schema_children(node).is_empty() => Ok(()),
            None => {
                let message = format!("the overridden schema {location} cannot be found");
                Err(schema_error("src-override.1", message, node))
            }
        }
    }
}

/// The namespaces and locations that an element of a document names.
fn located(element: &Node) -> Result<Vec<(Option<String>, String)>> {
    let get =
        |name: &str| element.attribute(Some(namespaces::XSI), name).map(|a| collapse_whitespace(&a.string_value()));
    let mut out = Vec::new();
    if let Some(pairs) = get("schemaLocation") {
        let words: Vec<&str> = pairs.split(' ').filter(|w| !w.is_empty()).collect();
        for pair in words.chunks(2) {
            let [namespace, location] = pair else {
                let message = format!("xsi:schemaLocation has no location for {}", pair.concat());
                return Err(schema_error("src-resolve", message, element));
            };
            out.push((Some((*namespace).to_owned()), (*location).to_owned()));
        }
    }
    out.extend(get("noNamespaceSchemaLocation").map(|location| (None, location)));
    Ok(out)
}

/// The URI of a document without `.` and `..`: `a/../b.xsd`, which a host can
/// name, and `b.xsd`, which another document refers to, are the same.
fn location(document: &Document) -> Option<String> {
    let uri = document.document_uri()?;
    Some(uri::resolve(uri, uri).unwrap_or_else(|| uri.to_owned()))
}

/// Whether two nodes are the same definition: the same node, or the same
/// place in two copies of the same document (a document that is included
/// along different paths, or rebuilt by conditional inclusion).
fn same_definition(a: &Node, b: &Node, located: &HashMap<u64, String>) -> bool {
    let place = |node: &Node| location(node.document()).or_else(|| located.get(&node.identity().0).cloned());
    a == b
        || (a.identity().1 == b.identity().1
            && a.document().node_count() == b.document().node_count()
            && place(a).is_some_and(|uri| place(b) == Some(uri)))
}
