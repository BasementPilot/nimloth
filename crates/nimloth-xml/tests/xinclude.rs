//! Inclusion of documents and texts (XInclude 1.1).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::HashMap;
use std::sync::Arc;

use nimloth_xdm::{Document, Error, NimlothCode, Result, WorkBudget};
use nimloth_xml::{ParseOptions, ResourceResolver, parse_str, parse_str_within, serialize_node, validate_document};

const XI: &str = r#"xmlns:xi="http://www.w3.org/2001/XInclude""#;

struct Files(HashMap<String, Vec<u8>>);

impl ResourceResolver for Files {
    fn load(&self, uri: &str, _: Option<&str>) -> Result<Option<Vec<u8>>> {
        match uri {
            "http://t/denied" => Err(Error::nimloth(NimlothCode::Resource, "access denied")),
            "http://t/huge" => Err(Error::limit("too large")),
            _ => Ok(self.0.get(uri).cloned()),
        }
    }
}

fn options(files: &[(&str, &[u8])]) -> ParseOptions {
    let files = files.iter().map(|(name, content)| (format!("http://t/{name}"), content.to_vec())).collect();
    ParseOptions {
        resolver: Some(Arc::new(Files(files))),
        document_uri: Some("http://t/main.xml".to_owned()),
        xinclude: true,
        ..ParseOptions::default()
    }
}

fn with_files(files: &[(&str, &str)]) -> ParseOptions {
    let files: Vec<(&str, &[u8])> = files.iter().map(|(name, content)| (*name, content.as_bytes())).collect();
    options(&files)
}

fn parse(text: &str, files: &[(&str, &str)]) -> Result<Document> {
    parse_str(text, &with_files(files))
}

/// The document element `x` with `content`, after the inclusions.
#[track_caller]
fn included(content: &str, files: &[(&str, &str)]) -> String {
    let document = parse(&format!("<x {XI}>{content}</x>"), files).unwrap();
    let text = serialize_node(&document.root());
    let start = format!("<x {XI}>");
    text.strip_prefix(&start).and_then(|t| t.strip_suffix("</x>")).unwrap_or(&text).to_owned()
}

#[track_caller]
fn fails(content: &str, files: &[(&str, &str)], code: &str, message: &str) {
    let error = parse(&format!("<x {XI}>{content}</x>"), files).map(|d| serialize_node(&d.root())).unwrap_err();
    assert_eq!(error.code().local_name(), code, "{content}: {error}");
    assert!(error.message().contains(message), "{content}: {error}");
}

#[test]
fn documents() {
    let files = [
        ("a.xml", "<?xml version='1.0'?><!--c--><a><b/>t</a><?p d?>"),
        ("d/b.xml", "<!DOCTYPE b [<!ATTLIST b k CDATA 'v'>]><b/>"),
        ("latin.xml", "<?xml version='1.0' encoding='UTF-8'?><l>\u{e4}</l>"),
    ];
    assert_eq!(
        included("1<xi:include href='a.xml'/>2", &files),
        "1<!--c--><a xml:base=\"http://t/a.xml\"><b/>t</a><?p d?>2"
    );
    assert_eq!(included("<xi:include href='d/b.xml'/>", &files), "<b k=\"v\" xml:base=\"http://t/d/b.xml\"/>");
    for parse in ["xml", "application/xml", "text/xml", "application/x+xml", "image/svg+XML;charset=utf-8"] {
        let content = format!("<xi:include href='latin.xml' parse='{parse}'/>");
        assert_eq!(included(&content, &files), "<l xml:base=\"http://t/latin.xml\">\u{e4}</l>", "{parse}");
    }
    // Twice, and with content and attributes that do not matter.
    let content = "<xi:include href='a.xml' xpointer='element(/1/1)' foo='1'>ignored<z/><!--c--></xi:include>";
    let b = "<b xml:base=\"http://t/a.xml\"/>";
    assert_eq!(included(&content.repeat(2), &files), b.repeat(2));
    // The document element itself.
    let document = parse(&format!("<!--1--><xi:include href='a.xml' {XI}/>"), &files).unwrap();
    assert_eq!(serialize_node(&document.root()), "<!--1--><!--c--><a xml:base=\"http://t/a.xml\"><b/>t</a><?p d?>");
    assert_eq!(document.document_uri(), Some("http://t/main.xml"));
    // Without the option, the elements stay.
    let options = ParseOptions { xinclude: false, ..with_files(&files) };
    let text = format!("<xi:include href=\"a.xml\" {XI}/>");
    assert!(serialize_node(&parse_str(&text, &options).unwrap().root()).contains("href"));
}

