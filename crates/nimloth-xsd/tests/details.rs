//! Less obvious rules of XSD 1.1.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{bad, doc, no, ok, schema, wrap_t};
use nimloth_xdm::{AtomicValue, Document, Node};
use nimloth_xml::{ParseOptions, parse_str};
use nimloth_xsd::{Schema, ValidationOptions};

const XSI: &str = "xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xmlns:xs='http://www.w3.org/2001/XMLSchema'";

fn first(node: &Node) -> Node {
    node.children().next().unwrap()
}

#[test]
fn xsi_attributes() {
    let s = schema(
        "<xs:simpleType name='u'><xs:union memberTypes='xs:int xs:boolean'/></xs:simpleType>
         <xs:element name='r'><xs:complexType><xs:sequence><xs:element name='u' type='u'/></xs:sequence></xs:complexType></xs:element>
         <xs:element name='any'/>",
    );
    ok(
        &s,
        &format!("<r {XSI} xsi:schemaLocation='a b' xsi:noNamespaceSchemaLocation='c'><u xsi:type='xs:int'>1</u></r>"),
    );
    no(&s, &format!("<r {XSI}><u xsi:type='xs:string'>1</u></r>"), "cvc-elt.4.3");
    no(&s, &format!("<r {XSI}><u xsi:type='xs:int'>true</u></r>"), "cvc-datatype-valid");
    no(&s, &format!("<r {XSI} xsi:other='1'><u>1</u></r>"), "cvc-complex-type.3.2.2");
    // xs:anyType processes its content laxly.
    ok(&s, "<any x='1'>a<b/>c</any>");
    no(&s, "<any><r/></any>", "cvc-complex-type.2.4");
    ok(&s, &format!("<any {XSI} xsi:type='xs:date'>2000-01-01</any>"));
    bad(
        "<xs:attribute name='type' targetNamespace='http://www.w3.org/2001/XMLSchema-instance'/>",
        "s4s-att-not-allowed",
    );
}

#[test]
fn nil_details() {
    let s = schema(
        "<xs:element name='f' type='xs:int' nillable='true' fixed='1'/>
         <xs:element name='a' nillable='true'><xs:complexType><xs:sequence><xs:element name='b'/></xs:sequence><xs:attribute name='q' use='required'/></xs:complexType></xs:element>
         <xs:element name='d' type='xs:int' nillable='true' default='3'/>",
    );
    no(&s, &format!("<f {XSI} xsi:nil='1'/>"), "cvc-elt.3.2.2");
    ok(&s, &format!("<a {XSI} xsi:nil='true' q=''/>"));
    no(&s, &format!("<a {XSI} xsi:nil='true'/>"), "cvc-complex-type.4");
    no(&s, &format!("<a {XSI} xsi:nil='false' q=''/>"), "cvc-complex-type.2.4");
    let d = ok(&s, &format!("<d {XSI} xsi:nil='true'/>"));
    assert_eq!(first(&d.root()).string_value(), "");
    let d = ok(&s, "<d><!-- still empty --></d>");
    assert_eq!(first(&d.root()).string_value(), "3");
    // The type of an element without content must not be abstract either.
    let s = schema(
        "<xs:complexType name='A' abstract='true'><xs:sequence/></xs:complexType>
         <xs:complexType name='B'><xs:complexContent><xs:extension base='A'/></xs:complexContent></xs:complexType>
         <xs:element name='a' type='A' nillable='true'/><xs:element name='b' type='xs:anyType' nillable='true'/>",
    );
    for nil in ["", "xsi:nil='true'"] {
        no(&s, &format!("<a {XSI} {nil}/>"), "cvc-type.2");
        ok(&s, &format!("<a {XSI} {nil} xsi:type='B'/>"));
        no(&s, &format!("<b {XSI} {nil} xsi:type='A'/>"), "cvc-type.2");
    }
}

