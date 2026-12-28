//! The [`Document`] arena.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::{Node, NodeHandle};
use crate::qname::QName;
use crate::schema::SchemaType;

/// The seven XDM node kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NodeKind {
    /// A document node.
    Document,
    /// An element node.
    Element,
    /// An attribute node.
    Attribute,
    /// A text node.
    Text,
    /// A comment node.
    Comment,
    /// A processing-instruction node.
    ProcessingInstruction,
    /// A namespace node.
    Namespace,
}

impl NodeKind {
    /// The name used by `fn:node-kind`-style diagnostics and kind tests.
    pub fn name(self) -> &'static str {
        match self {
            NodeKind::Document => "document-node",
            NodeKind::Element => "element",
            NodeKind::Attribute => "attribute",
            NodeKind::Text => "text",
            NodeKind::Comment => "comment",
            NodeKind::ProcessingInstruction => "processing-instruction",
            NodeKind::Namespace => "namespace-node",
        }
    }
}

pub(crate) const NONE: u32 = u32::MAX;

#[derive(Clone, Debug)]
pub(crate) struct NodeData {
    pub kind: NodeKind,
    pub parent: u32,
    /// Exclusive end of the subtree (index of the next node that is not a
    /// descendant or attribute of this node).
    pub end: u32,
    pub name: u32,
    pub value: u32,
    pub attr_count: u32,
    pub ns_start: u32,
    pub ns_count: u32,
}

/// A namespace declaration: prefix (`None` for the default namespace) and
/// URI (empty for an undeclaration such as `xmlns=""`).
pub(crate) type NamespaceDecl = (Option<Arc<str>>, Arc<str>);

pub(crate) struct DocumentData {
    pub id: u64,
    pub nodes: Vec<NodeData>,
    pub names: Vec<QName>,
    pub values: super::texts::Texts,
    pub namespaces: Vec<NamespaceDecl>,
    /// The names of namespace nodes: that of `xml`, and the prefixes of the
    /// declarations. Only made when somebody looks at such nodes.
    pub prefix_names: std::sync::OnceLock<Vec<Option<QName>>>,
    /// Elements and attributes by name. Only made when somebody looks for a name in many nodes.
    pub by_name: std::sync::OnceLock<ByName>,
    pub document_uri: Option<Arc<str>>,
    pub base_uri: Option<Arc<str>>,
    /// Elements and processing instructions at the top level of external
    /// entities, with the URIs of these; sorted by node.
    pub entity_bases: Vec<(u32, Arc<str>)>,
    /// The lines of elements in the text that was parsed, if they were
    /// recorded; sorted by node.
    pub lines: Vec<(u32, u32)>,
    /// ID values and the elements that own them (first occurrence wins).
    pub ids: std::collections::HashMap<Arc<str>, u32>,
    /// The first element whose own content is the ID.
    pub element_ids: std::collections::HashMap<Arc<str>, u32>,
    /// Attribute nodes of type IDREF or IDREFS.
    pub idrefs: Vec<u32>,
    /// ID attribute nodes, and elements whose typed value is an ID.
    pub id_attributes: std::collections::HashSet<u32>,
    /// Type annotations, for documents that were validated.
    pub typed: Option<Box<TypedTree>>,
    /// Whether node 1 is the root of the tree: the document node that
    /// holds it is then not part of the data model instance.
    pub parentless: bool,
    /// Names of the unparsed entities declared in the DTD.
    pub unparsed_entities: std::collections::BTreeMap<Box<str>, super::UnparsedEntity>,
    /// Names of the entities whose references were left out.
    pub skipped_entities: std::collections::BTreeSet<Box<str>>,
    /// The parts of text nodes that serializers do not escape.
    pub unescaped: std::collections::HashMap<u32, Box<[std::ops::Range<usize>]>>,
    /// What a part of a document has that is read piece by piece.
    pub part: Option<Box<super::stream::Part>>,
}

