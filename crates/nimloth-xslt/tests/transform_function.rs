//! `fn:transform` (F&O 3.1 §16.3.2), and functions that leave their
//! transformation.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use std::sync::{Arc, Mutex};

use common::{document, f, sheet};
use nimloth_functions::{EvaluationLimits, Resources};
use nimloth_xdm::{ErrorCategory, Result, Sequence};
use nimloth_xpath::{DynamicContext, StaticContext, compile};
use nimloth_xslt::{Stylesheet, TransformFunction, Transformation};

const MAIN: &str = "<xsl:param name='p' select='0'/><xsl:param name='s' static='yes' select='0'/>\
    <xsl:mode name='m'/><xsl:template match='/'>root{$p}{$s}</xsl:template><xsl:template match='/' mode='m'>mode</xsl:template>\
    <xsl:template match='.[. instance of xs:integer]'>int{.}</xsl:template>\
    <xsl:template name='t'><xsl:param name='a'/><xsl:param name='b' tunnel='yes'/><a x='{$a}{$b}'/></xsl:template>\
    <xsl:template name='more'><xsl:result-document href='sub/x.xml'><x/></xsl:result-document></xsl:template>\
    <xsl:template name='says'><xsl:message>hello</xsl:message><xsl:assert test='0'/></xsl:template>\
    <xsl:template name='uses'>{doc('http://example.com/d.xml')/*/name()}</xsl:template>\
    <xsl:function name='f:add' visibility='public'><xsl:param name='a'/><xsl:param name='b'/><xsl:sequence select='$a + $b + $p'/></xsl:function>\
    <xsl:function name='f:closure' visibility='public'><xsl:param name='a'/><xsl:sequence select='function($x) { $x + $a + $p }, f:add#2, map { 1: f:add(?, 1) }'/></xsl:function>";

fn context(trace: &Arc<Mutex<Vec<String>>>) -> DynamicContext {
    let mut resources = Resources::new();
    resources.add_text("http://example.com/main.xsl", sheet(MAIN).into_bytes());
    resources.add_document("http://example.com/main.xsl", document("main.xsl", &sheet(MAIN)));
    resources.add_document("http://example.com/d.xml", document("d.xml", "<d/>"));
    let package = sheet("<xsl:template name='xsl:initial-template' visibility='public'>package</xsl:template>")
        .replace("<xsl:stylesheet ", "<xsl:package name='urn:p' package-version='2.1' ")
        .replace("</xsl:stylesheet>", "</xsl:package>");
    let function = TransformFunction::new().package(document("p.xsl", &package).root());
    resources.set_transformer(Some(Arc::new(function)));
    let mut context = DynamicContext::new();
    context.set_resources(Arc::new(resources));
    let trace = Arc::clone(trace);
    context.set_trace(Some(Arc::new(move |value: &Sequence, label: Option<&str>| {
        let text = value.iter().map(|i| i.string_value().unwrap_or_default()).collect::<String>();
        trace.lock().unwrap().push(format!("{}:{text}", label.unwrap_or_default()));
    })));
    context
}

/// Evaluates an expression where `$o` stands for the stylesheet and a source.
fn evaluate(expression: &str, context: &DynamicContext) -> Result<String> {
    let mut statics = StaticContext::new();
    statics.set_base_uri(Some("http://example.com/"));
    statics.declare_namespace("f", "urn:f").unwrap();
    let text = format!(
        "let $o := map {{ 'stylesheet-location': 'main.xsl' }}, $d := parse-xml('<r/>'), $q := QName('', ?) return {expression}"
    );
    let value = compile(&text, &statics)?.evaluate(context)?;
    Ok(value.iter().map(|i| i.string_value().unwrap_or_else(|_| "?".to_owned())).collect::<Vec<_>>().join(" "))
}

fn options(more: &str) -> String {
    format!("transform(map:merge(($o, map {{ {more} }})))")
}

#[track_caller]
fn gives(expression: &str, expected: &str) {
    match evaluate(expression, &context(&Arc::default())) {
        Ok(found) => assert_eq!(found, expected, "{expression}"),
        Err(e) => panic!("{e}\n{expression}"),
    }
}

#[track_caller]
fn fails(expression: &str, code: &str) {
    match evaluate(expression, &context(&Arc::default())) {
        Ok(found) => panic!("expected {code}, got {found}\n{expression}"),
        Err(e) => assert!(e.is(code), "expected {code}, got {e}\n{expression}"),
    }
}

