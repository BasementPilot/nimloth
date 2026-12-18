//! What host languages such as XSLT need from the foundations, and details
//! that their tests brought to light.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use nimloth::{Document, ParseOptions, Schema, XPath};

fn eval(expression: &str) -> String {
    let value = XPath::compile(expression).and_then(|e| e.evaluate_without_context());
    let value = value.unwrap_or_else(|e| panic!("{expression}: {e}"));
    value.iter().map(|i| i.string_value().unwrap()).collect::<Vec<_>>().join(" ")
}

fn error(expression: &str) -> String {
    match XPath::compile(expression).and_then(|e| e.evaluate_without_context()) {
        Ok(v) => panic!("{expression}: {v:?}"),
        Err(e) => e.code().local_name().to_owned(),
    }
}

/// Validates a document and evaluates an expression with the schema.
fn typed(schema: &str, document: &str, expression: &str) -> String {
    let schema = format!(
        "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' targetNamespace='urn:t' xmlns:t='urn:t' \
         elementFormDefault='qualified'>{schema}</xs:schema>"
    );
    let schema = Schema::parse(&schema).unwrap();
    let valid = schema.validate(&Document::parse(document).unwrap()).unwrap_or_else(|e| panic!("{e}"));
    let compiled = XPath::builder().namespace("t", "urn:t").unwrap().schema(&schema).compile(expression);
    let value = compiled.and_then(|e| e.evaluate(&valid));
    let value = value.unwrap_or_else(|e| panic!("{expression}: {e}"));
    value.iter().map(|i| i.string_value().unwrap()).collect::<Vec<_>>().join(" ")
}

#[test]
fn names_keep_their_prefixes() {
    let document = Document::parse("<r xmlns:a='u' xmlns:b='u'><a:x/><b:x/><a:x/></r>").unwrap();
    let names = XPath::compile("*/*/name()").unwrap().evaluate(&document).unwrap();
    let names: Vec<_> = names.iter().map(|i| i.string_value().unwrap()).collect();
    assert_eq!(names, ["a:x", "b:x", "a:x"]);
}

#[test]
fn lines_of_elements() {
    let options = ParseOptions { line_numbers: true, ..ParseOptions::default() };
    let text = "<!DOCTYPE r [<!ENTITY e '<i/>\n'>]>\n<r\n a=''>\n<b/>&e;<!--\n--><c/></r>";
    let document = Document::parse_with(text, &options).unwrap();
    let lines: Vec<_> = document
        .root()
        .axis(nimloth::Axis::Descendant)
        .filter_map(|n| Some((n.name()?.local_name().to_owned(), n.line()?)))
        .collect();
    let expected = [("r", 3), ("b", 5), ("i", 5), ("c", 6)].map(|(n, l)| (n.to_owned(), l));
    assert_eq!(lines, expected);
    let without = Document::parse("<r/>").unwrap();
    assert_eq!(without.root().children().next().unwrap().line(), None);
}

#[test]
fn unparsed_entities() {
    let options =
        ParseOptions { document_uri: Some("http://example.com/d/x.xml".to_owned()), ..ParseOptions::default() };
    let text = "<!DOCTYPE r [<!NOTATION n SYSTEM 'n'><!ENTITY e PUBLIC 'p' '../i.gif' NDATA n><!ENTITY e SYSTEM 'other' NDATA n>]><r/>";
    let document = Document::parse_with(text, &options).unwrap();
    let root = document.root();
    let entity = root.document().unparsed_entity("e").unwrap();
    assert_eq!((entity.system_id.as_str(), entity.public_id.as_deref()), ("http://example.com/i.gif", Some("p")));
    assert!(document.root().document().unparsed_entity("x").is_none());
}

#[test]
fn years_and_zones() {
    assert_eq!(eval("format-date(xs:date('-0044-03-15'), '[Y]')"), "44");
    assert_eq!(eval("format-time(xs:time('10:00:00+05:30'), '[Z,*-2]|[Z,*-1]')"), "+05:30|+5:30");
    assert_eq!(eval("format-time(xs:time('10:00:00+05:00'), '[Z,*-2]|[Z,*-1]')"), "+05|+5");
}

