//! Shared helpers for XPath tests.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![allow(dead_code)]

use nimloth_xdm::{Item, Result};
use nimloth_xpath::{DynamicContext, StaticContext, compile};

/// Evaluates without context and renders the result as space-separated
/// string values.
pub fn eval(source: &str) -> Result<String> {
    let expr = compile(source, &StaticContext::default())?;
    let result = expr.evaluate(&DynamicContext::new())?;
    Ok(result.iter().map(|i| i.string_value().unwrap()).collect::<Vec<_>>().join(" "))
}

/// Renders each result item as `type:value`.
pub fn eval_typed(source: &str) -> Result<String> {
    let expr = compile(source, &StaticContext::default())?;
    let result = expr.evaluate(&DynamicContext::new())?;
    Ok(result
        .iter()
        .map(|i| match i {
            Item::Atomic(a) => format!("{}:{}", a.atomic_type().local_name(), a.string_value()),
            Item::Node(n) => format!("{}()", n.kind().name()),
            other => other.describe(),
        })
        .collect::<Vec<_>>()
        .join(" "))
}

/// Asserts that evaluation fails with the given W3C error code.
#[track_caller]
pub fn assert_error(source: &str, code: &str) {
    match eval(source) {
        Ok(v) => panic!("{source}: expected error {code}, got {v:?}"),
        Err(e) => assert!(e.is(code), "{source}: expected {code}, got {e}"),
    }
}

/// Asserts an expression's rendered result.
#[track_caller]
pub fn assert_eval(source: &str, expected: &str) {
    match eval(source) {
        Ok(v) => assert_eq!(v, expected, "{source}"),
        Err(e) => panic!("{source}: unexpected error {e}"),
    }
}
