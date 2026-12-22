//! Validation of documents while they are read must give what validation of
//! documents in memory gives.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::io::{Cursor, Read};
use std::sync::Arc;

use common::{schema, wrap};
use nimloth_xdm::node::construct::XSLT;
use nimloth_xdm::node::{NodeKind, StreamedDocument};
use nimloth_xdm::{Error, ErrorCategory, Node, NodeEvent, NodeSource, WorkBudget};
use nimloth_xml::{DocumentReader, ParseOptions, parse_str};
use nimloth_xsd::{NodeValidation, Schema, Validating, ValidationCodes, ValidationOptions};

const CODES: ValidationCodes = ValidationCodes {
    invalid: "INVALID",
    undeclared: "UNDECLARED",
    typed_root: true,
    document: "DOCUMENT",
    ids: "IDS",
};

fn source(text: &str) -> Box<dyn NodeSource> {
    let bytes: Arc<[u8]> = Arc::from(text.as_bytes());
    let open = move |from: u64| {
        let rest = bytes.get(from as usize..).unwrap_or_default().to_vec();
        Ok(Box::new(Cursor::new(rest)) as Box<dyn Read + Send>)
    };
    let options = ParseOptions::default().line_numbers(true);
    Box::new(DocumentReader::new(open(0).unwrap(), &options).unwrap().reopening(Arc::new(open)))
}

fn validating(schema: &Schema, text: &str, how: &NodeValidation, budget: &WorkBudget) -> Validating {
    schema.validate_source(source(text), None, how, &CODES, budget).unwrap()
}

fn in_memory(source: Box<dyn NodeSource>) -> Result<Node, Error> {
    let document = StreamedDocument::open(source, None, None)?;
    document.root().keep();
    document.check()?;
    Ok(document.root().clone())
}

fn describe(root: &Node) -> String {
    let mut out = String::new();
    let mut open = vec![root.clone()];
    while let Some(node) = open.pop() {
        let ty = node.type_annotation().map(|t| t.describe());
        let value = (node.kind() != NodeKind::Document).then(|| node.typed_value().map_err(|e| e.code().lexical()));
        out.push_str(&format!("{:?} {:?} {ty:?} {value:?} ", node.kind(), node.name()));
        out.push_str(&format!("{} {} {}\n", node.is_nilled(), node.is_id(), node.is_idrefs()));
        open.extend(node.attributes().chain(node.children()));
    }
    out
}

/// Compares both ways, and gives the typed document or the error.
#[track_caller]
fn check_as(schema: &Schema, how: &NodeValidation, text: &str) -> Result<String, Error> {
    let unlimited = WorkBudget::unlimited();
    let document = parse_str(text, &ParseOptions::default()).unwrap();
    let expected = schema.validate_node(&document.root(), how, &CODES, &XSLT, &unlimited).map(|n| describe(&n));
    let found = in_memory(Box::new(validating(schema, text, how, &unlimited))).map(|n| describe(&n));
    match (&expected, &found) {
        (Ok(expected), Ok(found)) => assert_eq!(found, expected, "{text}"),
        (Err(expected), Err(found)) => assert_eq!(found.code(), expected.code(), "{found}\n{expected}\n{text}"),
        _ => panic!("{found:?}\ninstead of {expected:?}\n{text}"),
    }
    found
}

#[track_caller]
fn valid(schema: &Schema, text: &str) -> String {
    check_as(schema, &NodeValidation::Strict, text).unwrap_or_else(|e| panic!("{e}\n{text}"))
}

#[track_caller]
fn invalid(schema: &Schema, text: &str, code: &str, message: &str) {
    let error = check_as(schema, &NodeValidation::Strict, text).expect_err(text);
    assert!(error.is(code) && error.to_string().contains(message), "{error}");
}

