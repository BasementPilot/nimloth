//! `nimloth validate`.

use std::io::Write;
use std::sync::Arc;

use nimloth::schematron::{self, Finding, FindingKind};
use nimloth::{
    Document, Error, EvaluationLimits, NimlothCode, ParseOptions, Resources, Result, RootMode, ValidationOptions,
};

use crate::Status;
use crate::args::{Spec, parse};
use crate::input::{
    load, load_schema, options as parse_options, read, warn_skipped, warn_undeclared, working_directory,
};

pub(crate) const HELP: &str = "\
Validate documents against an XML Schema (XSD 1.1), rules in Schematron, or
their DTD.

USAGE:
    nimloth validate --schema XSD [OPTIONS] [FILE | -]...
    nimloth validate --schematron SCH [--schema XSD] [OPTIONS] [FILE | -]...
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
        --schematron SCH  A schema of ISO Schematron; may be repeated. With
                          --schema too, documents must conform to both. Its
                          rules can read files that they or documents name
        --phase NAME      The phase of the rules, #ALL for all patterns (by
                          default the one that SCH names, or all)
        --allow WORD      Print what the rules find with this word as role, flag
                          or severity, such as 'warning', but take the document
                          as valid; may be repeated
        --profile         Print to standard error where the time for the rules
                          went: what took most in a document and a SCH
        --svrl FILE       Write the report for one document and one SCH to FILE
                          in SVRL, - for standard output instead of text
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
        --max-errors N    Print N violations of the schema and N findings of
                          rules per document at most (default 100)
        --max-steps N     Give up if reading the schema, or reading or
                          validating a document, takes more than N steps
                          (by default there is no limit)
    -q, --quiet           Print nothing, only set the exit status
    -h, --help            Print this help

Each violation is printed on its own line as
'FILE: RULE: MESSAGE (at PATH, line N)', where RULE is the name of the violated
rule in the XSD specification, or of the validity constraint in that of XML;
with --dtd the place is a line and a column. For rules in Schematron the line is
'FILE: ID: MESSAGE (at PATH, line N)', with their role, flag and severity in
brackets before ID.

EXIT STATUS:
    0 valid, 1 not valid, 2 usage error, 3 input error (unreadable or
    malformed document, or a schema that is not valid)";

const SPECS: &[Spec] = &[
    Spec { name: "--schema", aliases: &["-s"], takes_value: true },
    Spec { name: "--schematron", aliases: &[], takes_value: true },
    Spec { name: "--profile", aliases: &[], takes_value: false },
    Spec { name: "--phase", aliases: &[], takes_value: true },
    Spec { name: "--allow", aliases: &[], takes_value: true },
    Spec { name: "--svrl", aliases: &[], takes_value: true },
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

/// The options about Schematron.
#[derive(Default)]
struct Rules<'a> {
    files: Vec<&'a str>,
    phase: Option<&'a str>,
    allowed: Vec<&'a str>,
    profile: bool,
    svrl: Option<&'a str>,
}

/// What is found in a document.
#[derive(Default)]
struct Found {
    lines: Vec<String>,
    is_invalid: bool,
    /// How many findings of rules are not among them.
    omitted: usize,
    /// Why the rest is not known.
    error: Option<Error>,
}

/// Schemas of Schematron that are ready for documents.
struct Schematron<'a> {
    rules: &'a Rules<'a>,
    schemas: Vec<schematron::Schema>,
    resources: Arc<Resources>,
    limits: EvaluationLimits,
    /// How many findings are shown.
    max_shown: usize,
}

impl<'a> Schematron<'a> {
    fn load(rules: &'a Rules<'a>, parsing: &ParseOptions, max_shown: usize, stderr: &mut dyn Write) -> Result<Self> {
        let mut resources = Resources::new();
        resources.allow_file_access(true);
        resources.set_entity_resolver(parsing.resolver.clone());
        let resources = Arc::new(resources);
        let mut schemas = Vec::new();
        for file in &rules.files {
            let document = load(file, &parsing.clone().xinclude(false))?;
            let mut builder =
                schematron::Schema::builder().resources(Arc::clone(&resources)).max_steps(parsing.max_steps);
            if let Some(phase) = rules.phase {
                builder = builder.phase(phase);
            }
            let schema = builder.compile(&document.root())?;
            for warning in schema.warnings() {
                let _ = writeln!(stderr, "warning: {file}: {warning}");
            }
            schemas.push(schema);
        }
        let limits = EvaluationLimits::default().max_steps(parsing.max_steps);
        Ok(Self { rules, schemas, resources, limits, max_shown })
    }

    fn check(&self, document: &Document, found: &mut Found, out: [&mut dyn Write; 2]) -> Result<()> {
        let [stdout, stderr] = out;
        for schema in &self.schemas {
            let validation = schematron::Validation::new(schema).resources(Arc::clone(&self.resources));
            let validation = validation.limits(self.limits.clone()).profile(self.rules.profile);
            let report = validation.run(&document.root())?;
            if let Some(profile) = report.profile() {
                crate::xslt_command::tell_profile(profile, stderr);
            }
            if let Some(path) = self.rules.svrl {
                let svrl = report.to_svrl()?;
                let text =
                    format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{}\n", nimloth::serialize_node(&svrl.root()));
                let written = if path == "-" { stdout.write_all(text.as_bytes()) } else { std::fs::write(path, text) };
                written.map_err(|e| {
                    Error::nimloth(NimlothCode::Resource, format!("cannot write the report {path}: {e}"))
                })?;
            }
            for finding in report.findings() {
                match found.lines.len() < self.max_shown {
                    true => found.lines.push(line_of(finding)),
                    false => found.omitted += 1,
                }
                found.is_invalid |= !self.rules.allowed.iter().any(|word| finding.is_marked(word));
            }
        }
        Ok(())
    }
}