/// The elements and the attributes with each name, in document order.
#[derive(Debug, Default)]
pub(crate) struct ByName {
    places: std::collections::HashMap<QName, usize>,
    nodes: Vec<[Vec<u32>; 2]>,
}

impl ByName {
    fn new(data: &DocumentData) -> ByName {
        // Names that differ only in the prefix are the same here.
        let mut places: std::collections::HashMap<QName, usize> = std::collections::HashMap::new();
        let mut of_name = Vec::with_capacity(data.names.len());
        for name in &data.names {
            let next = places.len();
            of_name.push(*places.entry(name.clone()).or_insert(next));
        }
        let mut nodes: Vec<[Vec<u32>; 2]> = vec![Default::default(); places.len()];
        for (id, node) in (0_u32..).zip(&data.nodes) {
            let kind = match node.kind {
                NodeKind::Element => 0,
                NodeKind::Attribute => 1,
                _ => continue,
            };
            if let Some(lists) = of_name.get(node.name as usize).and_then(|place| nodes.get_mut(*place)) {
                lists[kind].push(id);
            }
        }
        ByName { places, nodes }
    }
}

/// A part of a list in [`ByName`].
#[derive(Clone, Copy)]
pub(crate) struct Listed {
    place: usize,
    attributes: bool,
    next: usize,
    end: usize,
}

impl Listed {
    pub fn next(&mut self, data: &DocumentData) -> Option<u32> {
        if self.next >= self.end {
            return None;
        }
        let list = data.by_name.get()?.nodes.get(self.place)?;
        let id = list[usize::from(self.attributes)].get(self.next).copied();
        self.next += 1;
        id
    }
}

impl DocumentData {
    /// The elements or attributes with a name whose numbers are in a range.
    pub fn named(&self, name: &QName, attributes: bool, range: std::ops::Range<u32>) -> Option<Listed> {
        let index = self.by_name.get_or_init(|| ByName::new(self));
        let place = *index.places.get(name)?;
        let all = &index.nodes.get(place)?[usize::from(attributes)];
        let next = all.partition_point(|id| *id < range.start);
        let end = all.partition_point(|id| *id < range.end);
        Some(Listed { place, attributes, next, end })
    }

    /// The name of a namespace node: 0 is that of `xml`, others are those of
    /// the declarations.
    pub fn prefix_name(&self, index: usize) -> Option<&QName> {
        let names = self.prefix_names.get_or_init(|| {
            // Equal prefixes share their name.
            let mut known: std::collections::HashMap<&str, QName> = std::collections::HashMap::new();
            let mut names = vec![Some(QName::local("xml"))];
            for (prefix, _) in &self.namespaces {
                names.push(prefix.as_deref().map(|p| known.entry(p).or_insert_with(|| QName::local(p)).clone()));
            }
            names
        });
        names.get(index)?.as_ref()
    }
}

/// The type annotations of a validated document.
#[derive(Clone, Default)]
pub(crate) struct TypedTree {
    pub types: Vec<Arc<SchemaType>>,
    /// Annotation of each element and attribute (index into `types`).
    pub annotations: Vec<u32>,
    pub nilled: std::collections::HashSet<u32>,
}

/// Monotonic source of document identities. Document order between nodes
/// of different trees is implementation-dependent but must be stable; we
/// order trees by creation.
static NEXT_DOCUMENT_ID: AtomicU64 = AtomicU64::new(1);

pub(crate) fn next_document_id() -> u64 {
    NEXT_DOCUMENT_ID.fetch_add(1, Ordering::Relaxed)
}

/// How many nodes a document can have that is read piece by piece.
pub(crate) const STREAMED_NODES: u64 = 1 << 36;

/// The first of the identities for the parts of a streamed document.
pub(crate) fn next_streamed_id() -> u64 {
    NEXT_DOCUMENT_ID.fetch_add(STREAMED_NODES, Ordering::Relaxed)
}

