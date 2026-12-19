//! Output as bytes, and the output of `fn:trace`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::{Arc, Mutex};

use nimloth::{Document, Item, Method, OutputParams, ParseOptions, XPath, serialize_adaptive, serialize_to_bytes};

fn params(encoding: &str) -> OutputParams {
    OutputParams::default().encoding(encoding.to_owned()).omit_xml_declaration(false)
}

fn item(document: &Document) -> [Item; 1] {
    [Item::Node(document.root())]
}

#[test]
fn byte_order_marks() {
    let bytes = |encoding: &str, byte_order_mark| {
        params(encoding).byte_order_mark(byte_order_mark).encode("a\u{1F600}").unwrap()
    };
    let emoji = [0xF0, 0x9F, 0x98, 0x80];
    assert_eq!(bytes("UTF-8", None), [&b"a"[..], &emoji].concat());
    assert_eq!(bytes("utf-8", Some(true)), [&b"\xEF\xBB\xBFa"[..], &emoji].concat());
    let big = [0x00, 0x61, 0xD8, 0x3D, 0xDE, 0x00];
    assert_eq!(bytes("UTF-16", None), [&[0xFE, 0xFF][..], &big].concat());
    assert_eq!(bytes("UTF-16", Some(true)), [&[0xFE, 0xFF][..], &big].concat());
    assert_eq!(bytes("UTF-16", Some(false)), big);
    // The order is part of the name: a mark is prohibited.
    assert_eq!(bytes("UTF-16BE", Some(true)), big);
    assert_eq!(bytes("UTF-16LE", Some(true)), [0x61, 0x00, 0x3D, 0xD8, 0x00, 0xDE]);
    assert_eq!(bytes("UTF-32", None), [0, 0, 0xFE, 0xFF, 0, 0, 0, 0x61, 0, 1, 0xF6, 0]);
    // No mark exists for these.
    for encoding in ["ISO-8859-1", "US-ASCII"] {
        let p = params(encoding).byte_order_mark(Some(true));
        assert_eq!(p.encode("a").unwrap(), b"a", "{encoding}");
    }
}

#[test]
fn documents_survive() {
    let source = "<r a=\"\u{FC}\u{20AC}\">x\u{E9}\u{1F600}</r>";
    let document = Document::parse(source).unwrap();
    for encoding in ["UTF-8", "UTF-16", "UTF-16LE", "UTF-16BE", "ISO-8859-1", "US-ASCII"] {
        for mark in [None, Some(true)] {
            let p = params(encoding).byte_order_mark(mark);
            let bytes = serialize_to_bytes(&item(&document), &p).unwrap();
            let again = Document::parse_bytes(&bytes, &ParseOptions::default()).expect(encoding);
            assert_eq!(again.to_xml(), source, "{encoding}");
        }
    }
    let latin = serialize_to_bytes(&item(&document), &params("ISO-8859-1")).unwrap();
    assert_eq!(latin, b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><r a=\"\xFC&#x20AC;\">x\xE9&#x1F600;</r>");
}

#[test]
fn characters_without_representation() {
    let code = |xml: &str, p: &OutputParams| {
        serialize_to_bytes(&item(&Document::parse(xml).unwrap()), p).unwrap_err().code().local_name().to_owned()
    };
    assert_eq!(code("<\u{E9}/>", &params("US-ASCII")), "SERE0008");
    assert_eq!(code("<a><!--\u{E9}--></a>", &params("US-ASCII")), "SERE0008");
    assert_eq!(code("<a/>", &params("EBCDIC")), "SESU0007");
    let text = (params("ISO-8859-1")).method(Method::Text);
    assert_eq!(code("<a>\u{20AC}</a>", &text), "SERE0008");
    // Character maps are applied after escaping.
    let mapped = (params("US-ASCII")).character_map([('x', "\u{20AC}".to_owned())].into());
    assert_eq!(code("<a>x</a>", &mapped), "SERE0008");
    assert_eq!(params("EBCDIC").encode("").unwrap_err().code().local_name(), "SESU0007");
}

