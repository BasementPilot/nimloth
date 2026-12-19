//! Names that come again and again, in documents with many of them and with
//! changing namespaces: the parser remembers them.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fmt::Write;

use nimloth_xdm::Node;
use nimloth_xdm::node::Axis;
use nimloth_xml::{ParseOptions, parse_str};

fn names(xml: &str) -> Vec<String> {
    let document = parse_str(xml, &ParseOptions::default()).unwrap();
    let nodes: Vec<Node> = document.root().axis(Axis::Descendant).collect();
    let mut out = Vec::new();
    for node in nodes {
        out.extend(node.name().map(|n| n.eqname()));
        out.extend(node.attributes().filter_map(|a| a.name().map(|n| format!("@{}", n.eqname()))));
    }
    out
}

#[test]
fn the_same_name_in_other_scopes() {
    let xml = r#"<a xmlns="u1" xmlns:p="u1"><b/><p:c p:d="" d=""/>
        <x xmlns="u2" xmlns:p="u3"><b/><p:c p:d="" d=""/></x><b/><p:c p:d="" d=""/><y xmlns=""><b/></y><b/></a>"#;
    let outer = ["Q{u1}b", "Q{u1}c", "@Q{u1}d", "@Q{}d"];
    let mut expected = vec!["Q{u1}a"];
    expected.extend(outer);
    expected.extend(["Q{u2}x", "Q{u2}b", "Q{u3}c", "@Q{u3}d", "@Q{}d"]);
    expected.extend(outer);
    expected.extend(["Q{}y", "Q{}b", "Q{u1}b"]);
    assert_eq!(names(xml), expected);
}

#[test]
fn a_prefix_is_unknown_after_its_scope() {
    let error = parse_str(r#"<a><b xmlns:p="u"><p:c/></b><p:c/></a>"#, &ParseOptions::default()).unwrap_err();
    assert!(error.to_string().contains("p"), "{error}");
}

#[test]
fn elements_and_attributes_without_prefix_differ() {
    assert_eq!(names(r#"<n xmlns="u"><m n="" m=""/><n/></n>"#), ["Q{u}n", "Q{u}m", "@Q{}n", "@Q{}m", "Q{u}n"]);
}

#[test]
fn many_names_stay_apart() {
    let mut xml = String::from("<r>");
    for i in 0..3000 {
        write!(xml, "<e{0} a{0}=''/>", i % 1500).unwrap();
    }
    xml.push_str("</r>");
    let names = names(&xml);
    assert_eq!(names.len(), 6001);
    for i in [0, 7, 8, 9, 1023, 1024, 1499, 1500, 2999] {
        assert_eq!(names[1 + 2 * i], format!("Q{{}}e{}", i % 1500));
        assert_eq!(names[2 + 2 * i], format!("@Q{{}}a{}", i % 1500));
    }
}

#[test]
fn the_same_attribute_twice() {
    // Before and after the parser changes the way in which it looks for them.
    for count in [1, 15, 16, 17, 18, 100] {
        for twice in [0, count - 1] {
            let mut tag: String = (0..count).map(|i| format!(" a{i}=''")).collect();
            assert!(parse_str(&format!("<r{tag}/>"), &ParseOptions::default()).is_ok());
            write!(tag, " a{twice}=''").unwrap();
            let error = parse_str(&format!("<r{tag}/>"), &ParseOptions::default()).unwrap_err();
            assert!(error.to_string().contains("duplicate attribute"), "{count} {twice}: {error}");

            let mut tag: String = (0..count).map(|i| format!(" p:a{i}=''")).collect();
            write!(tag, " q:a{twice}=''").unwrap();
            let xml = format!("<r xmlns:p='u' xmlns:q='u'{tag}/>");
            let error = parse_str(&xml, &ParseOptions::default()).unwrap_err();
            assert!(error.to_string().contains("duplicate attribute"), "{count} {twice}: {error}");
        }
    }
}

#[test]
fn positions_after_plain_text_and_other_characters() {
    for (xml, line, column) in [
        ("<a>plain \u{1}</a>", 1, 10),
        ("<a>\u{e4}\u{20ac}plain\u{1}</a>", 1, 11),
        ("<a>x\n\ty\u{1}</a>", 2, 3),
        ("<a>\u{7f}z\n\n\u{e4}\u{1}</a>", 3, 2),
    ] {
        let error = parse_str(xml, &ParseOptions::default()).unwrap_err();
        let place = error.location().unwrap();
        assert_eq!((place.line, place.column), (line, column), "{xml:?}");
    }
}

#[test]
fn attribute_values_with_and_without_special_characters() {
    let xml = "<a b='plain' c='x\ty\nz' d='\"&lt;&#65;' e='\u{e4} &amp; \u{20ac}' f=\"it's\" g=''/>";
    let document = parse_str(xml, &ParseOptions::default()).unwrap();
    let a = document.root().children().next().unwrap();
    let value = |name: &str| a.attribute(None, name).unwrap();
    let found: Vec<String> = ["b", "c", "d", "e", "f", "g"].iter().map(|n| value(n).string_value()).collect();
    assert_eq!(found, ["plain", "x y z", "\"<A", "\u{e4} & \u{20ac}", "it's", ""]);
    assert!(parse_str("<a b='x<y'/>", &ParseOptions::default()).is_err());
    assert!(parse_str("<a b='xy", &ParseOptions::default()).is_err());
}