/// An immutable tree of nodes. Cloning is cheap (reference counted).
///
/// Threads that use the same tree should each start from [`Document::detached`]: every handle of a node counts.
#[derive(Clone)]
pub struct Document {
    pub(crate) data: Shared,
}

/// The data of a tree behind two counters (ADR 0038). Handles of nodes only change the outer one, so
/// that evaluations with an outer one each do not write to the same memory.
#[derive(Clone)]
pub(crate) struct Shared(Arc<Counted>);

/// Aligned, so that no two counters are in the same cache line, or in two that are loaded together.
#[repr(align(128))]
struct Counted(Arc<DocumentData>);

impl Shared {
    fn new(data: Arc<DocumentData>) -> Self {
        Self(Arc::new(Counted(data)))
    }

    /// The number of handles with this counter.
    pub fn holders(&self) -> usize {
        Arc::strong_count(&self.0)
    }
}

impl std::ops::Deref for Shared {
    type Target = DocumentData;

    #[inline]
    fn deref(&self) -> &DocumentData {
        &self.0.0
    }
}

/// Tells whether a [`Document`] still exists, without keeping it.
#[derive(Clone)]
pub struct WeakDocument {
    data: std::sync::Weak<DocumentData>,
    handles: std::sync::Weak<Counted>,
}

impl fmt::Debug for WeakDocument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WeakDocument").field("is_alive", &self.is_alive()).finish()
    }
}

impl WeakDocument {
    /// Whether somebody has the document.
    pub fn is_alive(&self) -> bool {
        self.data.strong_count() > 0
    }

    /// The number of its handles, see [`Document::handles`].
    pub fn handles(&self) -> usize {
        self.handles.strong_count()
    }
}

impl Document {
    /// A number that no other document of the process has.
    pub fn id(&self) -> u64 {
        self.data.id
    }

    /// A reference that does not keep the document.
    pub fn downgrade(&self) -> WeakDocument {
        WeakDocument { data: Arc::downgrade(&self.data.0.0), handles: Arc::downgrade(&self.data.0) }
    }

    /// How many documents and nodes there are that refer to this tree and share a counter, see
    /// [`Document::detached`]. A sequence that several have counts once.
    pub fn handles(&self) -> usize {
        self.data.holders()
    }

    /// Another tree with the same nodes and properties. A part of a document that is being read stays as it is.
    pub(crate) fn duplicate(&self) -> Self {
        let data = &*self.data;
        if data.part.is_some() {
            return self.clone();
        }
        Self::from_data(DocumentData {
            id: next_document_id(),
            nodes: data.nodes.clone(),
            names: data.names.clone(),
            values: data.values.clone(),
            namespaces: data.namespaces.clone(),
            prefix_names: std::sync::OnceLock::new(),
            by_name: std::sync::OnceLock::new(),
            document_uri: data.document_uri.clone(),
            base_uri: data.base_uri.clone(),
            entity_bases: data.entity_bases.clone(),
            lines: data.lines.clone(),
            ids: data.ids.clone(),
            element_ids: data.element_ids.clone(),
            idrefs: data.idrefs.clone(),
            id_attributes: data.id_attributes.clone(),
            typed: data.typed.clone(),
            parentless: data.parentless,
            unparsed_entities: data.unparsed_entities.clone(),
            skipped_entities: data.skipped_entities.clone(),
            unescaped: data.unescaped.clone(),
            part: None,
        })
    }

    pub(crate) fn from_data(data: DocumentData) -> Self {
        Self { data: Shared::new(Arc::new(data)) }
    }

    /// The same tree with a counter of its own for the handles of its nodes. Evaluations start with
    /// it, so that threads with the same document do not wait for each other.
    ///
    /// Parts of a document that is being read stay as they are: there, the number of handles decides
    /// what is kept.
    #[must_use]
    pub fn detached(self) -> Self {
        if self.data.part.is_some() {
            return self;
        }
        Self { data: Shared::new(Arc::clone(&self.data.0.0)) }
    }

