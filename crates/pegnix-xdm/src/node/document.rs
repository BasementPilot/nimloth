//! The [`Document`] arena.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::Node;
use crate::qname::QName;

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
    pub values: Vec<Box<str>>,
    pub namespaces: Vec<NamespaceDecl>,
    pub document_uri: Option<Arc<str>>,
    pub base_uri: Option<Arc<str>>,
    /// ID values and the elements that own them (first occurrence wins).
    pub ids: std::collections::HashMap<Arc<str>, u32>,
    /// Attribute nodes of type IDREF or IDREFS.
    pub idrefs: Vec<u32>,
    /// ID attribute nodes.
    pub id_attributes: std::collections::HashSet<u32>,
}

/// Monotonic source of document identities. Document order between nodes
/// of different trees is implementation-dependent but must be stable; we
/// order trees by creation.
static NEXT_DOCUMENT_ID: AtomicU64 = AtomicU64::new(1);

pub(crate) fn next_document_id() -> u64 {
    NEXT_DOCUMENT_ID.fetch_add(1, Ordering::Relaxed)
}

/// An immutable tree of nodes. Cloning is cheap (reference counted).
#[derive(Clone)]
pub struct Document {
    pub(crate) data: Arc<DocumentData>,
}

impl Document {
    pub(crate) fn from_data(data: DocumentData) -> Self {
        Self { data: Arc::new(data) }
    }

    /// The root node of the tree (a document node for parsed documents).
    pub fn root(&self) -> Node {
        Node::new(self.clone(), 0)
    }

    /// The element with the ID `id` (from an `xml:id` attribute or an
    /// attribute declared as `ID` in the DTD), if any.
    pub fn element_with_id(&self, id: &str) -> Option<Node> {
        self.data.ids.get(id).map(|i| Node::new(self.clone(), *i))
    }

    /// The attributes of type IDREF or IDREFS, in document order.
    pub fn idref_attributes(&self) -> Vec<Node> {
        self.data.idrefs.iter().map(|i| Node::new(self.clone(), *i)).collect()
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

    /// Whether two handles refer to the same tree.
    pub fn ptr_eq(&self, other: &Document) -> bool {
        Arc::ptr_eq(&self.data, &other.data)
    }
}

impl fmt::Debug for Document {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Document").field("id", &self.data.id).field("nodes", &self.data.nodes.len()).finish()
    }
}
