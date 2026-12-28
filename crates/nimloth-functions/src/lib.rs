//! XPath and XQuery Functions and Operators 3.1 for Nimloth.
//!
//! This crate is shared by every Nimloth expression language. It provides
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
#![warn(missing_docs, missing_debug_implementations)]

mod builtins;
mod clock;
mod collation;
mod context;
mod conversion;
mod format;
mod grouping;
mod host;
mod hosting;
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

pub use builtins::hof::merge_sort;
pub use clock::Clock;
pub use collation::Collation;
pub use context::{EvaluationLimits, FunctionContext};
pub use conversion::{CoercedFunction, convert_argument, convert_builtin_argument, strip_annotations};
pub use format::DecimalFormat;
pub use grouping::Interner;
pub use host::{FunctionCall, FunctionHost, SharedFunctionHost};
pub use hosting::{
    RegexMatch, complete_output, find_matches, format_numeral, knows_language, option_value, output_normalization,
    read_output_map, read_output_parameters,
};
pub use known::is_specified_function;
pub use library::{
    FunctionDefinition, FunctionLibrary, HostCall, HostClosure, HostFunction, NativeClosure, NativeFunction,
};
pub use regex::SchemaPattern;
#[doc(hidden)]
#[cfg(windows)]
pub use resources::is_same_file;
pub use resources::{FileKey, file_keys, unusable_document};
pub use resources::{ModuleLoader, ResourceReader, Resources, Transformer, decode_text};
pub use signature::{FunctionSignature, parse_sequence_type};
pub use unicode::{UNICODE_VERSION, is_alphanumeric};

/// The examples in README.md are tests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
