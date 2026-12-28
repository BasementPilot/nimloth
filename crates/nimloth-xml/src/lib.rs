//! A dependency-free XML parser and serializer for Nimloth.
//!
//! * [`parse_document`] / [`parse_str`] build an XDM [`Document`];
//! * [`parse_events`] streams parse events into any [`Sink`], so the parser
//!   can be reused without the XDM tree;
//! * [`DocumentReader`] reads a document in pieces, for one that is larger than
//!   the memory;
//! * [`serialize_node`] writes a node back as XML.
//!
//! Supported: XML declarations, UTF-8, UTF-16 (LE/BE, with or without BOM),
//! UTF-32, ISO 8859, code pages and East Asian encodings; elements, attributes,
//! namespaces, character data, CDATA sections, comments, processing
//! instructions, character and entity references; line-ending and
//! attribute-value normalization; full well-formedness checking; document
//! type declarations with general and parameter entities, conditional
//! sections and attribute defaults; XML 1.0 and 1.1. [`validate_document`]
//! also checks a document against its document type definition. On request,
//! documents include others (XInclude 1.1).
//!
//! Security: external entities and external DTD subsets are only read through
//! a [`ResourceResolver`] that the host supplies, entity expansion is bounded
//! (count and size), element nesting depth is bounded, and malformed input
//! yields an error — never a panic. See [`ParseOptions`].

#![forbid(unsafe_code)]
#![warn(missing_docs, missing_debug_implementations)]

mod decode;
mod dtd;
mod encodings;
mod feed;
mod options;
mod output;
mod parser;
mod resolver;
mod serialize;
mod sink;
mod xinclude;

use std::path::Path;

use nimloth_xdm::uri::file_path_to_uri;
use nimloth_xdm::{Document, Error, NimlothCode, Result, WorkBudget};

pub use decode::{Undecodable, decode_text, text_as_bytes};
pub use dtd::{DtdValidation, validate_document, validate_document_within};
pub use encodings::{decode_legacy, decode_utf32};
pub use options::ParseOptions;
pub use output::{
    ItemWriter, Method, Normalization, OutputParams, PartWriter, indent_json, serialize_sequence,
    serialize_sequence_within, serialize_to_bytes,
};
pub use parser::{DocumentReader, DtdViolation, Reopen};
pub use resolver::{FileResolver, ResourceResolver};
pub use serialize::{serialize_adaptive, serialize_node};
pub use sink::{Attribute, Sink};
pub use xinclude::find_by_pointer;

/// Parses a document from raw bytes, detecting the encoding.
///
/// # Errors
///
/// `nmlt:NMLT0003` if the document is not well-formed, `nmlt:NMLT0001` if it exceeds a limit of the
/// options, and `nmlt:NMLT0002` for an external entity that no resolver loads.
pub fn parse_document(bytes: &[u8], options: &ParseOptions) -> Result<Document> {
    parse_document_within(bytes, options, &options.budget())
}

/// Reads and parses a file. The document URI is that of the file unless the options state one, and
/// errors name it.
///
/// # Errors
///
/// `nmlt:NMLT0004` if the file cannot be read, otherwise those of [`parse_document`].
pub fn parse_file(path: &Path, options: &ParseOptions) -> Result<Document> {
    in_file(path, options, parse_document)
}

/// Calls `parse` with the content of a file, and with the options that name it.
pub fn in_file<T>(
    path: &Path,
    options: &ParseOptions,
    parse: impl FnOnce(&[u8], &ParseOptions) -> Result<T>,
) -> Result<T> {
    let bytes = std::fs::read(path)
        .map_err(|e| Error::nimloth(NimlothCode::Resource, format!("cannot read {}: {e}", path.display())))?;
    let uri = options.document_uri.clone().unwrap_or_else(|| {
        let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        file_path_to_uri(&absolute.display().to_string())
    });
    parse(&bytes, &options.clone().document_uri(uri.clone())).map_err(|e| e.in_document(&uri))
}

/// Like [`parse_document`], with steps from `budget`, which replaces the
/// step limit and the cancellation token of the options.
///
/// # Errors
///
/// Those of [`parse_document`]; `err:XPDY0130` if the budget has no steps left, `nmlt:NMLT0008` if
/// it was cancelled.
pub fn parse_document_within(bytes: &[u8], options: &ParseOptions, budget: &WorkBudget) -> Result<Document> {
    budget.spend_text(bytes.len())?;
    let text = decode::decode(bytes)?;
    build(&text, options, budget)
}

/// Parses a document from a string (any encoding declaration is ignored).
///
/// # Errors
///
/// `nmlt:NMLT0003` if the document is not well-formed, `nmlt:NMLT0001` if it exceeds a limit of the
/// options, and `nmlt:NMLT0002` for an external entity that no resolver loads.
pub fn parse_str(text: &str, options: &ParseOptions) -> Result<Document> {
    parse_str_within(text, options, &options.budget())
}

/// Like [`parse_str`], with steps from `budget`, which replaces the step
/// limit and the cancellation token of the options.
///
/// # Errors
///
/// Those of [`parse_str`]; `err:XPDY0130` if the budget has no steps left, `nmlt:NMLT0008` if it
/// was cancelled.
pub fn parse_str_within(text: &str, options: &ParseOptions, budget: &WorkBudget) -> Result<Document> {
    build(text.strip_prefix('\u{FEFF}').unwrap_or(text), options, budget)
}

/// Parses a document from raw bytes and streams events into `sink`.
///
/// # Errors
///
/// `nmlt:NMLT0003` if the document is not well-formed, `nmlt:NMLT0001` if it exceeds a limit of the
/// options, and `nmlt:NMLT0002` for an external entity that no resolver loads. Errors of the sink
/// are passed on.
pub fn parse_events(bytes: &[u8], options: &ParseOptions, sink: &mut dyn Sink) -> Result<()> {
    let budget = options.budget();
    budget.spend_text(bytes.len())?;
    let text = decode::decode(bytes)?;
    let (text, version) = decode::prepare(&text, None)?;
    parser::parse(&text, version, options, sink, &budget, None)?;
    Ok(())
}

fn build(text: &str, options: &ParseOptions, budget: &WorkBudget) -> Result<Document> {
    read(text, options, budget, None).map(|(document, _)| document)
}

/// Parses a document, and checks it against its DTD with `max_violations`.
fn read(
    text: &str,
    options: &ParseOptions,
    budget: &WorkBudget,
    max_violations: Option<usize>,
) -> Result<(Document, Vec<DtdViolation>)> {
    budget.spend_text(text.len())?;
    let (text, version) = decode::prepare(text, None)?;
    let mut sink = sink::TreeSink::new(options);
    let violations = parser::parse(&text, version, options, &mut sink, budget, max_violations)?;
    let document = sink.finish()?;
    let document = match options.xinclude {
        true => xinclude::include(document, version, options, budget)?,
        false => document,
    };
    Ok((document, violations))
}

/// The examples in README.md are tests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;

/// The text of a document in its encoding, without a byte order mark. For the language server only.
///
/// # Errors
///
/// As for [`parse_document`] if the encoding is not known or not that of the bytes.
#[doc(hidden)]
pub fn decode_document(bytes: &[u8]) -> Result<String> {
    decode::decode(bytes)
}