#[test]
fn nested_documents() {
    let part = format!("<b {XI}><xi:include href='../c.xml'/><xi:include href='c.xml'/></b>");
    let files = [("d/b.xml", part.as_str()), ("c.xml", "<c n='1'/>"), ("d/c.xml", "<c n='2'/>")];
    let document = parse(&format!("<x {XI}><xi:include href='d/b.xml'/></x>"), &files).unwrap();
    let bases: Vec<_> = document
        .root()
        .axis(nimloth_xdm::node::Axis::Descendant)
        .map(|n| format!("{} {}", n.name().unwrap().local_name(), n.base_uri().unwrap()))
        .collect();
    assert_eq!(bases, ["x http://t/main.xml", "b http://t/d/b.xml", "c http://t/c.xml", "c http://t/d/c.xml"]);
    // A pointer refers to the result of the inclusions.
    let content = "<xi:include href='d/b.xml' xpointer='element(/1/2)'/>";
    assert_eq!(included(content, &files), "<c n=\"2\" xml:base=\"http://t/d/c.xml\"/>");
}

#[test]
fn parts_of_the_same_document() {
    // The example of §4.7: the second one refers to the first.
    let files = [("something.xml", "<s/>")];
    let content = "<xi:include href='something.xml'/><xi:include xpointer='element(/1/1)' parse='application/xml'/>";
    assert_eq!(included(content, &files), "<s xml:base=\"http://t/something.xml\"/>".repeat(2));
    let content = "<y><z xml:id='i'>1<q/></z></y><xi:include fragid='i' set-xml-id=''/><xi:include href='main.xml' xpointer='element(i/1)'/>";
    assert_eq!(included(content, &[]), "<y><z xml:id=\"i\">1<q/></z></y><z>1<q/></z><q/>");
    // `xpointer` counts if they differ.
    let content = "<a/><b/><xi:include xpointer='element(/1/1)' fragid='element(/1/2)'/>";
    assert_eq!(included(content, &[]), "<a/><b/><a/>");
    // IDs of the DTD.
    let text = format!("<!DOCTYPE x [<!ATTLIST a i ID #IMPLIED>]><x {XI}><a i='k'/><xi:include xpointer='k'/></x>");
    let document = parse(&text, &[]).unwrap();
    assert!(serialize_node(&document.root()).ends_with("<a i=\"k\"/><a i=\"k\"/></x>"));
    assert_eq!(document.element_with_id("k").unwrap().axis(nimloth_xdm::node::Axis::PrecedingSibling).count(), 0);
    // Without a base URI, too.
    let options = ParseOptions { document_uri: None, ..with_files(&[]) };
    let text = format!("<x {XI}><a/><xi:include href='' xpointer='element(/1/1)'/></x>");
    assert!(serialize_node(&parse_str(&text, &options).unwrap().root()).ends_with("<a/><a/></x>"));
}

