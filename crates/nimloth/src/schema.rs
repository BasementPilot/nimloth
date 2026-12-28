//! XML Schema: reading schemas and validating documents.

use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use nimloth_xdm::uri::file_uri_to_path;
use nimloth_xdm::{Error, NimlothCode, QName, Result, SchemaComponents};
use nimloth_xml::{DocumentReader, ParseOptions};
use nimloth_xsd::{Annotation, ComponentKind, ValidationOptions, Violation};

use crate::Document;

/// An XML Schema (XSD 1.1): immutable, cheap to clone, and safe to share
/// between threads.
#[derive(Clone, Debug)]
pub struct Schema {
    inner: nimloth_xsd::Schema,
}

impl Schema {
    /// Reads a schema from the text of one schema document. Documents it
    /// includes or imports by location are not available; use
    /// [`Schema::from_file`] or [`Schema::builder`] for those.
    ///
    /// # Errors
    ///
    /// Parse errors, and `nmlt:NMLT0006` if the schema is not valid.
    pub fn parse(text: &str) -> Result<Schema> {
        nimloth_xsd::Schema::parse(text).map(|inner| Schema { inner })
    }

    /// Reads a schema from a file. Schema documents it refers to are read
    /// from the file system as well, but never from the network.
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0004` if the file cannot be read, parse errors, and
    /// `nmlt:NMLT0006` if the schema is not valid.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Schema> {
        Schema::builder().schema(&Document::from_file(path)?).allow_file_access().build()
    }

    /// Starts assembling a schema from several documents.
    pub fn builder() -> SchemaBuilder {
        SchemaBuilder { inner: nimloth_xsd::Schema::builder() }
    }

    /// The schema for the crates below this one, such as for
    /// [`xquery::QueryBuilder::scope`](crate::xquery::QueryBuilder::scope).
    pub fn as_xsd(&self) -> &nimloth_xsd::Schema {
        &self.inner
    }

    /// Validates a document and returns the typed copy, with type
    /// annotations, default values and normalized whitespace.
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0007` with the first violation if the document is not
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

    /// Validates a document while it is read, for documents that are too large for the memory. `options`
    /// are for parsing; lines are recorded in any case.
    ///
    /// The result is empty if the document is valid. Otherwise it is that of [`Schema::assess`] with some differences:
    /// paths do not say which of several elements with the same name is meant, but there is always a line; violations
    /// are in the order in which they are found; and identity constraints are only checked until there is another
    /// violation. After [`ValidationOptions::max_violations`] the rest of the document is not read.
    ///
    /// ```
    /// use nimloth::{ParseOptions, Schema, ValidationOptions};
    ///
    /// let schema = Schema::parse(
    ///     r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
    ///          <xs:element name="prices">
    ///            <xs:complexType>
    ///              <xs:sequence><xs:element name="price" type="xs:decimal" maxOccurs="unbounded"/></xs:sequence>
    ///            </xs:complexType>
    ///          </xs:element>
    ///        </xs:schema>"#,
    /// )?;
    /// // This could be a file or a connection.
    /// let input: &[u8] = b"<prices>\n<price>1.5</price>\n<price>much</price>\n</prices>";
    /// let violations = schema.assess_reader(input, &ParseOptions::default(), &ValidationOptions::default())?;
    /// assert_eq!(violations.len(), 1);
    /// assert_eq!(violations[0].line, Some(3));
    /// # Ok::<(), nimloth::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// The document cannot be read or is not well-formed, or a limit is exceeded.
    pub fn assess_reader(
        &self,
        input: impl Read + Send + 'static,
        options: &ParseOptions,
        validation: &ValidationOptions,
    ) -> Result<Vec<Violation>> {
        let reader = DocumentReader::new(Box::new(input), &options.clone().line_numbers(true))?;
        self.inner.assess_source(Box::new(reader), validation)
    }

    /// The annotations in the schema documents: first those of the schema
    /// itself, then those of the global components. What `xs:redefine` and
    /// `xs:override` replace is left out.
    pub fn annotations(&self) -> &[Annotation] {
        self.inner.annotations()
    }

    /// The annotations of one global component, without those of its parts.
    ///
    /// ```
    /// use nimloth::{ComponentKind, QName, Schema};
    ///
    /// let schema = Schema::parse(
    ///     r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
    ///          <xs:element name="price" type="xs:decimal">
    ///            <xs:annotation><xs:documentation>In euros.</xs:documentation></xs:annotation>
    ///          </xs:element>
    ///        </xs:schema>"#,
    /// )?;
    /// let texts: Vec<String> = schema
    ///     .annotations_of(ComponentKind::Element, &QName::local("price"))
    ///     .flat_map(|annotation| annotation.documentation())
    ///     .map(|documentation| documentation.string_value())
    ///     .collect();
    /// assert_eq!(texts, ["In euros."]);
    /// # Ok::<(), nimloth::Error>(())
    /// ```
    pub fn annotations_of(&self, kind: ComponentKind, name: &QName) -> impl Iterator<Item = &Annotation> {
        self.inner.annotations_of(kind, name)
    }

