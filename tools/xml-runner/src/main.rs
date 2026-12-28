//! A dependency-free runner for the W3C XML Conformance Test Suite
//! (<https://www.w3.org/XML/Test/>), restricted to the tests that apply to a
//! namespace-aware parser for XML 1.0, fifth edition, and XML 1.1. Documents are
//! parsed with and without validation against their DTD.
//!
//! Usage: `xml-runner [SUITE_DIR] [--filter TEXT] [--report FILE]`
//!
//! The suite is not bundled (see `tests/conformance/README.md`). Every test
//! receives exactly one of the statuses pass, fail, unsupported or
//! not-applicable. Expected results are used as they are. Failures with a
//! known reason (`deviations.txt`) are listed with it; they count as
//! failures, but only others make the runner fail.
//!
//! What is checked: documents that are not well-formed are rejected as
//! malformed, all others (also invalid ones) are accepted, and the parsed
//! document in the canonical form of the suite equals the expected output,
//! except for the notations, which the data model does not have. Documents
//! are parsed with and without access to external entities; without it the
//! parser may say that something is not loaded, but must not reject what is
//! well-formed, or accept what is not if the suite says that no entities are
//! needed to see that.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use nimloth::{
    Axis, Document, DocumentReader, Error, FileResolver, Node, NodeKind, ParseOptions, ResourceResolver,
    StreamedDocument,
};

/// Failures with a known reason: lines starting with `#` give the reason
/// for the test IDs that follow.
const DEVIATIONS: &str = include_str!("deviations.txt");

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Pass,
    Fail,
    Unsupported,
    NotApplicable,
}

struct TestResult {
    set: String,
    id: String,
    status: Status,
    detail: String,
}

fn attribute(node: &Node, name: &str) -> Option<String> {
    node.attribute(None, name).map(|a| a.string_value())
}

/// Why a test does not apply, if so.
fn not_applicable(test: &Node) -> Option<&'static str> {
    let lists = |name: &str, value: &str| attribute(test, name).is_none_or(|v| v.split(' ').any(|w| w == value));
    if !lists("EDITION", "5") {
        Some("earlier editions of XML 1.0")
    } else if attribute(test, "NAMESPACE").is_some_and(|v| v == "no") {
        Some("not for namespace-aware parsers")
    } else if attribute(test, "TYPE").is_some_and(|v| v == "error") {
        Some("reporting the error is optional")
    } else {
        None
    }
}

/// `controls`: whether these are written as references, as in the expected
/// output for XML 1.1.
fn escape(text: &str, controls: bool, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("&#9;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\0'..='\u{1F}' | '\u{7F}'..='\u{9F}' | '\u{2028}' if controls => {
                let _ = write!(out, "&#{};", u32::from(c));
            }
            c => out.push(c),
        }
    }
}

/// The first canonical form of the suite (its `sun/cxml.html`).
fn canonical(document: &Document, controls: bool) -> String {
    let mut out = String::new();
    let mut open: Vec<(Node, String)> = Vec::new();
    for node in document.root().axis(Axis::Descendant) {
        while open.last().is_some_and(|(e, _)| !e.is_ancestor_of(&node)) {
            if let Some((_, name)) = open.pop() {
                let _ = write!(out, "</{name}>");
            }
        }
        match node.kind() {
            NodeKind::Element => {
                let name = node.name().map(|n| n.lexical()).unwrap_or_default();
                let _ = write!(out, "<{name}");
                let mut attributes: BTreeMap<String, String> = node
                    .attributes()
                    .map(|a| (a.name().map(|n| n.lexical()).unwrap_or_default(), a.string_value()))
                    .collect();
                for (prefix, uri) in node.namespace_declarations() {
                    let name = prefix.map_or_else(|| "xmlns".to_owned(), |p| format!("xmlns:{p}"));
                    attributes.insert(name, uri.to_owned());
                }
                for (name, value) in attributes {
                    let _ = write!(out, " {name}=\"");
                    escape(&value, controls, &mut out);
                    out.push('"');
                }
                out.push('>');
                open.push((node, name));
            }
            NodeKind::Text => escape(&node.string_value(), controls, &mut out),
            NodeKind::ProcessingInstruction => {
                let name = node.name().map(|n| n.lexical()).unwrap_or_default();
                let _ = write!(out, "<?{name} {}?>", node.string_value());
            }
            _ => {}
        }
    }
    while let Some((_, name)) = open.pop() {
        let _ = write!(out, "</{name}>");
    }
    out
}