#[test]
fn pointers() {
    let files = [("a.xml", "<a><b xml:id='i'><c/><d/></b></a>")];
    let b = "<b xml:id=\"i\" xml:base=\"http://t/a.xml\"><c/><d/></b>";
    let d = "<d xml:base=\"http://t/a.xml\"/>";
    for (pointer, expected) in [
        ("i", b),
        ("element(i)", b),
        ("element(/1/1)", b),
        ("element(i/2)", d),
        ("xmlns(p=urn:p) xpointer(//b) element(/7)element(/1/1/2)", d),
    ] {
        let content = format!("<xi:include href='a.xml' xpointer='{pointer}'/>");
        assert_eq!(included(&content, &files), expected, "{pointer}");
    }
    for pointer in ["j", "element(/2)", "element(/1/1/3)", "xpointer(//b)", "element(/0)", "1", "", "element(/1/1"] {
        let content = format!("<xi:include href='a.xml' xpointer='{pointer}'");
        fails(&format!("{content}/>"), &files, "NMLT0004", "cannot include");
        let content = format!("{content}><xi:fallback>f</xi:fallback></xi:include>");
        assert_eq!(included(&content, &files), "f", "{pointer}");
    }
}

#[test]
fn texts() {
    let files = [("t.txt", "a<b>\r\n&amp;\n"), ("empty", ""), ("main.xml", "itself")];
    assert_eq!(included("<xi:include href='t.txt' parse='text'/>!", &files), "a&lt;b&gt;&#xD;\n&amp;amp;\n!");
    for parse in ["text/plain", "text/x-unknown", "TEXT/css; charset=utf-8"] {
        let content = format!("<xi:include href='t.txt' parse='{parse}' fragid='line=1,2'/>");
        assert_eq!(included(&content, &files), "&amp;amp;\n", "{parse}");
    }
    assert_eq!(included("<a>1<xi:include href='empty' parse='text'/>2</a>", &files), "<a>12</a>");
    assert_eq!(included("<xi:include href='' parse='text'/>", &files), "itself");
    assert_eq!(included("<xi:include parse='text'/>", &files), "itself");
    // Neighbouring texts are one node.
    let document = parse(&format!("<x {XI}>1<xi:include href='t.txt' parse='text'/>2</x>"), &files).unwrap();
    assert_eq!(document.root().children().next().unwrap().children().count(), 1);
    fails("<xi:include href='t.txt' parse='text' fragid='char=0,1;length=1'/>", &files, "NMLT0004", "has changed");
}

#[test]
fn encodings_of_texts() {
    let files: [(&str, &[u8]); 6] = [
        ("latin", b"\xe4"),
        ("mark", b"\xef\xbb\xbfa"),
        ("utf16", b"\xff\xfe\xe4\0"),
        ("zero", b"a\0"),
        ("control", b"\x01"),
        ("sjis", b"\x82\xa0"),
    ];
    let include = |version: &str, name: &str, encoding: &str| {
        let encoding = if encoding.is_empty() { String::new() } else { format!("encoding='{encoding}'") };
        let text =
            format!("<?xml version='{version}'?><x {XI}><xi:include href='{name}' parse='text' {encoding}/></x>");
        parse_str(&text, &options(&files))
            .map(|d| d.root().string_value())
            .map_err(|e| e.code().local_name().to_owned())
    };
    assert_eq!(include("1.0", "latin", "ISO-8859-1").unwrap(), "\u{e4}");
    assert_eq!(include("1.0", "mark", "").unwrap(), "a");
    assert_eq!(include("1.0", "mark", "utf-8").unwrap(), "a");
    assert_eq!(include("1.0", "utf16", "").unwrap(), "\u{e4}");
    assert_eq!(include("1.0", "utf16", "UTF-16").unwrap(), "\u{e4}");
    assert_eq!(include("1.0", "sjis", "Shift_JIS").unwrap(), "\u{3042}");
    // Wrong bytes and characters are fatal, unknown encodings are not.
    assert_eq!(include("1.0", "latin", ""), Err("NMLT0009".to_owned()));
    assert_eq!(include("1.0", "latin", "x-unknown"), Err("NMLT0004".to_owned()));
    assert_eq!(include("1.0", "control", ""), Err("NMLT0009".to_owned()));
    assert_eq!(include("1.1", "control", "").unwrap(), "\u{1}");
    assert_eq!(include("1.1", "zero", ""), Err("NMLT0009".to_owned()));
}

