//! XSLT 3.0 for Nimloth.
//!
//! A [`Stylesheet`] is compiled once and can be used for any number of
//! transformations, also in several threads.
//!
//! ```
//! use nimloth_xslt::{Stylesheet, Transformation};
//!
//! let sheet = Stylesheet::parse(
//!     "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>
//!        <xsl:template match='/'><sum><xsl:value-of select='sum(//n)'/></sum></xsl:template>
//!      </xsl:stylesheet>",
//! )?;
//! let source = nimloth_xml::parse_str("<doc><n>1</n><n>2</n></doc>", &Default::default())?;
//! let results = Transformation::new(&sheet).source(source.root()).run().into_result()?;
//! assert!(results.principal().serialize()?.ends_with("<sum>3</sum>"));
//! # Ok::<(), nimloth_xdm::Error>(())
//! ```
//!
//! Specification: <https://www.w3.org/TR/xslt-30/>.

#![forbid(unsafe_code)]
#![warn(missing_docs, missing_debug_implementations)]

mod avt;
mod compile;
mod function;
mod functions;
mod home;
mod ir;
mod loader;
mod output;
mod run;
mod space;
mod syntax;
mod transform;
mod tree;

pub use function::TransformFunction;
pub use output::{ResultOpener, ResultTree};
pub use transform::{Message, Outcome, Results, Stylesheet, StylesheetBuilder, Transformation};

/// The examples in README.md are tests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
