//! `nimloth xquery`.

use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use nimloth::xquery::{Execution, ModuleFunction, Query};
use nimloth::xslt::TransformFunction;
use nimloth::{AtomicValue, Error, EvaluationLimits, Item, NimlothCode, QName, Sequence, XmlVersion};

use crate::Status;
use crate::args::{Spec, parse};
use crate::input::{
    load, load_schema, options, read, reads_input_twice, warn_skipped, warn_skipped_in, working_directory,
};
use crate::xpath_command::{parse_steps, parse_version, report, report_input, set_language, trace};
use crate::xslt_command::{Failure, Given, pair, write};

pub(crate) const HELP: &str = "\
Run an XQuery 3.1 query.

USAGE:
    nimloth xquery [OPTIONS] <QUERY | -> [FILE | -]
    nimloth xquery [OPTIONS] --query TEXT [FILE | -]

QUERY (or '-' for standard input) is a file with the query. With FILE (or '-')
its document node is the context item.

OPTIONS:
    -q, --query TEXT             The query itself instead of a file
    -o, --output FILE            Write the result to FILE instead of standard
                                 output, which is also '-'
    -v, --var NAME=VALUE         Set the external variable $NAME to VALUE. It
                                 is converted to the declared type, or is
                                 xs:untypedAtomic
    -n, --namespace PREFIX=URI   Declare a prefix for the query and for the
                                 names of variables, which can also be given as
                                 Q{URI}LOCAL
    -m, --module URI=FILE        A library module with its namespace, for
                                 imports that do not say where it is; may be
                                 repeated
    -s, --schema XSD             Validate FILE against this schema, and make it
                                 available to 'import schema'; may be repeated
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
        --max-steps N            Give up if reading a document, compiling or
                                 running takes more than N steps (by default
                                 there is no limit)
        --xml-version VERSION    Version of XML that the query follows: 1.0
                                 (the default), or 1.1, where strings can have
                                 control characters
        --explain                Print the compiled expressions
    -h, --help                   Print this help

The result is serialized as the options output:* of the query say, by default as
XML without an XML declaration. Queries may read files, never the network.
Values given to fn:trace are printed to standard error.

EXIT STATUS:
    0 success, 1 error in the query, 2 usage error, 3 input error";

const SPECS: &[Spec] = &[
    Spec { name: "--query", aliases: &["-q"], takes_value: true },
    Spec { name: "--output", aliases: &["-o"], takes_value: true },
    Spec { name: "--var", aliases: &["-v"], takes_value: true },
    Spec { name: "--namespace", aliases: &["-n"], takes_value: true },
    Spec { name: "--module", aliases: &["-m"], takes_value: true },
    Spec { name: "--schema", aliases: &["-s"], takes_value: true },
    Spec { name: "--entities", aliases: &[], takes_value: true },
    Spec { name: "--skip-entities", aliases: &[], takes_value: false },
    Spec { name: "--skip-whitespace", aliases: &[], takes_value: false },
    Spec { name: "--xinclude", aliases: &[], takes_value: false },
    Spec { name: "--no-fixup", aliases: &[], takes_value: false },
    Spec { name: "--language", aliases: &[], takes_value: true },
    Spec { name: "--max-steps", aliases: &[], takes_value: true },
    Spec { name: "--xml-version", aliases: &[], takes_value: true },
    Spec { name: "--explain", aliases: &[], takes_value: false },
    Spec { name: "--help", aliases: &["-h"], takes_value: false },
];

