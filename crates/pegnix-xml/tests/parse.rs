//! XML parser tests: well-formedness, namespaces, entities and limits.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use pegnix_xdm::{Document, Node, NodeKind, Result};
use pegnix_xml::{ParseOptions, parse_document, parse_str, serialize_node};

fn parse(s: &str) -> Result<Document> {
    parse_str(s, &ParseOptions::default())
}

fn roundtrip(s: &str) -> String {
    serialize_node(&parse(s).unwrap().root())
}

fn document_element(doc: &Document) -> Node {
    doc.root().children().find(|n| n.kind() == NodeKind::Element).unwrap()
}

#[track_caller]
fn assert_malformed(s: &str) {
    match parse(s) {
        Ok(_) => panic!("expected a well-formedness error for {s:?}"),
        Err(e) => assert_eq!(e.code().local_name(), "PGNX0003", "{s:?}: {e}"),
    }
}

#[test]
fn basic_structure() {
    let doc = parse("<?xml version='1.0'?><!-- c --><a x='1'>t<b/><?pi data?></a>").unwrap();
    let kinds: Vec<_> = doc.root().children().map(|n| n.kind()).collect();
    assert_eq!(kinds, [NodeKind::Comment, NodeKind::Element]);
    assert_eq!(roundtrip("<a x='1'>t<b/><?pi data?></a>"), "<a x=\"1\">t<b/><?pi data?></a>");
}

#[test]
fn references_and_cdata() {
    let doc = parse("<a>&lt;&amp;&#65;&#x42;<![CDATA[<raw>&]]></a>").unwrap();
    assert_eq!(doc.root().string_value(), "<&AB<raw>&");
    let a = document_element(&doc);
    assert_eq!(a.children().count(), 1, "adjacent text is merged");
}

#[test]
fn line_endings_and_attribute_normalization() {
    let doc = parse("<a v='x\ty\nz'>1\r\n2\r3</a>").unwrap();
    let a = document_element(&doc);
    assert_eq!(a.string_value(), "1\n2\n3");
    assert_eq!(a.attribute(None, "v").unwrap().string_value(), "x y z");
    let doc = parse("<a v='x&#10;y'/>").unwrap();
    assert_eq!(document_element(&doc).attribute(None, "v").unwrap().string_value(), "x\ny");
}

#[test]
fn namespaces() {
    let doc = parse("<a xmlns='urn:d' xmlns:p='urn:p'><p:b p:x='1' y='2'/><c xmlns=''/></a>").unwrap();
    let a = document_element(&doc);
    assert_eq!(a.name().unwrap().namespace(), Some("urn:d"));
    let b = a.children().next().unwrap();
    assert_eq!(b.name().unwrap().namespace(), Some("urn:p"));
    assert!(b.attribute(Some("urn:p"), "x").is_some());
    assert!(b.attribute(None, "y").is_some());
    let c = a.children().nth(1).unwrap();
    assert_eq!(c.name().unwrap().namespace(), None);
    assert_eq!(roundtrip("<p:a xmlns:p='urn:p'><p:b/></p:a>"), "<p:a xmlns:p=\"urn:p\"><p:b/></p:a>");
}

#[test]
fn namespace_errors() {
    assert_malformed("<p:a/>");
    assert_malformed("<a p:x='1'/>");
    assert_malformed("<a xmlns:p=''/>");
    assert_malformed("<a xmlns:xmlns='urn:x'/>");
    assert_malformed("<a xmlns:xml='urn:x'/>");
    assert_malformed("<a xmlns:p='http://www.w3.org/XML/1998/namespace'/>");
    assert_malformed("<a xmlns:p='urn:x' xmlns:q='urn:x' p:x='1' q:x='2'/>");
    assert_malformed("<a:b:c xmlns:a='urn:a'/>");
}

#[test]
fn well_formedness_errors() {
    for bad in [
        "",
        "text",
        "<a>",
        "<a></b>",
        "<a/><b/>",
        "<a x='1' x='2'/>",
        "<a x=1/>",
        "<a x='<'/>",
        "<a>]]></a>",
        "<a><!-- -- --></a>",
        "<a><!-- x ---></a>",
        "<a>&undeclared;</a>",
        "<a>&#0;</a>",
        "<a>&#xD800;</a>",
        "<a>&amp</a>",
        "<?xml version='1.0'?><?xml version='1.0'?><a/>",
        "<a><?xml x?></a>",
        "<a>\u{1}</a>",
        "<a x='1'y='2'/>",
        "<?xml version='2.0'?><a/>",
        "<?xml encoding='UTF-8'?><a/>",
        "<a></a>trailing",
        "<!DOCTYPE a><!DOCTYPE a><a/>",
    ] {
        assert_malformed(bad);
    }
}

