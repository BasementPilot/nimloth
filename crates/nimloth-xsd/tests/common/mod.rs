//! Helpers for the schema tests.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use nimloth_xdm::Document;
use nimloth_xml::{ParseOptions, parse_str};
use nimloth_xsd::{RootMode, Schema, Validation, ValidationOptions};

pub fn doc(text: &str) -> Document {
    parse_str(text, &ParseOptions::default()).unwrap_or_else(|e| panic!("{e}\n{text}"))
}

/// Wraps declarations in a schema without target namespace.
pub fn wrap(body: &str) -> String {
    format!(
        "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' xmlns:vc='http://www.w3.org/2007/XMLSchema-versioning'>{body}</xs:schema>"
    )
}

/// A schema for the namespace `urn:t` (prefix `t`), elements qualified.
pub fn wrap_t(body: &str) -> String {
    format!(
        "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' xmlns:t='urn:t' targetNamespace='urn:t' elementFormDefault='qualified'>{body}</xs:schema>"
    )
}

#[track_caller]
pub fn schema(body: &str) -> Schema {
    let text = if body.starts_with("<xs:schema") { body.to_owned() } else { wrap(body) };
    Schema::parse(&text).unwrap_or_else(|e| panic!("schema is rejected: {e}\n{body}"))
}

/// Checks that a schema is rejected for violating `rule`.
#[track_caller]
pub fn bad(body: &str, rule: &str) {
    let text = if body.starts_with("<xs:schema") { body.to_owned() } else { wrap(body) };
    match Schema::parse(&text) {
        Ok(_) => panic!("expected {rule}, but the schema is accepted:\n{body}"),
        Err(e) => {
            assert!(e.is("NMLT0006") || e.to_string().contains("NMLT0006"), "{e}");
            assert!(e.message().starts_with(rule), "expected {rule}: {e}");
        }
    }
}

pub fn assess(schema: &Schema, text: &str) -> Validation {
    schema.assess(&doc(text), &ValidationOptions::default()).unwrap()
}

#[track_caller]
pub fn ok(schema: &Schema, text: &str) -> Document {
    let v = assess(schema, text);
    if !v.is_valid() {
        let all: Vec<String> = v.violations().iter().map(ToString::to_string).collect();
        panic!("expected to be valid: {text}\n{}", all.join("\n"));
    }
    v.into_document().unwrap()
}

/// Checks that the first violation is of `rule`.
#[track_caller]
pub fn no(schema: &Schema, text: &str, rule: &str) {
    let v = assess(schema, text);
    match v.violations().first() {
        None => panic!("expected {rule}, but it is valid: {text}"),
        Some(v) => assert!(v.rule.starts_with(rule), "expected {rule}: {v}"),
    }
}

pub fn lax(schema: &Schema, text: &str) -> Validation {
    let options = ValidationOptions { root: RootMode::Lax, ..ValidationOptions::default() };
    schema.assess(&doc(text), &options).unwrap()
}
