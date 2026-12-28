//! XML Schema (XSD) 1.1 for Nimloth: reading schema documents, checking
//! them, and validating documents.
//!
//! ```
//! use nimloth_xml::{ParseOptions, parse_str};
//! use nimloth_xsd::Schema;
//!
//! # fn main() -> Result<(), nimloth_xdm::Error> {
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
//! that its resolver returns. `xsi:schemaLocation` in documents has no effect
//! unless the host asks for it: [`SchemaBuilder::located_by`].
//!
//! Specifications: <https://www.w3.org/TR/xmlschema11-1/>,
//! <https://www.w3.org/TR/xmlschema11-2/>.

#![forbid(unsafe_code)]
#![warn(missing_docs, missing_debug_implementations)]

mod annotations;
mod assertion;
mod build;
mod content;
mod facets;
mod identity;
mod loader;
mod model;
mod nodes;
mod reading;
mod syntax;
mod validate;
mod wildcard;

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use nimloth_xdm::{
    CancellationToken, Document, Error, NodeKind, QName, Result, SchemaComponents, WorkBudget, namespaces,
};
use nimloth_xml::{ParseOptions, parse_str};

pub use annotations::Annotation;
pub use loader::ComponentKind;
pub use nodes::{NodeValidation, ValidationCodes};
pub use reading::Validating;
pub use validate::{RootMode, Validation, ValidationOptions, Violation};

/// Finds the schema document for an absolute URI; `None` if there is none.
pub type SchemaResolver = dyn Fn(&str) -> Option<Result<Document>>;

/// A compiled schema. Cloning is cheap.
#[derive(Clone)]
pub struct Schema {
    components: Arc<model::Components>,
    annotations: Arc<[Annotation]>,
    warnings: Arc<[Error]>,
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
    /// Parse errors, and `nmlt:NMLT0006` if the schema is not valid.
    pub fn parse(text: &str) -> Result<Schema> {
        Schema::builder().schema(&parse_str(text, &ParseOptions::default())?).build()
    }

    /// Reads a schema from one schema document.
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0006` if the schema is not valid.
    pub fn from_document(document: &Document) -> Result<Schema> {
        Schema::builder().schema(document).build()
    }

    /// Validates a document and returns the typed copy.
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0007` with the first violation if the document is not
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

    /// The annotations in the schema documents: first those of the schema
    /// itself, then those of the global components. What `xs:redefine` and
    /// `xs:override` replace is left out.
    pub fn annotations(&self) -> &[Annotation] {
        &self.annotations
    }

    /// The annotations of one global component, without those of its parts.
    pub fn annotations_of(&self, kind: ComponentKind, name: &QName) -> impl Iterator<Item = &Annotation> {
        self.annotations.iter().filter(move |a| !a.is_nested() && a.component() == Some((kind, name)))
    }

    /// The errors that [`SchemaBuilder::allow_undeclared`] permitted, the
    /// locations of [`SchemaBuilder::located_by`] that lead nowhere, and simple
    /// types that are not in the schema as they have a facet of another
    /// namespace, which Nimloth does not know (Structures §3.16.2).
    pub fn warnings(&self) -> &[Error] {
        &self.warnings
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

/// The schema document for a namespace whose declarations every processor
/// knows: that of XML and that of the results of built-in functions.
///
/// # Errors
///
/// None for the documents as they are.
pub fn known_schema(namespace: &str) -> Result<Option<Document>> {
    match namespace {
        namespaces::FN => functions_document().map(Some),
        namespaces::XML => parse_str(include_str!("xml.xsd"), &ParseOptions::default()).map(Some),
        _ => Ok(None),
    }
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
    instances: Vec<Document>,
    fallbacks: Vec<Document>,
    by_uri: HashMap<String, Document>,
    resolver: Option<Box<SchemaResolver>>,
    max_steps: Option<u64>,
    allow_undeclared: bool,
    cancellation: Option<CancellationToken>,
}

impl std::fmt::Debug for SchemaBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SchemaBuilder")
            .field("schemas", &self.schemas.len())
            .field("available", &self.available.len())
            .field("resolver", &self.resolver.is_some())
            .finish_non_exhaustive()
    }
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

    /// Adds the schema documents that `xsi:schemaLocation` and
    /// `xsi:noNamespaceSchemaLocation` in `document` name, for namespaces
    /// that the documents given with [`SchemaBuilder::schema`] and their
    /// imports do not cover. They are found like those of `xs:import`;
    /// [`Schema::warnings`] names the locations that lead nowhere.
    ///
    /// Whoever wrote the document then chooses what it is validated against,
    /// and which URIs the resolver is asked for.
    #[must_use]
    pub fn located_by(mut self, document: &Document) -> Self {
        self.instances.push(document.clone());
        self
    }

    /// Adds a schema document, unless there is another one for its target
    /// namespace: that of [`known_schema`], where the author of a schema can
    /// have another version.
    #[must_use]
    pub fn fallback(mut self, document: &Document) -> Self {
        self.fallbacks.push(document.clone());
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

    /// Accepts restrictions of complex types that declare an element or
    /// attribute which the base type allows only through a wildcard with
    /// `processContents="strict"`, although there is no global declaration.
    ///
    /// XSD 1.0 permits such schemas and XSD 1.1 does not (Structures §3.4.6.4):
    /// an element that is valid by the restriction is not valid by the base
    /// type. By default they are an error; with this option each such type is
    /// named by [`Schema::warnings`]. Nothing else of XSD 1.0 is accepted.
    #[must_use]
    pub fn allow_undeclared(mut self, allow: bool) -> Self {
        self.allow_undeclared = allow;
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
    /// `nmlt:NMLT0006` if a schema document or the schema is not valid,
    /// `nmlt:NMLT0001` if it exceeds a fixed limit, `err:XPDY0130` if it
    /// needs more steps than allowed, `nmlt:NMLT0008` after cancellation.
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
        loader.add_located(&self, &self.instances)?;
        for document in &self.fallbacks {
            loader.add_fallback(&self, document)?;
        }
        if loader.imports_functions {
            loader.add_fallback(&self, &functions_document()?)?;
        }
        if loader.needs_schemas_document() {
            loader.add(&self, &schemas_document()?)?;
        }
        let annotations = annotations::collect(&loader)?.into();
        let mut warnings = std::mem::take(&mut loader.missing);
        let (components, permitted) = build::build(loader, self.allow_undeclared)?;
        warnings.extend(permitted);
        Ok(Schema { components: Arc::new(components), annotations, warnings: warnings.into() })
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
        self.available.iter().find(|d| is_for(d, namespace)).cloned()
    }

    fn has_fallback(&self, namespace: Option<&str>) -> bool {
        namespace == Some(namespaces::FN) || self.fallbacks.iter().any(|d| is_for(d, namespace))
    }
}

/// Whether this is a schema document with the target namespace `namespace`.
fn is_for(document: &Document, namespace: Option<&str>) -> bool {
    let root = document.root().children().find(|n| n.kind() == NodeKind::Element);
    root.is_some_and(|r| {
        syntax::is_schema_element(&r, "schema")
            && r.attribute(None, "targetNamespace").map(|a| a.string_value()).as_deref() == namespace
    })
}

/// The examples in README.md are tests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
