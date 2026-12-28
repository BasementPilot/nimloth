//! What once went wrong when results were written.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::run;
use nimloth_functions::EvaluationLimits;
use nimloth_xquery::{Execution, Query};

fn written(items: &str, options: &str) -> Result<String, nimloth_xdm::Error> {
    run(&format!(
        "declare namespace output = 'http://www.w3.org/2010/xslt-xquery-serialization'; declare option output:method 'text'; serialize(({items}), map {{ {options} }})"
    ))
}

#[track_caller]
fn writes(items: &str, options: &str, expected: &str) {
    match written(items, options) {
        Ok(found) => assert_eq!(found, expected, "{items}, {options}"),
        Err(e) => panic!("{items}, {options}: {e}"),
    }
}

#[track_caller]
fn refuses(items: &str, options: &str, code: &str) {
    match written(items, options) {
        Ok(found) => panic!("{items}, {options}: {found} instead of {code}"),
        Err(e) => assert!(e.is(code), "{items}, {options}: {e} instead of {code}"),
    }
}

const INDENT: &str = "'indent': true()";

/// §5.1.3: white space is content where there are no elements.
#[test]
fn white_space_alone() {
    writes(
        "<a><b>{' '}</b><c>{'  '}<!--x--></c><d/></a>",
        INDENT,
        "<a>\n  <b> </b>\n  <c>  <!--x--></c>\n  <d/>\n</a>",
    );
    writes("<a>{' '}<?p q?>{' '}</a>", INDENT, "<a> <?p q?> </a>");
    writes("<a> {' '}<b/>{' '}</a>", INDENT, "<a>\n  <b/>\n</a>");
    writes("<a><b/>{' '}x</a>", INDENT, "<a><b/> x</a>");
}

#[test]
fn elements_that_are_not_indented() {
    // `xml:space` can be changed inside, the parameter and `pre` cannot.
    let inner = "<b xml:space='default'><c/><d/></b>";
    writes(
        &format!("<a xml:space='preserve'>{inner}</a>"),
        INDENT,
        "<a xml:space=\"preserve\"><b xml:space=\"default\">\n    <c/>\n    <d/>\n  </b></a>",
    );
    writes(
        &format!("<a>{inner}</a>"),
        "'indent': true(), 'suppress-indentation': QName('', 'a')",
        "<a><b xml:space=\"default\"><c/><d/></b></a>",
    );
    writes(
        "<div><pre><div><p/></div></pre></div>",
        "'method': 'html', 'indent': true()",
        "<div>\n  <pre><div><p></p></div></pre>\n</div>",
    );
    // §7.4.3: no white space next to inline elements, also those of HTML 5.
    for name in ["picture", "video", "slot", "audio", "span"] {
        writes(
            &format!("<div><{name}/><p/></div>"),
            "'method': 'html', 'indent': true()",
            &format!("<div><{name}></{name}><p></p></div>"),
        );
    }
    writes("<div><nav/><p/></div>", "'method': 'html', 'indent': true()", "<div>\n  <nav></nav>\n  <p></p>\n</div>");
}

/// §2: the items are together in one document, and none of them has a parent.
#[test]
fn items_at_the_top() {
    writes("document { 'x', <!--c-->, <a/>, <!--d--> }", INDENT, "x<!--c-->\n<a/>\n<!--d-->");
    let cdata = "'cdata-section-elements': QName('', 'b')";
    writes("<a><b>x&lt;</b></a>/b/text()", cdata, "x&lt;");
    writes("<a><b>x&lt;</b></a>/b", cdata, "<b><![CDATA[x<]]></b>");
    let html = "'method': 'html', 'version': '5'";
    writes("'x', <html/>", html, "x<html></html>");
    writes("' ', <html/>", html, " <!DOCTYPE html><html></html>");
    writes("<html/>, 'x'", html, "<!DOCTYPE html><html></html>x");
}

/// §2: there are no text nodes of zero length.
#[test]
fn documents_that_have_to_be_entities() {
    let entity = "'doctype-system': 's'";
    for items in ["<a/>", "<a/>, ''", "'', <a/>", "document { <a/> }, ''"] {
        writes(items, entity, "<!DOCTYPE a SYSTEM \"s\"><a/>");
    }
    writes("<!--x-->, <a/>", "'doctype-system': 's', 'item-separator': ''", "<!--x--><!DOCTYPE a SYSTEM \"s\"><a/>");
    for items in ["()", "''", "'x', <a/>", "' ', <a/>", "<a/>, <b/>", "<!--x-->", "'', '', <a/>"] {
        refuses(items, entity, "SEPM0004");
    }
    refuses("<!--x-->, <a/>", "'doctype-system': 's', 'item-separator': '|'", "SEPM0004");
}

