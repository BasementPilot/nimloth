//! Integration tests for Nimloth live in `tests/`; this library only hosts
//! shared helpers.

#![forbid(unsafe_code)]
#![allow(clippy::panic)]

use nimloth::{Document, Item, Result, XPath};

/// Loads a fixture from `tests/fixtures`.
pub fn fixture(name: &str) -> Document {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures").join(name);
    match Document::from_file(&path) {
        Ok(d) => d,
        Err(e) => panic!("cannot load fixture {}: {e}", path.display()),
    }
}

/// Evaluates `xpath` against `document`, rendering items as string values
/// (elements by their `id` attribute when present) separated by spaces.
pub fn eval(document: &Document, xpath: &str) -> Result<String> {
    let result = XPath::compile(xpath)?.evaluate(document)?;
    Ok(result
        .iter()
        .map(|item| match item {
            Item::Node(n) if n.kind() == nimloth::NodeKind::Attribute => n.string_value(),
            Item::Node(n) => match n.attribute(None, "id") {
                Some(id) => id.string_value(),
                None => match n.name() {
                    Some(name) => name.lexical(),
                    None => format!("#{}", n.kind().name()),
                },
            },
            Item::Atomic(a) => a.string_value(),
            other => other.describe(),
        })
        .collect::<Vec<_>>()
        .join(" "))
}

/// The examples of the user guide are tests.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/guide.md")]
struct Guide;
