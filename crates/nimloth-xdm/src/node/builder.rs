//! Incremental construction of a [`Document`].

use std::collections::HashMap;
use std::sync::Arc;

use super::NodeKind;
use super::document::{Document, DocumentData, NONE, NodeData, next_document_id};
use super::texts::Texts;
use crate::error::{Error, NimlothCode, Result};
use crate::qname::QName;
use crate::schema::SchemaType;

/// Refers to a node of a tree under construction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodeHandle(pub(super) u32);

/// Builds an immutable [`Document`] from a stream of events in document
/// order. Used by the XML parser and, in the future, by node constructors.
///
/// Adjacent text events are merged into a single text node and empty text
/// is dropped, as required by XDM §6.7.
#[derive(Clone)]
pub struct DocumentBuilder {
    nodes: Vec<NodeData>,
    names: Vec<QName>,
    /// Empty while there are only [`FEW_NAMES`].
    name_index: HashMap<QName, u32>,
    /// The same names with other prefixes.
    prefixed_index: HashMap<(QName, Box<str>), u32>,
    /// The last one is the text node that is being written.
    values: Texts,
    namespaces: Vec<(Option<Arc<str>>, Arc<str>)>,
    stack: Vec<u32>,
    /// The parts of the text that is being written that are not escaped.
    pending_unescaped: Vec<std::ops::Range<usize>>,
    accepting_attributes: bool,
    document_uri: Option<Arc<str>>,
    base_uri: Option<Arc<str>>,
    entity_bases: Vec<(u32, Arc<str>)>,
    lines: Vec<(u32, u32)>,
    ids: HashMap<Arc<str>, u32>,
    element_ids: HashMap<Arc<str>, u32>,
    idrefs: Vec<u32>,
    id_attributes: std::collections::HashSet<u32>,
    typed: Option<Box<super::document::TypedTree>>,
    type_index: HashMap<usize, u32>,
    parentless: bool,
    unparsed_entities: std::collections::BTreeMap<Box<str>, UnparsedEntity>,
    skipped_entities: std::collections::BTreeSet<Box<str>>,
    unescaped: HashMap<u32, Box<[std::ops::Range<usize>]>>,
}

impl std::fmt::Debug for DocumentBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DocumentBuilder")
            .field("nodes", &self.nodes.len())
            .field("open", &self.stack.len())
            .field("document_uri", &self.document_uri)
            .finish_non_exhaustive()
    }
}

/// An unparsed entity of a DTD.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnparsedEntity {
    /// The system identifier, resolved against the base URI of the
    /// declaration if that is known.
    pub system_id: String,
    /// The public identifier.
    pub public_id: Option<String>,
}

