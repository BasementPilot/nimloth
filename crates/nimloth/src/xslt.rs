//! Transformations with XSLT 3.0.
//!
//! ```
//! use nimloth::Document;
//! use nimloth::xslt::{Stylesheet, Transformation};
//!
//! let sheet = Document::parse(
//!     "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>
//!        <xsl:output omit-xml-declaration='yes'/>
//!        <xsl:template match='/'><sum><xsl:value-of select='sum(//n)'/></sum></xsl:template>
//!      </xsl:stylesheet>",
//! )?;
//! let sheet = Stylesheet::builder().compile(&sheet.root())?;
//! let source = Document::parse("<doc><n>1</n><n>2</n></doc>")?;
//! let results = Transformation::new(&sheet).source(source.root()).run().into_result()?;
//! assert_eq!(results.principal().serialize()?, "<sum>3</sum>");
//! # Ok::<(), nimloth::Error>(())
//! ```
//!
//! Documents and results can be larger than the memory if the stylesheet is
//! streamable:
//!
//! ```
//! use std::sync::Arc;
//!
//! use nimloth::xslt::{Stylesheet, Transformation};
//! use nimloth::{Document, Resources};
//!
//! let sheet = Document::parse(
//!     "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>
//!        <xsl:mode streamable='yes' on-no-match='shallow-copy'/>
//!        <xsl:template match='secret'/>
//!      </xsl:stylesheet>",
//! )?;
//! let sheet = Stylesheet::builder().compile(&sheet.root())?;
//! let mut resources = Resources::new();
//! resources.add_reader("urn:log", || Ok(Box::new(&b"<log><secret/><entry/></log>"[..])));
//! let outcome = Transformation::new(&sheet)
//!     .resources(Arc::new(resources))
//!     .source_uri("urn:log")
//!     .write_results(|_| Ok(Box::new(std::io::sink())))
//!     .run();
//! assert_eq!(outcome.streamed_documents(), 1);
//! assert!(outcome.into_result()?.principal().is_written());
//! # Ok::<(), nimloth::Error>(())
//! ```

pub use nimloth_xslt::{
    Message, Outcome, Profile, ProfileEntry, ProfileKind, ResultOpener, ResultTree, Results, Stylesheet,
    StylesheetBuilder, TransformFunction, Transformation,
};
