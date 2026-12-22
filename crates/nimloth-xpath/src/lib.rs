//! XPath 3.1 for Nimloth.
//!
//! The pipeline is: source text → [`lexer`] → [`parser`] → [`ast`] →
//! static analysis and constant folding (IR) → evaluation → XDM result.
//!
//! ```
//! use nimloth_xpath::{DynamicContext, StaticContext, compile};
//!
//! let expr = compile("for $x in 1 to 3 return $x * $x", &StaticContext::default()).unwrap();
//! let result = expr.evaluate(&DynamicContext::new()).unwrap();
//! let values: Vec<String> = result.iter().map(|i| i.string_value().unwrap()).collect();
//! assert_eq!(values, ["1", "4", "9"]);
//! ```
//!
//! Specification: <https://www.w3.org/TR/xpath-31/>.

#![forbid(unsafe_code)]
#![warn(missing_docs, missing_debug_implementations)]

pub mod ast;
mod compile;
mod eval;
mod expression;
pub mod lexer;
pub mod parser;
mod requirement;
pub mod static_context;
mod uses;

pub use eval::joint::{Branch, Joining, Together, weight};
pub use eval::parts::PartSink;
pub use eval::reading::PathReader;
pub use eval::{Documents, Focus, Host, SharedDocuments};
pub use expression::{
    CompiledExpression, DynamicContext, Evaluated, PreparedContext, ProgramContext, TraceHandler, Traces, compile,
    compile_within, function_uses,
};
pub use nimloth_functions::EvaluationLimits;
pub use requirement::{Requirement, Subject};
pub use static_context::StaticContext;
pub use uses::{FunctionUse, FunctionUseKind};

/// The examples in README.md are tests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
