//! The [`Node`] handle.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::HashSet;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use super::NodeKind;
use super::axes::{Axis, AxisIter};
use super::document::{Document, NONE, NodeData};
use super::stream::Inherited;
use crate::atomic::AtomicValue;
use crate::budget::WorkBudget;
use crate::error::{Error, Result};
use crate::namespaces;
use crate::qname::QName;
use crate::schema::{Content, SchemaType, ValueContext, Variety};

/// From here on, the numbers of namespace nodes count the declarations on
/// ancestors in other parts of a streamed document.
const INHERITED: u32 = 1 << 31;

/// A reference to a node: its tree and its index in that tree.
///
/// Two `Node` values are equal iff they denote the same node (XDM node
/// identity). `Ord` is document order.
#[derive(Clone)]
pub struct Node {
    doc: Document,
    id: u32,
    /// For the namespace nodes of the element `id`: 1 for that of the prefix
    /// `xml`, others count the declarations of the document from 2. 0 for all
    /// other nodes.
    ns: u32,
}

impl Node {
    pub(crate) fn new(doc: Document, id: u32) -> Self {
        Self { doc, id, ns: 0 }
    }

    pub(crate) fn namespace_node(doc: Document, element: u32, ns: u32) -> Self {
        Self { doc, id: element, ns }
    }

    /// The data of the node, or of its element if it is a namespace node.
    pub(crate) fn data(&self) -> &NodeData {
        &self.doc.data.nodes[self.id as usize]
    }

    pub(crate) fn id(&self) -> u32 {
        self.id
    }

    pub(crate) fn ns(&self) -> u32 {
        self.ns
    }

    pub(crate) fn sibling(&self, id: u32) -> Node {
        Node::new(self.doc.clone(), id)
    }

    /// Whether this node is an ID (`dm:is-id`): an `xml:id` attribute, an
    /// attribute declared `ID`, or an element or attribute of type `xs:ID`.
    pub fn is_id(&self) -> bool {
        self.ns == 0 && self.doc.data.id_attributes.contains(&self.id)
    }

    /// Whether this node holds ID references (`dm:is-idrefs`).
    pub fn is_idrefs(&self) -> bool {
        self.ns == 0 && self.doc.data.idrefs.binary_search(&self.id).is_ok()
    }

    /// A value identifying the node, unique among the nodes alive in this
    /// process: the identity of the tree, the index in the tree, and for
    /// namespace nodes, which have that of their element, another one above 0.
    pub fn identity(&self) -> (u64, u32, u32) {
        self.order_key()
    }

    /// The same node with a counter of its own for handles, see [`Document::detached`].
    #[must_use]
    pub fn detached(self) -> Node {
        Node { doc: self.doc.detached(), ..self }
    }

    /// The same node in another tree that is equal to this one. A node of a document that is being read stays
    /// as it is.
    #[must_use]
    pub fn duplicate(&self) -> Node {
        Node { doc: self.doc.duplicate(), ..*self }
    }

    /// The tree containing this node.
    pub fn document(&self) -> &Document {
        &self.doc
    }

    /// The node kind.
    pub fn kind(&self) -> NodeKind {
        if self.ns == 0 { self.data().kind } else { NodeKind::Namespace }
    }

    /// The node name (`dm:node-name`): elements and attributes have their
    /// QName, processing instructions their target, namespace nodes their
    /// prefix if there is one, everything else none.
    pub fn name(&self) -> Option<&QName> {
        if self.ns >= INHERITED {
            return self.inherited()?.name.as_ref();
        }
        if self.ns != 0 {
            return self.doc.data.prefix_name(self.ns as usize - 1);
        }
        let n = self.data().name;
        if n == NONE { None } else { self.doc.data.names.get(n as usize) }
    }

    /// The declaration of a namespace node that an ancestor in another part of
    /// a streamed document has.
    fn inherited(&self) -> Option<&Inherited> {
        self.doc.data.part.as_ref()?.scope().get((self.ns - INHERITED) as usize)
    }

    fn own_value(&self) -> &str {
        match self.ns {
            0 => {}
            1 => return namespaces::XML,
            ns if ns >= INHERITED => return self.inherited().map_or("", |i| &i.uri),
            ns => return self.doc.data.namespaces.get(ns as usize - 2).map_or("", |(_, uri)| uri),
        }
        let v = self.data().value;
        if v == NONE { "" } else { self.doc.data.values.get(v).unwrap_or_default() }
    }

