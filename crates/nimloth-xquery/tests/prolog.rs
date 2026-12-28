//! Prologs, modules and schemas (XQuery 3.1 §4).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;

use common::{fails, gives, refused, run, run_with};
use nimloth_functions::Resources;
use nimloth_xdm::{AtomicValue, Item, QName, Sequence};
use nimloth_xml::{ParseOptions, parse_str};
use nimloth_xquery::{Execution, Query, QueryBuilder};

#[test]
fn versions() {
    gives("xquery version '3.1'; 1", "1");
    gives("xquery version \"1.0\" encoding 'utf-8'; 1", "1");
    gives("xquery encoding 'utf-8'; 1", "1");
    refused("xquery version '4.0'; 1", "XQST0031");
    refused("xquery version '3.1' encoding 'u t f'; 1", "XQST0087");
}

#[test]
fn setters() {
    for (declaration, code) in [
        ("boundary-space strip", "XQST0068"),
        ("default collation 'http://www.w3.org/2005/xpath-functions/collation/codepoint'", "XQST0038"),
        ("base-uri 'http://example.com/'", "XQST0032"),
        ("construction strip", "XQST0067"),
        ("ordering ordered", "XQST0065"),
        ("default order empty least", "XQST0069"),
        ("copy-namespaces preserve, inherit", "XQST0055"),
        ("default element namespace 'urn:a'", "XQST0066"),
        ("default function namespace 'urn:a'", "XQST0066"),
        ("namespace p = 'urn:p'", "XQST0033"),
        ("default decimal-format NaN = 'x'", "XQST0111"),
        ("variable $x := 1", "XQST0049"),
        ("function local:f() { 1 }", "XQST0034"),
        ("context item := 1", "XQST0099"),
    ] {
        assert!(Query::parse(&format!("declare {declaration}; 1")).is_ok(), "{declaration}");
        refused(&format!("declare {declaration}; declare {declaration}; 1"), code);
    }
    gives("declare base-uri 'http://example.com/a/'; resolve-uri('b')", "http://example.com/a/b");
    gives(
        "declare default collation 'http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive'; 'a' = 'A'",
        "true",
    );
    gives("declare default function namespace 'http://www.w3.org/2005/xpath-functions/math'; pi() > 3", "true");
    gives(
        "declare decimal-format local:d decimal-separator = ',' grouping-separator = '.'; format-number(1234.5, '#.##0,0', 'local:d')",
        "1.234,5",
    );
    refused("declare default collation 'urn:none'; 1", "XQST0038");
    refused("declare namespace xml = 'urn:p'; 1", "XQST0070");
    refused("declare decimal-format local:d digit = 'ab'; 1", "XQST0097");
    refused("declare decimal-format local:d decimal-separator = ','; 1", "XQST0098");
    refused("declare decimal-format local:d digit = '#' digit = '#'; 1", "XQST0114");
    // Setters come before variables and functions.
    refused("declare variable $x := 1; declare boundary-space strip; 1", "XPST0003");
}

#[test]
fn variables() {
    gives("declare variable $x := $y + 1; declare variable $y := 1; $x", "2");
    gives("declare variable $x as xs:integer := 1; $x", "1");
    gives("declare variable $x external := 5; $x", "5");
    gives("declare variable $x := local:f(); declare function local:f() { 3 }; $x", "3");
    gives("declare variable $x := error(); 1", "1");
    gives("declare %private variable $x := 1; $x", "1");
    fails("declare variable $x external; $x", "XPDY0002");
    fails("declare variable $x as xs:string := 1 + 1; $x", "XPTY0004");
    fails("declare variable $x := local:f(); declare function local:f() { $x }; $x", "XQDY0054");
    fails("declare variable $x := $y; declare variable $y := $x; $x", "XQDY0054");
    // What fails in a variable is not caught where it is used.
    fails("declare variable $x := 1 div 0; try { $x } catch * { 2 }", "FOAR0001");
    refused("declare variable $x := $x; 1", "XPST0008");
    refused("declare %public %private variable $x := 1; $x", "XQST0116");
    refused("$x", "XPST0008");
}

