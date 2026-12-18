//! JSON functions: fn:parse-json, fn:json-to-xml, fn:xml-to-json
//! (F&O 3.1 §17.5).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::{assert_error, assert_eval};

#[test]
fn parse_json() {
    assert_eval(r#"parse-json('{"a": [1, true, null, "x"]}')?a?1"#, "1");
    assert_eval(r#"parse-json('{"a": [1, true, null, "x"]}')?a?2"#, "true");
    assert_eval(r#"count(parse-json('{"a": [1, true, null, "x"]}')?a?3)"#, "0");
    assert_eval(r#"parse-json('12.5') instance of xs:double"#, "true");
    assert_eval(r#"parse-json('"\u00e9"')"#, "\u{e9}");
    assert_eval(r#"parse-json('"\uD83D\uDE00"') => string-to-codepoints()"#, "128512");
    assert_eval(r#"parse-json('"\u0000"') => string-to-codepoints()"#, "65533");
    assert_eval(r#"parse-json('"a\u0000"', map{'escape': true()})"#, r"a\u0000");
    assert_eval(r#"parse-json('"\uFFFF"', map{'fallback': upper-case#1})"#, r"\UFFFF");
    assert_eval(r#"parse-json('{"a":1, "a":2}')?a"#, "1");
    assert_eval(r#"parse-json('{"a":1, "a":2}', map{'duplicates': 'use-last'})?a"#, "2");
    assert_eval("count(parse-json(()))", "0");
    assert_error(r#"parse-json('{"a":1, "a":2}', map{'duplicates': 'reject'})"#, "FOJS0003");
    assert_error("parse-json('[1,]')", "FOJS0001");
    assert_error("parse-json('')", "FOJS0001");
    assert_error("parse-json('[1]', map{'liberal': 'yes'})", "XPTY0004");
    assert_error("parse-json('[1]', map{'duplicates': 'retain'})", "FOJS0005");
    assert_error("parse-json('[1]', map{'escape': true(), 'fallback': upper-case#1})", "FOJS0005");
}

#[test]
fn liberal_json() {
    let liberal =
        |json: &str, rest: &str| format!("parse-json('{}', map{{'liberal': true()}}){rest}", json.replace('\'', "''"));
    assert_eval(&liberal("[1, 2, ]", " => array:size()"), "2");
    assert_eval(&liberal("{a: 1, $b_2: 'x', 'c d': 3,}", " => map:keys() => sort() => string-join('|')"), "$b_2|a|c d");
    assert_eval(&liberal(r#"'say "hi", it\'s'"#, ""), r#"say "hi", it's"#);
    assert_eval(&liberal("/* a */ [1 // b\n, /**/ 2] // c", "?2"), "2");
    assert_eval(&liberal("{é: 1}", "?('é')"), "1");
    // Comments are no comments inside strings.
    assert_eval(&liberal("[\"/* a */\"]", "?1"), "/* a */");
    assert_eval(r#"json-to-xml('{a: [1,],}', map{'liberal': true()}) => xml-to-json()"#, r#"{"a":[1]}"#);
    for bad in ["[,]", "[1,,]", "{,}", "{a}", "{1a: 1}", "[a]", "[1] /* a", "[1] /", "/", "'a", "[01]", "{'a\": 1}"] {
        assert_error(&liberal(bad, ""), "FOJS0001");
    }
    for strict in ["[1,]", "{a: 1}", "''a''", "[1] // a", r#""\''""#] {
        assert_error(&format!("parse-json('{strict}')"), "FOJS0001");
        assert_error(&format!("parse-json('{strict}', map{{'liberal': false()}})"), "FOJS0001");
    }
}

#[test]
fn deep_json() {
    let deep = format!("{}{}", "[".repeat(50_000), "]".repeat(50_000));
    assert_eval(&format!("parse-json('{deep}') instance of array(*)"), "true");
    assert_eval(&format!("xml-to-json(json-to-xml('{deep}')) => string-length()"), "100000");
}

#[test]
fn json_to_xml() {
    assert_eval(r#"serialize-free(json-to-xml('{"a": [1, "x"]}'))"#.replace("serialize-free", "string").as_str(), "1x");
    assert_eval(r#"json-to-xml('{"a": 1}')/*:map/*:number/@key/string()"#, "a");
    assert_eval(r#"namespace-uri(json-to-xml('true')/*)"#, "http://www.w3.org/2005/xpath-functions");
    assert_eval(r#"json-to-xml('{"a": "\n"}', map{'escape': true()})//@escaped/string()"#, "true");
    assert_eval(r#"count(json-to-xml('{"a": 1, "a": 2}')//*:number)"#, "2");
    assert_eval(r#"count(json-to-xml('{"a": 1, "a": 2}', map{'duplicates': 'use-first'})//*:number)"#, "1");
    assert_error(r#"json-to-xml('{"a": 1}', map{'validate': true()})"#, "FOJS0004");
    assert_error(r#"json-to-xml('{"a": 1}', map{'duplicates': 'use-last'})"#, "FOJS0005");
}

#[test]
fn xml_to_json() {
    assert_eval(r#"xml-to-json(json-to-xml('{"a":[1,true,null,"x/y"]}'))"#, r#"{"a":[1,true,null,"x\/y"]}"#);
    assert_eval(r#"xml-to-json(json-to-xml('[1e6, -0, 0.001]'))"#, "[1.0E6,-0,0.001]");
    assert_eval(r#"xml-to-json(json-to-xml('"a\u0007b"', map{'escape': true()}))"#, r#""a\u0007b""#);
    assert_eval("xml-to-json(())", "");
    assert_eval(
        r#"xml-to-json(json-to-xml('{"a":1}'), map{'indent': true()}) => contains(codepoints-to-string(10))"#,
        "true",
    );
    assert_error("xml-to-json(json-to-xml('1')/*/text())", "FOJS0006");
    assert_error("xml-to-json(parse-json('1') ! json-to-xml('{}'), map{'indent': 1})", "XPTY0004");
}
