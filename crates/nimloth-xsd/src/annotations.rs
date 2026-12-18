//! The annotations of a schema (XSD 1.1 Part 1 §3.15).

use std::collections::HashSet;

use nimloth_xdm::{Node, NodeKind, QName, Result, namespaces};

use crate::loader::{ComponentKind, Loader};
use crate::syntax::{is_schema_element, local};

/// An `xs:annotation` and what it belongs to.
#[derive(Clone, Debug)]
pub struct Annotation {
    element: Node,
    component: Option<(ComponentKind, QName)>,
    nested: bool,
}

impl Annotation {
    /// The global component whose definition has the annotation; `None` if it
    /// belongs to the schema itself, like those directly within `xs:schema`
    /// and `xs:import`.
    pub fn component(&self) -> Option<(ComponentKind, &QName)> {
        self.component.as_ref().map(|(kind, name)| (*kind, name))
    }

    /// Whether it describes a part of that component that is a component
    /// itself, such as a local element, a facet or an anonymous type.
    pub fn is_nested(&self) -> bool {
        self.nested
    }

    /// The `xs:annotation` element.
    pub fn element(&self) -> &Node {
        &self.element
    }

    /// The element of the schema document that has the annotation, such as a
    /// local `xs:element`. Its attributes from other namespaces are
    /// annotations as well.
    pub fn annotated(&self) -> Option<Node> {
        self.element.parent()
    }

    /// The `xs:documentation` elements, which can have the attributes
    /// `source` and `xml:lang`.
    pub fn documentation(&self) -> impl Iterator<Item = Node> {
        self.children("documentation")
    }

    /// The `xs:appinfo` elements, which can have the attribute `source`.
    pub fn app_info(&self) -> impl Iterator<Item = Node> {
        self.children("appinfo")
    }

    fn children(&self, name: &'static str) -> impl Iterator<Item = Node> {
        self.element.children().filter(move |c| is_schema_element(c, name))
    }
}

/// Whether the annotation of this child belongs to the component that the
/// parent defines ("annotation mapping" of §3.4.2, §3.6.2 and §3.16.2).
fn is_same_component(child: &Node) -> bool {
    matches!(
        local(child).as_str(),
        "restriction"
            | "extension"
            | "simpleContent"
            | "complexContent"
            | "openContent"
            | "attributeGroup"
            | "list"
            | "union"
    )
}

/// The annotations of all documents, first those of the schema, then those of
/// the global components in the order of their definitions.
pub(crate) fn collect(loader: &Loader<'_>) -> Result<Vec<Annotation>> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let is_annotation = |n: &Node| is_schema_element(n, "annotation");
    for document in &loader.documents {
        let root = &document.root;
        loader.budget.spend(1)?;
        // A document can be there several times, with different overrides.
        let uri = root.document().document_uri().map(str::to_owned);
        if !seen.insert(uri.unwrap_or_else(|| format!("{:?}", root.identity()))) {
            continue;
        }
        for child in root.children().filter(|c| c.kind() == NodeKind::Element) {
            loader.budget.spend(1)?;
            let mut add = |element| out.push(Annotation { element, component: None, nested: false });
            match local(&child).as_str() {
                "annotation" => add(child),
                "include" | "import" | "redefine" | "override" | "defaultOpenContent" => {
                    child.children().filter(is_annotation).for_each(add);
                }
                _ => {}
            }
        }
    }
    for (kind, name) in &loader.order {
        let Some(definition) = loader.definitions.get(&(*kind, name.clone())) else { continue };
        let mut pending = vec![(definition.node.clone(), false)];
        while let Some((node, nested)) = pending.pop() {
            loader.budget.spend(1)?;
            if is_annotation(&node) {
                out.push(Annotation { element: node, component: Some((*kind, name.clone())), nested });
                continue;
            }
            let start = pending.len();
            for child in node.children().filter(|c| c.name().is_some_and(|n| n.namespace() == Some(namespaces::XS))) {
                let nested = nested || !is_annotation(&child) && !is_same_component(&child);
                pending.push((child, nested));
            }
            pending[start..].reverse();
        }
    }
    Ok(out)
}
