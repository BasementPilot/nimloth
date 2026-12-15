//! Validation of constructed and copied nodes (§25.4).

use std::sync::Arc;

use pegnix_xdm::node::Axis;
use pegnix_xdm::schema::ValueContext;
use pegnix_xdm::{
    AtomicType, AtomicValue, Error, ErrorCategory, Node, NodeKind, QName, Result, SchemaType, WorkBudget, namespaces,
};
use pegnix_xsd::{RootMode, Schema, ValidationOptions};

use super::Runtime;
use super::tree::{CopyMode, Tree, copy_to_document};
use crate::ir::{Validate, Validation};

impl Runtime {
    /// A validated copy of a document or element. The other kinds of
    /// validation leave the node as it is.
    #[inline(never)]
    pub fn validate(&self, node: &Node, validate: &Validate) -> Result<Node> {
        let (root, root_type, invalid) = match &validate.how {
            Validation::Strip | Validation::Preserve => return Ok(node.clone()),
            Validation::Strict => (RootMode::Strict, None, "XTTE1510"),
            Validation::Lax => (RootMode::Lax, None, "XTTE1515"),
            Validation::Type(ty) => (RootMode::Strict, Some(ty.name.clone()), "XTTE1540"),
        };
        let is_document = node.kind() == NodeKind::Document;
        if let Validation::Type(ty) = &validate.how {
            let is = |name: &str| ty.name.as_ref().is_some_and(|n| n.is(Some(namespaces::XS), name));
            if is("untypedAtomic") && !is_document {
                if node.children().any(|c| c.kind() == NodeKind::Element) {
                    return Err(Error::new(invalid, "an element of the type xs:untypedAtomic has no children"));
                }
                return super::tree::annotated_element(node, ty);
            }
            if is("untyped") {
                let mode = CopyMode { strip: true, ..CopyMode::default() };
                return super::tree::copy_alone(node, &mode, node.base_uri().as_deref(), self.budget());
            }
        }
        let document = if is_document {
            let mut elements = 0;
            for child in node.children() {
                match child.kind() {
                    NodeKind::Element => elements += 1,
                    NodeKind::Text => {
                        return Err(Error::new("XTTE1550", "a document with text outside of its element is not valid"));
                    }
                    _ => {}
                }
            }
            if elements != 1 {
                return Err(Error::new("XTTE1550", format!("a document with {elements} elements is not valid")));
            }
            node.document().clone()
        } else {
            copy_to_document(node)?
        };
        let schema = match &validate.schema {
            Some(schema) => schema.clone(),
            None => Schema::builder().build()?,
        };
        let element = document.root().children().find(|n| n.kind() == NodeKind::Element);
        let name = element.as_ref().and_then(Node::name);
        if root == RootMode::Strict && root_type.is_none() {
            let declared = name.is_some_and(|n| schema.components().element_declaration(n).is_some());
            let names_type =
                element.as_ref().is_some_and(|e| e.attribute(Some(pegnix_xdm::namespaces::XSI), "type").is_some());
            if !declared && !names_type {
                let name = name.map(|n| n.lexical()).unwrap_or_default();
                return Err(Error::new("XTTE1512", format!("there is no declaration of the element {name}")));
            }
        }
        let options = ValidationOptions {
            root,
            root_type: root_type.flatten(),
            check_ids: is_document,
            max_violations: 1,
            max_steps: self.budget().remaining(),
            ..ValidationOptions::default()
        };
        let result = schema.assess(&document, &options)?;
        self.budget().spend_items(document.node_count())?;
        if let Some(violation) = result.violations().first() {
            let code = if violation.rule.starts_with("cvc-id.") { "XTTE1555" } else { invalid };
            return Err(Error::new(code, violation.to_string()));
        }
        let valid = result.into_document()?.root();
        if is_document {
            return Ok(valid);
        }
        let Some(element) = valid.children().find(|n| n.kind() == NodeKind::Element) else { return Ok(valid) };
        let mut tree = Tree::new(node.base_uri().as_deref(), false);
        tree.copy(&element, &CopyMode::default(), self.budget())?;
        tree.finish()
    }

    /// The value and type of a constructed or copied attribute.
    pub fn validate_attribute(
        &self,
        name: &QName,
        value: &str,
        validate: &Validate,
    ) -> Result<(String, Option<Arc<SchemaType>>)> {
        let untyped = || Ok((value.to_owned(), None));
        let declared = || {
            let schema = validate.schema.as_ref()?;
            schema.components().attribute_declaration(name).map(|d| Arc::clone(&d.ty))
        };
        let (ty, code) = match &validate.how {
            Validation::Strip | Validation::Preserve => return untyped(),
            Validation::Strict => match declared() {
                Some(ty) => (ty, "XTTE1510"),
                None => {
                    let message = format!("there is no declaration of the attribute {}", name.lexical());
                    return Err(Error::new("XTTE1512", message));
                }
            },
            Validation::Lax => match declared() {
                Some(ty) => (ty, "XTTE1515"),
                None => return untyped(),
            },
            Validation::Type(ty) => (Arc::clone(ty), "XTTE1540"),
        };
        let resolve = |_: Option<&str>| None;
        let context = ValueContext::new(&resolve, self.budget());
        if is_name_type(&ty) {
            return Err(Error::new("XTTE1545", "the type of a constructed attribute cannot be a QName or NOTATION"));
        }
        match ty.parse(value, &context) {
            Ok(_) => Ok((ty.normalize(value, &context), Some(ty))),
            Err(e) if e.category() == ErrorCategory::Limit => Err(e),
            Err(e) => Err(Error::new(code, format!("the attribute {} is not valid: {}", name.lexical(), e.message()))),
        }
    }
}

/// Whether a type is derived from `xs:QName` or `xs:NOTATION`.
fn is_name_type(ty: &Arc<SchemaType>) -> bool {
    [AtomicType::QName, AtomicType::Notation].into_iter().any(|t| ty.derives_from(&SchemaType::of_atomic(t)))
}

/// Whether the typed value of a node contains a QName or NOTATION.
pub(crate) fn has_name_value(node: &Node) -> bool {
    node.document().is_typed()
        && node.type_annotation().is_some()
        && node.typed_value().is_ok_and(|values| {
            values.iter().any(|v| matches!(v.plain(), AtomicValue::QName(_) | AtomicValue::Notation(_)))
        })
}

/// Whether a node or something in it has a QName or NOTATION as its value,
/// so that its namespaces must be copied with it.
pub(crate) fn is_namespace_sensitive(node: &Node, budget: &WorkBudget) -> Result<bool> {
    if !node.document().is_typed() {
        return Ok(false);
    }
    for node in node.axis_within(Axis::DescendantOrSelf, budget)? {
        budget.spend(1)?;
        if node.kind() == NodeKind::Element && (has_name_value(&node) || node.attributes().any(|a| has_name_value(&a)))
        {
            return Ok(true);
        }
    }
    Ok(false)
}