#[test]
fn parameters() {
    writes(
        "<a/>",
        "'version': ' 1.0 ', 'omit-xml-declaration': false()",
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><a/>",
    );
    refuses("<a/>", "'version': '1 .0'", "SESU0013");
    // Character maps apply to the element that the serializer adds, as the suite of XSLT expects it.
    writes(
        "<head/>",
        "'method': 'html', 'use-character-maps': map { 'c': '[C]', 'X': '[X]' }, 'media-type': 'teXt/html'",
        "<head><meta http-equiv=\"Content-Type\" content=\"te[X]t/html; [C]harset=UTF-8\"></head>",
    );
}

/// The limit of strings is one for what is written, in every method.
#[test]
fn limits_of_length() {
    for (items, options) in [
        ("(1 to 5000) ! <a>{.}</a>", ""),
        ("<a>{(1 to 5000) ! <b>{.}</b>}</a>", INDENT),
        ("<p>{(1 to 5000) ! <b>{.}</b>}</p>", "'method': 'html'"),
        ("array { 1 to 5000 }", "'method': 'json'"),
        ("array { 1 to 5000 }", "'method': 'json', 'indent': true()"),
        ("1 to 5000", "'method': 'adaptive'"),
        ("1 to 5000", "'method': 'text'"),
        ("xml-to-json", "'indent': true()"),
        ("xml-to-json", ""),
    ] {
        let text = if items == "xml-to-json" {
            let xml =
                "<array xmlns='http://www.w3.org/2005/xpath-functions'>{(1 to 5000) ! <number>{.}</number>}</array>";
            format!("string-length(xml-to-json({xml}, map {{ {options} }})) gt 5000")
        } else {
            format!("string-length(serialize({items}, map {{ {options} }})) gt 5000")
        };
        let query = Query::parse(&text).unwrap();
        assert_eq!(Execution::new(&query).run().unwrap().serialize().unwrap(), "true", "{text}");
        let limits = EvaluationLimits::default().max_string_length(5000);
        let error = Execution::new(&query).limits(limits).run().map(|r| r.serialize()).unwrap_err();
        assert!(error.is("XPDY0130"), "{text}: {error}");
    }
}

/// Two keys that are escaped are the same if their characters are.
#[test]
fn keys_of_json() {
    let slash = char::from(92);
    let twice = |a: &str, b: &str, options: &str| {
        let json = format!("{{{{\"{a}\":1,\"{b}\":2}}}}").replace("{{", "{").replace("}}", "}");
        run(&format!("map:size(parse-json('{json}', map {{ {options} }}))"))
    };
    let same = format!("{slash}u0061");
    assert_eq!(twice("a", &same, "'escape': true()").unwrap(), "1");
    assert_eq!(twice("a", &same, "").unwrap(), "1");
    assert!(twice("a", &same, "'duplicates': 'reject'").unwrap_err().is("FOJS0003"));
    // An escaped backslash with letters after it is no escape.
    let text = format!("{slash}{slash}u0061");
    assert_eq!(twice("a", &text, "'escape': true()").unwrap(), "2");
    let (lone, spelled) = (format!("{slash}uD800"), format!("{slash}{slash}uD800"));
    assert_eq!(twice(&lone, &spelled, "'escape': true()").unwrap(), "2");
    let elements = |a: &str, b: &str| {
        run(&format!(
            "count(json-to-xml('{{\"{a}\":1,\"{b}\":2}}', map {{ 'escape': true(), 'duplicates': 'reject' }})/*/*)"
        ))
    };
    assert_eq!(elements(&lone, &spelled).unwrap(), "2");
    assert!(elements("a", &same).unwrap_err().is("FOJS0003"));
}

/// The limit also holds for what comes last.
#[test]
fn lengths_of_results() {
    use nimloth_xdm::Item;
    use nimloth_xml::{Method, OutputParams, serialize_sequence};
    let text = Item::Atomic(nimloth_xdm::AtomicValue::string("x".repeat(1000)));
    let source =
        nimloth_xml::parse_str(&format!("<a>{}</a>", "<b/>".repeat(500)), &nimloth_xml::ParseOptions::default());
    let node = Item::Node(source.unwrap().root());
    for method in [Method::Xml, Method::Html, Method::Xhtml, Method::Text, Method::Json, Method::Adaptive] {
        for item in [&text, &node] {
            for indent in [false, true] {
                let params = OutputParams::default().method(method).indent(indent);
                let items = std::slice::from_ref(item);
                let whole = serialize_sequence(items, &params).unwrap();
                assert_eq!(serialize_sequence(items, &params.clone().max_length(whole.len())).unwrap(), whole);
                if whole.is_empty() {
                    continue;
                }
                let error = serialize_sequence(items, &params.max_length(whole.len() - 1)).unwrap_err();
                assert!(error.is("XPDY0130"), "{method:?} {indent}: {error}");
            }
        }
    }
}
