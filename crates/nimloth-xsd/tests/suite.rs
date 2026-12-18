//! Cases that the W3C XML Schema test suite brought to light, in our own
//! words.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{doc, no, ok, schema, wrap};
use nimloth_xdm::{Document, Result};
use nimloth_xml::{ParseOptions, parse_str};
use nimloth_xsd::Schema;

const XS: &str = "xmlns:xs='http://www.w3.org/2001/XMLSchema'";

#[track_caller]
fn bad(body: &str, rule: &str) {
    match Schema::parse(&wrap(body)) {
        Ok(_) => panic!("expected {rule}"),
        Err(e) => assert!(e.message().starts_with(rule), "expected {rule}: {e}"),
    }
}

fn at(uri: &str, text: &str) -> Document {
    let options = ParseOptions { document_uri: Some(uri.to_owned()), ..ParseOptions::default() };
    parse_str(text, &options).unwrap()
}

/// Builds a schema from the first document; the others have the URIs given.
fn build(documents: &[(&str, String)]) -> Result<Schema> {
    let documents: Vec<(String, String)> =
        documents.iter().map(|(n, t)| (format!("file:///x/{n}"), t.clone())).collect();
    let main = at(&documents[0].0, &documents[0].1);
    Schema::builder()
        .schema(&main)
        .resolver(move |uri| documents.iter().find(|(n, _)| n.eq_ignore_ascii_case(uri)).map(|(_, t)| Ok(at(uri, t))))
        .build()
}

#[track_caller]
fn fails(documents: &[(&str, String)], rule: &str) {
    let e = build(documents).unwrap_err();
    assert!(e.message().starts_with(rule), "expected {rule}: {e}");
}

#[test]
fn special_types_are_no_components_of_others() {
    for ty in ["xs:anySimpleType", "xs:anyAtomicType"] {
        bad(&format!("<xs:simpleType name='t'><xs:list itemType='{ty}'/></xs:simpleType>"), "cos-st-restricts.2.1");
        bad(
            &format!("<xs:simpleType name='t'><xs:union memberTypes='xs:int {ty}'/></xs:simpleType>"),
            "cos-st-restricts.3.1",
        );
        bad(
            &format!(
                "<xs:complexType name='b'><xs:simpleContent><xs:extension base='{ty}'/></xs:simpleContent></xs:complexType>
                 <xs:complexType name='t'><xs:simpleContent><xs:restriction base='b'/></xs:simpleContent></xs:complexType>"
            ),
            "cos-st-restricts.1.1",
        );
    }
}

#[test]
fn bounds_leave_values_over() {
    let of = |base: &str, facets: &str| {
        format!(
            "<xs:simpleType name='b'><xs:restriction base='xs:decimal'><xs:minInclusive value='1'/><xs:maxExclusive value='5'/></xs:restriction></xs:simpleType>
             <xs:element name='r'><xs:simpleType><xs:restriction base='{base}'>{facets}</xs:restriction></xs:simpleType></xs:element>"
        )
    };
    bad(&of("b", "<xs:maxExclusive value='1'/>"), "maxExclusive-valid-restriction");
    bad(&of("b", "<xs:minInclusive value='5'/>"), "minInclusive-valid-restriction");
    ok(&schema(&of("b", "<xs:maxInclusive value='1'/>")), "<r>1</r>");
    // The built-in types have bounds too.
    bad(&of("xs:positiveInteger", "<xs:maxExclusive value='1'/>"), "maxExclusive-valid-restriction");
    bad(&of("xs:byte", "<xs:minExclusive value='127'/>"), "minExclusive-valid-restriction");
    let s = schema(&of("xs:positiveInteger", "<xs:maxExclusive value='2'/>"));
    ok(&s, "<r>1</r>");
    no(&s, "<r>2</r>", "cvc-datatype-valid");
    ok(
        &schema(&of("xs:unsignedLong", "<xs:maxInclusive value='18446744073709551615'/>")),
        "<r>18446744073709551615</r>",
    );
}

#[test]
fn notations_have_an_identifier() {
    bad("<xs:notation name='n'/>", "n-props-correct.1");
    schema("<xs:notation name='n' public='p'/><xs:notation name='m' system='s'/>");
}

