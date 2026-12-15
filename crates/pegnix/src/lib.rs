//! # Pegnix
//!
//! A standards-compliant XML processing platform written in pure Rust,
//! with zero third-party dependencies. *Born in Franconia. Forged in Rust.*
//!
//! This crate is the public facade: XML parsing, an XPath 3.1 engine with
//! the F&O 3.1 function library, and serialization (see `CONFORMANCE.md`
//! for what is supported and how it is tested).
//!
//! ```
//! use pegnix::{Document, XPath};
//!
//! fn main() -> Result<(), pegnix::Error> {
//!     let document = Document::parse(r#"<books><book price="42">Rust</book></books>"#)?;
//!
//!     let expression = XPath::compile("//book[@price > 20]")?;
//!     let result = expression.evaluate(&document)?;
//!
//!     for item in result.iter() {
//!         println!("{}", item.string_value()?);
//!     }
//!     Ok(())
//! }
//! ```
//!
//! Compiled expressions are immutable and reusable; external variables and
//! namespaces are declared with [`XPath::builder`]:
//!
//! ```
//! use pegnix::{Document, XPath};
//!
//! # fn main() -> Result<(), pegnix::Error> {
//! let document = Document::parse(
//!     r#"<l:books xmlns:l="https://example.org/library">
//!          <l:book price="10"/><l:book price="30"/>
//!        </l:books>"#,
//! )?;
//! let expression = XPath::builder()
//!     .namespace("lib", "https://example.org/library")?
//!     .variable("minimum")?
//!     .compile("count(//lib:book[@price > $minimum])")?;
//!
//! let result = expression.context().document(&document).variable("minimum", 20)?.evaluate()?;
//! assert_eq!(result.iter().next().map(|i| i.string_value()).transpose()?.as_deref(), Some("1"));
//! # Ok(())
//! # }
//! ```
//!
//! External resources (`fn:doc`, `fn:unparsed-text`, `fn:collection`,
//! environment variables) are available only when the host provides them:
//!
//! ```
//! use std::sync::Arc;
//! use pegnix::{Document, Resources, XPath};
//!
//! # fn main() -> Result<(), pegnix::Error> {
//! let mut resources = Resources::new();
//! resources.add_document("urn:example:prices", Document::parse("<p><v>3</v><v>4</v></p>")?.as_xdm().clone());
//! resources.add_text("urn:example:note", b"hello".to_vec());
//!
//! let expression = XPath::compile("sum(doc('urn:example:prices')//v) || unparsed-text('urn:example:note')")?;
//! let result = expression.context().resources(Arc::new(resources)).evaluate()?;
//! assert_eq!(result.iter().next().map(|i| i.string_value()).transpose()?.as_deref(), Some("7hello"));
//! # Ok(())
//! # }
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod document;
mod xpath;

pub use document::Document;
pub use pegnix_functions::{DecimalFormat, Resources, UNICODE_VERSION};
pub use pegnix_xdm::atomic::{DateTime, Duration};
pub use pegnix_xdm::node::Axis;
pub use pegnix_xdm::types::{ItemType, Occurrence, SequenceType};
pub use pegnix_xdm::uri;
pub use pegnix_xdm::{
    AtomicType, AtomicValue, Decimal, Error, ErrorCategory, Integer, Item, Location, Node, NodeKind, PegnixCode, QName,
    Result, Sequence, Span,
};
pub use pegnix_xdm::{FunctionItem, XdmArray, XdmMap};
pub use pegnix_xml::{Method, OutputParams, ParseOptions, serialize_adaptive, serialize_node, serialize_sequence};
pub use pegnix_xpath::EvaluationLimits;
pub use xpath::{Evaluation, Expression, XPath, XPathBuilder};

/// The Pegnix version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
