//! A dependency-free runner for the W3C XSLT 3.0 test suite
//! (<https://github.com/w3c/xslt30-test>).
//!
//! Usage: `xslt-runner [SUITE_DIR] [--filter PREFIX] [--exclude PREFIX] [--report FILE]
//! [--streaming] [--threads N] [--verbose]`
//!
//! The suite is not bundled: clone it into `tests/conformance/xslt30-test`
//! (see `tests/conformance/README.md`). Every test receives exactly one of
//! the statuses pass, fail, known, unsupported or not-applicable; nothing is
//! counted as passed unless its assertions were evaluated and held. Tests
//! for the optional streaming feature do not apply, as Nimloth does not claim it.
//! With `--streaming` only they are run, and documents are processed while they
//! are read. Results are also written in parts and compared with the whole.

#![forbid(unsafe_code)]

mod assertions;
mod canonical;
mod catalog;
mod dependencies;
mod environment;

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use nimloth::xslt::{Outcome, Stylesheet, StylesheetBuilder, Transformation};
use nimloth::{DateTime, Decimal, Error, EvaluationLimits, Item, Node, NodeKind, Sequence, XmlVersion};

use assertions::{Verdict, Yield};
use catalog::{attr, child, children, file_uri, is, qname, read};
use dependencies::Choices;
use environment::{Environment, parameter};

/// Failures with a known reason; the file says how they are listed.
const DEVIATIONS: &str = include_str!("deviations.txt");

/// The same for tests that only run with `--streaming`.
const STREAMING_DEVIATIONS: &str = include_str!("streaming.txt");

#[derive(Default, Clone, Copy)]
struct Totals {
    pass: usize,
    fail: usize,
    known: usize,
    unsupported: usize,
    not_applicable: usize,
}

impl Totals {
    fn add(&mut self, other: Totals) {
        self.pass += other.pass;
        self.fail += other.fail;
        self.known += other.known;
        self.unsupported += other.unsupported;
        self.not_applicable += other.not_applicable;
    }

    fn total(&self) -> usize {
        self.pass + self.fail + self.known + self.unsupported + self.not_applicable
    }
}

#[derive(Clone)]
struct Options {
    root: PathBuf,
    filter: Option<String>,
    /// Test sets that are not run; these do not appear in the results.
    exclude: Option<String>,
    report: PathBuf,
    verbose: bool,
    streaming: bool,
    threads: usize,
}

const REPORT: &str = "tests/conformance/reports/xslt-report.txt";
const STREAMING_REPORT: &str = "tests/conformance/reports/xslt-streaming-report.txt";
const USAGE: &str = "usage: xslt-runner [SUITE_DIR] [--filter PREFIX] [--exclude PREFIX] [--report FILE] [--streaming] [--threads N] [--verbose]";

fn parse_args() -> Result<Options, String> {
    let mut options = Options {
        root: PathBuf::from("tests/conformance/xslt30-test"),
        filter: None,
        exclude: None,
        report: PathBuf::from(REPORT),
        verbose: false,
        streaming: false,
        threads: std::thread::available_parallelism().map_or(4, usize::from).min(16),
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--filter" => options.filter = Some(args.next().ok_or("--filter needs a value")?),
            "--exclude" => options.exclude = Some(args.next().ok_or("--exclude needs a value")?),
            "--report" => options.report = PathBuf::from(args.next().ok_or("--report needs a value")?),
            "--threads" => {
                let value = args.next().ok_or("--threads needs a value")?;
                options.threads = value.parse().map_err(|_| "--threads needs a number")?;
            }
            "--streaming" => options.streaming = true,
            "--verbose" => options.verbose = true,
            "--help" | "-h" => return Err(USAGE.into()),
            other => options.root = PathBuf::from(other),
        }
    }
    if options.streaming && options.report == Path::new(REPORT) {
        options.report = PathBuf::from(STREAMING_REPORT);
    }
    Ok(options)
}

fn deviation(test: &str, streaming: bool) -> Option<&'static str> {
    let mut reason = "";
    let list = if streaming { STREAMING_DEVIATIONS } else { DEVIATIONS };
    for line in list.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        if let Some(text) = line.strip_prefix('=') {
            reason = text.trim();
            continue;
        }
        let found = match line.strip_suffix('*') {
            Some(prefix) => test.starts_with(prefix),
            None => test == line,
        };
        if found {
            return Some(reason);
        }
    }
    None
}