#[test]
fn fallbacks() {
    let files = [("a.xml", "<a/>"), ("bad.xml", "<a>"), ("odd.xml", "<?xml version='1.0' encoding='x-odd'?><a/>")];
    let with = |attributes: &str, fallback: &str| {
        format!("<xi:include {attributes}><xi:fallback>{fallback}</xi:fallback></xi:include>")
    };
    for attributes in [
        "href='none.xml'",
        "href='denied'",
        "href='odd.xml'",
        "href='none.txt' parse='text'",
        "href='a.xml' parse='application/json'",
        "href='a.xml' parse=''",
        "href='a.xml' parse='+xml'",
    ] {
        assert_eq!(included(&with(attributes, "f<g/>"), &files), "f<g/>", "{attributes}");
        fails(&format!("<xi:include {attributes}/>"), &files, "NMLT0004", "cannot include");
    }
    assert_eq!(included(&format!("1{}", with("href='none.xml'", "")), &files), "1");
    // Nested in different ways.
    let inner = with("href='none.xml'", "2");
    assert_eq!(included(&with("href='none.xml'", &format!("1{inner}<b>{inner}</b>")), &files), "12<b>2</b>");
    let content = with("href='none.xml'", "<xi:include href='a.xml'/>");
    assert_eq!(included(&content, &files), "<a xml:base=\"http://t/a.xml\"/>");
    // What is not used is not checked.
    let content = with("href='a.xml'", "<xi:include/><xi:fallback/><xi:other/>");
    assert_eq!(included(&content, &files), "<a xml:base=\"http://t/a.xml\"/>");
    fails(&with("href='none.xml'", "<b><xi:other/></b>"), &files, "NMLT0009", "cannot contain an element xi:other");
    fails(&with("href='none.xml'", "<xi:include/>"), &files, "NMLT0009", "needs href");
    // Fatal errors have no fallback.
    fails(&with("href='bad.xml'", "f"), &files, "NMLT0003", "(in http://t/bad.xml, line 1");
    fails(&with("href='huge'", "f"), &files, "NMLT0001", "too large");
    // Without a resolver there is nothing.
    let options = ParseOptions { resolver: None, ..with_files(&[]) };
    let text = format!("<x {XI}>{}</x>", with("href='a.xml'", "f"));
    assert_eq!(parse_str(&text, &options).unwrap().root().string_value(), "f");
}

#[test]
fn wrong_elements() {
    let files = [("a.xml", "<a/>")];
    for (content, message) in [
        ("<xi:include/>", "needs href, xpointer or fragid"),
        ("<xi:include href=''/>", "includes itself"),
        ("<xi:include href='a.xml#b'/>", "fragment identifier"),
        ("<xi:include href='a.xml#'/>", "fragment identifier"),
        ("<xi:include href='%zz'/>", "not a valid reference"),
        ("<xi:include href='a.xml' parse='text' xpointer='b'/>", "xpointer cannot"),
        ("<xi:include href='a.xml' parse='text' set-xml-id='b'/>", "set-xml-id cannot"),
        ("<xi:include href='a.xml' accept='\u{e4}'/>", "'accept'"),
        ("<xi:include href='a.xml' accept-language='&#9;'/>", "'accept-language'"),
        ("<xi:include href='a.xml'><xi:fallback/><xi:fallback/></xi:include>", "more than one"),
        ("<xi:include href='a.xml'><xi:include href='a.xml'/></xi:include>", "cannot contain an element xi:include"),
        ("<xi:include href='a.xml'><xi:other/></xi:include>", "cannot contain an element xi:other"),
        ("<xi:fallback/>", "must be a child"),
        ("<y><xi:fallback/></y>", "must be a child"),
        (
            "<xi:include href='a.xml' xmlns:l='http://www.w3.org/2001/XInclude/local-attributes' l:xmlns='u'/>",
            "no attribute 'xmlns'",
        ),
    ] {
        fails(content, &files, "NMLT0009", message);
    }
    // Other elements of the namespace say nothing.
    assert_eq!(included("<xi:other/>", &[]), "<xi:other/>");
    // Spaces are escaped, and characters of IRIs stay.
    let spaces = [("a%20%7Bb%7D\u{e4}.xml", "<a/>")];
    let base = "<a xml:base=\"http://t/a%20%7Bb%7D\u{e4}.xml\"/>";
    assert_eq!(included("<xi:include href='a {b}\u{e4}.xml'/>", &spaces), base);
    // The line is known if it is recorded.
    let options = ParseOptions { line_numbers: true, ..with_files(&[]) };
    let error = parse_str(&format!("<x {XI}>\n<xi:include/></x>"), &options).unwrap_err();
    assert!(error.message().ends_with("(in http://t/main.xml, line 2)"), "{error}");
}

