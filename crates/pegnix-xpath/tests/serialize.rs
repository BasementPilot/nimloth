//! fn:serialize (F&O 3.1 §14.1.3, Serialization 3.1).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::{assert_error, assert_eval};

#[test]
fn xml_method() {
    assert_eval("serialize(parse-json('[1]') ! (1, 2))", "1 2");
    assert_eval("serialize((1, 'a', true()))", "1 a true");
    assert_eval("serialize((1, 2), map{'item-separator': '|'})", "1|2");
    assert_eval(
        "serialize(json-to-xml('[1]'))",
        r#"<array xmlns="http://www.w3.org/2005/xpath-functions"><number>1</number></array>"#,
    );
    assert_eval(
        "serialize(json-to-xml('[1]'), map{'omit-xml-declaration': false()}) => starts-with('<?xml version=\"1.0\"')",
        "true",
    );
    assert_eval("serialize(json-to-xml('[1, 2]'), map{'indent': true()}) => contains('&#10;  <number>')", "false");
    assert_eval(
        "serialize(json-to-xml('[1, 2]'), map{'indent': true()}) => contains(codepoints-to-string((10, 32, 32)))",
        "true",
    );
    assert_eval("serialize('a&lt;b')", "a&amp;lt;b");
    assert_eval("serialize('a$b', map{'use-character-maps': map{'$': '£'}})", "a£b");
    assert_error("serialize(map{})", "SENR0001");
    assert_error("serialize(json-to-xml('{\"a\":1}')//@key)", "SENR0001");
    assert_error("serialize(1, map{'indent': 'yes'})", "XPTY0004");
    assert_error("serialize(1, map{'method': 'nonsense'})", "SEPM0016");
    assert_error("serialize(1, map{'encoding': 'EBCDIC-XX'})", "SESU0007");
    assert_error("serialize(1, map{'standalone': true()})", "SEPM0009");
}

#[test]
fn json_method() {
    assert_eval(
        r#"serialize(map{'a': [1, true(), (), 'x/y']}, map{'method': 'json'})"#,
        r#"{"a":[1,true,null,"x\/y"]}"#,
    );
    assert_eval("serialize((), map{'method': 'json'})", "null");
    assert_eval("serialize(1e0, map{'method': 'json'})", "1");
    assert_eval(r#"serialize('é', map{'method': 'json', 'encoding': 'US-ASCII'})"#, r#""\u00E9""#);
    assert_error("serialize((1, 2), map{'method': 'json'})", "SERE0023");
    assert_error("serialize(xs:double('INF'), map{'method': 'json'})", "SERE0020");
    assert_error("serialize(map{1: 1, '1': 2}, map{'method': 'json'})", "SERE0022");
    assert_error("serialize(abs#1, map{'method': 'json'})", "SERE0021");
}

#[test]
fn other_methods() {
    assert_eval("serialize(json-to-xml('[1]'), map{'method': 'text'})", "1");
    assert_eval("serialize(('a', 1), map{'method': 'adaptive'})", "\"a\"\n1");
    assert_eval("serialize(parse-xml('<br/>'), map{'method': 'html'})", "<br>");
}
