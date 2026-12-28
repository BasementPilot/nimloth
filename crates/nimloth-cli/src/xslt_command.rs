//! `nimloth xslt`.

use std::collections::{HashMap, HashSet};
use std::io::{BufWriter, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use nimloth::xslt::{Outcome, Profile, Results, Stylesheet, TransformFunction, Transformation};
use nimloth::{
    AtomicValue, Error, ErrorCategory, EvaluationLimits, Item, NimlothCode, QName, Result, Sequence, XmlVersion, uri,
};

use crate::Status;
use crate::args::{Parsed, Spec, parse};
use crate::input::{
    load, load_schema, name_and_value, options, reads_input_twice, warn_skipped, warn_skipped_in, working_directory,
};
use crate::xpath_command::{parse_steps, parse_version, report, report_input, set_language, trace};

pub(crate) const HELP: &str = "\
Transform a document with an XSLT 3.0 stylesheet.

USAGE:
    nimloth xslt [OPTIONS] <STYLESHEET> [FILE | -]

FILE (or '-' for standard input) is the document to transform. Without it the
transformation starts with the template named xsl:initial-template.

OPTIONS:
    -o, --output FILE            Write the result to FILE instead of standard
                                 output. The results of xsl:result-document
                                 are written beside it or in directories below;
                                 without this option they are an error.
                                 '-' is standard output
    -p, --param NAME=VALUE       Set the stylesheet parameter NAME, also a
                                 static one, to VALUE (as xs:untypedAtomic);
                                 one that the stylesheet lacks is a warning
    -t, --initial-template NAME  Start with a named template
    -m, --initial-mode NAME      Start in a mode
    -n, --namespace PREFIX=URI   Declare a prefix for these names, which can
                                 also be given as Q{URI}LOCAL
        --package FILE           A package for xsl:use-package; may be repeated
    -s, --schema XSD             Validate FILE against this schema, and make it
                                 available to xsl:import-schema; may be
                                 repeated
        --entities DIR           Let documents refer to external entities and
                                 DTDs in files below the directory DIR
        --skip-entities          Leave out references to entities that are not
                                 known, with a warning, instead of giving up
        --skip-whitespace        Leave out white space in elements that can only
                                 contain elements by the DTD of the document
        --xinclude               Replace xi:include elements in documents with
                                 what they refer to in the directory DIR
        --no-fixup               With --xinclude, do not give included elements
                                 the attributes xml:base and xml:lang
        --language TAG           The default language, such as fr-CA: for number
                                 words, months and so on (by default en)
        --html-version VERSION   Version of HTML for results where the stylesheet
                                 does not say it (by default 5)
        --unescaped              Do what disable-output-escaping says: such text
                                 is written as it is, so that the result may not
                                 be well-formed. Without this option the
                                 attribute is ignored, with a warning
        --stream                 Process FILE while it is read, so that it can be
                                 larger than the memory, and write the results
                                 while they are made. This needs an initial mode
                                 with streamable=\"yes\"; otherwise FILE is read
                                 into memory, with a warning. If the
                                 transformation fails, parts of the results may
                                 have been written
        --check-streamability    Fail if something is not streamable that the
                                 stylesheet declares to be (XTSE3430). Without
                                 this option, documents are read into memory then
        --assertions             Check xsl:assert, which is ignored otherwise
        --profile                Print where the time went to standard error:
                                 the templates, functions, variables and
                                 expressions that took most
        --max-steps N            Give up if reading a document, compiling or
                                 transforming takes more than N steps (by
                                 default there is no limit)
        --xml-version VERSION    Version of XML that the stylesheet follows: 1.0
                                 (the default), or 1.1, where strings can have
                                 control characters
    -h, --help                   Print this help

Stylesheets may read files, never the network. Messages, warnings and the
values given to fn:trace are printed to standard error.

EXIT STATUS:
    0 success, 1 error in the stylesheet or transformation, 2 usage error,
    3 input error";

const SPECS: &[Spec] = &[
    Spec { name: "--output", aliases: &["-o"], takes_value: true },
    Spec { name: "--param", aliases: &["-p"], takes_value: true },
    Spec { name: "--initial-template", aliases: &["-t"], takes_value: true },
    Spec { name: "--initial-mode", aliases: &["-m"], takes_value: true },
    Spec { name: "--namespace", aliases: &["-n"], takes_value: true },
    Spec { name: "--package", aliases: &[], takes_value: true },
    Spec { name: "--schema", aliases: &["-s"], takes_value: true },
    Spec { name: "--entities", aliases: &[], takes_value: true },
    Spec { name: "--skip-entities", aliases: &[], takes_value: false },
    Spec { name: "--skip-whitespace", aliases: &[], takes_value: false },
    Spec { name: "--xinclude", aliases: &[], takes_value: false },
    Spec { name: "--no-fixup", aliases: &[], takes_value: false },
    Spec { name: "--language", aliases: &[], takes_value: true },
    Spec { name: "--html-version", aliases: &[], takes_value: true },
    Spec { name: "--unescaped", aliases: &[], takes_value: false },
    Spec { name: "--max-steps", aliases: &[], takes_value: true },
    Spec { name: "--xml-version", aliases: &[], takes_value: true },
    Spec { name: "--stream", aliases: &[], takes_value: false },
    Spec { name: "--check-streamability", aliases: &[], takes_value: false },
    Spec { name: "--assertions", aliases: &[], takes_value: false },
    Spec { name: "--profile", aliases: &[], takes_value: false },
    Spec { name: "--help", aliases: &["-h"], takes_value: false },
];

/// What is wrong with the call, or with what it works on.
pub(crate) enum Failure {
    Usage(String),
    Error(Error),
    /// The document to work on cannot be read.
    Input(Error),
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Failure::Error(error)
    }
}

