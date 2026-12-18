//! Evaluating the assertions about results.

use std::path::Path;

use nimloth::xslt::{Outcome, ResultTree};
use nimloth::{AtomicValue, Error, Item, Method, Node, NodeKind, QName, Sequence, XPath};

use crate::canonical::{Comparison, fragment, write};
use crate::catalog::{attr, elements, is, local_name, namespaces, qname};

/// The verdict of an assertion.
pub enum Verdict {
    Pass,
    Fail(String),
    Unsupported(String),
}

/// What a test yielded.
pub struct Yield<'a> {
    /// The outcome, or the static error.
    pub outcome: Result<&'a Outcome, &'a Error>,
    pub warnings: usize,
    pub directory: &'a Path,
    /// The URI of the principal result.
    pub output_uri: Option<&'a str>,
    /// The name of a variable for the result.
    pub variable: Option<String>,
    /// Whether the result is looked at as it is serialized.
    pub serialized: bool,
    /// The schema of the environment.
    pub schema: Option<nimloth::Schema>,
}

impl Yield<'_> {
    fn error(&self) -> Option<&Error> {
        match self.outcome {
            Ok(outcome) => outcome.result().err(),
            Err(e) => Some(e),
        }
    }

    fn principal(&self) -> Option<&ResultTree> {
        self.outcome.ok().and_then(|o| o.result().ok()).map(nimloth::xslt::Results::principal)
    }
}

fn verdict(ok: bool, message: impl FnOnce() -> String) -> Verdict {
    if ok { Verdict::Pass } else { Verdict::Fail(message()) }
}

/// Cuts long texts.
fn short(text: &str) -> String {
    if text.chars().count() <= 1500 {
        return text.to_owned();
    }
    text.chars().take(1500).collect::<String>() + "..."
}

fn is_unsupported(error: &Error) -> bool {
    error.code().local_name() == "NMLT0002"
}

/// Evaluates an assertion about a test.
pub fn evaluate(assertion: &Node, results: &Yield<'_>) -> Verdict {
    // What Nimloth does not support counts neither as pass nor as failure,
    // whatever the expected result is.
    if let Some(e) = results.error().filter(|e| is_unsupported(e)) {
        return Verdict::Unsupported(e.to_string());
    }
    evaluate_on(assertion, results, results.principal())
}

fn evaluate_on(assertion: &Node, results: &Yield<'_>, tree: Option<&ResultTree>) -> Verdict {
    let name = local_name(assertion);
    match name.as_str() {
        "any-of" => {
            let mut failures = Vec::new();
            let mut unsupported = false;
            for a in elements(assertion) {
                match evaluate_on(&a, results, tree) {
                    Verdict::Pass => return Verdict::Pass,
                    Verdict::Fail(m) => failures.push(m),
                    Verdict::Unsupported(m) => {
                        unsupported = true;
                        failures.push(m);
                    }
                }
            }
            let message = format!("none of: {}", failures.join(" | "));
            if unsupported { Verdict::Unsupported(message) } else { Verdict::Fail(message) }
        }
        "all-of" => {
            for a in elements(assertion) {
                let v = evaluate_on(&a, results, tree);
                if !matches!(v, Verdict::Pass) {
                    return v;
                }
            }
            Verdict::Pass
        }
        "not" => match elements(assertion).next().map(|a| evaluate_on(&a, results, tree)) {
            Some(Verdict::Pass) => Verdict::Fail("negated assertion passed".into()),
            Some(Verdict::Fail(_)) => Verdict::Pass,
            Some(other) => other,
            None => Verdict::Unsupported("empty not".into()),
        },
        "error" => error(assertion, results),
        "assert-message" => {
            let Some(outcome) = results.outcome.ok() else { return unexpected(results) };
            let Some(inner) = elements(assertion).next() else { return Verdict::Pass };
            let mut failures = Vec::new();
            for message in outcome.messages() {
                match on_value(&inner, &Sequence::one(Item::Node(message.content().clone())), None, results) {
                    Verdict::Pass => return Verdict::Pass,
                    Verdict::Fail(m) | Verdict::Unsupported(m) => failures.push(m),
                }
            }
            Verdict::Fail(format!("no message of {}: {}", outcome.messages().len(), failures.join(" | ")))
        }
        "assert-warning" => {
            let count = results.warnings + results.outcome.map_or(0, |o| o.warnings().len());
            verdict(count > 0, || "there was no warning".to_owned())
        }
        "assert-result-document" => {
            let Some(Ok(all)) = results.outcome.ok().map(Outcome::result) else { return unexpected(results) };
            let uri = attr(assertion, "uri").unwrap_or_default();
            let absolute = results.output_uri.and_then(|b| nimloth::uri::resolve(b, &uri)).unwrap_or(uri);
            let Some(tree) = all.secondary().iter().find(|t| t.uri() == Some(absolute.as_str())) else {
                let known: Vec<&str> = all.secondary().iter().filter_map(ResultTree::uri).collect();
                return Verdict::Fail(format!("there is no result {absolute}, only {known:?}"));
            };
            for inner in elements(assertion) {
                let v = evaluate_on(&inner, results, Some(tree));
                if !matches!(v, Verdict::Pass) {
                    return v;
                }
            }
            Verdict::Pass
        }
        // Some are found before anything is written.
        "assert-serialization-error" if results.error().is_some_and(|e| e.code().local_name().starts_with("SE")) => {
            error(assertion, results)
        }
        _ => match tree {
            Some(tree) => on_tree(&name, assertion, tree, results),
            None => unexpected(results),
        },
    }
}