#[test]
fn annotations_are_checked_too() {
    let of = |attributes: &str| format!("<xs:annotation><xs:documentation {attributes}/></xs:annotation>");
    schema(&of("source='http://x/' xml:lang='de-CH'"));
    schema(&of("xml:lang=''"));
    bad(&of("xml:lang=' '"), "s4s-att-invalid-value");
    bad(&of("xml:lang='much-too-long-a-tag'").replace("much", "muchmuchmuch"), "s4s-att-invalid-value");
    bad(&of("foo='1'"), "s4s-att-not-allowed");
    schema("<xs:annotation><xs:appinfo><xs:anything goes='here'/>text</xs:appinfo></xs:annotation>");
}

#[test]
fn open_content_of_restrictions_needs_a_model() {
    let of = |own: &str| {
        format!(
            "<xs:complexType name='b'><xs:sequence><xs:element name='a' minOccurs='0'/><xs:any minOccurs='0' maxOccurs='unbounded' processContents='lax' notQName='a'/></xs:sequence></xs:complexType>
             <xs:complexType name='t'><xs:complexContent><xs:restriction base='b'><xs:openContent><xs:any processContents='lax' notQName='a'/></xs:openContent>{own}</xs:restriction></xs:complexContent></xs:complexType>"
        )
    };
    bad(&of(""), "s4s-elt-must-match");
    schema(&of("<xs:sequence/>"));
}

#[test]
fn version_control_lists_names() {
    bad("<xs:element name='a' vc:typeAvailable='1x'/>", "src-cip");
}

#[test]
fn imports() {
    bad("<xs:import namespace=''/>", "src-import.1");
}

#[test]
fn values_of_unspecified_types() {
    // The fixed value means what its text means for the actual type.
    let s = schema("<xs:element name='r' type='xs:anySimpleType' fixed='1'/>");
    let r = |ty: &str, text: &str| {
        format!(
            "<r xmlns:xs='http://www.w3.org/2001/XMLSchema' xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xsi:type='{ty}'>{text}</r>"
        )
    };
    ok(&s, "<r>1</r>");
    ok(&s, &r("xs:int", "01"));
    no(&s, &r("xs:int", "2"), "cvc-elt.5.2.2");
    no(&s, &r("xs:string", "01"), "cvc-elt.5.2.2");
}

#[test]
fn context_of_tests() {
    let of = |test: &str| {
        format!(
            "<xs:element name='r'><xs:complexType><xs:attribute name='a'/><xs:assert test=\"{test}\"/></xs:complexType></xs:element>"
        )
    };
    let decide = |test: &str| {
        let text = format!("<xs:schema {XS} xml:base='http://x/y/'>{}</xs:schema>", of(test));
        Schema::parse(&text).unwrap().validate(&doc("<r/>")).is_ok()
    };
    assert!(decide("static-base-uri() = 'http://x/y/'"));
    assert!(decide("empty(collection())"));
    assert!(!decide("doc-available('http://x/y/z.xml')"));
    assert!(!decide("exists(doc('http://x/y/z.xml'))"));
}

