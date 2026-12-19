//! A dependency-free runner for two collections about Schematron:
//!
//! - the conformance tests of <https://github.com/Schematron/schematron-conformance>, and
//! - the rules for electronic invoices of <https://github.com/ConnectingEurope/eInvoicing-EN16931>
//!   with their tests and examples. The authors also publish stylesheets that another
//!   implementation made of the same rules. Nimloth's XSLT processor runs them, and
//!   both must find the same at the same places with the same messages.
//!
//! Usage: `schematron-runner [CONFORMANCE_DIR] [--filter TEXT] [--report FILE]`
//!
//! The collections are not bundled (see `tests/conformance/README.md`). Expected
//! results are used as they are. Failures with a known reason (`deviations.txt`)
//! are listed with it; they count as failures, but only others make the runner fail.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use nimloth::schematron::{FindingKind, Report, Schema, Validation};
use nimloth::xslt::{Stylesheet, Transformation};
use nimloth::{Document, Node, NodeKind, ParseOptions, Resources, XPath};

/// Failures with a known reason: lines starting with `#` give the reason
/// for the test IDs that follow.
const DEVIATIONS: &str = include_str!("deviations.txt");

struct TestResult {
    set: &'static str,
    id: String,
    problem: Option<String>,
}

fn attribute(node: &Node, name: &str) -> Option<String> {
    node.attribute(None, name).map(|a| a.string_value())
}

fn elements(node: &Node) -> impl Iterator<Item = Node> {
    node.children().filter(|n| n.kind() == NodeKind::Element)
}

fn child(node: &Node, name: &str) -> Option<Node> {
    elements(node).find(|n| n.name().is_some_and(|q| q.local_name() == name))
}

fn files_in(directory: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(directory).into_iter().flatten().flatten();
    let mut files: Vec<PathBuf> = entries.map(|e| e.path()).collect();
    files.retain(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case("xml")));
    files.sort();
    files
}

fn catch(test: impl FnOnce() -> Result<(), String>) -> Option<String> {
    catch_unwind(AssertUnwindSafe(test)).unwrap_or_else(|_| Err("PANIC".to_owned())).err()
}

/// Runs a test case, which has the schema and all documents in one file.
fn conformance(test: &Node) -> Result<(), String> {
    const BASE: &str = "http://test.invalid/case/";
    let documents = child(test, "documents").ok_or("no documents")?;
    let mut resources = Resources::new();
    let mut primary = None;
    for document in elements(&documents) {
        let uri = format!("{BASE}{}", attribute(&document, "filename").unwrap_or_default());
        let content = elements(&document).next().ok_or("an empty document")?;
        let text = nimloth::serialize_node(&content);
        resources.add_text(&uri, text.clone().into_bytes());
        if document.name().is_some_and(|n| n.local_name() == "primary") {
            let options = ParseOptions::default().document_uri(uri);
            primary = Some(Document::parse_with(&text, &options).map_err(|e| e.to_string())?);
        }
    }
    let primary = primary.ok_or("no document")?;
    let resources = Arc::new(resources);
    let schemas = child(test, "schemas").ok_or("no schema")?;
    let run = |schema: &Node| -> nimloth::Result<Report> {
        let options = ParseOptions::default().document_uri(format!("{BASE}schema.sch")).line_numbers(true);
        let schema = Document::parse_with(&nimloth::serialize_node(schema), &options)?;
        let mut builder = Schema::builder().resources(Arc::clone(&resources));
        if let Some(phase) = attribute(&schemas, "phase") {
            builder = builder.phase(&phase);
        }
        Validation::new(&builder.compile(&schema.root())?).resources(Arc::clone(&resources)).run(&primary.root())
    };
    let expected = attribute(test, "expect");
    for schema in elements(&schemas) {
        let report = run(&schema);
        let outcome = match &report {
            Ok(report) if report.is_valid() => "valid".to_owned(),
            Ok(_) => "invalid".to_owned(),
            Err(e) => format!("error: {e}"),
        };
        if let Some(expected) = &expected {
            if outcome.split(':').next() != Some(expected) {
                return Err(format!("expected {expected}, got {outcome}"));
            }
        }
        let expectations = child(test, "expectations");
        for expectation in expectations.iter().flat_map(elements) {
            let report = report.as_ref().map_err(ToString::to_string)?;
            let svrl = Document::from(report.to_svrl().map_err(|e| e.to_string())?);
            let test = attribute(&expectation, "test").unwrap_or_default();
            let mut builder = XPath::builder();
            for (prefix, uri) in expectation.in_scope_namespaces() {
                if let Some(prefix) = prefix.filter(|p| p != "xml") {
                    builder = builder.namespace(&prefix, &uri).map_err(|e| e.to_string())?;
                }
            }
            let result = builder.compile(&format!("boolean({test})")).and_then(|x| x.evaluate(&svrl));
            let result = result.map_err(|e| format!("{test}: {e}"))?;
            if !result.first().is_some_and(|i| i.string_value().is_ok_and(|t| t == "true")) {
                return Err(format!("{test} is not true for {}", svrl.to_xml()));
            }
        }
    }
    Ok(())
}

