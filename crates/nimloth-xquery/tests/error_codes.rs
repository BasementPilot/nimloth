//! One example for each error code that no other test of this crate needs.
//! `tests/integration/tests/error_codes_listed.rs` checks that none is missing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;

use common::{gives, refused, run_with};
use nimloth_functions::Resources;
use nimloth_xquery::Query;

fn with(files: &[(&str, &str)], query: &str) -> Result<String, nimloth_xdm::Error> {
    let mut resources = Resources::new();
    for (name, text) in files {
        resources.add_text(&format!("http://example.com/{name}"), text.as_bytes().to_vec());
    }
    run_with(Query::builder().base_uri("http://example.com/main.xq").resources(Arc::new(resources)), query)
}

#[track_caller]
fn fails_with(files: &[(&str, &str)], query: &str, code: &str) {
    match with(files, query) {
        Ok(found) => panic!("{query}: {found} instead of {code}"),
        Err(e) => assert!(e.is(code), "{query}: {e} instead of {code}"),
    }
}

#[test]
fn schemas_that_cannot_be_imported() {
    let schema = |content: &str| {
        format!("<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' targetNamespace='urn:s'>{content}</xs:schema>")
    };
    let (a, b) = (schema("<xs:element name='a'/>"), schema("<xs:element name='b'/>"));
    let import =
        "import schema namespace s = 'urn:s' at 'a.xsd', 'b.xsd'; validate { <s:b/> } instance of schema-element(s:b)";
    assert_eq!(with(&[("a.xsd", &a), ("b.xsd", &b)], import).unwrap(), "true");
    let again = schema("<xs:element name='a' type='xs:int'/>");
    fails_with(&[("a.xsd", &a), ("b.xsd", &again)], import, "XQST0035");
    let wrong = schema("<xs:element name='b' type='xs:none'/>");
    fails_with(&[("a.xsd", &a), ("b.xsd", &wrong)], import, "XQST0012");
}

#[test]
fn library_modules() {
    let import = "import module namespace m = 'urn:m' at 'm.xq'; $m:a";
    let module = |prolog: &str| format!("module namespace m = 'urn:m'; {prolog} declare variable $m:a := 1;");
    assert_eq!(with(&[("m.xq", &module("declare context item external;"))], import).unwrap(), "1");
    fails_with(&[("m.xq", &module("declare context item := 1;"))], import, "XQST0113");
    let option = "declare option output:indent 'yes';";
    let option = format!("declare namespace output = 'http://www.w3.org/2010/xslt-xquery-serialization'; {option}");
    fails_with(&[("m.xq", &module(&option))], import, "XQST0108");
}

#[test]
fn parameter_documents() {
    let query = "declare namespace output = 'http://www.w3.org/2010/xslt-xquery-serialization'; \
                 declare option output:parameter-document 'p.xml'; <a/>";
    let parameters = |content: &str| {
        format!(
            "<output:serialization-parameters xmlns:output='http://www.w3.org/2010/xslt-xquery-serialization'>{content}</output:serialization-parameters>"
        )
    };
    let good = parameters("<output:omit-xml-declaration value='no'/>");
    assert!(with(&[("p.xml", &good)], query).unwrap().starts_with("<?xml"));
    let twice = parameters("<output:indent value='no'/><output:indent value='no'/>");
    fails_with(&[("p.xml", &twice)], query, "XQST0115");
}

#[test]
fn names_of_types() {
    gives("<a/> instance of element()", "true");
    refused("<a/> instance of element(*, none)", "XPST0008");
}
