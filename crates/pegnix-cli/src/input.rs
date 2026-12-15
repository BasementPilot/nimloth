//! Reading documents named on the command line.

use std::io::Read;

use pegnix::{Document, Error, ParseOptions, PegnixCode, Result};

/// Reads the document `path`, or standard input for `-`.
pub(crate) fn load(path: &str) -> Result<Document> {
    if path == "-" {
        let mut bytes = Vec::new();
        std::io::stdin()
            .read_to_end(&mut bytes)
            .map_err(|e| Error::pegnix(PegnixCode::Resource, format!("cannot read standard input: {e}")))?;
        Document::parse_bytes(&bytes, &ParseOptions::default())
    } else {
        Document::from_file(path)
    }
}

/// Reads the schema that the files `paths` make up.
pub(crate) fn load_schema<'a>(paths: impl IntoIterator<Item = &'a str>) -> Result<pegnix::Schema> {
    let mut builder = pegnix::Schema::builder().allow_file_access();
    for path in paths {
        builder = builder.schema(&load(path)?);
    }
    builder.build()
}
