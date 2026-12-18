//! A dependency-free runner for the W3C QT3 test suite
//! (<https://github.com/w3c/qt3tests>), restricted to tests applicable to
//! XPath 3.1 or, with `--xquery`, to XQuery 3.1.
//!
//! Usage: `qt3-runner [QT3_DIR] [--xquery] [--filter PREFIX] [--report FILE] [--verbose]`
//!
//! The suite is not bundled: clone it into `tests/conformance/qt3tests`
//! (see `tests/conformance/README.md`). Every test receives exactly one of
//! the statuses pass, fail, unsupported or not-applicable; nothing is
//! counted as passed unless its assertion was evaluated and held.

#![forbid(unsafe_code)]

mod assertions;
mod catalog;
mod dependencies;
mod entities;
mod environment;

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use nimloth::xquery::{Execution, ModuleFunction, Query, QueryBuilder};
use nimloth::{Error, EvaluationLimits, Node, Sequence, XPath};

use catalog::{attr, child, children};
use environment::{DocumentCache, Environment};

/// The result of evaluating a test expression.
pub type Outcome = Result<Sequence, Error>;

/// The verdict of an assertion.
pub enum Verdict {
    Pass,
    Fail(String),
    Unsupported(String),
}

#[derive(Default, Clone, Copy)]
struct Totals {
    pass: usize,
    fail: usize,
    unsupported: usize,
    not_applicable: usize,
}

impl Totals {
    fn add(&mut self, other: Totals) {
        self.pass += other.pass;
        self.fail += other.fail;
        self.unsupported += other.unsupported;
        self.not_applicable += other.not_applicable;
    }

    fn total(&self) -> usize {
        self.pass + self.fail + self.unsupported + self.not_applicable
    }
}

struct Options {
    root: PathBuf,
    filter: Option<String>,
    report: PathBuf,
    verbose: bool,
    /// Whether the tests for XQuery are run instead of those for XPath.
    xquery: bool,
}

fn parse_args() -> Result<Options, String> {
    let mut options = Options {
        root: PathBuf::from("tests/conformance/qt3tests"),
        filter: None,
        report: PathBuf::new(),
        verbose: false,
        xquery: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--filter" => options.filter = Some(args.next().ok_or("--filter needs a value")?),
            "--report" => options.report = PathBuf::from(args.next().ok_or("--report needs a value")?),
            "--verbose" => options.verbose = true,
            "--xquery" => options.xquery = true,
            "--help" | "-h" => {
                return Err(
                    "usage: qt3-runner [QT3_DIR] [--xquery] [--filter PREFIX] [--report FILE] [--verbose]".into()
                );
            }
            other => options.root = PathBuf::from(other),
        }
    }
    if options.report.as_os_str().is_empty() {
        let name = if options.xquery { "qt3-xquery-report.txt" } else { "qt3-report.txt" };
        options.report = Path::new("tests/conformance/reports").join(name);
    }
    Ok(options)
}

/// A library module of a test.
struct Module {
    namespace: String,
    location: String,
    text: String,
}

/// A query builder with the modules of a test.
fn with_modules(modules: &[Module], env: &Environment) -> QueryBuilder {
    let mut builder = modules.iter().fold(Query::builder(), |b, m| b.module(&m.namespace, Some(&m.location), &m.text));
    builder = builder.xml_version(env.xml_version);
    if let Some(schema) = &env.schema {
        builder = builder.scope(schema.as_xsd());
    }
    env.schema_documents.iter().fold(builder, |b, document| b.schema(&document.root()))
}

fn limits() -> EvaluationLimits {
    EvaluationLimits { max_sequence_length: 2_000_000, max_string_length: 64 << 20, ..EvaluationLimits::default() }
}

fn run_expression(expression: &str, env: &Environment, modules: &[Module]) -> Outcome {
    let mut builder = XPath::builder().xml_version(env.xml_version);
    for (prefix, uri) in env.namespaces.iter().chain(&env.variable_namespaces) {
        builder = builder.namespace(prefix, uri)?;
    }
    for (name, _) in &env.variables {
        builder = builder.variable(name)?;
    }
    if let Some(ns) = &env.default_element_namespace {
        builder = builder.default_element_namespace(ns);
    }
    // "#UNDEFINED" stands for an absent static base URI.
    if let Some(uri) = env.static_base_uri.as_deref().filter(|u| *u != "#UNDEFINED") {
        builder = builder.base_uri(uri);
    }
    for (uri, target) in &env.collations_declared {
        builder = builder.collation(uri, target);
    }
    if let Some(uri) = &env.default_collation {
        builder = builder.default_collation(uri)?;
    }
    for (name, format) in &env.decimal_formats {
        builder = builder.decimal_format(name.as_deref(), format.clone())?;
    }
    if let Some(schema) = &env.schema {
        builder = builder.schema(schema);
    }
    let compiled = builder.compile(expression)?;
    let mut resources = resources(env);
    resources.set_module_loader(Some(Arc::new(ModuleFunction::of(with_modules(modules, env)))));
    let mut evaluation = compiled.context().limits(limits()).resources(Arc::new(resources));
    if let Some(item) = &env.context_item {
        evaluation = evaluation.item(item.clone());
    }
    for (name, value) in &env.variables {
        evaluation = evaluation.variable(name, value.clone())?;
    }
    evaluation.evaluate()
}