/// The results of a test set.
#[derive(Default)]
struct Report {
    set: String,
    totals: Totals,
    failures: Vec<String>,
    known: Vec<String>,
    unsupported: BTreeMap<String, usize>,
    not_applicable: BTreeMap<String, usize>,
}

/// A test set that is being run.
struct Runner<'a> {
    options: &'a Options,
    directory: PathBuf,
    base: String,
    environments: HashMap<String, Environment>,
    report: Report,
    /// What the test set needs.
    choices: Choices,
    /// Whether the test set as a whole needs the streaming feature.
    for_streaming: bool,
    /// How many tests read documents while they processed them.
    streamed: &'a AtomicUsize,
}

/// How a test is run and what it yields.
struct Run {
    outcome: Result<Outcome, Error>,
    warnings: usize,
    output_uri: Option<String>,
    variable: Option<String>,
    serialized: bool,
    /// What is different when the results are written in parts.
    deviation: Option<String>,
}

impl Runner<'_> {
    fn environment(&self, case: &Node) -> Environment {
        let Some(node) = child(case, "environment") else { return Environment::default() };
        match attr(&node, "ref") {
            Some(name) => self.environments.get(&name).cloned().unwrap_or_else(|| Environment {
                unsupported: Some(format!("unknown environment {name}")),
                ..Environment::default()
            }),
            None => {
                let mut environment = Environment::default();
                environment.add(&node, &self.directory, &self.base);
                environment
            }
        }
    }

    /// Compiles the stylesheet of a test.
    fn compile(&self, environment: &Environment, choices: &Choices) -> Result<Stylesheet, Error> {
        let mut builder: StylesheetBuilder =
            Stylesheet::builder().resources(Arc::new(environment.resources(false))).max_steps(200_000_000);
        builder = builder
            .allow_unescaped_output(choices.unescaped_output)
            .check_streamability(self.options.streaming && !choices.streaming_fallback)
            .prefer_lowest_package_versions(choices.lowest_packages);
        if choices.xml_11 {
            builder = builder.xml_version(XmlVersion::V1_1);
        }
        for schema in &environment.schemas {
            builder = builder.schema(&schema.root());
        }
        for package in &environment.packages {
            builder = builder.package(read(&self.directory.join(&package.file))?.root());
        }
        for parameter in environment.parameters.iter().filter(|p| p.is_static) {
            builder = builder.parameter(parameter.name.clone(), parameter.value.clone());
        }
        match &environment.stylesheet {
            Some(file) => builder.compile(&read(&self.directory.join(file))?.root()),
            None => {
                let source = environment.item.as_ref().and_then(Item::as_node).map(Node::root);
                let found = source.filter(|_| environment.defines_stylesheet).and_then(|s| associated(&s));
                let Some((source, href)) = found else {
                    return Err(Error::unsupported("a test without stylesheet"));
                };
                let (file, id) = href.split_once('#').unwrap_or((href.as_str(), ""));
                let root = if file.is_empty() { source } else { read(&self.directory.join(file))?.root() };
                if id.is_empty() {
                    return builder.compile(&root);
                }
                let by_id = format!("(id('{id}'), //*[@xml:id = '{id}' or @id = '{id}'])[1]");
                let found = environment::evaluate(&root, &by_id, Some(&Item::Node(root.clone())), &self.base)?;
                match found.first() {
                    Some(Item::Node(element)) => builder.compile(element),
                    _ => Err(Error::new("XTRE1160", "there is no such stylesheet")),
                }
            }
        }
    }

    fn run(&self, test: &Node, environment: &Environment, choices: &Choices) -> Result<Run, String> {
        let output = child(test, "output");
        let file = output.as_ref().and_then(|o| attr(o, "file"));
        let output_uri = match file.as_deref() {
            Some("#absent") => None,
            Some(file) => Some(file_uri(&self.directory.join(file))),
            None => Some(file_uri(&self.directory.join("results/principal.xml"))),
        };
        let serialized = output.as_ref().is_some_and(|o| is(o, "serialize", "yes"));
        let mut run = Run {
            outcome: Err(Error::unsupported("nothing")),
            warnings: 0,
            output_uri,
            variable: output.as_ref().and_then(|o| attr(o, "result-var")),
            serialized,
            deviation: None,
        };
        let stylesheet = match self.compile(environment, choices) {
            Ok(stylesheet) => stylesheet,
            Err(e) => {
                run.outcome = Err(e);
                return Ok(run);
            }
        };
        run.warnings = stylesheet.warnings().len();
        let limits = EvaluationLimits::default()
            .max_sequence_length(5_000_000)
            .max_string_length(64 << 20)
            .max_steps(200_000_000);
        let mut transformation = Transformation::new(&stylesheet)
            .current_date_time(now()?)
            .resources(Arc::new(environment.resources(self.options.streaming)))
            .limits(limits)
            .assertions(choices.assertions)
            .global_context_item(environment.item.clone());
        if self.options.streaming {
            // Documents are read again whenever that is possible.
            transformation = transformation.remembered_part_size(0);
        }
        if choices.html_4 {
            transformation = transformation.default_html_version("4.01");
        }
        if let Some(uri) = &run.output_uri {
            transformation = transformation.output_uri(uri);
        }
        match output.as_ref().and_then(|o| attr(o, "tree")).as_deref() {
            Some("no") => transformation = transformation.build_tree(false),
            Some("yes") => transformation = transformation.build_tree(true),
            _ => {}
        }
        for p in environment.parameters.iter().filter(|p| !p.is_static) {
            transformation = transformation.parameter(p.name.clone(), p.value.clone());
        }
        let mut selection = environment.item.clone().map(Sequence::one);
        if let Some(uri) = environment.source_uri.as_deref().filter(|_| self.options.streaming) {
            // It is read while it is processed, if its mode is streamable.
            let selects = child(test, "initial-mode").is_some_and(|m| attr(&m, "select").is_some());
            let starts_elsewhere = child(test, "initial-template").or(child(test, "initial-function")).is_some();
            if !selects && !starts_elsewhere {
                transformation = transformation.source_uri(uri);
                selection = None;
            }
        }
        let passed = |transformation: Transformation<'_>, node: &Node| -> Result<Vec<environment::Parameter>, String> {
            let _ = &transformation;
            children(node, "param").map(|p| parameter(&p, &self.base)).collect()
        };
        if let Some(node) = child(test, "initial-template") {
            let name = attr(&node, "name").unwrap_or_else(|| "xsl:initial-template".to_owned());
            let name = if name == "xsl:initial-template" {
                nimloth::QName::new(Some("http://www.w3.org/1999/XSL/Transform"), "initial-template")
            } else {
                qname(&node, &name)
            };
            transformation = transformation.initial_template(name);
            for p in passed(transformation.clone(), &node)? {
                transformation = transformation.template_parameter(p.name, p.value, p.tunnel);
            }
        }
        if let Some(node) = child(test, "initial-mode") {
            match attr(&node, "name").as_deref() {
                name @ (Some("#unnamed" | "#default") | None)
                    if attr(&node, "select").is_none()
                        && child(test, "initial-template").is_none()
                        && (name != Some("#default") || environment.item.is_none()) =>
                {
                    transformation = transformation.initial_mode(None);
                }
                // Not the mode without name, if the stylesheet has another
                // default.
                None | Some("#default") => {}
                Some("#unnamed") => transformation = transformation.initial_mode(None),
                Some(name) => transformation = transformation.initial_mode(Some(qname(&node, name))),
            }
            if let Some(select) = attr(&node, "select") {
                let value = environment::evaluate(&node, &select, environment.item.as_ref(), &self.base);
                selection = Some(value.map_err(|e| format!("cannot select the initial items: {e}"))?);
            }
            for p in passed(transformation.clone(), &node)? {
                transformation = transformation.template_parameter(p.name, p.value, p.tunnel);
            }
        }
        if let Some(node) = child(test, "initial-function") {
            let name = qname(&node, &attr(&node, "name").unwrap_or_default());
            let arguments = passed(transformation.clone(), &node)?.into_iter().map(|p| p.value).collect();
            transformation = transformation.initial_function(name, arguments);
        }
        if let Some(selection) = selection {
            transformation = transformation.selection(selection);
        }
        let again = transformation.clone();
        let outcome = transformation.run();
        if let Ok(results) = outcome.result() {
            run.deviation = compare_written(again, results).err();
        }
        self.streamed.fetch_add(usize::from(outcome.streamed_documents() > 0), Ordering::Relaxed);
        run.outcome = Ok(outcome);
        Ok(run)
    }

    fn judge(&self, case: &Node) -> Verdict {
        let Some(test) = child(case, "test") else {
            return Verdict::Unsupported("there is no test".to_owned());
        };
        let Some(assertion) = child(case, "result").and_then(|r| catalog::elements(&r).next()) else {
            return Verdict::Unsupported("test case has no result".to_owned());
        };
        let mut environment = self.environment(case);
        environment.add(&test, &self.directory, &self.base);
        if let Some(reason) = environment.unsupported.take() {
            return Verdict::Unsupported(reason);
        }
        let mut choices = self.choices.clone();
        choices.add(case);
        let run = match self.run(&test, &environment, &choices) {
            Ok(run) => run,
            Err(reason) => return Verdict::Unsupported(reason),
        };
        let results = Yield {
            outcome: run.outcome.as_ref(),
            warnings: run.warnings,
            directory: &self.directory,
            output_uri: run.output_uri.as_deref(),
            variable: run.variable,
            serialized: run.serialized,
            schema: (!environment.schemas.is_empty())
                .then(|| {
                    let builder = nimloth::Schema::builder().allow_file_access();
                    environment.schemas.iter().fold(builder, nimloth::SchemaBuilder::schema).build().ok()
                })
                .flatten(),
        };
        match (assertions::evaluate(&assertion, &results), run.deviation) {
            (Verdict::Pass, Some(deviation)) => Verdict::Fail(deviation),
            (verdict, _) => verdict,
        }
    }

    fn run_case(&mut self, case: &Node) {
        let name = attr(case, "name").unwrap_or_default();
        if self.options.filter.as_ref().is_some_and(|f| !name.starts_with(f) && !self.report.set.starts_with(f)) {
            return;
        }
        let mut applies = dependencies::check(case, self.options.streaming);
        // Only what does not run otherwise.
        if self.options.streaming && !self.for_streaming && dependencies::check(case, false).is_ok() {
            applies = Err("not for streaming".to_owned());
        }
        if let Err(reason) = applies {
            self.report.totals.not_applicable += 1;
            *self.report.not_applicable.entry(reason).or_default() += 1;
            return;
        }
        let start = std::time::Instant::now();
        if self.options.verbose {
            println!("start {name}");
        }
        let verdict = catch_unwind(AssertUnwindSafe(|| self.judge(case)))
            .unwrap_or_else(|_| Verdict::Fail("PANIC during the test".into()));
        if self.options.verbose {
            println!("end {name} {}", start.elapsed().as_millis());
        }
        let report = &mut self.report;
        let reason = deviation(&name, self.options.streaming);
        match (verdict, reason) {
            (Verdict::Pass, Some(_)) => {
                report.totals.fail += 1;
                report.failures.push(format!("FAIL {}/{name}: passes although a deviation is listed", report.set));
            }
            (Verdict::Pass, None) => report.totals.pass += 1,
            (Verdict::Fail(message), Some(reason)) => {
                report.totals.known += 1;
                report.known.push(format!("KNOWN {}/{name}: {reason}\n     {message}", report.set));
            }
            (Verdict::Fail(message), None) => {
                report.totals.fail += 1;
                report.failures.push(format!("FAIL {}/{name}: {message}", report.set));
            }
            (Verdict::Unsupported(message), _) => {
                report.totals.unsupported += 1;
                let key: String = message.chars().take(160).collect();
                *report.unsupported.entry(key).or_default() += 1;
            }
        }
    }
}

