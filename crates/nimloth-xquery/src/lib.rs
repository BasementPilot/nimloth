//! XQuery 3.1 for Nimloth.
//!
//! ```
//! use nimloth_xquery::{Execution, Query};
//!
//! # fn main() -> Result<(), nimloth_xdm::Error> {
//! let query = Query::parse(
//!     "declare variable $prices external;
//!      <sale>{
//!        for $p in $prices
//!        where $p > 10
//!        order by $p descending
//!        return <price>{$p}</price>
//!      }</sale>",
//! )?;
//! let prices = [8, 20, 35].into_iter().map(nimloth_xdm::AtomicValue::integer).map(nimloth_xdm::Item::Atomic).collect();
//! let result = Execution::new(&query).variable(nimloth_xdm::QName::local("prices"), prices).run()?;
//! assert_eq!(result.serialize()?, "<sale><price>35</price><price>20</price></sale>");
//! # Ok(())
//! # }
//! ```
//!
//! The expressions are those of `nimloth-xpath`, which parses, compiles and
//! evaluates them. This crate adds modules with their variables and
//! functions, schemas and validation, serialization options, and
//! `fn:load-xquery-module` ([`ModuleFunction`]).
//!
//! Nothing is read unless the host permits it: modules, schemas and documents
//! come from the [`Resources`](nimloth_functions::Resources) and from what is
//! registered with a [`QueryBuilder`].
//!
//! Specification: <https://www.w3.org/TR/xquery-31/>.

#![forbid(unsafe_code)]
#![warn(missing_docs, missing_debug_implementations)]

mod compile;
mod function;
mod home;
mod options;
mod program;
mod query;
mod run;
mod schemas;

pub use compile::decode;
pub use function::ModuleFunction;
pub use query::{Execution, Outcome, Query, QueryBuilder};

/// The examples in README.md are tests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
