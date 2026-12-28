//! Reading documents named on the command line.

use std::io::{Read, Write};
use std::sync::{Arc, OnceLock};

use crate::args::Parsed;
use nimloth::{Document, Error, FileResolver, NimlothCode, ParseOptions, ResourceResolver, Resources, Result};

/// The options for parsing documents when external entities may be read from
/// the directory `entities` (`--entities`). `has` knows the flags: with
/// `--skip-entities` those that are not known are left out, with
/// `--skip-whitespace` white space where the DTD allows only elements, and with
/// `--xinclude` documents include others from there; schemas and programs do not.
/// `max_steps` (`--max-steps`) limits the parsing of each document and, in
/// [`load_schema`], also building the schema.
pub(crate) fn options(entities: Option<&str>, has: impl Fn(&str) -> bool, max_steps: u64) -> Result<ParseOptions> {
    let xinclude = has("--xinclude");
    let resolver: Option<Arc<dyn ResourceResolver>> = match entities {
        Some(directory) => Some(Arc::new(FileResolver::new(directory)?)),
        None => None,
    };
    Ok(ParseOptions::default()
        .resolver(resolver)
        .max_steps(max_steps)
        .skip_unknown_entities(has("--skip-entities"))
        .skip_element_whitespace(has("--skip-whitespace"))
        .xinclude(xinclude)
        .xinclude_fixup(!has("--no-fixup")))
}

/// What is wrong with the options about documents, in every command.
pub(crate) fn misused(parsed: &Parsed) -> Option<&'static str> {
    let has = |name: &str| parsed.flags.iter().any(|flag| flag == name);
    let has_directory = parsed.options.iter().any(|(option, _)| option == "--entities");
    if has("--xinclude") && !has_directory {
        return Some("--xinclude needs --entities with the directory that has what is included");
    }
    (has("--no-fixup") && !has("--xinclude")).then_some("--no-fixup needs --xinclude")
}

/// What expressions, stylesheets, queries and rules can read: files, with the options for documents.
pub(crate) fn resources(parsing: &ParseOptions) -> Resources {
    let mut resources = Resources::new();
    resources.allow_file_access(true);
    resources.set_entity_resolver(parsing.resolver.clone());
    resources.set_skip_unknown_entities(parsing.skip_unknown_entities);
    resources.set_skip_element_whitespace(parsing.skip_element_whitespace);
    resources.set_xinclude(parsing.xinclude);
    resources.set_xinclude_fixup(parsing.xinclude_fixup);
    resources
}

/// Whether standard input is named more than once, as a document or in one of the options with files.
pub(crate) fn reads_input_twice(parsed: &Parsed, documents: &[&str]) -> bool {
    let files = parsed.options.iter().filter_map(|(option, value)| match option.as_str() {
        "--schema" | "--package" => Some(value.as_str()),
        "--module" => value.rsplit_once('=').map(|(_, path)| path),
        _ => None,
    });
    files.chain(documents.iter().copied()).filter(|path| *path == "-").count() > 1
}

/// `NAME=VALUE`, where the name can be `Q{uri}local` with the same character in the URI.
pub(crate) fn name_and_value(text: &str) -> Option<(&str, &str)> {
    let uri = if text.starts_with("Q{") { text.find('}')? } else { 0 };
    let at = uri + text.get(uri..)?.find('=')?;
    Some((text.get(..at)?, text.get(at + 1..)?))
}

/// The `file:` URI of the working directory, with a final slash.
pub(crate) fn working_directory() -> Option<String> {
    let directory = std::env::current_dir().ok()?;
    let mut uri = nimloth::uri::file_path_to_uri(&directory.display().to_string());
    // That of a drive or of the root has one.
    if !uri.ends_with('/') {
        uri.push('/');
    }
    Some(uri)
}

/// The content of the file `path`, or of standard input for `-`, and the
/// options with its URI.
pub(crate) fn read(path: &str, options: &ParseOptions) -> Result<(Vec<u8>, ParseOptions)> {
    if path == "-" {
        // A schema can be needed more than once.
        static INPUT: OnceLock<Vec<u8>> = OnceLock::new();
        let bytes = match INPUT.get() {
            Some(known) => known.clone(),
            None => {
                let mut bytes = Vec::new();
                std::io::stdin()
                    .read_to_end(&mut bytes)
                    .map_err(|e| Error::nimloth(NimlothCode::Resource, format!("cannot read standard input: {e}")))?;
                INPUT.get_or_init(|| bytes).clone()
            }
        };
        // Entities are relative to the working directory.
        let base_uri = options.base_uri.clone().or_else(|| options.resolver.as_ref().and_then(|_| working_directory()));
        return Ok((bytes, options.clone().base_uri(base_uri)));
    }
    let bytes =
        std::fs::read(path).map_err(|e| Error::nimloth(NimlothCode::Resource, format!("cannot read {path}: {e}")))?;
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.into());
    let uri = nimloth::uri::file_path_to_uri(&absolute.display().to_string());
    // The base of the options is for standard input.
    Ok((bytes, options.clone().document_uri(uri).base_uri(None)))
}

/// Reads the document `path`, or standard input for `-`.
pub(crate) fn load(path: &str, options: &ParseOptions) -> Result<Document> {
    let (bytes, options) = read(path, options)?;
    Document::parse_bytes(&bytes, &options).map_err(|e| match &options.document_uri {
        Some(uri) => e.in_document(uri),
        None => e,
    })
}

/// The same for a document whose name is told with what is found in it.
pub(crate) fn load_named(path: &str, options: &ParseOptions) -> Result<Document> {
    let (bytes, options) = read(path, options)?;
    Document::parse_bytes(&bytes, &options)
}

/// An error as the program shows it: with the options that help, where there are some.
pub(crate) fn told(error: &Error) -> String {
    error.to_string().replace("that takes a resolver", "that takes --entities DIR, or --skip-entities")
}

/// Says what `--allow-undeclared` permitted, and which schema documents are missing.
pub(crate) fn warn_undeclared(schema: &nimloth::Schema, stderr: &mut dyn Write) {
    for warning in schema.warnings() {
        let _ = writeln!(stderr, "warning: {}", warning.message());
    }
}

/// Says which entities a document lacks.
pub(crate) fn warn_skipped(document: &Document, stderr: &mut dyn Write) {
    for name in document.skipped_entities() {
        let _ = writeln!(stderr, "warning: the entity '{name}' is not known and was left out");
    }
}

/// The same for the documents that a program has read, except what was said about `document`.
pub(crate) fn warn_skipped_in(resources: &Resources, document: Option<&Document>, stderr: &mut dyn Write) {
    for name in resources.skipped_entities() {
        if !document.is_some_and(|document| document.skipped_entities().any(|known| known == name)) {
            let _ = writeln!(stderr, "warning: the entity '{name}' is not known and was left out");
        }
    }
}

/// Reads the schema that the files `paths` make up, with the schema documents
/// that `located_by` names.
pub(crate) fn load_schema<'a>(
    paths: impl IntoIterator<Item = &'a str>,
    located_by: Option<&Document>,
    options: &ParseOptions,
    allow_undeclared: bool,
) -> Result<nimloth::Schema> {
    let options = &options.clone().xinclude(false);
    let mut builder = nimloth::Schema::builder()
        .allow_file_access_with(options.clone().base_uri(None))
        .max_steps(options.max_steps)
        .allow_undeclared(allow_undeclared);
    for path in paths {
        builder = builder.schema(&load(path, options)?);
    }
    if let Some(document) = located_by {
        builder = builder.located_by(document);
    }
    builder.build()
}
