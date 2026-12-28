//! The built-in function library, organized by F&O 3.1 chapter.

mod accessor;
mod aggregate;
mod arrays;
mod boolean;
mod context;
mod datetime;
mod error;
mod format;
pub(crate) mod hof;
pub(crate) mod json;
mod maps;
mod math;
mod misc;
mod node;
mod numeric;
mod qname;
mod regex;
pub(crate) mod resources;
mod sequence;
pub(crate) mod serialize;
mod string;
mod util;

use nimloth_xdm::{QName, namespaces};

use crate::library::{FunctionDefinition, FunctionLibrary, NativeFunction};
use crate::signature::{FunctionSignature, parse_sequence_type};

/// Registers every built-in function. Returns descriptions of signatures
/// that failed to register (always empty unless the tables are wrong,
/// which the unit tests verify).
pub(crate) fn register_all(library: &mut FunctionLibrary) -> Vec<String> {
    let mut r = Registrar { library, failures: Vec::new() };
    accessor::register(&mut r);
    accessor::register_resolve_uri(&mut r);
    aggregate::register(&mut r);
    boolean::register(&mut r);
    context::register(&mut r);
    datetime::register(&mut r);
    datetime::register_parse_ietf_date(&mut r);
    error::register(&mut r);
    format::register(&mut r);
    hof::register(&mut r);
    json::register(&mut r);
    maps::register(&mut r);
    arrays::register(&mut r);
    math::register(&mut r);
    misc::register(&mut r);
    node::register(&mut r);
    numeric::register(&mut r);
    qname::register(&mut r);
    regex::register(&mut r);
    resources::register(&mut r);
    sequence::register(&mut r);
    serialize::register(&mut r);
    string::register(&mut r);
    r.failures
}

/// Functions that look at no more than one item or member of their first
/// argument.
const CONSTANT_TIME: &[&str] = &[
    "fn:boolean",
    "fn:count",
    "fn:empty",
    "fn:exactly-one",
    "fn:exists",
    "fn:head",
    "fn:not",
    "fn:one-or-more",
    "fn:subsequence",
    "fn:tail",
    "fn:unordered",
    "fn:zero-or-one",
    "map:contains",
    "map:get",
    "map:size",
    "array:append",
    "array:get",
    "array:head",
    "array:put",
    "array:size",
    "array:subarray",
    "array:tail",
];

/// Functions that put an argument into their result as it is, and which one. A program that groups with `map:put`
/// does so with sequences that grow.
const STORING: &[(&str, usize)] = &[("map:put", 2), ("map:entry", 1), ("array:append", 1), ("array:put", 2)];

pub(crate) struct Registrar<'a> {
    library: &'a mut FunctionLibrary,
    failures: Vec<String>,
}

impl Registrar<'_> {
    fn build(&mut self, local: &str, params: &[&str], result: &str) -> Option<FunctionSignature> {
        let (prefix, namespace, local) = if let Some(l) = local.strip_prefix("math:") {
            ("math", namespaces::MATH, l)
        } else if let Some(l) = local.strip_prefix("map:") {
            ("map", namespaces::MAP, l)
        } else if let Some(l) = local.strip_prefix("array:") {
            ("array", namespaces::ARRAY, l)
        } else {
            ("fn", namespaces::FN, local)
        };
        let parsed: Option<Vec<_>> = params.iter().map(|p| parse_sequence_type(p)).collect();
        match (parsed, parse_sequence_type(result)) {
            (Some(params), Some(result)) => {
                Some(FunctionSignature::new(QName::with_prefix(Some(prefix), Some(namespace), local), params, result))
            }
            _ => {
                self.failures.push(format!("fn:{local}: unparsable signature"));
                None
            }
        }
    }

    fn insert(&mut self, mut definition: FunctionDefinition) {
        if CONSTANT_TIME.contains(&definition.name().lexical().as_str()) {
            definition = definition.constant_time();
        }
        if let Some((_, argument)) = STORING.iter().find(|(name, _)| *name == definition.name().lexical().as_str()) {
            definition = definition.storing(*argument);
        }
        let name = definition.signature().to_string();
        if let Err(e) = self.library.register(definition) {
            self.failures.push(format!("{name}: {e}"));
        }
    }

    /// Registers a function that does not depend on the focus.
    pub(crate) fn add(&mut self, local: &str, params: &[&str], result: &str, f: NativeFunction) {
        if let Some(sig) = self.build(local, params, result) {
            self.insert(FunctionDefinition::new(sig, f));
        }
    }

    /// Registers a function that reads the focus.
    pub(crate) fn add_focus(&mut self, local: &str, params: &[&str], result: &str, f: NativeFunction) {
        if let Some(sig) = self.build(local, params, result) {
            self.insert(FunctionDefinition::new(sig, f).focus_dependent());
        }
    }

    /// Registers a function that uses the dynamic context (clock,
    /// implicit timezone, traces) but not the focus, so that it is not called
    /// when compiling.
    pub(crate) fn add_context(&mut self, local: &str, params: &[&str], result: &str, f: NativeFunction) {
        if let Some(sig) = self.build(local, params, result) {
            self.insert(FunctionDefinition::new(sig, f).context_dependent());
        }
    }

    /// Registers a variadic function (the last parameter repeats).
    pub(crate) fn add_variadic(&mut self, local: &str, params: &[&str], result: &str, f: NativeFunction) {
        if let Some(mut sig) = self.build(local, params, result) {
            sig.variadic = true;
            self.insert(FunctionDefinition::new(sig, f));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_library_registers_cleanly() {
        let mut library = FunctionLibrary::new();
        let failures = register_all(&mut library);
        assert!(failures.is_empty(), "{failures:?}");
        assert!(library.iter().count() > 80);
    }
}
