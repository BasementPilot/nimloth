//! A dependency-free runner for the W3C XML Schema test suite
//! (<https://github.com/w3c/xsdtests>), restricted to the tests that apply
//! to XSD 1.1.
//!
//! Usage: `xsd-runner [SUITE_DIR] [--filter TEXT] [--report FILE]`
//!
//! The suite is not bundled: clone it into `tests/conformance/xsdtests`
//! (see `tests/conformance/README.md`). Every test receives exactly one of
//! the statuses pass, fail, unsupported or not-applicable. Expected results
//! are used as they are, including those the suite itself marks as queried
//! or disputed; the report names that status for every failure. Failures
//! with a known reason (`deviations.txt`) are listed with it; they count as
//! failures, but only others make the runner fail.

#![forbid(unsafe_code)]

mod entities;

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use pegnix::{Document, Node, ParseOptions, Schema, ValidationOptions};

const XLINK_LOCATION: &str = "http://www.w3.org/XML/2008/06/xlink.xsd";

/// Failures with a known reason. They still count as failures.
const DEVIATIONS: &str = include_str!("deviations.txt");

/// The reasons of `DEVIATIONS`, each with its tests as `set group/test`.
fn deviations() -> Vec<(&'static str, HashSet<&'static str>)> {
    let mut out: Vec<(&str, HashSet<&str>)> = Vec::new();
    for line in DEVIATIONS.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        if let Some(reason) = line.strip_prefix("= ") {
            out.push((reason, HashSet::new()));
        } else if let Some((_, tests)) = out.last_mut() {
            tests.insert(line);
        }
    }
    out
}

/// What this processor supports, in the vocabulary of `common/xsts.xsd`.
/// The Unicode tables are those of version 15.0, whose differences from 4.0
/// that the suite tests are the same as those of 6.0.
const SUPPORTED: &[&str] = &["1.1", "XML-1.0", "XML-1.0-5e", "Unicode_6.0.0", "full-xpath-in-CTA", "CTR-all-compile"];

/// Tests that take longer are listed in the report.
const SLOW: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Status {
    Pass,
    Fail,
    Unsupported,
    NotApplicable,
}

struct TestResult {
    set: String,
    name: String,
    status: Status,
    /// For everything but passes: why.
    detail: String,
    time: Duration,
}

/// The outcome of reading a schema or validating a document.
enum Outcome {
    Valid,
    Invalid(String),
    Unsupported(String),
}

impl Outcome {
    fn of_error(e: &pegnix::Error) -> Outcome {
        match e.code().local_name() {
            "PGNX0001" | "PGNX0002" | "PGNX0004" => Outcome::Unsupported(e.to_string()),
            _ => Outcome::Invalid(e.to_string()),
        }
    }
}

/// Child elements by local name; all elements of interest are in the
/// namespace of the suite.
fn children<'a>(node: &'a Node, local: &'a str) -> impl Iterator<Item = Node> + 'a {
    node.children().filter(move |c| c.name().is_some_and(|n| n.local_name() == local))
}

fn attr(node: &Node, name: &str) -> Option<String> {
    node.attribute(None, name).map(|a| a.string_value())
}

fn href(node: &Node) -> String {
    node.attribute(Some("http://www.w3.org/1999/xlink"), "href").map(|a| a.string_value()).unwrap_or_default()
}

fn load(path: &Path) -> Result<Node, String> {
    let document = entities::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let element = document.root().children().find(|c| c.name().is_some());
    element.ok_or_else(|| format!("{}: no document element", path.display()))
}

/// Whether a group or test applies: it names no versions, or one that is
/// supported.
fn applies(node: &Node) -> bool {
    attr(node, "version").is_none_or(|v| {
        let mut tokens = v.split_whitespace().peekable();
        tokens.peek().is_none() || tokens.any(|t| SUPPORTED.contains(&t))
    })
}

/// The expected validity for the supported features, all of which an
/// `expected` element must name.
fn expected(test: &Node) -> Option<String> {
    children(test, "expected")
        .find(|e| attr(e, "version").is_none_or(|v| v.split_whitespace().all(|t| SUPPORTED.contains(&t))))
        .and_then(|e| attr(&e, "validity"))
}

/// The schema documents of a test, in order. Documents that earlier ones
/// include, redefine or override are part of the schema already.
fn schema_documents(directory: &Path, test: &Node) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut parts: HashSet<PathBuf> = HashSet::new();
    for reference in children(test, "schemaDocument") {
        let path = directory.join(href(&reference));
        if !parts.contains(&real_path(&path)) {
            collect_parts(&path, &mut parts);
            out.push(path);
        }
    }
    out
}