    /// The root node of the tree (a document node for parsed documents).
    pub fn root(&self) -> Node {
        let mut root = self.root_of_part();
        while let Some(above) = root.document().above() {
            root = above.document().root_of_part();
        }
        root
    }

    /// The root, or the top of this part of a document that is being read.
    pub(crate) fn root_of_part(&self) -> Node {
        Node::new(self.clone(), u32::from(self.data.parentless))
    }

    /// The parent of the top of this part of a document that is being read.
    pub(crate) fn above(&self) -> Option<&Node> {
        self.data.part.as_ref()?.above.as_ref()
    }

    /// The node for a handle of the builder that built this document.
    pub fn node(&self, handle: NodeHandle) -> Option<Node> {
        ((handle.0 as usize) < self.data.nodes.len()).then(|| Node::new(self.clone(), handle.0))
    }

    /// The element that the ID `id` identifies: the parent of an `xml:id`
    /// attribute, of an attribute declared as `ID` in the DTD, or of an
    /// attribute or element with the schema type `xs:ID`.
    pub fn element_with_id(&self, id: &str) -> Option<Node> {
        // An element without parent can only be found by its content.
        let owner = self.data.ids.get(id).filter(|owner| self.data.element_ids.get(id) != Some(*owner))?;
        Some(Node::new(self.clone(), *owner))
    }

    /// The first element whose own typed value is the ID `id` (only in
    /// validated documents). `fn:id` finds it as well.
    pub fn element_with_id_content(&self, id: &str) -> Option<Node> {
        self.data.element_ids.get(id).map(|i| Node::new(self.clone(), *i))
    }

    /// The nodes of type IDREF or IDREFS, in document order.
    pub fn idref_attributes(&self) -> Vec<Node> {
        self.data.idrefs.iter().map(|i| Node::new(self.clone(), *i)).collect()
    }

    /// Whether the document was validated, so that its elements and
    /// attributes have type annotations.
    pub fn is_typed(&self) -> bool {
        self.data.typed.is_some()
    }

    /// Whether the DTD declares an unparsed entity `name`.
    pub fn has_unparsed_entity(&self, name: &str) -> bool {
        self.data.unparsed_entities.contains_key(name)
    }

    /// The names of the unparsed entities declared in the DTD.
    pub fn unparsed_entities(&self) -> impl Iterator<Item = &str> {
        self.data.unparsed_entities.keys().map(|n| &**n)
    }

    /// The unparsed entity `name` declared in the DTD.
    pub fn unparsed_entity(&self, name: &str) -> Option<&super::UnparsedEntity> {
        self.data.unparsed_entities.get(name)
    }

    /// The names of the entities that the parser did not know and left out, if
    /// it was told to do so. The document then lacks what they stand for.
    pub fn skipped_entities(&self) -> impl Iterator<Item = &str> {
        self.data.skipped_entities.iter().map(|n| &**n)
    }

    /// The document URI, if one was assigned.
    pub fn document_uri(&self) -> Option<&str> {
        self.data.document_uri.as_deref()
    }

    /// The base URI of the document, if known.
    pub fn base_uri(&self) -> Option<&str> {
        self.data.base_uri.as_deref()
    }

    /// The number of stored nodes (including attributes).
    pub fn node_count(&self) -> usize {
        self.data.nodes.len()
    }

    /// The number of stored nodes, and one more for every 64 bytes of text.
    pub fn weight(&self) -> usize {
        self.data.nodes.len() + self.data.values.total_len() / 64
    }

    /// Whether two handles refer to the same tree.
    pub fn ptr_eq(&self, other: &Document) -> bool {
        // Two parts of a streamed document are the same tree without and with its content.
        self.data.id == other.data.id
    }
}

impl fmt::Debug for Document {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Document").field("id", &self.data.id).field("nodes", &self.data.nodes.len()).finish()
    }
}
