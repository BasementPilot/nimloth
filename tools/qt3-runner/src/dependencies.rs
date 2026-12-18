//! Deciding whether a test applies to Nimloth, for XPath 3.1 or XQuery 3.1.

use nimloth::{Node, XmlVersion};

use crate::catalog::{attr, children};

/// Why a test does not apply.
pub type Reason = String;

/// Optional features Nimloth does not provide (QT3 feature names).
const UNSUPPORTED_FEATURES: &[&str] = &["staticTyping", "xpath-1.0-compatibility", "remote_http", "olderSchemaVersion"];

/// Features Nimloth provides when an expression is compiled with a schema.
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

/// The version of XML that expressions follow in a test: 1.1 if it does not
/// apply to 1.0.
pub fn xml_version(node: &Node) -> XmlVersion {
    let only_later = |value: String| value.split_whitespace().all(|v| v == "1.1");
    let mut versions = children(node, "dependency")
        .filter(|d| attr(d, "type").is_some_and(|t| t == "xml-version"))
        .filter(|d| attr(d, "satisfied").is_none_or(|s| s != "false"))
        .filter_map(|d| attr(&d, "value"));
    if versions.any(only_later) { XmlVersion::V1_1 } else { XmlVersion::V1_0 }
}

/// The default language that a test depends on.
pub fn default_language(node: &Node) -> Option<String> {
    children(node, "dependency")
        .filter(|d| attr(d, "type").is_some_and(|t| t == "default-language"))
        .find_map(|d| attr(&d, "value"))
}

/// Checks the dependencies of a test case or test set. `xquery` is whether
/// the tests are run as queries.
pub fn check(node: &Node, xquery: bool) -> Result<(), Reason> {
    for dep in children(node, "dependency") {
        let kind = attr(&dep, "type").unwrap_or_default();
        let value = attr(&dep, "value").unwrap_or_default();
        let satisfied = attr(&dep, "satisfied").is_none_or(|s| s != "false");
        let supported = match kind.as_str() {
            "spec" if xquery => value.split_whitespace().any(query_applies),
            "spec" => value.split_whitespace().any(spec_applies),
            // XQuery has no namespace axis (§3.3.2.1).
            "feature" if value == "namespace-axis" => !xquery,
            "feature" if SCHEMA_FEATURES.contains(&value.as_str()) => satisfied,
            "feature" => !UNSUPPORTED_FEATURES.contains(&value.as_str()),
            "xml-version" => value.split_whitespace().any(|v| matches!(v, "1.0" | "1.0:5+" | "1.1")),
            "xsd-version" => value == "1.1",
            "language" => matches!(value.as_str(), "de" | "en" | "es" | "fr" | "it"),
            // The host says it.
            "default-language" => true,
            "unicode-normalization-form" => {
                matches!(value.as_str(), "NFC" | "NFD" | "NFKC" | "NFKD" | "FULLY-NORMALIZED")
            }
            // Tests pinned to an older Unicode version do not apply.
            "unicode-version" => nimloth::UNICODE_VERSION.starts_with(&format!("{value}.")),
            // Sequences Nimloth provides (others fall back to decimal digits).
            "format-integer-sequence" => {
                let mut tokens = "\u{661}\u{2460}\u{2474}\u{2488}\u{391}\u{3B1}\u{4E00}".chars();
                tokens.any(|token| value.chars().eq([token]))
            }
            // Years before year 1.
            "limits" => value == "year_lt_0",
            "calendar" | "collection-stability" | "directory-as-collection-uri" | "sax-dtd" => false,
            _ => true,
        };
        if supported != satisfied {
            return Err(format!("dependency {kind}={value} (satisfied={satisfied})"));
        }
    }
    Ok(())
}

/// Whether a `spec` token covers XQuery 3.1.
fn query_applies(token: &str) -> bool {
    matches!(token, "XQ31" | "XQ31+" | "XQ30+" | "XQ10+")
}

/// Whether a `spec` token covers XPath 3.1.
fn spec_applies(token: &str) -> bool {
    matches!(token, "XP31" | "XP31+" | "XP30+" | "XP20+" | "XP10+")
}