#[test]
fn values() {
    let s = schema(
        "<xs:element name='r'><xs:complexType mixed='true'><xs:sequence>
           <xs:element name='i' type='xs:int' default='4' nillable='true' minOccurs='0' maxOccurs='9'/>
           <xs:element name='t' type='xs:token' minOccurs='0'/>
           <xs:element name='q' type='xs:QName' default='xs:a' minOccurs='0'/>
           <xs:any processContents='lax' minOccurs='0' maxOccurs='9'/></xs:sequence>
           <xs:attribute name='d' type='xs:NMTOKENS' default='x y'/></xs:complexType></xs:element>",
    );
    for text in [
        "<r/>",
        "<r d=' a  b '>x<i> 1 </i>y<i/><i>2<!--c-->3<?p i?></i><!--d--><t> a <!--c--> b </t><q/></r>",
        "<r><i xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xsi:nil='true'/><q xmlns:p='urn:p'>p:b</q></r>",
        "<r><t><![CDATA[ a ]]></t><o><r><i>7</i></r>text</o></r>",
        "<!--a--><?b c?><r/><!--d-->",
        "<r xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xmlns:xs='http://www.w3.org/2001/XMLSchema'><i xsi:type='xs:byte'>5</i></r>",
    ] {
        valid(&s, text);
    }
    invalid(&s, "<r>\n<i>1</i>\n<i>b</i></r>", "INVALID", "line 3");
    // The wildcard allows it, with the type of the declaration but without its default value.
    invalid(&s, "<r><t/><i/></r>", "INVALID", "cvc-datatype-valid");
    invalid(&s, "<r><i>1<b/></i></r>", "INVALID", "(at /r/i, line 1)");
    invalid(&s, "<r x='1'/>", "INVALID", "x");
    invalid(&s, "<x/>", "UNDECLARED", "x");
    assert!(check_as(&s, &NodeValidation::Lax, "<x><r><i> 2 </i></r></x>").unwrap().contains("2"));
    assert!(check_as(&s, &NodeValidation::Lax, "<x><r><i>b</i></r></x>").unwrap_err().is("INVALID"));
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence><xs:element name='i'/></xs:sequence></xs:complexType></xs:element>",
    );
    invalid(&s, "<r/>", "INVALID", "cvc-complex-type.2.4");
    invalid(&s, "<r><j/></r>", "INVALID", "cvc-complex-type.2.4");
    invalid(&s, "<r><i/><i/></r>", "INVALID", "cvc-complex-type.2.4");
    invalid(&s, "<r>x<i/></r>", "INVALID", "cvc-complex-type.2.3");
}

#[test]
fn identity_constraints() {
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence><xs:element name='g' maxOccurs='9'><xs:complexType><xs:sequence>
             <xs:element name='k' maxOccurs='9'><xs:complexType><xs:simpleContent><xs:extension base='xs:decimal'>
               <xs:attribute name='n' type='xs:string'/></xs:extension></xs:simpleContent></xs:complexType></xs:element>
             <xs:element name='f' type='xs:decimal' minOccurs='0' maxOccurs='9'/></xs:sequence></xs:complexType>
           <xs:key name='k'><xs:selector xpath='k'/><xs:field xpath='.'/></xs:key></xs:element></xs:sequence></xs:complexType>
         <xs:keyref name='f' refer='k'><xs:selector xpath='.//f'/><xs:field xpath='.'/></xs:keyref>
         <xs:unique name='u'><xs:selector xpath='g/k'/><xs:field xpath='@n'/></xs:unique></xs:element>",
    );
    valid(&s, "<r><g><k n='a'>1</k><k n='b'>2</k><f>1.0</f></g><g><k>4</k><k>3</k><f>3</f><f>2</f></g></r>");
    invalid(&s, "<r><g><k>1</k><k>2</k><k>\n1.0</k></g></r>", "INVALID", "cvc-identity-constraint");
    invalid(&s, "<r><g><k n='a'>1</k></g><g><k n='a'>1</k></g></r>", "INVALID", "cvc-identity-constraint");
    // Known at the end only.
    invalid(&s, "<r><g><k>1</k><f>5</f></g><g><k>2</k></g></r>", "INVALID", "cvc-identity-constraint.4.3");
}

#[test]
fn identifiers() {
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:choice maxOccurs='unbounded'><xs:element name='i' type='xs:ID'/>
           <xs:element name='f' type='xs:IDREFS'/><xs:element ref='r'/></xs:choice></xs:complexType></xs:element>",
    );
    let found = valid(&s, "<r><f>b a</f><i>a</i><i>b</i><f>a</f></r>");
    assert_eq!(found.matches("false true false").count(), 2, "{found}");
    // An element names the one around it, also twice.
    valid(&s, "<r><i>a</i><i>a</i></r>");
    invalid(&s, "<r><i>a</i><r><i>a</i></r></r>", "IDS", "a");
    invalid(&s, "<r><i>a</i><f>c</f></r>", "IDS", "c");
}

#[test]
fn assertions() {
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence><xs:element name='p' type='p' maxOccurs='9'/></xs:sequence></xs:complexType></xs:element>
         <xs:complexType name='p'><xs:sequence><xs:element name='v' type='xs:int' maxOccurs='9'/><xs:element name='p' type='p' minOccurs='0'/></xs:sequence>
           <xs:attribute name='s' type='xs:int'/><xs:assert test='sum(v) = @s'/><xs:assert test='empty(..)'/></xs:complexType>",
    );
    valid(&s, "<r><p s='3'><v>1</v><v>2</v><p s='1'><v>1</v></p></p><p s='4'><v>4</v></p></r>");
    invalid(&s, "<r><p s='3'><v>1</v><v>2</v></p><p s='5'><v>4</v></p></r>", "INVALID", "cvc-assertion");
    invalid(&s, "<r><p s='3'><v>1</v><v>2</v><p s='0'><v>1</v></p></p></r>", "INVALID", "cvc-assertion");
}