fn line_of(finding: &Finding) -> String {
    let mut marks: Vec<&str> = Vec::new();
    let flags = finding.flags().iter().map(String::as_str);
    for mark in finding.role().into_iter().chain(flags).chain(finding.severity()) {
        if !marks.contains(&mark) {
            marks.push(mark);
        }
    }
    let marks = if marks.is_empty() { String::new() } else { format!("[{}] ", marks.join(", ")) };
    let id = match (finding.id(), finding.kind()) {
        (Some(_), _) => "",
        (None, FindingKind::FailedAssert) => "assert: ",
        (None, FindingKind::SuccessfulReport) => "report: ",
    };
    format!("{marks}{id}{finding}")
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
    if let Some(message) = crate::input::misused(&parsed) {
        return usage_error(stderr, message);
    }
    let mut schemas = Vec::new();
    let mut options = ValidationOptions::default();
    let mut entities = None;
    let mut rules = Rules { profile: flag("--profile"), ..Rules::default() };
    if flag("--lax") {
        options.root = RootMode::Lax;
    }
    for (option, value) in &parsed.options {
        match option.as_str() {
            "--schematron" => rules.files.push(value),
            "--phase" => rules.phase = Some(value),
            "--allow" => rules.allowed.push(value),
            "--svrl" => rules.svrl = Some(value),
            _ => {}
        }
        if matches!(option.as_str(), "--schematron" | "--phase" | "--allow" | "--svrl") {
            continue;
        }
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
    if rules.files.is_empty()
        && (rules.profile || rules.phase.is_some() || rules.svrl.is_some() || !rules.allowed.is_empty())
    {
        return usage_error(stderr, "--phase, --allow, --profile and --svrl need --schematron");
    }
    if rules.svrl.is_some() && (rules.files.len() != 1 || parsed.positionals.len() != 1) {
        return usage_error(stderr, "--svrl is for one document and one schema of Schematron");
    }
    if dtd && !rules.files.is_empty() {
        return usage_error(stderr, "--dtd cannot be used with --schematron");
    }
    if dtd && (use_locations || flag("--skip-entities") || flag("--lax") || !schemas.is_empty()) {
        return usage_error(stderr, "--dtd cannot be used with --schema, --use-locations, --skip-entities or --lax");
    }
    if dtd && parsed.positionals.is_empty() {
        return usage_error(stderr, "--dtd needs a document");
    }
    if use_locations && parsed.positionals.is_empty() {
        return usage_error(stderr, "--use-locations needs a document");
    }
    let has_rules = !rules.files.is_empty();
    if schemas.is_empty() && !use_locations && !dtd && !has_rules {
        return usage_error(stderr, "missing --schema or --schematron");
    }
    let files = schemas.iter().chain(&rules.files).copied();
    if files.chain(parsed.positionals.iter().map(String::as_str)).filter(|p| *p == "-").count() > 1 {
        return usage_error(stderr, "standard input can only be read once");
    }
    // With locations, every document has a schema of its own.
    let shared = parse_options(entities, flag, options.max_steps).and_then(|p| match use_locations || dtd {
        true if dtd => Ok((None, p)),
        true => Ok((None, p.base_uri(working_directory()))),
        false if schemas.is_empty() => Ok((None, p)),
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
    let parsing = parsing.line_numbers(true);
    let schematron = match Schematron::load(&rules, &parsing, options.max_violations, stderr) {
        Ok(schematron) => schematron,
        Err(e) => {
            let _ = writeln!(stderr, "error: {e}");
            return Status::Input;
        }
    };
    let against_schema = |path: &str, stdout: &mut dyn Write, stderr: &mut dyn Write| -> Result<Found> {
        let document = load(path, &parsing)?;
        warn_skipped(&document, stderr);
        let mut found = Found::default();
        // What is wrong with the structure is of use, also if a rule fails because of it.
        found.error = schematron.check(&document, &mut found, [stdout, stderr]).err();
        if schemas.is_empty() && !use_locations {
            return Ok(found);
        }
        let validation = match &shared {
            Some(schema) => schema.assess(&document, &options),
            None => {
                let schema = load_schema(schemas.iter().copied(), Some(&document), &parsing, allow_undeclared)?;
                warn_undeclared(&schema, stderr);
                schema.assess(&document, &options)
            }
        }?;
        found.is_invalid |= !validation.is_valid();
        found.lines.splice(0..0, validation.violations().iter().map(ToString::to_string));
        Ok(found)
    };
    let is_quiet = flag("--quiet") || rules.svrl == Some("-");
    let mut status = Status::Success;
    for path in &parsed.positionals {
        let result = match dtd {
            true => dtd_violations(path, &parsing, options.max_violations).map(|lines| Found {
                is_invalid: !lines.is_empty(),
                lines,
                ..Found::default()
            }),
            false => against_schema(path, stdout, stderr),
        };
        match result {
            Ok(found) => {
                if !is_quiet {
                    for line in found.lines {
                        let _ = writeln!(stdout, "{path}: {line}");
                    }
                    if found.omitted > 0 {
                        let _ = writeln!(stderr, "note: {path}: {} more findings (see --max-errors)", found.omitted);
                    }
                    if !found.is_invalid && found.error.is_none() {
                        let _ = writeln!(stdout, "{path}: valid");
                    }
                }
                if found.is_invalid {
                    status = status.max(Status::ExpressionError);
                }
                if let Some(e) = found.error {
                    let _ = writeln!(stderr, "error: {path}: {e}");
                    status = Status::Input;
                }
            }
            Err(e) => {
                let _ = writeln!(stderr, "error: {path}: {e}");
                status = Status::Input;
            }
        }
    }
    status
}
