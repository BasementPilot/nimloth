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
    assert_eval("serialize(parse-xml('<a/>'), map{'doctype-system': 'a\"b'})", "<!DOCTYPE a SYSTEM 'a\"b'><a/>");
    for method in ["xml", "xhtml", "html"] {
        let with =
            |parameters: &str| format!("serialize(parse-xml('<a/>'), map{{'method': '{method}', {parameters}}})");
        assert_error(&with("'doctype-system': 'a\"''b'"), "SEPM0016");
        assert_error(&with("'doctype-system': 'a', 'doctype-public': '-//\u{e4}'"), "SEPM0016");
        assert_error(&with("'doctype-system': 'a', 'doctype-public': 'a\"b'"), "SEPM0016");
    }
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
fn html_5_drops_prefixes() {
    let xhtml = |xml: &str, options: &str| {
        eval(&format!("serialize(parse-xml('{xml}'), map{{'method': 'xhtml'{options}}})")).unwrap()
    };
    let h = "http://www.w3.org/1999/xhtml";
    let svg = "http://www.w3.org/2000/svg";
    let m = "http://www.w3.org/1998/Math/MathML";
    for (method, options) in [("xhtml", ""), ("xhtml", ", 'html-version': 5.0, 'version': '1.0'"), ("html", "")] {
        let check = |xml: &str, expected: &str| {
            let out = if method == "html" { html(xml, options) } else { xhtml(xml, options) };
            // Elements that are not of HTML are written as XML by the html method.
            let expected = if method == "html" { expected.replace("></x:e>", "/>") } else { expected.to_owned() };
            assert_eq!(out, expected, "{method}{options}: {xml}");
        };
        check(
            &format!("<h:html xmlns:h=\"{h}\"><h:p>x</h:p></h:html>"),
            &format!("<!DOCTYPE html><html xmlns=\"{h}\"><p>x</p></html>"),
        );
        // Each namespace is declared where it begins, and again after another.
        check(
            &format!(
                "<h:p xmlns:h=\"{h}\" xmlns:s=\"{svg}\" xmlns:m=\"{m}\"><s:g><h:b/><s:a>1</s:a></s:g><m:mi>x</m:mi><h:i/></h:p>"
            ),
            &format!(
                "<p xmlns=\"{h}\"><g xmlns=\"{svg}\"><b xmlns=\"{h}\"></b><a>1</a></g>\
                 <mi xmlns=\"{m}\">x</mi><i></i></p>"
            ),
        );
        // Other namespaces keep their prefixes; no namespace stays none.
        check(
            &format!("<h:p xmlns:h=\"{h}\" xmlns:x=\"urn:x\" x:a=\"1\"><x:e/><n/><d xmlns=\"urn:d\"><h:b/></d></h:p>"),
            &format!(
                "<p xmlns=\"{h}\" xmlns:x=\"urn:x\" x:a=\"1\"><x:e></x:e><n xmlns=\"\"></n>\
                 <d xmlns=\"urn:d\"><b xmlns=\"{h}\"></b></d></p>"
            ),
        );
        // A prefix that an attribute needs is declared there.
        check(
            &format!("<h:p xmlns:h=\"{h}\"><h:b h:a=\"1\"><h:i h:a=\"2\"/></h:b><h:b/></h:p>"),
            &format!("<p xmlns=\"{h}\"><b xmlns:h=\"{h}\" h:a=\"1\"><i h:a=\"2\"></i></b><b></b></p>"),
        );
        // An unused default namespace gives way to that of the element.
        check(
            &format!("<h:p xmlns:h=\"{h}\" xmlns=\"urn:d\"><e>1</e></h:p>"),
            &format!("<p xmlns=\"{h}\"><e xmlns=\"urn:d\">1</e></p>"),
        );
        check(&format!("<p xmlns=\"{h}\"><b/></p>"), &format!("<p xmlns=\"{h}\"><b></b></p>"));
    }
    // Earlier versions keep them, as does the xml method.
    let old = format!("<h:p xmlns:h=\"{h}\"><h:b>1</h:b></h:p>");
    assert_eq!(xhtml(&old, ", 'html-version': 4.01"), old);
    assert_eq!(html(&old, ", 'html-version': 4.01"), old);
    assert_eq!(html(&old, ", 'version': '4.01'"), old);
    // There, the html method writes elements in a namespace as XML.
    let empty = format!("<p><b xmlns=\"{h}\"/><i/></p>");
    assert_eq!(html(&empty, ", 'html-version': 4.01"), format!("<p><b xmlns=\"{h}\"/><i></i></p>"));
    // Which elements are always empty depends on the version.
    let void = "<p><br/><wbr/><frame/></p>";
    assert_eq!(html(void, ""), "<p><br><wbr><frame></p>");
    assert_eq!(html(void, ", 'html-version': 4.01"), "<p><br><wbr></wbr><frame></p>");
    let void = format!("<p xmlns=\"{h}\"><br/><wbr/><frame/></p>");
    assert_eq!(xhtml(&void, ""), format!("<p xmlns=\"{h}\"><br /><wbr /><frame></frame></p>"));
    assert_eq!(xhtml(&void, ", 'html-version': 4"), format!("<p xmlns=\"{h}\"><br /><wbr></wbr><frame /></p>"));
    // The meta element and void elements follow.
    assert_eq!(
        xhtml(&format!("<h:head xmlns:h=\"{h}\"><h:br/></h:head>"), ""),
        format!(
            "<head xmlns=\"{h}\"><meta http-equiv=\"Content-Type\" content=\"text/html; charset=UTF-8\" /><br /></head>"
        )
    );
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
    // Two ways to escape a character that XML 1.0 does not have.
    let same = |key: &str| format!("<null key=\"{key}\" escaped-key=\"true\"/>");
    let keys = same(r"\b") + &same(r"\u0008");
    assert_error(&format!("xml-to-json(parse-xml('<map {ns}>{keys}</map>'))"), "FOJS0006");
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

#[test]
fn controls_and_versions() {
    let xml = |options: &str| format!("serialize(parse-xml('<?xml version=\"1.1\"?><a b=\"&#2;\">&#1;</a>'){options})");
    let code = "SERE0006";
    // XML 1.0 cannot have them (§5), not even as references.
    assert_error(&xml(""), code);
    assert_error(&xml(", map{'method': 'xhtml'}"), code);
    assert_error(&xml(", map{'method': 'adaptive'}"), code);
    assert_error(&xml(", map{'cdata-section-elements': xs:QName('a')}"), code);
    let expected = "<a b=\"&#x2;\">&#x1;</a>";
    assert_eval(&xml(", map{'version': '1.1'}"), expected);
    assert_eval(&xml(", map{'version': '1.1', 'cdata-section-elements': xs:QName('a')}"), expected);
    assert_eval(
        "string-to-codepoints(serialize(parse-xml('<?xml version=\"1.1\"?><a>&#1;</a>'), map{'method': 'text'}))",
        "1",
    );
    // Comments have no references.
    let comment = "parse-xml('<a><!--' || codepoints-to-string(127) || '--></a>')";
    assert_eval(&format!("string-length(serialize({comment}))"), "15");
    assert_error(&format!("serialize({comment}, map{{'version': '1.1'}})"), code);
    // HTML 4 has no controls (§7.3), and HTML 5 takes references.
    assert_error("serialize(codepoints-to-string(133), map{'method': 'html', 'html-version': 4.0})", "SERE0014");
    assert_eval("serialize(codepoints-to-string(133), map{'method': 'html', 'html-version': 5.0})", "&#x85;");
}

#[test]
fn undeclared_prefixes() {
    let call = |options: &str| {
        format!(
            "serialize(parse-xml('<?xml version=\"1.1\"?><a xmlns:p=\"urn:p\"><b xmlns:p=\"\"/></a>'), map{{{options}}})"
        )
    };
    assert_eval(&call(""), "<a xmlns:p=\"urn:p\"><b/></a>");
    assert_eval(&call("'version': '1.1'"), "<a xmlns:p=\"urn:p\"><b/></a>");
    let undeclared = "<a xmlns:p=\"urn:p\"><b xmlns:p=\"\"/></a>";
    assert_eval(&call("'version': '1.1', 'undeclare-prefixes': true()"), undeclared);
    assert_error(&call("'undeclare-prefixes': true()"), "SEPM0010");
    let b = "parse-xml('<?xml version=\"1.1\"?><a xmlns:p=\"urn:p\"><b xmlns:p=\"\"/></a>')//b";
    assert_eval(&format!("in-scope-prefixes({b})"), "xml");
    assert_eval(&format!("{b}/namespace::*/name()"), "xml");
}
