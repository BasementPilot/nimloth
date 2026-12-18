//! Evaluating QT3 result assertions.

use nimloth::{Item, NodeKind, Sequence, XPath};

use crate::catalog::{attr, child};
use crate::{Outcome, Verdict};
use nimloth::Node;

/// The directory of the test set being run (for `assert-xml file=`).
static DIRECTORY: std::sync::Mutex<Option<std::path::PathBuf>> = std::sync::Mutex::new(None);

/// The serialization parameters of the query whose result is checked.
static OUTPUT: std::sync::Mutex<Option<nimloth::OutputParams>> = std::sync::Mutex::new(None);

/// Sets the serialization parameters; expressions have none.
pub fn set_output(params: Option<nimloth::OutputParams>) {
    if let Ok(mut p) = OUTPUT.lock() {
        *p = params;
    }
}

/// The serialized result of a query, or of an expression with the default
/// parameters.
fn serialized(result: &Sequence) -> Result<String, nimloth::Error> {
    if let Some(params) = OUTPUT.lock().ok().and_then(|p| p.clone()) {
        return nimloth::serialize_sequence(result.as_slice(), &params);
    }
    let compiled = XPath::builder().variable("result")?.compile("serialize($result)")?;
    let value = compiled.context().variable("result", result.clone())?.evaluate()?;
    value.first().map_or(Ok(String::new()), Item::string_value)
}

/// Sets the directory against which assertion files are resolved.
pub fn set_directory(directory: &std::path::Path) {
    if let Ok(mut d) = DIRECTORY.lock() {
        *d = Some(directory.to_path_buf());
    }
}

fn read_assertion_file(file: &str) -> Option<String> {
    let dir = DIRECTORY.lock().ok()?.clone()?;
    std::fs::read_to_string(dir.join(file)).ok()
}

/// Evaluates an XPath assertion expression with `$result` bound.
fn check(expression: &str, result: &Sequence, namespaces: &[(String, String)]) -> Result<bool, String> {
    let mut builder = XPath::builder().variable("result");
    for (prefix, uri) in namespaces {
        builder = builder.and_then(|b| b.namespace(prefix, uri));
    }
    let compiled = builder
        .and_then(|b| b.compile(expression))
        .map_err(|e| format!("cannot compile assertion '{expression}': {e}"))?;
    let mut context = compiled.context();
    // Some assertions are paths from the result.
    if let [item] = result.as_slice() {
        context = context.item(item.clone());
    }
    let value = context
        .variable("result", result.clone())
        .and_then(|e| e.evaluate())
        .map_err(|e| format!("assertion '{expression}' raised {e}"))?;
    match value.as_slice() {
        [Item::Atomic(nimloth::AtomicValue::Boolean(b))] => Ok(*b),
        other => Ok(Sequence::from_vec(other.to_vec()).effective_boolean_value().unwrap_or(false)),
    }
}

/// The nodes that the serialization of `node` parses to.
fn untyped(node: &nimloth::Node) -> Vec<Item> {
    parsed(&nimloth::serialize_node(node)).unwrap_or_else(|| vec![Item::Node(node.clone())])
}

/// The nodes that serialized XML parses to.
fn parsed(text: &str) -> Option<Vec<Item>> {
    let text = text.split_once("?>").filter(|_| text.starts_with("<?xml ")).map_or(text, |(_, rest)| rest);
    let document = nimloth::Document::parse(&format!("<qt3-wrapper>{text}</qt3-wrapper>")).ok()?;
    Some(document.root().children().next()?.children().map(Item::Node).collect())
}

fn describe(result: &Sequence) -> String {
    let parts: Vec<String> = result
        .iter()
        .take(10)
        .map(|i| match i {
            Item::Atomic(a) => format!("{a:?}"),
            other => nimloth::serialize_adaptive(other),
        })
        .collect();
    format!("({})", parts.join(", "))
}

fn verdict(ok: bool, message: impl FnOnce() -> String) -> Verdict {
    if ok { Verdict::Pass } else { Verdict::Fail(message()) }
}

