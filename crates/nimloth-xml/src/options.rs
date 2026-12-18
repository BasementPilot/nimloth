//! Parser configuration.

use std::fmt;
use std::sync::Arc;

use nimloth_xdm::{CancellationToken, WorkBudget};

use crate::resolver::ResourceResolver;

/// Options controlling parsing and its resource limits.
#[non_exhaustive]
#[derive(Clone)]
pub struct ParseOptions {
    /// Maximum element nesting depth.
    pub max_depth: usize,
    /// Maximum number of entity references expanded in one document.
    pub max_entity_expansions: usize,
    /// Maximum total size (bytes) of expanded entity replacement text,
    /// including external entities and DTDs.
    ///
    /// Default values of attributes may take as much, and 64 times the length
    /// of the document on top of it.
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
    /// Maximum number of steps (see [`WorkBudget`]); `err:XPDY0130` beyond.
    /// Unlimited (`u64::MAX`) by default.
    pub max_steps: u64,
    /// Cancels parsing from another thread (`nmlt:NMLT0008`).
    pub cancellation: Option<CancellationToken>,
    /// Whether elements know their lines (see [`nimloth_xdm::Node::line`]).
    pub line_numbers: bool,
    /// Whether references to entities that are not known are left out: those
    /// that are in no declaration that was read, although there may be one, and
    /// external ones that are not loaded. By default they are the error
    /// `nmlt:NMLT0002`, since the document lacks something without them;
    /// [`Document::skipped_entities`](nimloth_xdm::Document::skipped_entities)
    /// says which ones it lacks. Where a declaration is required, its absence
    /// stays an error.
    pub skip_unknown_entities: bool,
    /// Whether white space is left out in elements whose declaration in the DTD
    /// allows only elements there: the characters of the infoset with the
    /// property [element content whitespace], for which the data model has no
    /// text nodes (XDM 3.1 §6.7.3). The property is optional, and by default
    /// all text is kept, as the document then depends on less. Text in CDATA
    /// sections and by character references always stays.
    pub skip_element_whitespace: bool,
    /// Whether `xi:include` elements are replaced by what they refer to
    /// (XInclude 1.1), which `resolver` loads: other documents, parts of them
    /// that `element()` pointers and IDs identify, and texts. A document
    /// whose inclusions are wrong is the error `nmlt:NMLT0009`, and one that
    /// lacks a resource without having a fallback `nmlt:NMLT0004`. The limits
    /// for entities apply to inclusions, too. Where a document is checked
    /// against its DTD, that happens before; events are those of the document
    /// itself. The default is to leave the elements as they are.
    pub xinclude: bool,
    /// Whether elements that XInclude puts elsewhere get the attributes
    /// `xml:base` and `xml:lang`, where they would otherwise mean something
    /// else. That is so by default. Without it, [`base_uri`](nimloth_xdm::Node::base_uri)
    /// gives the same, but the document can be valid against a schema that does
    /// not know these attributes.
    pub xinclude_fixup: bool,
}

/// Every method sets one option and returns the rest unchanged.
impl ParseOptions {
    /// Sets [`max_depth`](Self#structfield.max_depth).
    #[must_use]
    pub fn max_depth(mut self, max_depth: usize) -> Self {
        self.max_depth = max_depth;
        self
    }

    /// Sets [`max_entity_expansions`](Self#structfield.max_entity_expansions).
    #[must_use]
    pub fn max_entity_expansions(mut self, max_entity_expansions: usize) -> Self {
        self.max_entity_expansions = max_entity_expansions;
        self
    }

    /// Sets [`max_expanded_bytes`](Self#structfield.max_expanded_bytes).
    #[must_use]
    pub fn max_expanded_bytes(mut self, max_expanded_bytes: usize) -> Self {
        self.max_expanded_bytes = max_expanded_bytes;
        self
    }

    /// Sets [`max_entity_nesting`](Self#structfield.max_entity_nesting).
    #[must_use]
    pub fn max_entity_nesting(mut self, max_entity_nesting: usize) -> Self {
        self.max_entity_nesting = max_entity_nesting;
        self
    }

    /// Sets [`document_uri`](Self#structfield.document_uri).
    #[must_use]
    pub fn document_uri(mut self, document_uri: impl Into<Option<String>>) -> Self {
        self.document_uri = document_uri.into();
        self
    }

    /// Sets [`base_uri`](Self#structfield.base_uri).
    #[must_use]
    pub fn base_uri(mut self, base_uri: impl Into<Option<String>>) -> Self {
        self.base_uri = base_uri.into();
        self
    }

    /// Sets [`resolver`](Self#structfield.resolver).
    #[must_use]
    pub fn resolver(mut self, resolver: Option<Arc<dyn ResourceResolver>>) -> Self {
        self.resolver = resolver;
        self
    }

    /// Sets [`max_steps`](Self#structfield.max_steps).
    #[must_use]
    pub fn max_steps(mut self, max_steps: u64) -> Self {
        self.max_steps = max_steps;
        self
    }

    /// Sets [`cancellation`](Self#structfield.cancellation).
    #[must_use]
    pub fn cancellation(mut self, cancellation: impl Into<Option<CancellationToken>>) -> Self {
        self.cancellation = cancellation.into();
        self
    }

    /// Sets [`line_numbers`](Self#structfield.line_numbers).
    #[must_use]
    pub fn line_numbers(mut self, line_numbers: bool) -> Self {
        self.line_numbers = line_numbers;
        self
    }

    /// Sets [`skip_unknown_entities`](Self#structfield.skip_unknown_entities).
    #[must_use]
    pub fn skip_unknown_entities(mut self, skip_unknown_entities: bool) -> Self {
        self.skip_unknown_entities = skip_unknown_entities;
        self
    }

    /// Sets [`skip_element_whitespace`](Self#structfield.skip_element_whitespace).
    #[must_use]
    pub fn skip_element_whitespace(mut self, skip_element_whitespace: bool) -> Self {
        self.skip_element_whitespace = skip_element_whitespace;
        self
    }

    /// Sets [`xinclude`](Self#structfield.xinclude).
    #[must_use]
    pub fn xinclude(mut self, xinclude: bool) -> Self {
        self.xinclude = xinclude;
        self
    }

    /// Sets [`xinclude_fixup`](Self#structfield.xinclude_fixup).
    #[must_use]
    pub fn xinclude_fixup(mut self, xinclude_fixup: bool) -> Self {
        self.xinclude_fixup = xinclude_fixup;
        self
    }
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
            max_steps: u64::MAX,
            cancellation: None,
            line_numbers: false,
            skip_unknown_entities: false,
            skip_element_whitespace: false,
            xinclude: false,
            xinclude_fixup: true,
        }
    }
}

impl ParseOptions {
    /// A budget with the steps and the cancellation token of the options.
    pub(crate) fn budget(&self) -> WorkBudget {
        WorkBudget::new(self.max_steps).with_cancellation(self.cancellation.clone())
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
            .field("max_steps", &self.max_steps)
            .field("skip_unknown_entities", &self.skip_unknown_entities)
            .field("skip_element_whitespace", &self.skip_element_whitespace)
            .field("xinclude", &self.xinclude)
            .field("xinclude_fixup", &self.xinclude_fixup)
            .finish()
    }
}
