//! Parsed XML documents.

use std::fmt;
use std::path::Path;

use pegnix_xdm::{Error, Node, PegnixCode, Result, WorkBudget};
use pegnix_xml::ParseOptions;

/// An immutable, parsed XML document. Cloning is cheap.
#[derive(Clone)]
pub struct Document {
    inner: pegnix_xdm::Document,
}

impl Document {
    /// Parses a document from a string.
    pub fn parse(text: &str) -> Result<Document> {
        Self::parse_with(text, &ParseOptions::default())
    }

    /// Parses a document from a string with explicit options.
    pub fn parse_with(text: &str, options: &ParseOptions) -> Result<Document> {
        pegnix_xml::parse_str(text, options).map(|inner| Document { inner })
    }

    /// Parses a document from bytes, detecting the encoding.
    pub fn parse_bytes(bytes: &[u8], options: &ParseOptions) -> Result<Document> {
        pegnix_xml::parse_document(bytes, options).map(|inner| Document { inner })
    }

    /// Like [`Document::parse_bytes`], with steps from `budget`, which can
    /// be shared with other work. It replaces the step limit and the
    /// cancellation token of the options.
    pub fn parse_within(bytes: &[u8], options: &ParseOptions, budget: &WorkBudget) -> Result<Document> {
        pegnix_xml::parse_document_within(bytes, options, budget).map(|inner| Document { inner })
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
    /// use pegnix::{Document, FileResolver, ParseOptions};
    ///
    /// // Entities and DTDs may come from this directory and nowhere else.
    /// let resolver = Arc::new(FileResolver::new("books")?);
    /// let options = ParseOptions { resolver: Some(resolver), ..ParseOptions::default() };
    /// let book = Document::from_file_with("books/book.xml", &options)?;
    /// # Ok::<(), pegnix::Error>(())
    /// ```
    pub fn from_file_with(path: impl AsRef<Path>, options: &ParseOptions) -> Result<Document> {
        let path = path.as_ref();
        let bytes = std::fs::read(path)
            .map_err(|e| Error::pegnix(PegnixCode::Resource, format!("cannot read {}: {e}", path.display())))?;
        if options.document_uri.is_some() {
            return Self::parse_bytes(&bytes, options);
        }
        let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let uri = pegnix_xdm::uri::file_path_to_uri(&absolute.display().to_string());
        let options = ParseOptions { document_uri: Some(uri), ..options.clone() };
        Self::parse_bytes(&bytes, &options)
    }

    /// The document node.
    pub fn root(&self) -> Node {
        self.inner.root()
    }

    /// Serializes the document as XML.
    pub fn to_xml(&self) -> String {
        pegnix_xml::serialize_node(&self.inner.root())
    }

    /// The underlying XDM tree.
    pub fn as_xdm(&self) -> &pegnix_xdm::Document {
        &self.inner
    }
}

impl From<pegnix_xdm::Document> for Document {
    fn from(inner: pegnix_xdm::Document) -> Self {
        Document { inner }
    }
}

impl fmt::Debug for Document {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.inner, f)
    }
}
