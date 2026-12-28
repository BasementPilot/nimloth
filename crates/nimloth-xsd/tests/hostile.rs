//! Schemas and documents made to exhaust time, memory or the stack must be
//! refused quickly.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::{Duration, Instant};

use common::{doc, schema, wrap};
use nimloth_xdm::{Document, Error};
use nimloth_xml::{ParseOptions, parse_str};
use nimloth_xsd::{Schema, ValidationOptions};

/// Without optimization, as in CI, a check that takes all the work that it is allowed needs most of a minute.
const BUDGET: Duration = Duration::from_secs(180);

#[track_caller]
fn refused(body: &str) -> Error {
    let start = Instant::now();
    let error = Schema::parse(&wrap(body)).expect_err("the schema should be refused");
    assert!(start.elapsed() < BUDGET, "took {:?}", start.elapsed());
    assert!(error.to_string().contains("NMLT0001"), "{error}");
    error
}

#[track_caller]
fn decided(body: &str) {
    let start = Instant::now();
    let _ = Schema::parse(&wrap(body));
    assert!(start.elapsed() < BUDGET, "took {:?}", start.elapsed());
}

#[test]
fn exponential_groups() {
    let mut body =
        String::from("<xs:group name='g0'><xs:sequence><xs:element name='a' type='xs:int'/></xs:sequence></xs:group>");
    for i in 1..40 {
        body.push_str(&format!(
            "<xs:group name='g{i}'><xs:sequence><xs:group ref='g{0}'/><xs:group ref='g{0}'/></xs:sequence></xs:group>",
            i - 1
        ));
    }
    body.push_str("<xs:element name='r'><xs:complexType><xs:group ref='g39'/></xs:complexType></xs:element>");
    refused(&body);
}

#[test]
fn exponential_types() {
    // Extensions of extensions share their content.
    let mut body =
        String::from("<xs:complexType name='t0'><xs:sequence><xs:element name='e0'/></xs:sequence></xs:complexType>");
    for i in 1..990 {
        body.push_str(&format!(
            "<xs:complexType name='t{i}'><xs:complexContent><xs:extension base='t{}'><xs:sequence><xs:element name='e{i}'/></xs:sequence></xs:extension></xs:complexContent></xs:complexType>",
            i - 1
        ));
    }
    decided(&body);
    // Unions of unions.
    let mut body = String::from("<xs:simpleType name='u0'><xs:restriction base='xs:int'/></xs:simpleType>");
    for i in 1..40 {
        body.push_str(&format!(
            "<xs:simpleType name='u{i}'><xs:union memberTypes='u{0} u{0}'/></xs:simpleType>",
            i - 1
        ));
    }
    body.push_str("<xs:element name='r' type='u39' default='x'/>");
    decided(&body);
}

#[test]
fn many_types_and_substitutes() {
    // Every type refers to a head with many members.
    let mut body = String::from("<xs:element name='h'/>");
    for i in 0..1000 {
        body.push_str(&format!("<xs:element name='m{i}' substitutionGroup='h'/><xs:complexType name='t{i}'><xs:sequence><xs:element ref='h' maxOccurs='9'/></xs:sequence></xs:complexType>"));
    }
    decided(&body);
    // A chain of heads: every element can stand for all before it.
    let mut body = String::from("<xs:element name='e0'/>");
    for i in 1..1500 {
        body.push_str(&format!("<xs:element name='e{i}' substitutionGroup='e{}'/>", i - 1));
    }
    refused(&body);
}

#[test]
fn large_models_are_accepted() {
    let elements = |extra: &str| (0..3000).map(|i| format!("<xs:element name='e{i}'{extra}/>")).collect::<String>();
    let s = schema(&format!(
        "<xs:element name='r'><xs:complexType><xs:choice maxOccurs='unbounded'>{}</xs:choice></xs:complexType></xs:element>
         <xs:element name='q'><xs:complexType><xs:sequence>{}</xs:sequence></xs:complexType></xs:element>",
        elements(""),
        elements(" maxOccurs='7'").replace("'e", "'f")
    ));
    let start = Instant::now();
    let children: String = (0..3000).rev().map(|i| format!("<e{i}/>")).collect();
    assert!(s.assess(&doc(&format!("<r>{children}</r>")), &ValidationOptions::default()).unwrap().is_valid());
    let children: String = (0..3000).map(|i| format!("<f{i}/><f{i}/>")).collect();
    assert!(s.assess(&doc(&format!("<q>{children}</q>")), &ValidationOptions::default()).unwrap().is_valid());
    assert!(start.elapsed() < BUDGET, "took {:?}", start.elapsed());
}

#[test]
fn large_occurrences() {
    decided(
        "<xs:complexType name='t'><xs:sequence><xs:sequence minOccurs='1000000' maxOccurs='4000000000'><xs:element name='a' minOccurs='999999' maxOccurs='1000000'/><xs:element name='b'/></xs:sequence></xs:sequence></xs:complexType>",
    );
    // A restriction has to be compared count by count.
    decided(
        "<xs:complexType name='b'><xs:sequence><xs:element name='a' maxOccurs='1000000'/></xs:sequence></xs:complexType>
         <xs:complexType name='c'><xs:complexContent><xs:restriction base='b'><xs:sequence><xs:element name='a' maxOccurs='900000'/></xs:sequence></xs:restriction></xs:complexContent></xs:complexType>",
    );
    let nested = format!(
        "<xs:complexType name='t'>{}<xs:element name='a' minOccurs='2' maxOccurs='9'/>{}</xs:complexType>",
        "<xs:sequence minOccurs='2' maxOccurs='9'>".repeat(30),
        "</xs:sequence>".repeat(30)
    );
    decided(&nested);
}

