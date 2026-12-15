//! Assembling schemas from several documents, and the syntax of schema
//! documents (XSD 1.1 Part 1 §4.2, §3.17).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{bad, doc, no, ok, schema, wrap};
use pegnix_xdm::{Document, Result};
use pegnix_xml::{ParseOptions, parse_str};
use pegnix_xsd::Schema;

const XS: &str = "xmlns:xs='http://www.w3.org/2001/XMLSchema'";

fn at(uri: &str, text: &str) -> Document {
    let options = ParseOptions { document_uri: Some(uri.to_owned()), ..ParseOptions::default() };
    parse_str(text, &options).unwrap()
}

/// Builds the first document with the others available under `x:/name`.
fn build(documents: &[(&str, String)]) -> Result<Schema> {
    let documents: Vec<(String, String)> =
        documents.iter().map(|(n, t)| (format!("http://x/{n}"), t.clone())).collect();
    let main = at(&documents[0].0, &documents[0].1);
    Schema::builder()
        .schema(&main)
        .resolver(move |uri| documents.iter().find(|(n, _)| n == uri).map(|(n, t)| Ok(at(n, t))))
        .build()
}

#[track_caller]
fn fails(documents: &[(&str, String)], rule: &str) {
    let e = build(documents).unwrap_err();
    assert!(e.message().starts_with(rule), "expected {rule}: {e}");
}

#[test]
fn include_and_chameleon() {
    let main = format!(
        "<xs:schema {XS} xmlns:t='urn:t' targetNamespace='urn:t' elementFormDefault='qualified'>
           <xs:include schemaLocation='types.xsd'/><xs:include schemaLocation='types.xsd'/><xs:element name='r' type='t:c'/></xs:schema>"
    );
    let types = format!(
        "<xs:schema {XS}><xs:include schemaLocation='types.xsd'/><xs:complexType name='c'><xs:sequence><xs:element name='a' type='n'/></xs:sequence></xs:complexType>
           <xs:simpleType name='n'><xs:restriction base='xs:int'/></xs:simpleType></xs:schema>"
    );
    let s = build(&[("main.xsd", main.clone()), ("types.xsd", types)]).unwrap();
    // elementFormDefault is that of the included document.
    ok(&s, "<r xmlns='urn:t'><a xmlns=''>1</a></r>");
    no(&s, "<r xmlns='urn:t'><a xmlns=''>x</a></r>", "cvc-datatype-valid");
    fails(
        &[("main.xsd", main.clone()), ("types.xsd", format!("<xs:schema {XS} targetNamespace='urn:u'/>"))],
        "src-include.2.1",
    );
    // Unresolved locations only matter if something is missing.
    let e = build(&[("main.xsd", main)]).unwrap_err();
    assert!(e.message().starts_with("src-resolve") && e.message().contains("http://x/types.xsd"), "{e}");
}

#[test]
fn circular_includes() {
    let a = format!("<xs:schema {XS}><xs:include schemaLocation='b.xsd'/><xs:element name='a' type='b'/></xs:schema>");
    let b = format!(
        "<xs:schema {XS}><xs:include schemaLocation='a.xsd'/><xs:complexType name='b'><xs:sequence><xs:element ref='a' minOccurs='0'/></xs:sequence></xs:complexType></xs:schema>"
    );
    ok(&build(&[("a.xsd", a), ("b.xsd", b)]).unwrap(), "<a><a/></a>");
}

#[test]
fn imports() {
    let main = |import: &str| {
        format!(
            "<xs:schema {XS} xmlns:o='urn:o' targetNamespace='urn:t'>{import}<xs:element name='r'><xs:complexType><xs:sequence><xs:element ref='o:e'/></xs:sequence></xs:complexType></xs:element></xs:schema>"
        )
    };
    let other = format!("<xs:schema {XS} targetNamespace='urn:o'><xs:element name='e' type='xs:int'/></xs:schema>");
    let import = "<xs:import namespace='urn:o' schemaLocation='o.xsd'/>";
    let s = build(&[("main.xsd", main(import)), ("o.xsd", other.clone())]).unwrap();
    ok(&s, "<r xmlns='urn:t'><e xmlns='urn:o'>1</e></r>");
    fails(&[("main.xsd", main("")), ("o.xsd", other.clone())], "src-resolve.4");
    fails(&[("main.xsd", main("<xs:import namespace='urn:t'/>"))], "src-import.1");
    fails(
        &[("main.xsd", main("<xs:import namespace='urn:x' schemaLocation='o.xsd'/>")), ("o.xsd", other.clone())],
        "src-import.3",
    );
    // Found by namespace.
    let s = Schema::builder()
        .schema(&doc(&main("<xs:import namespace='urn:o'/>")))
        .available(&doc(&other))
        .build()
        .unwrap();
    no(&s, "<r xmlns='urn:t'><e xmlns='urn:o'>x</e></r>", "cvc-datatype-valid");
    // Never fetched without the host's help.
    assert!(Schema::parse(&main(import)).is_err());
}

