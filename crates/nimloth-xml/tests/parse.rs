//! XML parser tests: well-formedness, namespaces, entities and limits.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use nimloth_xdm::{Document, Node, NodeKind, Result};
use nimloth_xml::{ParseOptions, parse_document, parse_str, serialize_node};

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
        Err(e) => assert_eq!(e.code().local_name(), "NMLT0003", "{s:?}: {e}"),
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
    assert_eq!(e.code().local_name(), "NMLT0002");
}

#[test]
fn entities_from_an_unread_external_subset_are_unsupported_not_malformed() {
    let e = parse("<!DOCTYPE html SYSTEM 'xhtml.dtd'><html>&nbsp;</html>").unwrap_err();
    assert_eq!(e.code().local_name(), "NMLT0002");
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
    assert_eq!(e.code().local_name(), "NMLT0001");
}

#[test]
fn deep_nesting_is_bounded_without_stack_overflow() {
    let depth = 100_000;
    let doc = format!("{}{}", "<a>".repeat(depth), "</a>".repeat(depth));
    let e = parse(&doc).unwrap_err();
    assert_eq!(e.code().local_name(), "NMLT0001");
    let options = ParseOptions::default().max_depth(200_000);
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

/// The text of the document element of an XML 1.1 document.
#[track_caller]
fn text_1_1(rest: &str) -> String {
    parse(&format!("<?xml version='1.1'?>{rest}")).unwrap().root().string_value()
}

#[test]
fn characters_of_xml_1_1() {
    assert_eq!(text_1_1("<a>&#1;&#x1F;&#x7F;</a>"), "\u{1}\u{1F}\u{7F}");
    // Only as references, and U+0000 not at all.
    assert_malformed("<?xml version='1.1'?><a>\u{1}</a>");
    assert_malformed("<?xml version='1.1'?><a>\u{7F}</a>");
    assert_malformed("<?xml version='1.1'?><a b='\u{9F}'/>");
    assert_malformed("<?xml version='1.1'?><a>&#0;</a>");
    assert_malformed("<?xml version='1.1'?><a>&#xFFFF;</a>");
    // Through an entity, whose replacement text then has the character.
    assert_eq!(text_1_1("<!DOCTYPE a [<!ENTITY e '&#2;'>]><a>&e;</a>"), "\u{2}");
    // Other versions are treated as 1.0, where DEL is an ordinary character.
    for version in ["1.0", "1.2", "1.10"] {
        assert_malformed(&format!("<?xml version='{version}'?><a>&#1;</a>"));
        assert!(parse(&format!("<?xml version='{version}'?><a>\u{7F}</a>")).is_ok(), "{version}");
    }
    assert_malformed("<a>&#1;</a>");
}

#[test]
fn line_ends_of_xml_1_1() {
    assert_eq!(text_1_1("<a>1\r\n2\r\u{85}3\u{85}4\u{2028}5\r6\n7</a>"), "1\n2\n3\n4\n5\n6\n7");
    assert_eq!(text_1_1("<a>&#x85;&#x2028;&#xD;</a>"), "\u{85}\u{2028}\r");
    let d = parse("<?xml version = \"1.1\" ?><a b='1\u{85}2'/>").unwrap();
    assert_eq!(d.root().children().next().unwrap().attributes().next().unwrap().string_value(), "1 2");
    // They are white space between attributes, but not in the declaration.
    assert!(parse("<?xml version='1.1'?>\u{85}<a\u{2028}b=''/>").is_ok());
    assert_malformed("<?xml version='1.1'\u{85}?><a/>");
    assert_malformed("<a\u{85}b=''/>");
    assert_eq!(parse("<a>\u{85}</a>").unwrap().root().string_value(), "\u{85}");
    // Positions count the new line ends.
    let e = parse("<?xml version='1.1'?><a>\u{85}\u{2028}x&#0;</a>").unwrap_err();
    assert_eq!(e.location().unwrap().line, 3);
}

#[test]
fn undeclared_prefixes_of_xml_1_1() {
    let xml = "<p:a xmlns:p='urn:p' xmlns:q='urn:q'><b xmlns:p=''><c xmlns:p='urn:r'/></b></p:a>";
    let d = parse(&format!("<?xml version='1.1'?>{xml}")).unwrap();
    let prefixes: Vec<String> = (d.root().axis(nimloth_xdm::node::Axis::Descendant))
        .map(|n| {
            let mut names: Vec<String> = n.in_scope_namespaces().into_iter().filter_map(|(p, _)| p).collect();
            names.sort();
            names.join(" ")
        })
        .collect();
    assert_eq!(prefixes, ["p q xml", "q xml", "p q xml"]);
    // The serializer writes XML 1.0, where that does not exist.
    assert!(!serialize_node(&d.root()).contains("xmlns:p=\"\""));
    assert_malformed(xml);
    assert_malformed("<?xml version='1.1'?><a xmlns:p='urn:p'><b xmlns:p=''><p:c/></b></a>");
    assert_malformed("<?xml version='1.1'?><a xmlns:p='urn:p'><b xmlns:p='' p:c=''/></a>");
    assert_malformed("<?xml version='1.1'?><a xmlns:xml=''/>");
}

/// Values that are like in the text and values that are not take different ways.
#[test]
fn values_of_attributes_from_the_text_and_from_entities() {
    let text = "<!DOCTYPE a [<!ENTITY e 'x &#38;#38; y'><!ATTLIST a n NMTOKENS #IMPLIED d CDATA 'given'>]>\
                <a p='plain' q=\"it's\" e='' r='1&amp;2' s='a\tb\nc' t='&e;' u='ä ö' n='  one   two '>]] &gt; ]<b/></a>";
    let document = nimloth_xml::parse_str(text, &nimloth_xml::ParseOptions::default()).unwrap();
    let root = document.root().children().next().unwrap();
    let values: Vec<(String, String)> =
        root.attributes().map(|a| (a.name().unwrap().local_name().to_owned(), a.string_value())).collect();
    let expected = [
        ("p", "plain"),
        ("q", "it's"),
        ("e", ""),
        ("r", "1&2"),
        ("s", "a b c"),
        ("t", "x & y"),
        ("u", "ä ö"),
        ("n", "one two"),
        ("d", "given"),
    ];
    assert_eq!(values, expected.map(|(n, v)| (n.to_owned(), v.to_owned())));
    assert_eq!(root.string_value(), "]] > ]");
}

#[test]
fn names_that_look_like_declarations() {
    let parse = |text: &str| nimloth_xml::parse_str(text, &nimloth_xml::ParseOptions::default());
    let document = parse("<a xmlnsx='1' xmlns='urn:a' xmlns:p='urn:p' p:b='2' b='3'><p:c/></a>").unwrap();
    let root = document.root().children().next().unwrap();
    let names: Vec<String> = root.attributes().map(|a| a.name().unwrap().eqname()).collect();
    assert_eq!(names, ["Q{}xmlnsx", "Q{urn:p}b", "Q{}b"]);
    for (text, message) in [
        ("<a b='1' b='2'/>", "duplicate attribute 'b'"),
        ("<a xmlns:p='u' xmlns:q='u' p:b='1' q:b='2'/>", "duplicate attribute Q{u}b"),
        ("<a xmlns='u' xmlns='v'/>", "duplicate attribute 'xmlns'"),
        ("<a xmlns:p=''/>", "cannot be undeclared"),
        ("<a b='<'/>", "'<' is not allowed"),
        ("<a b='c/>", "unterminated attribute value"),
        ("<a b=c/>", "expected a quoted attribute value"),
        ("<a>]]></a>", "]]>"),
        ("<a><bc></b></a>", "bc"),
        ("<a>\u{1}</a>", "U+0001"),
        ("<a>ä\n é\u{1}</a>", "line 2, column 3"),
    ] {
        let error = parse(text).unwrap_err().to_string();
        assert!(error.contains(message), "{text}: {error}");
    }
}

/// A carriage return on its own ends a line (§2.11), also where the text is not converted yet.
#[test]
fn lines_of_characters_that_are_not_allowed() {
    let place = |text: &str| {
        let error = parse_str(text, &ParseOptions::default()).unwrap_err();
        let place = error.location().unwrap();
        (place.line, place.column)
    };
    for (text, expected) in [
        ("<a>\r\r  \u{1}</a>", (3, 3)),
        ("<a>\r\n\r\n  \u{1}</a>", (3, 3)),
        ("<a>\n\r \u{1}</a>", (3, 2)),
        ("<a>\r\n\u{1}</a>", (2, 1)),
        ("<?xml version='1.1'?><a>\r\u{85} \u{1}</a>", (2, 2)),
        ("<?xml version='1.1'?><a>\r\u{2028} \u{1}</a>", (3, 2)),
    ] {
        assert_eq!(place(text), expected, "{text:?}");
    }
}