#[test]
fn ambiguous_counters_while_validating() {
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence minOccurs='2' maxOccurs='50'><xs:sequence minOccurs='2' maxOccurs='50'><xs:element name='a' minOccurs='2' maxOccurs='50'/></xs:sequence></xs:sequence></xs:complexType></xs:element>",
    );
    let document = doc(&format!("<r>{}</r>", "<a/>".repeat(3000)));
    let start = Instant::now();
    let _ = s.assess(&document, &ValidationOptions::default());
    assert!(start.elapsed() < BUDGET, "took {:?}", start.elapsed());
}

#[test]
fn endless_includes() {
    let at = |n: usize| -> Document {
        let text = format!(
            "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:include schemaLocation='{}'/></xs:schema>",
            n + 1
        );
        parse_str(&text, &ParseOptions::default().document_uri(format!("http://x/{n}"))).unwrap()
    };
    let start = Instant::now();
    let result = Schema::builder()
        .schema(&at(0))
        .resolver(move |uri| Some(Ok(at(uri.rsplit('/').next()?.parse().ok()?))))
        .build();
    assert!(result.unwrap_err().to_string().contains("NMLT0001"));
    assert!(start.elapsed() < BUDGET);
}

#[test]
fn deep_nesting() {
    for (open, close) in [
        ("<xs:sequence>", "</xs:sequence>"),
        ("<xs:choice maxOccurs='unbounded'>", "</xs:choice>"),
        ("<xs:sequence><xs:element name='e'><xs:complexType>", "</xs:complexType></xs:element></xs:sequence>"),
    ] {
        let n = 250;
        let body =
            format!("<xs:complexType name='t'>{}<xs:sequence/>{}</xs:complexType>", open.repeat(n), close.repeat(n));
        decided(&body);
    }
    let n = 300;
    decided(&format!(
        "{}<xs:restriction base='xs:int'/>{}",
        "<xs:simpleType name='s'><xs:restriction>".to_owned()
            + &"<xs:simpleType><xs:restriction>".repeat(n)
            + "<xs:simpleType>",
        "</xs:simpleType>".to_owned() + &"</xs:restriction></xs:simpleType>".repeat(n + 1)
    ));
}

#[test]
fn many_keys() {
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence><xs:element name='k' type='xs:int' maxOccurs='unbounded'/><xs:element name='f' type='xs:int' minOccurs='0' maxOccurs='unbounded'/></xs:sequence></xs:complexType>
         <xs:key name='k'><xs:selector xpath='k'/><xs:field xpath='.'/></xs:key><xs:keyref name='q' refer='k'><xs:selector xpath='f'/><xs:field xpath='.'/></xs:keyref></xs:element>",
    );
    let keys: String = (0..50_000).map(|i| format!("<k>{i}</k>")).collect();
    let refs: String = (0..50_000).map(|i| format!("<f>{i}</f>")).collect();
    let document = doc(&format!("<r>{keys}{refs}</r>"));
    let start = Instant::now();
    assert!(s.assess(&document, &ValidationOptions::default()).unwrap().is_valid());
    assert!(start.elapsed() < BUDGET, "took {:?}", start.elapsed());
    // Nested scopes of the same constraint.
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence><xs:element ref='r' minOccurs='0'/><xs:element name='k' minOccurs='0'/></xs:sequence><xs:attribute name='a'/></xs:complexType>
         <xs:unique name='k'><xs:selector xpath='.//r'/><xs:field xpath='@a'/></xs:unique></xs:element>",
    );
    let n = 800;
    let document = doc(&format!("{}{}", (0..n).map(|i| format!("<r a='{i}'>")).collect::<String>(), "</r>".repeat(n)));
    let start = Instant::now();
    assert!(s.assess(&document, &ValidationOptions::default()).unwrap().is_valid());
    assert!(start.elapsed() < BUDGET, "took {:?}", start.elapsed());
}

#[test]
fn patterns_that_backtrack() {
    let s = schema(
        "<xs:element name='r'><xs:simpleType><xs:restriction base='xs:string'><xs:pattern value='(a*)*b'/></xs:restriction></xs:simpleType></xs:element>",
    );
    let document = doc(&format!("<r>{}</r>", "a".repeat(5000)));
    let start = Instant::now();
    let _ = s.assess(&document, &ValidationOptions::default());
    assert!(start.elapsed() < BUDGET, "took {:?}", start.elapsed());
}

#[test]
fn many_complex_types() {
    // Each type has to look for the default open content.
    let types: String = (0..20_000)
        .map(|i| {
            format!("<xs:complexType name='t{i}'><xs:sequence><xs:element name='a'/></xs:sequence></xs:complexType>")
        })
        .collect();
    decided(&types);
}
