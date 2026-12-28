//! `nimloth xpath`.

use std::io::Write;

use nimloth::{
    AtomicValue, ErrorCategory, Item, Method, NodeKind, OutputParams, Sequence, XPath, XmlVersion, serialize_adaptive,
    serialize_node, serialize_sequence,
};

use crate::Status;
use crate::args::{Spec, parse};
use crate::input::{
    load, load_schema, name_and_value, options, reads_input_twice, told, warn_skipped, warn_skipped_in,
    warn_undeclared, working_directory,
};

pub(crate) const HELP: &str = "\
Evaluate an XPath 3.1 expression.

USAGE:
    nimloth xpath [OPTIONS] <EXPRESSION> [FILE | -]

With FILE (or '-' for standard input) the document node is the context
item; without it the context item is absent.

OPTIONS:
    -n, --namespace PREFIX=URI   Declare a namespace prefix
    -v, --var NAME=VALUE         Bind external variable $NAME to VALUE
                                 (as xs:untypedAtomic)
    -s, --schema XSD             Validate FILE against this schema and use its
                                 types in the expression; may be repeated
        --allow-undeclared       Accept restrictions in schemas written for XSD 1.0
                                 that declare what the base type allows only
                                 through a strict wildcard, with a warning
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
        --max-steps N            Give up if reading a document or schema,
                                 compiling or evaluating takes more than N
                                 steps (by default there is no limit)
        --xml-version VERSION    Version of XML that the expression follows: 1.0
                                 (the default), or 1.1, where strings can have
                                 control characters
        --encoding NAME          Encoding of the output: UTF-8 (the default),
                                 UTF-16, UTF-16LE, UTF-16BE, UTF-32,
                                 ISO-8859-1 or US-ASCII. In nodes, characters
                                 it lacks become character references; a single
                                 document or element gets an XML declaration
        --bom                    Start UTF-8 output with a byte order mark (that
                                 of UTF-16 and UTF-32 always does)
        --explain                Print the compiled expression tree
    -h, --help                   Print this help

Each result item is printed on its own line: nodes are serialized as XML,
attributes as name=\"value\", atomic values as their string value.
Values given to fn:trace are printed to standard error.

EXIT STATUS:
    0 success, 1 expression error, 2 usage error, 3 input error";

/// Stack budget for compilation and evaluation: a quarter of the worker
/// thread's stack.
const STACK_BUDGET: usize = if crate::HAS_THREADS { 64 * 1024 * 1024 } else { 512 * 1024 };

const SPECS: &[Spec] = &[
    Spec { name: "--namespace", aliases: &["-n"], takes_value: true },
    Spec { name: "--var", aliases: &["-v"], takes_value: true },
    Spec { name: "--schema", aliases: &["-s"], takes_value: true },
    Spec { name: "--entities", aliases: &[], takes_value: true },
    Spec { name: "--skip-entities", aliases: &[], takes_value: false },
    Spec { name: "--skip-whitespace", aliases: &[], takes_value: false },
    Spec { name: "--xinclude", aliases: &[], takes_value: false },
    Spec { name: "--allow-undeclared", aliases: &[], takes_value: false },
    Spec { name: "--no-fixup", aliases: &[], takes_value: false },
    Spec { name: "--language", aliases: &[], takes_value: true },
    Spec { name: "--max-steps", aliases: &[], takes_value: true },
    Spec { name: "--xml-version", aliases: &[], takes_value: true },
    Spec { name: "--encoding", aliases: &[], takes_value: true },
    Spec { name: "--bom", aliases: &[], takes_value: false },
    Spec { name: "--explain", aliases: &[], takes_value: false },
    Spec { name: "--help", aliases: &["-h"], takes_value: false },
];

/// The value of `--xml-version`.
pub(crate) fn set_language(resources: &mut nimloth::Resources, tag: &str) -> Result<(), String> {
    resources.set_default_language(tag).map_err(|_| format!("--language expects a tag such as de, got '{tag}'"))
}

pub(crate) fn parse_version(value: &str) -> Result<XmlVersion, String> {
    value.parse().map_err(|_| format!("--xml-version expects 1.0 or 1.1, got '{value}'"))
}

/// The value of `--max-steps`.
pub(crate) fn parse_steps(value: &str) -> Result<u64, String> {
    match value.parse() {
        Ok(n) if n > 0 => Ok(n),
        _ => Err(format!("--max-steps expects a positive number, got '{value}'")),
    }
}