/// The expected output without the notations.
fn expected_output(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let text = String::from_utf8(bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(match (text.find("<!DOCTYPE"), text.find("]>\n")) {
        (Some(start), Some(end)) => format!("{}{}", &text[..start], &text[end + 3..]),
        _ => text,
    })
}

enum Parsed {
    Accepted(Document),
    Malformed(String),
    Unsupported(String),
    Other(String),
}

/// Reading a document in pieces must have the same result.
fn compare_with_reader(path: &Path, options: &ParseOptions) -> Result<(), String> {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let uri = nimloth::uri::file_path_to_uri(&absolute.display().to_string());
    let options = options.clone().document_uri(uri.clone()).skip_unknown_entities(false);
    let whole = Document::from_file_with(path, &options);
    let read = || -> Result<String, Error> {
        let file = std::fs::File::open(path).map_err(|e| Error::new("FODC0002", e.to_string()))?;
        let reader = DocumentReader::new(Box::new(file), &options)?;
        let document = StreamedDocument::open(Box::new(reader), Some(&uri), None)?;
        document.root().keep();
        document.check()?;
        Ok(nimloth::serialize_node(document.root()))
    };
    let result = catch_unwind(AssertUnwindSafe(read)).map_err(|_| "reading in pieces: panic".to_owned())?;
    match (whole, result) {
        (Ok(whole), Ok(text)) if whole.to_xml() == text => Ok(()),
        // Only a file has a name that its errors can have.
        (Err(whole), Err(error)) if whole.to_string() == error.clone().in_document(&uri).to_string() => Ok(()),
        (_, Ok(_)) => Err("reading in pieces: another result".to_owned()),
        (_, Err(error)) => Err(format!("reading in pieces: {error}")),
    }
}

fn parse(path: &Path, options: &ParseOptions) -> Parsed {
    let result: Result<Document, Error> =
        match catch_unwind(AssertUnwindSafe(|| Document::from_file_with(path, options))) {
            Ok(r) => r,
            Err(_) => return Parsed::Other("panic".to_owned()),
        };
    if let Err(message) = compare_with_reader(path, options) {
        return Parsed::Other(message);
    }
    match result {
        Ok(d) => Parsed::Accepted(d),
        Err(e) => match e.code().local_name() {
            "NMLT0002" => Parsed::Unsupported(e.to_string()),
            "NMLT0003" => Parsed::Malformed(e.to_string()),
            _ => Parsed::Other(e.to_string()),
        },
    }
}

/// Compares the result of validation with the type of the test. Returns the
/// violations of an invalid document.
fn validate(test: &Node, path: &Path, options: &ParseOptions) -> Result<String, String> {
    let kind = attribute(test, "TYPE").unwrap_or_default();
    let result = catch_unwind(AssertUnwindSafe(|| Document::validate_file_dtd(path, options, 100)));
    let violations = match result {
        Err(_) => return Err("validation: panic".to_owned()),
        Ok(Err(e)) if kind == "not-wf" && e.code().local_name() == "NMLT0003" => return Ok(String::new()),
        Ok(Err(e)) => return Err(format!("validation: {e}")),
        Ok(Ok(validation)) => validation.violations().iter().map(ToString::to_string).collect::<Vec<_>>().join("; "),
    };
    match (kind.as_str(), violations.is_empty()) {
        ("not-wf", _) => Err("validation: accepted, but not well-formed".to_owned()),
        ("invalid", true) => Err("validation: no violation found".to_owned()),
        ("valid", false) => Err(format!("validation: {violations}")),
        _ => Ok(violations),
    }
}

fn judge(test: &Node, base: &str, resolver: &Arc<dyn ResourceResolver>) -> (Status, String) {
    if let Some(reason) = not_applicable(test) {
        return (Status::NotApplicable, reason.to_owned());
    }
    let file = |name: &str| {
        let uri = attribute(test, name).and_then(|u| nimloth::uri::resolve(base, &u))?;
        nimloth::uri::file_uri_to_path(&uri).map(PathBuf::from)
    };
    let Some(path) = file("URI") else { return (Status::Fail, "no file".to_owned()) };
    let not_well_formed = attribute(test, "TYPE").is_some_and(|t| t == "not-wf");
    // A document can refer to entities that its DTD does not declare. That is
    // only a violation of validity; processors leave them out.
    let options = ParseOptions::default().resolver(Some(Arc::clone(resolver))).skip_unknown_entities(true);
    let outcome = match (parse(&path, &options), not_well_formed) {
        (Parsed::Unsupported(e), _) => return (Status::Unsupported, e),
        (Parsed::Other(e), _) => (Status::Fail, e),
        (Parsed::Malformed(e), true) => (Status::Pass, e),
        (Parsed::Accepted(_), true) => (Status::Fail, "accepted, but not well-formed".to_owned()),
        (Parsed::Malformed(e), false) => (Status::Fail, e),
        (Parsed::Accepted(document), false) => match file("OUTPUT").map(|p| expected_output(&p)) {
            None => (Status::Pass, String::new()),
            Some(Err(e)) => (Status::Fail, e),
            Some(Ok(expected)) => {
                // The data model does not have the version of the document.
                let (expected, later) = match expected.strip_prefix("<?xml version=\"1.1\"?>") {
                    Some(rest) => (rest, true),
                    None => (expected.as_str(), false),
                };
                let actual = canonical(&document, later);
                if actual == expected {
                    (Status::Pass, String::new())
                } else {
                    (Status::Fail, format!("output {actual:?}, expected {expected:?}"))
                }
            }
        },
    };
    if outcome.0 != Status::Pass {
        return outcome;
    }
    let outcome = match validate(test, &path, &options) {
        Ok(reasons) if outcome.1.is_empty() => (Status::Pass, reasons),
        Ok(_) => outcome,
        Err(failure) => return (Status::Fail, failure),
    };
    let alone = attribute(test, "ENTITIES").is_none_or(|e| e == "none");
    match parse(&path, &ParseOptions::default()) {
        Parsed::Malformed(e) if !not_well_formed => (Status::Fail, format!("without entities: {e}")),
        Parsed::Accepted(_) if not_well_formed && alone => {
            (Status::Fail, "accepted without entities, but not well-formed".to_owned())
        }
        Parsed::Other(e) => (Status::Fail, format!("without entities: {e}")),
        _ => outcome,
    }
}

fn run(root: &Path, filter: Option<&str>) -> Result<Vec<TestResult>, Error> {
    let resolver: Arc<dyn ResourceResolver> = Arc::new(FileResolver::new(root)?);
    let options = ParseOptions::default().resolver(Some(Arc::clone(&resolver)));
    let catalog = Document::from_file_with(root.join("xmlconf.xml"), &options)?;
    let mut results = Vec::new();
    for test in catalog.root().axis(Axis::Descendant) {
        if test.name().is_none_or(|n| n.local_name() != "TEST") {
            continue;
        }
        // The catalog consists of external entities, so this is the folder
        // of the test's own one.
        let base = test.base_uri().unwrap_or_default();
        let id = attribute(&test, "ID").unwrap_or_default();
        if filter.is_some_and(|f| !id.contains(f)) {
            continue;
        }
        let set = base.rsplit('/').next().unwrap_or_default().to_owned();
        let (status, detail) = judge(&test, &base, &resolver);
        results.push(TestResult { set, id, status, detail });
    }
    Ok(results)
}

/// The reason for the failure of a test.
fn deviation(id: &str) -> Option<String> {
    let mut reason = String::new();
    let mut in_reason = false;
    for line in DEVIATIONS.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(text) = line.strip_prefix('#') {
            if !in_reason {
                reason.clear();
            }
            in_reason = true;
            reason.push_str(text);
        } else {
            in_reason = false;
            if line == id {
                return Some(reason.trim().to_owned());
            }
        }
    }
    None
}

