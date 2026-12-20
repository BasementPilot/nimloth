//! Validation with ISO Schematron: rules about documents that an XML Schema
//! cannot state, with messages that people understand.
//!
//! ```
//! use nimloth::Document;
//! use nimloth::schematron::Schema;
//!
//! let schema = Schema::parse(
//!     "<schema xmlns='http://purl.oclc.org/dsdl/schematron' queryBinding='xslt2'>
//!        <pattern>
//!          <rule context='invoice'>
//!            <assert id='R1' test='@total = sum(line/@amount)'>The total is <value-of select='sum(line/@amount)'/>,
//!              not <value-of select='@total'/>.</assert>
//!          </rule>
//!        </pattern>
//!      </schema>",
//! )?;
//! let invoice = Document::parse("<invoice total='9'><line amount='3'/><line amount='4'/></invoice>")?;
//! let report = schema.validate(&invoice.root())?;
//! assert!(!report.is_valid());
//! assert_eq!(report.findings()[0].to_string(), "R1: The total is 7, not 9. (at /Q{}invoice[1])");
//!
//! // The same for other programs, in SVRL.
//! let svrl = Document::from(report.to_svrl()?);
//! assert!(svrl.to_xml().contains("<svrl:failed-assert"));
//! # Ok::<(), nimloth::Error>(())
//! ```
//!
//! [`Schema::from_file`] also reads what a schema includes, and
//! [`Schema::builder`] chooses a phase and where other documents come from.
//! Whoever writes a schema writes a program: limit what it may use with
//! [`Validation`] if you do not trust it.

pub use nimloth_schematron::{
    ALL_PHASES, ANY_PHASE, DEFAULT_PHASE, Finding, FindingKind, NAMESPACE, Note, Report, Rule, SVRL_NAMESPACE, Schema,
    SchemaBuilder, Validation,
};