fn real_path(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn collect_parts(path: &Path, parts: &mut HashSet<PathBuf>) {
    let mut pending = vec![path.to_path_buf()];
    while let Some(path) = pending.pop() {
        let Ok(root) = load(&path) else { continue };
        for kind in ["include", "redefine", "override"] {
            for part in children(&root, kind).filter_map(|c| attr(&c, "schemaLocation")) {
                let part = path.with_file_name(part.trim());
                if parts.insert(real_path(&part)) {
                    pending.push(part);
                }
            }
        }
    }
}

fn read_schema(paths: &[PathBuf]) -> Result<Schema, Outcome> {
    let options = ParseOptions { document_uri: Some(XLINK_LOCATION.to_owned()), ..ParseOptions::default() };
    let xlink = Document::parse_bytes(include_bytes!("xlink.xsd"), &options).map_err(|e| Outcome::of_error(&e))?;
    let mut builder = Schema::builder().allow_file_access_with(entities::options()).available(&xlink);
    for path in paths {
        let document = entities::read(path).map_err(|e| of_parse_error(path, &e))?;
        builder = builder.schema(&document);
    }
    builder.build().map_err(|e| Outcome::of_error(&e))
}

/// Documents that are only well-formed in XML 1.1 cannot be judged.
fn of_parse_error(path: &Path, e: &pegnix::Error) -> Outcome {
    let start = std::fs::read(path).map(|b| String::from_utf8_lossy(&b[..b.len().min(100)]).into_owned());
    let declaration = start.unwrap_or_default();
    let declaration = declaration.split("?>").next().unwrap_or_default();
    if declaration.contains("version=\"1.1\"") || declaration.contains("version='1.1'") {
        return Outcome::Unsupported(format!("XML 1.1: {e}"));
    }
    Outcome::of_error(e)
}

/// The schema documents that `xsi:schemaLocation` and
/// `xsi:noNamespaceSchemaLocation` name for namespaces that the schema
/// documents in `known` do not cover. Whether to honour these hints is up
/// to the processor, or here its user: the library does not follow them.
fn hinted_documents(document: &Document, path: &Path, known: &[PathBuf]) -> Vec<PathBuf> {
    let mut covered: HashSet<Option<String>> =
        known.iter().filter_map(|p| load(p).ok()).map(|root| attr(&root, "targetNamespace")).collect();
    let mut out = Vec::new();
    let mut pending = vec![document.root()];
    while let Some(node) = pending.pop() {
        let hint = |name: &str| {
            node.attribute(Some("http://www.w3.org/2001/XMLSchema-instance"), name).map(|a| a.string_value())
        };
        let mut hints: Vec<(Option<String>, String)> = Vec::new();
        hints.extend(hint("noNamespaceSchemaLocation").map(|l| (None, l.trim().to_owned())));
        let pairs = hint("schemaLocation").unwrap_or_default();
        let words: Vec<&str> = pairs.split_whitespace().collect();
        hints.extend(words.chunks_exact(2).map(|w| (Some(w[0].to_owned()), w[1].to_owned())));
        for (namespace, location) in hints {
            let location = path.with_file_name(location);
            if location.is_file() && covered.insert(namespace) {
                out.push(location);
            }
        }
        pending.extend(node.children());
    }
    out
}

fn validate(schema: &Schema, known: &[PathBuf], path: &Path) -> Outcome {
    let document = match entities::read(path) {
        Ok(document) => document,
        Err(e) => return of_parse_error(path, &e),
    };
    let hinted = hinted_documents(&document, path, known);
    if hinted.is_empty() {
        return assess(schema, &document);
    }
    let all: Vec<PathBuf> = known.iter().cloned().chain(hinted).collect();
    match read_schema(&all) {
        Ok(schema) => assess(&schema, &document),
        // Hints that do not lead to a schema are of no use.
        Err(_) => assess(schema, &document),
    }
}

fn assess(schema: &Schema, document: &Document) -> Outcome {
    match schema.assess(document, &ValidationOptions::default()) {
        Ok(result) => match result.violations().first() {
            None => Outcome::Valid,
            Some(violation) => Outcome::Invalid(violation.to_string()),
        },
        Err(e) => Outcome::of_error(&e),
    }
}

fn guarded<T>(work: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(work)).ok()
}

fn judge(test: &Node, outcome: Option<Outcome>) -> (Status, String) {
    let current = children(test, "current").next();
    let status = current.and_then(|c| attr(&c, "status")).unwrap_or_default();
    let Some(wanted) = expected(test) else {
        return (Status::NotApplicable, "no expected result for this configuration".to_owned());
    };
    let fail = |got: &str, why: &str| (Status::Fail, format!("[{status}] expected {wanted}, got {got}: {why}"));
    match (wanted.as_str(), outcome) {
        (_, None) => fail("a panic", ""),
        (_, Some(Outcome::Unsupported(why))) => (Status::Unsupported, why),
        ("valid", Some(Outcome::Valid)) | ("invalid" | "notKnown", Some(Outcome::Invalid(_))) => {
            (Status::Pass, String::new())
        }
        ("valid", Some(Outcome::Invalid(why))) => fail("invalid", &why),
        ("invalid" | "notKnown", Some(Outcome::Valid)) => fail("valid", ""),
        _ => (Status::NotApplicable, format!("the expected result is '{wanted}'")),
    }
}

