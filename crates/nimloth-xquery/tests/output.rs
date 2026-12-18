//! Serialization of results (XQuery 3.1 §2.2.4) and `fn:load-xquery-module`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;

use common::{gives, plain, refused, run_with};
use nimloth_functions::Resources;
use nimloth_xml::{OutputParams, ParseOptions, parse_str};
use nimloth_xquery::{Execution, Query};

const OUTPUT: &str = "declare namespace output = 'http://www.w3.org/2010/xslt-xquery-serialization'; ";

#[track_caller]
fn written(options: &str, body: &str, expected: &str) {
    let options: String = options
        .split(' ')
        .filter_map(|o| o.split_once('='))
        .map(|(name, value)| format!("declare option output:{name} '{value}'; "))
        .collect();
    gives(&format!("{OUTPUT}{options}{body}"), expected);
}

#[test]
fn options() {
    gives("<a>ä</a>, 1, 2", "<a>ä</a>1 2");
    written("method=text", "<a>x &amp; y</a>, 1", "x & y1");
    written("method=json", "map { 'a': [1, true(), ()] }", "{\"a\":[1,true,null]}");
    written("method=adaptive", "map { 'a': <b/> }, attribute x { 1 }, 'q'", "map{\"a\":<b/>}\nx=\"1\"\n\"q\"");
    written(
        "method=html version=5.0",
        "<html><br/><p hidden='hidden'/></html>",
        "<!DOCTYPE html><html><br><p hidden></p></html>",
    );
    written("item-separator=,", "1, 2, <a/>", "1,2,<a/>");
    written("indent=yes", "<a><b/></a>", "<a>\n  <b/>\n</a>");
    written("omit-xml-declaration=no", "<a/>", "<?xml version=\"1.0\" encoding=\"UTF-8\"?><a/>");
    written("standalone=yes", "<a/>", "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><a/>");
    written("doctype-system=a.dtd", "<a/>", "<!DOCTYPE a SYSTEM \"a.dtd\"><a/>");
    written("cdata-section-elements=b", "<a><b>&lt;</b>&lt;</a>", "<a><b><![CDATA[<]]></b>&lt;</a>");
    // The prefixes are those of the query.
    gives(
        &format!(
            "declare namespace p = 'urn:p'; {OUTPUT}declare option output:cdata-section-elements 'p:b'; <a><p:b>&lt;</p:b></a>"
        ),
        "<a><p:b xmlns:p=\"urn:p\"><![CDATA[<]]></p:b></a>",
    );
    // Other options mean nothing.
    gives("declare namespace x = 'urn:x'; declare option x:y 'z'; declare option own 'z'; 1", "1");
    let refused = |options: &str, code: &str| refused(&format!("{OUTPUT}{options} 1"), code);
    refused("declare option output:indent 'maybe';", "SEPM0016");
    refused("declare option output:none 'x';", "XQST0109");
    refused("declare option output:normalization-form 'x';", "SESU0011");
    refused("declare option output:indent 'yes'; declare option output:indent 'yes';", "XQST0110");
    refused("declare option output:parameter-document 'none.xml';", "XQST0119");
    refused("declare option p:indent 'yes';", "XPST0081");
}

#[test]
fn parameter_documents() {
    let text = "<output:serialization-parameters xmlns:output='http://www.w3.org/2010/xslt-xquery-serialization'>\
                <output:method value='text'/><output:item-separator value='-'/></output:serialization-parameters>";
    let mut resources = Resources::new();
    resources.add_document("http://example.com/p.xml", parse_str(text, &ParseOptions::default()).unwrap());
    let builder = Query::builder().base_uri("http://example.com/q").resources(Arc::new(resources));
    let options = format!("{OUTPUT}declare option output:parameter-document 'p.xml'; ");
    assert_eq!(run_with(builder.clone(), &format!("{options}<a>1</a>, <a>2</a>")).unwrap(), "1-2");
    // What the query says itself counts more.
    let query = format!("{options}declare option output:method 'xml'; <a>1</a>, <a>2</a>");
    assert_eq!(run_with(builder, &query).unwrap(), "<a>1</a>-<a>2</a>");
}

#[test]
fn defaults_of_the_host() {
    let params = OutputParams { omit_xml_declaration: false, item_separator: Some("|".to_owned()), ..plain() };
    let builder = Query::builder().output(params);
    let found = run_with(builder.clone(), "1, 2").unwrap();
    assert_eq!(found, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>1|2");
    let query = format!("{OUTPUT}declare option output:omit-xml-declaration 'yes'; 1, 2");
    assert_eq!(run_with(builder, &query).unwrap(), "1|2");
}

#[test]
fn bytes_in_the_encoding() {
    let query = format!("{OUTPUT}declare option output:encoding 'ISO-8859-1'; '\u{E4}\u{20AC}'");
    let query = Query::parse(&query).unwrap();
    let result = Execution::new(&query).run().unwrap();
    assert_eq!(result.to_bytes().unwrap(), b"\xE4&#x20AC;");
    assert_eq!(result.value().len(), 1);
}

const MODULE: &str = "module namespace m = 'urn:m'; declare variable $m:e as xs:integer external; \
    declare variable $m:v := $m:e * 2; declare function m:f($x) { $x + $m:v }; declare %private function m:p() { 1 }; \
    declare function m:g() { function($y) { $y + $m:v } }; declare function m:node() { <n/> };";

fn load(query: &str) -> Result<String, nimloth_xdm::Error> {
    run_with(Query::builder().module("urn:m", Some("http://example.com/m"), MODULE), query)
}

#[test]
fn load_xquery_module() {
    let load_it = "let $q := QName('urn:m', ?) let $m := load-xquery-module('urn:m', map { 'variables': map { $q('e'): 5 } }) return ";
    for (query, expected) in [
        ("$m?variables($q('v'))", "10"),
        ("$m?functions($q('f'))?1(1)", "11"),
        // Functions work outside of the call that loaded them.
        ("$m?functions($q('g'))?0()(2)", "12"),
        ("exists($m?functions($q('p')))", "false"),
        ("$m?functions($q('node'))?0()", "<n/>"),
        ("map:size($m?functions)", "3"),
        ("function-name($m?functions($q('f'))?1) eq $q('f')", "true"),
    ] {
        let query = format!("{load_it}{query}");
        assert_eq!(load(&query).map_err(|e| e.to_string()).as_deref(), Ok(expected), "{query}");
    }
    for (query, code) in [
        ("load-xquery-module('')", "FOQM0001"),
        ("load-xquery-module('urn:none')", "FOQM0002"),
        ("load-xquery-module('urn:m')", "XPDY0002"),
        ("load-xquery-module('urn:m', map { 'variables': map { QName('urn:m', 'e'): 'x' } })", "FOQM0005"),
        ("load-xquery-module('urn:m', map { 'variables': map { 'e': 'x' } })", "XPTY0004"),
        ("load-xquery-module('urn:m', map { 'xquery-version': 4.0 })", "FOQM0006"),
        ("load-xquery-module('urn:m', map { 'vendor-options': map { 'a': 1 } })", "XPTY0004"),
    ] {
        let error = load(query).expect_err(query);
        assert!(error.is(code), "{query}: {error}");
    }
    let broken = Query::builder().module("urn:b", None, "module namespace b = 'urn:b'; declare variable $b:x := ;");
    let error = run_with(broken, "load-xquery-module('urn:b')").unwrap_err();
    assert!(error.is("FOQM0003"), "{error}");
}