fn query(
    given: &Given<'_>,
    file: Option<&str>,
    source: Option<&str>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> std::result::Result<(), Failure> {
    let max_steps = match given.last("--max-steps") {
        Some(text) => parse_steps(text).map_err(Failure::Usage)?,
        None => u64::MAX,
    };
    let version = given.last("--xml-version").map_or(Ok(XmlVersion::V1_0), parse_version).map_err(Failure::Usage)?;
    let parsing = options(given.last("--entities"), |name| given.has(name), max_steps)?;
    // Only documents include others.
    let modules = parsing.clone().xinclude(false);
    let mut variables: Vec<(QName, Sequence)> = Vec::new();
    for text in given.all("--var") {
        let (name, value) = pair("--var", text)?;
        let name = given.name(name.strip_prefix('$').unwrap_or(name))?;
        variables.push((name, Sequence::one(Item::Atomic(AtomicValue::untyped(value)))));
    }

    // Queries may read files and see the process environment.
    let mut resources = crate::input::resources(&parsing);
    resources.expose_process_environment();
    if let Some(language) = given.last("--language") {
        set_language(&mut resources, language).map_err(Failure::Usage)?;
    }
    let mut builder = Query::builder().max_steps(max_steps).xml_version(version);
    if let Some(directory) = working_directory() {
        builder = builder.base_uri(&directory);
    }
    let text = match (given.last("--query"), file) {
        (Some(text), _) => text.to_owned(),
        (None, Some(path)) => {
            let (bytes, options) = read(path, &parsing)?;
            if let Some(uri) = &options.document_uri {
                builder = builder.base_uri(uri);
            }
            nimloth::xquery::decode(&bytes, version)?
        }
        (None, None) => return Err(Failure::Usage("missing query".to_owned())),
    };
    for text in given.all("--namespace") {
        let (prefix, uri) = pair("--namespace", text)?;
        let declared = builder.namespace(prefix, uri);
        builder = declared.map_err(|e| Failure::Usage(format!("--namespace {prefix}: {}", e.message())))?;
    }
    for text in given.all("--module") {
        // Namespaces can have the character itself.
        let Some((namespace, path)) = text.rsplit_once('=') else {
            return Err(Failure::Usage(format!("--module expects URI=FILE, got '{text}'")));
        };
        let (bytes, options) = read(path, &parsing)?;
        builder =
            builder.module(namespace, options.document_uri.as_deref(), &nimloth::xquery::decode(&bytes, version)?);
    }
    let schemas: Vec<&str> = given.all("--schema").collect();
    let mut transformer = TransformFunction::new();
    for path in &schemas {
        let schema = load(path, &modules)?.root();
        builder = builder.schema(&schema);
        transformer = transformer.schema(&schema);
    }
    let schema = match schemas.is_empty() {
        true => None,
        false => Some(load_schema(schemas, None, &parsing, false)?),
    };
    resources.set_transformer(Some(Arc::new(transformer)));
    resources.set_module_loader(Some(Arc::new(ModuleFunction::of(builder.clone()))));
    let resources = Arc::new(resources);
    let compiled = builder.resources(Arc::clone(&resources)).compile(&text)?;
    for warning in compiled.warnings() {
        let _ = writeln!(stderr, "warning: {warning}");
    }
    let cannot_write =
        |e: std::io::Error| Error::nimloth(NimlothCode::Resource, format!("cannot write the result: {e}")).into();
    if given.has("--explain") {
        return stdout.write_all(compiled.explain().as_bytes()).map_err(cannot_write);
    }

    let limits = EvaluationLimits::default().max_depth(100_000).max_steps(max_steps);
    let mut run = Execution::new(&compiled).limits(limits).resources(Arc::clone(&resources)).trace(trace);
    for (name, value) in variables {
        if !compiled.external_variables().any(|(known, _)| *known == name) {
            return Err(Failure::Usage(format!("the query has no external variable ${name}")));
        }
        run = run.variable(name, value);
    }
    let mut loaded = None;
    if let Some(path) = source {
        let mut document = load(path, &parsing).map_err(Failure::Input)?;
        warn_skipped(&document, stderr);
        loaded = Some(document.clone());
        if let Some(schema) = &schema {
            document = schema.validate(&document)?;
        }
        run = run.source(document.root());
    }
    let result = run.run();
    warn_skipped_in(&resources, loaded.as_ref(), stderr);
    let result = result?.to_bytes()?;
    match given.last("--output") {
        Some(path) if path != "-" => Ok(write(Path::new(path), &result)?),
        _ => stdout.write_all(&result).map_err(cannot_write),
    }
}

pub(crate) fn run(arguments: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> Status {
    let usage_error = |stderr: &mut dyn Write, message: &str| {
        let _ = writeln!(stderr, "nimloth xquery: {message}\nRun 'nimloth help xquery' for usage.");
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
    let mut positionals = parsed.positionals.iter().map(String::as_str);
    let file = if parsed.options.iter().any(|(name, _)| name == "--query") { None } else { positionals.next() };
    let source = positionals.next();
    if positionals.next().is_some() {
        return usage_error(stderr, "too many arguments");
    }
    if reads_input_twice(&parsed, &file.into_iter().chain(source).collect::<Vec<_>>()) {
        return usage_error(stderr, "standard input can only be read once");
    }
    let result = Given::new(&parsed).and_then(|given| query(&given, file, source, stdout, stderr));
    match result {
        Ok(()) => Status::Success,
        Err(Failure::Usage(message)) => usage_error(stderr, &message),
        Err(Failure::Error(e)) => report(stderr, &e),
        Err(Failure::Input(e)) => report_input(stderr, &e),
    }
}
