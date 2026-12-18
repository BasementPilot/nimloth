//! `nimloth validate`.

use std::io::Write;

use nimloth::{Document, ParseOptions, Result, RootMode, ValidationOptions};

use crate::Status;
use crate::args::{Spec, parse};
use crate::input::{
    load, load_schema, options as parse_options, read, warn_skipped, warn_undeclared, working_directory,
};

pub(crate) const HELP: &str = "\
Validate documents against an XML Schema (XSD 1.1), or against their DTD.

USAGE:
    nimloth validate --schema XSD [OPTIONS] [FILE | -]...
    nimloth validate --use-locations [OPTIONS] FILE...
    nimloth validate --dtd [--entities DIR] [OPTIONS] FILE...

Without FILE only the schema is checked. Schema documents that XSD
includes or imports are read from the file system, never from the network.

OPTIONS:
    -s, --schema XSD      A schema document; may be repeated
        --use-locations   Also read the schema documents that a document names
                          in xsi:schemaLocation, for namespaces that XSD does
                          not cover. The document then chooses what it is
                          validated against
        --dtd             Check the validity constraints of XML against the
                          document type definition of each document instead
                          of a schema. An external one takes --entities
        --entities DIR    Let documents and schemas refer to external entities
                          and DTDs in files below the directory DIR
        --skip-entities   Leave out references to entities that are not known,
                          with a warning, instead of giving up. Not with --dtd
        --skip-whitespace Leave out white space in elements that can only
                          contain elements by the DTD of the document
        --xinclude        Replace xi:include elements in documents with what
                          they refer to in the directory DIR, after the check
                          with --dtd and before the one against a schema
        --no-fixup        With --xinclude, do not give included elements the
                          attributes xml:base and xml:lang, which the schema
                          may not know
        --allow-undeclared
                          Accept restrictions in schemas written for XSD 1.0
                          that declare what the base type allows only through
                          a strict wildcard, with a warning
        --lax             Accept document elements that the schema does
                          not declare, and validate what it does declare
        --max-errors N    Stop after N violations per document (default 100)
        --max-steps N     Give up if reading the schema, or reading or
                          validating a document, takes more than N steps
                          (by default there is no limit)
    -q, --quiet           Print nothing, only set the exit status
    -h, --help            Print this help

Each violation is printed on its own line as
'FILE: RULE: MESSAGE (at PATH)', where RULE is the name of the violated
rule in the XSD specification, or of the validity constraint in that of XML;
with --dtd the place is a line and a column.

EXIT STATUS:
    0 valid, 1 not valid, 2 usage error, 3 input error (unreadable or
    malformed document, or a schema that is not valid)";

const SPECS: &[Spec] = &[
    Spec { name: "--schema", aliases: &["-s"], takes_value: true },
    Spec { name: "--entities", aliases: &[], takes_value: true },
    Spec { name: "--skip-entities", aliases: &[], takes_value: false },
    Spec { name: "--skip-whitespace", aliases: &[], takes_value: false },
    Spec { name: "--xinclude", aliases: &[], takes_value: false },
    Spec { name: "--allow-undeclared", aliases: &[], takes_value: false },
    Spec { name: "--no-fixup", aliases: &[], takes_value: false },
    Spec { name: "--max-errors", aliases: &[], takes_value: true },
    Spec { name: "--max-steps", aliases: &[], takes_value: true },
    Spec { name: "--use-locations", aliases: &[], takes_value: false },
    Spec { name: "--dtd", aliases: &[], takes_value: false },
    Spec { name: "--lax", aliases: &[], takes_value: false },
    Spec { name: "--quiet", aliases: &["-q"], takes_value: false },
    Spec { name: "--help", aliases: &["-h"], takes_value: false },
];

fn usage_error(stderr: &mut dyn Write, message: &str) -> Status {
    let _ = writeln!(stderr, "nimloth validate: {message}\nRun 'nimloth help validate' for usage.");
    Status::Usage
}

fn dtd_violations(path: &str, options: &ParseOptions, max: usize) -> Result<Vec<String>> {
    let (bytes, options) = read(path, options)?;
    let validation = Document::validate_dtd(&bytes, &options, max)?;
    Ok(validation.violations().iter().map(ToString::to_string).collect())
}