#[test]
fn counters_beyond_any_table() {
    let a = |n: usize| "<a/>".repeat(n);
    // A large counter is neither unrolled nor kept for every count.
    let s = schema(
        "<xs:complexType name='b'><xs:choice minOccurs='0' maxOccurs='unbounded'><xs:element name='a'/><xs:element name='c'/></xs:choice></xs:complexType>
         <xs:element name='r'><xs:complexType><xs:complexContent><xs:restriction base='b'><xs:choice minOccurs='2' maxOccurs='999999999999'><xs:element name='a'/><xs:element name='c'/></xs:choice></xs:restriction></xs:complexContent></xs:complexType></xs:element>",
    );
    no(&s, "<r><a/></r>", "cvc-complex-type.2.4");
    ok(&s, "<r><a/><c/></r>");
    // Nested counters: (a{1,9}){1,9} accepts 1 to 81, in many ways.
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence maxOccurs='9'><xs:element name='a' maxOccurs='9'/></xs:sequence></xs:complexType></xs:element>",
    );
    for (n, valid) in [(0, false), (1, true), (10, true), (80, true), (81, true), (82, false)] {
        assert_eq!(s.validate(&doc(&format!("<r>{}</r>", a(n)))).is_ok(), valid, "{n}");
    }
    // (a{3,4}){2,3}: 6 to 12, but not 5; gaps stay gaps.
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence minOccurs='2' maxOccurs='2'><xs:sequence minOccurs='5' maxOccurs='6'><xs:element name='a'/></xs:sequence></xs:sequence></xs:complexType></xs:element>",
    );
    for (n, valid) in [(9, false), (10, true), (11, true), (12, true), (13, false)] {
        assert_eq!(s.validate(&doc(&format!("<r>{}</r>", a(n)))).is_ok(), valid, "{n}");
    }
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:choice maxOccurs='100000'><xs:sequence maxOccurs='100000000'><xs:element name='a' maxOccurs='100000000'/></xs:sequence><xs:element name='b'/></xs:choice></xs:complexType></xs:element>",
    );
    ok(&s, &format!("<r>{}<b/>{}</r>", a(300), a(300)));
    no(&s, &format!("<r>{}<c/></r>", a(300)), "cvc-complex-type.2.4");
}

#[test]
fn ambiguity_behind_counters() {
    // Deeply nested optional counters are decided without counting.
    let mut body = "<xs:element name='a' minOccurs='0' maxOccurs='2000'/>".to_owned();
    for i in 0..12 {
        body = format!(
            "<xs:sequence minOccurs='0' maxOccurs='{}'>{body}<xs:element name='e{i}' minOccurs='0' maxOccurs='3000'/></xs:sequence>",
            2000 + i
        );
    }
    schema(&format!("<xs:complexType name='t'>{body}</xs:complexType>"));
    let of = |min: usize, max: usize, next: &str| {
        format!(
            "<xs:complexType name='t'><xs:sequence><xs:sequence minOccurs='{min}' maxOccurs='{max}'><xs:element name='a'/><xs:element name='b' minOccurs='0'/></xs:sequence><xs:element name='{next}'/></xs:sequence></xs:complexType>"
        )
    };
    schema(&of(3, 3, "a"));
    schema(&of(1, 1, "a"));
    bad(&of(3, 4, "a"), "cos-nonambig");
    bad(&of(1, 2, "a"), "cos-nonambig");
    bad(&of(0, 5, "a"), "cos-nonambig");
    bad(&of(3, 3, "b"), "cos-nonambig");
    schema(&of(3, 9, "c"));
}

#[test]
fn file_names_in_other_letter_case() {
    let main = format!(
        "<xs:schema {XS}><xs:import namespace='a' schemaLocation='A.xsd'/><xs:import namespace='a' schemaLocation='a.xsd'/></xs:schema>"
    );
    let a = |ty: &str| format!("<xs:schema {XS} targetNamespace='a'><xs:element name='r' type='xs:{ty}'/></xs:schema>");
    // The same file on a system without case sensitive names ...
    build(&[("main.xsd", main.clone()), ("a.xsd", a("int"))]).unwrap();
    // ... but not two files that differ.
    let main = at("file:///x/main.xsd", &main);
    let built = Schema::builder()
        .schema(&main)
        .resolver(move |uri| Some(Ok(at(uri, &a(if uri.ends_with("A.xsd") { "int" } else { "date" })))))
        .build();
    assert!(built.unwrap_err().message().starts_with("sch-props-correct.2"));
}

fn changing(method: &str, body: &str) -> String {
    format!("<xs:schema {XS}><xs:{method} schemaLocation='base.xsd'>{body}</xs:{method}></xs:schema>")
}