#[test]
fn document_elements() {
    let files = [("a.xml", "<a/>"), ("t", "t"), ("space", " ")];
    for (element, message) in [
        ("href='t' parse='text'/", "no text in place"),
        ("href='space' parse='text'/", "no text in place"),
        ("href='none'><xi:fallback/></xi:include", "one document element"),
        ("href='none'><xi:fallback><a/><b/></xi:fallback></xi:include", "one document element"),
        ("href='none'><xi:fallback><!--c--></xi:fallback></xi:include", "one document element"),
        ("href='none'><xi:fallback>\n<a/></xi:fallback></xi:include", "no text in place"),
    ] {
        let error = parse(&format!("<xi:include {XI} {element}>"), &files).unwrap_err();
        assert_eq!(error.code().local_name(), "NMLT0009", "{element}");
        assert!(error.message().contains(message), "{element}: {error}");
        // The same for a document that is included.
        let part = format!("<xi:include {XI} {element}>");
        let files = [&files[..], &[("part.xml", part.as_str())]].concat();
        fails("<xi:include href='part.xml'/>", &files, "NMLT0009", message);
    }
    let text = format!("<xi:include {XI} href='none'><xi:fallback><!--c--><a/><?p?></xi:fallback></xi:include>");
    assert_eq!(serialize_node(&parse(&text, &[]).unwrap().root()), format!("<!--c--><a {XI}/><?p?>"));
}

#[test]
fn loops() {
    let xi = |attributes: &str| format!("<a {XI}><xi:include {attributes}/></a>");
    let (itself, other, third, part) = (
        xi("href='itself.xml'"),
        xi("href='third.xml'"),
        xi("href='other.xml'"),
        xi("href='main.xml' xpointer='element(/1)'"),
    );
    let files = [
        ("itself.xml", itself.as_str()),
        ("other.xml", other.as_str()),
        ("third.xml", third.as_str()),
        ("part.xml", part.as_str()),
    ];
    for content in [
        "<xi:include href='main.xml'/>",
        "<xi:include href='itself.xml'/>",
        "<xi:include href='other.xml'/>",
        "<xi:include href='part.xml'/>",
        "<xi:include xpointer='element(/1)'/>",
        "<xi:include xpointer='element(/1/1)'/>",
        "<a><xi:include xpointer='element(/1/2)'/></a><b><xi:include xpointer='element(/1/1)'/></b>",
    ] {
        fails(content, &files, "NMLT0009", "includes itself");
    }
    // These are none (§4.2.7).
    let files = [("main.xml", "text"), ("a.xml", "<a/>")];
    assert_eq!(included("<xi:include href='main.xml' parse='text'/>", &files), "text");
    assert_eq!(included("<a/><xi:include href='main.xml' xpointer='element(/1/1)'/>", &files), "<a/><a/>");
}