fn unexpected(results: &Yield<'_>) -> Verdict {
    match results.error() {
        Some(e) => Verdict::Fail(format!("unexpected error {e}")),
        None => Verdict::Fail("there is no result".to_owned()),
    }
}

/// `error`
fn error(assertion: &Node, results: &Yield<'_>) -> Verdict {
    let expected = attr(assertion, "code").unwrap_or_else(|| "*".to_owned());
    let serialization;
    let error = match (results.error(), results.principal()) {
        (Some(e), _) => e,
        (None, Some(tree)) if results.serialized || expected.starts_with("SE") => match serialize(tree) {
            Err(e) => {
                serialization = e;
                &serialization
            }
            Ok(text) => return Verdict::Fail(format!("expected error {expected}, got {}", short(&text))),
        },
        (None, tree) => {
            let text = tree.and_then(|t| serialize(t).ok()).unwrap_or_default();
            return Verdict::Fail(format!("expected error {expected}, got {}", short(&text)));
        }
    };
    if is_unsupported(error) {
        return Verdict::Unsupported(error.to_string());
    }
    let matches = expected.split_whitespace().any(|code| code == "*" || error_matches(assertion, error.code(), code));
    verdict(matches, || format!("expected error {expected}, got {error}"))
}

/// Whether an error code is the expected one: a local name in the `err`
/// namespace, or another QName.
fn error_matches(node: &Node, actual: &QName, expected: &str) -> bool {
    if expected.contains([':', '{']) {
        return *actual == qname(node, expected);
    }
    actual.local_name() == expected
}

/// The text that a result is serialized to.
fn serialize(tree: &ResultTree) -> Result<String, Error> {
    // The encoding matters for what can be represented.
    let bytes = tree.to_bytes()?;
    let text = tree.serialize()?;
    Ok(if bytes.starts_with(&[0xef, 0xbb, 0xbf]) { format!("\u{feff}{text}") } else { text })
}

fn on_tree(name: &str, assertion: &Node, tree: &ResultTree, results: &Yield<'_>) -> Verdict {
    match name {
        "serialization-matches" | "assert-serialization" | "assert-serialization-error" => {
            let text = serialize(tree);
            match (name, text) {
                ("assert-serialization-error", Err(e)) => {
                    let code = attr(assertion, "code").unwrap_or_else(|| "*".to_owned());
                    verdict(code == "*" || error_matches(assertion, e.code(), &code), || {
                        format!("expected serialization error {code}, got {e}")
                    })
                }
                (_, Err(e)) if is_unsupported(&e) => Verdict::Unsupported(e.to_string()),
                ("assert-serialization-error", Ok(text)) => {
                    Verdict::Fail(format!("expected a serialization error, got {}", short(&text)))
                }
                (_, Err(e)) => Verdict::Fail(format!("serialization failed: {e}")),
                ("serialization-matches", Ok(text)) => matches(assertion, &text, results),
                (_, Ok(text)) => serialization(assertion, &text, tree, results),
            }
        }
        _ => on_value(assertion, tree.value(), Some(tree), results),
    }
}

fn expected_text(assertion: &Node, results: &Yield<'_>) -> Result<String, String> {
    match attr(assertion, "file") {
        Some(file) => {
            let path = results.directory.join(&file);
            let bytes = std::fs::read(&path).map_err(|e| format!("cannot read {file}: {e}"))?;
            match String::from_utf8(bytes) {
                Ok(text) => Ok(text.replace("\r\n", "\n")),
                Err(_) => {
                    // Another encoding; XML says which.
                    let document = crate::catalog::read(&path).map_err(|e| format!("cannot read {file}: {e}"))?;
                    Ok(document.to_xml())
                }
            }
        }
        None => Ok(assertion.string_value()),
    }
}