#[test]
fn xml_namespace_attributes() {
    let s = schema(
        "<xs:import namespace='http://www.w3.org/XML/1998/namespace'/>
         <xs:element name='r'><xs:complexType><xs:attribute ref='xml:lang'/><xs:attribute ref='xml:space'/><xs:attribute ref='xml:id'/></xs:complexType></xs:element>
         <xs:element name='s'><xs:complexType><xs:attributeGroup ref='xml:specialAttrs'/></xs:complexType></xs:element>",
    );
    ok(&s, "<r xml:lang='de' xml:space='preserve' xml:id='a'/>");
    ok(&s, "<r xml:lang=''/>");
    no(&s, "<r xml:space='maybe'/>", "cvc-attribute.3");
    ok(&s, "<s xml:base='http://x/'/>");
}

#[test]
fn redefine() {
    let base = format!(
        "<xs:schema {XS}><xs:complexType name='t'><xs:sequence><xs:element name='a'/></xs:sequence></xs:complexType>
           <xs:simpleType name='n'><xs:restriction base='xs:int'/></xs:simpleType>
           <xs:group name='g'><xs:sequence><xs:element name='x'/><xs:element name='y' minOccurs='0'/></xs:sequence></xs:group>
           <xs:attributeGroup name='ag'><xs:attribute name='p'/></xs:attributeGroup>
           <xs:element name='r' type='t'/><xs:element name='n' type='n'/><xs:element name='g'><xs:complexType><xs:group ref='g'/><xs:attributeGroup ref='ag'/></xs:complexType></xs:element></xs:schema>"
    );
    let main =
        |body: &str| format!("<xs:schema {XS}><xs:redefine schemaLocation='base.xsd'>{body}</xs:redefine></xs:schema>");
    let s = build(&[
        (
            "main.xsd",
            main(
                "<xs:complexType name='t'><xs:complexContent><xs:extension base='t'><xs:sequence><xs:element name='b' type='n'/><xs:element name='c' type='t' minOccurs='0'/></xs:sequence></xs:extension></xs:complexContent></xs:complexType>
                 <xs:simpleType name='n'><xs:restriction base='n'><xs:maxInclusive value='9'/></xs:restriction></xs:simpleType>
                 <xs:group name='g'><xs:sequence><xs:group ref='g'/><xs:element name='z'/></xs:sequence></xs:group>
                 <xs:attributeGroup name='ag'><xs:attributeGroup ref='ag'/><xs:attribute name='q'/></xs:attributeGroup>",
            ),
        ),
        ("base.xsd", base.clone()),
    ])
    .unwrap();
    ok(&s, "<r><a/><b>9</b><c><a/><b>1</b></c></r>");
    no(&s, "<r><a/><b>10</b></r>", "cvc-datatype-valid");
    no(&s, "<r><a/><b>1</b><c><a/></c></r>", "cvc-complex-type.2.4");
    ok(&s, "<g p='1' q='2'><x/><z/></g>");
    no(&s, "<g><x/></g>", "cvc-complex-type.2.4");
    let f = |body: &str, rule: &str| fails(&[("main.xsd", main(body)), ("base.xsd", base.clone())], rule);
    f("<xs:simpleType name='n'><xs:restriction base='xs:int'/></xs:simpleType>", "src-redefine.5");
    f("<xs:simpleType name='unknown'><xs:restriction base='xs:int'/></xs:simpleType>", "src-redefine");
    f("<xs:group name='g'><xs:sequence><xs:element name='z'/></xs:sequence></xs:group>", "src-redefine.6.2.2");
    f(
        "<xs:group name='g'><xs:sequence><xs:group ref='g'/><xs:group ref='g'/></xs:sequence></xs:group>",
        "src-redefine.6.1.1",
    );
    f("<xs:attributeGroup name='ag'><xs:attribute name='z'/></xs:attributeGroup>", "src-redefine.7.2.2");
    fails(
        &[("main.xsd", main("<xs:simpleType name='n'><xs:restriction base='n'/></xs:simpleType>"))],
        "src-redefine.2",
    );
}

#[test]
fn override_documents() {
    let base =
        format!("<xs:schema {XS}><xs:include schemaLocation='inner.xsd'/><xs:element name='r' type='t'/></xs:schema>");
    let inner =
        format!("<xs:schema {XS}><xs:simpleType name='t'><xs:restriction base='xs:int'/></xs:simpleType></xs:schema>");
    let main = format!(
        "<xs:schema {XS}><xs:override schemaLocation='base.xsd'><xs:simpleType name='t'><xs:restriction base='xs:boolean'/></xs:simpleType>
           <xs:simpleType name='unused'><xs:restriction base='xs:int'/></xs:simpleType></xs:override></xs:schema>"
    );
    let s = build(&[("main.xsd", main), ("base.xsd", base), ("inner.xsd", inner)]).unwrap();
    ok(&s, "<r>true</r>");
    no(&s, "<r>5</r>", "cvc-datatype-valid");
}

