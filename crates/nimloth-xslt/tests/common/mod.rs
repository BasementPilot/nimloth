//! Helpers for the tests of stylesheets.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use nimloth_functions::Resources;
use nimloth_xdm::{Document, QName, Result};
use nimloth_xml::{ParseOptions, parse_str};
use nimloth_xslt::{Stylesheet, StylesheetBuilder, Transformation};

/// Where the files of [`files`] are.
pub const BASE: &str = "http://example.com/";

/// Parses a document that has the URI `http://example.com/{name}`.
pub fn document(name: &str, text: &str) -> Document {
    let uri = Some(format!("{BASE}{name}"));
    parse_str(text, &ParseOptions { document_uri: uri, line_numbers: true, ..ParseOptions::default() }).unwrap()
}

/// Makes texts available as `http://example.com/{name}`.
pub fn files(list: &[(&str, &str)]) -> Arc<Resources> {
    let mut resources = Resources::new();
    for (name, text) in list {
        resources.add_text(&format!("{BASE}{name}"), text.as_bytes().to_vec());
        if text.starts_with('<') {
            resources.add_document(&format!("{BASE}{name}"), document(name, text));
        }
    }
    Arc::new(resources)
}

/// A stylesheet with these declarations, no XML declaration in its output,
/// and the usual prefixes.
pub fn sheet(declarations: &str) -> String {
    format!(
        "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform' \
         xmlns:xs='http://www.w3.org/2001/XMLSchema' xmlns:fn='http://www.w3.org/2005/xpath-functions' \
         xmlns:map='http://www.w3.org/2005/xpath-functions/map' xmlns:array='http://www.w3.org/2005/xpath-functions/array' \
         xmlns:err='http://www.w3.org/2005/xqt-errors' xmlns:f='urn:f' exclude-result-prefixes='#all' \
         expand-text='yes'><xsl:output omit-xml-declaration='yes' indent='no'/>{declarations}</xsl:stylesheet>"
    )
}

pub fn compile(declarations: &str) -> Result<Stylesheet> {
    compile_with(Stylesheet::builder(), declarations)
}

pub fn compile_with(builder: StylesheetBuilder, declarations: &str) -> Result<Stylesheet> {
    builder.compile(&document("main.xsl", &sheet(declarations)).root())
}

/// The serialized principal result for a source.
pub fn run(declarations: &str, source: &str) -> Result<String> {
    let sheet = compile(declarations)?;
    let source = document("in.xml", source);
    Transformation::new(&sheet).source(source.root()).run().into_result()?.principal().serialize()
}

#[track_caller]
pub fn gives(declarations: &str, source: &str, expected: &str) {
    match run(declarations, source) {
        Ok(found) => assert_eq!(found, expected, "{declarations}"),
        Err(e) => panic!("{e}\n{declarations}"),
    }
}

/// The same for the content of a template for the document node.
#[track_caller]
pub fn yields(content: &str, source: &str, expected: &str) {
    gives(&format!("<xsl:template match='/'>{content}</xsl:template>"), source, expected);
}

/// The stylesheet cannot be compiled, or the transformation fails.
#[track_caller]
pub fn fails(declarations: &str, source: &str, code: &str) {
    match run(declarations, source) {
        Ok(found) => panic!("expected {code}, got {found}\n{declarations}"),
        Err(e) => assert!(e.is(code), "expected {code}, got {e}\n{declarations}"),
    }
}

#[track_caller]
pub fn refuses(content: &str, source: &str, code: &str) {
    fails(&format!("<xsl:template match='/'>{content}</xsl:template>"), source, code);
}

/// The stylesheet cannot be compiled.
#[track_caller]
pub fn invalid(declarations: &str, code: &str) {
    match compile(declarations) {
        Ok(_) => panic!("expected {code}\n{declarations}"),
        Err(e) => assert!(e.is(code), "expected {code}, got {e}\n{declarations}"),
    }
}

pub fn local(name: &str) -> QName {
    QName::local(name)
}

pub fn f(name: &str) -> QName {
    QName::new(Some("urn:f"), name)
}
