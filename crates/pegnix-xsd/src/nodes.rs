//! Validation of single nodes, as XSLT (§25.4) and XQuery (§3.21) have it.

use std::sync::Arc;

use pegnix_xdm::node::construct::{CopyMode, Rules, Tree, annotated_element, copy_alone, copy_to_document};
use pegnix_xdm::{Error, Node, NodeKind, Result, SchemaType, WorkBudget, namespaces};

use crate::validate::validate_within;
use crate::{RootMode, Schema, ValidationOptions};

/// How a node is validated.
#[derive(Clone, Debug)]
pub enum NodeValidation {
    /// Its element must have a declaration.
    Strict,
    /// Elements without declaration are valid.
    Lax,
    /// Its element has this type.
    Type(Arc<SchemaType>),
}

/// The codes of a language for nodes that are not valid.
#[derive(Clone, Copy, Debug)]
pub struct ValidationCodes {
    /// The content does not fit the declaration or type.
    pub invalid: &'static str,
    /// There is no declaration of the element.
    pub undeclared: &'static str,
    /// Whether `xsi:type` makes up for the declaration.
    pub typed_root: bool,
    /// A document does not have exactly one element, or has text.
    pub document: &'static str,
    /// The IDs in a document are not unique, or references to them lead
    /// nowhere.
    pub ids: &'static str,
}

impl Schema {
    /// A validated copy of a document or element. The base URIs stay, and
    /// `rules` are those of the language for new nodes.
    ///
    /// # Errors
    ///
    /// The errors in `codes`, and exceeded limits.
    pub fn validate_node(
        &self,
        node: &Node,
        how: &NodeValidation,
        codes: &ValidationCodes,
        rules: &'static Rules,
        budget: &WorkBudget,
    ) -> Result<Node> {
        let (root, root_type) = match how {
            NodeValidation::Strict => (RootMode::Strict, None),
            NodeValidation::Lax => (RootMode::Lax, None),
            NodeValidation::Type(ty) => (RootMode::Strict, Some(ty.name.clone())),
        };
        let is_document = node.kind() == NodeKind::Document;
        if let NodeValidation::Type(ty) = how {
            let is = |name: &str| ty.name.as_ref().is_some_and(|n| n.is(Some(namespaces::XS), name));
            if is("untypedAtomic") && !is_document {
                if node.children().any(|c| c.kind() == NodeKind::Element) {
                    return Err(Error::new(codes.invalid, "an element of the type xs:untypedAtomic has no children"));
                }
                return annotated_element(node, ty);
            }
            if is("untyped") {
                let mode = CopyMode { strip: true, ..CopyMode::default() };
                return copy_alone(node, &mode, node.base_uri().as_deref(), budget);
            }
        }
        let document = if is_document {
            let mut elements = 0;
            for child in node.children() {
                match child.kind() {
                    NodeKind::Element => elements += 1,
                    NodeKind::Text => {
                        let message = "a document with text outside of its element is not valid";
                        return Err(Error::new(codes.document, message));
                    }
                    _ => {}
                }
            }
            if elements != 1 {
                let message = format!("a document with {elements} elements is not valid");
                return Err(Error::new(codes.document, message));
            }
            node.document().clone()
        } else {
            copy_to_document(node)?
        };
        let element = document.root().children().find(|n| n.kind() == NodeKind::Element);
        let name = element.as_ref().and_then(Node::name);
        if root == RootMode::Strict && root_type.is_none() {
            let declared = name.is_some_and(|n| self.components().element_declaration(n).is_some());
            let names_type = element.as_ref().is_some_and(|e| e.attribute(Some(namespaces::XSI), "type").is_some());
            if !declared && !(names_type && codes.typed_root) {
                let name = name.map(|n| n.lexical()).unwrap_or_default();
                return Err(Error::new(codes.undeclared, format!("there is no declaration of the element {name}")));
            }
        }
        let options = ValidationOptions {
            root,
            root_type: root_type.flatten(),
            check_ids: is_document,
            xml_ids: true,
            max_violations: 1,
            ..ValidationOptions::default()
        };
        let result = validate_within(&self.components, &document, &options, budget)?;
        if let Some(violation) = result.violations().first() {
            let code = if violation.rule.starts_with("cvc-id.") { codes.ids } else { codes.invalid };
            return Err(Error::new(code, violation.to_string()));
        }
        let valid = result.into_document()?.root();
        if is_document {
            return Ok(valid);
        }
        let Some(element) = valid.children().find(|n| n.kind() == NodeKind::Element) else { return Ok(valid) };
        let mut tree = Tree::new(node.base_uri().as_deref(), false, rules);
        tree.copy(&element, &CopyMode::default(), budget)?;
        tree.finish()
    }
}