fn report(results: &[TestResult]) -> (String, String, usize) {
    let count = |status: Status| results.iter().filter(|r| r.status == status).count();
    let (pass, fail, unsupported) = (count(Status::Pass), count(Status::Fail), count(Status::Unsupported));
    let reasons: BTreeMap<&str, String> = results
        .iter()
        .filter(|r| r.status == Status::Fail)
        .filter_map(|r| Some((r.id.as_str(), deviation(&r.id)?)))
        .collect();
    let unexplained = fail - reasons.len();
    let mut summary = String::new();
    let _ = writeln!(summary, "XML conformance test suite (XML 1.0, fifth edition, and XML 1.1) results");
    let _ = writeln!(summary, "total tests:     {}", results.len());
    let _ = writeln!(summary, "passed:          {pass}");
    let _ = writeln!(summary, "failed:          {fail} ({unexplained} without a known reason)");
    let _ = writeln!(summary, "unsupported:     {unsupported}");
    let _ = writeln!(summary, "not applicable:  {}", count(Status::NotApplicable));
    let rate = 100.0 * pass as f64 / (pass + fail + unsupported).max(1) as f64;
    let _ = writeln!(summary, "pass rate (of applicable): {rate:.2}%");

    let mut text = summary.clone();
    let mut sets: BTreeMap<&str, [usize; 4]> = BTreeMap::new();
    let mut inapplicable: BTreeMap<&str, usize> = BTreeMap::new();
    for r in results {
        sets.entry(&r.set).or_default()[r.status as usize] += 1;
        if r.status == Status::NotApplicable {
            *inapplicable.entry(&r.detail).or_default() += 1;
        }
    }
    let _ = writeln!(text, "\nPer catalog (pass/fail/unsupported/not applicable):");
    for (set, [p, f, u, n]) in &sets {
        let _ = writeln!(text, "  {set}: {p}/{f}/{u}/{n}");
    }
    let _ = writeln!(text, "\nNot applicable:");
    for (reason, n) in &inapplicable {
        let _ = writeln!(text, "  {n:5} {reason}");
    }
    for (title, status, known) in [
        ("Failures", Status::Fail, false),
        ("Failures with a known reason", Status::Fail, true),
        ("Unsupported", Status::Unsupported, false),
        // With the messages, to see whether the reasons are the right ones.
        ("Passed by an error", Status::Pass, false),
    ] {
        let _ = writeln!(text, "\n{title}:");
        for r in results.iter().filter(|r| r.status == status && !r.detail.is_empty()) {
            let reason = reasons.get(r.id.as_str());
            if reason.is_some() != known {
                continue;
            }
            let reason = reason.map(|r| format!(" [{r}]")).unwrap_or_default();
            let _ = writeln!(text, "  {} {}:{reason} {}", r.set, r.id, r.detail.replace('\n', " "));
        }
    }
    (summary, text, unexplained)
}

fn main() -> ExitCode {
    let mut root = PathBuf::from("tests/conformance/xmlconf");
    let mut target = PathBuf::from("tests/conformance/reports/xml-report.txt");
    let mut filter = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match (a.as_str(), a.starts_with("--")) {
            ("--filter", _) => filter = args.next(),
            ("--report", _) => target = args.next().map_or(target, PathBuf::from),
            (_, true) => {
                eprintln!("usage: xml-runner [SUITE_DIR] [--filter TEXT] [--report FILE]");
                return ExitCode::from(2);
            }
            (directory, false) => root = PathBuf::from(directory),
        }
    }
    let results = match run(&root, filter.as_deref()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("cannot run the suite: {e}\nSee tests/conformance/README.md for how to fetch it.");
            return ExitCode::from(2);
        }
    };
    let (summary, text, unexplained) = report(&results);
    print!("{summary}");
    if let Some(directory) = target.parent() {
        let _ = std::fs::create_dir_all(directory);
    }
    match std::fs::write(&target, text) {
        Ok(()) => println!("\nreport written to {}", target.display()),
        Err(e) => eprintln!("cannot write the report: {e}"),
    }
    if unexplained == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