#[test]
fn where_stylesheets_come_from() {
    gives(&format!("{}?output", options("'source-node': $d")), "root00");
    gives("transform(map { 'stylesheet-node': doc('main.xsl'), 'source-node': $d })?output", "root00");
    gives("transform(map { 'stylesheet-text': unparsed-text('main.xsl'), 'source-node': $d })?output", "root00");
    gives("transform(map { 'package-name': 'urn:p', 'package-version': '2.*' })?output", "package");
    fails("transform(map { 'package-name': 'urn:p', 'package-version': '3' })?output", "FOXT0002");
    fails("transform(map { 'package-name': 'urn:x' })", "FOXT0002");
    fails("transform(map { })", "FOXT0002");
    fails(&options("'stylesheet-text': '<a/>'"), "FOXT0002");
    fails("transform(map { 'stylesheet-location': 'none.xsl' })", "FOXT0002");
    fails("transform(map { 'stylesheet-text': '<a/>' })", "XTSE0150");
    fails("transform(map { 'stylesheet-text': '<a' })", "FOXT0003");
    fails("transform(1)", "XPTY0004");
    fails("transform(map { 'stylesheet-text': 1 })", "XPTY0004");
}

#[test]
fn processors() {
    let property = |name: &str, value: &str| {
        options(&format!(
            "'source-node': $d, 'requested-properties': map {{ QName('http://www.w3.org/1999/XSL/Transform', '{name}'): {value} }}"
        ))
    };
    fails(&options("'xslt-version': 4.0, 'source-node': $d"), "FOXT0001");
    gives(&format!("{}?output", options("'xslt-version': 2.0, 'source-node': $d")), "root00");
    gives(&format!("{}?output", property("is-schema-aware", "true()")), "root00");
    gives(&format!("{}?output", property("supports-streaming", "'yes'")), "root00");
    gives(&format!("{}?output", property("supports-streaming", "false()")), "root00");
    fails(&property("supports-namespace-axis", "'no'"), "FOXT0001");
    // The property is what was asked for, unless the host has documents in memory only.
    let asking = |value: &str| {
        let sheet = "<xsl:stylesheet version=\"3.0\" xmlns:xsl=\"http://www.w3.org/1999/XSL/Transform\"><xsl:template name=\"xsl:initial-template\"><xsl:sequence select=\"system-property(''xsl:supports-streaming'')\"/></xsl:template></xsl:stylesheet>";
        format!("transform(map {{ 'delivery-format': 'raw', 'stylesheet-text': '{sheet}' {value} }})?output")
    };
    let requested = |value: &str| {
        asking(&format!(
            ", 'requested-properties': map {{ QName('http://www.w3.org/1999/XSL/Transform', 'supports-streaming'): {value} }}"
        ))
    };
    gives(&asking(""), "no");
    gives(&requested("true()"), "yes");
    gives(&requested("'no'"), "no");
    let host = |claim: bool| {
        let mut resources = Resources::new();
        resources.set_transformer(Some(Arc::new(TransformFunction::new().claim_streaming(claim))));
        let mut context = DynamicContext::new();
        context.set_resources(Arc::new(resources));
        evaluate(&requested("'yes'"), &context)
    };
    assert_eq!(host(true).unwrap(), "yes");
    assert!(host(false).unwrap_err().is("FOXT0001"));
}

#[test]
fn starting_points() {
    gives(&format!("{}?output", options("'source-node': $d, 'initial-mode': $q('m')")), "mode");
    gives(&format!("{}?output", options("'initial-match-selection': (1, 2)")), "int1int2");
    gives(
        &format!(
            "{}?output/a/string(@x)",
            options(
                "'initial-template': $q('t'), 'template-params': map { $q('a'): 1 }, 'tunnel-params': map { $q('b'): 2 }"
            )
        ),
        "12",
    );
    gives(
        &format!(
            "{}?output",
            options(
                "'initial-function': QName('urn:f', 'add'), 'function-params': [2, 3], 'stylesheet-params': map { $q('p'): 10 }, 'delivery-format': 'raw'"
            )
        ),
        "15",
    );
    gives(
        &format!(
            "{}?output",
            options("'source-node': $d, 'stylesheet-params': map { $q('p'): 4 }, 'static-params': map { $q('s'): 5 }")
        ),
        "root45",
    );
    fails(&options("'initial-function': QName('urn:f', 'add')"), "FOXT0002");
    fails(&options("'initial-function': QName('urn:f', 'none'), 'function-params': []"), "XTDE0041");
    fails(&options("'initial-mode': $q('m'), 'initial-template': $q('t')"), "FOXT0002");
    fails(&options("'source-node': $d, 'initial-match-selection': 1"), "FOXT0002");
    fails(&options("'stylesheet-params': map { 'p': 1 }, 'source-node': $d"), "FOXT0002");
}

