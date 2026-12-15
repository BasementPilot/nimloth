//! Deciding whether a test applies to Pegnix's XPath 3.1 configuration.

use pegnix::Node;

use crate::catalog::{attr, children};

/// Why a test does not apply.
pub type Reason = String;

/// Optional features Pegnix does not provide (QT3 feature names).
const UNSUPPORTED_FEATURES: &[&str] = &[
    "staticTyping",
    "namespace-axis",
    "xpath-1.0-compatibility",
    "fn-transform-XSLT",
    "fn-transform-XSLT30",
    "fn-load-xquery-module",
    "infoset-dtd",
    "remote_http",
    "olderSchemaVersion",
];

/// Features Pegnix provides when an expression is compiled with a schema.
/// Without one it behaves as a processor that is not schema-aware, so both
/// kinds of tests apply.
const SCHEMA_FEATURES: &[&str] = &["schemaImport", "schemaValidation", "schemaAware", "typedData"];

/// Whether the dependencies ask for a processor with (`Some(true)`) or
/// without (`Some(false)`) schema awareness.
pub fn schema_awareness(node: &Node) -> Option<bool> {
    children(node, "dependency")
        .filter(|d| attr(d, "value").is_some_and(|v| SCHEMA_FEATURES.contains(&v.as_str())))
        .map(|d| attr(&d, "satisfied").is_none_or(|s| s != "false"))
        .last()
}

/// Checks the dependencies of a test case or test set.
pub fn check(node: &Node) -> Result<(), Reason> {
    for dep in children(node, "dependency") {
        let kind = attr(&dep, "type").unwrap_or_default();
        let value = attr(&dep, "value").unwrap_or_default();
        let satisfied = attr(&dep, "satisfied").is_none_or(|s| s != "false");
        let supported = match kind.as_str() {
            "spec" => value.split_whitespace().any(spec_applies),
            "feature" if SCHEMA_FEATURES.contains(&value.as_str()) => satisfied,
            "feature" => !UNSUPPORTED_FEATURES.contains(&value.as_str()),
            "xml-version" => value.split_whitespace().any(|v| v.starts_with("1.0")),
            "xsd-version" => value == "1.1",
            "language" => matches!(value.as_str(), "de" | "en" | "es" | "fr" | "it"),
            "default-language" => value.starts_with("en"),
            // Pegnix implements NFC, NFD, NFKC and NFKD.
            "unicode-normalization-form" => matches!(value.as_str(), "NFC" | "NFD" | "NFKC" | "NFKD"),
            // Tests pinned to an older Unicode version do not apply.
            "unicode-version" => pegnix::UNICODE_VERSION.starts_with(&format!("{value}.")),
            // Sequences Pegnix provides (others fall back to decimal digits).
            "format-integer-sequence" => {
                matches!(value.as_str(), "\u{661}" | "\u{2460}" | "\u{2474}" | "\u{2488}" | "\u{391}" | "\u{3B1}")
            }
            "limits" | "calendar" | "collection-stability" | "directory-as-collection-uri" | "sax-dtd" => false,
            _ => true,
        };
        if supported != satisfied {
            return Err(format!("dependency {kind}={value} (satisfied={satisfied})"));
        }
    }
    Ok(())
}

/// Whether a `spec` token covers XPath 3.1.
fn spec_applies(token: &str) -> bool {
    matches!(token, "XP31" | "XP31+" | "XP30+" | "XP20+" | "XP10+")
}
