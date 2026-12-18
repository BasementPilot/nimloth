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

/// Serialization 3.1 §4: only characters of text and attribute values are
/// normalized, before escaping and after character mapping.
#[test]
fn normalization_form() {
    // `$e` is U+0301, `$s` U+0338, which makes other characters of `<`, `>`
    // and `=`; `$w` is U+FF1C, whose compatible form is `<`.
    let check = |expression: &str, expected: &str| {
        let variables = "let $e := codepoints-to-string(769), $s := codepoints-to-string(824), \
            $w := codepoints-to-string(65308), $f := function($i, $p) { serialize($i, $p) } return ";
        let source = format!("{variables}{expression}");
        match expected.strip_prefix("error ") {
            Some(code) => assert_error(&source, code),
            None => assert_eval(&source, expected),
        }
    };
    let nfc = "map{'normalization-form': 'NFC'}";
    let nfkc = "map{'normalization-form': 'NFKC'}";
    check(&format!("$f(parse-xml('<a b=\"e' || $e || '\">e' || $e || '</a>'), {nfc})"), "<a b=\"\u{e9}\">\u{e9}</a>");
    check("$f(parse-xml('<a>e' || $e || '</a>'), map{'normalization-form': 'none'})", "<a>e\u{301}</a>");
    check("$f('\u{e9}', map{'normalization-form': 'NFD'})", "e\u{301}");
    // Markup stays what it is.
    check(&format!("$f(parse-xml('<a>' || $s || '<b/>' || $s || '</a>'), {nfc})"), "<a>\u{338}<b/>\u{338}</a>");
    check(&format!("$f(parse-xml('<!--e' || $e || '--><a/>'), {nfc})"), "<!--e\u{301}--><a/>");
    check(&format!("$f(parse-xml('<a b=\"' || $w || '\">' || $w || '</a>'), {nfkc})"), "<a b=\"&lt;\">&lt;</a>");
    check(&format!("$f(codepoints-to-string(65282), map:put({nfkc}, 'method', 'json'))"), "\"\\\"\"");
    let cdata = "map{'normalization-form': 'NFC', 'cdata-section-elements': xs:QName('a')}";
    check(&format!("$f(parse-xml('<a>e' || $e || '</a>'), {cdata})"), "<a><![CDATA[\u{e9}]]></a>");
    // Adjacent items are one text, and so is everything with the method text.
    let joined = "map{'normalization-form': 'NFC', 'item-separator': ''}";
    check(&format!("$f(('e', $e), {joined})"), "\u{e9}");
    check(&format!("$f(('e', parse-xml('<a/>'), $e), {joined})"), "e<a/>\u{301}");
    check(&format!("$f(parse-xml('<a>e<b/>' || $e || '</a>'), map:put({nfc}, 'method', 'text'))"), "\u{e9}");
    // Replacements are not normalized, and separate what is.
    let mapped = "map{'normalization-form': 'NFC', 'use-character-maps': map{'x': 'e' || $e}}";
    check(&format!("$f('xe' || $e || 'x' || $e, {mapped})"), "e\u{301}\u{e9}e\u{301}\u{301}");
    // URI attributes are always NFC, and neither mapped nor normalized.
    let html = "map{'method': 'html', 'use-character-maps': map{'h': '!'}}";
    check(
        &format!("$f(parse-xml('<a href=\"he' || $e || '\" id=\"h\"/>'), {html})"),
        "<a href=\"h%C3%A9\" id=\"!\"></a>",
    );
    check("$f('a', map{'normalization-form': 'NFX'})", "error SESU0011");
}

#[test]
fn fully_normalized_output() {
    let check = |xml: &str, parameters: &str, expected: &str| {
        let source =
            format!("serialize(parse-xml(\"{xml}\"), map{{'normalization-form': 'fully-normalized'{parameters}}})");
        match expected.strip_prefix("error ") {
            Some(code) => assert_error(&source, code),
            None => assert_eval(&source, expected),
        }
    };
    check("<a>e\u{301}</a>", "", "<a>\u{e9}</a>");
    // Content and names must not begin with a composing character; attribute
    // values and what follows a character reference in a text may.
    check("<a>\u{301}</a>", "", "error SERE0012");
    check("<a>x<b/>\u{301}</a>", "", "error SERE0012");
    check("<a b='\u{301}'/>", "", "<a b=\"\u{301}\"/>");
    check("<\u{1161}/>", "", "error SERE0012");
    check("<a \u{1161}='x'/>", "", "error SERE0012");
    check("<a>x&#xD;\u{301}</a>", "", "<a>x&#xD;\u{301}</a>");
    let cdata = ", 'cdata-section-elements': xs:QName('a'), 'encoding': 'US-ASCII'";
    check("<a>x\u{e9}y</a>", cdata, "<a><![CDATA[x]]>&#xE9;<![CDATA[y]]></a>");
    check("<a>\u{301}y</a>", cdata, "error SERE0012");
    // Mapped characters are not checked.
    check("<a>\u{301}</a>", ", 'use-character-maps': map{'\u{301}': '+'}", "<a>+</a>");
    assert_error("serialize('\u{301}', map{'method': 'json', 'normalization-form': 'fully-normalized'})", "SERE0012");
    assert_error("serialize('\u{301}', map{'method': 'text', 'normalization-form': 'fully-normalized'})", "SERE0012");
    assert_eval("serialize('\u{301}', map{'normalization-form': 'NFC'})", "\u{301}");
}

/// §10.1: the adaptive method passes the parameters on.
#[test]
fn adaptive_parameters() {
    let check = |item: &str, parameters: &str, expected: &str| {
        assert_eval(&format!("serialize({item}, map{{'method': 'adaptive', {parameters}}})"), expected);
    };
    let nfc = "'normalization-form': 'NFC'";
    check("map{'e\u{301}': ['e\u{301}', 1]}", nfc, "map{\"\u{e9}\":[\"\u{e9}\",1]}");
    check("parse-xml('<a b=\"e\u{301}\"/>')", nfc, "<a b=\"\u{e9}\"/>");
    check("parse-xml('<a b=\"e\u{301}\"/>')/a/@b", nfc, "b=\"\u{e9}\"");
    let map = "'use-character-maps': map{'x': '<!>'}";
    check("('x', xs:anyURI('y'), xs:gYear('2000'), 1)", map, "\"<!>\"\n\"y\"\n<!>s:gYear(\"2000\")\n1");
    check("parse-xml('<x b=\"x\">x</x>')", map, "<x b=\"<!>\"><!></x>");
    check("parse-xml('<a><b/></a>')", "'indent': true()", "<a>\n  <b/>\n</a>");
    check("[parse-xml('<a/>')]", "'omit-xml-declaration': false()", "[<?xml version=\"1.0\" encoding=\"UTF-8\"?><a/>]");
    check("parse-xml('<a>\u{e9}</a>')", "'encoding': 'US-ASCII'", "<a>&#xE9;</a>");
}
