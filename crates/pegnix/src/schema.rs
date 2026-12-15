//! XML Schema: reading schemas and validating documents.

use std::path::Path;
use std::sync::Arc;

use pegnix_xdm::uri::file_uri_to_path;
use pegnix_xdm::{Error, PegnixCode, Result, SchemaComponents};
use pegnix_xml::ParseOptions;
use pegnix_xsd::{ValidationOptions, Violation};

use crate::Document;

/// An XML Schema (XSD 1.1): immutable, cheap to clone, and safe to share
/// between threads.
#[derive(Clone, Debug)]
pub struct Schema {
    inner: pegnix_xsd::Schema,
}

impl Schema {
    /// Reads a schema from the text of one schema document. Documents it
    /// includes or imports by location are not available; use
    /// [`Schema::from_file`] or [`Schema::builder`] for those.
    ///
    /// # Errors
    ///
    /// Parse errors, and `pgnx:PGNX0006` if the schema is not valid.
    pub fn parse(text: &str) -> Result<Schema> {
        pegnix_xsd::Schema::parse(text).map(|inner| Schema { inner })
    }

    /// Reads a schema from a file. Schema documents it refers to are read
    /// from the file system as well, but never from the network.
    ///
    /// # Errors
    ///
    /// `pgnx:PGNX0004` if the file cannot be read, parse errors, and
    /// `pgnx:PGNX0006` if the schema is not valid.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Schema> {
        Schema::builder().schema(&Document::from_file(path)?).allow_file_access().build()
    }

    /// Starts assembling a schema from several documents.
    pub fn builder() -> SchemaBuilder {
        SchemaBuilder { inner: pegnix_xsd::Schema::builder() }
    }

    /// Validates a document and returns the typed copy, with type
    /// annotations, default values and normalized whitespace.
    ///
    /// # Errors
    ///
    /// `pgnx:PGNX0007` with the first violation if the document is not
    /// valid; [`Schema::assess`] reports all of them.
    pub fn validate(&self, document: &Document) -> Result<Document> {
        self.inner.validate(document.as_xdm()).map(Document::from)
    }

    /// Validates a document and reports every violation.
    ///
    /// # Errors
    ///
    /// Only if validity cannot be decided, such as when a limit is exceeded.
    pub fn assess(&self, document: &Document, options: &ValidationOptions) -> Result<Validation> {
        self.inner.assess(document.as_xdm(), options).map(|inner| Validation { inner })
    }

    pub(crate) fn components(&self) -> Arc<dyn SchemaComponents> {
        self.inner.components()
    }
}

/// The result of [`Schema::assess`].
#[derive(Debug)]
pub struct Validation {
    inner: pegnix_xsd::Validation,
}

impl Validation {
    /// Whether the document is valid.
    pub fn is_valid(&self) -> bool {
        self.inner.is_valid()
    }

    /// What is wrong with the document. Violations of identity constraints
    /// and assertions are only looked for in documents that are valid
    /// otherwise.
    pub fn violations(&self) -> &[Violation] {
        self.inner.violations()
    }

    /// The typed copy of the document.
    ///
    /// # Errors
    ///
    /// `pgnx:PGNX0007` with the first violation if the document is not valid.
    pub fn into_document(self) -> Result<Document> {
        self.inner.into_document().map(Document::from)
    }
}

/// Assembles a [`Schema`] from several documents.
pub struct SchemaBuilder {
    inner: pegnix_xsd::SchemaBuilder,
}

impl SchemaBuilder {
    /// Adds a schema document whose components become part of the schema.
    #[must_use]
    pub fn schema(self, document: &Document) -> Self {
        SchemaBuilder { inner: self.inner.schema(document.as_xdm()) }
    }

    /// Registers a schema document that others can include or import, by its
    /// document URI (`schemaLocation`) or its target namespace.
    #[must_use]
    pub fn available(self, document: &Document) -> Self {
        SchemaBuilder { inner: self.inner.available(document.as_xdm()) }
    }

    /// Asks `resolver` for schema documents that are not registered, by
    /// their absolute URI.
    #[must_use]
    pub fn resolver(self, resolver: impl Fn(&str) -> Option<Result<Document>> + 'static) -> Self {
        let resolver = move |uri: &str| resolver(uri).map(|r| r.map(|d| d.as_xdm().clone()));
        SchemaBuilder { inner: self.inner.resolver(resolver) }
    }

    /// Reads schema documents with a `file:` URI from the file system. This
    /// replaces a resolver set with [`SchemaBuilder::resolver`].
    #[must_use]
    pub fn allow_file_access(self) -> Self {
        self.allow_file_access_with(ParseOptions::default())
    }

    /// Like [`SchemaBuilder::allow_file_access`], with options for parsing
    /// the schema documents, such as a resolver for external entities.
    #[must_use]
    pub fn allow_file_access_with(self, options: ParseOptions) -> Self {
        self.resolver(move |uri| {
            let path = file_uri_to_path(uri)?;
            let bytes = match std::fs::read(&path) {
                Ok(bytes) => bytes,
                // A location is only a hint: the schema is rejected if
                // components turn out to be missing.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
                Err(e) => return Some(Err(Error::pegnix(PegnixCode::Resource, format!("cannot read {path}: {e}")))),
            };
            let options = ParseOptions { document_uri: Some(uri.to_owned()), ..options.clone() };
            Some(Document::parse_bytes(&bytes, &options))
        })
    }

    /// Sets how many steps (see [`crate::WorkBudget`]) reading and checking
    /// the schema may take. By default only the fixed limits apply, which
    /// also remain with this one. Parsing the documents does not count:
    /// [`ParseOptions`] has a limit for that.
    #[must_use]
    pub fn max_steps(self, steps: u64) -> Self {
        SchemaBuilder { inner: self.inner.max_steps(steps) }
    }

    /// Lets `token` cancel [`SchemaBuilder::build`] from another thread,
    /// which then fails with `pgnx:PGNX0008`.
    #[must_use]
    pub fn cancellation(self, token: crate::CancellationToken) -> Self {
        SchemaBuilder { inner: self.inner.cancellation(token) }
    }

    /// Reads and checks the schema.
    ///
    /// # Errors
    ///
    /// `pgnx:PGNX0006` if a schema document or the schema is not valid,
    /// `pgnx:PGNX0001` if it exceeds a fixed limit, `err:XPDY0130` if it
    /// needs more steps than allowed, `pgnx:PGNX0008` after cancellation.
    pub fn build(self) -> Result<Schema> {
        self.inner.build().map(|inner| Schema { inner })
    }

    /// Like [`SchemaBuilder::build`], with steps from `budget`, which can be
    /// shared with other work. It replaces the step limit and the
    /// cancellation token.
    ///
    /// # Errors
    ///
    /// Those of [`SchemaBuilder::build`].
    pub fn build_within(self, budget: &crate::WorkBudget) -> Result<Schema> {
        self.inner.build_within(budget).map(|inner| Schema { inner })
    }
}