#[test]
fn redefining_twice() {
    let base =
        format!("<xs:schema {XS}><xs:simpleType name='n'><xs:restriction base='xs:int'/></xs:simpleType></xs:schema>");
    let again = "<xs:simpleType name='n'><xs:restriction base='n'><xs:maxInclusive value='9'/></xs:restriction></xs:simpleType>";
    let twice = format!("{again}{again}");
    fails(&[("main.xsd", changing("redefine", &twice)), ("base.xsd", base.clone())], "sch-props-correct.2");
    fails(
        &[("main.xsd", changing("override", &twice.replace("base='n'", "base='xs:int'"))), ("base.xsd", base.clone())],
        "sch-props-correct.2",
    );
    // Two documents that redefine the same type do not combine ...
    let both = format!(
        "<xs:schema {XS}><xs:include schemaLocation='one.xsd'/><xs:include schemaLocation='two.xsd'/></xs:schema>"
    );
    fails(
        &[
            ("main.xsd", both),
            ("one.xsd", changing("redefine", again)),
            ("two.xsd", changing("redefine", again)),
            ("base.xsd", base.clone()),
        ],
        "sch-props-correct.2",
    );
    // ... but a redefinition can be redefined.
    let chain = changing("redefine", &again.replace('9', "5")).replace("base.xsd", "one.xsd");
    build(&[("main.xsd", chain), ("one.xsd", changing("redefine", again)), ("base.xsd", base)]).unwrap();
}

#[test]
fn every_redefinition_in_a_chain_is_checked() {
    let base = format!(
        "<xs:schema {XS}><xs:group name='g'><xs:sequence><xs:element name='a' minOccurs='0'/></xs:sequence></xs:group><xs:attributeGroup name='h'><xs:attribute name='a'/></xs:attributeGroup></xs:schema>"
    );
    let chain = |one: &str, two: &str, rule: &str| {
        let main = changing("redefine", two).replace("base.xsd", "one.xsd");
        fails(&[("main.xsd", main), ("one.xsd", changing("redefine", one)), ("base.xsd", base.clone())], rule);
    };
    chain(
        "<xs:group name='g'><xs:sequence><xs:element name='z'/></xs:sequence></xs:group>",
        "<xs:group name='g'><xs:sequence><xs:group ref='g'/></xs:sequence></xs:group>",
        "src-redefine.6.2.2",
    );
    chain(
        "<xs:attributeGroup name='h'><xs:attribute name='z'/></xs:attributeGroup>",
        "<xs:attributeGroup name='h'><xs:attributeGroup ref='h'/></xs:attributeGroup>",
        "src-redefine.7.2.2",
    );
}

#[test]
fn replacements_use_the_imports_around_them() {
    let other = format!(
        "<xs:schema {XS} targetNamespace='o'><xs:simpleType name='t'><xs:restriction base='xs:int'/></xs:simpleType></xs:schema>"
    );
    let main = format!(
        "<xs:schema {XS} xmlns:o='o'><xs:import namespace='o' schemaLocation='other.xsd'/><xs:override schemaLocation='base.xsd'><xs:element name='r' type='o:t'/></xs:override></xs:schema>"
    );
    let base = format!("<xs:schema {XS}><xs:element name='r'/></xs:schema>");
    let s = build(&[("main.xsd", main), ("base.xsd", base), ("other.xsd", other)]).unwrap();
    ok(&s, "<r>1</r>");
    no(&s, "<r>x</r>", "cvc-datatype-valid");
}

#[test]
fn restrictions_with_wildcards_and_counters() {
    // Found by the fuzzer: elements take precedence over wildcards, so the
    // base type, which can match the first a, b, b, b, z in fewer
    // iterations, has to use one for the next a, but no more for the last.
    let model = |b: &str| {
        format!(
            "<xs:choice minOccurs='2' maxOccurs='4'><xs:choice><xs:any processContents='skip' maxOccurs='unbounded'/><xs:element name='c'/><xs:element name='b' maxOccurs='{b}'/></xs:choice><xs:element name='a'/></xs:choice>"
        )
    };
    let base = format!("<xs:complexType name='b'>{}</xs:complexType>", model("unbounded"));
    let own = format!("<xs:element name='r'><xs:complexType>{}</xs:complexType></xs:element>", model("2"));
    let text = "<r><a/><b/><b/><b/><z/><a/><a/></r>";
    ok(&schema(&own), text);
    no(&schema(&format!("{base}<xs:element name='r' type='b'/>")), text, "cvc-complex-type.2.4");
    bad(
        &format!(
            "{base}<xs:complexType name='t'><xs:complexContent><xs:restriction base='b'>{}</xs:restriction></xs:complexContent></xs:complexType>",
            model("2")
        ),
        "cos-content-act-restrict",
    );
}

