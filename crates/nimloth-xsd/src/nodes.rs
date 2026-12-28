//! Validation of single nodes, as XSLT (§25.4) and XQuery (§3.21) have it.

use std::sync::Arc;

use nimloth_xdm::node::construct::{CopyMode, Rules, Tree, annotated_element, copy_alone, copy_to_document};
use nimloth_xdm::{Error, Node, NodeKind, Result, SchemaType, WorkBudget, namespaces};

use crate::model::Components;
use crate::validate::{Violation, validate_within};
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

impl NodeValidation {
    /// The options that this stands for, and whether the element needs a
    /// declaration.
    pub(crate) fn options(&self, is_document: bool) -> (ValidationOptions, bool) {
        let (root, root_type) = match self {
            NodeValidation::Strict => (RootMode::Strict, None),
            NodeValidation::Lax => (RootMode::Lax, None),
            NodeValidation::Type(ty) => (RootMode::Strict, ty.name.clone()),
        };
        let strict = root == RootMode::Strict && root_type.is_none();
        let options = ValidationOptions::default()
            .root(root)
            .root_type(root_type)
            .check_ids(is_document)
            .xml_ids(true)
            .max_violations(1);
        (options, strict)
    }

    /// Whether this is the type `xs:untyped`, which says not to validate.
    pub(crate) fn is_untyped(&self) -> bool {
        self.is("untyped")
    }

    fn is(&self, name: &str) -> bool {
        match self {
            NodeValidation::Type(ty) => ty.name.as_ref().is_some_and(|n| n.is(Some(namespaces::XS), name)),
            _ => false,
        }
    }
}

impl ValidationCodes {
    /// The code for a violation.
    pub(crate) fn of(&self, violation: &Violation) -> &'static str {
        if violation.rule.starts_with("cvc-id.") { self.ids } else { self.invalid }
    }

    /// Reports an element that has to be declared and is not.
    pub(crate) fn check_declared(&self, components: &Components, element: Option<&Node>) -> Result<()> {
        let name = element.and_then(Node::name);
        let declared = name.is_some_and(|n| components.element_declarations.contains_key(n));
        let names_type = element.is_some_and(|e| e.attribute(Some(namespaces::XSI), "type").is_some());
        if declared || (names_type && self.typed_root) {
            return Ok(());
        }
        let name = name.map(|n| n.lexical()).unwrap_or_default();
        Err(Error::new(self.undeclared, format!("there is no declaration of the element {name}")))
    }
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
        let is_document = node.kind() == NodeKind::Document;
        if let NodeValidation::Type(ty) = how {
            if how.is("untypedAtomic") && !is_document {
                if node.children().any(|c| c.kind() == NodeKind::Element) {
                    return Err(Error::new(codes.invalid, "an element of the type xs:untypedAtomic has no children"));
                }
                return annotated_element(node, ty);
            }
        }
        if how.is_untyped() {
            let mode = CopyMode { strip: true, ..CopyMode::default() };
            return copy_alone(node, &mode, None, budget);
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
        let (mut options, strict) = how.options(is_document);
        options.types_skipped = rules.types_skipped;
        if strict {
            let element = document.root().children().find(|n| n.kind() == NodeKind::Element);
            codes.check_declared(&self.components, element.as_ref())?;
        }
        let result = validate_within(&self.components, &document, &options, budget)?;
        if let Some(violation) = result.violations().first() {
            return Err(Error::new(codes.of(violation), violation.to_string()));
        }
        let valid = result.into_document()?.root();
        if is_document {
            return Ok(valid);
        }
        let Some(element) = valid.children().find(|n| n.kind() == NodeKind::Element) else { return Ok(valid) };
        let mut tree = Tree::new(node.outer_base_uri_within(budget)?.as_deref(), false, rules);
        tree.copy(&element, &CopyMode::default(), budget)?;
        tree.finish()
    }
}
