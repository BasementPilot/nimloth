//! XPath and XQuery Functions and Operators 3.1 for Pegnix.
//!
//! This crate is shared by every Pegnix expression language. It provides
//!
//! * [`FunctionContext`] — what a function may observe of the dynamic
//!   context (focus, limits, collations),
//! * [`FunctionLibrary`] — a registry of functions keyed by expanded name
//!   and arity, open to host-defined extension functions,
//! * [`convert_argument`] — the function conversion rules,
//! * the built-in `fn:` library ([`FunctionLibrary::standard`]).
//!
//! Specification: <https://www.w3.org/TR/xpath-functions-31/>.

#![forbid(unsafe_code)]

mod builtins;
mod collation;
mod context;
mod conversion;
mod format;
mod json;
mod known;
mod languages;
mod library;
mod regex;
mod resources;
mod signature;
mod tailoring;
mod uca;
mod unicode;
mod zones;

pub use collation::Collation;
pub use context::{EvaluationLimits, FunctionContext};
pub use conversion::{CoercedFunction, convert_argument, strip_annotations};
pub use format::DecimalFormat;
pub use known::is_specified_function;
pub use library::{FunctionDefinition, FunctionLibrary, NativeClosure, NativeFunction};
pub use regex::SchemaPattern;
pub use resources::Resources;
pub use signature::{FunctionSignature, parse_sequence_type};
pub use unicode::UNICODE_VERSION;