#[test]
fn numbers_in_words_and_symbols() {
    assert_eq!(eval("format-integer(1234, 'Ww')"), "One Thousand Two Hundred and Thirty-Four");
    assert_eq!(
        eval("(1000, 1001, 1100, 100) ! format-integer(., 'w')"),
        "one thousand one thousand and one one thousand one hundred one hundred"
    );
    assert_eq!(eval("format-integer(101, 'w;o')"), "one hundred and first");
    assert_eq!(
        eval("(0, 1, 20, 35, 36, 50, 51, -1) ! format-integer(., '&#x2460;')".replace("&#x2460;", "\u{2460}").as_str()),
        "\u{24EA} \u{2460} \u{2473} \u{325F} \u{32B1} \u{32BF} 51 -\u{2460}"
    );
    assert_eq!(eval("(0, 1, 20, 21) ! format-integer(., '\u{2488}')"), "\u{1F100} \u{2488} \u{249B} 21");
    assert_eq!(eval("(0, 10, 11) ! format-integer(., '\u{24F5}')"), "0 \u{24FE} 11");
    assert_eq!(eval("(0, 10, 11) ! format-integer(., '\u{2780}')"), "\u{1F10B} \u{2789} 11");
}

#[test]
fn exact_rounding_of_doubles() {
    assert_eq!(eval("round(2.5e0), round(1.005e0, 2), round-half-to-even(1.5e0), round(1.15e0, 1)"), "3 1 2 1.1");
}

#[test]
fn old_names_of_blocks() {
    assert_eq!(
        eval(
            "matches('\u{3B1}', '\\p{IsGreek}'), matches('\u{20D0}', '\\p{IsCombiningMarksforSymbols}'), matches('\u{E000}', '\\p{IsPrivateUse}')"
        ),
        "true true true"
    );
    assert_eq!(error("matches('a', '\\p{IsNothing}')"), "FORX0002");
}

#[test]
fn errors_with_objects() {
    let e = XPath::compile("error(QName('u', 'c'), 'd', (1, 2))").unwrap().evaluate_without_context().unwrap_err();
    assert_eq!(e.value().unwrap().len(), 2);
    let e = XPath::compile("error(QName('u', 'c'), 'd')").unwrap().evaluate_without_context().unwrap_err();
    assert!(e.value().is_none() && e.origin().is_none());
}

#[test]
fn ids_of_elements() {
    let schema = "<xs:element name='r'><xs:complexType><xs:sequence><xs:element name='i' type='xs:ID' maxOccurs='3'/></xs:sequence></xs:complexType></xs:element>";
    let document = "<t:r xmlns:t='urn:t'><t:i>a</t:i><t:i>b</t:i></t:r>";
    assert_eq!(typed(schema, document, "id('b')/name(), element-with-id('b')/name()"), "t:i t:r");
}

#[test]
fn values_divided_by_comments() {
    let schema = "<xs:element name='n' type='xs:integer'/><xs:element name='s' type='xs:string'/><xs:element name='k' type='xs:token'/>";
    let of = |text: &str, expression: &str| {
        typed(schema, &format!("<t:{0} xmlns:t='urn:t'>{1}</t:{0}>", &text[..1], &text[1..]), expression)
    };
    assert_eq!(of("n 1<!--c-->2 ", "'[' || . || ']', */text(), */comment(), data(*) + 1"), "[12] 1 2 c 13");
    assert_eq!(of("s 1 <?p?> 2 ", "'[' || . || ']'"), "[ 1  2 ]");
    assert_eq!(of("k  a <!--c--> b  c\n", "'[' || . || ']', count(*/text())"), "[a b c] 2");
}

