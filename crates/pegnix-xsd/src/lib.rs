//! XML Schema (XSD) 1.1 for Pegnix: reading schema documents, checking
//! them, and validating documents.
//!
//! ```
//! use pegnix_xml::{ParseOptions, parse_str};
//! use pegnix_xsd::Schema;
//!
//! # fn main() -> Result<(), pegnix_xdm::Error> {
//! let schema = Schema::parse(
//!     r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
//!          <xs:element name="price" type="xs:decimal"/>
//!        </xs:schema>"#,
//! )?;
//! let valid = parse_str("<price>9.50</price>", &ParseOptions::default())?;
//! assert!(schema.validate(&valid)?.is_typed());
//!
//! let invalid = parse_str("<price>cheap</price>", &ParseOptions::default())?;
//! assert!(schema.validate(&invalid).is_err());
//! # Ok(())
//! # }
//! ```
//!
//! Schema documents are never fetched on their own: `schemaLocation` only
//! finds documents that the host has registered with [`SchemaBuilder`] or
//! that its resolver returns.
//!
//! Specifications: <https://www.w3.org/TR/xmlschema11-1/>,
//! <https://www.w3.org/TR/xmlschema11-2/>.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod assertion;
mod build;
mod content;
mod facets;
mod identity;
mod loader;
mod model;
mod syntax;
mod validate;
mod wildcard;

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use pegnix_xdm::{CancellationToken, Document, NodeKind, Result, SchemaComponents, WorkBudget, namespaces};
use pegnix_xml::{ParseOptions, parse_str};

pub use validate::{RootMode, Validation, ValidationOptions, Violation};

/// Finds the schema document for an absolute URI; `None` if there is none.
pub type SchemaResolver = dyn Fn(&str) -> Option<Result<Document>>;

/// A compiled schema. Cloning is cheap.
#[derive(Clone)]
pub struct Schema {
    components: Arc<model::Components>,
}

impl fmt::Debug for Schema {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Schema")
            .field("elements", &self.components.element_names.len())
            .field("types", &self.components.type_names.len())
            .finish()
    }
}

impl Schema {
    /// Starts assembling a schema from several documents.
    pub fn builder() -> SchemaBuilder {
        SchemaBuilder::default()
    }

    /// Reads a schema from the text of one schema document.
    ///
    /// # Errors
    ///
    /// Parse errors, and `pgnx:PGNX0006` if the schema is not valid.
    pub fn parse(text: &str) -> Result<Schema> {
        Schema::builder().schema(&parse_str(text, &ParseOptions::default())?).build()
    }

    /// Reads a schema from one schema document.
    ///
    /// # Errors
    ///
    /// `pgnx:PGNX0006` if the schema is not valid.
    pub fn from_document(document: &Document) -> Result<Schema> {
        Schema::builder().schema(document).build()
    }

    /// Validates a document and returns the typed copy.
    ///
    /// # Errors
    ///
    /// `pgnx:PGNX0007` with the first violation if the document is not
    /// valid; [`Schema::assess`] reports all of them.
    pub fn validate(&self, document: &Document) -> Result<Document> {
        self.assess(document, &ValidationOptions::default())?.into_document()
    }

    /// Validates a document and reports every violation.
    ///
    /// # Errors
    ///
    /// Only if validity cannot be decided, such as when a limit is exceeded.
    pub fn assess(&self, document: &Document, options: &ValidationOptions) -> Result<Validation> {
        validate::validate(&self.components, document, options)
    }

    /// The declarations and types for use in XPath expressions.
    pub fn components(&self) -> Arc<dyn SchemaComponents> {
        let components: Arc<model::Components> = Arc::clone(&self.components);
        components
    }
}

/// The schema for the results of built-in functions (F&O 3.1 appendix C).
fn functions_document() -> Result<Document> {
    parse_str(include_str!("functions.xsd"), &ParseOptions::default())
}