#[test]
fn errors_have_locations() {
    let e = parse("<a>\n  <b>\n</a>").unwrap_err();
    let loc = e.location().unwrap();
    assert_eq!(loc.line, 3);
}

#[test]
fn internal_entities_and_defaults() {
    let doc = parse(
        "<!DOCTYPE a [<!ENTITY e 'v<b>x</b>'><!ENTITY f '&e;!'><!ATTLIST a d CDATA 'dflt' t NMTOKENS ' x  y '>]><a t=' p  q '>&f;</a>",
    )
    .unwrap();
    let a = document_element(&doc);
    assert_eq!(a.string_value(), "vx!");
    assert_eq!(a.attribute(None, "d").unwrap().string_value(), "dflt");
    assert_eq!(a.attribute(None, "t").unwrap().string_value(), "p q");
    assert_eq!(a.children().filter(|n| n.kind() == NodeKind::Element).count(), 1);
}

#[test]
fn entity_errors() {
    assert_malformed("<!DOCTYPE a [<!ENTITY e '&e;'>]><a>&e;</a>");
    assert_malformed("<!DOCTYPE a [<!ENTITY e '<b>'>]><a>&e;</a>");
    assert_malformed("<!DOCTYPE a [<!ENTITY e '</a><a>'>]><a>&e;</a>");
    assert_malformed("<!DOCTYPE a [<!ENTITY e '<'>]><a x='&e;'/>");
    let e = parse("<!DOCTYPE a [<!ENTITY e SYSTEM 'http://example.org/x'>]><a>&e;</a>").unwrap_err();
    assert_eq!(e.code().local_name(), "PGNX0002");
}

#[test]
fn entities_from_an_unread_external_subset_are_unsupported_not_malformed() {
    let e = parse("<!DOCTYPE html SYSTEM 'xhtml.dtd'><html>&nbsp;</html>").unwrap_err();
    assert_eq!(e.code().local_name(), "PGNX0002");
    assert_malformed("<!DOCTYPE html><html>&nbsp;</html>");
    assert!(parse("<!DOCTYPE html SYSTEM 'x.dtd'><html>&amp;</html>").is_ok());
}

#[test]
fn billion_laughs_is_bounded() {
    let mut dtd = String::from("<!DOCTYPE a [<!ENTITY l0 'lol'>");
    for i in 1..10 {
        let refs = format!("&l{};", i - 1).repeat(10);
        dtd.push_str(&format!("<!ENTITY l{i} '{refs}'>"));
    }
    dtd.push_str("]><a>&l9;</a>");
    let e = parse(&dtd).unwrap_err();
    assert_eq!(e.code().local_name(), "PGNX0001");
}

#[test]
fn deep_nesting_is_bounded_without_stack_overflow() {
    let depth = 100_000;
    let doc = format!("{}{}", "<a>".repeat(depth), "</a>".repeat(depth));
    let e = parse(&doc).unwrap_err();
    assert_eq!(e.code().local_name(), "PGNX0001");
    let options = ParseOptions { max_depth: 200_000, ..ParseOptions::default() };
    assert!(parse_str(&doc, &options).is_ok());
}

#[test]
fn encodings() {
    let utf16: Vec<u8> = "\u{FEFF}<a>\u{e4}</a>".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let doc = parse_document(&utf16, &ParseOptions::default()).unwrap();
    assert_eq!(doc.root().string_value(), "\u{e4}");
    let latin1 = b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><a>\xFC</a>";
    let doc = parse_document(latin1, &ParseOptions::default()).unwrap();
    assert_eq!(doc.root().string_value(), "\u{fc}");
}

#[test]
fn serialization_escapes() {
    assert_eq!(roundtrip("<a v='&quot;&lt;'>&lt;&amp;&gt;</a>"), "<a v=\"&quot;&lt;\">&lt;&amp;&gt;</a>");
}