#[test]
fn functions() {
    gives(
        "declare function local:f($n as xs:integer) as xs:integer { if ($n = 0) then 0 else local:f($n - 1) }; local:f(100)",
        "0",
    );
    gives(
        "declare function local:f($a) { $a }; declare function local:f($a, $b) { $b }; local:f(1), local:f(1, 2)",
        "1 2",
    );
    gives("declare function local:f($a as xs:double) { $a instance of xs:double }; local:f(<a>1</a>)", "true");
    gives("declare function local:f($a) { $a + 1 }; (1, 2) ! local:f#1(.), for-each((1, 2), local:f(?))", "2 3 2 3");
    gives(
        "declare function local:even($n) { $n = 0 or local:odd($n - 1) }; declare function local:odd($n) { $n != 0 and local:even($n - 1) }; local:even(10)",
        "true",
    );
    gives("declare namespace a = 'urn:a'; declare %a:x('y', 1) %public function local:f() { 1 }; local:f()", "1");
    fails("declare function local:f() as xs:string { 1 }; local:f()", "XPTY0004");
    fails("declare function local:f() { . }; <a/>/local:f()", "XPDY0002");
    refused("declare function local:f($a, $a) { 1 }; 1", "XQST0039");
    refused("declare function f() { 1 }; 1", "XQST0045");
    refused("declare function fn:f() { 1 }; 1", "XQST0045");
    refused("declare default function namespace ''; declare function f() { 1 }; f()", "XQST0060");
    refused("declare function local:f() external; 1", "XPST0017");
    refused("declare function local:f() { $x }; 1", "XPST0008");
    refused("declare %public %public function local:f() { 1 }; 1", "XQST0106");
    refused("declare %fn:x function local:f() { 1 }; 1", "XQST0045");
    refused("local:g()", "XPST0017");
    refused("declare function local:f() { 1 }; local:f(1)", "XPST0017");
}

#[test]
fn context_item() {
    gives("declare context item := 5; . + 1", "6");
    gives("declare context item as xs:integer external := 5; .", "5");
    gives("declare variable $x := . + 1; declare context item := 1; $x", "2");
    fails("declare context item as xs:string := 5; .", "XPTY0004");
    fails("declare context item external; .", "XPDY0002");
    fails("declare context item := $x; declare variable $x := .; .", "XQDY0054");
    let query = Query::parse("declare context item as element(a) external; name(.)").unwrap();
    let item = |xml: &str| parse_str(xml, &ParseOptions::default()).unwrap().root().children().next().map(Item::Node);
    assert_eq!(Execution::new(&query).context_item(item("<a/>")).run().unwrap().serialize().unwrap(), "a");
    assert!(Execution::new(&query).context_item(item("<b/>")).run().unwrap_err().is("XPTY0004"));
}

#[test]
fn external_variables() {
    let query = "declare variable $n as xs:integer external; declare variable $o external := $n * 2; ($n, $o)";
    let query = Query::parse(query).unwrap();
    let names: Vec<_> = query.external_variables().map(|(name, has_value)| (name.lexical(), has_value)).collect();
    assert_eq!(names, [("n".to_owned(), false), ("o".to_owned(), true)]);
    let one = |value: AtomicValue| Sequence::one(Item::Atomic(value));
    let run = |values: &[(&str, AtomicValue)]| {
        let mut run = Execution::new(&query);
        for (name, value) in values {
            run = run.variable(QName::local(name), one(value.clone()));
        }
        run.run().and_then(|r| r.serialize())
    };
    assert_eq!(run(&[("n", AtomicValue::integer(2))]).unwrap(), "2 4");
    assert_eq!(run(&[("n", AtomicValue::untyped("3")), ("o", AtomicValue::string("x"))]).unwrap(), "3 x");
    assert!(run(&[("n", AtomicValue::string("3"))]).unwrap_err().is("XPTY0004"));
    assert!(run(&[("n", AtomicValue::untyped("x"))]).unwrap_err().is("XPTY0004"));
    assert!(run(&[]).unwrap_err().is("XPDY0002"));
    // Variables that the host knows need no declaration.
    let query = Query::builder().variable(QName::local("h")).compile("$h + 1").unwrap();
    let result = Execution::new(&query).variable(QName::local("h"), one(AtomicValue::integer(1))).run().unwrap();
    assert_eq!(result.serialize().unwrap(), "2");
}

