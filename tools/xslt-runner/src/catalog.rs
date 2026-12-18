//! Reading the files of the suite.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use nimloth::{Axis, Document, FileResolver, Node, NodeKind, ParseOptions, QName, ResourceResolver, Result};

/// The namespace of the catalog.
pub const NS: &str = "http://www.w3.org/2012/10/xslt-test-catalog";

/// Child elements of `node` in the catalog namespace named `local`.
pub fn children<'a>(node: &'a Node, local: &'a str) -> impl Iterator<Item = Node> + 'a {
    elements(node).filter(move |c| c.name().is_some_and(|n| n.local_name() == local))
}

/// The child elements in the catalog namespace.
pub fn elements(node: &Node) -> impl Iterator<Item = Node> {
    node.children().filter(|c| c.kind() == NodeKind::Element && c.name().is_some_and(|n| n.namespace() == Some(NS)))
}

/// The first child element named `local`.
pub fn child(node: &Node, local: &str) -> Option<Node> {
    children(node, local).next()
}

/// An attribute value.
pub fn attr(node: &Node, name: &str) -> Option<String> {
    node.attribute(None, name).map(|a| a.string_value())
}

/// An attribute value, if it is the given one.
pub fn is(node: &Node, name: &str, value: &str) -> bool {
    attr(node, name).is_some_and(|v| v == value)
}

/// The local name of an element.
pub fn local_name(node: &Node) -> String {
    node.name().map(|n| n.local_name().to_owned()).unwrap_or_default()
}

/// The namespaces in scope of an element, by prefix.
pub fn namespaces(node: &Node) -> Vec<(String, String)> {
    node.axis(Axis::Namespace)
        .map(|n| (n.name().map(|n| n.local_name().to_owned()).unwrap_or_default(), n.string_value()))
        .collect()
}

/// Expands a QName with the namespaces in scope of an element. Names
/// without prefix are in no namespace.
pub fn qname(node: &Node, text: &str) -> QName {
    let text = text.trim();
    if let Some((uri, local)) = text.strip_prefix("Q{").and_then(|rest| rest.split_once('}')) {
        return QName::new(Some(uri).filter(|u| !u.is_empty()), local);
    }
    match text.split_once(':') {
        Some((prefix, local)) => {
            let uri = namespaces(node).into_iter().find(|(p, _)| p == prefix).map(|(_, uri)| uri);
            QName::with_prefix(Some(prefix), uri.as_deref(), local)
        }
        None => QName::local(text),
    }
}

/// A loaded file together with its directory (for relative paths).
pub struct Loaded {
    pub element: Node,
    pub directory: PathBuf,
}

/// Loads an XML catalog file.
pub fn load(path: &Path) -> std::result::Result<Loaded, String> {
    let doc = read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let element = doc.root().children().find(|c| c.kind() == NodeKind::Element);
    let element = element.ok_or_else(|| format!("{}: no document element", path.display()))?;
    let directory = path.parent().map(Path::to_path_buf).unwrap_or_default();
    Ok(Loaded { element, directory })
}

/// Reads files of the suite. Some of its documents name DTDs that are not
/// part of it; these stay unread.
struct Suite(FileResolver);

impl ResourceResolver for Suite {
    fn load(&self, uri: &str, public_id: Option<&str>) -> Result<Option<Vec<u8>>> {
        Ok(self.0.load(uri, public_id).unwrap_or_default())
    }
}

static RESOLVER: OnceLock<Arc<dyn ResourceResolver>> = OnceLock::new();

/// Allows entities in files below the suite's directory.
pub fn allow(suite: &Path) -> Result<()> {
    let _ = RESOLVER.set(Arc::new(Suite(FileResolver::new(suite)?)));
    Ok(())
}

/// The resolver, once [`allow`] was called.
pub fn resolver() -> Option<Arc<dyn ResourceResolver>> {
    RESOLVER.get().cloned()
}

/// Reads a document of the suite.
pub fn read(path: &Path) -> Result<Document> {
    Document::from_file_with(
        path,
        &ParseOptions { resolver: resolver(), line_numbers: true, ..ParseOptions::default() },
    )
}

/// The `file:` URI of a path, which may not exist.
pub fn file_uri(path: &Path) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let text = absolute.to_string_lossy().replace(char::from(92), "/");
    let mut out = String::from("file://");
    if !text.starts_with('/') {
        out.push('/');
    }
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~:!$&'()*+,;=@".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