/// The options that were given, in order.
pub(crate) struct Given<'a> {
    parsed: &'a Parsed,
    namespaces: HashMap<&'a str, &'a str>,
}

impl<'a> Given<'a> {
    pub(crate) fn new(parsed: &'a Parsed) -> std::result::Result<Self, Failure> {
        let mut given = Self { parsed, namespaces: HashMap::new() };
        given.namespaces.insert("xsl", "http://www.w3.org/1999/XSL/Transform");
        for text in given.all("--namespace") {
            let (prefix, uri) = pair("--namespace", text)?;
            // The same rules as for `nimloth xpath`.
            let checked = nimloth::XPath::builder().namespace(prefix, uri);
            checked.map_err(|e| Failure::Usage(format!("--namespace {prefix}: {}", e.message())))?;
            given.namespaces.insert(prefix, uri);
        }
        Ok(given)
    }

    pub(crate) fn has(&self, flag: &str) -> bool {
        self.parsed.flags.iter().any(|f| f == flag)
    }

    pub(crate) fn all(&self, name: &'static str) -> impl Iterator<Item = &'a str> + use<'a> {
        self.parsed.options.iter().filter(move |(option, _)| option == name).map(|(_, value)| value.as_str())
    }

    pub(crate) fn last(&self, name: &'static str) -> Option<&'a str> {
        self.all(name).last()
    }

    pub(crate) fn name(&self, text: &str) -> std::result::Result<QName, Failure> {
        if let Some((uri, local)) = text.strip_prefix("Q{").and_then(|rest| rest.split_once('}')) {
            return Ok(QName::new(Some(uri).filter(|uri| !uri.is_empty()), local));
        }
        let Some((prefix, local)) = text.split_once(':') else { return Ok(QName::local(text)) };
        match self.namespaces.get(prefix) {
            Some(uri) => Ok(QName::with_prefix(Some(prefix), Some(uri), local)),
            None => Err(Failure::Usage(format!("the prefix of '{text}' is not declared"))),
        }
    }
}

pub(crate) fn pair<'a>(option: &str, text: &'a str) -> std::result::Result<(&'a str, &'a str), Failure> {
    name_and_value(text).ok_or_else(|| Failure::Usage(format!("{option} expects NAME=VALUE, got '{text}'")))
}

/// The file of a result of `xsl:result-document`, which must be in the
/// directory of the principal result or below it.
fn place(uri: &str, directory: &Path) -> std::result::Result<PathBuf, String> {
    let is_below = |path: &PathBuf| {
        path.starts_with(directory) && !path.components().any(|part| matches!(part, Component::ParentDir))
    };
    let path = uri::file_uri_to_path(uri).map(PathBuf::from).filter(is_below);
    // The directory can have a name that URIs of files do not have, such as `\\server\share` or `\\?\C:\`.
    let path = path.or_else(|| {
        let parent = uri::file_path_to_uri(&directory.display().to_string());
        let rest = uri::percent_decode(uri.strip_prefix(parent.as_str())?)?;
        if !parent.ends_with('/') && !rest.starts_with('/') || rest.contains('\0') {
            return None;
        }
        let names = rest.split(['/', '\\']).filter(|name| !matches!(*name, "" | "."));
        let path = names.fold(directory.to_owned(), |path, name| path.join(name));
        Some(path).filter(is_below)
    });
    let path = path.ok_or_else(|| format!("the result {uri} is not in the directory of the principal result"))?;
    let mut names = path.strip_prefix(directory).unwrap_or(&path).components();
    if cfg!(windows) && names.any(|name| is_special_on_windows(&name.as_os_str().to_string_lossy())) {
        return Err(format!("the result {uri} has a name that files cannot have"));
    }
    Ok(path)
}

