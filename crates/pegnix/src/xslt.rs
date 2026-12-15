//! Transformations with XSLT 3.0.
//!
//! ```
//! use pegnix::Document;
//! use pegnix::xslt::{Stylesheet, Transformation};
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
//! # Ok::<(), pegnix::Error>(())
//! ```

pub use pegnix_xslt::{
    Message, Outcome, ResultTree, Results, Stylesheet, StylesheetBuilder, TransformFunction, Transformation,
};
