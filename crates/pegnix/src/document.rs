//! Parsed XML documents.

use std::fmt;
use std::path::Path;

use pegnix_xdm::{Error, Node, PegnixCode, Result};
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

    /// Reads and parses a file. The document URI is set to the path.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Document> {
        let path = path.as_ref();
        let bytes = std::fs::read(path)
            .map_err(|e| Error::pegnix(PegnixCode::Resource, format!("cannot read {}: {e}", path.display())))?;
        let options = ParseOptions { document_uri: Some(path.display().to_string()), ..ParseOptions::default() };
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
