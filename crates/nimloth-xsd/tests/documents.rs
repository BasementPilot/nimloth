//! Assembling schemas from several documents, and the syntax of schema
//! documents (XSD 1.1 Part 1 §4.2, §3.17).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{bad, doc, no, ok, schema, wrap};
use nimloth_xdm::{Document, Result};
use nimloth_xml::{ParseOptions, parse_str};
use nimloth_xsd::Schema;

const XS: &str = "xmlns:xs='http://www.w3.org/2001/XMLSchema'";

fn at(uri: &str, text: &str) -> Document {
    let options = ParseOptions::default().document_uri(uri.to_owned());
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

/// The specification does not say what it means that two schemas redefine each
/// other; the error says so.
#[test]
fn circular_redefinitions() {
    let schema = |own: &str, other: &str| {
        format!(
            "<xs:schema {XS}><xs:redefine schemaLocation='{other}.xsd'><xs:attributeGroup name='{other}'/></xs:redefine>
               <xs:attributeGroup name='{own}'/></xs:schema>"
        )
    };
    let error = build(&[("a.xsd", schema("a", "b")), ("b.xsd", schema("b", "a"))]).unwrap_err();
    assert!(error.message().starts_with("src-redefine: "), "{error}");
    assert!(error.message().contains("circular"), "{error}");
    let error = build(&[("a.xsd", schema("a", "b")), ("b.xsd", format!("<xs:schema {XS}/>"))]).unwrap_err();
    assert!(error.message().contains("there is no attribute group b"), "{error}");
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

/// Overrides replace what is in `xs:redefine`, and leave the redefined document alone (Appendix F.2).
#[test]
fn override_of_redefinitions() {
    let limited = |name: &str, base: &str, n: u32| {
        format!(
            "<xs:simpleType name='{name}'><xs:restriction base='{base}'><xs:maxLength value='{n}'/></xs:restriction></xs:simpleType>"
        )
    };
    let within = |kind: &str, location: &str, content: &str| {
        format!("<xs:schema {XS}><xs:{kind} schemaLocation='{location}'>{content}</xs:{kind}></xs:schema>")
    };
    let base = format!(
        "<xs:schema {XS}>{}{}<xs:element name='t' type='T'/><xs:element name='u' type='U'/></xs:schema>",
        limited("T", "xs:string", 8),
        limited("U", "xs:string", 8)
    );
    let with = |redefined: &str, overriding: &str| {
        build(&[
            ("main.xsd", within("override", "middle.xsd", overriding)),
            ("middle.xsd", within("redefine", "base.xsd", redefined)),
            ("base.xsd", base.clone()),
        ])
    };
    let s = with(&limited("U", "U", 6), &limited("T", "xs:string", 1)).unwrap();
    ok(&s, "<t>12345678</t>");
    ok(&s, "<u>123456</u>");
    no(&s, "<u>1234567</u>", "cvc-datatype-valid");
    let s = with(&limited("T", "T", 6), &limited("T", "T", 3)).unwrap();
    ok(&s, "<t>123</t>");
    no(&s, "<t>12345</t>", "cvc-datatype-valid");
    ok(&s, "<u>12345678</u>");
    // What replaces a redefinition has to be one.
    assert!(
        with(&limited("T", "T", 6), &limited("T", "xs:string", 3)).unwrap_err().to_string().contains("src-redefine")
    );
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
    assert!(Schema::parse(&wrap(&chain)).unwrap_err().to_string().contains("NMLT0001"));
    let nested = format!(
        "<xs:complexType name='t'>{}<xs:element name='a'/>{}</xs:complexType>",
        "<xs:sequence>".repeat(800),
        "</xs:sequence>".repeat(800)
    );
    let _ = Schema::parse(&wrap(&nested));
}

const XSI: &str = "xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance'";

/// Builds a schema from `host` and the documents that `instance` names.
fn located(host: &[&str], documents: &[(&str, String)], instance: &str) -> Result<Schema> {
    let documents: Vec<(String, String)> =
        documents.iter().map(|(n, t)| (format!("http://x/{n}"), t.clone())).collect();
    let mut builder = Schema::builder()
        .located_by(&at("http://x/dir/i.xml", instance))
        .resolver(move |uri| documents.iter().find(|(n, _)| n == uri).map(|(n, t)| Ok(at(n, t))));
    for text in host {
        builder = builder.schema(&doc(text));
    }
    builder.build()
}

#[test]
fn locations_in_documents() {
    let of = |namespace: &str, body: &str| {
        let target = if namespace.is_empty() { String::new() } else { format!("targetNamespace='{namespace}'") };
        format!("<xs:schema {XS} {target}>{body}</xs:schema>")
    };
    let element = |ty: &str| format!("<xs:element name='e' type='xs:{ty}'/>");
    let documents = [
        ("dir/a.xsd", of("urn:a", &element("int"))),
        ("dir/more.xsd", of("urn:a", "<xs:element name='f' type='xs:int'/>")),
        ("b.xsd", of("urn:b", &element("date"))),
        ("dir/none.xsd", of("", &element("boolean"))),
        ("dir/bad.xsd", of("urn:bad", "<xs:element name='e' type='q'/>")),
    ];
    let located = |host: &[&str], instance: &str| located(host, &documents, instance);

    // Pairs, relative to the element, on any element.
    let instance = format!(
        "<a:e {XSI} xmlns:a='urn:a' xsi:schemaLocation=' urn:a  a.xsd
           urn:b ../b.xsd ' xsi:noNamespaceSchemaLocation=' none.xsd '>7</a:e>"
    );
    let s = located(&[], &instance).unwrap();
    ok(&s, &instance);
    no(&s, "<e xmlns='urn:a'>x</e>", "cvc-datatype-valid");
    ok(&s, "<e xmlns='urn:b'>2000-01-01</e>");
    no(&s, "<e>7</e>", "cvc-datatype-valid");
    let nested =
        format!("<r xml:base='sub/'><x xml:base='../' {XSI} xsi:schemaLocation='urn:a a.xsd urn:a more.xsd'/></r>");
    let s = located(&[], &nested).unwrap();
    ok(&s, "<e xmlns='urn:a'>7</e>");
    ok(&s, "<f xmlns='urn:a'>7</f>");

    // Namespaces that the host covers are left alone.
    let host = of("urn:a", &element("string"));
    ok(&located(&[&host], &instance).unwrap(), "<e xmlns='urn:a'>x</e>");
    ok(&located(&[&host], &instance).unwrap(), "<e xmlns='urn:b'>2000-01-01</e>");

    // Locations are hints, but what is found there has to be right.
    let s = located(&[], &format!("<e {XSI} xsi:schemaLocation='urn:a nothing.xsd'/>")).unwrap();
    no(&s, "<e xmlns='urn:a'>7</e>", "cvc-elt.1");
    for (locations, rule) in [
        ("xsi:schemaLocation='urn:b a.xsd'", "src-import.3"),
        ("xsi:noNamespaceSchemaLocation='a.xsd'", "src-import.3"),
        ("xsi:schemaLocation='urn:a'", "src-resolve"),
        ("xsi:schemaLocation='urn:bad bad.xsd'", "src-resolve"),
    ] {
        let e = located(&[], &format!("<e {XSI} {locations}/>")).unwrap_err();
        assert!(e.to_string().contains("NMLT0006") && e.message().starts_with(rule), "{locations}: {e}");
    }
}

#[test]
fn locations_are_not_followed_unasked() {
    let s = schema("<xs:element name='e' type='xs:int'/>");
    ok(&s, &format!("<e {XSI} xsi:noNamespaceSchemaLocation='missing.xsd'>7</e>"));
}

#[test]
fn locations_with_dots_are_the_same() {
    let main =
        format!("<xs:schema {XS}><xs:include schemaLocation='b.xsd'/><xs:element name='a' type='t'/></xs:schema>");
    let other = format!(
        "<xs:schema {XS}><xs:include schemaLocation='./main.xsd'/><xs:simpleType name='t'><xs:restriction base='xs:int'/></xs:simpleType></xs:schema>"
    );
    for start in ["http://x/", "file:///x/"] {
        let (main, other) = (main.clone(), other.clone());
        let given = at(&format!("{start}c/../main.xsd"), &main);
        let schema = Schema::builder().schema(&given).resolver(move |uri| {
            let text = if uri.ends_with("/main.xsd") { &main } else { &other };
            Some(Ok(at(uri, text)))
        });
        ok(&schema.build().unwrap(), "<a>1</a>");
    }
}

#[test]
fn repeated_locations_are_read_once() {
    let count = std::rc::Rc::new(std::cell::Cell::new(0));
    let calls = std::rc::Rc::clone(&count);
    let item = "<x xsi:schemaLocation='urn:a a.xsd'/>".repeat(1000);
    let text = format!("<xs:schema {XS} targetNamespace='urn:a'/>");
    Schema::builder()
        .located_by(&at("http://x/i.xml", &format!("<r {XSI}>{item}</r>")))
        .resolver(move |uri| {
            calls.set(calls.get() + 1);
            Some(Ok(at(uri, &text)))
        })
        .build()
        .unwrap();
    assert_eq!(count.get(), 1);
}

/// What the annotations belong to, with their text.
fn annotations(schema: &Schema) -> Vec<String> {
    let show = |a: &nimloth_xsd::Annotation| {
        let component = match a.component() {
            Some((kind, name)) => format!("{kind:?} {}", name.local_name()),
            None => "schema".to_owned(),
        };
        let nested = if a.is_nested() { " in " } else { " " };
        let on = a.annotated().unwrap().name().unwrap().local_name().to_owned();
        let text: Vec<String> = a.documentation().map(|d| d.string_value()).collect();
        format!("{component}{nested}{on}: {}", text.join(","))
    };
    schema.annotations().iter().map(show).collect()
}

fn note(text: &str) -> String {
    format!("<xs:annotation><xs:documentation>{text}</xs:documentation></xs:annotation>")
}

#[test]
fn annotations_and_their_components() {
    let n = |i: u32| note(&i.to_string());
    let s = schema(&wrap(&format!(
        "{}<xs:element name='e'>{}<xs:complexType>{}<xs:sequence>{}<xs:element name='l' type='s'>{}</xs:element></xs:sequence>
           <xs:attribute name='a'>{}</xs:attribute></xs:complexType></xs:element>
         <xs:simpleType name='s'>{}<xs:restriction base='xs:int'>{}<xs:maxInclusive value='9'>{}</xs:maxInclusive></xs:restriction></xs:simpleType>
         <xs:complexType name='c'><xs:simpleContent>{}<xs:extension base='s'>{}<xs:attributeGroup ref='g'>{}</xs:attributeGroup></xs:extension></xs:simpleContent></xs:complexType>
         <xs:attributeGroup name='g'>{}</xs:attributeGroup>
         <xs:group name='m'>{}<xs:sequence/></xs:group><xs:attribute name='t'>{}</xs:attribute>
         <xs:notation name='o' public='p'>{}</xs:notation>{}",
        n(1), n(2), n(3), n(4), n(5), n(6), n(7), n(8), n(9), n(10), n(11), n(12), n(13), n(14), n(15), n(16), n(17)
    )));
    assert_eq!(
        annotations(&s),
        [
            "schema schema: 1",
            "schema schema: 17",
            "Element e element: 2",
            "Element e in complexType: 3",
            "Element e in sequence: 4",
            "Element e in element: 5",
            "Element e in attribute: 6",
            "Type s simpleType: 7",
            "Type s restriction: 8",
            "Type s in maxInclusive: 9",
            "Type c simpleContent: 10",
            "Type c extension: 11",
            "Type c attributeGroup: 12",
            "AttributeGroup g attributeGroup: 13",
            "Group m group: 14",
            "Attribute t attribute: 15",
            "Notation o notation: 16",
        ]
    );
    let name = nimloth_xdm::QName::local("c");
    assert_eq!(s.annotations_of(nimloth_xsd::ComponentKind::Type, &name).count(), 3);
    assert_eq!(s.annotations_of(nimloth_xsd::ComponentKind::Element, &name).count(), 0);

    // Content is free, also for elements that look like annotations.
    let s = schema(
        "<xs:element name='e'><xs:annotation><xs:appinfo source='u:s'><xs:annotation/><x>1</x></xs:appinfo><xs:documentation xml:lang='de'>d</xs:documentation></xs:annotation></xs:element>",
    );
    let [a] = s.annotations() else { panic!("{:?}", s.annotations()) };
    let info: Vec<_> = a.app_info().collect();
    assert_eq!(info[0].attribute(None, "source").unwrap().string_value(), "u:s");
    assert_eq!((info.len(), info[0].string_value()), (1, "1".to_owned()));
    assert!(schema("<xs:element name='e'/>").annotations().is_empty());
}

#[test]
fn annotations_of_several_documents() {
    let part = format!(
        "<xs:schema {XS}>{}<xs:element name='e'>{}</xs:element><xs:element name='f'>{}</xs:element></xs:schema>",
        note("part"),
        note("e"),
        note("f")
    );
    let of = |main: String| annotations(&build(&[("main.xsd", main), ("part.xsd", part.clone())]).unwrap());
    let include = format!("<xs:include schemaLocation='part.xsd'>{}</xs:include>", note("include"));
    assert_eq!(
        of(format!("<xs:schema {XS}>{include}{include}</xs:schema>")),
        [
            "schema include: include",
            "schema include: include",
            "schema schema: part",
            "Element e element: e",
            "Element f element: f"
        ]
    );
    // An override replaces the annotations as well.
    assert_eq!(
        of(format!(
            "<xs:schema {XS}><xs:override schemaLocation='part.xsd'>{}<xs:element name='e'>{}</xs:element></xs:override></xs:schema>",
            note("o"),
            note("new")
        )),
        ["schema override: o", "schema schema: part", "Element e element: new", "Element f element: f"]
    );
    // Without a target namespace, a document can become part of several.
    let a = format!(
        "<xs:schema {XS} targetNamespace='urn:a'><xs:import namespace='urn:b' schemaLocation='b.xsd'/><xs:include schemaLocation='part.xsd'/></xs:schema>"
    );
    let b = format!("<xs:schema {XS} targetNamespace='urn:b'><xs:include schemaLocation='part.xsd'/></xs:schema>");
    let s = build(&[("a.xsd", a), ("b.xsd", b), ("part.xsd", part)]).unwrap();
    for uri in ["urn:a", "urn:b"] {
        let name = nimloth_xdm::QName::new(Some(uri), "e");
        assert_eq!(s.annotations_of(nimloth_xsd::ComponentKind::Element, &name).count(), 1);
    }
    assert_eq!(s.annotations().iter().filter(|a| a.component().is_none()).count(), 1);
}

/// Names in `notQName` get the namespace of the including schema as well (§4.2.3).
#[test]
fn excluded_names_in_included_schemas() {
    let head = format!("<xs:schema {XS} xmlns:t='urn:t' targetNamespace='urn:t'>");
    let included = |namespace: &str| {
        format!(
            "<xs:schema {XS}><xs:element name='no' type='xs:string'/><xs:complexType name='c'><xs:sequence>\
             <xs:any {namespace} notQName='no' processContents='lax'/></xs:sequence><xs:anyAttribute notQName='no' processContents='lax'/></xs:complexType></xs:schema>"
        )
    };
    for change in ["include", "redefine", "override"] {
        for namespace in ["", "namespace='##targetNamespace'"] {
            let main =
                format!("{head}<xs:{change} schemaLocation='i.xsd'/><xs:element name='r' type='t:c'/></xs:schema>");
            let s = build(&[("main.xsd", main), ("i.xsd", included(namespace))]).unwrap();
            no(&s, "<t:r xmlns:t='urn:t'><t:no/></t:r>", "cvc-complex-type");
            no(&s, "<t:r xmlns:t='urn:t' t:no=''><t:yes/></t:r>", "cvc-complex-type");
            ok(&s, "<t:r xmlns:t='urn:t' no=''><t:yes/></t:r>");
            if namespace.is_empty() {
                ok(&s, "<t:r xmlns:t='urn:t'><no/></t:r>");
            }
        }
    }
    // Without a target namespace, and with a prefix.
    let alone = build(&[
        (
            "main.xsd",
            format!("<xs:schema {XS}><xs:include schemaLocation='i.xsd'/><xs:element name='r' type='c'/></xs:schema>"),
        ),
        ("i.xsd", included("")),
    ])
    .unwrap();
    no(&alone, "<r><no/></r>", "cvc-complex-type");
    ok(&alone, "<r><no xmlns='urn:t'/></r>");
}

/// Documents that override each other several times are read again for each of the ways, but not without end.
#[test]
fn overrides_in_many_ways() {
    let int = |name: &str| format!("<xs:element name='{name}' type='xs:int'/>");
    let over =
        |location: String, content: &str| format!("<xs:override schemaLocation='{location}'>{content}</xs:override>");
    // The next one twice: 2^n ways.
    let twice = |count: usize| -> Vec<(String, String)> {
        let content = |i: usize| match i + 1 == count {
            true => format!("{}<xs:element name='end' type='xs:string'/>", int("x")),
            false => ["a", "b"].map(|part| over(format!("d{}.xsd", i + 1), &int(&format!("{part}{i}")))).concat(),
        };
        (0..count).map(|i| (format!("d{i}.xsd"), format!("<xs:schema {XS}>{}</xs:schema>", content(i)))).collect()
    };
    // Each one all others.
    let circle = |count: usize| -> Vec<(String, String)> {
        let others = |i: usize| (0..count).filter(move |k| *k != i);
        let content =
            |i: usize| others(i).map(|k| over(format!("d{k}.xsd"), &int(&format!("e{k}")))).collect::<String>();
        (0..count)
            .map(|i| {
                (format!("d{i}.xsd"), format!("<xs:schema {XS}>{}{}</xs:schema>", content(i), int(&format!("e{i}"))))
            })
            .collect()
    };
    let build = |documents: Vec<(String, String)>| {
        let documents: Vec<_> = documents.iter().map(|(name, text)| (name.as_str(), text.clone())).collect();
        build(&documents)
    };
    ok(&build(twice(6)).unwrap(), "<end>x</end>");
    for count in [4, 12] {
        assert!(build(circle(count)).unwrap_err().message().starts_with("sch-props-correct.2"));
    }
    let error = build(twice(40)).unwrap_err();
    assert_eq!(error.category(), nimloth_xdm::ErrorCategory::Limit, "{error}");
    assert!(error.message().contains("too often"), "{error}");
}