#[test]
fn delivery() {
    let t = "'initial-template': $q('t')";
    gives(&format!("{}?output instance of document-node()", options(t)), "true");
    gives(&format!("{}?output", options(&format!("{t}, 'delivery-format': 'serialized'"))), "<a x=\"\"/>");
    gives(&format!("{}?output instance of element(a)", options(&format!("{t}, 'delivery-format': 'raw'"))), "true");
    gives(
        &format!(
            "{}?output",
            options(&format!(
                "{t}, 'delivery-format': 'serialized', 'serialization-params': map {{ 'omit-xml-declaration': false(), 'encoding': 'US-ASCII' }}"
            ))
        ),
        "<?xml version=\"1.0\" encoding=\"US-ASCII\"?><a x=\"\"/>",
    );
    fails(&options(&format!("{t}, 'delivery-format': 'other'")), "FOXT0002");
    let more = "'initial-template': $q('more'), 'base-output-uri': 'http://example.com/out/main.xml'";
    gives(&format!("map:keys({})", options(more)), "http://example.com/out/sub/x.xml");
    gives(
        &format!("{}?*/x/name()", options(&format!("{more}, 'post-process': function($uri, $value) {{ $value }}"))),
        "x",
    );
    gives(
        &format!(
            "{}?*",
            options(&format!("{more}, 'post-process': function($uri, $value) {{ count($value) || $uri }}"))
        ),
        "1http://example.com/out/sub/x.xml",
    );
}

#[test]
fn messages_and_assertions() {
    let trace = Arc::default();
    let context = context(&trace);
    evaluate(&options("'initial-template': $q('says')"), &context).unwrap();
    assert_eq!(*trace.lock().unwrap(), ["xsl:message:hello"]);
    evaluate(&options("'initial-template': $q('says'), 'enable-messages': false()"), &context).unwrap();
    assert_eq!(trace.lock().unwrap().len(), 1);
    fails(&options("'initial-template': $q('says'), 'enable-assertions': true()"), "XTMM9001");
}

#[test]
fn the_same_documents_and_limits() {
    gives(&format!("{}?output", options("'initial-template': $q('uses')")), "d");
    let mut limited = context(&Arc::default());
    limited.set_limits(EvaluationLimits { max_steps: 2_000, ..EvaluationLimits::default() });
    let endless = "transform(map { 'stylesheet-text': '<a xsl:version=\"3.0\" b=\"{count((1 to 100000) ! (. + 1))}\" xmlns:xsl=\"http://www.w3.org/1999/XSL/Transform\"/>', 'source-node': $d })";
    let e = evaluate(endless, &limited).unwrap_err();
    assert_eq!(e.category(), ErrorCategory::Limit, "{e}");
    // Without a transformer the function is there, but not enabled.
    assert!(
        evaluate("transform(map { 'stylesheet-text': '<a/>' })", &DynamicContext::new()).unwrap_err().is("FOXT0004")
    );
}

#[test]
fn functions_that_leave() {
    let call = options(
        "'initial-function': QName('urn:f', 'closure'), 'function-params': [100], 'stylesheet-params': map { $q('p'): 1000 }, 'delivery-format': 'raw'",
    );
    gives(
        &format!("let $r := {call}?output return ($r[1](1), $r[2](1, 2), $r[3](1)(5), function-arity($r[2]))"),
        "1101 1003 1006 2",
    );
    gives(&format!("{call}?output[2] => function-name() => local-name-from-QName()"), "add");
    fails(&format!("{call}?output[2](1, 'x')"), "XPTY0004");
    // Also in both directions.
    let sheet = Stylesheet::parse(&sheet(
        "<xsl:param name='g' select='7'/><xsl:function name='f:g' visibility='public'><xsl:param name='h'/><xsl:sequence select='$h(1) + $g'/></xsl:function>",
    ))
    .unwrap();
    let result = Transformation::new(&sheet)
        .initial_function(
            f("g"),
            vec![
                compile("function($x) { $x + 1 }", &StaticContext::new())
                    .unwrap()
                    .evaluate(&DynamicContext::new())
                    .unwrap(),
            ],
        )
        .run();
    assert_eq!(result.into_result().unwrap().principal().serialize().unwrap(), "9");
}

#[test]
fn transformations_in_transformations() {
    let nested = sheet(
        "<xsl:param name='text'/><xsl:param name='n'/><xsl:template name='xsl:initial-template'><xsl:sequence select='if ($n = 0) then \"end\" else \
         transform(map { \"stylesheet-text\": $text, \"stylesheet-params\": map { QName(\"\", \"text\"): $text, QName(\"\", \"n\"): $n - 1 }})?output'/></xsl:template>",
    );
    let run = |depth: i64| {
        let sheet = Stylesheet::parse(&nested).unwrap();
        let value = |v| Sequence::one(nimloth_xdm::Item::Atomic(v));
        let run = Transformation::new(&sheet)
            .parameter(common::local("text"), value(nimloth_xdm::AtomicValue::string(nested.clone())))
            .parameter(common::local("n"), value(nimloth_xdm::AtomicValue::integer(depth)))
            .run();
        run.into_result().and_then(|r| r.principal().serialize())
    };
    assert_eq!(run(5).unwrap(), "end");
    assert_eq!(run(40).unwrap_err().category(), ErrorCategory::Limit);
}