/// Whether a name stands for a device, or for another file than the one with this name.
fn is_special_on_windows(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_lowercase();
    let numbered = |prefix: &str| {
        stem.strip_prefix(prefix)
            .is_some_and(|n| n.chars().count() == 1 && n.chars().all(|c| "0123456789¹²³".contains(c)))
    };
    let is_device = matches!(stem.as_str(), "con" | "prn" | "aux" | "nul" | "conin$" | "conout$");
    is_device || numbered("com") || numbered("lpt") || name.ends_with(['.', ' ']) || name.contains(':')
}

/// The files that results have been written to.
#[derive(Default)]
struct Written(HashSet<PathBuf>);

impl Written {
    /// Two results must not have the same file (`XTDE1490`). Where capital letters make no difference to files,
    /// their URIs can differ.
    fn add(&mut self, path: &Path) -> Result<()> {
        // Paths are equal whatever is between their parts.
        let same = if cfg!(any(windows, target_os = "macos")) {
            PathBuf::from(path.to_string_lossy().to_lowercase())
        } else {
            path.to_owned()
        };
        match self.0.insert(same) {
            true => Ok(()),
            false => Err(Error::new("XTDE1490", format!("two results would be written to {}", path.display()))),
        }
    }
}

fn without_output(uri: &str) -> String {
    format!("the result {uri} needs the option --output")
}

/// Opens the file for a result that is written while it is made. `principal` is
/// the URI of the principal result.
fn open(
    uri: Option<&str>,
    principal: Option<&str>,
    output: Option<&Path>,
    written: &Mutex<Written>,
) -> std::io::Result<Box<dyn Write>> {
    let path = match (uri, output) {
        (uri, None) if uri == principal => return Ok(Box::new(BufWriter::new(std::io::stdout()))),
        (uri, None) => return Err(std::io::Error::other(without_output(uri.unwrap_or_default()))),
        (uri, Some(output)) if uri == principal => output.to_owned(),
        (uri, Some(output)) => {
            place(uri.unwrap_or_default(), output.parent().unwrap_or(output)).map_err(std::io::Error::other)?
        }
    };
    written.lock().unwrap_or_else(PoisonError::into_inner).add(&path).map_err(std::io::Error::other)?;
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory)?;
    }
    Ok(Box::new(BufWriter::new(std::fs::File::create(path)?)))
}

pub(crate) fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    let directory = path.parent().map_or(Ok(()), std::fs::create_dir_all);
    directory
        .and_then(|()| std::fs::write(path, bytes))
        .map_err(|e| Error::nimloth(NimlothCode::Resource, format!("cannot write {}: {e}", path.display())))
}

/// Writes the results, or none if one of them cannot be serialized or has no
/// place.
fn deliver(results: &Results, output: Option<&Path>, stdout: &mut dyn Write) -> Result<()> {
    let principal = results.principal().to_bytes()?;
    let Some(output) = output else {
        if let Some(other) = results.secondary().first() {
            return Err(Error::nimloth(NimlothCode::Resource, without_output(other.uri().unwrap_or_default())));
        }
        return stdout
            .write_all(&principal)
            .map_err(|e| Error::nimloth(NimlothCode::Resource, format!("cannot write the result: {e}")));
    };
    let directory = output.parent().unwrap_or(output);
    let mut files = Vec::new();
    if !results.principal_is_absent() {
        files.push((output.to_owned(), principal));
    }
    for result in results.secondary() {
        let path = place(result.uri().unwrap_or_default(), directory);
        files.push((path.map_err(|e| Error::nimloth(NimlothCode::Resource, e))?, result.to_bytes()?));
    }
    let mut written = Written::default();
    files.iter().try_for_each(|(path, _)| written.add(path))?;
    files.iter().try_for_each(|(path, bytes)| write(path, bytes))
}

