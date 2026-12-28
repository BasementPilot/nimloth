//! # Nimloth
//!
//! A zero-dependency XML processing engine written in pure Rust,
//! targeting XPath 3.1, XSLT 3.0 and XQuery 3.1. *Born in Franconia. Forged in Rust.*
//!
//! This crate is the public facade: XML parsing, an XPath 3.1 engine with
//! the F&O 3.1 function library, XML Schema 1.1, XSLT 3.0 (module `xslt`),
//! XQuery 3.1 (module `xquery`), ISO Schematron (module `schematron`) and serialization (see `CONFORMANCE.md` for what is
//! supported and how it is tested).
//!
//! # Features
//!
//! All are on by default. Without any, there are XML and XPath:
//! `nimloth = { version = "…", default-features = false }`.
//!
//! - `xsd`: XML Schema
//! - `xslt`: stylesheets, and `fn:transform`; needs `xsd`
//! - `xquery`: queries, and `fn:load-xquery-module`; needs `xsd`
//! - `schematron`: rules; needs `xslt`
//!
//! ```
//! use nimloth::{Document, XPath};
//!
//! fn main() -> Result<(), nimloth::Error> {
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
//! use nimloth::{Document, XPath};
//!
//! # fn main() -> Result<(), nimloth::Error> {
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
//! use nimloth::{Document, Resources, XPath};
//!
//! # fn main() -> Result<(), nimloth::Error> {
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
//!
//! Documents can be validated against an XML Schema, and expressions can
//! use its types and declarations:
//!
#![cfg_attr(feature = "xsd", doc = "```")]
#![cfg_attr(not(feature = "xsd"), doc = "```ignore")]
//! use nimloth::{Document, Schema, XPath};
//!
//! # fn main() -> Result<(), nimloth::Error> {
//! let schema = Schema::parse(
//!     r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
//!          <xs:simpleType name="price">
//!            <xs:restriction base="xs:decimal"><xs:minInclusive value="0"/></xs:restriction>
//!          </xs:simpleType>
//!          <xs:element name="prices">
//!            <xs:complexType><xs:sequence>
//!              <xs:element name="p" type="price" maxOccurs="unbounded"/>
//!            </xs:sequence></xs:complexType>
//!          </xs:element>
//!        </xs:schema>"#,
//! )?;
//! let typed = schema.validate(&Document::parse("<prices><p>9.5</p><p>10</p></prices>")?)?;
//! let expression = XPath::builder().schema(&schema).compile("max(//element(*, price))")?;
//! assert_eq!(expression.evaluate(&typed)?.first().map(|i| i.string_value()).transpose()?.as_deref(), Some("10"));
//!
//! let invalid = schema.validate(&Document::parse("<prices><p>-1</p></prices>")?);
//! assert_eq!(invalid.map_err(|e| e.code().local_name().to_owned()).err().as_deref(), Some("NMLT0007"));
//! # Ok(())
//! # }
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs, missing_debug_implementations)]

mod document;
#[cfg(feature = "xsd")]
mod schema;
#[cfg(feature = "schematron")]
pub mod schematron;
#[cfg(feature = "schematron")]
mod validator;
mod xpath;
#[cfg(feature = "xquery")]
pub mod xquery;
#[cfg(feature = "xslt")]
pub mod xslt;

pub use document::{Document, DtdValidation};
pub use nimloth_functions::{
    DecimalFormat, FunctionCall, FunctionHost, Resources, SharedFunctionHost, UNICODE_VERSION,
};
pub use nimloth_xdm::atomic::{DateTime, Duration};
pub use nimloth_xdm::node::Axis;
pub use nimloth_xdm::types::{ItemType, KindTest, NodeNameTest, Occurrence, SequenceType};
pub use nimloth_xdm::uri;
pub use nimloth_xdm::{
    AtomicType, AtomicValue, Decimal, Error, ErrorCategory, Integer, Item, LimitKind, Location, NimlothCode, Node,
    NodeKind, QName, Result, Sequence, Span,
};
pub use nimloth_xdm::{CancellationToken, WorkBudget, XmlVersion};
pub use nimloth_xdm::{FunctionItem, XdmArray, XdmMap};
pub use nimloth_xdm::{NodeEvent, NodeSource, StartEvent, StreamedDocument};
#[doc(hidden)]
pub use nimloth_xml::text_as_bytes;
pub use nimloth_xml::{
    DocumentReader, DtdViolation, FileResolver, Method, OutputParams, ParseOptions, ResourceResolver,
    serialize_adaptive, serialize_node, serialize_sequence, serialize_to_bytes,
};
pub use nimloth_xpath::{EvaluationLimits, FunctionUse, FunctionUseKind};
#[cfg(feature = "xsd")]
pub use nimloth_xsd::{Annotation, ComponentKind, RootMode, ValidationOptions, Violation};
#[cfg(feature = "xsd")]
pub use schema::{Schema, SchemaBuilder, Validation};
#[cfg(feature = "schematron")]
pub use validator::{Problem, ProblemCause, ValidationReport, Validator};
pub use xpath::{Evaluation, Expression, XPath, XPathBuilder};

/// What the language server of the program `nimloth` needs to know. It is not a part of the promised interface.
#[cfg(feature = "xslt")]
#[doc(hidden)]
pub mod editor {
    pub use nimloth_functions::FunctionSignature;
    pub use nimloth_xdm::chars::{is_name_char, is_name_start_char};
    pub use nimloth_xml::decode_document;
    pub use nimloth_xslt::vocabulary;

    /// The functions that all languages have.
    pub fn functions() -> Vec<FunctionSignature> {
        nimloth_functions::FunctionLibrary::standard().iter().map(|f| f.signature().clone()).collect()
    }
}

/// The Nimloth version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The examples in README.md are tests.
#[cfg(all(doctest, feature = "xsd", feature = "xslt", feature = "xquery", feature = "schematron"))]
#[doc = include_str!("../README.md")]
struct Readme;
