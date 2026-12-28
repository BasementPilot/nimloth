//! XQuery and XPath Data Model 3.1 (XDM) for Nimloth.
//!
//! This crate is language-neutral: it knows nothing about XPath, XSLT or
//! XQuery syntax. It provides
//!
//! * [`Error`] — the structured diagnostic type shared by every Nimloth crate,
//! * [`QName`] — expanded qualified names,
//! * [`atomic`] — atomic values, the built-in atomic type hierarchy,
//!   casting, comparison and arithmetic,
//! * [`node`] — an arena-based immutable node store with stable identity
//!   and document order,
//! * [`Item`] and [`Sequence`] — the XDM value space,
//! * [`types`] — sequence types used by every language for type checks.
//!
//! Specification: <https://www.w3.org/TR/xpath-datamodel-31/>.

#![forbid(unsafe_code)]
#![warn(missing_docs, missing_debug_implementations)]

mod array;
pub mod atomic;
pub mod budget;
pub mod chars;
pub mod error;
pub mod function;
pub mod item;
mod map;
pub mod namespaces;
pub mod node;
pub mod qname;
pub mod schema;
pub mod sequence;
pub mod stack;
pub mod types;
pub mod uri;

pub use array::{Members, MembersIter, XdmArray};
pub use atomic::{AtomicType, AtomicValue, Decimal, Integer};
pub use budget::{CancellationToken, WorkBudget};
pub use chars::XmlVersion;
pub use error::{Error, ErrorCategory, LimitKind, Location, NimlothCode, Origin, Result, Span};
pub use function::{FunctionItem, drop_in_turn, drop_items, same_key};
pub use item::{Item, ItemIdentity};
pub use map::XdmMap;
pub use node::{
    AttributeType, Document, DocumentBuilder, LoneNode, Node, NodeEvent, NodeHandle, NodeKind, NodeSource, Resume,
    StartEvent, StreamHandle, StreamedDocument, Typing, UnparsedEntity,
};
pub use qname::QName;
pub use schema::{SchemaComponents, SchemaType};
pub use sequence::{Atoms, Sequence, SequenceIdentity};

/// The examples in README.md are tests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