#[test]
fn components_of_the_schema_for_schemas() {
    let s = schema(
        "<xs:import namespace='http://www.w3.org/2001/XMLSchema'/>
         <xs:element name='r'><xs:complexType><xs:sequence><xs:element ref='xs:schema'/><xs:element name='f' type='xs:formChoice' minOccurs='0'/></xs:sequence></xs:complexType></xs:element>",
    );
    let r = |body: &str| format!("<r><xs:schema {XS}>{body}</xs:schema></r>");
    ok(
        &s,
        &r(
            "<xs:element name='a' type='xs:int'/><xs:simpleType name='t'><xs:restriction base='xs:int'><xs:minInclusive value='1'/></xs:restriction></xs:simpleType>",
        ),
    );
    no(&s, &r("<xs:element type='xs:int'/>"), "cvc-complex-type.4");
    no(&s, &r("<xs:element name='a'/><xs:element name='a'/>"), "cvc-identity-constraint.4");
    no(&s, &r("<xs:element name='a' minOccurs='0'/>"), "cvc-complex-type.3.2");
    ok(&s, &format!("<r><xs:schema {XS}/><f>qualified</f></r>"));
    no(&s, &format!("<r><xs:schema {XS}/><f>maybe</f></r>"), "cvc-datatype-valid");
    // Without an import there are only the built-in types.
    bad("<xs:element name='r' type='xs:formChoice'/>", "src-resolve");
    // A document of the user takes precedence, wherever it is imported.
    let main = |location: &str| {
        format!(
            "<xs:schema {XS}><xs:import namespace='http://www.w3.org/2001/XMLSchema'/>{location}<xs:element name='r' type='xs:own'/></xs:schema>"
        )
    };
    let own = format!(
        "<xs:schema {XS} targetNamespace='http://www.w3.org/2001/XMLSchema'><xs:simpleType name='own'><xs:restriction base='xs:int'/></xs:simpleType></xs:schema>"
    );
    fails(&[("main.xsd", main(""))], "src-resolve");
    let location = "<xs:import namespace='http://www.w3.org/2001/XMLSchema' schemaLocation='own.xsd'/>";
    let s = build(&[("main.xsd", main(location)), ("own.xsd", own)]).unwrap();
    ok(&s, "<r>1</r>");
    no(&s, "<r>x</r>", "cvc-datatype-valid");
}

#[test]
fn xml_lang_is_empty_or_a_language() {
    let built_in = "<xs:import namespace='http://www.w3.org/XML/1998/namespace'/><xs:element name='r'><xs:complexType><xs:attribute ref='xml:lang'/></xs:complexType></xs:element>";
    let same = "<xs:element name='r'><xs:complexType><xs:attribute name='lang'><xs:simpleType><xs:union memberTypes='xs:language'><xs:simpleType><xs:restriction base='xs:string'><xs:enumeration value=''/></xs:restriction></xs:simpleType></xs:union></xs:simpleType></xs:attribute></xs:complexType></xs:element>";
    for (s, name) in [(schema(built_in), "xml:lang"), (schema(same), "lang")] {
        for (value, valid) in [("", true), ("de", true), (" de ", true), (" ", false), ("d1", false)] {
            let document = doc(&format!("<r {name}='{value}'/>"));
            assert_eq!(s.validate(&document).is_ok(), valid, "{name} '{value}'");
        }
    }
}

#[test]
fn occurrences_of_all_groups_are_numbers() {
    let of = |min: &str, max: &str| {
        format!(
            "<xs:element name='r'><xs:complexType><xs:all minOccurs='{min}' maxOccurs='{max}'><xs:element name='a'/></xs:all></xs:complexType></xs:element>"
        )
    };
    ok(&schema(&of("-0", "+01")), "<r/>");
    no(&schema(&of("+1", "1")), "<r/>", "cvc-complex-type.2.4");
    for (min, max) in [("0", "2"), ("-1", "1"), ("", "1"), ("1", "unbounded"), ("1", "11")] {
        bad(&of(min, max), "s4s-att-invalid-value");
    }
}
