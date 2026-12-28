//! XQuery together with the other languages.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use nimloth::xquery::{Execution, ModuleFunction, Query};
use nimloth::xslt::{Stylesheet, TransformFunction, Transformation};
use nimloth::{Document, ErrorCategory, Resources, Schema, XPath};

const MODULE: &str = "module namespace n = 'urn:n'; declare function n:f($x) { <a>{$x}</a> };";

fn resources() -> Arc<Resources> {
    let mut resources = Resources::new();
    let loader = ModuleFunction::of(Query::builder().module("urn:n", None, MODULE));
    resources.set_module_loader(Some(Arc::new(loader)));
    resources.set_transformer(Some(Arc::new(TransformFunction::new())));
    Arc::new(resources)
}

const LOAD: &str = "load-xquery-module('urn:n')?functions(QName('urn:n', 'f'))?1(5)";

#[test]
fn modules_from_xpath() {
    let compiled = XPath::compile(&format!("string({LOAD})")).unwrap();
    let result = compiled.context().resources(resources()).evaluate().unwrap();
    assert_eq!(result.first().unwrap().string_value().unwrap(), "5");
    // Without a loader there is no such function.
    let error = compiled.context().evaluate().unwrap_err();
    assert!(error.is("FOQM0006"), "{error}");
}

#[test]
fn modules_from_stylesheets() {
    let sheet = format!(
        "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>\
         <xsl:template name='xsl:initial-template'><o><xsl:copy-of select=\"{LOAD}\"/></o></xsl:template></xsl:stylesheet>"
    );
    let sheet = Stylesheet::builder().compile(&Document::parse(&sheet).unwrap().root()).unwrap();
    let results = Transformation::new(&sheet).resources(resources()).run().into_result().unwrap();
    let text = results.principal().serialize().unwrap();
    assert!(text.ends_with("<o><a>5</a></o>"), "{text}");
}

#[test]
fn stylesheets_from_queries() {
    let query = "let $sheet := document { <xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>\
                   <xsl:template match='a'><b><xsl:value-of select='.'/></b></xsl:template></xsl:stylesheet> } \
                 return transform(map { 'stylesheet-node': $sheet, 'source-node': document { <a>1</a> } })?output";
    let query = Query::builder().resources(resources()).compile(query).unwrap();
    let result = Execution::new(&query).resources(resources()).run().unwrap();
    assert_eq!(result.serialize().unwrap(), "<b>1</b>");
}

/// The line that `catch` gives is one of the module that it gives.
#[test]
fn places_of_errors_from_stylesheets() {
    let sheet = "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform' xmlns:f='urn:f'>\n\
        <xsl:function name='f:get' visibility='public'>\n<xsl:sequence select='function($x) { 1 idiv $x }'/></xsl:function>\n\
        </xsl:stylesheet>";
    let mut resources = Resources::new();
    resources.add_text("http://example.com/s.xsl", sheet.as_bytes().to_vec());
    resources.set_transformer(Some(Arc::new(TransformFunction::new())));
    let resources = Arc::new(resources);
    let query = "let $f := transform(map { 'stylesheet-location': 'http://example.com/s.xsl', 'delivery-format': 'raw',
          'initial-function': QName('urn:f', 'get'), 'function-params': [] })?output
        let $own := function($x) {\n 1 idiv $x }
        for $f in ($f, $own) return try { $f(0) } catch * {
          string-join(($err:code ! local-name-from-QName(.), $err:module, $err:line-number, $err:column-number), ' ') }";
    let query =
        Query::builder().base_uri("http://example.com/q.xq").resources(Arc::clone(&resources)).compile(query).unwrap();
    let result = Execution::new(&query).resources(resources).run().unwrap();
    let expected = "FOAR0001 http://example.com/s.xsl 3 FOAR0001 http://example.com/q.xq 4 2";
    assert_eq!(result.serialize().unwrap(), expected);
}

#[test]
fn typed_documents() {
    let schema = Schema::builder()
        .schema(
            &Document::parse(
                "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:element name='r'><xs:complexType><xs:sequence>\
                 <xs:element name='d' type='xs:date' maxOccurs='9'/></xs:sequence></xs:complexType></xs:element></xs:schema>",
            )
            .unwrap(),
        )
        .build()
        .unwrap();
    let source = Document::parse("<r><d>2024-03-01</d><d>2023-05-01</d></r>").unwrap();
    let source = schema.validate(&source).unwrap();
    let text = "for $d in /schema-element(r)/d order by $d return <y>{year-from-date($d)}</y>";
    let query = Query::builder().scope(schema.as_xsd()).compile(text).unwrap();
    let run = |document: &Document| Execution::new(&query).source(document.root()).run().and_then(|r| r.serialize());
    assert_eq!(run(&source).unwrap(), "<y>2023</y><y>2024</y>");
}

#[test]
fn results_outlive_the_query() {
    let value = {
        let query = Query::parse("declare variable $f := 3; function($x) { $x * $f }, <a><b/></a>").unwrap();
        Execution::new(&query).run().unwrap().into_value()
    };
    let call = XPath::builder().variable("v").unwrap().compile("($v[1])(5), name($v[2]/*)").unwrap();
    let result = call.context().variable("v", value).unwrap().evaluate().unwrap();
    let texts: Vec<_> = result.iter().map(|i| i.string_value().unwrap()).collect();
    assert_eq!(texts, ["15", "b"]);
}

#[test]
fn maps_share_their_entries() {
    // 200,000 changes of a large map that is kept: without sharing this
    // would copy 10^10 entries.
    let query = "let $m := map:merge((1 to 100000) ! map:entry(., .)) \
                 return sum((1 to 100000) ! (map:size(map:put($m, -., 1)) - map:size(map:remove($m, .))))";
    let result = XPath::compile(query).unwrap().evaluate_without_context().unwrap();
    assert_eq!(result.first().unwrap().string_value().unwrap(), "200000");
}

#[test]
fn step_limits_reach_into_modules() {
    let query = "load-xquery-module('urn:n')?functions(QName('urn:n', 'f'))?1(1 to 100000000)";
    let query = Query::builder().resources(resources()).compile(query).unwrap();
    let limits = nimloth::EvaluationLimits::default().max_steps(100_000);
    let error = Execution::new(&query).resources(resources()).limits(limits).run().unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit, "{error}");
}
