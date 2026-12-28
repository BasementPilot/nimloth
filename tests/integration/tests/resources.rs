//! External resources: fn:doc, fn:unparsed-text, fn:collection,
//! fn:json-doc, fn:parse-xml and the environment variable functions.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use nimloth::{Document, Item, Resources, XPath};

fn run(expression: &str, resources: Resources) -> nimloth::Result<String> {
    let result = XPath::builder()
        .base_uri("http://example.org/base/")
        .compile(expression)?
        .context()
        .resources(Arc::new(resources))
        .evaluate()?;
    let parts: Vec<String> = result.iter().map(|i| i.string_value().unwrap()).collect();
    Ok(parts.join(" "))
}

fn code(e: &nimloth::Error) -> String {
    e.code().local_name().to_owned()
}

fn sample() -> Resources {
    let mut r = Resources::new();
    r.add_document(
        "http://example.org/base/a.xml",
        Document::parse("<a><b>1</b><b>2</b></a>").unwrap().as_xdm().clone(),
    );
    r.add_text("http://example.org/base/t.txt", b"line 1\r\nline 2\n".to_vec());
    r.add_text("http://example.org/base/d.json", br#"{"x": [1, 2]}"#.to_vec());
    r.add_text("http://example.org/base/raw.xml", b"<r>raw</r>".to_vec());
    r.add_text("http://example.org/base/latin1.txt", vec![0xE9]);
    let items = vec![Item::Node(Document::parse("<c/>").unwrap().root())];
    r.add_collection(None, items.clone());
    r.add_collection(Some("http://example.org/base/coll"), items);
    r.set_environment_variables(vec![("NIMLOTH_TEST".into(), "yes".into())]);
    r
}

#[test]
fn invalid_arguments() {
    assert_eq!(code(&run("collection('a b<')", sample()).unwrap_err()), "FODC0004");
    assert_eq!(code(&run("uri-collection('%zz')", sample()).unwrap_err()), "FODC0004");
}

#[test]
fn documents() {
    assert_eq!(run("sum(doc('a.xml')//b)", sample()).unwrap(), "3");
    assert_eq!(run("doc('a.xml') is doc('http://example.org/base/a.xml')", sample()).unwrap(), "true");
    assert_eq!(run("doc('raw.xml')/r/string()", sample()).unwrap(), "raw");
    assert_eq!(run("doc-available('missing.xml')", sample()).unwrap(), "false");
    assert_eq!(code(&run("doc('missing.xml')", sample()).unwrap_err()), "FODC0002");
    assert_eq!(code(&run("doc('t.txt')", sample()).unwrap_err()), "FODC0002");
    assert_eq!(code(&run("doc('a b<.xml')", sample()).unwrap_err()), "FODC0005");
    // Nothing is available without resources.
    assert_eq!(code(&run("doc('a.xml')", Resources::new()).unwrap_err()), "FODC0002");
}

#[test]
fn text() {
    assert_eq!(run("unparsed-text('t.txt') => string-length()", sample()).unwrap(), "15");
    assert_eq!(run("string-join(unparsed-text-lines('t.txt'), '|')", sample()).unwrap(), "line 1|line 2");
    assert_eq!(run("unparsed-text('latin1.txt', 'iso-8859-1')", sample()).unwrap(), "\u{e9}");
    assert_eq!(run("unparsed-text-available('latin1.txt')", sample()).unwrap(), "false");
    assert_eq!(code(&run("unparsed-text('latin1.txt')", sample()).unwrap_err()), "FOUT1200");
    assert_eq!(code(&run("unparsed-text('t.txt#frag')", sample()).unwrap_err()), "FOUT1170");
    assert_eq!(code(&run("unparsed-text('nope.txt')", sample()).unwrap_err()), "FOUT1170");
    assert_eq!(run("json-doc('d.json')?x?2", sample()).unwrap(), "2");
}

/// Messages about the content of a resource say which one it is.
#[test]
fn names_of_resources_in_messages() {
    let resources = || {
        let mut resources = sample();
        resources.add_text("http://example.org/base/bad.json", b"[1,]".to_vec());
        resources.add_text("http://example.org/base/control.txt", vec![1]);
        resources.add_text("http://example.org/base/twice.json", b"{\"a\": 1, \"a\": 2}".to_vec());
        resources
    };
    for (expression, expected) in [
        ("json-doc('bad.json')", "FOJS0001 'bad.json': "),
        ("json-doc('twice.json', map{'duplicates': 'reject'})", "FOJS0003 'twice.json': "),
        ("json-doc('latin1.txt')", "FOUT1200 'latin1.txt': "),
        ("unparsed-text('latin1.txt')", "FOUT1200 'latin1.txt': "),
        ("unparsed-text-lines('latin1.txt', 'us-ascii')", "FOUT1190 'latin1.txt': "),
        ("unparsed-text('control.txt')", "FOUT1190 'control.txt': "),
    ] {
        let error = run(expression, resources()).unwrap_err();
        let found = format!("{} {}", code(&error), error.message());
        assert!(found.starts_with(expected), "{expression}: {found}");
    }
    // Errors in the options are not about the resource.
    let error = run("json-doc('d.json', map{'duplicates': 'nope'})", resources()).unwrap_err();
    assert!(code(&error) == "FOJS0005" && !error.message().contains("d.json"), "{error}");
}

#[test]
fn collections() {
    assert_eq!(run("count(collection())", sample()).unwrap(), "1");
    assert_eq!(run("count(collection('coll'))", sample()).unwrap(), "1");
    assert_eq!(code(&run("collection('nope')", sample()).unwrap_err()), "FODC0002");
    assert_eq!(code(&run("collection()", Resources::new()).unwrap_err()), "FODC0002");
}

#[test]
fn parsing() {
    assert_eq!(run("parse-xml('<a x=\"1\"/>')/a/@x/string()", Resources::new()).unwrap(), "1");
    assert_eq!(run("base-uri(parse-xml('<a/>'))", Resources::new()).unwrap(), "http://example.org/base/");
    assert_eq!(run("count(parse-xml-fragment('a<b/>c<d/>')/node())", Resources::new()).unwrap(), "4");
    assert_eq!(
        run("parse-xml-fragment('<?xml version=\"1.0\" encoding=\"UTF-8\"?><x/>')/x => name()", Resources::new())
            .unwrap(),
        "x"
    );
    assert_eq!(code(&run("parse-xml('<a>')", Resources::new()).unwrap_err()), "FODC0006");
    assert_eq!(code(&run("parse-xml('<a/><b/>')", Resources::new()).unwrap_err()), "FODC0006");
    assert_eq!(code(&run("parse-xml-fragment('<a>')", Resources::new()).unwrap_err()), "FODC0006");
    assert_eq!(
        code(&run("parse-xml-fragment('<?xml version=\"1.0\"?><a/>')", Resources::new()).unwrap_err()),
        "FODC0006"
    );
}

#[test]
fn environment_variables() {
    assert_eq!(run("environment-variable('NIMLOTH_TEST')", sample()).unwrap(), "yes");
    assert_eq!(run("count(environment-variable('OTHER'))", sample()).unwrap(), "0");
    assert_eq!(run("available-environment-variables()", sample()).unwrap(), "NIMLOTH_TEST");
    // Hidden unless the host exposes them.
    assert_eq!(run("count(available-environment-variables())", Resources::new()).unwrap(), "0");
}

/// Serves `e.xml` next to the base URI and refuses `no.xml`.
struct Entities;

impl nimloth::ResourceResolver for Entities {
    fn load(&self, uri: &str, _: Option<&str>) -> nimloth::Result<Option<Vec<u8>>> {
        match uri {
            "http://example.org/base/e.xml" => Ok(Some(b"<e><f/></e>".to_vec())),
            "http://example.org/base/no.xml" => {
                Err(nimloth::Error::nimloth(nimloth::NimlothCode::Resource, "not permitted"))
            }
            "http://example.org/base/big.xml" => Err(nimloth::Error::limit("too large")),
            _ => Ok(None),
        }
    }
}

#[test]
fn external_entities() {
    let text = |name: &str| format!("<!DOCTYPE r [<!ENTITY e SYSTEM \"{name}\">]><r>&e;</r>");
    let with = |resolver: bool| {
        let mut r = sample();
        for name in ["e.xml", "no.xml", "big.xml", "other.xml"] {
            r.add_text(&format!("http://example.org/base/doc-{name}"), text(name).into_bytes());
        }
        if resolver {
            r.set_entity_resolver(Some(Arc::new(Entities)));
        }
        r
    };
    assert_eq!(run("count(doc('doc-e.xml')//f)", with(true)).unwrap(), "1");
    assert_eq!(run("doc('doc-e.xml')//f/base-uri()", with(true)).unwrap(), "http://example.org/base/e.xml");
    let parse = |name: &str| format!("count(parse-xml('{}')//f)", text(name));
    assert_eq!(run(&parse("e.xml"), with(true)).unwrap(), "1");
    let failure = |expression: &str, resolver: bool| code(&run(expression, with(resolver)).unwrap_err());
    for name in ["e.xml", "no.xml"] {
        assert_eq!(failure(&format!("doc('doc-{name}')"), false), "NMLT0002");
        assert_eq!(failure(&parse(name), false), "NMLT0002");
    }
    assert_eq!(failure("doc('doc-no.xml')", true), "FODC0002");
    assert_eq!(failure(&parse("no.xml"), true), "FODC0006");
    assert_eq!(failure("doc('doc-big.xml')", true), "NMLT0001");
    assert_eq!(failure("doc('doc-other.xml')", true), "NMLT0002");
    // A validated document keeps the base URIs.
    let xsd = "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:element name='r'/></xs:schema>";
    let schema = nimloth::Schema::builder().schema(&Document::parse(xsd).unwrap()).build().unwrap();
    let options = nimloth::ParseOptions::default()
        .document_uri("http://example.org/base/r.xml".to_owned())
        .resolver(Some(Arc::new(Entities)));
    let document = Document::parse_with(&text("e.xml"), &options).unwrap();
    let validated = schema.validate(&document).unwrap();
    let bases = XPath::compile("string-join(//*/base-uri(), ' ')").unwrap();
    let bases = bases.context().document(&validated).evaluate().unwrap();
    let expected = "http://example.org/base/r.xml http://example.org/base/e.xml http://example.org/base/e.xml";
    assert_eq!(bases.iter().next().unwrap().string_value().unwrap(), expected);
}