/// A node without parent that is not an element.
#[derive(Clone, Copy, Debug)]
pub enum LoneNode<'a> {
    /// An attribute.
    Attribute(&'a QName, &'a str),
    /// A text node, which may be empty.
    Text(&'a str),
    /// A text node that serializers do not escape.
    UnescapedText(&'a str),
    /// A comment.
    Comment(&'a str),
    /// A processing instruction with its target and data.
    ProcessingInstruction(&'a str, &'a str),
    /// A namespace node with its prefix and URI.
    Namespace(Option<&'a str>, &'a str),
}

/// The type of an attribute, as far as it matters to `fn:id` and
/// `fn:idref` (from the DTD; `xml:id` is always an ID).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AttributeType {
    /// CDATA or undeclared.
    #[default]
    Untyped,
    /// `ID`
    Id,
    /// `IDREF` or `IDREFS`
    Idrefs,
    /// Any other declared type.
    Other,
}

/// Up to so many names are searched one by one, which is faster than an index.
const FEW_NAMES: usize = 8;

fn misuse(message: &str) -> Error {
    Error::nimloth(NimlothCode::InvalidArgument, message.to_owned())
}

impl Default for DocumentBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl DocumentBuilder {
    /// Starts a new tree rooted at a document node.
    pub fn new() -> Self {
        let mut b = Self {
            nodes: Vec::new(),
            names: Vec::new(),
            name_index: HashMap::new(),
            prefixed_index: HashMap::new(),
            values: Texts::default(),
            namespaces: Vec::new(),
            stack: Vec::new(),
            pending_unescaped: Vec::new(),
            accepting_attributes: false,
            document_uri: None,
            base_uri: None,
            entity_bases: Vec::new(),
            lines: Vec::new(),
            ids: HashMap::new(),
            element_ids: HashMap::new(),
            idrefs: Vec::new(),
            id_attributes: std::collections::HashSet::new(),
            typed: None,
            type_index: HashMap::new(),
            parentless: false,
            unparsed_entities: std::collections::BTreeMap::new(),
            skipped_entities: std::collections::BTreeSet::new(),
            unescaped: HashMap::new(),
        };
        b.nodes.push(NodeData {
            kind: NodeKind::Document,
            parent: NONE,
            end: NONE,
            name: NONE,
            value: NONE,
            attr_count: 0,
            ns_start: 0,
            ns_count: 0,
        });
        b.stack.push(0);
        b
    }

    /// Sets the document URI (also used as base URI unless one is set).
    pub fn set_document_uri(&mut self, uri: &str) {
        self.document_uri = Some(Arc::from(uri));
    }

    /// Sets the base URI.
    pub fn set_base_uri(&mut self, uri: &str) {
        self.base_uri = Some(Arc::from(uri));
    }

    /// Sets the base URI of an element or processing instruction that comes
    /// from another resource than its parent (an external entity). It
    /// applies to the descendants, too, and `xml:base` is relative to it.
    pub fn set_node_base_uri(&mut self, node: NodeHandle, uri: &str) {
        // Nodes of the same entity share the string.
        let shared = self.entity_bases.last().filter(|(_, last)| **last == *uri).map(|(_, last)| Arc::clone(last));
        self.entity_bases.push((node.0, shared.unwrap_or_else(|| Arc::from(uri))));
    }

    /// Records the line of an element, the last one that was started.
    pub fn set_line(&mut self, node: NodeHandle, line: u32) {
        self.lines.push((node.0, line));
    }

    fn intern(&mut self, name: QName) -> u32 {
        if self.names.len() <= FEW_NAMES {
            let known = self.names.iter().position(|known| *known == name && known.prefix() == name.prefix());
            if let Some(i) = known {
                return i as u32;
            }
            if self.names.len() < FEW_NAMES {
                self.names.push(name);
                return self.names.len() as u32 - 1;
            }
            if self.name_index.is_empty() {
                for known in std::mem::take(&mut self.names) {
                    self.index_name(known);
                }
            }
        }
        self.index_name(name)
    }

    fn index_name(&mut self, name: QName) -> u32 {
        let next = self.names.len() as u32;
        let i = match self.name_index.get(&name) {
            None => *self.name_index.entry(name.clone()).or_insert(next),
            // Equality does not consider the prefix.
            Some(&i) if self.names.get(i as usize).is_some_and(|known| known.prefix() == name.prefix()) => i,
            Some(_) => {
                let key = (name.clone(), Box::from(name.prefix().unwrap_or_default()));
                *self.prefixed_index.entry(key).or_insert(next)
            }
        };
        if i == next {
            self.names.push(name);
        }
        i
    }

    /// Adds a value, where no text is being written.
    fn store_value(&mut self, value: &str) -> u32 {
        self.values.extend(value);
        self.values.complete()
    }

    fn next_id(&self) -> Result<u32> {
        let id = self.nodes.len();
        if id >= (NONE - 1) as usize {
            return Err(Error::limit("document exceeds the maximum number of nodes"));
        }
        Ok(id as u32)
    }

    fn current_parent(&self) -> u32 {
        self.stack.last().copied().unwrap_or(0)
    }

    fn flush_text(&mut self) -> Result<()> {
        if self.values.open_len() == 0 {
            return Ok(());
        }
        let id = self.next_id()?;
        let value = self.values.complete();
        let parent = self.current_parent();
        self.nodes.push(leaf(NodeKind::Text, parent, id, NONE, value));
        if !self.pending_unescaped.is_empty() {
            let parts = std::mem::take(&mut self.pending_unescaped);
            self.unescaped.insert(id, parts.into_boxed_slice());
        }
        Ok(())
    }

    /// Opens an element with the given namespace declarations
    /// (`(prefix, uri)`, prefix `None` for the default namespace, empty URI
    /// for an undeclaration).
    ///
    /// The caller sees to it that the prefixes of the element and its attributes are declared here or further out, with
    /// their namespaces: otherwise a serialized document has names without a declaration.
    pub fn start_element(&mut self, name: QName, namespaces: &[(Option<&str>, &str)]) -> Result<()> {
        self.flush_text()?;
        let id = self.next_id()?;
        let name = self.intern(name);
        let ns_start = self.namespaces.len() as u32;
        for (prefix, uri) in namespaces {
            self.namespaces.push((prefix.map(Arc::from), Arc::from(*uri)));
        }
        let parent = self.current_parent();
        self.nodes.push(NodeData {
            kind: NodeKind::Element,
            parent,
            end: NONE,
            name,
            value: NONE,
            attr_count: 0,
            ns_start,
            ns_count: namespaces.len() as u32,
        });
        self.stack.push(id);
        self.accepting_attributes = true;
        Ok(())
    }

    /// Adds an attribute to the element just opened. Attributes must be
    /// added before any child content. The caller sees to it that an element has no two with the same name.
    pub fn attribute(&mut self, name: QName, value: &str) -> Result<()> {
        self.typed_attribute(name, value, AttributeType::Untyped)
    }

    /// Adds an attribute of a known type (see [`AttributeType`]).
    pub fn typed_attribute(&mut self, name: QName, value: &str, ty: AttributeType) -> Result<()> {
        let is_xml_id = name.namespace() == Some(crate::namespaces::XML) && name.local_name() == "id";
        let ty = if is_xml_id { AttributeType::Id } else { ty };
        if !self.accepting_attributes {
            return Err(misuse("attributes must directly follow start_element"));
        }
        let owner = self.current_parent();
        let id = self.next_id()?;
        let name = self.intern(name);
        // xml:id values are normalized like ID attributes (xml:id §4).
        let value = if is_xml_id {
            self.store_value(&crate::chars::collapse_whitespace(value))
        } else {
            self.store_value(value)
        };
        self.nodes.push(leaf(NodeKind::Attribute, owner, id, name, value));
        if let Some(element) = self.nodes.get_mut(owner as usize) {
            element.attr_count += 1;
        }
        match ty {
            AttributeType::Id => {
                let key = self.values.get(value).map(crate::chars::collapse_whitespace);
                if let Some(key) = key {
                    self.ids.entry(Arc::from(key.as_str())).or_insert(owner);
                }
                self.id_attributes.insert(id);
            }
            AttributeType::Idrefs => self.idrefs.push(id),
            _ => {}
        }
        Ok(())
    }

    /// Closes the innermost open element.
    pub fn end_element(&mut self) -> Result<()> {
        self.flush_text()?;
        if self.stack.len() <= 1 {
            return Err(misuse("end_element without matching start_element"));
        }
        let id = self.stack.pop().unwrap_or(0);
        let end = self.nodes.len() as u32;
        if let Some(element) = self.nodes.get_mut(id as usize) {
            element.end = end;
        }
        self.accepting_attributes = false;
        Ok(())
    }

    /// Appends character data.
    pub fn text(&mut self, text: &str) {
        self.accepting_attributes = false;
        self.values.extend(text);
    }

    /// The same for text that nobody else needs.
    pub(crate) fn owned_text(&mut self, text: String) {
        self.accepting_attributes = false;
        self.values.extend_owned(text);
    }

    /// Like [`DocumentBuilder::text`], for text whose special characters
    /// serializers write as they are (XSLT 3.0 §26.2).
    pub fn unescaped_text(&mut self, text: &str) {
        let start = self.values.open_len();
        self.text(text);
        self.mark_unescaped(start..start + text.len());
    }

    /// Copies the text of a text node, with what is unescaped in it.
    pub fn copy_text(&mut self, node: &super::Node) {
        let start = self.values.open_len();
        self.text(&node.string_value_cow());
        for part in node.unescaped_parts() {
            self.mark_unescaped(start + part.start..start + part.end);
        }
    }

    fn mark_unescaped(&mut self, part: std::ops::Range<usize>) {
        match self.pending_unescaped.last_mut() {
            Some(last) if last.end == part.start => last.end = part.end,
            _ if part.is_empty() => {}
            _ => self.pending_unescaped.push(part),
        }
    }

    /// Appends a comment. It is an error if it has `--` or ends with `-`, which no document can have there.
    pub fn comment(&mut self, text: &str) -> Result<()> {
        if text.contains("--") || text.ends_with('-') {
            return Err(misuse("comments cannot have '--', or '-' at the end"));
        }
        self.flush_text()?;
        self.accepting_attributes = false;
        let id = self.next_id()?;
        let value = self.store_value(text);
        let parent = self.current_parent();
        self.nodes.push(leaf(NodeKind::Comment, parent, id, NONE, value));
        Ok(())
    }

    /// Appends a processing instruction. It is an error if the data have `?>`, which would end it.
    pub fn processing_instruction(&mut self, target: &str, data: &str) -> Result<()> {
        if data.contains("?>") {
            return Err(misuse("processing instructions cannot have '?>'"));
        }
        self.flush_text()?;
        self.accepting_attributes = false;
        let id = self.next_id()?;
        let name = self.intern(QName::local(target));
        let value = self.store_value(data);
        let parent = self.current_parent();
        self.nodes.push(leaf(NodeKind::ProcessingInstruction, parent, id, name, value));
        Ok(())
    }

    /// The handle of the node added last (not of text, which is added
    /// later).
    pub fn last_node(&self) -> NodeHandle {
        NodeHandle(self.nodes.len().saturating_sub(1) as u32)
    }

    /// Annotates an element or attribute with its type. Documents with at
    /// least one annotation are typed: their other elements and attributes
    /// are `xs:untyped` and `xs:untypedAtomic`.
    pub fn annotate(&mut self, node: NodeHandle, ty: &Arc<SchemaType>, nilled: bool) {
        let typed = self.typed.get_or_insert_with(Box::default);
        let index = *self.type_index.entry(Arc::as_ptr(ty) as usize).or_insert_with(|| {
            typed.types.push(Arc::clone(ty));
            typed.types.len() as u32 - 1
        });
        let node_index = node.0 as usize;
        if typed.annotations.len() <= node_index {
            typed.annotations.resize(node_index + 1, NONE);
        }
        typed.annotations[node_index] = index;
        if nilled {
            typed.nilled.insert(node.0);
        }
    }

    /// Records that a node is an ID with the given value. `owner` is the
    /// element it identifies: the parent of the attribute or element.
    pub fn mark_id(&mut self, node: NodeHandle, owner: NodeHandle, id: &str) {
        self.ids.entry(Arc::from(id)).or_insert(owner.0);
        if self.nodes.get(node.0 as usize).is_some_and(|n| n.kind == NodeKind::Element) {
            self.element_ids.entry(Arc::from(id)).or_insert(node.0);
        }
        self.id_attributes.insert(node.0);
    }

    /// Records that a node holds ID references.
    pub fn mark_idrefs(&mut self, node: NodeHandle) {
        if self.idrefs.last() != Some(&node.0) {
            self.idrefs.push(node.0);
        }
    }

    /// The innermost element that is open, or else the document node.
    pub fn last_element(&self) -> NodeHandle {
        NodeHandle(self.current_parent())
    }

    /// Records whether the content of the innermost element is an ID, which
    /// identifies its parent, or refers to some.
    pub(crate) fn mark_content(&mut self, ty: AttributeType) {
        let node = self.last_element();
        match ty {
            // The ID itself is what makes the owner known; the parent may
            // be in another tree.
            AttributeType::Id => {
                self.id_attributes.insert(node.0);
            }
            AttributeType::Idrefs => self.mark_idrefs(node),
            AttributeType::Untyped | AttributeType::Other => {}
        }
    }

    /// Records an unparsed entity declared in the DTD.
    /// Only the first declaration of a name counts.
    pub fn unparsed_entity(&mut self, name: &str, entity: UnparsedEntity) {
        self.unparsed_entities.entry(Box::from(name)).or_insert(entity);
    }

    /// Records the name of an entity whose references were left out (see
    /// [`Document::skipped_entities`]).
    pub fn skipped_entity(&mut self, name: &str) {
        if !self.skipped_entities.contains(name) {
            self.skipped_entities.insert(Box::from(name));
        }
    }

    /// Reserves the memory for a tree that is about as large as another one.
    pub fn expect_like(&mut self, document: &Document) {
        self.nodes.reserve(document.data.nodes.len());
        self.values.reserve(&document.data.values);
    }

    /// Makes the document element the root of the tree: the tree then has
    /// no document node (used for XSD assertions).
    pub fn parentless(&mut self) {
        self.parentless = true;
    }

    /// Creates a node that is the root of its own tree. The base URI is that
    /// of the place where it was constructed.
    ///
    /// # Errors
    ///
    /// None in practice: the tree has only this node.
    pub fn lone(node: LoneNode<'_>, base_uri: Option<&str>) -> Result<crate::Node> {
        let mut b = Self::new();
        if let Some(uri) = base_uri {
            b.set_base_uri(uri);
        }
        b.parentless = true;
        match node {
            LoneNode::Attribute(name, value) => {
                b.accepting_attributes = true;
                b.typed_attribute(name.clone(), value, AttributeType::Untyped)?;
            }
            LoneNode::Text(text) => {
                let value = b.store_value(text);
                b.nodes.push(leaf(NodeKind::Text, 0, 1, NONE, value));
            }
            LoneNode::UnescapedText(text) => {
                let value = b.store_value(text);
                b.nodes.push(leaf(NodeKind::Text, 0, 1, NONE, value));
                let all = std::iter::once(0..text.len());
                b.unescaped.insert(1, all.collect());
            }
            LoneNode::Comment(text) => b.comment(text)?,
            LoneNode::ProcessingInstruction(target, data) => b.processing_instruction(target, data)?,
            LoneNode::Namespace(prefix, uri) => {
                b.parentless = false;
                b.namespaces.push((prefix.map(Arc::from), Arc::from(uri)));
                return Ok(super::Node::namespace_node(b.finish()?, 0, 2));
            }
        }
        Ok(b.finish()?.root())
    }

    /// Creates an attribute without parent that has a type.
    ///
    /// # Errors
    ///
    /// None in practice, as for [`DocumentBuilder::lone`].
    pub fn lone_typed(name: &QName, value: &str, ty: &Arc<SchemaType>, base_uri: Option<&str>) -> Result<crate::Node> {
        let mut b = Self::new();
        if let Some(uri) = base_uri {
            b.set_base_uri(uri);
        }
        b.parentless = true;
        b.accepting_attributes = true;
        b.typed_attribute(name.clone(), value, AttributeType::Untyped)?;
        let node = b.last_node();
        b.annotate(node, ty, false);
        Ok(b.finish()?.root())
    }

    /// Goes on with a tree whose top, an element or a document, has no content
    /// yet.
    pub(crate) fn resume(tree: &DocumentData) -> Self {
        let mut b = Self::new();
        b.nodes.clone_from(&tree.nodes);
        for name in &tree.names {
            b.intern(name.clone());
        }
        b.values.clone_from(&tree.values);
        b.namespaces.clone_from(&tree.namespaces);
        b.entity_bases.clone_from(&tree.entity_bases);
        b.lines.clone_from(&tree.lines);
        b.ids.clone_from(&tree.ids);
        b.element_ids.clone_from(&tree.element_ids);
        b.idrefs.clone_from(&tree.idrefs);
        b.id_attributes.clone_from(&tree.id_attributes);
        b.unparsed_entities.clone_from(&tree.unparsed_entities);
        if let Some(typed) = &tree.typed {
            let types = typed.types.iter().zip(0..);
            b.type_index = types.map(|(ty, index)| (Arc::as_ptr(ty) as usize, index)).collect();
            b.typed = Some(typed.clone());
        }
        b.parentless = tree.parentless;
        if tree.parentless {
            b.stack.push(1);
        }
        b
    }

    /// How much there is in the tree.
    pub(crate) fn len(&self) -> usize {
        self.nodes.len()
    }

    /// The bytes of the text node that is being written.
    pub(crate) fn text_len(&self) -> usize {
        self.values.open_len()
    }

    /// The first element in the document, and whether there is nothing but
    /// white space as text before it.
    pub(crate) fn first_element(&self) -> Option<(&QName, bool)> {
        let mut blank = true;
        for node in self.nodes.iter().skip(1) {
            match node.kind {
                NodeKind::Element => return Some((self.names.get(node.name as usize)?, blank)),
                NodeKind::Text => {
                    let text = self.values.get(node.value);
                    blank &= text.is_none_or(|t| t.chars().all(crate::chars::is_xml_whitespace));
                }
                _ => {}
            }
        }
        None
    }

    /// A builder for the same document without any nodes.
    pub(crate) fn emptied(&self) -> Self {
        let mut empty = Self::new();
        empty.base_uri.clone_from(&self.base_uri);
        empty.document_uri.clone_from(&self.document_uri);
        empty
    }

    /// Takes the tree out, with the open elements ended, and goes on with one
    /// that has nothing but these, without content. Their handles are returned.
    /// The last value says whether the innermost one had content.
    pub(crate) fn detach(&mut self) -> Result<(Document, Vec<NodeHandle>, bool)> {
        self.flush_text()?;
        let mut rest = self.emptied();
        let mut handles = Vec::new();
        let mut has_content = self.nodes.len() > 1;
        for id in self.stack.iter().skip(1).map(|id| *id as usize) {
            let Some(element) = self.nodes.get(id) else { continue };
            let name = self.names.get(element.name as usize).cloned();
            let (start, count) = (element.ns_start as usize, element.ns_count as usize);
            let namespaces: Vec<(Option<&str>, &str)> =
                self.namespaces.iter().skip(start).take(count).map(|(p, u)| (p.as_deref(), &**u)).collect();
            rest.start_element(name.ok_or_else(|| misuse("an element without name"))?, &namespaces)?;
            handles.push(rest.last_node());
            let attributes = element.attr_count as usize;
            for attribute in self.nodes.iter().skip(id + 1).take(attributes) {
                let name = self.names.get(attribute.name as usize).cloned();
                let value = self.values.get(attribute.value);
                if let (Some(name), Some(value)) = (name, value) {
                    rest.attribute(name, value)?;
                }
            }
            has_content = self.nodes.len() > id + 1 + attributes;
        }
        rest.accepting_attributes = false;
        let mut whole = std::mem::replace(self, rest);
        while whole.stack.len() > 1 {
            whole.end_element()?;
        }
        Ok((whole.finish()?, handles, has_content))
    }

    /// Finishes the tree.
    pub fn finish(self) -> Result<Document> {
        self.finish_data().map(Document::from_data)
    }

    pub(crate) fn finish_data(mut self) -> Result<DocumentData> {
        self.flush_text()?;
        if self.stack.len() != 1 {
            return Err(misuse("unclosed elements remain"));
        }
        let end = self.nodes.len() as u32;
        if let Some(root) = self.nodes.first_mut() {
            root.end = end;
        }
        Ok(self.into_data())
    }

    pub(crate) fn into_data(mut self) -> DocumentData {
        let end = self.nodes.len() as u32;
        super::texts::shrink(&mut self.nodes);
        self.values.shrink();
        // Elements are recognized as ID references when they end.
        self.idrefs.sort_unstable();
        self.entity_bases.sort_by_key(|(node, _)| *node);
        let base_uri = self.base_uri.or_else(|| self.document_uri.clone());
        DocumentData {
            id: next_document_id(),
            nodes: self.nodes,
            names: self.names,
            values: self.values,
            namespaces: self.namespaces,
            prefix_names: std::sync::OnceLock::new(),
            by_name: std::sync::OnceLock::new(),
            document_uri: self.document_uri,
            base_uri,
            entity_bases: self.entity_bases,
            lines: self.lines,
            ids: self.ids,
            element_ids: self.element_ids,
            idrefs: self.idrefs,
            id_attributes: self.id_attributes,
            typed: self.typed,
            parentless: self.parentless && end > 1,
            unparsed_entities: self.unparsed_entities,
            skipped_entities: self.skipped_entities,
            unescaped: self.unescaped,
            part: None,
        }
    }
}

fn leaf(kind: NodeKind, parent: u32, id: u32, name: u32, value: u32) -> NodeData {
    NodeData { kind, parent, end: id + 1, name, value, attr_count: 0, ns_start: 0, ns_count: 0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::Axis;

    /// `<a x="1"><b>one</b><c/>tail<b>two</b></a>`
    fn sample() -> Document {
        let mut b = DocumentBuilder::new();
        b.start_element(QName::local("a"), &[(Some("p"), "urn:p")]).unwrap();
        b.attribute(QName::local("x"), "1").unwrap();
        b.start_element(QName::local("b"), &[]).unwrap();
        b.text("one");
        b.end_element().unwrap();
        b.start_element(QName::local("c"), &[]).unwrap();
        b.end_element().unwrap();
        b.text("ta");
        b.text("il");
        b.start_element(QName::local("b"), &[]).unwrap();
        b.text("two");
        b.end_element().unwrap();
        b.end_element().unwrap();
        b.finish().unwrap()
    }

    fn names(nodes: impl Iterator<Item = crate::Node>) -> Vec<String> {
        nodes
            .map(|n| match n.name() {
                Some(q) => q.local_name().to_owned(),
                None => format!("#{}", n.kind().name()),
            })
            .collect()
    }

    #[test]
    fn structure() {
        let doc = sample();
        let root = doc.root();
        let a = root.children().next().unwrap();
        assert_eq!(a.string_value(), "onetailtwo");
        assert_eq!(names(a.children()), ["b", "c", "#text", "b"]);
        assert_eq!(names(a.attributes()), ["x"]);
        assert_eq!(a.attribute(None, "x").unwrap().string_value(), "1");
        assert_eq!(names(root.axis(Axis::Descendant)), ["a", "b", "#text", "c", "#text", "b", "#text"]);
        assert_eq!(a.lookup_namespace(Some("p")).as_deref(), Some("urn:p"));
    }

    #[test]
    fn reverse_axes() {
        let doc = sample();
        let a = doc.root().children().next().unwrap();
        let last_b = a.children().last().unwrap();
        assert_eq!(names(last_b.axis(Axis::PrecedingSibling)), ["#text", "c", "b"]);
        assert_eq!(names(last_b.axis(Axis::Preceding)), ["#text", "c", "#text", "b"]);
        assert_eq!(names(last_b.axis(Axis::Ancestor)), ["a", "#document-node"]);
        let text = last_b.children().next().unwrap();
        assert_eq!(names(text.axis(Axis::AncestorOrSelf)), ["#text", "b", "a", "#document-node"]);
    }

    #[test]
    fn attribute_axes() {
        let doc = sample();
        let a = doc.root().children().next().unwrap();
        let x = a.attributes().next().unwrap();
        assert_eq!(x.parent().unwrap(), a);
        assert_eq!(x.axis(Axis::FollowingSibling).count(), 0);
        assert_eq!(names(x.axis(Axis::Following)), ["b", "#text", "c", "#text", "b", "#text"]);
        assert_eq!(x.axis(Axis::Preceding).count(), 0);
        assert_eq!(x.axis(Axis::Child).count(), 0);
    }

    #[test]
    fn identity_and_order() {
        let doc = sample();
        let all: Vec<_> = doc.root().axis(Axis::DescendantOrSelf).collect();
        for pair in all.windows(2) {
            assert!(pair[0] < pair[1]);
        }
        let other = sample();
        assert_ne!(doc.root(), other.root());
        assert!(doc.root() < other.root());
        assert!(doc.root().is_ancestor_of(&all[2]));
    }

    #[test]
    fn misuse_is_an_error() {
        for (comment, is_wrong) in [("a--b", true), ("a-", true), ("-a-b", false)] {
            assert_eq!(DocumentBuilder::new().comment(comment).is_err(), is_wrong, "{comment}");
        }
        assert!(DocumentBuilder::new().processing_instruction("a", "b?>").is_err());
        let mut b = DocumentBuilder::new();
        assert!(b.attribute(QName::local("x"), "1").is_err());
        assert!(b.end_element().is_err());
        b.start_element(QName::local("a"), &[]).unwrap();
        assert!(b.finish().is_err());
    }
}