/// What is read before an error is valid so far, and after it there is nothing.
#[test]
fn parts_before_errors() {
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence><xs:element name='i' type='xs:int' maxOccurs='99'/></xs:sequence></xs:complexType></xs:element>",
    );
    let budget = WorkBudget::unlimited();
    let mut read = validating(&s, "<r><i>1</i><i>2</i><i>x</i><i>3</i></r>", &NodeValidation::Strict, &budget);
    let mut texts = Vec::new();
    let error = loop {
        match read.next_event() {
            Ok(Some(NodeEvent::Text(text))) => texts.push(text),
            Ok(Some(_)) => {}
            Ok(None) => panic!("no error"),
            Err(e) => break e,
        }
    };
    assert!(error.is("INVALID"), "{error}");
    assert_eq!(texts, ["1", "2"]);
    assert!(in_memory(source("<r><i>1</r>")).unwrap_err().code().local_name().eq("NMLT0003"));
    let broken = validating(&s, "<r><i>1</i><i>2</r>", &NodeValidation::Strict, &budget);
    assert!(in_memory(Box::new(broken)).unwrap_err().code().local_name().eq("NMLT0003"));
    // The steps are limited.
    let text = format!("<r>{}</r>", "<i>1</i>".repeat(99));
    let limited = validating(&s, &text, &NodeValidation::Strict, &WorkBudget::new(100));
    assert_eq!(in_memory(Box::new(limited)).unwrap_err().category(), ErrorCategory::Limit);
}

/// Reading can go on from every place, with all that is known there.
#[test]
fn reading_again() {
    let s = Schema::parse(&wrap(
        "<xs:element name='r'><xs:complexType><xs:sequence><xs:element name='a' type='a' maxOccurs='9'/></xs:sequence></xs:complexType>
           <xs:unique name='u'><xs:selector xpath='a'/><xs:field xpath='i'/></xs:unique></xs:element>
         <xs:complexType name='a'><xs:sequence><xs:element name='i' type='xs:int'/></xs:sequence>
           <xs:attribute name='id' type='xs:ID'/><xs:assert test='i gt 0'/></xs:complexType>",
    ))
    .unwrap();
    for text in [
        "<r><a id='x'><i>1</i></a><a><i>2</i></a><a id='y'><i>3</i></a></r>",
        "<r><a id='x'><i>1</i></a><a><i>2</i></a><a id='x'><i>3</i></a></r>",
        "<r><a><i>1</i></a><a><i>2</i></a><a><i>1</i></a></r>",
        "<r><a><i>1</i></a><a><i>2</i></a><a><i>0</i></a></r>",
    ] {
        let budget = WorkBudget::unlimited();
        let rest = |source: &mut dyn NodeSource| {
            let mut events = Vec::new();
            loop {
                match source.next_event() {
                    Ok(Some(event)) => events.push(format!("{event:?}")),
                    Ok(None) => return events,
                    Err(e) => {
                        events.push(e.to_string());
                        return events;
                    }
                }
            }
        };
        let all = rest(&mut validating(&s, text, &NodeValidation::Strict, &budget));
        for before in 0..all.len() {
            let mut read = validating(&s, text, &NodeValidation::Strict, &budget);
            for _ in 0..before {
                read.next_event().unwrap();
            }
            let place = read.checkpoint().unwrap();
            drop(rest(&mut read));
            for _ in 0..2 {
                assert_eq!(rest(&mut *place.resume().unwrap()), all[before..], "{before}\n{text}");
            }
        }
    }
}

#[test]
fn paths_of_what_is_reported_later() {
    let schema = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence maxOccurs='unbounded'>
           <xs:element name='k' type='xs:string' minOccurs='0'/>
           <xs:element name='s' minOccurs='0'><xs:complexType><xs:sequence><xs:element name='z' type='xs:string' maxOccurs='9'/></xs:sequence>
             <xs:attribute name='i' type='xs:IDREF'/></xs:complexType></xs:element>
         </xs:sequence></xs:complexType>
         <xs:key name='key'><xs:selector xpath='k'/><xs:field xpath='.'/></xs:key>
         <xs:keyref name='ref' refer='key'><xs:selector xpath='s/z'/><xs:field xpath='.'/></xs:keyref></xs:element>",
    );
    let text = "<r><k>1</k>\n<s i='none'>\n<z>1</z>\n<z>2</z></s></r>";
    let found = schema.assess_source(source(text), &ValidationOptions::default()).unwrap();
    let found: Vec<_> = found.iter().map(|v| (v.rule, v.path.as_str(), v.line)).collect();
    assert_eq!(found, [("cvc-identity-constraint.4.3", "/r/s/z", Some(4)), ("cvc-id.1", "/r/s", Some(2))]);
}