#[test]
fn tests_for_declarations() {
    let schema = "<xs:element name='h' type='xs:decimal'/><xs:element name='m' type='xs:integer' substitutionGroup='t:h'/>\
        <xs:element name='d' substitutionGroup='t:h' nillable='true'><xs:simpleType><xs:restriction base='xs:decimal'/></xs:simpleType></xs:element>\
        <xs:simpleType name='u'><xs:union memberTypes='xs:integer xs:date'/></xs:simpleType><xs:attribute name='a' type='t:u'/>\
        <xs:element name='r'><xs:complexType><xs:sequence><xs:element ref='t:h' maxOccurs='9'/></xs:sequence><xs:attribute ref='t:a'/></xs:complexType></xs:element>";
    let document = "<t:r xmlns:t='urn:t' xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' t:a='5'><t:h>1.5</t:h><t:m>2</t:m><t:d>3</t:d><t:d xsi:nil='true'/></t:r>";
    assert_eq!(typed(schema, document, "*/* ! (. instance of schema-element(t:h))"), "true true true true");
    assert_eq!(typed(schema, document, "count(*/schema-element(t:m)), count(*/@schema-attribute(t:a))"), "1 1");
    assert_eq!(
        typed(schema, document, "*/@* ! (. instance of attribute(*, t:u)), data(*/@*) instance of xs:integer"),
        "true true"
    );
    assert_eq!(typed(schema, document, "1 instance of t:u, '1' cast as t:u instance of xs:integer"), "true true");
}

#[test]
fn notations() {
    let schema = "<xs:notation name='g' public='g'/><xs:simpleType name='f'><xs:restriction base='xs:NOTATION'><xs:enumeration value='t:g'/></xs:restriction></xs:simpleType>\
        <xs:element name='r'><xs:complexType><xs:attribute name='a' type='t:f'/></xs:complexType></xs:element>";
    let document = "<t:r xmlns:t='urn:t' a='t:g'/>";
    assert_eq!(
        typed(
            schema,
            document,
            "data(*/@a) eq data(*/@a), xs:QName(data(*/@a)) eq QName('urn:t', 'g'), count(distinct-values((*/@a, */@a)))"
        ),
        "true true 1"
    );
}

#[test]
fn schemas_that_describe_schemas() {
    // It declares the built-in types again, which changes nothing.
    let parse = |text: &str| Document::parse(text).unwrap();
    let schemas = Schema::builder()
        .schema(&parse("<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' targetNamespace='http://www.w3.org/2001/XMLSchema'><xs:complexType name='anyType' mixed='true'><xs:sequence><xs:any minOccurs='0' maxOccurs='unbounded' processContents='lax'/></xs:sequence></xs:complexType></xs:schema>"))
        .schema(&parse("<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:element name='h' abstract='true' type='xs:anyType'/><xs:element name='m' substitutionGroup='h' type='t'/><xs:complexType name='t'/></xs:schema>"))
        .build();
    let document = Document::parse("<m/>").unwrap();
    assert!(schemas.unwrap().validate(&document).is_ok());
}

#[test]
fn doctypes() {
    let output =
        |document: &str, parameters: &str| eval(&format!("serialize(parse-xml('{document}'), map {{ {parameters} }})"));
    assert_eq!(output("<!--c--><a/>", "'doctype-system': 'a\"b'"), "<!--c--><!DOCTYPE a SYSTEM 'a\"b'><a/>");
    assert_eq!(output("<a/>", "'doctype-system': 's', 'doctype-public': 'p'"), "<!DOCTYPE a PUBLIC \"p\" \"s\"><a/>");
}

#[test]
fn namespace_nodes_and_nodes_without_parent() {
    let document = Document::parse("<r xmlns:p='u'><a/></r>").unwrap();
    let names = |e: &str| {
        let value = XPath::compile(e).unwrap().evaluate(&document).unwrap();
        value.iter().map(|i| i.string_value().unwrap()).collect::<Vec<_>>().join(" ")
    };
    assert_eq!(names("sort(*/namespace::*/name())"), "p xml");
    assert_eq!(names("count(*/a/namespace::p), */namespace::p/../name()"), "1 r");
}

#[test]
#[cfg_attr(target_family = "wasm", ignore = "needs threads")]
fn contexts_can_be_shared() {
    // One expression in several threads.
    let expression = Arc::new(XPath::compile("sum(1 to 100)").unwrap());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            let expression = Arc::clone(&expression);
            scope.spawn(move || {
                let value = expression.evaluate_without_context().unwrap();
                assert_eq!(value.first().unwrap().string_value().unwrap(), "5050");
            });
        }
    });
}
