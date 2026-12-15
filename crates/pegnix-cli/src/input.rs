//! Reading documents named on the command line.

use std::io::Read;
use std::sync::Arc;

use pegnix::{Document, Error, FileResolver, ParseOptions, PegnixCode, ResourceResolver, Result};

/// The options for parsing documents when external entities may be read from
/// the directory `entities` (`--entities`).
/// `max_steps` (`--max-steps`) limits the parsing of each document and, in
/// [`load_schema`], also building the schema.
pub(crate) fn options(entities: Option<&str>, max_steps: u64) -> Result<ParseOptions> {
    let resolver: Option<Arc<dyn ResourceResolver>> = match entities {
        Some(directory) => Some(Arc::new(FileResolver::new(directory)?)),
        None => None,
    };
    Ok(ParseOptions { resolver, max_steps, ..ParseOptions::default() })
}

/// The `file:` URI of the working directory, with a final slash.
pub(crate) fn working_directory() -> Option<String> {
    let directory = std::env::current_dir().ok()?;
    Some(format!("{}/", pegnix::uri::file_path_to_uri(&directory.display().to_string())))
}

/// Reads the document `path`, or standard input for `-`.
pub(crate) fn load(path: &str, options: &ParseOptions) -> Result<Document> {
    if path == "-" {
        let mut bytes = Vec::new();
        std::io::stdin()
            .read_to_end(&mut bytes)
            .map_err(|e| Error::pegnix(PegnixCode::Resource, format!("cannot read standard input: {e}")))?;
        // Entities are relative to the working directory.
        let base_uri = options.base_uri.clone().or_else(|| options.resolver.as_ref().and_then(|_| working_directory()));
        Document::parse_bytes(&bytes, &ParseOptions { base_uri, ..options.clone() })
    } else {
        Document::from_file_with(path, options)
    }
}

/// Reads the schema that the files `paths` make up, with the schema documents
/// that `located_by` names.
pub(crate) fn load_schema<'a>(
    paths: impl IntoIterator<Item = &'a str>,
    located_by: Option<&Document>,
    options: &ParseOptions,
) -> Result<pegnix::Schema> {
    let mut builder = pegnix::Schema::builder().allow_file_access_with(options.clone()).max_steps(options.max_steps);
    for path in paths {
        builder = builder.schema(&load(path, options)?);
    }
    if let Some(document) = located_by {
        builder = builder.located_by(document);
    }
    builder.build()
}
