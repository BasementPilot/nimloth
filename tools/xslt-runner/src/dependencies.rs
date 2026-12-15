//! Whether a test applies to Pegnix.

use pegnix::{Node, XPath};

use crate::catalog::{attr, child, elements, local_name};

/// Optional features of XSLT 3.0 and of processors. `None` for features
/// that this list does not know.
fn feature(value: &str, streaming: bool) -> Option<bool> {
    Some(match value {
        "backwards_compatibility"
        | "dtd"
        | "dynamic_evaluation"
        | "higher_order_functions"
        | "HTML4"
        | "HTML5"
        | "namespace_axis"
        | "schema_aware"
        | "built_in_derived_types"
        | "serialization"
        | "XML_1.1"
        | "XPath_3.1"
        | "XSD_1.1"
        | "streaming-fallback"
        | "xsl-stylesheet-processing-instruction" => true,
        "streaming" => streaming,
        "disabling_output_escaping" | "xquery_invocation" => false,
        _ => return None,
    })
}

/// The digits one of numbering sequences, by their names.
const NUMBERINGS: [(&str, &str); 24] = [
    ("CIRCLED DIGIT ONE", "\u{2460}"),
    ("DOUBLE CIRCLED DIGIT ONE", "\u{24F5}"),
    ("DIGIT ONE FULL STOP", "\u{2488}"),
    ("PARENTHESIZED DIGIT ONE", "\u{2474}"),
    ("SUBSCRIPT ONE", "\u{2081}"),
    ("SUPERSCRIPT ONE", "\u{B9}"),
    ("TIBETAN DIGIT HALF ONE", "\u{F2A}"),
    ("ETHIOPIC DIGIT ONE", "\u{1369}"),
    ("DINGBAT NEGATIVE CIRCLED DIGIT ONE", "\u{2776}"),
    ("DINGBAT CIRCLED SANS-SERIF DIGIT ONE", "\u{2780}"),
    ("DINGBAT NEGATIVE CIRCLED SANS-SERIF DIGIT ONE", "\u{278A}"),
    ("PARENTHESIZED IDEOGRAPH ONE", "\u{3220}"),
    ("CIRCLED IDEOGRAPH ONE", "\u{3280}"),
    ("AEGEAN NUMBER ONE", "\u{10107}"),
    ("COPTIC EPACT DIGIT ONE", "\u{102E1}"),
    ("OLD ITALIC NUMERAL ONE", "\u{10320}"),
    ("RUMI DIGIT ONE", "\u{10E60}"),
    ("BRAHMI NUMBER ONE", "\u{11052}"),
    ("SINHALA ARCHAIC DIGIT ONE", "\u{111E1}"),
    ("MENDE KIKAKUI DIGIT ONE", "\u{1E8C7}"),
    ("COUNTING ROD UNIT DIGIT ONE", "\u{1D360}"),
    ("DIGIT ONE COMMA", "\u{1F102}"),
    ("GREEK SMALL LETTER ALPHA (TRADITIONAL)", "\u{3B1}"),
    ("GREEK SMALL LETTER ALPHA (ALPHABETIC)", "\u{3B1}"),
];

fn evaluate(expression: &str) -> Option<String> {
    let value = XPath::compile(expression).ok()?.evaluate_without_context().ok()?;
    value.first()?.string_value().ok()
}

/// Whether numbers of a range have their own characters in a sequence.
fn has_numbering(value: &str, range: &str) -> bool {
    let Some((_, token)) = NUMBERINGS.iter().find(|(name, _)| *name == value) else { return false };
    let Some((first, last)) = range.split_once(" to ") else { return false };
    [first, last].iter().all(|n| {
        let formatted = evaluate(&format!("format-integer({n}, '{token}')"));
        formatted.is_some_and(|text| !text.is_ascii())
    })
}

/// Whether numbers can be written in a language.
fn has_language(value: &str) -> bool {
    let word = evaluate(&format!("format-integer(2, 'w', '{value}')"));
    value.starts_with("en") || word.is_some_and(|word| word != "two")
}

fn satisfied(node: &Node, streaming: bool) -> Result<bool, String> {
    let value = attr(node, "value").unwrap_or_default();
    let kind = local_name(node);
    Ok(match kind.as_str() {
        "spec" => value.split_whitespace().any(|v| matches!(v, "XSLT10+" | "XSLT20+" | "XSLT30+" | "XSLT30")),
        "feature" => feature(&value, streaming).ok_or_else(|| format!("unknown feature {value}"))?,
        "default_language_for_numbering" => value == "en",
        "ordinal_scheme_name" => matches!(value.as_str(), "inflection" | "CLDR"),
        "combinations_for_numbering" => has_numbering(&value, &attr(node, "range").unwrap_or_default()),
        "languages_for_numbering" => has_language(&value),
        "supported_calendars_in_date_formatting_functions" => matches!(value.as_str(), "ISO" | "AD"),
        "default_calendar_in_date_formatting_functions" => matches!(value.as_str(), "ISO" | "AD"),
        "year_component_values" => true,
        "package_version_resolution" => value == "highest_version",
        "sweep_and_posture" => false,
        "maximum_number_of_decimal_digits" => true,
        "default_output_encoding" => value.eq_ignore_ascii_case("UTF-8"),
        "unparsed_text_encoding" => matches!(value.to_ascii_lowercase().as_str(), "utf-8" | "iso-8859-1"),
        "default_html_version" => value == "5",
        "detect_accumulator_cycles" | "enable_assertions" | "recognize_id_as_uri_fragment" => true,
        "ignore_doc_failure" => false,
        "additional_normalization_form" => {
            value.split_whitespace().all(|v| matches!(v, "support" | "NFD" | "NFKC" | "NFKD"))
        }
        "on-multiple-match" => value == "recover",
        // "Dependent on a certain Unicode version", says the schema of the catalog.
        "unicode-version" => pegnix::UNICODE_VERSION.starts_with(value.as_str()),
        "collation_uri" | "statically_known_collations" => value != "http://www.w3.org/xslts/collation/caseblind",
        _ => return Err(format!("unknown dependency {kind}")),
    })
}

/// Checks the dependencies of a test case or test set.
pub fn check(node: &Node, streaming: bool) -> Result<(), String> {
    let Some(dependencies) = child(node, "dependencies") else { return Ok(()) };
    for dependency in elements(&dependencies) {
        let wanted = !attr(&dependency, "satisfied").is_some_and(|s| matches!(s.trim(), "false" | "0"));
        if satisfied(&dependency, streaming)? != wanted {
            let value = attr(&dependency, "value").unwrap_or_default();
            return Err(format!("{} {value} (satisfied={wanted})", local_name(&dependency)));
        }
    }
    Ok(())
}