fn run_group(set: &str, directory: &Path, group: &Node, applicable: bool, results: &mut Vec<TestResult>) {
    let group_name = attr(group, "name").unwrap_or_default();
    let applicable = applicable && applies(group);
    let mut record = |test: &Node, status: Status, detail: String, time: Duration| {
        let name = format!("{group_name}/{}", attr(test, "name").unwrap_or_default());
        results.push(TestResult { set: set.to_owned(), name, status, detail, time });
    };
    // Without a schema test, only the built-in components are available.
    let mut schema = Schema::builder().build().ok();
    let mut documents = Vec::new();
    let mut rejected_as_expected = false;
    for test in children(group, "schemaTest") {
        if !applicable || !applies(&test) {
            schema = None;
            record(&test, Status::NotApplicable, "not for XSD 1.1".to_owned(), Duration::ZERO);
            continue;
        }
        let start = Instant::now();
        documents = schema_documents(directory, &test);
        let result = guarded(|| read_schema(&documents));
        let time = start.elapsed();
        let outcome = match result {
            None => None,
            Some(Ok(s)) => {
                schema = Some(s);
                Some(Outcome::Valid)
            }
            Some(Err(outcome)) => {
                schema = None;
                Some(outcome)
            }
        };
        rejected_as_expected = matches!(outcome, Some(Outcome::Invalid(_)))
            && matches!(expected(&test).as_deref(), Some("invalid" | "indeterminate"));
        let (status, detail) = judge(&test, outcome);
        record(&test, status, detail, time);
    }
    for test in children(group, "instanceTest") {
        if !applicable || !applies(&test) {
            record(&test, Status::NotApplicable, "not for XSD 1.1".to_owned(), Duration::ZERO);
            continue;
        }
        let Some(schema) = &schema else {
            // Without a schema nothing was validated, so this is no pass.
            let (status, detail) = match expected(&test).as_deref() {
                _ if rejected_as_expected => (Status::NotApplicable, "the schema is invalid, as expected"),
                Some("valid" | "invalid" | "notKnown") => (Status::Fail, "the schema was not accepted"),
                _ => (Status::NotApplicable, "no expected result for this configuration"),
            };
            record(&test, status, detail.to_owned(), Duration::ZERO);
            continue;
        };
        let start = Instant::now();
        let document = children(&test, "instanceDocument").next().map(|d| directory.join(href(&d))).unwrap_or_default();
        let outcome = guarded(|| validate(schema, &documents, &document));
        let time = start.elapsed();
        let (status, detail) = judge(&test, outcome);
        record(&test, status, detail, time);
    }
}

fn run_set(path: &Path, filter: Option<&str>) -> Result<Vec<TestResult>, String> {
    let root = load(path)?;
    let directory = path.parent().unwrap_or(Path::new("")).to_path_buf();
    let set = attr(&root, "name").unwrap_or_default();
    let applicable = applies(&root);
    let mut results = Vec::new();
    for group in children(&root, "testGroup") {
        let name = attr(&group, "name").unwrap_or_default();
        if filter.is_none_or(|f| set.contains(f) || name.contains(f)) {
            run_group(&set, &directory, &group, applicable, &mut results);
        }
    }
    Ok(results)
}

struct Options {
    root: PathBuf,
    filter: Option<String>,
    report: PathBuf,
}

fn parse_args() -> Result<Options, String> {
    let mut options = Options {
        root: PathBuf::from("tests/conformance/xsdtests"),
        filter: None,
        report: PathBuf::from("tests/conformance/reports/xsd-report.txt"),
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--filter" => options.filter = Some(args.next().ok_or("--filter needs a value")?),
            "--report" => options.report = PathBuf::from(args.next().ok_or("--report needs a value")?),
            "--help" | "-h" => return Err("usage: xsd-runner [SUITE_DIR] [--filter TEXT] [--report FILE]".into()),
            other => options.root = PathBuf::from(other),
        }
    }
    Ok(options)
}

