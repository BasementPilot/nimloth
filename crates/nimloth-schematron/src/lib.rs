//! ISO Schematron (ISO/IEC 19757-3) for Nimloth.
//!
//! A [`Schema`] is compiled once and can validate any number of documents,
//! also in several threads.
//!
//! ```
//! use nimloth_schematron::Schema;
//!
//! let schema = Schema::parse(
//!     "<schema xmlns='http://purl.oclc.org/dsdl/schematron' queryBinding='xslt2'>
//!        <pattern>
//!          <rule context='order'>
//!            <assert test='sum(item/@price) le 100' id='max'>An order costs at most 100,
//!              not <value-of select='sum(item/@price)'/>.</assert>
//!          </rule>
//!        </pattern>
//!      </schema>",
//! )?;
//! let order = nimloth_xml::parse_str("<order><item price='70'/><item price='50'/></order>", &Default::default())?;
//! let report = schema.validate(&order.root())?;
//! assert!(!report.is_valid());
//! assert_eq!(report.findings()[0].message(), "An order costs at most 100, not 120.");
//! assert_eq!(report.findings()[0].id(), Some("max"));
//! # Ok::<(), nimloth_xdm::Error>(())
//! ```
//!
//! Rules are expressions of XPath and patterns of XSLT, so a schema becomes
//! stylesheets in memory, one for each pattern (ADR 0033).

#![forbid(unsafe_code)]
#![warn(missing_docs, missing_debug_implementations)]

mod load;
mod model;
mod report;
mod schema;
mod sheet;

pub use report::{Finding, FindingKind, Note, Report, Rule};
pub use schema::{Schema, SchemaBuilder, Validation};

/// The namespace of Schematron schemas.
pub const NAMESPACE: &str = "http://purl.oclc.org/dsdl/schematron";
/// The namespace of SVRL reports.
pub const SVRL_NAMESPACE: &str = "http://purl.oclc.org/dsdl/svrl";
/// The phase with all patterns.
pub const ALL_PHASES: &str = "#ALL";
/// The phase that the schema names as its default, or all patterns.
pub const DEFAULT_PHASE: &str = "#DEFAULT";
/// The phase whose condition, its attribute `when`, holds for the document.
pub const ANY_PHASE: &str = "#ANY";

/// The examples in README.md are tests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
