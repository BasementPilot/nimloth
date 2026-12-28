//! Validation of constructed and copied nodes (§25.4).

use std::sync::Arc;

use nimloth_xdm::schema::{ValueContext, Variety};
use nimloth_xdm::{AtomicType, Error, ErrorCategory, Node, NodeSource, QName, Result, SchemaType, namespaces};
use nimloth_xsd::{NodeValidation, Schema, ValidationCodes};

use super::Runtime;
use crate::ir::{Validate, Validation};
use nimloth_xdm::node::construct::XSLT;

impl Runtime {
    /// A validated copy of a document or element. The other kinds of
    /// validation leave the node as it is.
    #[inline(never)]
    pub fn validate(&self, node: &Node, validate: &Validate) -> Result<Node> {
        match rules_of(validate)? {
            Some((schema, how, codes)) => schema.validate_node(node, &how, &codes, &XSLT, self.budget()),
            None => Ok(node.clone()),
        }
    }

    /// The same for a document that is read by `source`.
    pub fn validate_source(
        &self,
        source: Box<dyn NodeSource>,
        uri: &str,
        validate: &Validate,
    ) -> Result<Box<dyn NodeSource>> {
        Ok(match rules_of(validate)? {
            Some((schema, how, codes)) => {
                Box::new(schema.validate_source(source, Some(uri), &how, &codes, self.budget())?)
            }
            None => source,
        })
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
            let declaration = validate.schema.as_ref().and_then(|s| s.components().attribute_declaration(name));
            // Without a declaration `xml:id` has the type `xs:ID` (§25.4.3).
            let is_id = || name.is(Some(namespaces::XML), "id").then(|| SchemaType::of_atomic(AtomicType::Id));
            declaration.map(|d| Arc::clone(&d.ty)).or_else(is_id)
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
        match ty.parse_whole(value, &context) {
            Ok(parsed) => {
                let ty = ty.for_text(value, &parsed, &context)?;
                Ok((parsed.text, Some(ty)))
            }
            Err(e) if e.category() == ErrorCategory::Limit => Err(e),
            Err(e) => Err(Error::new(code, format!("the attribute {} is not valid: {}", name.lexical(), e.message()))),
        }
    }
}

/// The schema for a validation, how it is done, and its errors. `None` if there
/// is none.
fn rules_of(validate: &Validate) -> Result<Option<(Schema, NodeValidation, ValidationCodes)>> {
    let (how, invalid) = match &validate.how {
        Validation::Strip | Validation::Preserve => return Ok(None),
        Validation::Strict => (NodeValidation::Strict, "XTTE1510"),
        Validation::Lax => (NodeValidation::Lax, "XTTE1515"),
        Validation::Type(ty) => (NodeValidation::Type(Arc::clone(ty)), "XTTE1540"),
    };
    let codes =
        ValidationCodes { invalid, undeclared: "XTTE1512", typed_root: true, document: "XTTE1550", ids: "XTTE1555" };
    let schema = match &validate.schema {
        Some(schema) => schema.clone(),
        None => Schema::builder().build()?,
    };
    Ok(Some((schema, how, codes)))
}

/// Whether a type is derived from `xs:QName` or `xs:NOTATION`, or is a list or union of such.
fn is_name_type(ty: &Arc<SchemaType>) -> bool {
    let mut types = vec![ty];
    while let Some(ty) = types.pop() {
        match &ty.variety {
            Variety::Atomic(AtomicType::QName | AtomicType::Notation) => return true,
            Variety::List(item) => types.push(item),
            Variety::Union(members) => types.extend(members),
            _ => {}
        }
    }
    false
}