/// The stylesheet that a document names with `xml-stylesheet`.
fn associated(source: &Node) -> Option<(Node, String)> {
    let instruction = source.children().find(|n| {
        n.kind() == NodeKind::ProcessingInstruction && n.name().is_some_and(|n| n.local_name() == "xml-stylesheet")
    })?;
    let text = instruction.string_value();
    let (_, rest) = text.split_once("href")?;
    let rest = rest.trim_start().strip_prefix('=')?.trim_start();
    let quote = rest.chars().next()?;
    let href = rest.get(1..)?.split(quote).next()?;
    Some((source.clone(), href.to_owned()))
}

/// The time, which all runs of a transformation are to have.
fn now() -> Result<DateTime, String> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| e.to_string())?;
    let seconds = i64::try_from(now.as_secs()).map_err(|e| e.to_string())?;
    DateTime::from_unix_seconds(&Decimal::from_parts(i128::from(seconds), 0), 0).map_err(|e| e.to_string())
}

/// Text without the numbers of documents in the results of `fn:generate-id`,
/// which are others each time.
fn without_ids(text: &str) -> String {
    let mut parts = text.split('d');
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let rest = part.trim_start_matches(|c: char| c.is_ascii_digit());
        out.push('d');
        out.push_str(if rest.len() < part.len() && rest.starts_with('n') { rest } else { part });
    }
    out
}