/// Evaluates the assertion element `assertion` against the outcome.
pub fn evaluate(assertion: &Node, outcome: &Outcome, namespaces: &[(String, String)]) -> Verdict {
    // A feature Nimloth does not support yet never counts as pass or fail,
    // whatever the expected result is.
    if let Err(e) = outcome {
        if e.code().local_name() == "NMLT0002" {
            return Verdict::Unsupported(e.to_string());
        }
    }
    let name = assertion.name().map(|n| n.local_name().to_owned()).unwrap_or_default();
    let text = assertion.string_value();
    match name.as_str() {
        "any-of" => {
            let mut failures = Vec::new();
            let mut unsupported = false;
            for a in element_children(assertion) {
                match evaluate(&a, outcome, namespaces) {
                    Verdict::Pass => return Verdict::Pass,
                    Verdict::Fail(m) => failures.push(m),
                    Verdict::Unsupported(m) => {
                        unsupported = true;
                        failures.push(m);
                    }
                }
            }
            // If an alternative could not be evaluated, the outcome is unknown.
            if unsupported {
                Verdict::Unsupported(format!("any-of with an unsupported alternative: {}", failures.join(" | ")))
            } else {
                Verdict::Fail(format!("none of: {}", failures.join(" | ")))
            }
        }
        "all-of" => {
            for a in element_children(assertion) {
                let v = evaluate(&a, outcome, namespaces);
                if !matches!(v, Verdict::Pass) {
                    return v;
                }
            }
            Verdict::Pass
        }
        "not" => match element_children(assertion).first().map(|a| evaluate(a, outcome, namespaces)) {
            Some(Verdict::Pass) => Verdict::Fail("negated assertion passed".into()),
            Some(Verdict::Fail(_)) => Verdict::Pass,
            Some(other) => other,
            None => Verdict::Unsupported("empty not".into()),
        },
        "error" => {
            let code = attr(assertion, "code").unwrap_or_default();
            match outcome {
                Err(e) => verdict(code == "*" || error_matches(e.code(), &code), || {
                    format!("expected error {code}, got {}", e.code().local_name())
                }),
                Ok(r) => Verdict::Fail(format!("expected error {code}, got result {}", describe(r))),
            }
        }
        _ => {
            let result = match outcome {
                Ok(r) => r,
                Err(e) if e.code().local_name() == "NMLT0002" => return Verdict::Unsupported(e.to_string()),
                // Options for the serialization can be read before.
                Err(e) if name == "assert-serialization-error" => {
                    let code = attr(assertion, "code").unwrap_or_default();
                    return verdict(code == "*" || error_matches(e.code(), &code), || {
                        format!("expected serialization error {code}, got {}", e.code().local_name())
                    });
                }
                Err(e) => return Verdict::Fail(format!("unexpected error {e}")),
            };
            value_assertion(&name, assertion, &text, result, namespaces)
        }
    }
}

/// Whether an error code matches the expected code: a local name in the
/// `err` namespace, or an EQName `Q{uri}local`.
fn error_matches(actual: &nimloth::QName, expected: &str) -> bool {
    match expected.strip_prefix("Q{").and_then(|r| r.split_once('}')) {
        Some((uri, local)) => actual.local_name() == local && actual.namespace().unwrap_or("") == uri,
        None => actual.local_name() == expected,
    }
}

fn element_children(node: &Node) -> Vec<Node> {
    node.children().filter(|c| c.kind() == NodeKind::Element).collect()
}

fn as_verdict(r: Result<bool, String>, message: impl FnOnce() -> String) -> Verdict {
    match r {
        Ok(ok) => verdict(ok, message),
        Err(e) if e.contains("NMLT0002") => Verdict::Unsupported(e),
        Err(e) => Verdict::Fail(e),
    }
}