#[test]
fn conditional_inclusion() {
    let s = schema(
        "<xs:element name='a' type='xs:int' vc:minVersion='1.1'/><xs:element name='a' type='xs:string' vc:maxVersion='1.1'/>
         <xs:element name='b' vc:minVersion='1.2'/><xs:element name='c' vc:typeAvailable='xs:int xs:nope'/><xs:element name='d' vc:typeUnavailable='xs:nope'/>
         <xs:element name='e' vc:facetAvailable='xs:maxScale'/>",
    );
    no(&s, "<a>x</a>", "cvc-datatype-valid");
    no(&s, "<b/>", "cvc-elt.1");
    no(&s, "<c/>", "cvc-elt.1");
    ok(&s, "<d/>");
    no(&s, "<e/>", "cvc-elt.1");
}

#[test]
fn schema_syntax() {
    for (body, rule) in [
        ("<xs:element/>", "s4s-att-must-appear"),
        ("<xs:element name='1'/>", "s4s-att-invalid-value"),
        ("<xs:element name='a' nope='1'/>", "s4s-att-not-allowed"),
        ("<xs:element name='a' minOccurs='0'/>", "s4s-att-not-allowed"),
        ("<xs:nope/>", "s4s-elt-invalid-content"),
        ("<xs:element name='a'><xs:simpleType/></xs:element>", "s4s-elt-must-match"),
        ("<xs:complexType name='a'><xs:attribute name='b'/><xs:sequence/></xs:complexType>", "s4s-elt-must-match"),
        ("text", "s4s-elt-character"),
        ("<xs:element name='a' id='x'/><xs:element name='b' id='x'/>", "s4s-id"),
        ("<xs:element name='a'/><xs:element name='a'/>", "sch-props-correct.2"),
        ("<xs:element name='a' type='nope'/>", "src-resolve"),
        ("<xs:element name='a' type='p:nope'/>", "src-resolve"),
        ("<xs:complexType name='t'><xs:sequence><xs:element/></xs:sequence></xs:complexType>", "src-element.2.1"),
        (
            "<xs:complexType name='t'><xs:sequence><xs:element name='a' minOccurs='2'/></xs:sequence></xs:complexType>",
            "p-props-correct.2.1",
        ),
        (
            "<xs:complexType name='t'><xs:sequence><xs:element name='a' form='qualified' targetNamespace='x'/></xs:sequence></xs:complexType>",
            "src-element.4",
        ),
        (
            "<xs:complexType name='t'><xs:sequence><xs:element name='a' targetNamespace='x'/></xs:sequence></xs:complexType>",
            "src-element.4",
        ),
        (
            "<xs:element name='a' type='xs:int'><xs:simpleType><xs:restriction base='xs:int'/></xs:simpleType></xs:element>",
            "src-element.3",
        ),
    ] {
        bad(body, rule);
    }
    // Annotations may contain anything; foreign attributes are allowed.
    schema(
        "<xs:annotation><xs:documentation>x <b/></xs:documentation><xs:appinfo/></xs:annotation><xs:element name='a' q:z='1' xmlns:q='urn:q'/>",
    );
    assert!(Schema::parse("<a/>").is_err());
    let e = Schema::parse(&wrap("<xs:element name='a' type='nope'/>")).unwrap_err();
    assert!(e.message().contains("/xs:schema/xs:element[@name='a']"), "{e}");
}

#[test]
fn default_attributes() {
    let s = schema(&format!(
        "<xs:schema {XS} defaultAttributes='d'><xs:attributeGroup name='d'><xs:attribute name='x' type='xs:int'/></xs:attributeGroup>
           <xs:element name='a'><xs:complexType/></xs:element><xs:element name='b'><xs:complexType defaultAttributesApply='false'/></xs:element></xs:schema>"
    ));
    ok(&s, "<a x='1'/>");
    no(&s, "<b x='1'/>", "cvc-complex-type.3.2.2");
}

#[test]
fn limits() {
    // Long chains of types and deeply nested groups are refused, not fatal.
    let mut chain = String::from("<xs:complexType name='t0'/>");
    for i in 1..3000 {
        chain.push_str(&format!(
            "<xs:complexType name='t{i}'><xs:complexContent><xs:extension base='t{}'/></xs:complexContent></xs:complexType>",
            i - 1
        ));
    }
    assert!(Schema::parse(&wrap(&chain)).unwrap_err().to_string().contains("PGNX0001"));
    let nested = format!(
        "<xs:complexType name='t'>{}<xs:element name='a'/>{}</xs:complexType>",
        "<xs:sequence>".repeat(800),
        "</xs:sequence>".repeat(800)
    );
    let _ = Schema::parse(&wrap(&nested));
}