/// Runs a transformation again, writes its results in parts and keeps them as
/// text. They must be the same.
fn compare_written(transformation: Transformation<'_>, results: &nimloth::xslt::Results) -> Result<(), String> {
    /// The bytes of a result.
    struct Written(Arc<Mutex<BTreeMap<Option<String>, Vec<u8>>>>, Option<String>);

    impl Write for Written {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if let Ok(mut all) = self.0.lock() {
                all.entry(self.1.clone()).or_default().extend_from_slice(bytes);
            }
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut expected = BTreeMap::new();
    let principal = (!results.principal_is_absent()).then_some(results.principal());
    for result in principal.into_iter().chain(results.secondary()) {
        match result.to_bytes() {
            Ok(bytes) => expected.insert(result.uri().map(str::to_owned), bytes),
            Err(_) => return Ok(()),
        };
    }
    let texts = transformation.clone().text_results(true).result_part_size(1).run().into_result();
    let texts = texts.map_err(|e| format!("an error when the results are text: {e}"))?;
    let principal = (!texts.principal_is_absent()).then_some(texts.principal());
    let mut found = BTreeMap::new();
    for result in principal.into_iter().chain(texts.secondary()) {
        found.insert(result.uri().map(str::to_owned), result.to_bytes().map_err(|e| e.to_string())?);
    }
    let comparable = |all: &BTreeMap<_, Vec<u8>>| -> Vec<(Option<String>, String)> {
        all.iter().map(|(uri, bytes)| (Option::clone(uri), without_ids(&String::from_utf8_lossy(bytes)))).collect()
    };
    if comparable(&found) != comparable(&expected) {
        return Err(format!("not the same as text: {:?} instead of {:?}", comparable(&found), comparable(&expected)));
    }
    let written = Arc::new(Mutex::new(BTreeMap::new()));
    let shared = Arc::clone(&written);
    let open = move |uri: Option<&str>| {
        let uri = uri.map(str::to_owned);
        if let Ok(mut all) = shared.lock() {
            all.insert(uri.clone(), Vec::new());
        }
        Ok(Box::new(Written(Arc::clone(&shared), uri)) as Box<dyn Write>)
    };
    if let Err(e) = transformation.write_results(open).result_part_size(1).run().into_result() {
        return Err(format!("an error when the results are written: {e}"));
    }
    let Ok(written) = written.lock() else { return Ok(()) };
    for (uri, bytes) in &expected {
        let found = written.get(uri).map(|b| without_ids(&String::from_utf8_lossy(b)));
        let wanted = without_ids(&String::from_utf8_lossy(bytes));
        if found.as_ref() != Some(&wanted) {
            let name = uri.as_deref().unwrap_or_default();
            return Err(format!(
                "the result {name} is not the same when it is written: {found:?} instead of {wanted:?}"
            ));
        }
    }
    Ok(())
}

fn run_test_set(path: &Path, options: &Options, streamed: &AtomicUsize) -> Result<Report, String> {
    let loaded = catalog::load(path)?;
    let set = attr(&loaded.element, "name").unwrap_or_default();
    let mut runner = Runner {
        options,
        base: file_uri(path),
        directory: loaded.directory,
        environments: HashMap::new(),
        report: Report { set, ..Report::default() },
        choices: Choices::default(),
        for_streaming: dependencies::check(&loaded.element, false).is_err(),
        streamed,
    };
    runner.choices.add(&loaded.element);
    let cases: Vec<Node> = children(&loaded.element, "test-case").collect();
    if let Err(reason) = dependencies::check(&loaded.element, options.streaming) {
        runner.report.totals.not_applicable += cases.len();
        runner.report.not_applicable.insert(reason, cases.len());
        return Ok(runner.report);
    }
    for node in children(&loaded.element, "environment") {
        if let Some(name) = attr(&node, "name") {
            let mut environment = Environment::default();
            environment.add(&node, &runner.directory, &runner.base);
            runner.environments.insert(name, environment);
        }
    }
    for case in &cases {
        runner.run_case(case);
    }
    Ok(runner.report)
}

fn write_map(out: &mut String, title: &str, map: &BTreeMap<String, usize>) {
    out.push_str(&format!("\n{title}:\n"));
    let mut entries: Vec<_> = map.iter().collect();
    entries.sort_by(|a, b| b.1.cmp(a.1));
    for (reason, count) in entries {
        out.push_str(&format!("{count:>6}  {reason}\n"));
    }
}

fn run(options: &Options) -> Result<(), String> {
    let _ = catalog::allow(&options.root);
    let loaded = catalog::load(&options.root.join("catalog.xml")).map_err(|e| {
        format!("{e}\nThe suite is expected in {} (see tests/conformance/README.md)", options.root.display())
    })?;
    let files: Vec<PathBuf> = children(&loaded.element, "test-set")
        .filter(|set| {
            // A filter names a test set or a test, whose name starts with
            // that of its set.
            let name = attr(set, "name").unwrap_or_default();
            if options.exclude.as_ref().is_some_and(|e| name.starts_with(e.as_str())) {
                return false;
            }
            options.filter.as_ref().is_none_or(|f| name.starts_with(f.as_str()) || f.starts_with(name.as_str()))
        })
        .filter_map(|set| attr(&set, "file"))
        .map(|file| loaded.directory.join(file))
        .collect();
    let next = AtomicUsize::new(0);
    let streamed = AtomicUsize::new(0);
    let reports: Mutex<Vec<(usize, Result<Report, String>)>> = Mutex::new(Vec::new());
    let work = || {
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            let Some(file) = files.get(index) else { break };
            let report = run_test_set(file, options, &streamed);
            if let Ok(mut reports) = reports.lock() {
                reports.push((index, report));
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..options.threads.max(1) {
            let _ = std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(scope, work);
        }
    });
    // What is left if no thread could start.
    work();
    let mut reports = reports.into_inner().map_err(|e| e.to_string())?;
    reports.sort_by_key(|(index, _)| *index);
    let mut grand = Totals::default();
    let mut lines = String::new();
    let (mut failures, mut known, mut load_errors) = (String::new(), String::new(), String::new());
    let (mut unsupported, mut not_applicable) = (BTreeMap::new(), BTreeMap::new());
    let mut broken = 0;
    for (_, report) in reports {
        let report = match report {
            Ok(report) => report,
            Err(e) => {
                broken += 1;
                load_errors.push_str(&format!("{e}\n"));
                continue;
            }
        };
        let t = report.totals;
        grand.add(t);
        lines.push_str(&format!(
            "{:<40} pass {:>5}  fail {:>5}  known {:>4}  unsupported {:>5}  n/a {:>5}\n",
            report.set, t.pass, t.fail, t.known, t.unsupported, t.not_applicable
        ));
        report.failures.iter().for_each(|f| failures.push_str(&format!("{f}\n")));
        report.known.iter().for_each(|f| known.push_str(&format!("{f}\n")));
        for (key, count) in report.unsupported {
            *unsupported.entry(key).or_default() += count;
        }
        for (key, count) in report.not_applicable {
            *not_applicable.entry(key).or_default() += count;
        }
    }
    let applicable = grand.total() - grand.not_applicable;
    let summary = format!(
        "XSLT 3.0 results{}\n\
         total tests:     {}\n\
         passed:          {}\n\
         failed:          {}\n\
         known reasons:   {}\n\
         unsupported:     {}\n\
         not applicable:  {}\n\
         pass rate (of applicable): {:.1}%\n\
         test sets that failed to load: {broken}\n",
        if options.streaming { ", tests for streaming" } else { "" },
        grand.total(),
        grand.pass,
        grand.fail,
        grand.known,
        grand.unsupported,
        grand.not_applicable,
        if applicable == 0 { 0.0 } else { grand.pass as f64 * 100.0 / applicable as f64 },
    );
    let summary = match options.streaming {
        true => format!("{summary}tests that read a document while it was processed: {}\n", streamed.into_inner()),
        false => summary,
    };
    println!("{summary}");
    let mut text = format!("{summary}\nPer test set:\n{lines}");
    write_map(&mut text, "Unsupported reasons", &unsupported);
    write_map(&mut text, "Reasons why tests do not apply", &not_applicable);
    text.push_str(&format!("\nLoad errors:\n{load_errors}\nKnown reasons:\n{known}\nFailures:\n{failures}"));
    if let Some(dir) = options.report.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut file = std::fs::File::create(&options.report).map_err(|e| e.to_string())?;
    file.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    println!("report written to {}", options.report.display());
    if grand.fail > 0 || broken > 0 {
        return Err(format!("{} tests failed, {broken} test sets failed to load", grand.fail));
    }
    Ok(())
}

fn main() -> ExitCode {
    let options = match parse_args() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    match run(&options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("xslt-runner: {e}");
            ExitCode::FAILURE
        }
    }
}