    /// The string value (`dm:string-value`).
    pub fn string_value(&self) -> String {
        self.string_value_cow().into_owned()
    }

    /// The string value, which is only copied if several text nodes make it up.
    pub fn string_value_cow(&self) -> Cow<'_, str> {
        if let Some(node) = self.with_content() {
            return Cow::Owned(node.string_value());
        }
        match self.kind() {
            NodeKind::Document | NodeKind::Element => {
                let data = &self.doc.data;
                let inside = data.nodes.get(self.id as usize + 1..self.data().end as usize).unwrap_or_default();
                let mut texts =
                    inside.iter().filter(|n| n.kind == NodeKind::Text).filter_map(|n| data.values.get(n.value));
                let Some(first) = texts.next() else { return Cow::Borrowed("") };
                let Some(second) = texts.next() else { return Cow::Borrowed(first) };
                let mut out = String::with_capacity(first.len() + second.len());
                out.push_str(first);
                out.push_str(second);
                texts.for_each(|text| out.push_str(text));
                Cow::Owned(out)
            }
            _ => Cow::Borrowed(self.own_value()),
        }
    }

    /// Like [`Node::string_value`], but takes its steps from `budget`.
    ///
    /// # Errors
    ///
    /// `err:XPDY0130` if the budget has no steps left, `nmlt:NMLT0008` if it was cancelled.
    pub fn string_value_within(&self, budget: &WorkBudget) -> Result<String> {
        self.string_value_cow_within(budget).map(Cow::into_owned)
    }

    /// Like [`Node::string_value_cow`], but takes its steps from `budget`.
    ///
    /// # Errors
    ///
    /// `err:XPDY0130` if the budget has no steps left, `nmlt:NMLT0008` if it was cancelled.
    pub fn string_value_cow_within(&self, budget: &WorkBudget) -> Result<Cow<'_, str>> {
        if let Some(node) = self.with_content() {
            return node.string_value_within(budget).map(Cow::Owned);
        }
        // Collecting the text goes through all descendants.
        if matches!(self.kind(), NodeKind::Document | NodeKind::Element) {
            budget.spend(u64::from(self.data().end - self.id) / 64)?;
        }
        let s = self.string_value_cow();
        budget.spend_text(s.len())?;
        Ok(s)
    }

    /// The type annotation (`dm:type-name`): `xs:untyped` and
    /// `xs:untypedAtomic` for elements and attributes of documents that
    /// were not validated, `None` for other nodes.
    pub fn type_annotation(&self) -> Option<Arc<SchemaType>> {
        let untyped = match self.kind() {
            NodeKind::Element => "untyped",
            NodeKind::Attribute => "untypedAtomic",
            _ => return None,
        };
        let annotated = self
            .doc
            .data
            .typed
            .as_ref()
            .and_then(|t| t.types.get(*t.annotations.get(self.id as usize)? as usize).map(Arc::clone));
        annotated.or_else(|| SchemaType::builtin(untyped))
    }

    /// Whether this is an element validated with `xsi:nil="true"`
    /// (`dm:nilled`).
    pub fn is_nilled(&self) -> bool {
        self.ns == 0 && self.doc.data.typed.as_ref().is_some_and(|t| t.nilled.contains(&self.id))
    }

    /// The typed value (`dm:typed-value`). Nodes of documents that were
    /// not validated have exactly one value ([`Node::untyped_value`]);
    /// validated ones have the values of their type, and elements with
    /// element-only content have none (`FOTY0012`).
    pub fn typed_value(&self) -> Result<Vec<AtomicValue>> {
        self.typed_value_within(&WorkBudget::unlimited())
    }

    /// Like [`Node::typed_value`], but takes the steps for patterns and
    /// assertions of the type from `budget`.
    ///
    /// # Errors
    ///
    /// Those of [`Node::typed_value`]; `err:XPDY0130` if the budget has no steps left,
    /// `nmlt:NMLT0008` if it was cancelled.
    pub fn typed_value_within(&self, budget: &WorkBudget) -> Result<Vec<AtomicValue>> {
        if self.doc.data.typed.is_none() || !matches!(self.kind(), NodeKind::Element | NodeKind::Attribute) {
            return Ok(vec![self.untyped_value_within(budget)?]);
        }
        let Some(ty) = self.type_annotation() else {
            return Ok(vec![self.untyped_value_within(budget)?]);
        };
        if self.is_nilled() {
            return Ok(Vec::new());
        }
        let simple = match &ty.variety {
            Variety::Complex(Content::Empty) => return Ok(Vec::new()),
            Variety::Complex(Content::ElementOnly) => {
                let name = self.name().map(QName::readable).unwrap_or_default();
                return Err(Error::new("FOTY0012", format!("the element {name} has element-only content")));
            }
            Variety::Complex(Content::Mixed) | Variety::Any => return Ok(vec![self.untyped_value_within(budget)?]),
            _ => ty.text_type(),
        };
        let Some(simple) = simple else {
            return Ok(vec![self.untyped_value_within(budget)?]);
        };
        let element = if self.kind() == NodeKind::Attribute { self.parent() } else { Some(self.clone()) };
        let resolve = |prefix: Option<&str>| element.as_ref().and_then(|e| e.lookup_namespace(prefix));
        simple.parse(&self.string_value_cow_within(budget)?, &ValueContext::new(&resolve, budget))
    }

    /// The typed value of a node without type annotation.
    ///
    /// Elements, attributes, text and document nodes produce
    /// `xs:untypedAtomic`; comments, processing instructions and namespace
    /// nodes produce `xs:string`.
    pub fn untyped_value(&self) -> AtomicValue {
        self.untyped(&self.string_value_cow())
    }

    /// Like [`Node::untyped_value`], but takes its steps from `budget`.
    ///
    /// # Errors
    ///
    /// `err:XPDY0130` if the budget has no steps left, `nmlt:NMLT0008` if it was cancelled.
    pub fn untyped_value_within(&self, budget: &WorkBudget) -> Result<AtomicValue> {
        Ok(self.untyped(&self.string_value_cow_within(budget)?))
    }

    fn untyped(&self, value: &str) -> AtomicValue {
        let s: Arc<str> = Arc::from(value);
        match self.kind() {
            NodeKind::Comment | NodeKind::ProcessingInstruction | NodeKind::Namespace => AtomicValue::string(s),
            _ => AtomicValue::UntypedAtomic(s),
        }
    }

    /// The parent node.
    pub fn parent(&self) -> Option<Node> {
        if self.ns != 0 {
            return (self.id != 0).then(|| self.sibling(self.id));
        }
        let p = self.data().parent;
        if p == NONE || p == 0 && self.doc.data.parentless {
            return self.doc.above().cloned();
        }
        Some(self.sibling(p))
    }

    /// The root of the tree containing this node.
    pub fn root(&self) -> Node {
        if self.ns != 0 && self.id == 0 { self.clone() } else { self.doc.root() }
    }

    /// Iterates over the nodes on `axis` in axis order (reverse document
    /// order for reverse axes).
    pub fn axis(&self, axis: Axis) -> AxisIter {
        AxisIter::new(self, axis)
    }

    /// The elements with a name among the descendants, with [`Axis::Descendant`], or also the node itself,
    /// with [`Axis::DescendantOrSelf`]. With [`Axis::Attribute`], these are the attributes with the name of the node and of all its
    /// descendants. They come in document order, and from a list that the document makes when it is needed
    /// for the first time.
    ///
    /// It is `None` for other axes, and if there are so few descendants that it is as fast to look at them. That
    /// only depends on the node.
    pub fn named_descendants(&self, axis: Axis, name: &QName) -> Option<AxisIter> {
        match axis {
            Axis::Descendant | Axis::DescendantOrSelf | Axis::Attribute => AxisIter::named(self, axis, name),
            _ => None,
        }
    }

    /// Whether the node has so many descendants that a list of their names helps.
    pub(crate) fn has_many_descendants(&self) -> bool {
        let data = self.data();
        matches!(data.kind, NodeKind::Element | NodeKind::Document) && data.end - self.id() >= 64
    }

    /// Like [`Node::axis`], but takes the steps for finding the namespaces in
    /// scope from `budget`: there can be many declarations on ancestors.
    ///
    /// # Errors
    ///
    /// `err:XPDY0130` if the budget has no steps left, `nmlt:NMLT0008` if it was cancelled.
    pub fn axis_within(&self, axis: Axis, budget: &WorkBudget) -> Result<AxisIter> {
        if axis == Axis::Namespace && self.kind() == NodeKind::Element {
            let mut visited = 0_usize;
            let nodes = self.namespace_indices(&mut visited);
            budget.spend_items(visited / 32)?;
            return Ok(AxisIter::namespaces(self, nodes));
        }
        Ok(self.axis(axis))
    }

    /// The namespace nodes of an element, by the numbers they have in
    /// [`Node`]. Those of the element itself come first. `visited` counts
    /// ancestors and their declarations.
    pub(crate) fn namespace_indices(&self, visited: &mut usize) -> Vec<u32> {
        let data = &self.doc.data;
        let mut seen: HashSet<Option<&str>> = HashSet::from([Some("xml")]);
        let mut out = vec![1];
        let mut next = self.id;
        while let Some(node) = data.nodes.get(next as usize) {
            *visited += 1 + node.ns_count as usize;
            let start = if node.kind == NodeKind::Element { node.ns_start } else { 0 };
            let end = if node.kind == NodeKind::Element { start + node.ns_count } else { 0 };
            for i in start..end {
                let Some((prefix, uri)) = data.namespaces.get(i as usize) else { break };
                if seen.insert(prefix.as_deref()) && !uri.is_empty() {
                    out.push(i + 2);
                }
            }
            next = node.parent;
        }
        if let Some(part) = &data.part {
            let scope = part.scope();
            *visited += scope.len();
            for (i, inherited) in (INHERITED..).zip(scope) {
                if seen.insert(inherited.prefix.as_deref()) {
                    out.push(i);
                }
            }
        }
        out.sort_unstable();
        out
    }

    /// The children of this node.
    pub fn children(&self) -> AxisIter {
        self.axis(Axis::Child)
    }

    /// The attributes of this element.
    pub fn attributes(&self) -> AxisIter {
        self.axis(Axis::Attribute)
    }

    /// The attribute with the given expanded name.
    pub fn attribute(&self, namespace: Option<&str>, local: &str) -> Option<Node> {
        self.attributes().find(|a| a.name().is_some_and(|n| n.is(namespace, local)))
    }

    /// Whether the node has children.
    pub fn has_children(&self) -> bool {
        self.has_children_to_read().unwrap_or_else(|| self.children().next().is_some())
    }

    /// The in-scope namespaces of an element as `(prefix, uri)` pairs,
    /// always including the `xml` binding. Empty for other node kinds.
    pub fn in_scope_namespaces(&self) -> Vec<(Option<String>, String)> {
        if self.kind() != NodeKind::Element {
            return Vec::new();
        }
        let others = self.visible_namespaces().into_iter().map(|(p, u)| (p.map(str::to_owned), u.to_owned()));
        std::iter::once((Some("xml".to_owned()), namespaces::XML.to_owned())).chain(others).collect()
    }

    /// The same without that of `xml`, as the document has them.
    pub(crate) fn visible_namespaces(&self) -> Vec<(Option<&str>, &str)> {
        let mut seen: Vec<(Option<&str>, &str)> = Vec::new();
        if self.kind() != NodeKind::Element {
            return seen;
        }
        let mut many: HashSet<Option<&str>> = HashSet::new();
        for (prefix, uri) in self.ancestor_declarations() {
            let is_new = match seen.len() {
                0..=16 => seen.iter().all(|(known, _)| *known != prefix),
                _ => {
                    if many.is_empty() {
                        many.extend(seen.iter().map(|(known, _)| *known));
                    }
                    many.insert(prefix)
                }
            };
            if is_new {
                seen.push((prefix, uri));
            }
        }
        seen.retain(|(_, uri)| !uri.is_empty());
        seen
    }

    /// The namespace declarations on this node and its ancestors, the
    /// nearest first.
    fn ancestor_declarations(&self) -> impl Iterator<Item = (Option<&str>, &str)> {
        let mut data = &self.doc.data;
        let mut next = Some(self.id);
        std::iter::from_fn(move || {
            let node = data.nodes.get(next? as usize)?;
            let found = (data, node);
            next = (node.parent != NONE).then_some(node.parent);
            if next.is_none() {
                if let Some(above) = data.part.as_ref().and_then(|p| p.above.as_ref()) {
                    data = &above.doc.data;
                    next = Some(above.id);
                }
            }
            Some(found)
        })
        .filter(|(_, node)| node.kind == NodeKind::Element)
        .flat_map(|(data, node)| data.namespaces.iter().skip(node.ns_start as usize).take(node.ns_count as usize))
        .map(|(prefix, uri)| (prefix.as_deref(), &**uri))
    }

    /// Whether this is an element with namespace declarations of its own.
    pub fn has_namespace_declarations(&self) -> bool {
        self.kind() == NodeKind::Element && self.data().ns_count > 0
    }

    /// The namespace declarations made on this element itself, as
    /// `(prefix, uri)` pairs (an empty URI undeclares the default namespace).
    pub fn namespace_declarations(&self) -> Vec<(Option<&str>, &str)> {
        if self.kind() != NodeKind::Element {
            return Vec::new();
        }
        let d = self.data();
        self.doc
            .data
            .namespaces
            .iter()
            .skip(d.ns_start as usize)
            .take(d.ns_count as usize)
            .map(|(p, u)| (p.as_deref(), &**u))
            .collect()
    }

    /// Resolves a namespace prefix (`None` for the default namespace)
    /// against the in-scope namespaces of this element.
    pub fn lookup_namespace(&self, prefix: Option<&str>) -> Option<String> {
        self.lookup_namespace_within(prefix, &WorkBudget::unlimited()).unwrap_or_default()
    }

    /// Like [`Node::lookup_namespace`], but takes its steps from `budget`:
    /// there can be many declarations.
    ///
    /// # Errors
    ///
    /// `err:XPDY0130` if the budget has no steps left, `nmlt:NMLT0008` if it was cancelled.
    pub fn lookup_namespace_within(&self, prefix: Option<&str>, budget: &WorkBudget) -> Result<Option<String>> {
        if self.kind() != NodeKind::Element {
            return Ok(None);
        }
        if prefix == Some("xml") {
            return Ok(Some(namespaces::XML.to_owned()));
        }
        let mut visited = 0_usize;
        let found = self.ancestor_declarations().inspect(|_| visited += 1).find(|(p, _)| *p == prefix);
        let uri = found.map(|(_, uri)| uri.to_owned()).filter(|uri| !uri.is_empty());
        budget.spend_items(visited / 32)?;
        Ok(uri)
    }

    /// The base URI (`dm:base-uri`, XML Base): the document's base URI,
    /// adjusted by `xml:base` attributes on the element and its ancestors
    /// and by the URIs of the external entities they come from.
    /// Relative `xml:base` values are resolved against the parent's base
    /// URI; when no absolute base is known the relative value is kept.
    pub fn base_uri(&self) -> Option<String> {
        self.base_uri_within(&WorkBudget::unlimited()).unwrap_or_default()
    }

    /// Like [`Node::base_uri`], but takes its steps from `budget`: there can be many ancestors, and many of them can
    /// have `xml:base`.
    ///
    /// # Errors
    ///
    /// `err:XPDY0130` if the budget has no steps left, `nmlt:NMLT0008` if it was cancelled.
    pub fn base_uri_within(&self, budget: &WorkBudget) -> Result<Option<String>> {
        let element = match self.kind() {
            NodeKind::Element => Some(self.clone()),
            NodeKind::Document => None,
            NodeKind::Namespace => return Ok(None),
            NodeKind::ProcessingInstruction if self.entity_base_uri().is_some() => {
                return Ok(self.entity_base_uri().map(str::to_owned));
            }
            _ => self.parent(),
        };
        let Some(element) = element else {
            return Ok(self.doc.base_uri().map(str::to_owned));
        };
        // Collect xml:base values from the element up to the root, then
        // resolve them outermost first (iteratively: documents may be deep).
        let mut values = Vec::new();
        let mut base = self.doc.base_uri().map(str::to_owned);
        let mut current = Some(element);
        let mut visited = 0_usize;
        while let Some(e) = current {
            if e.kind() != NodeKind::Element {
                break;
            }
            visited += 1;
            if visited % 32 == 0 {
                budget.spend(1)?;
            }
            if let Some(attr) = e.attribute(Some(namespaces::XML), "base") {
                let value = attr.string_value();
                let is_absolute = crate::uri::is_absolute(&value);
                values.push(value);
                if is_absolute {
                    // What is outside of it does not matter.
                    break;
                }
            }
            if let Some(uri) = e.entity_base_uri() {
                base = Some(uri.to_owned());
                break;
            }
            current = e.parent();
        }
        for value in values.into_iter().rev() {
            budget.spend_text(base.as_ref().map_or(0, String::len))?;
            base = match base.as_deref().and_then(|b| crate::uri::resolve(b, &value)) {
                Some(resolved) => Some(resolved),
                None => Some(value),
            };
        }
        Ok(base)
    }

    /// The base URI that `xml:base` of this element is relative to. A copy with the same attributes needs this
    /// one for a tree of its own. For other nodes it is their base URI.
    ///
    /// # Errors
    ///
    /// Those of [`Node::base_uri_within`].
    pub fn outer_base_uri_within(&self, budget: &WorkBudget) -> Result<Option<String>> {
        if self.kind() != NodeKind::Element || self.attribute(Some(namespaces::XML), "base").is_none() {
            return self.base_uri_within(budget);
        }
        match (self.entity_base_uri(), self.parent()) {
            (Some(uri), _) => Ok(Some(uri.to_owned())),
            (None, Some(parent)) => parent.base_uri_within(budget),
            (None, None) => Ok(self.doc.base_uri().map(str::to_owned)),
        }
    }

    /// The URI of the external entity that this element or processing
    /// instruction is at the top level of; `None` for all other nodes.
    pub fn entity_base_uri(&self) -> Option<&str> {
        if self.ns != 0 {
            return None;
        }
        let bases = &self.doc.data.entity_bases;
        let i = bases.binary_search_by_key(&self.id, |(node, _)| *node).ok()?;
        bases.get(i).map(|(_, uri)| &**uri)
    }

    /// The line of an element in the text that was parsed, if that was
    /// recorded.
    pub fn line(&self) -> Option<u32> {
        let lines = &self.doc.data.lines;
        let i = lines.binary_search_by_key(&self.id, |(node, _)| *node).ok().filter(|_| self.ns == 0)?;
        lines.get(i).map(|(_, line)| *line)
    }

    /// The parts of a text node that serializers write as they are, as byte
    /// ranges of its string value (XSLT 3.0 §26.2). Only stylesheets make
    /// such text, and only if the host lets them.
    pub fn unescaped_parts(&self) -> &[std::ops::Range<usize>] {
        self.doc.data.unescaped.get(&self.id).filter(|_| self.ns == 0).map_or(&[], |parts| parts)
    }

    /// The document URI of a document node.
    pub fn document_uri(&self) -> Option<&str> {
        if self.kind() == NodeKind::Document { self.doc.document_uri() } else { None }
    }

    /// Whether `self` is an ancestor of `other`.
    pub fn is_ancestor_of(&self, other: &Node) -> bool {
        if self.ns != 0 {
            return false;
        }
        if !self.doc.ptr_eq(&other.doc) {
            // Only the top of a part of a streamed document has others below.
            let mut above = other.doc.above();
            while let Some(node) = above {
                if self == node {
                    return true;
                }
                above = node.doc.above();
            }
            return false;
        }
        let below = self.id < other.id || (self.id == other.id && other.ns != 0);
        let is_top = self.doc.data.part.is_some() && self.id == u32::from(self.doc.data.parentless);
        below && (is_top || other.id < self.data().end)
    }

    /// Namespace nodes come after their element and before its attributes.
    fn order_key(&self) -> (u64, u32, u32) {
        (self.doc.data.id, self.id, self.ns)
    }
}

impl PartialEq for Node {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.ns == other.ns && self.doc.ptr_eq(&other.doc)
    }
}

impl Eq for Node {}

impl Hash for Node {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.order_key().hash(state);
    }
}

impl PartialOrd for Node {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Document order (XDM §2.4): stable across trees by tree creation order.
impl Ord for Node {
    fn cmp(&self, other: &Self) -> Ordering {
        self.order_key().cmp(&other.order_key())
    }
}

impl fmt::Debug for Node {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(n) => write!(f, "{}({n:?})#{}", self.kind().name(), self.id),
            None => write!(f, "{}#{}", self.kind().name(), self.id),
        }
    }
}