/// Runs a test as a query.
fn run_query(text: &str, env: &Environment, modules: &[Module]) -> Outcome {
    assertions::set_output(None);
    let name = |name: &str| match name.split_once(':') {
        Some((prefix, local)) => {
            let uri = env
                .namespaces
                .iter()
                .chain(&env.variable_namespaces)
                .find(|(p, _)| p == prefix)
                .map(|(_, uri)| uri.as_str());
            nimloth::QName::with_prefix(Some(prefix), uri, local)
        }
        None => nimloth::QName::local(name),
    };
    let mut builder = with_modules(modules, env);
    for (prefix, uri) in &env.namespaces {
        builder = builder.namespace(prefix, uri)?;
    }
    for (variable, _) in &env.variables {
        builder = builder.variable(name(variable));
    }
    if let Some(ns) = &env.default_element_namespace {
        builder = builder.default_element_namespace(ns);
    }
    if let Some(uri) = env.static_base_uri.as_deref().filter(|u| *u != "#UNDEFINED") {
        builder = builder.base_uri(uri);
    }
    for (uri, target) in &env.collations_declared {
        builder = builder.collation(uri, target);
    }
    if let Some(uri) = &env.default_collation {
        builder = builder.default_collation(uri)?;
    }
    for (format_name, format) in &env.decimal_formats {
        let format_name = format_name.as_deref().map(|n| match n.strip_prefix("Q{").and_then(|n| n.split_once('}')) {
            Some((uri, local)) => nimloth::QName::new(Some(uri), local),
            None => name(n),
        });
        builder = builder.decimal_format(format_name, format.clone());
    }
    // As other processors do, queries write an XML declaration by default.
    builder = builder.output(nimloth::OutputParams { omit_xml_declaration: false, ..Default::default() });
    let resources = Arc::new(resources(env));
    let query = builder.resources(Arc::clone(&resources)).compile(text)?;
    let limits = EvaluationLimits { max_sequence_length: 12_000_000, ..limits() };
    let mut run = Execution::new(&query).limits(limits).resources(resources).context_item(env.context_item.clone());
    for (variable, value) in &env.variables {
        run = run.variable(name(variable), value.clone());
    }
    let result = run.run()?;
    assertions::set_output(Some(result.output_params().clone()));
    Ok(result.into_value())
}

/// The documents and texts of an environment.
fn resources(env: &Environment) -> nimloth::Resources {
    let mut resources = nimloth::Resources::new();
    resources.allow_file_access(true);
    resources.set_entity_resolver(entities::resolver());
    if let Some(language) = &env.default_language {
        // Any other value would be an error of the catalog.
        let _ = resources.set_default_language(language);
    }
    resources.set_transformer(Some(Arc::new(nimloth::xslt::TransformFunction::new())));
    let base = env.static_base_uri.as_deref().filter(|u| *u != "#UNDEFINED");
    let absolute = |uri: &str| -> String {
        if nimloth::uri::is_absolute(uri) {
            uri.to_owned()
        } else {
            base.and_then(|b| nimloth::uri::resolve(b, uri)).unwrap_or_else(|| uri.to_owned())
        }
    };
    for (uri, resource) in &env.resources {
        match resource {
            environment::Resource::Text(bytes) => resources.add_text(&absolute(uri), bytes.clone()),
            environment::Resource::Document(d) => resources.add_document(&absolute(uri), d.as_xdm().clone()),
        }
    }
    for (uri, items) in &env.collections {
        resources.add_collection(uri.as_deref().map(absolute).as_deref(), items.clone());
    }
    resources
}