fn library() -> QueryBuilder {
    Query::builder()
        .module(
            "urn:m",
            Some("http://example.com/m.xqm"),
            "module namespace m = 'urn:m'; import module namespace n = 'urn:n'; declare variable $m:v := n:f() + 1; \
             declare %private variable $m:p := 7; declare %private function m:hidden() { 8 }; \
             declare function m:f($x) { $x + $m:p + m:hidden() };",
        )
        .module("urn:n", None, "module namespace n = 'urn:n'; declare function n:f() { 1 };")
        .module("urn:bad", None, "module namespace b = 'urn:bad'; declare function b:f() { 1 + };")
        .module("urn:other", None, "module namespace b = 'urn:b'; 1")
}

#[test]
fn modules() {
    let import = "import module namespace m = 'urn:m'; ";
    let with = |query: &str| run_with(library(), &format!("{import}{query}"));
    assert_eq!(with("$m:v, m:f(1)").unwrap(), "2 16");
    assert!(with("m:hidden()").unwrap_err().is("XPST0017"));
    assert!(with("$m:p").unwrap_err().is("XPST0008"));
    // Functions of other modules need an import of their own.
    assert!(with("declare namespace n = 'urn:n'; n:f()").unwrap_err().is("XPST0017"));
    assert!(with("import module 'urn:m'; 1").unwrap_err().is("XQST0047"));
    assert!(with("declare function m:f($x) { 1 }; 1").unwrap_err().is("XQST0034"));
    assert!(with("declare variable $m:v := 1; 1").unwrap_err().is("XQST0049"));
    let fails = |query: &str, code: &str| {
        let error = run_with(library(), query).unwrap_err();
        assert!(error.is(code), "{query}: {error}");
    };
    fails("import module 'urn:none'; 1", "XQST0059");
    let error = run("import module 'urn:none' at 'a.xqm', 'b.xqm'; 1").unwrap_err();
    assert!(error.is("XQST0059") && error.message().ends_with("'urn:none' at 'a.xqm', 'b.xqm'"), "{error}");
    fails("import module ''; 1", "XQST0088");
    fails("import module namespace b = 'urn:bad'; 1", "XPST0003");
    fails("import module namespace b = 'urn:other'; 1", "XPST0003");
    fails("module namespace x = 'urn:x'; declare variable $x:a := 1;", "XPST0003");
    let builder =
        Query::builder().module("urn:x", None, "module namespace x = 'urn:x'; declare variable $local:a := 1;");
    assert!(run_with(builder, "import module 'urn:x'; 1").unwrap_err().is("XQST0048"));
    // Modules can import each other.
    let cyclic = Query::builder()
        .module("urn:a", None, "module namespace a = 'urn:a'; import module namespace b = 'urn:b'; declare function a:f($n) { if ($n = 0) then 'a' else b:f($n - 1) };")
        .module("urn:b", None, "module namespace b = 'urn:b'; import module namespace a = 'urn:a'; declare function b:f($n) { if ($n = 0) then 'b' else a:f($n - 1) };");
    assert_eq!(run_with(cyclic, "import module namespace a = 'urn:a'; a:f(4), a:f(5)").unwrap(), "a b");
}

#[test]
fn modules_are_read_from_resources_only() {
    let query = "import module namespace r = 'urn:r' at 'r.xqm'; r:f()";
    let mut resources = Resources::new();
    resources.add_text(
        "http://example.com/r.xqm",
        "module namespace r = 'urn:r'; declare function r:f() { 'read' };".into(),
    );
    let builder = Query::builder().base_uri("http://example.com/q.xq");
    assert_eq!(run_with(builder.clone().resources(Arc::new(resources)), query).unwrap(), "read");
    assert!(run_with(builder, query).unwrap_err().is("XQST0059"));
}

const SCHEMA: &str = "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' targetNamespace='urn:s' xmlns='urn:s'>\
    <xs:simpleType name='size'><xs:restriction base='xs:integer'><xs:maxInclusive value='9'/></xs:restriction></xs:simpleType>\
    <xs:element name='n' type='size'/><xs:element name='r'><xs:complexType><xs:sequence>\
    <xs:element name='i' type='xs:ID' maxOccurs='2'/><xs:element name='q' type='xs:QName' minOccurs='0'/></xs:sequence></xs:complexType></xs:element></xs:schema>";