#[test]
fn key_values() {
    let keyed = |ty: &str, kind: &str| {
        format!(
            "<xs:element name='r'><xs:complexType><xs:sequence><xs:element name='k' maxOccurs='9' nillable='true' type='{ty}'/></xs:sequence></xs:complexType>
             <xs:{kind} name='k'><xs:selector xpath='k'/><xs:field xpath='.'/></xs:{kind}></xs:element>"
        )
    };
    let two = |a: &str, b: &str| format!("<r><k>{a}</k><k>{b}</k></r>");
    let dup = "cvc-identity-constraint.4";
    for (ty, a, b, same) in [
        ("xs:float", "0", "-0", true),
        ("xs:double", "NaN", "NaN", true),
        ("xs:decimal", "1", "1.00", true),
        ("xs:string", "1", "1.0", false),
        ("xs:dateTime", "2000-01-01T12:00:00Z", "2000-01-01T13:00:00+01:00", true),
        ("xs:dateTime", "2000-01-01T12:00:00Z", "2000-01-01T12:00:00", false),
        ("xs:hexBinary", "aF", "Af", true),
        ("xs:NMTOKENS", "a b", "a  b", true),
        ("xs:NMTOKENS", "a b", "b a", false),
        ("xs:duration", "P12M", "P1Y", true),
        ("xs:QName", "xml:a", "a", false),
    ] {
        let s = schema(&keyed(ty, "unique"));
        if same { no(&s, &two(a, b), dup) } else { drop(ok(&s, &two(a, b))) }
    }
    // Values of different primitive types are never equal.
    let s = schema(&keyed("xs:anySimpleType", "unique"));
    let typed = |x: &str, y: &str| format!("<r {XSI}><k xsi:type='{x}'>1</k><k xsi:type='{y}'>1</k></r>");
    ok(&s, &typed("xs:int", "xs:double"));
    ok(&s, &typed("xs:int", "xs:string"));
    no(&s, &typed("xs:int", "xs:byte"), dup);
    let names = typed("xs:NCName", "xs:string").replace(">1<", ">a<");
    no(&s, &names, dup);
    // Nilled nodes have no value: nothing for unique, an error for key.
    ok(&s, &format!("<r {XSI}><k xsi:nil='true'/><k xsi:nil='true'/></r>"));
    let s = schema(&keyed("xs:int", "key"));
    no(&s, &format!("<r {XSI}><k xsi:nil='true'/></r>"), "cvc-identity-constraint.4.2");
}

#[test]
fn constraint_fields() {
    let s = schema(&wrap_t(
        "<xs:element name='r' xpathDefaultNamespace='urn:t'><xs:complexType><xs:sequence><xs:any processContents='lax' maxOccurs='9'/></xs:sequence></xs:complexType>
           <xs:unique name='u'><xs:selector xpath='.//e'/><xs:field xpath='@a | @b'/><xs:field xpath='x' xpathDefaultNamespace=''/></xs:unique></xs:element>
         <xs:element name='s'><xs:complexType><xs:sequence><xs:any processContents='lax' maxOccurs='9'/></xs:sequence></xs:complexType><xs:unique ref='t:u'/></xs:element>
         <xs:element name='e'><xs:complexType><xs:sequence><xs:element name='x' type='xs:int' minOccurs='0' maxOccurs='2' form='unqualified'/><xs:element name='e' minOccurs='0'/></xs:sequence><xs:attribute name='a'/><xs:attribute name='b'/></xs:complexType></xs:element>",
    )
    .replace(" xpathDefaultNamespace='urn:t'><xs:complexType>", "><xs:complexType>")
    .replace("<xs:schema ", "<xs:schema xpathDefaultNamespace='##targetNamespace' "));
    let t = |root: &str, x: &str| format!("<t:{root} xmlns:t='urn:t'>{x}</t:{root}>");
    ok(&s, &t("r", "<t:e a='1'><x>1</x></t:e><t:e b='1'><x>2</x></t:e><t:e a='1'/><t:e a='1'/>"));
    no(&s, &t("r", "<t:e a='1'><x>1</x></t:e><t:e b='1'><x>1</x></t:e>"), "cvc-identity-constraint.4");
    no(&s, &t("s", "<t:e a='1'><x>1</x></t:e><t:e b='1'><x>1</x></t:e>"), "cvc-identity-constraint.4");
    no(&s, &t("r", "<t:e a='1' b='2'/>"), "cvc-identity-constraint.3");
    no(&s, &t("r", "<t:e a='1'><x>1</x><x>2</x></t:e>"), "cvc-identity-constraint.3");
    bad("<xs:element name='a'><xs:unique ref='q'/></xs:element>", "src-resolve");
    bad("<xs:element name='a'><xs:unique name='q'/></xs:element>", "src-identity-constraint");
    // A field must select something with a simple type.
    let s = schema(
        "<xs:element name='a'><xs:complexType><xs:sequence><xs:element name='b'><xs:complexType><xs:sequence/></xs:complexType></xs:element></xs:sequence></xs:complexType><xs:unique name='q'><xs:selector xpath='.'/><xs:field xpath='b'/></xs:unique></xs:element>",
    );
    no(&s, "<a><b/></a>", "cvc-identity-constraint.3");
}