/// The rules for a syntax of invoices, in all the forms in which they are published.
struct Rules {
    schemas: [Schema; 2],
    stylesheet: Stylesheet,
}

impl Rules {
    fn load(directory: &Path, syntax: &str) -> Result<Self, String> {
        let folder = directory.join(syntax.to_lowercase());
        let schema =
            |path: String| Schema::from_file(folder.join("schematron").join(&path)).map_err(|e| format!("{path}: {e}"));
        let schemas = [
            schema(format!("EN16931-{syntax}-validation.sch"))?,
            schema(format!("preprocessed/EN16931-{syntax}-validation-preprocessed.sch"))?,
        ];
        let sheet = Document::from_file(folder.join(format!("xslt/EN16931-{syntax}-validation.xslt")));
        let stylesheet = sheet.and_then(|sheet| Stylesheet::builder().compile(&sheet.root()));
        Ok(Self { schemas, stylesheet: stylesheet.map_err(|e| e.to_string())? })
    }

    /// Checks that all forms find the same, and returns the IDs of the rules.
    fn check(&self, document: &Document) -> Result<Vec<String>, String> {
        let outcome = Transformation::new(&self.stylesheet).source(document.root()).run();
        let results = outcome.into_result().map_err(|e| format!("the stylesheet fails: {e}"))?;
        let svrl = results.principal().value().first().and_then(|i| i.as_node().cloned()).ok_or("no SVRL")?;
        let expected = published(&svrl);
        for (schema, form) in self.schemas.iter().zip(["schema", "preprocessed schema"]) {
            let report = schema.validate(&document.root()).map_err(|e| format!("the {form} fails: {e}"))?;
            let found = own(&report);
            if found != expected {
                let missing: Vec<_> = expected.iter().filter(|f| !found.contains(f)).collect();
                let more: Vec<_> = found.iter().filter(|f| !expected.contains(f)).collect();
                return Err(format!("the {form} finds something else: missing {missing:?}, more {more:?}"));
            }
        }
        Ok(expected.into_iter().map(|(id, ..)| id).collect())
    }
}

/// ID, kind, flag, place and message.
type Found = (String, bool, String, String, String);

fn own(report: &Report) -> Vec<Found> {
    let found = report.findings().iter().map(|f| {
        let is_report = f.kind() == FindingKind::SuccessfulReport;
        (f.id().unwrap_or_default().to_owned(), is_report, f.flags().join(" "), f.location(), f.message())
    });
    found.collect()
}

fn published(svrl: &Node) -> Vec<Found> {
    let output = if svrl.kind() == NodeKind::Document { elements(svrl).next() } else { Some(svrl.clone()) };
    let mut found = Vec::new();
    for entry in output.iter().flat_map(elements) {
        let is_report = match entry.name().map(|n| n.local_name()) {
            Some("failed-assert") => false,
            Some("successful-report") => true,
            _ => continue,
        };
        let text = child(&entry, "text").map(|t| t.string_value()).unwrap_or_default();
        found.push((
            attribute(&entry, "id").unwrap_or_default(),
            is_report,
            attribute(&entry, "flag").unwrap_or_default(),
            path(&attribute(&entry, "location").unwrap_or_default()),
            collapse(&text),
        ));
    }
    found
}

/// Normalizes white space as XML has it, without spaces that do not break.
fn collapse(text: &str) -> String {
    let words = text.split([' ', '\t', '\r', '\n']).filter(|word| !word.is_empty());
    words.collect::<Vec<_>>().join(" ")
}

/// The path in our form: `/*:a[namespace-uri()='u'][1]` is `/Q{u}a[1]`.
fn path(location: &str) -> String {
    let mut out = String::new();
    let mut rest = location;
    while let Some((before, after)) = rest.split_once("/*:") {
        out.push_str(before);
        let parts = after.split_once("[namespace-uri()='").and_then(|(name, r)| Some((name, r.split_once("']")?)));
        let Some((name, (uri, next))) = parts else { break };
        let _ = write!(out, "/Q{{{uri}}}{name}");
        rest = next;
    }
    out.push_str(rest);
    out
}

