//! Reading documents named on the command line.

use std::io::{Read, Write};
use std::sync::Arc;

use nimloth::{Document, Error, FileResolver, NimlothCode, ParseOptions, ResourceResolver, Result};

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
        None if xinclude => {
            let message = "--xinclude needs --entities with the directory that has what is included";
            return Err(Error::nimloth(NimlothCode::InvalidArgument, message));
        }
        None => None,
    };
    Ok(ParseOptions {
        resolver,
        max_steps,
        skip_unknown_entities: has("--skip-entities"),
        skip_element_whitespace: has("--skip-whitespace"),
        xinclude,
        xinclude_fixup: !has("--no-fixup"),
        ..ParseOptions::default()
    })
}

/// The `file:` URI of the working directory, with a final slash.
pub(crate) fn working_directory() -> Option<String> {
    let directory = std::env::current_dir().ok()?;
    Some(format!("{}/", nimloth::uri::file_path_to_uri(&directory.display().to_string())))
}

/// The content of the file `path`, or of standard input for `-`, and the
/// options with its URI.
pub(crate) fn read(path: &str, options: &ParseOptions) -> Result<(Vec<u8>, ParseOptions)> {
    if path == "-" {
        let mut bytes = Vec::new();
        std::io::stdin()
            .read_to_end(&mut bytes)
            .map_err(|e| Error::nimloth(NimlothCode::Resource, format!("cannot read standard input: {e}")))?;
        // Entities are relative to the working directory.
        let base_uri = options.base_uri.clone().or_else(|| options.resolver.as_ref().and_then(|_| working_directory()));
        return Ok((bytes, ParseOptions { base_uri, ..options.clone() }));
    }
    let bytes =
        std::fs::read(path).map_err(|e| Error::nimloth(NimlothCode::Resource, format!("cannot read {path}: {e}")))?;
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.into());
    let uri = nimloth::uri::file_path_to_uri(&absolute.display().to_string());
    Ok((bytes, ParseOptions { document_uri: Some(uri), ..options.clone() }))
}

/// Reads the document `path`, or standard input for `-`.
pub(crate) fn load(path: &str, options: &ParseOptions) -> Result<Document> {
    let (bytes, options) = read(path, options)?;
    Document::parse_bytes(&bytes, &options)
}

/// Says what `--allow-undeclared` permitted.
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

/// Reads the schema that the files `paths` make up, with the schema documents
/// that `located_by` names.
pub(crate) fn load_schema<'a>(
    paths: impl IntoIterator<Item = &'a str>,
    located_by: Option<&Document>,
    options: &ParseOptions,
    allow_undeclared: bool,
) -> Result<nimloth::Schema> {
    let options = &ParseOptions { xinclude: false, ..options.clone() };
    let mut builder = nimloth::Schema::builder()
        .allow_file_access_with(options.clone())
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