fn usage_error(stderr: &mut dyn Write, message: &str) -> Status {
    let _ = writeln!(stderr, "nimloth xpath: {message}\nRun 'nimloth help xpath' for usage.");
    Status::Usage
}

pub(crate) fn report(stderr: &mut dyn Write, error: &nimloth::Error) -> Status {
    let _ = writeln!(stderr, "error: {}", told(error));
    match error.category() {
        ErrorCategory::Input => Status::Input,
        _ if matches!(error.code().local_name(), "NMLT0004" | "NMLT0006" | "NMLT0007") => Status::Input,
        _ => Status::ExpressionError,
    }
}

/// Reports that the document to work on cannot be used, for whatever reason.
pub(crate) fn report_input(stderr: &mut dyn Write, error: &nimloth::Error) -> Status {
    report(stderr, error);
    Status::Input
}

pub(crate) fn run(arguments: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> Status {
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
    let (expression, input) = match parsed.positionals.as_slice() {
        [e] => (e, None),
        [e, f] => (e, Some(f)),
        [] => return usage_error(stderr, "missing expression"),
        _ => return usage_error(stderr, "too many arguments"),
    };
    if reads_input_twice(&parsed, &input.map(String::as_str).into_iter().collect::<Vec<_>>()) {
        return usage_error(stderr, "standard input can only be read once");
    }

    // The CLI runs on a thread with a 256 MiB stack (see main.rs).
    let mut builder = XPath::builder().stack_budget(STACK_BUDGET);
    // Relative URIs (fn:doc, fn:unparsed-text) resolve against the
    // working directory.
    if let Some(base) = working_directory() {
        builder = builder.base_uri(&base);
    }
    let entities = parsed.options.iter().rev().find(|(name, _)| name == "--entities").map(|(_, path)| path.as_str());
    // Without these options the output is not collected before it is printed.
    let mut output = None;
    if parsed.flags.iter().any(|f| f == "--bom") {
        output = Some(OutputParams::default().byte_order_mark(Some(true)));
    }
    if let Some((_, name)) = parsed.options.iter().rev().find(|(option, _)| option == "--encoding") {
        let params = output.unwrap_or_default().encoding(name.clone());
        if params.encode("").is_err() {
            return usage_error(stderr, &format!("unknown encoding '{name}'"));
        }
        output = Some(params);
    }
    let mut max_steps = u64::MAX;
    for (_, value) in parsed.options.iter().filter(|(name, _)| name == "--max-steps") {
        match parse_steps(value) {
            Ok(n) => max_steps = n,
            Err(message) => return usage_error(stderr, &message),
        }
    }
    builder = builder.max_steps(max_steps);
    for (_, value) in parsed.options.iter().filter(|(name, _)| name == "--xml-version") {
        match parse_version(value) {
            Ok(version) => {
                builder = builder.xml_version(version);
                if let (XmlVersion::V1_1, Some(params)) = (version, &mut output) {
                    params.version = Some("1.1".to_owned());
                }
            }
            Err(message) => return usage_error(stderr, &message),
        }
    }
    let flag = |name: &str| parsed.flags.iter().any(|f| f == name);
    let parsing = match options(entities, flag, max_steps) {
        Ok(p) => p,
        Err(e) => return report(stderr, &e),
    };
    let schemas: Vec<&str> =
        parsed.options.iter().filter(|(name, _)| name == "--schema").map(|(_, path)| path.as_str()).collect();
    if schemas.is_empty() && flag("--allow-undeclared") {
        return usage_error(stderr, "--allow-undeclared needs --schema");
    }
    let schema = match schemas.is_empty() {
        true => None,
        false => match load_schema(schemas, None, &parsing, flag("--allow-undeclared")) {
            Ok(s) => {
                warn_undeclared(&s, stderr);
                Some(s)
            }
            Err(e) => return report(stderr, &e),
        },
    };
    if let Some(s) = &schema {
        builder = builder.schema(s);
    }
    let mut variables = Vec::new();
    // The names of variables can have prefixes that are declared after them.
    for kind in ["--namespace", "--var"] {
        for (_, value) in parsed.options.iter().filter(|(name, _)| name == kind) {
            let Some((name, value)) = name_and_value(value) else {
                return usage_error(stderr, &format!("{kind} expects NAME=VALUE, got '{value}'"));
            };
            let result = match kind {
                "--namespace" => builder.namespace(name, value),
                _ => {
                    variables.push((name.to_owned(), value.to_owned()));
                    builder.variable(name)
                }
            };
            builder = match result {
                Ok(b) => b,
                Err(e) => return usage_error(stderr, &format!("{kind} {name}: {}", e.message())),
            };
        }
    }

    let compiled = match builder.compile(expression) {
        Ok(c) => c,
        Err(e) => return report(stderr, &e),
    };
    if parsed.flags.iter().any(|f| f == "--explain") {
        let _ = write!(stdout, "{}", compiled.explain());
        return Status::Success;
    }

    let document = match input {
        None => None,
        Some(path) => match load(path, &parsing).and_then(|d| match &schema {
            Some(s) => s.validate(&d),
            None => Ok(d),
        }) {
            Ok(d) => {
                warn_skipped(&d, stderr);
                Some(d)
            }
            Err(e) => return report_input(stderr, &e),
        },
    };

    let limits =
        nimloth::EvaluationLimits::default().max_stack_bytes(STACK_BUDGET).max_depth(100_000).max_steps(max_steps);
    // The command line may read files and see the process environment.
    let mut resources = crate::input::resources(&parsing);
    resources.expose_process_environment();
    if let Some((_, language)) = parsed.options.iter().rev().find(|(name, _)| name == "--language") {
        if let Err(message) = set_language(&mut resources, language) {
            return usage_error(stderr, &message);
        }
    }
    resources.set_transformer(Some(std::sync::Arc::new(nimloth::xslt::TransformFunction::new())));
    resources.set_module_loader(Some(std::sync::Arc::new(nimloth::xquery::ModuleFunction::new())));
    let resources = std::sync::Arc::new(resources);
    let mut evaluation = compiled.context().limits(limits).resources(std::sync::Arc::clone(&resources)).trace(trace);
    if let Some(d) = &document {
        evaluation = evaluation.document(d);
    }
    for (name, value) in variables {
        evaluation = match evaluation.variable(&name, AtomicValue::untyped(value)) {
            Ok(e) => e,
            Err(e) => return report(stderr, &e),
        };
    }
    let result = evaluation.evaluate();
    warn_skipped_in(&resources, document.as_ref(), stderr);
    match result {
        Ok(result) => match output {
            None => {
                // What cannot be written is told in the end.
                let mut lines = std::io::BufWriter::new(stdout);
                let _ =
                    result.iter().try_for_each(|item| writeln!(lines, "{}", line(item))).and_then(|()| lines.flush());
                Status::Success
            }
            Some(params) => match encoded(&result, params) {
                Ok(bytes) => {
                    let _ = stdout.write_all(&bytes);
                    Status::Success
                }
                Err(e) => report(stderr, &e),
            },
        },
        Err(e) => report(stderr, &e),
    }
}

/// Prints what `fn:trace` is given to standard error.
pub(crate) fn trace(value: &Sequence, label: Option<&str>) {
    let items: Vec<String> = value.iter().map(serialize_adaptive).collect();
    let label = label.map(|l| format!("{l}: ")).unwrap_or_default();
    let _ = writeln!(std::io::stderr(), "trace: {label}({})", items.join(", "));
}

fn line(item: &Item) -> String {
    match item {
        Item::Node(n) => serialize_node(n),
        Item::Atomic(a) => a.string_value(),
        other => serialize_adaptive(other),
    }
}

/// The output in the encoding of `params`.
fn encoded(result: &Sequence, mut params: OutputParams) -> nimloth::Result<Vec<u8>> {
    let is_tree =
        |item: &Item| matches!(item, Item::Node(n) if matches!(n.kind(), NodeKind::Document | NodeKind::Element));
    params.omit_xml_declaration = !(result.len() == 1 && result.iter().all(is_tree));
    let mut text = String::new();
    for item in result.iter() {
        match is_tree(item) {
            true => text.push_str(&serialize_sequence(std::slice::from_ref(item), &params)?),
            false => match item {
                // Their markup can have references to what the encoding lacks.
                Item::Node(node) => {
                    let method = match node.kind() {
                        NodeKind::Attribute | NodeKind::Namespace => Method::Adaptive,
                        _ => Method::Xml,
                    };
                    text.push_str(&serialize_sequence(std::slice::from_ref(item), &params.clone().method(method))?);
                }
                _ => text.push_str(&line(item)),
            },
        }
        text.push('\n');
    }
    params.encode(&text)
}
