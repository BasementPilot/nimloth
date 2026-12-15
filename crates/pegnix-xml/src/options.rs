//! Parser configuration.

use std::fmt;
use std::sync::Arc;

use crate::resolver::ResourceResolver;

/// Options controlling parsing and its resource limits.
#[derive(Clone)]
pub struct ParseOptions {
    /// Maximum element nesting depth.
    pub max_depth: usize,
    /// Maximum number of entity references expanded in one document.
    pub max_entity_expansions: usize,
    /// Maximum total size (bytes) of expanded entity replacement text,
    /// including external entities and DTDs.
    pub max_expanded_bytes: usize,
    /// Maximum nesting of entity references within entity references.
    pub max_entity_nesting: usize,
    /// Document URI assigned to the resulting document node.
    pub document_uri: Option<String>,
    /// Base URI of the document node when it differs from the document
    /// URI (for example `fn:parse-xml`, which has no document URI).
    pub base_uri: Option<String>,
    /// Loads external entities and external DTD subsets. Without it, which
    /// is the default, they are never loaded.
    pub resolver: Option<Arc<dyn ResourceResolver>>,
}

impl Default for ParseOptions {
    fn default() -> Self {
        Self {
            max_depth: 4096,
            max_entity_expansions: 100_000,
            max_expanded_bytes: 16 * 1024 * 1024,
            max_entity_nesting: 32,
            document_uri: None,
            base_uri: None,
            resolver: None,
        }
    }
}

impl fmt::Debug for ParseOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParseOptions")
            .field("max_depth", &self.max_depth)
            .field("max_entity_expansions", &self.max_entity_expansions)
            .field("max_expanded_bytes", &self.max_expanded_bytes)
            .field("max_entity_nesting", &self.max_entity_nesting)
            .field("document_uri", &self.document_uri)
            .field("base_uri", &self.base_uri)
            .field("resolver", &self.resolver.is_some())
            .finish()
    }
}