/// The tests of rules: sets of small documents, or a whole invoice.
fn invoices(rules: &Rules, file: &Path, results: &mut Vec<TestResult>) {
    let id = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let folder = file.parent().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut add = |id: String, problem| results.push(TestResult { set: "EN 16931", id, problem });
    let document = match Document::from_file(file) {
        Ok(document) => document,
        Err(e) => return add(format!("{folder}/{id}"), Some(e.to_string())),
    };
    let Some(root) = elements(&document.root()).next() else { return };
    if root.name().is_none_or(|n| n.local_name() != "testSet") {
        return add(format!("{folder}/{id}"), catch(|| rules.check(&document).map(|_| ())));
    }
    let tests = elements(&root).filter(|n| n.name().is_some_and(|q| q.local_name() == "test"));
    for (i, test) in tests.enumerate() {
        let run = || {
            let is_assert = |n: &Node| n.name().is_some_and(|q| q.local_name() == "assert");
            let invoice = elements(&test).find(|n| !is_assert(n)).ok_or("no invoice")?;
            let invoice = Document::parse(&nimloth::serialize_node(&invoice)).map_err(|e| e.to_string())?;
            let found = rules.check(&invoice)?;
            for expectation in child(&test, "assert").iter().flat_map(elements) {
                let kind = expectation.name().map(|n| n.local_name().to_owned()).unwrap_or_default();
                let rule = expectation.string_value().trim().to_owned();
                let times = found.iter().filter(|id| **id == rule).count();
                let number = attribute(&expectation, "number").and_then(|n| n.parse::<usize>().ok());
                let fits = match kind.as_str() {
                    "success" => times == 0,
                    "error" | "warning" | "fatal" => number.map_or(times > 0, |n| times == n),
                    _ => true,
                };
                if !fits {
                    return Err(format!("expected {kind} {number:?} of {rule}, found {found:?}"));
                }
            }
            Ok(())
        };
        add(format!("{folder}/{id}#{}", i + 1), catch(run));
    }
}

fn run_all(root: &Path, filter: Option<&str>) -> Result<Vec<TestResult>, String> {
    let fits = |path: &Path| filter.is_none_or(|f| path.to_string_lossy().contains(f));
    let mut results = Vec::new();
    for set in ["core", "svrl"] {
        let folder = root.join("schematron-conformance/src/main/resources/tests").join(set);
        for file in files_in(&folder).iter().filter(|f| fits(f)) {
            let document = Document::from_file(file).map_err(|e| e.to_string())?;
            let Some(test) = elements(&document.root()).next() else { continue };
            let id = attribute(&test, "id").unwrap_or_default();
            results.push(TestResult { set: "conformance", id, problem: catch(|| conformance(&test)) });
        }
    }
    let invoicing = root.join("en16931");
    let syntaxes: [(&str, &[&str]); 2] = [
        ("UBL", &["ubl/examples", "test/testfiles", "test/Invoice-unit-UBL", "test/CreditNote-unit-UBL"]),
        ("CII", &["cii/examples", "test/cii"]),
    ];
    for (syntax, folders) in syntaxes {
        let rules = Rules::load(&invoicing, syntax)?;
        for folder in folders {
            for file in files_in(&invoicing.join(folder)).iter().filter(|f| fits(f)) {
                invoices(&rules, file, &mut results);
            }
        }
    }
    Ok(results)
}

fn known_reasons() -> BTreeMap<&'static str, String> {
    let mut reason = String::new();
    let mut known = BTreeMap::new();
    let mut is_in_reason = false;
    for line in DEVIATIONS.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(text) = line.strip_prefix('#') {
            if !is_in_reason {
                reason.clear();
            }
            reason.push(' ');
            reason.push_str(text.trim());
            is_in_reason = true;
        } else {
            known.insert(line, reason.trim().to_owned());
            is_in_reason = false;
        }
    }
    known
}

fn main() -> ExitCode {
    let mut root = PathBuf::from("tests/conformance");
    let mut filter = None;
    let mut report = None;
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--filter" => filter = arguments.next(),
            "--report" => report = arguments.next().map(PathBuf::from),
            _ => root = PathBuf::from(argument),
        }
    }
    let results = match run_all(&root, filter.as_deref()) {
        Ok(results) if !results.is_empty() => results,
        Ok(_) => {
            eprintln!("no tests found in {}, see tests/conformance/README.md", root.display());
            return ExitCode::from(2);
        }
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let known = known_reasons();
    let mut text = String::new();
    let mut unexplained = 0;
    for set in ["conformance", "EN 16931"] {
        let of_set = || results.iter().filter(|r| r.set == set);
        let failed = of_set().filter(|r| r.problem.is_some()).count();
        let _ =
            writeln!(text, "{set}: {} tests, {} passed, {failed} failed", of_set().count(), of_set().count() - failed);
        for result in of_set() {
            let Some(problem) = &result.problem else { continue };
            let reason = known.get(result.id.as_str());
            unexplained += usize::from(reason.is_none());
            let reason = reason.map(|r| format!(" (known: {r})")).unwrap_or_default();
            let _ = writeln!(text, "  FAIL {}{reason}: {problem}", result.id);
        }
    }
    let _ = writeln!(text, "{unexplained} failures without a known reason");
    print!("{text}");
    let path = report.unwrap_or_else(|| root.join("reports/schematron-report.txt"));
    let written = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&path, &text));
    if let Err(e) = written {
        eprintln!("cannot write {}: {e}", path.display());
    }
    ExitCode::from(u8::from(unexplained > 0))
}