#[test]
fn attributes() {
    let files = [
        ("a.xml", "<a k='1' xml:id='i' p:q='1' xmlns:p='urn:p'/>"),
        ("b.xml", "<b xmlns:p='urn:other'/>"),
        ("c.xml", "<c xmlns:p='urn:other' xmlns:p1='urn:more'/>"),
    ];
    let local = "xmlns:l='http://www.w3.org/2001/XInclude/local-attributes'";
    let content = format!("<xi:include href='a.xml' {local} l:k='2' l:n='3' xmlns:p='urn:p' p:q='4' xml:space='x'/>");
    assert_eq!(
        included(&content, &files),
        "<a xmlns:p=\"urn:p\" k=\"2\" xml:id=\"i\" p:q=\"4\" n=\"3\" xml:base=\"http://t/a.xml\"/>"
    );
    // The prefix can mean something else there.
    let content = "<xi:include href='b.xml' xmlns:p='urn:p' p:q='4'/>";
    assert_eq!(
        included(content, &files),
        "<b xmlns:p=\"urn:other\" xmlns:p1=\"urn:p\" p1:q=\"4\" xml:base=\"http://t/b.xml\"/>"
    );
    let content = "<xi:include href='c.xml' xmlns:p='urn:p' p:q='4'/>";
    assert!(included(content, &files).contains("xmlns:p2=\"urn:p\" p2:q=\"4\""));
    // Identifiers.
    let content = "<xi:include href='a.xml' set-xml-id='j'/><xi:include href='b.xml' set-xml-id='k'/>";
    let document = parse(&format!("<x {XI}>{content}</x>"), &files).unwrap();
    let name = |id: &str| document.element_with_id(id).map(|n| n.name().unwrap().local_name().to_owned());
    assert_eq!((name("i"), name("j"), name("k")), (None, Some("a".to_owned()), Some("b".to_owned())));
    // Those of the outer element win, and what is not at the top gets none.
    let content = "<y><z/><xi:include xpointer='element(/1/1/1)' xmlns:p='urn:p' p:q='1' p:r='1'/></y>\
        <xi:include xpointer='element(/1/1/2)' xmlns:p='urn:p' p:q='2'/>";
    assert!(included(content, &[]).ends_with("</y><z xmlns:p=\"urn:p\" p:q=\"2\" p:r=\"1\"/>"));
    let content =
        "<xi:include href='none' xmlns:p='urn:p' p:q='1'><xi:fallback>t<y><z/></y></xi:fallback></xi:include>";
    assert!(included(content, &[]).ends_with("p:q=\"1\"><z/></y>"));
}

#[test]
fn namespaces() {
    // The same declarations are not repeated, and the default namespace of
    // the parent does not apply.
    let files = [
        ("a.xml", "<a xmlns:p='urn:p'><p:b/></a>"),
        ("b.xml", "<b xmlns='urn:b' xmlns:p='urn:p' xmlns:q='urn:q'><c><d/></c></b>"),
    ];
    let content = "<y xmlns='urn:b' xmlns:p='urn:p'><xi:include href='a.xml'/><xi:include href='b.xml' xpointer='element(/1/1)'/></y>";
    assert_eq!(
        included(content, &files),
        "<y xmlns=\"urn:b\" xmlns:p=\"urn:p\"><a xmlns=\"\" xml:base=\"http://t/a.xml\"><p:b/></a>\
         <c xmlns:q=\"urn:q\" xml:base=\"http://t/b.xml\"><d/></c></y>"
    );
}