fn run_all(options: &Options) -> Result<(Vec<TestResult>, Vec<String>), String> {
    let _ = entities::allow(&options.root);
    let suite = load(&options.root.join("suite.xml"))?;
    let mut sets: Vec<PathBuf> = children(&suite, "testSetRef").map(|r| options.root.join(href(&r))).collect();
    // Start the largest sets first.
    sets.sort_by_key(|p| std::cmp::Reverse(std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)));
    let next = AtomicUsize::new(0);
    let collected = Mutex::new((Vec::new(), Vec::new()));
    let work = || {
        while let Some(path) = sets.get(next.fetch_add(1, Ordering::Relaxed)) {
            let result = run_set(path, options.filter.as_deref());
            if let Ok(mut all) = collected.lock() {
                match result {
                    Ok(results) => all.0.extend(results),
                    Err(e) => all.1.push(e),
                }
            }
        }
    };
    std::thread::scope(|scope| {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        for _ in 0..threads {
            // Test sets are large documents, so this is generous.
            let _ = std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(scope, work);
        }
    });
    let (mut results, errors) = collected.into_inner().map_err(|_| "a worker failed".to_owned())?;
    results.sort_by(|a, b| (&a.set, &a.name).cmp(&(&b.set, &b.name)));
    Ok((results, errors))
}

/// The summary, the whole report and the number of unexplained failures.
fn report(results: &[TestResult], errors: &[String]) -> (String, String, usize) {
    let deviations = deviations();
    let reason = |r: &TestResult| {
        let test = format!("{} {}", r.set, r.name);
        deviations.iter().position(|(_, tests)| tests.contains(test.as_str()))
    };
    let failures: Vec<(&TestResult, Option<usize>)> =
        results.iter().filter(|r| r.status == Status::Fail).map(|r| (r, reason(r))).collect();
    let unexplained = failures.iter().filter(|(_, reason)| reason.is_none()).count();
    let count = |status: Status| results.iter().filter(|r| r.status == status).count();
    let (pass, fail, unsupported) = (count(Status::Pass), count(Status::Fail), count(Status::Unsupported));
    let applicable = pass + fail + unsupported;
    let mut summary = String::new();
    let _ = writeln!(summary, "XML Schema test suite (XSD 1.1) results");
    let _ = writeln!(summary, "total tests:     {}", results.len());
    let _ = writeln!(summary, "passed:          {pass}");
    let _ = writeln!(summary, "failed:          {fail} ({unexplained} without a known reason)");
    let _ = writeln!(summary, "unsupported:     {unsupported}");
    let _ = writeln!(summary, "not applicable:  {}", count(Status::NotApplicable));
    let rate = 100.0 * pass as f64 / applicable.max(1) as f64;
    let _ = writeln!(summary, "pass rate (of applicable): {rate:.2}%");
    let _ = writeln!(summary, "test sets that failed to load: {}", errors.len());

    let mut text = summary.clone();
    for e in errors {
        let _ = writeln!(text, "  {e}");
    }
    let mut sets: BTreeMap<&str, [usize; 4]> = BTreeMap::new();
    for r in results {
        sets.entry(&r.set).or_default()[r.status as usize] += 1;
    }
    let _ = writeln!(text, "\nPer test set (pass/fail/unsupported/not applicable):");
    for (set, [p, f, u, n]) in &sets {
        let _ = writeln!(text, "  {set}: {p}/{f}/{u}/{n}");
    }
    let mut list = |title: &str, tests: &mut dyn Iterator<Item = &TestResult>| {
        let _ = writeln!(text, "\n{title}:");
        for r in tests {
            let _ = writeln!(text, "  {} {}: {}", r.set, r.name, r.detail.replace('\n', " "));
        }
    };
    list("Failures", &mut failures.iter().filter(|(_, i)| i.is_none()).map(|(r, _)| *r));
    for (index, (reason, _)) in deviations.iter().enumerate() {
        let title = format!("Failures with a known reason: {reason}");
        list(&title, &mut failures.iter().filter(|(_, i)| *i == Some(index)).map(|(r, _)| *r));
    }
    list("Unsupported", &mut results.iter().filter(|r| r.status == Status::Unsupported));
    let _ = writeln!(text, "\nSlow tests:");
    for r in results.iter().filter(|r| r.time > SLOW) {
        let _ = writeln!(text, "  {} {}: {:.1} s", r.set, r.name, r.time.as_secs_f64());
    }
    (summary, text, unexplained)
}

fn main() -> ExitCode {
    let options = match parse_args() {
        Ok(o) => o,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    let (results, errors) = match run_all(&options) {
        Ok(r) => r,
        Err(message) => {
            eprintln!("cannot run the suite: {message}\nSee tests/conformance/README.md for how to fetch it.");
            return ExitCode::from(2);
        }
    };
    let (summary, text, unexplained) = report(&results, &errors);
    print!("{summary}");
    if let Some(directory) = options.report.parent() {
        let _ = std::fs::create_dir_all(directory);
    }
    match std::fs::write(&options.report, text) {
        Ok(()) => println!("\nreport written to {}", options.report.display()),
        Err(e) => eprintln!("cannot write the report: {e}"),
    }
    let clean = errors.is_empty() && unexplained == 0;
    if clean { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