#[test]
fn the_parameter_is_checked_in_expressions() {
    let eval = |source: &str| XPath::compile(source).unwrap().evaluate_without_context().unwrap();
    // A string has no byte order mark.
    let result = eval("serialize('a', map { 'method': 'text', 'byte-order-mark': true(), 'encoding': 'UTF-16' })");
    assert_eq!(result.first().unwrap().string_value().unwrap(), "a");
    let wrong = XPath::compile("serialize('a', map { 'byte-order-mark': 'maybe' })").unwrap();
    assert!(wrong.evaluate_without_context().unwrap_err().is("XPTY0004"));
}

/// The traces of an expression, and its result.
fn traced(source: &str) -> (Vec<String>, String) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    let show = |items: &nimloth::Sequence| items.iter().map(serialize_adaptive).collect::<Vec<_>>().join(",");
    let document = Document::parse("<r><a>1</a></r>").unwrap();
    let expression = XPath::compile(source).expect(source);
    let result = expression
        .context()
        .document(&document)
        .trace(move |value, label| log.lock().unwrap().push(format!("{label:?} {}", show(value))))
        .evaluate()
        .expect(source);
    let seen = seen.lock().unwrap().clone();
    (seen, show(&result))
}

#[test]
fn trace() {
    let cases: &[(&str, &[&str], &str)] = &[
        ("trace(1 to 3)", &["None 1,2,3"], "1,2,3"),
        ("trace((), 'empty')", &["Some(\"empty\") "], ""),
        // Constant expressions are evaluated when compiling, but not these.
        ("1 + trace(2, 'x')", &["Some(\"x\") 2"], "3"),
        ("trace(//a, 'nodes')/string()", &["Some(\"nodes\") <a>1</a>"], "\"1\""),
        // Function items.
        ("for-each((1, 2), trace#1)", &["None 1", "None 2"], "1,2"),
        ("for-each((1, 2), trace(?, 'p'))", &["Some(\"p\") 1", "Some(\"p\") 2"], "1,2"),
        ("function-lookup(xs:QName('fn:trace'), 2)('v', 'l')", &["Some(\"l\") \"v\""], "\"v\""),
        ("if (false()) then trace(1) else 2", &[], "2"),
    ];
    for (source, traces, result) in cases {
        assert_eq!(
            traced(source),
            (traces.iter().map(ToString::to_string).collect(), (*result).to_owned()),
            "{source}"
        );
    }
    // Without a handler the value is only passed on.
    let result = XPath::compile("trace(1, 'x')").unwrap().evaluate_without_context().unwrap();
    assert_eq!(result.len(), 1);
    for (source, code) in
        [("trace(1, ())", "XPTY0004"), ("trace(1, 2)", "XPTY0004"), ("trace(error(), 'x')", "FOER0000")]
    {
        let outcome = XPath::compile(source).and_then(|e| e.evaluate_without_context());
        assert!(outcome.as_ref().is_err_and(|e| e.is(code)), "{source}: {outcome:?}");
    }
}

/// Elements of HTML that declare no namespaces and need none are written the short way, but not
/// if one before them has changed what a prefix or the default namespace means.
#[test]
fn namespaces_in_html() {
    let html = |text: &str| {
        let document = Document::parse(text).unwrap();
        let params = OutputParams::default().method(Method::Html);
        String::from_utf8(serialize_to_bytes(&item(&document), &params).unwrap()).unwrap()
    };
    let h = "xmlns:h='http://www.w3.org/1999/xhtml' xmlns:s='http://www.w3.org/2000/svg'";
    assert_eq!(
        html(&format!("<h:p {h}><s:svg><s:g/></s:svg><h:BR/><h:i>x</h:i></h:p>")),
        "<p xmlns=\"http://www.w3.org/1999/xhtml\"><svg xmlns=\"http://www.w3.org/2000/svg\"><g></g></svg>\
         <BR><i>x</i></p>"
            .replace("<g></g>", "<g/>")
    );
    assert_eq!(
        html("<r><a xmlns:q='urn:1'><q:b/></a><c xmlns:q='urn:1'><q:b/></c></r>"),
        "<r><a xmlns:q=\"urn:1\"><q:b/></a><c xmlns:q=\"urn:1\"><q:b/></c></r>"
    );
}