    /// The errors that [`SchemaBuilder::allow_undeclared`] permitted, the
    /// locations of [`SchemaBuilder::located_by`] that lead nowhere, and simple
    /// types that are not in the schema as they have a facet of another
    /// namespace, which Nimloth does not know (Structures §3.16.2).
    pub fn warnings(&self) -> &[crate::Error] {
        self.inner.warnings()
    }

    pub(crate) fn components(&self) -> Arc<dyn SchemaComponents> {
        self.inner.components()
    }
}

/// The result of [`Schema::assess`].
#[derive(Debug)]
pub struct Validation {
    inner: nimloth_xsd::Validation,
}

impl Validation {
    /// Whether the document is valid.
    pub fn is_valid(&self) -> bool {
        self.inner.is_valid()
    }

    /// What is wrong with the document, also with identity constraints and
    /// assertions. What depends on a part that is not valid is not reported.
    pub fn violations(&self) -> &[Violation] {
        self.inner.violations()
    }

    /// The typed copy of the document.
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0007` with the first violation if the document is not valid.
    pub fn into_document(self) -> Result<Document> {
        self.inner.into_document().map(Document::from)
    }
}

/// Assembles a [`Schema`] from several documents.
#[derive(Debug)]
pub struct SchemaBuilder {
    inner: nimloth_xsd::SchemaBuilder,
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

    /// Adds the schema documents that `xsi:schemaLocation` and
    /// `xsi:noNamespaceSchemaLocation` in `document` name, for namespaces
    /// that the documents given with [`SchemaBuilder::schema`] and their
    /// imports do not cover. They come from the same places as those of
    /// `xs:import`, and locations that lead nowhere are ignored. Without this
    /// call the locations in documents have no effect.
    ///
    /// Whoever wrote the document then chooses what it is validated against,
    /// and which files or URIs are read. For documents from others use a
    /// [`SchemaBuilder::resolver`] that only knows the schemas you trust.
    ///
    /// ```no_run
    /// use nimloth::{Document, Schema};
    ///
    /// let document = Document::from_file("order.xml")?;
    /// let schema = Schema::builder().allow_file_access().located_by(&document).build()?;
    /// let typed = schema.validate(&document)?;
    /// # Ok::<(), nimloth::Error>(())
    /// ```
    #[must_use]
    pub fn located_by(self, document: &Document) -> Self {
        SchemaBuilder { inner: self.inner.located_by(document.as_xdm()) }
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
                Err(e) => return Some(Err(Error::nimloth(NimlothCode::Resource, format!("cannot read {path}: {e}")))),
            };
            let options = options.clone().document_uri(uri.to_owned());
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

    /// Accepts restrictions of complex types that declare an element or
    /// attribute which the base type allows only through a wildcard with
    /// `processContents="strict"`, although there is no global declaration.
    ///
    /// XSD 1.0 permits such schemas and XSD 1.1 does not (Structures §3.4.6.4):
    /// an element that is valid by the restriction is not valid by the base
    /// type. By default they are an error; with this option each such type is
    /// named by [`Schema::warnings`]. Nothing else of XSD 1.0 is accepted.
    ///
    /// ```
    /// use nimloth::{Document, Schema};
    ///
    /// let document = Document::parse(
    ///     r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
    ///          <xs:complexType name="anything">
    ///            <xs:sequence><xs:any processContents="strict"/></xs:sequence>
    ///          </xs:complexType>
    ///          <xs:complexType name="note">
    ///            <xs:complexContent><xs:restriction base="anything">
    ///              <xs:sequence><xs:element name="text" type="xs:string"/></xs:sequence>
    ///            </xs:restriction></xs:complexContent>
    ///          </xs:complexType>
    ///        </xs:schema>"#,
    /// )?;
    /// assert!(Schema::builder().schema(&document).build().is_err());
    /// let schema = Schema::builder().schema(&document).allow_undeclared(true).build()?;
    /// assert_eq!(schema.warnings().len(), 1);
    /// # Ok::<(), nimloth::Error>(())
    /// ```
    #[must_use]
    pub fn allow_undeclared(self, allow: bool) -> Self {
        SchemaBuilder { inner: self.inner.allow_undeclared(allow) }
    }

    /// Lets `token` cancel [`SchemaBuilder::build`] from another thread,
    /// which then fails with `nmlt:NMLT0008`.
    #[must_use]
    pub fn cancellation(self, token: crate::CancellationToken) -> Self {
        SchemaBuilder { inner: self.inner.cancellation(token) }
    }

    /// Reads and checks the schema.
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0006` if a schema document or the schema is not valid,
    /// `nmlt:NMLT0001` if it exceeds a fixed limit, `err:XPDY0130` if it
    /// needs more steps than allowed, `nmlt:NMLT0008` after cancellation.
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
