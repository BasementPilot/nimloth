//! Reading the QT3 catalog and test-set files.

use std::path::{Path, PathBuf};

use nimloth::{Document, Node, NodeKind};

/// The QT3 catalog namespace.
pub const QT3_NS: &str = "http://www.w3.org/2010/09/qt-fots-catalog";

/// Child elements of `node` in the catalog namespace named `local`.
pub fn children<'a>(node: &'a Node, local: &'a str) -> impl Iterator<Item = Node> + 'a {
    node.children()
        .filter(move |c| c.kind() == NodeKind::Element && c.name().is_some_and(|n| n.is(Some(QT3_NS), local)))
}

/// The first child element named `local`.
pub fn child(node: &Node, local: &str) -> Option<Node> {
    children(node, local).next()
}

/// An attribute value.
pub fn attr(node: &Node, name: &str) -> Option<String> {
    node.attribute(None, name).map(|a| a.string_value())
}

/// The document element of a parsed catalog file.
pub fn document_element(doc: &Document) -> Option<Node> {
    doc.root().children().find(|c| c.kind() == NodeKind::Element)
}

/// A loaded file together with its directory (for relative paths).
pub struct Loaded {
    pub element: Node,
    pub directory: PathBuf,
}

/// Loads an XML catalog file.
pub fn load(path: &Path) -> Result<Loaded, String> {
    let doc = crate::entities::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let element = document_element(&doc).ok_or_else(|| format!("{}: no document element", path.display()))?;
    let directory = path.parent().map(Path::to_path_buf).unwrap_or_default();
    Ok(Loaded { element, directory })
}
