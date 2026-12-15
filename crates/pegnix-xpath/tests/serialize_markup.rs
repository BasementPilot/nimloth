//! Markup rules of Serialization 3.1 (§5 xml, §6 xhtml, §7 html) and F&O
//! details checked against the specification text.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::{assert_error, assert_eval, eval};

fn html(xml: &str, options: &str) -> String {
    eval(&format!("serialize(parse-xml('{xml}'), map{{'method': 'html'{options}}})")).unwrap()
}

#[test]
fn xml_escaping_and_parameters() {
    assert_eval("serialize(codepoints-to-string((97, 133, 8232, 127)))", "a&#x85;&#x2028;&#x7F;");
    assert_eval("serialize(parse-xml('<a b=\"&#x85;&#x2028;\"/>'))", "<a b=\"&#x85;&#x2028;\"/>");
    assert_eval(
        "serialize(parse-xml('<a>x]]&gt;y&#xE9;z</a>'), map{'cdata-section-elements': xs:QName('a'), 'encoding': 'us-ascii'})",
        "<a><![CDATA[x]]]]><![CDATA[>y]]>&#xE9;<![CDATA[z]]></a>",
    );
    assert_error("serialize(parse-xml('<a>&#xE9;</a>')/a/text(), map{'doctype-system': 'x.dtd'})", "SEPM0004");
    assert_error("serialize((parse-xml('<a/>'), parse-xml('<b/>')), map{'doctype-system': 'x.dtd'})", "SEPM0004");
    assert_error("serialize(parse-xml('<a/>'), map{'version': '3.7'})", "SESU0013");
    assert_error("serialize(parse-xml('<a/>'), map{'version': '1.1', 'doctype-system': 'x.dtd'})", "SEPM0009");
    assert_error("serialize(parse-xml('<\u{e9}/>'), map{'encoding': 'us-ascii'})", "SERE0008");
    assert_eval("serialize(parse-xml('<a/>'), map{'doctype-system': ''})", "<a/>");
    assert_error("serialize(1, map{'method': QName('', 'xml')})", "SEPM0016");
    assert_error("serialize(1, map{'method': 'json', 'json-node-output-method': 'json'})", "SEPM0016");
}

#[test]
fn indentation_respects_significant_whitespace() {
    let newlines = |xml: &str, options: &str| {
        eval(&format!(
            "string-length(translate(serialize(parse-xml('{xml}'), map{{'indent': true(){options}}}), \
             codepoints-to-string(10), '')) - string-length(serialize(parse-xml('{xml}')))"
        ))
        .unwrap()
    };
    assert_eq!(newlines("<a><b><c/></b></a>", ""), "8");
    assert_eq!(newlines("<a xml:space=\"preserve\"><b><c/></b></a>", ""), "0");
    assert_eq!(newlines("<a><b><c/></b></a>", ", 'suppress-indentation': xs:QName('a')"), "0");
}

#[test]
fn html_rules() {
    assert_eq!(html("<p><br/><i/></p>", ""), "<p><br><i></i></p>");
    assert_eq!(html("<input checked=\"checked\" value=\"a\"/>", ""), "<input checked value=\"a\">");
    assert_eq!(
        html("<a href=\"/caf\u{e9}?x y\" title=\"\u{e9}\"/>", ""),
        "<a href=\"/caf%C3%A9?x y\" title=\"\u{e9}\"></a>"
    );
    // NFC is applied before percent-encoding.
    assert_eq!(html("<a href=\"e&#x301;\"/>", ""), "<a href=\"%C3%A9\"></a>");
    assert_eq!(html("<a href=\"\u{e9}\"/>", ", 'escape-uri-attributes': false()"), "<a href=\"\u{e9}\"></a>");
    assert_eq!(
        html("<head><meta http-equiv=\"content-type\" content=\"old\"/><title>t</title></head>", ""),
        "<head><meta http-equiv=\"Content-Type\" content=\"text/html; charset=UTF-8\"><title>t</title></head>"
    );
    assert_eq!(html("<html/>", ""), "<!DOCTYPE html><html></html>");
    assert_eq!(html("<html/>", ", 'html-version': 4.01"), "<html></html>");
    // Whitespace is never added next to inline elements.
    assert_eq!(html("<p><b/><i/></p>", ", 'indent': true()"), "<p><b></b><i></i></p>");
    assert_error("serialize(parse-xml('<p><?x a>b?></p>'), map{'method': 'html'})", "SERE0015");
    assert_error("serialize(parse-xml('<p/>'), map{'method': 'html', 'html-version': 7})", "SESU0013");
    assert_eval("serialize(parse-xml('<p><br/><i/></p>'), map{'method': 'xhtml'})", "<p><br /><i></i></p>");
}

#[test]
fn optional_functions_keep_their_signatures() {
    assert_error("load-xquery-module('urn:x')", "FOQM0006");
    assert_error("load-xquery-module(0)", "XPTY0004");
    assert_eval("load-xquery-module#1 instance of function(xs:string) as map(*)", "true");
    assert_error("load-xquery-module('a', map{}, 1)", "XPST0017");
}

#[test]
fn xml_to_json_structure() {
    let ns = "xmlns=\"http://www.w3.org/2005/xpath-functions\"";
    assert_error(&format!("xml-to-json(parse-xml('<array {ns}><null key=\"a\"/></array>'))"), "FOJS0006");
    assert_error(&format!("xml-to-json(parse-xml-fragment(' <null {ns}/>'))"), "FOJS0006");
    assert_eval(&format!("xml-to-json(parse-xml('<null {ns} key=\"a\"/>'))"), "null");
}

#[test]
fn regex_details() {
    // In multi-line mode `$` does not match after a final newline.
    let text = "concat('a', codepoints-to-string(10))";
    assert_eval(&format!("replace({text}, 'a$', 'b', 'm') = concat('b', codepoints-to-string(10))"), "true");
    assert_eval(&format!("matches({text}, 'a\\n$', 'm')"), "false");
    assert_eval(&format!("matches({text}, 'a\\n$')"), "true");
    // Case variants need not have single-character mappings.
    assert_eval("matches('\u{FB05}', '\u{FB06}', 'i')", "true");
    assert_eval("matches('\u{3F4}', '\u{3D1}', 'i')", "false");
    assert_eval("matches('\u{3F4}', '\u{3B8}', 'i')", "true");
}