fn value_assertion(
    name: &str,
    assertion: &Node,
    text: &str,
    result: &Sequence,
    namespaces: &[(String, String)],
) -> Verdict {
    let fail = || format!("{name} '{text}' failed; result {}", describe(result));
    match name {
        "assert" => as_verdict(check(text, result, namespaces), fail),
        "assert-true" => {
            verdict(matches!(result.as_slice(), [Item::Atomic(nimloth::AtomicValue::Boolean(true))]), fail)
        }
        "assert-false" => {
            verdict(matches!(result.as_slice(), [Item::Atomic(nimloth::AtomicValue::Boolean(false))]), fail)
        }
        "assert-empty" => verdict(result.is_empty(), fail),
        "assert-count" => verdict(text.trim().parse::<usize>().is_ok_and(|n| n == result.len()), fail),
        "assert-eq" => as_verdict(
            check(&format!("count($result) = 1 and deep-equal(data($result), ({text}))"), result, namespaces),
            fail,
        ),
        "assert-deep-eq" => as_verdict(check(&format!("deep-equal($result, ({text}))"), result, namespaces), fail),
        "assert-type" => as_verdict(check(&format!("$result instance of {text}"), result, namespaces), fail),
        "assert-permutation" => as_verdict(
            check(
                &format!(
                    "let $e := ({text}) return count($e) = count($result) and \
                     (every $i in $e satisfies some $j in $result satisfies deep-equal($i, $j))"
                ),
                result,
                namespaces,
            ),
            fail,
        ),
        "assert-string-value" => {
            let actual: Vec<String> = match result.iter().map(Item::string_value).collect() {
                Ok(v) => v,
                Err(e) => return Verdict::Fail(format!("assert-string-value: {e}")),
            };
            let actual = actual.join(" ");
            let normalize = attr(assertion, "normalize-space").is_some_and(|v| v == "true" || v == "1");
            let (a, e) = if normalize { (collapse(&actual), collapse(text)) } else { (actual, text.to_owned()) };
            verdict(a == e, fail)
        }
        "assert-xml" => {
            let expected = match attr(assertion, "file") {
                Some(file) => match read_assertion_file(&file) {
                    // The file may start with an XML declaration.
                    Some(content) => match content.trim_start().strip_prefix("<?xml") {
                        Some(rest) => rest.split_once("?>").map(|(_, body)| body.to_owned()).unwrap_or_default(),
                        None => content,
                    },
                    None => return Verdict::Unsupported(format!("cannot read assertion file {file}")),
                },
                None => text.to_owned(),
            };
            // Compare structurally: parse the expected fragment and use
            // fn:deep-equal against the result nodes.
            let wrapped = format!("<qt3-wrapper>{expected}</qt3-wrapper>");
            let Ok(doc) = nimloth::Document::parse(&wrapped) else {
                return Verdict::Unsupported("assert-xml fragment does not parse".into());
            };
            let Some(wrapper) = doc.root().children().next() else {
                return Verdict::Unsupported("empty assert-xml".into());
            };
            let expected: Sequence = wrapper.children().map(Item::Node).collect();
            // Atomic values become text.
            let result = &match result.iter().all(|i| matches!(i, Item::Node(_))) {
                true => result.clone(),
                false => match serialized(result).ok().and_then(|text| parsed(&text)) {
                    Some(items) => Sequence::from_vec(items),
                    None => return Verdict::Fail(format!("the result is no XML: {}", describe(result))),
                },
            };
            let ignore_ws = |s: &Sequence| -> Sequence {
                s.iter()
                    .flat_map(|i| match i {
                        // A document node serializes as its children.
                        // Only the XML is compared, not the types: typed
                        // trees are compared as they serialize.
                        Item::Node(n) if n.document().is_typed() && n.kind() != NodeKind::Attribute => untyped(n),
                        Item::Node(n) if n.kind() == NodeKind::Document => n.children().map(Item::Node).collect(),
                        other => vec![other.clone()],
                    })
                    .collect::<Vec<_>>()
                    .iter()
                    .filter(|i| !matches!(i, Item::Node(n) if n.kind() == NodeKind::Text && n.string_value().trim().is_empty()))
                    .cloned()
                    .collect()
            };
            let compiled = XPath::builder()
                .variable("a")
                .and_then(|b| b.variable("b"))
                .and_then(|b| b.compile("deep-equal($a, $b)"));
            let outcome = compiled.and_then(|c| {
                c.context().variable("a", ignore_ws(result))?.variable("b", ignore_ws(&expected))?.evaluate()
            });
            // fn:deep-equal ignores comments and processing instructions;
            // assert-xml does not, so compare those separately.
            let markup = |s: &Sequence| -> Vec<(NodeKind, String, String)> {
                s.iter()
                    .filter_map(|i| i.as_node())
                    .flat_map(|n| n.axis(nimloth::Axis::DescendantOrSelf).collect::<Vec<_>>())
                    .filter(|n| matches!(n.kind(), NodeKind::Comment | NodeKind::ProcessingInstruction))
                    .map(|n| (n.kind(), n.name().map(|q| q.lexical()).unwrap_or_default(), n.string_value()))
                    .collect()
            };
            // Unless prefixes are ignored, element and attribute names must
            // also agree lexically (prefix included).
            let ignore_prefixes = attr(assertion, "ignore-prefixes").is_some_and(|v| v == "true" || v == "1");
            let lexical = |s: &Sequence| -> Vec<String> {
                s.iter()
                    .filter_map(|i| i.as_node())
                    .flat_map(|n| n.axis(nimloth::Axis::DescendantOrSelf).collect::<Vec<_>>())
                    .filter(|n| n.kind() == NodeKind::Element)
                    .flat_map(|e| {
                        let mut names: Vec<String> =
                            e.attributes().filter_map(|a| a.name().map(|q| format!("@{}", q.lexical()))).collect();
                        names.sort();
                        names.insert(0, e.name().map(|q| q.lexical()).unwrap_or_default());
                        names
                    })
                    .collect()
            };
            match outcome {
                Ok(v) => verdict(
                    matches!(v.as_slice(), [Item::Atomic(nimloth::AtomicValue::Boolean(true))])
                        && markup(result) == markup(&expected)
                        && (ignore_prefixes || lexical(&ignore_ws(result)) == lexical(&ignore_ws(&expected))),
                    fail,
                ),
                Err(e) => Verdict::Fail(e.to_string()),
            }
        }
        "serialization-matches" => {
            let flags = attr(assertion, "flags").unwrap_or_default();
            let compiled = XPath::builder()
                .variable("text")
                .and_then(|b| b.variable("re"))
                .and_then(|b| b.variable("flags"))
                .and_then(|b| b.compile("matches($text, $re, $flags)"));
            let outcome = compiled.and_then(|c| {
                c.context()
                    .variable("text", serialized(result)?)?
                    .variable("re", text)?
                    .variable("flags", flags.as_str())?
                    .evaluate()
            });
            match outcome {
                Ok(v) => verdict(matches!(v.as_slice(), [Item::Atomic(nimloth::AtomicValue::Boolean(true))]), || {
                    format!("{}; serialized {:?}", fail(), serialized(result).unwrap_or_default())
                }),
                Err(e) if e.code().local_name() == "NMLT0002" => Verdict::Unsupported(e.to_string()),
                Err(e) => Verdict::Fail(format!("serialization-matches: {e}")),
            }
        }
        "assert-serialization" | "assert-serialization-error" => match (name, serialized(result)) {
            ("assert-serialization", Ok(actual)) => {
                verdict(actual == text, || format!("expected '{text}', got '{actual}'"))
            }
            ("assert-serialization", Err(e)) => Verdict::Fail(format!("serialization failed: {e}")),
            (_, Ok(_)) => Verdict::Fail(format!("expected serialization error, got none; result {}", describe(result))),
            (_, Err(e)) => {
                let code = attr(assertion, "code").unwrap_or_default();
                verdict(code == "*" || error_matches(e.code(), &code), || {
                    format!("expected serialization error {code}, got {}", e.code().local_name())
                })
            }
        },
        other => Verdict::Unsupported(format!("unknown assertion {other}")),
    }
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The `result` child of a test case.
pub fn result_assertion(test_case: &Node) -> Option<Node> {
    child(test_case, "result").and_then(|r| element_children(&r).into_iter().next())
}