#[test]
fn bases_and_languages() {
    let files = [
        ("d/a.xml", "<a xml:lang='de'><b/><c xml:base='e/'/><d xml:lang=''/><?p?></a>"),
        ("plain.xml", "<a/>"),
        ("english.xml", "<a xml:lang='EN'/>"),
    ];
    let content = "<xi:include href='d/a.xml' xpointer='element(/1/1)'/>";
    assert_eq!(included(content, &files), "<b xml:base=\"http://t/d/a.xml\" xml:lang=\"de\"/>");
    let content = "<xi:include href='d/a.xml' xpointer='element(/1/2)'/>";
    assert_eq!(included(content, &files), "<c xml:base=\"http://t/d/e/\" xml:lang=\"de\"/>");
    let content = "<xi:include href='d/a.xml' xpointer='element(/1/3)'/>";
    assert_eq!(included(content, &files), "<d xml:lang=\"\" xml:base=\"http://t/d/a.xml\"/>");
    let content = "<y xml:lang='en'><xi:include href='plain.xml'/><xi:include href='english.xml'/></y>";
    assert_eq!(
        included(content, &files),
        "<y xml:lang=\"en\"><a xml:base=\"http://t/plain.xml\" xml:lang=\"\"/>\
         <a xml:lang=\"EN\" xml:base=\"http://t/english.xml\"/></y>"
    );
    // References are relative to the base of the element.
    let content = "<y xml:base='d/'><xi:include href='a.xml' xpointer='element(/1/1)'/></y>";
    assert!(included(content, &files).contains("<b xml:base=\"http://t/d/a.xml\""));
    // Comments and processing instructions have no attributes, but the latter
    // a base URI.
    let document = parse(&format!("<x {XI}><xi:include href='pi.xml'/></x>"), &[("pi.xml", "<?p?><a/>")]).unwrap();
    let p = document.root().children().next().unwrap().children().next().unwrap();
    assert_eq!(p.base_uri().as_deref(), Some("http://t/pi.xml"));
    // External entities keep their base URI in an included document.
    let files = [("e.xml", "<!DOCTYPE a [<!ENTITY e SYSTEM 'd/e.ent'>]><a>&e;</a>"), ("d/e.ent", "<b><c/></b>")];
    let document = parse(&format!("<x {XI}><xi:include href='e.xml'/></x>"), &files).unwrap();
    let c = document.root().axis(nimloth_xdm::node::Axis::Descendant).last().unwrap();
    assert_eq!(c.base_uri().as_deref(), Some("http://t/d/e.ent"));
    assert!(included("<xi:include href='e.xml' xpointer='element(/1/1)'/>", &files).contains("http://t/d/e.ent"));
}

#[test]
fn without_fixup() {
    let files = [("d/a.xml", "<a xml:lang='de'><b/><c xml:base='e/'><f/></c></a>")];
    let options = ParseOptions { xinclude_fixup: false, ..with_files(&files) };
    let text = format!(
        "<x {XI}><xi:include href='d/a.xml' xpointer='element(/1/1)' set-xml-id='i'/>\
         <xi:include href='d/a.xml' xpointer='element(/1/2)'/></x>"
    );
    let document = parse_str(&text, &options).unwrap();
    assert!(serialize_node(&document.root()).ends_with("<b xml:id=\"i\"/><c xml:base=\"e/\"><f/></c></x>"));
    let elements = document.root().axis(nimloth_xdm::node::Axis::Descendant);
    let bases: Vec<_> = elements.map(|n| n.base_uri().unwrap()).collect();
    assert_eq!(bases, ["http://t/main.xml", "http://t/d/a.xml", "http://t/d/e/", "http://t/d/e/"]);
}

#[test]
fn entities() {
    let dtd = |name: &str, uri: &str| {
        format!("<!DOCTYPE a [<!NOTATION n PUBLIC 'n'><!ENTITY {name} SYSTEM '{uri}' NDATA n>]><a/>")
    };
    let (one, same, other) = (dtd("u", "1.png"), dtd("u", "1.png"), dtd("u", "2.png"));
    let files = [("one.xml", one.as_str()), ("same.xml", same.as_str()), ("other.xml", other.as_str())];
    let content = "<xi:include href='one.xml'/><xi:include href='same.xml'/>";
    let document = parse(&format!("<x {XI}>{content}</x>"), &files).unwrap();
    assert_eq!(document.unparsed_entity("u").unwrap().system_id, "http://t/1.png");
    fails("<xi:include href='one.xml'/><xi:include href='other.xml'/>", &files, "NMLT0009", "different entities 'u'");
    // Entities that were left out.
    let files = [("s.xml", "<!DOCTYPE a SYSTEM 'none.dtd'><a>&gone;</a>")];
    let options = ParseOptions { skip_unknown_entities: true, ..with_files(&files) };
    let document = parse_str(&format!("<x {XI}><xi:include href='s.xml'/></x>"), &options).unwrap();
    assert_eq!(document.skipped_entities().collect::<Vec<_>>(), ["gone"]);
}