#[test]
fn defaults_of_the_schema_element() {
    let s = schema(
        "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' blockDefault='extension' finalDefault='restriction'>
           <xs:complexType name='b'/><xs:complexType name='e'><xs:complexContent><xs:extension base='b'/></xs:complexContent></xs:complexType>
           <xs:element name='r' type='b'/><xs:element name='q' type='b' block=''/></xs:schema>",
    );
    no(&s, &format!("<r {XSI} xsi:type='e'/>"), "cvc-elt.4.3");
    // The type blocks extensions as well.
    no(&s, &format!("<q {XSI} xsi:type='e'/>"), "cvc-elt.4.3");
    let e = nimloth_xsd::Schema::parse(
        "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' finalDefault='restriction'><xs:simpleType name='a'><xs:restriction base='xs:int'/></xs:simpleType><xs:simpleType name='b'><xs:restriction base='a'/></xs:simpleType></xs:schema>",
    );
    assert!(e.unwrap_err().message().starts_with("st-props-correct.3"));
}

#[test]
fn wildcards_of_attribute_groups() {
    // Groups intersect, extensions unite.
    let s = schema(
        "<xs:attributeGroup name='g'><xs:anyAttribute namespace='urn:a urn:b' processContents='skip'/></xs:attributeGroup>
         <xs:attributeGroup name='h'><xs:anyAttribute namespace='urn:b urn:c' processContents='skip'/></xs:attributeGroup>
         <xs:complexType name='b'><xs:attributeGroup ref='g'/><xs:attributeGroup ref='h'/></xs:complexType>
         <xs:complexType name='c'><xs:complexContent><xs:extension base='b'><xs:anyAttribute namespace='urn:d' processContents='skip'/></xs:extension></xs:complexContent></xs:complexType>
         <xs:element name='b' type='b'/><xs:element name='c' type='c'/>",
    );
    let e = |name: &str, ns: &str| format!("<{name} xmlns:p='{ns}' p:x='1'/>");
    ok(&s, &e("b", "urn:b"));
    no(&s, &e("b", "urn:a"), "cvc-complex-type.3.2.2");
    ok(&s, &e("c", "urn:b"));
    ok(&s, &e("c", "urn:d"));
    no(&s, &e("c", "urn:c"), "cvc-complex-type.3.2.2");
}

#[test]
fn restriction_keeps_unmentioned_attributes() {
    let s = schema(
        "<xs:complexType name='b'><xs:attribute name='x' type='xs:int'/><xs:attribute name='y'/><xs:anyAttribute processContents='skip'/></xs:complexType>
         <xs:element name='r'><xs:complexType><xs:complexContent><xs:restriction base='b'><xs:attribute name='y' use='prohibited'/></xs:restriction></xs:complexContent></xs:complexType></xs:element>",
    );
    ok(&s, "<r x='1'/>");
    no(&s, "<r x='a'/>", "cvc-attribute.3");
    no(&s, "<r y='1'/>", "cvc-complex-type.3.2.2");
    // Wildcards are not inherited by restrictions.
    no(&s, "<r z='1'/>", "cvc-complex-type.3.2.2");
}

#[test]
fn substitution_takes_the_type_of_the_head() {
    let s = schema(
        "<xs:element name='h' type='xs:int'/><xs:element name='m' substitutionGroup='h'/><xs:element name='n' substitutionGroup='m h'/>
         <xs:element name='r'><xs:complexType><xs:sequence><xs:element ref='h' maxOccurs='unbounded'/></xs:sequence></xs:complexType></xs:element>",
    );
    ok(&s, "<r><h>1</h><m>2</m><n>3</n></r>");
    no(&s, "<r><m>x</m></r>", "cvc-datatype-valid");
    // Members take part in unique particle attribution.
    bad(
        "<xs:element name='h'/><xs:element name='m' substitutionGroup='h'/>
         <xs:complexType name='t'><xs:choice><xs:element ref='h'/><xs:element ref='m'/></xs:choice></xs:complexType>",
        "cos-nonambig",
    );
}