fn matches(assertion: &Node, text: &str, results: &Yield<'_>) -> Verdict {
    let pattern = match expected_text(assertion, results) {
        Ok(pattern) => pattern,
        Err(e) => return Verdict::Unsupported(e),
    };
    let flags = attr(assertion, "flags").unwrap_or_default();
    let compiled = XPath::builder()
        .variable("text")
        .and_then(|b| b.variable("re"))
        .and_then(|b| b.variable("flags"))
        .and_then(|b| b.compile("matches($text, $re, $flags)"));
    let value = compiled.and_then(|c| {
        c.context()
            .variable("text", text)?
            .variable("re", pattern.as_str())?
            .variable("flags", flags.as_str())?
            .evaluate()
    });
    match value {
        Ok(v) => verdict(matches!(v.as_slice(), [Item::Atomic(AtomicValue::Boolean(true))]), || {
            format!("the serialization does not match {pattern}: {}", short(text))
        }),
        Err(e) => Verdict::Fail(format!("serialization-matches: {e}")),
    }
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `assert-serialization`: differences that conforming serializers may have
/// do not count.
fn serialization(assertion: &Node, text: &str, tree: &ResultTree, results: &Yield<'_>) -> Verdict {
    let expected = match expected_text(assertion, results) {
        Ok(expected) => expected,
        Err(e) => return Verdict::Unsupported(e),
    };
    let method = match attr(assertion, "method").as_deref() {
        Some("xml" | "xml-fragment" | "xhtml") => Method::Xml,
        Some("html") => Method::Html,
        Some("text") => Method::Text,
        _ => tree.output_params().method,
    };
    let equal = text == expected
        || text.trim() == expected.trim()
        || match method {
            Method::Xml | Method::Xhtml => {
                let comparison = Comparison { ignore_prefixes: is(assertion, "ignore-prefixes", "true") };
                let version = attr(assertion, "xml-version");
                let canonical = |text: &str| fragment(text, version.as_deref()).map(|nodes| write(&nodes, comparison));
                canonical(text).is_some_and(|a| Some(a) == canonical(&expected))
            }
            // Whitespace is only equivalent where HTML says so, but the
            // expected results come from processors that indent otherwise.
            Method::Html => collapse(&text.replace("> <", "><")) == collapse(&expected.replace("> <", "><")),
            _ => false,
        };
    verdict(equal, || format!("expected the serialization {}\n     got {}", short(&expected), short(text)))
}

fn describe(result: &Sequence) -> String {
    let parts: Vec<String> = result.iter().take(10).map(nimloth::serialize_adaptive).collect();
    short(&parts.join(", "))
}

/// Evaluates an XPath expression about a result.
fn check(assertion: &Node, expression: &str, result: &Sequence, results: &Yield<'_>) -> Result<bool, Error> {
    let mut builder = XPath::builder().variable("result")?;
    if let Some(variable) = results.variable.as_deref().filter(|v| *v != "result") {
        builder = builder.variable(variable)?;
    }
    for (prefix, uri) in namespaces(assertion) {
        if !prefix.is_empty() && prefix != "xml" {
            builder = builder.namespace(&prefix, &uri)?;
        }
    }
    if let Some(schema) = &results.schema {
        builder = builder.schema(schema);
    }
    let compiled = builder.compile(expression)?;
    let mut evaluation = compiled.context().variable("result", result.clone())?;
    if let Some(variable) = results.variable.as_deref().filter(|v| *v != "result") {
        evaluation = evaluation.variable(variable, result.clone())?;
    }
    if let [item] = result.as_slice() {
        evaluation = evaluation.item(item.clone());
    }
    evaluation.evaluate()?.effective_boolean_value()
}

/// The document that the serialization of nodes makes.
fn in_document(result: &Sequence) -> Result<Sequence, Error> {
    let compiled = XPath::builder().variable("r")?.compile("parse-xml-fragment(string-join($r ! serialize(.)))")?;
    compiled.context().variable("r", result.clone())?.evaluate()
}

/// Assertions about a value. A tree is only there for results.
fn on_value(assertion: &Node, result: &Sequence, tree: Option<&ResultTree>, results: &Yield<'_>) -> Verdict {
    let name = local_name(assertion);
    let text = assertion.string_value();
    let fail = || format!("{name} '{}' failed; result {}", text.trim(), describe(result));
    let checked = |expression: &str| match check(assertion, expression, result, results) {
        Ok(ok) => verdict(ok, fail),
        Err(e) if is_unsupported(&e) => Verdict::Unsupported(e.to_string()),
        Err(e) => Verdict::Fail(format!("{name} '{}' raised {e}; result {}", text.trim(), describe(result))),
    };
    match name.as_str() {
        "any-of" => {
            let all: Vec<Verdict> = elements(assertion).map(|a| on_value(&a, result, tree, results)).collect();
            verdict(all.iter().any(|v| matches!(v, Verdict::Pass)), fail)
        }
        "all-of" => {
            let all: Vec<Verdict> = elements(assertion).map(|a| on_value(&a, result, tree, results)).collect();
            verdict(all.iter().all(|v| matches!(v, Verdict::Pass)), fail)
        }
        // Where no tree was built, the nodes are looked at within a document.
        "assert"
            if tree.is_some() && result.iter().any(|i| i.as_node().is_some_and(|n| n.kind() == NodeKind::Element)) =>
        {
            match in_document(result) {
                Ok(document) => match check(assertion, &text, &document, results) {
                    Ok(ok) => verdict(ok, fail),
                    Err(e) => Verdict::Fail(format!("{name} '{}' raised {e}", text.trim())),
                },
                Err(e) => Verdict::Fail(format!("there is no document for the result: {e}")),
            }
        }
        "assert" => checked(&text),
        "assert-true" => verdict(matches!(result.as_slice(), [Item::Atomic(AtomicValue::Boolean(true))]), fail),
        "assert-false" => verdict(matches!(result.as_slice(), [Item::Atomic(AtomicValue::Boolean(false))]), fail),
        "assert-empty" => verdict(result.is_empty(), fail),
        "assert-count" => verdict(text.trim().parse::<usize>().is_ok_and(|n| n == result.len()), fail),
        "assert-eq" => checked(&format!("$result = ({text})")),
        "assert-deep-eq" => checked(&format!("deep-equal($result, ({text}))")),
        "assert-type" => checked(&format!("$result instance of {text}")),
        "assert-permutation" => checked(&format!(
            "let $e := ({text}) return count($e) = count($result) and \
             (every $i in $e satisfies some $j in $result satisfies deep-equal($i, $j))"
        )),
        "assert-string-value" => {
            let values: Result<Vec<String>, Error> = result.iter().map(Item::string_value).collect();
            let actual = match values {
                Ok(values) => values.join(" "),
                Err(e) => return Verdict::Fail(format!("assert-string-value: {e}")),
            };
            let exact = is(assertion, "normalize-space", "false");
            verdict(if exact { actual == text } else { collapse(&actual) == collapse(&text) }, fail)
        }
        "assert-xml" => {
            let expected = match expected_text(assertion, results) {
                Ok(expected) => expected,
                Err(e) => return Verdict::Unsupported(e),
            };
            let version = attr(assertion, "xml-version");
            let Some(expected) = fragment(&expected, version.as_deref()) else {
                return Verdict::Unsupported("the expected XML does not parse".to_owned());
            };
            let nodes: Vec<Node> =
                if result.iter().all(|i| matches!(i, Item::Node(n) if n.kind() != NodeKind::Attribute)) {
                    result.iter().filter_map(Item::as_node).cloned().collect()
                } else {
                    let text = nimloth::serialize_sequence(result.as_slice(), &nimloth::OutputParams::default());
                    text.ok().and_then(|t| fragment(&t, version.as_deref())).unwrap_or_default()
                };
            let comparison = Comparison { ignore_prefixes: is(assertion, "ignore-prefixes", "true") };
            let (a, b) = (write(&nodes, comparison), write(&expected, comparison));
            verdict(a == b, || {
                let start = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count().saturating_sub(60);
                let from = |text: &str| {
                    let start = (0..=start).rev().find(|i| text.is_char_boundary(*i)).unwrap_or(0);
                    text.get(start..).unwrap_or_default().chars().take(400).collect::<String>()
                };
                format!("expected XML ...{}\n     got ...{}", from(&b), from(&a))
            })
        }
        "serialization-matches" => {
            let text: Result<Vec<String>, Error> = result.iter().map(Item::string_value).collect();
            matches(assertion, &text.unwrap_or_default().join(" "), results)
        }
        other => Verdict::Unsupported(format!("unknown assertion {other}")),
    }
}
