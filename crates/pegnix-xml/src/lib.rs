//! A dependency-free XML 1.0 parser and serializer for Pegnix.
//!
//! * [`parse_document`] / [`parse_str`] build an XDM [`Document`];
//! * [`parse_events`] streams parse events into any [`Sink`], so the parser
//!   can be reused without the XDM tree;
//! * [`serialize_node`] writes a node back as XML.
//!
//! Supported: XML declarations, UTF-8, UTF-16 (LE/BE, with or without BOM),
//! ISO-8859-1 and US-ASCII; elements, attributes, namespaces (Namespaces in
//! XML 1.0), character data, CDATA sections, comments, processing
//! instructions, character and entity references; line-ending and
//! attribute-value normalization; full well-formedness checking; document
//! type declarations with general and parameter entities, conditional
//! sections and attribute defaults. The parser does not validate.
//!
//! Security: external entities and external DTD subsets are only read through
//! a [`ResourceResolver`] that the host supplies, entity expansion is bounded
//! (count and size), element nesting depth is bounded, and malformed input
//! yields an error — never a panic. See [`ParseOptions`].

#![forbid(unsafe_code)]

mod decode;
mod options;
mod output;
mod parser;
mod resolver;
mod serialize;
mod sink;

use pegnix_xdm::{Document, Result};

pub use options::ParseOptions;
pub use output::{Method, OutputParams, indent_json, serialize_sequence, serialize_sequence_within};
pub use resolver::{FileResolver, ResourceResolver};
pub use serialize::{serialize_adaptive, serialize_node};
pub use sink::{Attribute, Sink};

/// Parses a document from raw bytes, detecting the encoding.
pub fn parse_document(bytes: &[u8], options: &ParseOptions) -> Result<Document> {
    let text = decode::decode(bytes)?;
    build(&text, options)
}

/// Parses a document from a string (any encoding declaration is ignored).
pub fn parse_str(text: &str, options: &ParseOptions) -> Result<Document> {
    build(text.strip_prefix('\u{FEFF}').unwrap_or(text), options)
}

/// Parses a document from raw bytes and streams events into `sink`.
pub fn parse_events(bytes: &[u8], options: &ParseOptions, sink: &mut dyn Sink) -> Result<()> {
    let text = decode::decode(bytes)?;
    let text = decode::prepare(&text)?;
    parser::parse(&text, options, sink)
}

fn build(text: &str, options: &ParseOptions) -> Result<Document> {
    let text = decode::prepare(text)?;
    let mut sink = sink::TreeSink::new(options);
    parser::parse(&text, options, &mut sink)?;
    sink.finish()
}