#[test]
fn assertion_details() {
    let s = schema(&wrap_t(
        "<xs:complexType name='b'><xs:sequence><xs:element name='x' type='xs:int' maxOccurs='9' form='qualified'/></xs:sequence><xs:assert test='count(t:x) lt 4' xmlns:t='urn:t'/></xs:complexType>
         <xs:complexType name='c'><xs:complexContent><xs:extension base='t:b'><xs:assert test='x = 1' xpathDefaultNamespace='##targetNamespace'/></xs:extension></xs:complexContent></xs:complexType>
         <xs:element name='r' type='t:c'/>
         <xs:simpleType name='l'><xs:list itemType='xs:int'/></xs:simpleType>
         <xs:element name='l'><xs:simpleType><xs:restriction base='t:l'><xs:assertion test='sum($value) = 6'/></xs:restriction></xs:simpleType></xs:element>
         <xs:element name='o'><xs:complexType mixed='true'><xs:sequence/><xs:attribute name='a'/><xs:assert test='@a = string(.)'/></xs:complexType></xs:element>",
    ));
    let r = |n: &[i32]| {
        let items: String = n.iter().map(|i| format!("<x>{i}</x>")).collect();
        format!("<r xmlns='urn:t'>{items}</r>")
    };
    ok(&s, &r(&[1, 2, 3]));
    no(&s, &r(&[1, 2, 3, 4]), "cvc-assertion");
    no(&s, &r(&[2, 3]), "cvc-assertion");
    ok(&s, "<l xmlns='urn:t'>1 2 3</l>");
    no(&s, "<l xmlns='urn:t'>1 2</l>", "cvc-datatype-valid");
    ok(&s, "<o xmlns='urn:t' a='b'>b</o>");
    bad("<xs:complexType name='t'><xs:assert/></xs:complexType>", "s4s-att-must-appear");
}

#[test]
fn facets_of_lists_and_unions() {
    bad(
        "<xs:simpleType name='u'><xs:union memberTypes='xs:int'/></xs:simpleType><xs:simpleType name='v'><xs:restriction base='u'><xs:maxInclusive value='3'/></xs:restriction></xs:simpleType>",
        "cos-applicable-facets",
    );
    bad(
        "<xs:simpleType name='u'><xs:list itemType='xs:int'/></xs:simpleType><xs:simpleType name='v'><xs:restriction base='u'><xs:whiteSpace value='replace'/></xs:restriction></xs:simpleType>",
        "whiteSpace-valid-restriction",
    );
    let s = schema(
        "<xs:simpleType name='u'><xs:union memberTypes='xs:int xs:string'/></xs:simpleType>
         <xs:element name='v'><xs:simpleType><xs:restriction base='u'><xs:enumeration value='1'/><xs:enumeration value='a'/></xs:restriction></xs:simpleType></xs:element>
         <xs:element name='q'><xs:simpleType><xs:restriction base='xs:QName'><xs:enumeration value='xml:a'/><xs:enumeration value='b'/></xs:restriction></xs:simpleType></xs:element>",
    );
    ok(&s, "<v> +1 </v>");
    ok(&s, "<v>a</v>");
    no(&s, "<v>2</v>", "cvc-datatype-valid");
    no(&s, "<v> a</v>", "cvc-datatype-valid");
    ok(&s, "<q>xml:a</q>");
    ok(&s, "<q>b</q>");
    no(&s, "<q xmlns='urn:x'>b</q>", "cvc-");
}

#[test]
fn untyped_simple_types() {
    let s = schema(
        "<xs:element name='s' type='xs:anySimpleType'/><xs:element name='a' type='xs:anyAtomicType'/><xs:element name='e' type='xs:error'/>",
    );
    ok(&s, "<s>a b</s>");
    ok(&s, "<a> 1 </a>");
    no(&s, "<s><b/></s>", "cvc-type.3.1.2");
    no(&s, "<s x='1'/>", "cvc-type.3.1.1");
    no(&s, "<e/>", "cvc-datatype-valid");
    bad("<xs:simpleType name='a'><xs:restriction base='xs:anyAtomicType'/></xs:simpleType>", "cos-st-restricts.1.1");
    bad("<xs:simpleType name='a'><xs:restriction base='xs:nope'/></xs:simpleType>", "src-resolve");
}