pub(crate) fn run(arguments: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> Status {
    let parsed = match parse(arguments, SPECS) {
        Ok(p) => p,
        Err(message) => return usage_error(stderr, &message),
    };
    let flag = |name: &str| parsed.flags.iter().any(|f| f == name);
    if flag("--help") {
        let _ = writeln!(stdout, "{HELP}");
        return Status::Success;
    }
    let mut schemas = Vec::new();
    let mut options = ValidationOptions::default();
    let mut entities = None;
    if flag("--lax") {
        options.root = RootMode::Lax;
    }
    for (option, value) in &parsed.options {
        if option == "--schema" {
            schemas.push(value.as_str());
            continue;
        }
        if option == "--entities" {
            entities = Some(value.as_str());
            continue;
        }
        if option == "--max-steps" {
            match crate::xpath_command::parse_steps(value) {
                Ok(n) => options.max_steps = n,
                Err(message) => return usage_error(stderr, &message),
            }
            continue;
        }
        match value.parse() {
            Ok(n) if n > 0 => options.max_violations = n,
            _ => return usage_error(stderr, &format!("--max-errors expects a positive number, got '{value}'")),
        }
    }
    let use_locations = flag("--use-locations");
    let dtd = flag("--dtd");
    let allow_undeclared = flag("--allow-undeclared");
    if dtd && (use_locations || flag("--skip-entities") || flag("--lax") || !schemas.is_empty()) {
        return usage_error(stderr, "--dtd cannot be used with --schema, --use-locations, --skip-entities or --lax");
    }
    if dtd && parsed.positionals.is_empty() {
        return usage_error(stderr, "--dtd needs a document");
    }
    if use_locations && parsed.positionals.is_empty() {
        return usage_error(stderr, "--use-locations needs a document");
    }
    if schemas.is_empty() && !use_locations && !dtd {
        return usage_error(stderr, "missing --schema");
    }
    if schemas.iter().copied().chain(parsed.positionals.iter().map(String::as_str)).filter(|p| *p == "-").count() > 1 {
        return usage_error(stderr, "standard input can only be read once");
    }
    // With locations, every document has a schema of its own.
    let shared = parse_options(entities, flag, options.max_steps).and_then(|p| match use_locations || dtd {
        true if dtd => Ok((None, p)),
        true => Ok((None, ParseOptions { base_uri: working_directory(), ..p })),
        false => Ok((Some(load_schema(schemas.iter().copied(), None, &p, allow_undeclared)?), p)),
    });
    let (shared, parsing) = match shared {
        Ok(s) => s,
        Err(e) => {
            let _ = writeln!(stderr, "error: {e}");
            return Status::Input;
        }
    };
    if let Some(schema) = &shared {
        warn_undeclared(schema, stderr);
    }
    let against_schema = |path: &str, stderr: &mut dyn Write| {
        let document = load(path, &parsing)?;
        warn_skipped(&document, stderr);
        let validation = match &shared {
            Some(schema) => schema.assess(&document, &options),
            None => {
                let schema = load_schema(schemas.iter().copied(), Some(&document), &parsing, allow_undeclared)?;
                warn_undeclared(&schema, stderr);
                schema.assess(&document, &options)
            }
        }?;
        Ok(validation.violations().iter().map(ToString::to_string).collect())
    };
    let mut status = Status::Success;
    for path in &parsed.positionals {
        let result =
            if dtd { dtd_violations(path, &parsing, options.max_violations) } else { against_schema(path, stderr) };
        match result {
            Ok(violations) if violations.is_empty() => {
                if !flag("--quiet") {
                    let _ = writeln!(stdout, "{path}: valid");
                }
            }
            Ok(violations) => {
                if !flag("--quiet") {
                    for violation in violations {
                        let _ = writeln!(stdout, "{path}: {violation}");
                    }
                }
                status = status.max(Status::ExpressionError);
            }
            Err(e) => {
                let _ = writeln!(stderr, "error: {path}: {e}");
                status = Status::Input;
            }
        }
    }
    status
}
