//! External entities and DTDs of the documents of the suite.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use nimloth::{Document, FileResolver, ParseOptions, ResourceResolver, Result};

/// Reads files of the suite. Some of its documents name DTDs that are not
/// part of it; these stay unread.
struct Suite(FileResolver);

impl ResourceResolver for Suite {
    fn load(&self, uri: &str, public_id: Option<&str>) -> Result<Option<Vec<u8>>> {
        Ok(self.0.load(uri, public_id).unwrap_or_default())
    }
}

static RESOLVER: OnceLock<Arc<dyn ResourceResolver>> = OnceLock::new();

/// Allows entities in files below the suite's directory.
pub fn allow(suite: &Path) -> Result<()> {
    let _ = RESOLVER.set(Arc::new(Suite(FileResolver::new(suite)?)));
    Ok(())
}

/// The resolver, once [`allow`] was called.
pub fn resolver() -> Option<Arc<dyn ResourceResolver>> {
    RESOLVER.get().cloned()
}

/// The options for parsing documents of the suite.
pub fn options() -> ParseOptions {
    ParseOptions { resolver: resolver(), ..ParseOptions::default() }
}

/// Reads a document of the suite.
pub fn read(path: &Path) -> Result<Document> {
    Document::from_file_with(path, &options())
}

/// The same with a URI of its own.
pub fn read_as(path: &Path, uri: &str) -> Result<Document> {
    let options = ParseOptions { base_uri: Some(uri.to_owned()), document_uri: Some(uri.to_owned()), ..options() };
    Document::from_file_with(path, &options)
}