#[test]
fn groups_with_occurrences() {
    let s = schema(
        "<xs:group name='g'><xs:choice><xs:element name='a'/><xs:element name='b'/></xs:choice></xs:group>
         <xs:element name='r'><xs:complexType><xs:sequence><xs:group ref='g' minOccurs='2' maxOccurs='2'/><xs:group ref='g' minOccurs='0' maxOccurs='0'/></xs:sequence></xs:complexType></xs:element>
         <xs:element name='z'><xs:complexType><xs:group ref='g' minOccurs='0' maxOccurs='0'/></xs:complexType></xs:element>",
    );
    ok(&s, "<r><a/><b/></r>");
    no(&s, "<r><a/></r>", "cvc-complex-type.2.4");
    no(&s, "<r><a/><b/><a/></r>", "cvc-complex-type.2.4");
    ok(&s, "<z/>");
    no(&s, "<z><a/></z>", "cvc-complex-type.2.1");
    bad("<xs:complexType name='t'><xs:group name='g'/></xs:complexType>", "s4s-att");
    bad("<xs:group name='g'/>", "s4s-elt");
}

#[test]
fn references_across_namespaces() {
    bad(
        &wrap_t(
            "<xs:element name='a' type='xs:int'/><xs:complexType name='c'><xs:sequence><xs:element ref='a'/></xs:sequence></xs:complexType>",
        ),
        "src-resolve",
    );
    bad("<xs:import/>", "src-import.1");
    let s = schema(&wrap_t(
        "<xs:element name='a'><xs:complexType><xs:sequence><xs:element name='u' form='unqualified'/><xs:element name='q' form='qualified'/><xs:element name='o' targetNamespace='urn:t'/></xs:sequence><xs:attribute name='l'/><xs:attribute name='p' form='qualified'/></xs:complexType></xs:element>",
    ));
    ok(&s, "<t:a xmlns:t='urn:t' l='' t:p=''><u/><t:q/><t:o/></t:a>");
    no(&s, "<t:a xmlns:t='urn:t' p=''><u/><t:q/><t:o/></t:a>", "cvc-complex-type.3.2.2");
    no(&s, "<t:a xmlns:t='urn:t'><t:u/><t:q/><t:o/></t:a>", "cvc-complex-type.2.4");
}

#[test]
fn local_declarations_in_other_namespaces() {
    // A restriction may declare elements in the namespace of the base.
    let s = schema(&wrap_t(
        "<xs:complexType name='b'><xs:sequence><xs:any namespace='urn:x' processContents='lax'/></xs:sequence></xs:complexType>
         <xs:element name='r'><xs:complexType><xs:complexContent><xs:restriction base='t:b'><xs:sequence><xs:element name='e' type='xs:int' targetNamespace='urn:x'/></xs:sequence></xs:restriction></xs:complexContent></xs:complexType></xs:element>",
    ));
    ok(&s, "<r xmlns='urn:t'><e xmlns='urn:x'>1</e></r>");
    no(&s, "<r xmlns='urn:t'><e xmlns='urn:x'>x</e></r>", "cvc-datatype-valid");
    bad(
        &wrap_t(
            "<xs:complexType name='b'><xs:sequence><xs:element name='e' targetNamespace='urn:x'/></xs:sequence></xs:complexType>",
        ),
        "src-element.4",
    );
}