/// The schema for schema documents, without the built-in types (XSD 1.1
/// Part 1 appendix A, Part 2 appendix A).
fn schemas_document() -> Result<Document> {
    parse_str(include_str!("schemas.xsd"), &ParseOptions::default())
}

/// Assembles a [`Schema`] from documents.
#[derive(Default)]
pub struct SchemaBuilder {
    schemas: Vec<Document>,
    available: Vec<Document>,
    by_uri: HashMap<String, Document>,
    resolver: Option<Box<SchemaResolver>>,
    max_steps: Option<u64>,
    cancellation: Option<CancellationToken>,
}

impl SchemaBuilder {
    /// Adds a schema document whose components become part of the schema.
    #[must_use]
    pub fn schema(mut self, document: &Document) -> Self {
        self.schemas.push(document.clone());
        self.available(document)
    }

    /// Registers a schema document that others can include or import, by its
    /// document URI (`schemaLocation`) or its target namespace.
    #[must_use]
    pub fn available(mut self, document: &Document) -> Self {
        if let Some(uri) = document.document_uri() {
            self.by_uri.insert(uri.to_owned(), document.clone());
        }
        self.available.push(document.clone());
        self
    }

    /// Asks `resolver` for schema documents that are not registered.
    #[must_use]
    pub fn resolver(mut self, resolver: impl Fn(&str) -> Option<Result<Document>> + 'static) -> Self {
        self.resolver = Some(Box::new(resolver));
        self
    }

    /// Sets how many steps (see [`WorkBudget`]) reading and checking the
    /// schema may take. By default only the fixed limits apply, which also
    /// remain with this one. Parsing the documents does not count:
    /// [`ParseOptions`] has a limit for that.
    #[must_use]
    pub fn max_steps(mut self, steps: u64) -> Self {
        self.max_steps = Some(steps);
        self
    }

    /// Lets `token` cancel [`SchemaBuilder::build`] from another thread.
    #[must_use]
    pub fn cancellation(mut self, token: CancellationToken) -> Self {
        self.cancellation = Some(token);
        self
    }

    /// Reads and checks the schema.
    ///
    /// # Errors
    ///
    /// `pgnx:PGNX0006` if a schema document or the schema is not valid,
    /// `pgnx:PGNX0001` if it exceeds a fixed limit, `err:XPDY0130` if it
    /// needs more steps than allowed, `pgnx:PGNX0008` after cancellation.
    pub fn build(self) -> Result<Schema> {
        let budget = WorkBudget::new(self.max_steps.unwrap_or(u64::MAX)).with_cancellation(self.cancellation.clone());
        self.build_within(&budget)
    }

    /// Like [`SchemaBuilder::build`], with steps from `budget`, which
    /// replaces the step limit and the cancellation token.
    ///
    /// # Errors
    ///
    /// Those of [`SchemaBuilder::build`].
    pub fn build_within(self, budget: &WorkBudget) -> Result<Schema> {
        let mut loader = loader::Loader::new(budget);
        for schema in &self.schemas {
            loader.add(&self, schema)?;
        }
        if loader.needs_schemas_document() {
            loader.add(&self, &schemas_document()?)?;
        }
        Ok(Schema { components: Arc::new(build::build(loader)?) })
    }
}

impl loader::Source for SchemaBuilder {
    fn load(&self, uri: &str) -> Option<Result<Document>> {
        match self.by_uri.get(uri) {
            Some(d) => Some(Ok(d.clone())),
            None => self.resolver.as_ref().and_then(|r| r(uri)),
        }
    }

    fn for_namespace(&self, namespace: Option<&str>) -> Option<Document> {
        let target = |d: &&Document| {
            let root = d.root().children().find(|n| n.kind() == NodeKind::Element);
            root.is_some_and(|r| {
                syntax::is_schema_element(&r, "schema")
                    && r.attribute(None, "targetNamespace").map(|a| a.string_value()).as_deref() == namespace
            })
        };
        let registered = self.available.iter().find(target).cloned();
        match namespace {
            Some(namespaces::FN) if registered.is_none() => functions_document().ok(),
            _ => registered,
        }
    }
}