fn typed(query: &str) -> Result<String, nimloth_xdm::Error> {
    let schema = parse_str(SCHEMA, &ParseOptions::default()).unwrap();
    run_with(Query::builder().schema(&schema.root()), &format!("import schema namespace s = 'urn:s'; {query}"))
}

#[test]
fn schemas_and_validation() {
    for (query, expected) in [
        ("validate { <s:n>5</s:n> } instance of schema-element(s:n)", "true"),
        ("data(validate { <s:n>5</s:n> }) + 1", "6"),
        ("validate type s:size { <a>5</a> } instance of element(a, s:size)", "true"),
        ("validate lax { <a>5</a> }", "<a>5</a>"),
        ("s:size('7') instance of s:size", "true"),
        ("'10' castable as s:size", "false"),
        ("typeswitch (validate { <s:n>5</s:n> }) case element(*, s:size) return 's' default return 'd'", "s"),
        // The type goes with a copy unless the prolog says otherwise.
        ("<a>{validate { <s:n>5</s:n> }}</a>/s:n instance of element(s:n, s:size)", "true"),
        (
            "declare construction strip; <a>{validate { <s:n>5</s:n> }}</a>/s:n instance of element(s:n, xs:untyped)",
            "true",
        ),
        ("declare construction preserve; <a/> instance of element(a, xs:anyType)", "true"),
        ("validate { document { <s:n>5</s:n> } } instance of document-node(schema-element(s:n))", "true"),
        ("count((validate { <s:r><i xmlns=''>a</i><i xmlns=''>a</i></s:r> })/i)", "2"),
    ] {
        assert_eq!(typed(query).map_err(|e| e.to_string()).as_deref(), Ok(expected), "{query}");
    }
    for (query, code) in [
        ("validate { <s:n>50</s:n> }", "XQDY0027"),
        ("validate { <a>5</a> }", "XQDY0084"),
        ("validate strict { <s:n/>, <s:n/> }", "XQTY0030"),
        ("validate { 1 }", "XQTY0030"),
        ("validate { document { <s:n>5</s:n>, <s:n>5</s:n> } }", "XQDY0061"),
        ("validate lax { document { <a><b xml:id='x'/><b xml:id='x'/></a> } }", "XQDY0027"),
        ("validate type s:none { <a/> }", "XQST0104"),
        ("declare function s:size($x) { 1 }; 1", "XQST0034"),
        ("import schema 'urn:s'; 1", "XQST0058"),
        (
            "declare copy-namespaces no-preserve, inherit; \
             <a>{validate { <s:r xmlns:s='urn:s'><i xmlns=''>a</i><q xmlns=''>s:x</q></s:r> }}</a>",
            "XQTY0086",
        ),
        // The name of an element alone does not give its prefix to a constructor in it (§3.9.4).
        ("validate { <s:r><i xmlns=''>a</i><q xmlns=''>s:x</q></s:r> }", "XQDY0027"),
        (
            "declare copy-namespaces no-preserve, inherit; validate { <s:r><i xmlns=''>a</i><q xmlns=''>s:x</q></s:r> }",
            "XQDY0027",
        ),
    ] {
        let error = typed(query).expect_err(query);
        assert!(error.is(code), "{query}: {error}");
    }
    refused("import schema namespace s = 'urn:none'; 1", "XQST0059");
    refused("import schema namespace s = ''; 1", "XQST0057");
    gives("<a/> instance of element(a, xs:untyped)", "true");
    // The built-in types are there without an import.
    gives("validate type xs:integer { <a>5</a> } instance of element(a, xs:integer)", "true");
    gives("string((validate lax { <a xml:id=' x '/> })/@xml:id)", "x");
}

#[test]
fn places_of_errors() {
    let error = run("1,\n  foo:bar").unwrap_err().to_string();
    assert!(error.contains("line 2"), "{error}");
    let builder = Query::builder().module(
        "urn:m",
        Some("http://example.com/m.xqm"),
        "module namespace m = 'urn:m';\ndeclare function m:f() {\n 1 div 0 };",
    );
    let error = run_with(builder, "import module namespace m = 'urn:m'; m:f()").unwrap_err().to_string();
    assert!(error.contains("line 3, column 2 of http://example.com/m.xqm"), "{error}");
}