#[test]
fn default_qnames_declare_their_prefixes() {
    let s = schema(
        "<xs:element name='a' type='t'/>
         <xs:complexType name='t'><xs:sequence>
           <xs:element name='b' type='xs:QName' default='p:y' minOccurs='0' xmlns:p='urn:p'/>
           <xs:element name='c' type='xs:QName' minOccurs='0'/>
           <xs:element name='m' default='text' minOccurs='0'><xs:complexType mixed='true'/></xs:element>
         </xs:sequence>
         <xs:attribute name='q' type='xs:QName' default='p:x' xmlns:p='urn:p'/>
         <xs:attribute name='l' default='p:v p:w' xmlns:p='urn:p'>
           <xs:simpleType><xs:list itemType='xs:QName'/></xs:simpleType>
         </xs:attribute></xs:complexType>",
    );
    let value = |d: &Document, path: &str| {
        let node = path.split('/').fold(d.root(), |n, step| match step.strip_prefix('@') {
            Some(name) => n.attribute(None, name).unwrap(),
            None => n.children().find(|c| c.name().is_some_and(|q| q.local_name() == step)).unwrap(),
        });
        let values = node.typed_value().unwrap();
        values
            .iter()
            .map(|v| match v.plain() {
                AtomicValue::QName(q) => format!("{}={}", q.lexical(), q.namespace().unwrap_or("")),
                v => v.string_value(),
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    // Not declared, declared the same, declared on an ancestor.
    for text in ["<a><b/></a>", "<a xmlns:p='urn:p'><b/></a>", "<a><b xmlns:p='urn:p'/></a>", "<a><b><!--c--></b></a>"]
    {
        let d = ok(&s, text);
        assert_eq!(value(&d, "a/@q"), "p:x=urn:p", "{text}");
        assert_eq!(value(&d, "a/@l"), "p:v=urn:p p:w=urn:p", "{text}");
        assert_eq!(value(&d, "a/b"), "p:y=urn:p", "{text}");
        assert_eq!(first(&d.root()).lookup_namespace(Some("p")).as_deref(), Some("urn:p"));
    }
    // Only values that are defaults see the declaration.
    no(&s, "<a><c>p:z</c></a>", "cvc-datatype-valid");
    no(&s, "<a><b>p:z</b></a>", "cvc-datatype-valid");
    no(&s, "<a q='p:z'/>", "cvc-attribute.3");
    // A prefix with another meaning cannot be declared again: another one is
    // used, which the document may have already.
    let d = ok(&s, "<a xmlns:p='urn:other'><b/></a>");
    assert_eq!(value(&d, "a/@q"), "ns0:x=urn:p");
    assert_eq!(value(&d, "a/@l"), "ns0:v=urn:p ns0:w=urn:p");
    assert_eq!(value(&d, "a/b"), "ns0:y=urn:p");
    assert_eq!(first(&d.root()).lookup_namespace(Some("p")).as_deref(), Some("urn:other"));
    assert_eq!(first(&d.root()).attribute(None, "l").unwrap().string_value(), "ns0:v ns0:w");
    let d = ok(&s, "<a q='a' l='' xmlns:ns0='urn:0' xmlns:o='urn:p'><b xmlns:p='urn:other'/></a>");
    assert_eq!(value(&d, "a/b"), "o:y=urn:p");
    let d = ok(&s, "<a xmlns:ns0='urn:0' xmlns:p='urn:other' l=''/>");
    assert_eq!(value(&d, "a/@q"), "ns1:x=urn:p");
    let d = ok(&s, "<?xml version='1.1'?><a xmlns:p='urn:p' q='p:a' l=''><b xmlns:p=''/></a>");
    assert_eq!(value(&d, "a/b"), "ns0:y=urn:p");
    assert_eq!(value(&ok(&s, "<a xmlns:p='urn:other' q='p:z' l=''/>"), "a/@q"), "p:z=urn:other");
    assert_eq!(value(&ok(&s, "<a><m/></a>"), "a/m"), "text");

    // Prefixes for names of attributes avoid those of values.
    let s = schema(
        "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' targetNamespace='urn:t' xmlns:t='urn:t' xmlns:p='urn:p'>
           <xs:attribute name='g' type='xs:QName' default='p:x'/>
           <xs:element name='a'><xs:complexType><xs:attribute ref='t:g'/></xs:complexType></xs:element>
         </xs:schema>",
    );
    for text in ["<a xmlns='urn:t'/>", "<ns0:a xmlns:ns0='urn:t'/>", "<p:a xmlns:p='urn:t'/>"] {
        let d = ok(&s, text);
        let g = first(&d.root()).attribute(Some("urn:t"), "g").unwrap();
        assert!(g.name().unwrap().prefix().is_some());
        assert!(matches!(g.typed_value().unwrap()[0].plain(), AtomicValue::QName(q) if q.namespace() == Some("urn:p")));
    }
}

#[test]
fn default_qnames_in_other_namespaces() {
    let t = |body: &str| {
        schema(&format!(
            "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' xmlns='urn:d' xmlns:p='urn:p'>
               <xs:notation name='n' public='n'/>
               <xs:simpleType name='any'><xs:union memberTypes='xs:int xs:QName xs:string'/></xs:simpleType>{body}</xs:schema>"
        ))
    };
    let names = |node: &Node| {
        let values = node.typed_value().unwrap();
        let name = |v: &AtomicValue| match v.plain() {
            AtomicValue::QName(q) => format!("{{{}}}{}", q.namespace().unwrap_or(""), q.local_name()),
            v => v.string_value(),
        };
        values.iter().map(name).collect::<Vec<_>>().join(" ")
    };
    let fails = |s: &Schema, text: &str| {
        let e = s.assess(&doc(text), &ValidationOptions::default()).unwrap_err();
        assert!(e.to_string().contains("NMLT0002"), "{e}");
    };
    // Without a prefix, the name is in the default namespace of the schema.
    let s = t("<xs:element name='a' type='xs:QName' default='x'/>");
    for text in ["<a/>", "<a xmlns:ns0='urn:0'/>", "<a xmlns:q='urn:d'/>"] {
        assert_eq!(names(&first(&ok(&s, text).root())), "{urn:d}x", "{text}");
    }
    // Only the names among the items change.
    let s = t("<xs:element name='a' default='1 p:x 2 y p:'><xs:simpleType><xs:list>
                 <xs:simpleType><xs:union memberTypes='xs:int xs:QName xs:string'/></xs:simpleType>
               </xs:list></xs:simpleType></xs:element>");
    let d = ok(&s, "<a xmlns:p='urn:other'/>");
    assert_eq!(names(&first(&d.root())), "1 {urn:p}x 2 {urn:d}y p:");
    assert_eq!(d.root().string_value(), "1 ns0:x 2 ns1:y p:");
    // A name without a namespace cannot be written where there is a default
    // one, nor can one where a pattern wants the prefix.
    let s = schema(
        "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' targetNamespace='urn:t'>
           <xs:element name='a' type='xs:QName' default='x'/></xs:schema>",
    );
    fails(&s, "<a xmlns='urn:t'/>");
    assert_eq!(names(&first(&ok(&s, "<t:a xmlns:t='urn:t'/>").root())), "{}x");
    let pattern =
        "<xs:simpleType><xs:restriction base='xs:QName'><xs:pattern value='p:.*'/></xs:restriction></xs:simpleType>";
    let s = t(&format!("<xs:element name='a' default='p:x'>{pattern}</xs:element>
        <xs:element name='b'><xs:complexType><xs:attribute name='c' default='p:x'>{pattern}</xs:attribute></xs:complexType></xs:element>"));
    assert_eq!(names(&first(&ok(&s, "<a/>").root())), "{urn:p}x");
    fails(&s, "<a xmlns:p='urn:other'/>");
    fails(&s, "<b xmlns:p='urn:other'/>");
    // The type given by xsi:type does not allow the value at all.
    let s = t("<xs:element name='a' type='xs:QName' default='p:x'/>
        <xs:simpleType name='q'><xs:restriction base='xs:QName'><xs:pattern value='q:.*'/></xs:restriction></xs:simpleType>");
    let instance = "xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xsi:type='q'";
    no(&s, &format!("<a {instance}/>"), "cvc-datatype-valid");
    no(&s, &format!("<a {instance} xmlns:p='urn:other'/>"), "cvc-datatype-valid");
}

/// A nilled element has no value, but a field must not select it together with another one.
#[test]
fn fields_that_select_nilled_elements() {
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence><xs:element name='i' maxOccurs='9'><xs:complexType><xs:sequence>
           <xs:element name='a' type='xs:int' nillable='true' maxOccurs='3'/></xs:sequence></xs:complexType></xs:element>
         </xs:sequence></xs:complexType>
         <xs:unique name='u'><xs:selector xpath='i'/><xs:field xpath='a'/></xs:unique></xs:element>",
    );
    let nil = "<a xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xsi:nil='true'/>";
    for (content, is_valid) in [
        (format!("{nil}<a>1</a>"), false),
        (format!("<a>1</a>{nil}"), false),
        (format!("{nil}{nil}"), false),
        (nil.to_owned(), true),
        ("<a>1</a>".to_owned(), true),
    ] {
        let document = format!("<r><i>{content}</i></r>");
        if is_valid {
            ok(&s, &document);
        } else {
            no(&s, &document, "cvc-identity-constraint.3");
        }
    }
}

/// §3.3.4.3, clause 5.1: the value of an empty element comes from the declaration and has only to be valid.
#[test]
fn values_of_declarations_for_other_types() {
    let xsi = "xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xmlns:xs='http://www.w3.org/2001/XMLSchema'";
    let s = schema("<xs:element name='e' fixed='1'/>");
    ok(&s, &format!("<e {xsi} xsi:type='xs:int'/>"));
    ok(&s, &format!("<e {xsi} xsi:type='xs:string'>1</e>"));
    no(&s, &format!("<e {xsi} xsi:type='xs:int'>2</e>"), "cvc-elt.5.2.2");
    no(&s, &format!("<e {xsi} xsi:type='xs:date'/>"), "cvc-");

    for constraint in ["default", "fixed"] {
        let s = schema(&format!(
            "<xs:element name='e' type='M' {constraint}='abc'/>
             <xs:complexType name='M' mixed='true'><xs:sequence><xs:element name='x' minOccurs='0'/></xs:sequence></xs:complexType>
             <xs:complexType name='E'><xs:complexContent><xs:restriction base='M'/></xs:complexContent></xs:complexType>"
        ));
        no(&s, &format!("<e {xsi} xsi:type='E'/>"), "cvc-elt.5.1.1");
        assert_eq!(ok(&s, "<e/>").root().string_value(), "abc");
    }
}

#[test]
fn schema_locations_can_be_empty() {
    let s = schema("<xs:element name='e'/>");
    for value in ["", "  ", "urn:a a.xsd"] {
        ok(&s, &format!("<e xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xsi:schemaLocation='{value}'/>"));
    }
}

/// Two types with `all` groups of 20 elements, the second a restriction of the first.
fn large_groups(base: &str, own: &str) -> String {
    let group = |special: &str| {
        let others: String =
            (1..20).map(|i| format!("<xs:element name='e{i}' type='xs:string' minOccurs='0'/>")).collect();
        format!("<xs:all>{special}{others}</xs:all>")
    };
    format!(
        "<xs:element name='h' type='xs:string' abstract='true'/><xs:element name='h1' substitutionGroup='h' type='xs:token'/>
         <xs:element name='h2' substitutionGroup='h' type='xs:token'/>
         <xs:complexType name='b'>{}</xs:complexType>
         <xs:complexType name='o'><xs:complexContent><xs:restriction base='b'>{}</xs:restriction></xs:complexContent></xs:complexType>
         <xs:element name='r' type='o'/>",
        group(base),
        group(own)
    )
}

#[test]
fn restrictions_of_large_all_groups() {
    let element = |name: &str, ty: &str, min: u32, max: &str| {
        format!("<xs:element name='{name}' type='xs:{ty}' minOccurs='{min}' maxOccurs='{max}'/>")
    };
    let head = |min: u32, max: u32| format!("<xs:element ref='h' minOccurs='{min}' maxOccurs='{max}'/>");
    let any = "<xs:any namespace='urn:x' minOccurs='0'/>";
    for (base, own, content) in [
        (element("x", "string", 0, "3"), element("x", "token", 1, "2"), "<e1/><x/>"),
        (element("x", "string", 0, "unbounded"), element("x", "string", 0, "unbounded"), "<e1/>"),
        (element("x", "string", 0, "1"), String::new(), "<e1/>"),
        (head(1, 3), head(2, 2), "<h1/><e1/><h2/>"),
        (
            head(1, 3),
            "<xs:element ref='h1'/><xs:element ref='h2' minOccurs='0' maxOccurs='2'/>".to_owned(),
            "<h1/><e1/>",
        ),
        (format!("{}{any}", element("x", "string", 0, "3")), element("x", "string", 0, "1"), "<e1/>"),
    ] {
        ok(&schema(&large_groups(&base, &own)), &format!("<r>{content}</r>"));
    }
    for (base, own) in [
        (element("x", "string", 0, "2"), element("x", "string", 0, "3")),
        (element("x", "string", 0, "2"), element("x", "string", 0, "unbounded")),
        (element("x", "string", 1, "1"), element("x", "string", 0, "1")),
        (element("x", "string", 1, "1"), String::new()),
        (String::new(), element("x", "string", 0, "1")),
        (head(1, 2), "<xs:element ref='h1'/><xs:element ref='h2' minOccurs='0' maxOccurs='2'/>".to_owned()),
        (head(1, 3), "<xs:element ref='h1' minOccurs='0'/><xs:element ref='h2' minOccurs='0'/>".to_owned()),
    ] {
        bad(&large_groups(&base, &own), "cos-content-act-restrict");
    }
    // The declarations are compared as well.
    let own = element("x", "string", 0, "1").replace("name=", "nillable='true' name=");
    bad(&large_groups(&element("x", "string", 0, "1"), &own), "cos-content-act-restrict");
    let own = element("x", "string", 0, "1");
    bad(&large_groups(&element("x", "token", 0, "1"), &own), "derivation-ok-restriction.4");
}

#[test]
fn places_in_schemas_with_conditions() {
    // Conditions are resolved in a copy, which has to know where its parts are from.
    let text = common::wrap("\n<xs:element name='a' vc:minVersion='1.0'/>\n\n<xs:element name='b' type='none'/>");
    let options = ParseOptions::default().line_numbers(true);
    let error = |text: &str| {
        let document = parse_str(text, &options).unwrap();
        Schema::builder().schema(&document).build().err().unwrap()
    };
    let (found, other) = (error(&text), error(&text.replace(" vc:minVersion='1.0'", "")));
    assert_eq!(format!("{found:?}"), format!("{other:?}"));
}