#[test]
fn validation_comes_first() {
    let text = format!(
        "<!DOCTYPE x [<!ELEMENT x (xi:include)><!ATTLIST x xmlns:xi CDATA #IMPLIED>\
         <!ELEMENT xi:include EMPTY><!ATTLIST xi:include href CDATA #REQUIRED>]><x {XI}><xi:include href='a.xml'/></x>"
    );
    let result = validate_document(text.as_bytes(), &with_files(&[("a.xml", "<a/>")]), 10).unwrap();
    assert!(result.is_valid(), "{:?}", result.violations());
    assert!(serialize_node(&result.document().root()).ends_with("<a xml:base=\"http://t/a.xml\"/></x>"));
}

#[test]
fn limits() {
    // Every document includes the next one ten times.
    let levels: Vec<(String, String)> = (0..12)
        .map(|i| {
            let include = format!("<xi:include href='{}.xml'/>", i + 1).repeat(10);
            (format!("{i}.xml"), if i == 11 { "<z/>".to_owned() } else { format!("<a {XI}>{include}</a>") })
        })
        .collect();
    let files: Vec<(&str, &str)> = levels.iter().map(|(name, text)| (name.as_str(), text.as_str())).collect();
    fails("<xi:include href='0.xml'/>", &files, "NMLT0001", "inclusions exceed");
    // The same within one document.
    let parts: String =
        (2..14).map(|i| format!("<a>{}</a>", format!("<xi:include xpointer='element(/1/{i})'/>").repeat(10))).collect();
    fails(&format!("{parts}<z/>"), &[], "NMLT0001", "more than 100000 inclusions");
    let options = ParseOptions { max_entity_expansions: usize::MAX, max_expanded_bytes: 100_000, ..with_files(&[]) };
    let error = parse_str(&format!("<x {XI}>{parts}<z/></x>"), &options).unwrap_err();
    assert_eq!(error.code().local_name(), "NMLT0001");
    // Deeper and deeper.
    let chain: Vec<(String, String)> = (0..5000)
        .map(|i| (format!("{i}.xml"), format!("<a {XI}><xi:include href='{}.xml'/></a>", i + 1)))
        .chain([("5000.xml".to_owned(), "<z/>".to_owned())])
        .collect();
    let files: Vec<(&str, &str)> = chain.iter().map(|(name, text)| (name.as_str(), text.as_str())).collect();
    fails("<xi:include href='0.xml'/>", &files, "NMLT0001", "deeper than 32 levels");
    assert!(included("<xi:include href='4980.xml'/>", &files).contains("<z"));
    let options = ParseOptions { max_entity_nesting: usize::MAX, ..with_files(&files) };
    let _ = parse_str(&format!("<x {XI}><xi:include href='0.xml'/></x>"), &options).map(|_| ());
    // Elements that would be too deep only together.
    let deep = format!("{}{}", "<a>".repeat(3000), "</a>".repeat(3000));
    let content = format!("{}<xi:include href='deep.xml'/>{}", "<b>".repeat(2000), "</b>".repeat(2000));
    fails(&content, &[("deep.xml", &deep)], "NMLT0001", "nesting exceeds 4096");
    // Steps.
    let options = with_files(&[("a.xml", &format!("<a>{}</a>", "<b/>".repeat(10_000)))]);
    let text = format!("<x {XI}>{}</x>", "<xi:include href='a.xml'/>".repeat(100));
    let error = parse_str_within(&text, &options, &WorkBudget::new(100_000)).unwrap_err();
    assert_eq!(error.code().local_name(), "XPDY0130");
    assert!(parse_str(&text, &options).is_ok());
}

#[test]
#[cfg_attr(target_family = "wasm", ignore = "needs threads")]
fn deep_fallbacks_take_no_stack() {
    let open = "<xi:include href='none'><xi:fallback>".repeat(2000);
    let close = "</xi:fallback></xi:include>".repeat(2000);
    let text = format!("{open}<z/>{close}");
    std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(move || assert_eq!(included(&text, &[]), "<z/>"))
        .unwrap()
        .join()
        .unwrap();
}
