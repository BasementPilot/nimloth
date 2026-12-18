//! Parsed XML documents.

use std::fmt;
use std::path::Path;

use nimloth_xdm::{Error, NimlothCode, Node, Result, WorkBudget};
use nimloth_xml::{DtdViolation, ParseOptions};

/// An immutable, parsed XML document. Cloning is cheap.
#[derive(Clone)]
pub struct Document {
    inner: nimloth_xdm::Document,
}

impl Document {
    /// Parses a document from a string.
    pub fn parse(text: &str) -> Result<Document> {
        Self::parse_with(text, &ParseOptions::default())
    }

    /// Parses a document from a string with explicit options.
    pub fn parse_with(text: &str, options: &ParseOptions) -> Result<Document> {
        nimloth_xml::parse_str(text, options).map(|inner| Document { inner })
    }

    /// Parses a document from bytes, detecting the encoding.
    pub fn parse_bytes(bytes: &[u8], options: &ParseOptions) -> Result<Document> {
        nimloth_xml::parse_document(bytes, options).map(|inner| Document { inner })
    }

    /// Like [`Document::parse_bytes`], with steps from `budget`, which can
    /// be shared with other work. It replaces the step limit and the
    /// cancellation token of the options.
    pub fn parse_within(bytes: &[u8], options: &ParseOptions, budget: &WorkBudget) -> Result<Document> {
        nimloth_xml::parse_document_within(bytes, options, budget).map(|inner| Document { inner })
    }

    /// Parses a document and checks it against its document type definition.
    /// The result has `max_violations` at most.
    ///
    /// Errors are only for documents that are not well-formed or cannot be
    /// checked: without a resolver, external DTDs and entities raise
    /// `nmlt:NMLT0002`. A document without DTD is not valid.
    ///
    /// ```
    /// use nimloth::{Document, ParseOptions};
    ///
    /// let text = "<!DOCTYPE a [<!ELEMENT a (b, c?)><!ELEMENT b EMPTY>]><a><c/></a>";
    /// let result = Document::validate_dtd(text.as_bytes(), &ParseOptions::default(), 100)?;
    /// assert!(!result.is_valid());
    /// assert_eq!(result.violations()[0].constraint, "Element Valid");
    /// # Ok::<(), nimloth::Error>(())
    /// ```
    pub fn validate_dtd(bytes: &[u8], options: &ParseOptions, max_violations: usize) -> Result<DtdValidation> {
        let budget = WorkBudget::new(options.max_steps).with_cancellation(options.cancellation.clone());
        Self::validate_dtd_within(bytes, options, max_violations, &budget)
    }

    /// Like [`Document::validate_dtd`], with steps from `budget`, which
    /// replaces the step limit and the cancellation token of the options.
    pub fn validate_dtd_within(
        bytes: &[u8],
        options: &ParseOptions,
        max_violations: usize,
        budget: &WorkBudget,
    ) -> Result<DtdValidation> {
        let result = nimloth_xml::validate_document_within(bytes, options, max_violations, budget)?;
        Ok(DtdValidation { document: Document { inner: result.document().clone() }, result })
    }

    /// Reads a file and checks it like [`Document::validate_dtd`]. The
    /// document URI is that of [`Document::from_file`].
    pub fn validate_file_dtd(
        path: impl AsRef<Path>,
        options: &ParseOptions,
        max_violations: usize,
    ) -> Result<DtdValidation> {
        let (bytes, options) = read_file(path.as_ref(), options)?;
        Self::validate_dtd(&bytes, &options, max_violations)
    }

    /// Reads and parses a file. The document URI is the file's absolute
    /// `file:` URI.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Document> {
        Self::from_file_with(path, &ParseOptions::default())
    }

    /// Reads and parses a file with explicit options. The document URI is
    /// the file's absolute `file:` URI unless the options state one.
    ///
    /// External entities are loaded only with a resolver:
    ///
    /// ```no_run
    /// use std::sync::Arc;
    /// use nimloth::{Document, FileResolver, ParseOptions};
    ///
    /// // Entities and DTDs may come from this directory and nowhere else.
    /// let resolver = Arc::new(FileResolver::new("books")?);
    /// let options = ParseOptions { resolver: Some(resolver), ..ParseOptions::default() };
    /// let book = Document::from_file_with("books/book.xml", &options)?;
    /// # Ok::<(), nimloth::Error>(())
    /// ```
    pub fn from_file_with(path: impl AsRef<Path>, options: &ParseOptions) -> Result<Document> {
        let (bytes, options) = read_file(path.as_ref(), options)?;
        Self::parse_bytes(&bytes, &options)
    }

    /// The document node.
    pub fn root(&self) -> Node {
        self.inner.root()
    }

    /// Serializes the document as XML.
    pub fn to_xml(&self) -> String {
        nimloth_xml::serialize_node(&self.inner.root())
    }

    /// The names of the entities that the parser left out because it does not
    /// know them.
    ///
    /// ```
    /// use nimloth::{Document, ParseOptions};
    ///
    /// let text = "<!DOCTYPE a SYSTEM 'a.dtd'><a>&amp;&nbsp;</a>";
    /// assert!(Document::parse(text).is_err());
    ///
    /// let options = ParseOptions { skip_unknown_entities: true, ..ParseOptions::default() };
    /// let document = Document::parse_with(text, &options)?;
    /// assert_eq!(document.root().string_value(), "&");
    /// assert_eq!(document.skipped_entities().collect::<Vec<_>>(), ["nbsp"]);
    /// # Ok::<(), nimloth::Error>(())
    /// ```
    pub fn skipped_entities(&self) -> impl Iterator<Item = &str> {
        self.inner.skipped_entities()
    }

    /// The underlying XDM tree.
    pub fn as_xdm(&self) -> &nimloth_xdm::Document {
        &self.inner
    }
}

/// The content of a file, and the options with its URI.
fn read_file(path: &Path, options: &ParseOptions) -> Result<(Vec<u8>, ParseOptions)> {
    let bytes = std::fs::read(path)
        .map_err(|e| Error::nimloth(NimlothCode::Resource, format!("cannot read {}: {e}", path.display())))?;
    let uri = options.document_uri.clone().unwrap_or_else(|| {
        let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        nimloth_xdm::uri::file_path_to_uri(&absolute.display().to_string())
    });
    Ok((bytes, ParseOptions { document_uri: Some(uri), ..options.clone() }))
}

/// The result of checking a document against its DTD
/// ([`Document::validate_dtd`]).
#[derive(Debug)]
pub struct DtdValidation {
    document: Document,
    result: nimloth_xml::DtdValidation,
}

impl DtdValidation {
    /// Whether the document is valid.
    pub fn is_valid(&self) -> bool {
        self.result.is_valid()
    }

    /// The violations of validity constraints, at most as many as were asked
    /// for.
    pub fn violations(&self) -> &[DtdViolation] {
        self.result.violations()
    }

    /// The document, valid or not. References to undeclared entities, which
    /// the parser rejects and which are violations here, leave no text.
    pub fn document(&self) -> &Document {
        &self.document
    }

    /// The document if it is valid, else an error with the first violation
    /// (`nmlt:NMLT0007`).
    pub fn into_document(self) -> Result<Document> {
        self.result.into_document().map(|inner| Document { inner })
    }
}

impl From<nimloth_xdm::Document> for Document {
    fn from(inner: nimloth_xdm::Document) -> Self {
        Document { inner }
    }
}

impl fmt::Debug for Document {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.inner, f)
    }
}