/// The `file:` URI of a path.
pub(crate) fn file_uri(path: &Path) -> String {
    let absolute = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = absolute.to_string_lossy().replace(char::from(92), "/");
    let text = text.strip_prefix("//?/").unwrap_or(&text);
    let mut out = String::from("file://");
    if !text.starts_with('/') {
        out.push('/');
    }
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~:!$&'()*+,;=@".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

struct Runner {
    global_environments: HashMap<String, Environment>,
    cache: DocumentCache,
    failures: Vec<String>,
    unsupported: BTreeMap<String, usize>,
    not_applicable: BTreeMap<String, usize>,
    verbose: bool,
    xquery: bool,
    /// The URI of the test set file being run: the default static base URI.
    current_base: Option<String>,
    /// For tests that need a schema-aware processor but no declarations.
    empty_schema: Option<nimloth::Schema>,
}

impl Runner {
    fn environment(&mut self, test_case: &Node, local: &HashMap<String, Environment>, directory: &Path) -> Environment {
        match child(test_case, "environment") {
            Some(env) => match attr(&env, "ref") {
                Some(name) => {
                    local.get(&name).or_else(|| self.global_environments.get(&name)).cloned().unwrap_or_else(|| {
                        Environment {
                            unsupported: Some(format!("unknown environment {name}")),
                            ..Environment::default()
                        }
                    })
                }
                None => environment::load(&env, directory, &mut self.cache),
            },
            None => Environment::default(),
        }
    }

    fn run_test_case(
        &mut self,
        set: &str,
        test_case: &Node,
        local: &HashMap<String, Environment>,
        directory: &Path,
        set_awareness: Option<bool>,
    ) -> Totals {
        let mut totals = Totals::default();
        let name = attr(test_case, "name").unwrap_or_default();
        if let Err(reason) = dependencies::check(test_case, self.xquery) {
            if self.verbose {
                println!("n/a  {set}/{name}: {reason}");
            }
            totals.not_applicable += 1;
            *self.not_applicable.entry(reason).or_default() += 1;
            return totals;
        }
        let mut env = self.environment(test_case, local, directory);
        if env.static_base_uri.is_none() {
            env.static_base_uri.clone_from(&self.current_base);
        }
        env.xml_version = dependencies::xml_version(test_case);
        env.default_language = dependencies::default_language(test_case);
        match dependencies::schema_awareness(test_case).or(set_awareness) {
            Some(true) if env.schema.is_none() => env.schema.clone_from(&self.empty_schema),
            Some(false) => env.schema = None,
            _ => {}
        }
        let expression = match child(test_case, "test") {
            Some(t) => match attr(&t, "file") {
                Some(f) => std::fs::read_to_string(directory.join(f)).unwrap_or_default(),
                None => t.string_value(),
            },
            None => String::new(),
        };
        let modules: Vec<Module> = children(test_case, "module")
            .filter_map(|m| {
                let path = directory.join(attr(&m, "file")?);
                Some(Module {
                    namespace: attr(&m, "uri")?,
                    location: attr(&m, "location").unwrap_or_else(|| file_uri(&path)),
                    text: std::fs::read_to_string(&path).ok()?,
                })
            })
            .collect();
        let xquery = self.xquery;
        let verdict = if let Some(reason) = &env.unsupported {
            Verdict::Unsupported(reason.clone())
        } else {
            match assertions::result_assertion(test_case) {
                None => Verdict::Unsupported("test case has no result".into()),
                Some(assertion) => {
                    let run = catch_unwind(AssertUnwindSafe(|| {
                        let outcome = match xquery {
                            true => run_query(&expression, &env, &modules),
                            false => run_expression(&expression, &env, &modules),
                        };
                        assertions::set_directory(directory);
                        assertions::evaluate(&assertion, &outcome, &env.namespaces)
                    }));
                    run.unwrap_or_else(|_| Verdict::Fail("PANIC during evaluation".into()))
                }
            }
        };
        match verdict {
            Verdict::Pass => totals.pass += 1,
            Verdict::Fail(message) => {
                totals.fail += 1;
                self.failures.push(format!("FAIL {set}/{name}: {message}\n     expr: {}", expression.trim()));
            }
            Verdict::Unsupported(message) => {
                totals.unsupported += 1;
                let key: String = message.chars().take(80).collect();
                *self.unsupported.entry(key).or_default() += 1;
            }
        }
        totals
    }

    fn run_test_set(&mut self, path: &Path) -> Result<(String, Totals), String> {
        self.current_base = Some(file_uri(path));
        let loaded = catalog::load(path)?;
        let set = attr(&loaded.element, "name").unwrap_or_default();
        let mut totals = Totals::default();
        let cases: Vec<Node> = children(&loaded.element, "test-case").collect();
        if let Err(reason) = dependencies::check(&loaded.element, self.xquery) {
            totals.not_applicable += cases.len();
            *self.not_applicable.entry(reason).or_default() += cases.len();
            return Ok((set, totals));
        }
        let awareness = dependencies::schema_awareness(&loaded.element);
        let mut local = HashMap::new();
        for env in children(&loaded.element, "environment") {
            if let Some(name) = attr(&env, "name") {
                let e = environment::load(&env, &loaded.directory, &mut self.cache);
                local.insert(name, e);
            }
        }
        for case in &cases {
            let t = self.run_test_case(&set, case, &local, &loaded.directory, awareness);
            totals.add(t);
        }
        Ok((set, totals))
    }
}

fn run(options: Options) -> Result<(), String> {
    let catalog_path = options.root.join("catalog.xml");
    let _ = entities::allow(&options.root);
    let catalog = catalog::load(&catalog_path).map_err(|e| {
        format!("{e}\nThe QT3 suite is expected in {} (see tests/conformance/README.md)", options.root.display())
    })?;
    let mut runner = Runner {
        global_environments: HashMap::new(),
        cache: DocumentCache::default(),
        failures: Vec::new(),
        unsupported: BTreeMap::new(),
        not_applicable: BTreeMap::new(),
        verbose: options.verbose,
        xquery: options.xquery,
        current_base: None,
        empty_schema: nimloth::Schema::parse("<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'/>").ok(),
    };
    for env in children(&catalog.element, "environment") {
        if let Some(name) = attr(&env, "name") {
            let e = environment::load(&env, &catalog.directory, &mut runner.cache);
            runner.global_environments.insert(name, e);
        }
    }
    let mut grand = Totals::default();
    let mut lines = Vec::new();
    let mut load_errors = Vec::new();
    for set in children(&catalog.element, "test-set") {
        let (Some(name), Some(file)) = (attr(&set, "name"), attr(&set, "file")) else {
            continue;
        };
        if options.filter.as_ref().is_some_and(|f| !name.starts_with(f.as_str())) {
            continue;
        }
        match runner.run_test_set(&catalog.directory.join(&file)) {
            Ok((set_name, totals)) => {
                grand.add(totals);
                lines.push(format!(
                    "{set_name:<40} pass {:>5}  fail {:>5}  unsupported {:>5}  n/a {:>5}",
                    totals.pass, totals.fail, totals.unsupported, totals.not_applicable
                ));
            }
            Err(e) => load_errors.push(e),
        }
    }
    let applicable = grand.pass + grand.fail + grand.unsupported;
    let summary = format!(
        "QT3 ({}) results\n\
         total tests:     {}\n\
         passed:          {}\n\
         failed:          {}\n\
         unsupported:     {}\n\
         not applicable:  {}\n\
         pass rate (of applicable): {:.1}%\n\
         test sets that failed to load: {}\n",
        if options.xquery { "XQuery 3.1" } else { "XPath 3.1" },
        grand.total(),
        grand.pass,
        grand.fail,
        grand.unsupported,
        grand.not_applicable,
        if applicable == 0 { 0.0 } else { grand.pass as f64 * 100.0 / applicable as f64 },
        load_errors.len()
    );
    println!("{summary}");
    if let Some(dir) = options.report.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut report = String::new();
    report.push_str(&summary);
    report.push_str("\nPer test set:\n");
    for l in &lines {
        report.push_str(l);
        report.push('\n');
    }
    for (title, reasons) in [("Unsupported", &runner.unsupported), ("Not applicable", &runner.not_applicable)] {
        report.push_str(&format!("\n{title} reasons:\n"));
        let mut reasons: Vec<_> = reasons.iter().collect();
        reasons.sort_by(|a, b| b.1.cmp(a.1));
        for (reason, count) in reasons {
            report.push_str(&format!("{count:>6}  {reason}\n"));
        }
    }
    report.push_str("\nLoad errors:\n");
    for e in &load_errors {
        report.push_str(e);
        report.push('\n');
    }
    report.push_str("\nFailures:\n");
    for f in &runner.failures {
        report.push_str(f);
        report.push('\n');
    }
    let mut file = std::fs::File::create(&options.report).map_err(|e| e.to_string())?;
    file.write_all(report.as_bytes()).map_err(|e| e.to_string())?;
    println!("report written to {}", options.report.display());
    if grand.fail > 0 || !load_errors.is_empty() {
        return Err(format!("{} tests failed, {} test sets failed to load", grand.fail, load_errors.len()));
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
    let result = if cfg!(target_family = "wasm") {
        // There are no threads (see tools/wasm/README.md).
        Ok(Ok(run(options)))
    } else {
        let worker = std::thread::Builder::new().stack_size(512 * 1024 * 1024).spawn(move || run(options));
        worker.map(|h| h.join())
    };
    match result {
        Ok(Ok(Ok(()))) => ExitCode::SUCCESS,
        Ok(Ok(Err(e))) => {
            eprintln!("qt3-runner: {e}");
            ExitCode::FAILURE
        }
        _ => {
            eprintln!("qt3-runner: internal error");
            ExitCode::FAILURE
        }
    }
}