fn transform(
    given: &Given<'_>,
    stylesheet: &str,
    source: Option<&str>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> std::result::Result<(), Failure> {
    let max_steps = match given.last("--max-steps") {
        Some(text) => parse_steps(text).map_err(Failure::Usage)?,
        None => u64::MAX,
    };
    let version = given.last("--xml-version").map_or(Ok(XmlVersion::V1_0), parse_version).map_err(Failure::Usage)?;
    let streams = given.has("--stream");
    if streams && source.is_none() {
        return Err(Failure::Usage("--stream needs a FILE".to_owned()));
    }
    for option in ["--schema", "--initial-template"] {
        if streams && given.last(option).is_some() {
            return Err(Failure::Usage(format!("{option} and --stream exclude each other")));
        }
    }
    let parsing = options(given.last("--entities"), |name| given.has(name), max_steps)?;
    let mut parameters = Vec::new();
    for text in given.all("--param") {
        let (name, value) = pair("--param", text)?;
        parameters.push((
            given.name(name.strip_prefix('$').unwrap_or(name))?,
            Sequence::one(Item::Atomic(AtomicValue::untyped(value))),
        ));
    }

    // Stylesheets may read files and see the process environment.
    let mut resources = crate::input::resources(&parsing);
    resources.expose_process_environment();
    if let Some(language) = given.last("--language") {
        set_language(&mut resources, language).map_err(Failure::Usage)?;
    }
    if let Some(version) = given.last("--html-version") {
        if !version.parse::<f64>().is_ok_and(|v| (1.0..=5.0).contains(&v)) {
            return Err(Failure::Usage(format!("'{version}' is not a version of HTML, such as 5 or 4.01")));
        }
    }
    let mut builder = Stylesheet::builder()
        .max_steps(max_steps)
        .xml_version(version)
        .allow_unescaped_output(given.has("--unescaped"))
        .check_streamability(given.has("--check-streamability"));
    let mut transformer = TransformFunction::new();
    let modules = parsing.clone().line_numbers(true).xinclude(false);
    let schemas: Vec<&str> = given.all("--schema").collect();
    let schema = match schemas.is_empty() {
        true => None,
        false => Some(load_schema(schemas, None, &parsing, false)?),
    };
    for path in given.all("--package") {
        let package = load(path, &modules)?.root();
        builder = builder.package(package.clone());
        transformer = transformer.package(package);
    }
    for path in given.all("--schema") {
        let schema = load(path, &modules)?.root();
        builder = builder.schema(&schema);
        transformer = transformer.schema(&schema);
    }
    resources.set_transformer(Some(Arc::new(transformer)));
    resources.set_module_loader(Some(Arc::new(nimloth::xquery::ModuleFunction::new())));
    let source_uri = match source.filter(|_| streams) {
        Some("-") => {
            // It has no name, and can be read only once.
            let uri = format!("{}-", working_directory().unwrap_or_default());
            resources.add_reader_once(&uri, std::io::stdin());
            Some(uri)
        }
        Some(path) => {
            // The document to work on is no resource of the stylesheet.
            let input = std::fs::File::open(path);
            input.map_err(|e| {
                Failure::Input(Error::nimloth(NimlothCode::Resource, format!("cannot read {path}: {e}")))
            })?;
            let absolute = std::path::absolute(path).unwrap_or_else(|_| path.into());
            Some(uri::file_path_to_uri(&absolute.display().to_string()))
        }
        None => None,
    };
    let resources = Arc::new(resources);
    builder = builder.resources(Arc::clone(&resources));
    if let Some(directory) = working_directory() {
        // For a stylesheet from standard input.
        builder = builder.base_uri(&directory);
    }
    for (name, value) in &parameters {
        builder = builder.parameter(name.clone(), value.clone());
    }
    let module = load(stylesheet, &modules)?;
    let compiled = builder.compile(&module.root())?;
    for warning in compiled.warnings() {
        let _ = writeln!(stderr, "warning: {warning}");
    }

    let limits = EvaluationLimits::default().max_depth(100_000).max_steps(max_steps);
    let mut run = Transformation::new(&compiled)
        .limits(limits)
        .resources(Arc::clone(&resources))
        .trace(trace)
        .assertions(given.has("--assertions"))
        .profile(given.has("--profile"));
    for (name, value) in parameters {
        run = run.parameter(name, value);
    }
    if let Some(version) = given.last("--html-version") {
        run = run.default_html_version(version);
    }
    let mut loaded = None;
    if let Some(uri) = &source_uri {
        run = run.source_uri(uri);
    } else if let Some(path) = source {
        let mut document = load(path, &parsing).map_err(Failure::Input)?;
        warn_skipped(&document, stderr);
        loaded = Some(document.clone());
        if let Some(schema) = &schema {
            document = schema.validate(&document)?;
        }
        run = run.source(document.root());
    }
    match (given.last("--initial-template"), given.last("--initial-mode")) {
        (Some(_), Some(_)) => {
            let message = "--initial-template and --initial-mode exclude each other";
            return Err(Failure::Usage(message.to_owned()));
        }
        (Some(name), None) => run = run.initial_template(given.name(name)?),
        (None, Some(name)) => run = run.initial_mode(Some(given.name(name)?)),
        (None, None) => {}
    }
    let output = given
        .last("--output")
        .filter(|path| *path != "-")
        .map(|path| std::path::absolute(path).unwrap_or_else(|_| path.into()));
    let target = output.as_ref().map(|path| uri::file_path_to_uri(&path.display().to_string()));
    let target = target.or_else(working_directory);
    if let Some(target) = &target {
        run = run.output_uri(target);
    }
    if streams {
        let output = output.clone();
        let written = Mutex::new(Written::default());
        run = run.write_results(move |uri| open(uri, target.as_deref(), output.as_deref(), &written));
    }
    let outcome = run.text_results(true).run();
    tell(&outcome, stderr);
    warn_skipped_in(&resources, loaded.as_ref(), stderr);
    let in_memory = streams && outcome.streamed_documents() == 0;
    let results = outcome.into_result().map_err(|error| {
        // Only documents still have something here that is not supported, such as entities that are not loaded.
        let is_input = streams && error.category() == ErrorCategory::Unsupported;
        if is_input { Failure::Input(error) } else { Failure::Error(error) }
    })?;
    if in_memory {
        let reason = "the stylesheet or the options do not permit to process it while it is read";
        let _ = writeln!(stderr, "warning: the document was read into memory: {reason}");
    }
    if !streams {
        deliver(&results, output.as_deref(), stdout)?;
    }
    Ok(())
}

/// Prints what took most.
pub(crate) fn tell_profile(profile: &Profile, stderr: &mut dyn Write) {
    const SHOWN: usize = 30;
    for line in profile.to_string().lines().take(SHOWN + 1) {
        let _ = writeln!(stderr, "{line}");
    }
    let others = profile.entries().len().saturating_sub(SHOWN);
    if others > 0 {
        let _ = writeln!(stderr, "and {others} more");
    }
}

/// Prints the profile, messages and warnings.
fn tell(outcome: &Outcome, stderr: &mut dyn Write) {
    if let Some(profile) = outcome.profile() {
        tell_profile(profile, stderr);
    }
    for message in outcome.messages() {
        let _ = writeln!(stderr, "message: {}", nimloth::serialize_node(message.content()));
    }
    for warning in outcome.warnings() {
        let _ = writeln!(stderr, "warning: {warning}");
    }
}

pub(crate) fn run(arguments: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> Status {
    let usage_error = |stderr: &mut dyn Write, message: &str| {
        let _ = writeln!(stderr, "nimloth xslt: {message}\nRun 'nimloth help xslt' for usage.");
        Status::Usage
    };
    let parsed = match parse(arguments, SPECS) {
        Ok(p) => p,
        Err(message) => return usage_error(stderr, &message),
    };
    if parsed.flags.iter().any(|f| f == "--help") {
        let _ = writeln!(stdout, "{HELP}");
        return Status::Success;
    }
    if let Some(message) = crate::input::misused(&parsed) {
        return usage_error(stderr, message);
    }
    let (stylesheet, source) = match parsed.positionals.as_slice() {
        [stylesheet] => (stylesheet, None),
        [stylesheet, source] => (stylesheet, Some(source.as_str())),
        [] => return usage_error(stderr, "missing stylesheet"),
        _ => return usage_error(stderr, "too many arguments"),
    };
    if reads_input_twice(&parsed, &source.into_iter().chain([stylesheet.as_str()]).collect::<Vec<_>>()) {
        return usage_error(stderr, "standard input can only be read once");
    }
    let result = Given::new(&parsed).and_then(|given| transform(&given, stylesheet, source, stdout, stderr));
    match result {
        Ok(()) => Status::Success,
        Err(Failure::Usage(message)) => usage_error(stderr, &message),
        Err(Failure::Error(e)) => report(stderr, &e),
        Err(Failure::Input(e)) => report_input(stderr, &e),
    }
}
