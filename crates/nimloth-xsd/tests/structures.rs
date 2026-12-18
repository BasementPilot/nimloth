//! Element and attribute declarations, complex types, derivation,
//! wildcards (XSD 1.1 Part 1).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{assess, bad, doc, lax, no, ok, schema, wrap, wrap_t};
use nimloth_xdm::Node;
use nimloth_xsd::{Schema, ValidationOptions};

fn first(node: &Node) -> Node {
    node.children().next().unwrap()
}

#[test]
fn sequences_choices_and_occurrences() {
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence>
           <xs:element name='a' type='xs:int' minOccurs='2' maxOccurs='3'/>
           <xs:choice minOccurs='0' maxOccurs='unbounded'><xs:element name='b'/><xs:element name='c'/></xs:choice>
           <xs:element name='d' minOccurs='0'/>
         </xs:sequence></xs:complexType></xs:element>",
    );
    ok(&s, "<r><a>1</a><a>2</a></r>");
    ok(&s, "<r><a>1</a><a>2</a><a>3</a><c/><b/><b/><d/></r>");
    no(&s, "<r><a>1</a></r>", "cvc-complex-type.2.4");
    no(&s, "<r><a>1</a><a>1</a><a>1</a><a>1</a></r>", "cvc-complex-type.2.4");
    no(&s, "<r><a>1</a><a>1</a><d/><b/></r>", "cvc-complex-type.2.4");
    no(&s, "<r>x<a>1</a><a>1</a></r>", "cvc-complex-type.2.3");
    no(&s, "<r><a>1</a><a>x</a></r>", "cvc-datatype-valid");
    no(&s, "<q/>", "cvc-elt.1");
    let v = assess(&s, "<r><a>x</a><a>y</a><z/></r>");
    assert_eq!(v.violations().len(), 3);
    assert_eq!(v.violations()[1].path, "/r/a[2]");
    let e = v.into_document().unwrap_err();
    assert!(e.message().contains("and 2 more"), "{e}");
}

#[test]
fn nested_counters() {
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence minOccurs='2' maxOccurs='2'>
           <xs:element name='a' minOccurs='2' maxOccurs='3'/><xs:element name='b'/>
         </xs:sequence></xs:complexType></xs:element>",
    );
    ok(&s, "<r><a/><a/><b/><a/><a/><a/><b/></r>");
    no(&s, "<r><a/><a/><b/><a/><b/></r>", "cvc-complex-type.2.4");
    no(&s, "<r><a/><a/><b/></r>", "cvc-complex-type.2.4");
    let many = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence>
           <xs:element name='a' minOccurs='5000' maxOccurs='1000000'/></xs:sequence></xs:complexType></xs:element>",
    );
    ok(&many, &format!("<r>{}</r>", "<a/>".repeat(5000)));
    no(&many, &format!("<r>{}</r>", "<a/>".repeat(4999)), "cvc-complex-type.2.4");
}

#[test]
fn empty_iterations() {
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence minOccurs='3' maxOccurs='5'>
           <xs:element name='a' minOccurs='0'/></xs:sequence></xs:complexType></xs:element>",
    );
    ok(&s, "<r/>");
    ok(&s, "<r><a/></r>");
    ok(&s, "<r><a/><a/><a/><a/><a/></r>");
    no(&s, "<r><a/><a/><a/><a/><a/><a/></r>", "cvc-complex-type.2.4");
    let choice = schema("<xs:element name='r'><xs:complexType><xs:choice/></xs:complexType></xs:element>");
    no(&choice, "<r/>", "cvc-complex-type.2.4");
}

#[test]
fn all_groups() {
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:all>
           <xs:element name='a'/><xs:element name='b' minOccurs='0' maxOccurs='2'/>
           <xs:any namespace='urn:x' processContents='skip' minOccurs='0'/>
         </xs:all></xs:complexType></xs:element>",
    );
    ok(&s, "<r><b/><a/><b/></r>");
    ok(&s, "<r><x xmlns='urn:x'/><a/></r>");
    no(&s, "<r><b/></r>", "cvc-complex-type.2.4");
    no(&s, "<r><a/><a/></r>", "cvc-complex-type.2.4");
    no(&s, "<r><a/><b/><b/><b/></r>", "cvc-complex-type.2.4");
    bad(
        "<xs:group name='g'><xs:all><xs:element name='a'/></xs:all></xs:group>
         <xs:complexType name='t'><xs:sequence><xs:group ref='g'/></xs:sequence></xs:complexType>",
        "cos-all-limited.1.2",
    );
    bad(
        "<xs:group name='g'><xs:all><xs:element name='a'/></xs:all></xs:group>
         <xs:complexType name='t'><xs:group ref='g' maxOccurs='2'/></xs:complexType>",
        "cos-all-limited.1.2",
    );
}

#[test]
fn all_groups_extend_and_nest() {
    let s = schema(
        "<xs:group name='g'><xs:all><xs:element name='g1'/></xs:all></xs:group>
         <xs:complexType name='b'><xs:all><xs:element name='a'/><xs:group ref='g'/></xs:all></xs:complexType>
         <xs:element name='r'><xs:complexType><xs:complexContent><xs:extension base='b'>
           <xs:all><xs:element name='c'/></xs:all></xs:extension></xs:complexContent></xs:complexType></xs:element>",
    );
    ok(&s, "<r><c/><g1/><a/></r>");
    no(&s, "<r><c/><a/></r>", "cvc-complex-type.2.4");
    bad(
        "<xs:complexType name='b'><xs:all><xs:element name='a'/></xs:all></xs:complexType>
         <xs:complexType name='c'><xs:complexContent><xs:extension base='b'><xs:sequence><xs:element name='x'/></xs:sequence>
         </xs:extension></xs:complexContent></xs:complexType>",
        "cos-all-limited.1.2",
    );
}

#[test]
fn unique_particle_attribution() {
    let model = |m: &str| format!("<xs:complexType name='t'>{m}</xs:complexType>");
    bad(
        &model("<xs:sequence><xs:element name='a' minOccurs='0'/><xs:element name='a'/></xs:sequence>"),
        "cos-nonambig",
    );
    bad(
        &model(
            "<xs:choice><xs:sequence><xs:element name='a'/><xs:element name='b'/></xs:sequence><xs:element name='a'/></xs:choice>",
        ),
        "cos-nonambig",
    );
    bad(
        &model(
            "<xs:sequence><xs:element name='a' type='xs:int' minOccurs='1' maxOccurs='3'/><xs:element name='a' type='xs:int'/></xs:sequence>",
        ),
        "cos-nonambig",
    );
    bad(&model("<xs:sequence><xs:any minOccurs='0'/><xs:any/></xs:sequence>"), "cos-nonambig");
    // Fixed counts are unambiguous, and elements take precedence over wildcards.
    schema(&model(
        "<xs:sequence><xs:element name='a' type='xs:int' minOccurs='3' maxOccurs='3'/><xs:element name='a' type='xs:int'/></xs:sequence>",
    ));
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence><xs:any processContents='skip' minOccurs='0' maxOccurs='unbounded'/>
           <xs:element name='a' type='xs:int' minOccurs='0'/></xs:sequence></xs:complexType></xs:element>",
    );
    no(&s, "<r><b/><a>x</a></r>", "cvc-datatype-valid");
    no(&s, "<r><a>1</a><b/></r>", "cvc-complex-type.2.4");
}

#[test]
fn consistent_declarations() {
    bad(
        "<xs:complexType name='t'><xs:sequence><xs:element name='a' type='xs:int'/><xs:element name='b'/>
         <xs:element name='a' type='xs:string'/></xs:sequence></xs:complexType>",
        "cos-element-consistent",
    );
    schema(
        "<xs:complexType name='t'><xs:sequence><xs:element name='a' type='xs:int'/><xs:element name='b'/>
         <xs:element name='a' type='xs:int'/></xs:sequence></xs:complexType>",
    );
}

#[test]
fn attributes() {
    let s = schema(
        "<xs:element name='r'><xs:complexType>
           <xs:attribute name='req' type='xs:int' use='required'/>
           <xs:attribute name='def' type='xs:token' default=' a  b '/>
           <xs:attribute name='fix' type='xs:decimal' fixed='1.0'/>
         </xs:complexType></xs:element>",
    );
    let d = ok(&s, "<r req=' 7 '/>");
    let r = first(&d.root());
    assert_eq!(r.attribute(None, "req").unwrap().string_value(), "7");
    assert_eq!(r.attribute(None, "def").unwrap().string_value(), "a b");
    assert_eq!(r.attribute(None, "fix").unwrap().string_value(), "1.0");
    assert_eq!(r.attribute(None, "req").unwrap().typed_value().unwrap()[0].type_name(), "xs:int");
    ok(&s, "<r req='1' fix='1'/>");
    no(&s, "<r/>", "cvc-complex-type.4");
    no(&s, "<r req='1' fix='2'/>", "cvc-au");
    no(&s, "<r req='1' x='2'/>", "cvc-complex-type.3.2.2");
    no(&s, "<r req='x'/>", "cvc-attribute.3");
    no(&s, "<r req='1'> </r>", "cvc-complex-type.2.1");
    bad("<xs:attribute name='a' default='1' fixed='1'/>", "src-attribute.1");
    bad("<xs:attribute name='a' type='xs:int' default='x'/>", "a-props-correct.2");
    bad("<xs:attribute name='xmlns'/>", "no-xmlns");
    bad(
        "<xs:complexType name='t'><xs:attribute name='a' use='required' default='1'/></xs:complexType>",
        "src-attribute.2",
    );
    bad(
        "<xs:complexType name='t'><xs:attribute name='a'/><xs:attribute name='a'/></xs:complexType>",
        "ct-props-correct.4",
    );
    bad(
        "<xs:attribute name='a' fixed='1'/><xs:complexType name='t'><xs:attribute ref='a' default='1'/></xs:complexType>",
        "au-props-correct.3",
    );
}

#[test]
fn attribute_groups_may_be_circular() {
    let s = schema(
        "<xs:attributeGroup name='g'><xs:attribute name='a'/><xs:attributeGroup ref='h'/></xs:attributeGroup>
         <xs:attributeGroup name='h'><xs:attribute name='b'/><xs:attributeGroup ref='g'/></xs:attributeGroup>
         <xs:element name='r'><xs:complexType><xs:attributeGroup ref='g'/><xs:attributeGroup ref='h'/></xs:complexType></xs:element>",
    );
    ok(&s, "<r a='1' b='2'/>");
    no(&s, "<r c='1'/>", "cvc-complex-type.3.2.2");
}

#[test]
fn attribute_wildcards() {
    let s = schema(&wrap_t(
        "<xs:attribute name='known' type='xs:int'/>
         <xs:element name='lax'><xs:complexType><xs:anyAttribute processContents='lax'/></xs:complexType></xs:element>
         <xs:element name='strict'><xs:complexType><xs:anyAttribute namespace='##targetNamespace'/></xs:complexType></xs:element>
         <xs:element name='not'><xs:complexType><xs:anyAttribute notNamespace='##local' notQName='t:known' processContents='lax'/></xs:complexType></xs:element>",
    ));
    ok(&s, "<t:lax xmlns:t='urn:t' a='b' t:known='5'/>");
    no(&s, "<t:lax xmlns:t='urn:t' t:known='x'/>", "cvc-attribute.3");
    no(&s, "<t:strict xmlns:t='urn:t' t:other='x'/>", "cvc-complex-type.3.2.2");
    no(&s, "<t:strict xmlns:t='urn:t' other='x'/>", "cvc-complex-type.3.2.2");
    no(&s, "<t:not xmlns:t='urn:t' a='x'/>", "cvc-complex-type.3.2.2");
    no(&s, "<t:not xmlns:t='urn:t' t:known='1'/>", "cvc-complex-type.3.2.2");
    ok(&s, "<t:not xmlns:t='urn:t' t:b='1'/>");
}

#[test]
fn element_wildcards() {
    let s = schema(&wrap_t(
        "<xs:element name='known' type='xs:int'/>
         <xs:element name='r'><xs:complexType><xs:sequence>
           <xs:any namespace='##targetNamespace'/><xs:any namespace='##other' processContents='lax' minOccurs='0'/>
           <xs:any namespace='##local' processContents='skip' minOccurs='0'/>
         </xs:sequence></xs:complexType></xs:element>
         <xs:element name='d'><xs:complexType><xs:sequence><xs:any notQName='##defined' processContents='lax'/></xs:sequence></xs:complexType></xs:element>",
    ));
    let t = |x: &str| format!("<t:r xmlns:t='urn:t'>{x}</t:r>");
    ok(&s, &t("<t:known>1</t:known><o xmlns='urn:o'><t:known>2</t:known></o><l><t:known>x</t:known></l>"));
    no(&s, &t("<t:known>x</t:known>"), "cvc-datatype-valid");
    no(&s, &t("<t:unknown/>"), "cvc-assess-elt.1");
    ok(
        &s,
        &t(
            "<t:unknown xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xsi:type='xs:int' xmlns:xs='http://www.w3.org/2001/XMLSchema'>4</t:unknown>",
        ),
    );
    no(&s, &t("<t:known>1</t:known><o xmlns='urn:o'><t:known>x</t:known></o>"), "cvc-datatype-valid");
    no(&s, "<t:d xmlns:t='urn:t'><t:known>1</t:known></t:d>", "cvc-complex-type.2.4");
    ok(&s, "<t:d xmlns:t='urn:t'><t:x>1</t:x></t:d>");
    bad(
        "<xs:complexType name='t'><xs:sequence><xs:any namespace='##any' notNamespace='a'/></xs:sequence></xs:complexType>",
        "src-wildcard",
    );
    bad(
        "<xs:complexType name='t'><xs:sequence><xs:any namespace='a' notQName='b'/></xs:sequence></xs:complexType>",
        "w-props-correct.4",
    );
}

#[test]
fn defined_siblings() {
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence><xs:element name='a' minOccurs='0'/><xs:element name='b' minOccurs='0'/>
           <xs:any notQName='##definedSibling' processContents='skip' minOccurs='0' maxOccurs='unbounded'/>
         </xs:sequence></xs:complexType></xs:element>",
    );
    ok(&s, "<r><a/><c/></r>");
    no(&s, "<r><c/><a/></r>", "cvc-complex-type.2.4");
}

#[test]
fn open_content() {
    let s = schema(
        "<xs:element name='i'><xs:complexType><xs:openContent><xs:any processContents='skip'/></xs:openContent>
           <xs:sequence><xs:element name='a'/><xs:element name='b'/></xs:sequence></xs:complexType></xs:element>
         <xs:element name='s'><xs:complexType><xs:openContent mode='suffix'><xs:any processContents='skip'/></xs:openContent>
           <xs:sequence><xs:element name='a'/><xs:element name='b' minOccurs='0'/></xs:sequence></xs:complexType></xs:element>",
    );
    ok(&s, "<i><x/><a/><x/><b/><x/></i>");
    no(&s, "<i><x/><b/></i>", "cvc-complex-type.2.4");
    ok(&s, "<s><a/><b/><x/><a/></s>");
    ok(&s, "<s><a/><x/><b/></s>");
    no(&s, "<s><x/><a/></s>", "cvc-complex-type.2.4");
    bad("<xs:complexType name='t'><xs:openContent/></xs:complexType>", "src-ct.3");
    bad("<xs:complexType name='t'><xs:openContent mode='none'><xs:any/></xs:openContent></xs:complexType>", "src-ct.4");
    let d = schema(
        "<xs:defaultOpenContent><xs:any processContents='skip'/></xs:defaultOpenContent>
         <xs:element name='r'><xs:complexType><xs:sequence><xs:element name='a'/></xs:sequence></xs:complexType></xs:element>
         <xs:element name='e'><xs:complexType/></xs:element>
         <xs:element name='n'><xs:complexType><xs:openContent mode='none'/><xs:sequence><xs:element name='a'/></xs:sequence></xs:complexType></xs:element>",
    );
    ok(&d, "<r><x/><a/></r>");
    no(&d, "<e><x/></e>", "cvc-complex-type.2.1");
    no(&d, "<n><x/><a/></n>", "cvc-complex-type.2.4");
}

#[test]
fn nil_default_and_fixed_elements() {
    let x = "xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance'";
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence>
           <xs:element name='n' type='xs:int' nillable='true' minOccurs='0'/>
           <xs:element name='d' type='xs:int' default='5' minOccurs='0'/>
           <xs:element name='f' type='xs:decimal' fixed='1.0' minOccurs='0'/>
           <xs:element name='m' fixed='hi' minOccurs='0'><xs:complexType mixed='true'><xs:sequence><xs:element name='q' minOccurs='0'/></xs:sequence></xs:complexType></xs:element>
         </xs:sequence></xs:complexType></xs:element>",
    );
    let d = ok(&s, &format!("<r {x}><n xsi:nil='true'/><d/><f/></r>"));
    let r = first(&d.root());
    let c: Vec<Node> = r.children().collect();
    assert!(c[0].is_nilled() && c[0].typed_value().unwrap().is_empty());
    assert_eq!(c[1].string_value(), "5");
    assert_eq!(c[2].string_value(), "1.0");
    ok(&s, "<r><f>1</f></r>");
    ok(&s, "<r><m>hi</m></r>");
    no(&s, "<r><m>ho</m></r>", "cvc-elt.5.2.2");
    no(&s, "<r><m>hi<q/></m></r>", "cvc-elt.5.2.2");
    no(&s, "<r><f>2</f></r>", "cvc-elt.5.2.2");
    no(&s, "<r><n/></r>", "cvc-datatype-valid");
    no(&s, &format!("<r {x}><n xsi:nil='true'>1</n></r>"), "cvc-elt.3.2.1");
    no(&s, &format!("<r {x}><d xsi:nil='true'/></r>"), "cvc-elt.3.1");
    no(&s, &format!("<r {x}><n xsi:nil='maybe'/></r>"), "cvc-attribute.3");
    bad(
        "<xs:element name='a' default='1'><xs:complexType><xs:sequence><xs:element name='b'/></xs:sequence></xs:complexType></xs:element>",
        "cos-valid-default",
    );
    bad("<xs:element name='a' type='xs:int' default='x'/>", "e-props-correct.2");
}

const TYPES: &str = "<xs:complexType name='base'><xs:sequence><xs:element name='a' type='xs:integer'/><xs:element name='b' minOccurs='0'/></xs:sequence><xs:attribute name='x'/></xs:complexType>
  <xs:complexType name='ext'><xs:complexContent><xs:extension base='base'><xs:sequence><xs:element name='c'/></xs:sequence><xs:attribute name='y'/></xs:extension></xs:complexContent></xs:complexType>
  <xs:complexType name='res'><xs:complexContent><xs:restriction base='base'><xs:sequence><xs:element name='a' type='xs:int'/></xs:sequence><xs:attribute name='x' use='required'/></xs:restriction></xs:complexContent></xs:complexType>
  <xs:complexType name='abs' abstract='true'/>
  <xs:element name='r' type='base'/><xs:element name='be' type='base' block='extension'/><xs:element name='br' type='base' block='#all'/><xs:element name='ab' type='abs'/>";

#[test]
fn derived_types_and_xsi_type() {
    let s = schema(TYPES);
    let r = |name: &str, ty: &str, rest: &str| {
        format!("<{name} xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xsi:type='{ty}'{rest}</{name}>")
    };
    let d = ok(&s, &r("r", "ext", " y='1'><a>1</a><b/><c/>"));
    assert_eq!(first(&d.root()).type_annotation().unwrap().name.as_ref().unwrap().local_name(), "ext");
    ok(&s, &r("r", "res", " x='1'><a>1</a>"));
    no(&s, &r("r", "res", "><a>1</a>"), "cvc-complex-type.4");
    no(&s, &r("be", "ext", "><a>1</a><c/>"), "cvc-elt.4.3");
    ok(&s, &r("be", "res", " x='1'><a>1</a>"));
    no(&s, &r("br", "res", " x='1'><a>1</a>"), "cvc-elt.4.3");
    no(&s, &r("r", "nope", "><a>1</a>"), "cvc-elt.4.2");
    no(&s, &r("r", "p:nope", "><a>1</a>"), "cvc-elt.4.1");
    no(&s, "<ab/>", "cvc-type.2");
}

#[test]
fn invalid_restrictions() {
    let derived = |content: &str| {
        format!(
            "{TYPES}<xs:complexType name='z'><xs:complexContent><xs:restriction base='base'>{content}</xs:restriction></xs:complexContent></xs:complexType>"
        )
    };
    schema(&derived("<xs:sequence><xs:element name='a' type='xs:int'/></xs:sequence>"));
    schema(&derived(
        "<xs:sequence><xs:element name='a' type='xs:integer'/><xs:element name='b'/></xs:sequence><xs:attribute name='x' use='prohibited'/>",
    ));
    bad(&derived("<xs:sequence><xs:element name='b'/></xs:sequence>"), "cos-content-act-restrict");
    bad(
        &derived("<xs:sequence><xs:element name='a' type='xs:integer'/><xs:element name='z'/></xs:sequence>"),
        "cos-content-act-restrict",
    );
    bad(&derived("<xs:sequence><xs:element name='a' type='xs:string'/></xs:sequence>"), "derivation-ok-restriction.4");
    bad(
        &derived("<xs:sequence><xs:element name='a' type='xs:integer' nillable='true'/></xs:sequence>"),
        "cos-content-act-restrict",
    );
    bad(
        &derived("<xs:sequence><xs:element name='a' type='xs:integer' maxOccurs='2'/></xs:sequence>"),
        "cos-content-act-restrict",
    );
    bad(&derived("<xs:sequence/>"), "derivation-ok-restriction.2");
    bad(
        &derived("<xs:sequence><xs:element name='a' type='xs:integer'/></xs:sequence><xs:attribute name='n'/>"),
        "derivation-ok-restriction.3",
    );
    bad(
        &derived("<xs:sequence><xs:element name='a' type='xs:integer'/></xs:sequence><xs:anyAttribute/>"),
        "derivation-ok-restriction.3",
    );
}

/// XSD 1.0 permits restrictions that declare what the base type allows only
/// through a strict wildcard. The host can accept them.
/// Every step counts: with fewer than needed, the result is the limit.
#[test]
fn steps_of_ambiguous_models() {
    let any = "<xs:any namespace='##targetNamespace' processContents='lax' minOccurs='0'/>";
    for particles in [format!("<xs:element name='a' minOccurs='0'/>{any}{any}"), format!("<xs:element name='a'/>{any}")]
    {
        let text = format!(
            "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:element name='r'><xs:complexType><xs:sequence>{particles}</xs:sequence></xs:complexType></xs:element></xs:schema>"
        );
        let document = nimloth_xml::parse_str(&text, &nimloth_xml::ParseOptions::default()).unwrap();
        let build = |steps: u64| {
            let budget = nimloth_xdm::WorkBudget::new(steps);
            let result = Schema::builder().schema(&document).build_within(&budget).map(drop);
            (result.map_err(|e| (e.category(), e.to_string())), budget.spent())
        };
        let (expected, needed) = build(u64::MAX);
        assert_eq!(build(needed).0, expected);
        for steps in 0..needed {
            let (result, _) = build(steps);
            let limited = result.as_ref().is_err_and(|(c, _)| *c == nimloth_xdm::ErrorCategory::Limit);
            assert!(limited, "{steps} of {needed} steps: {result:?}");
        }
    }
}

#[test]
fn undeclared_restrictions() {
    let build = |body: &str, allow| Schema::builder().schema(&doc(&wrap(body))).allow_undeclared(allow).build();
    let derived = |base: &str, own: &str| {
        format!(
            "<xs:complexType name='b'>{base}</xs:complexType>
             <xs:complexType name='c'><xs:complexContent><xs:restriction base='b'>{own}</xs:restriction></xs:complexContent></xs:complexType>
             <xs:element name='r' type='c'/>"
        )
    };
    let any = "<xs:sequence><xs:any processContents='strict'/></xs:sequence>";
    let element = "<xs:sequence><xs:element name='e' type='xs:int'/></xs:sequence>";
    let attribute = "<xs:attribute name='a' type='xs:int'/>";
    for (base, own, rule) in
        [(any, element, "cos-content-act-restrict"), ("<xs:anyAttribute/>", attribute, "derivation-ok-restriction.3")]
    {
        let body = derived(base, own);
        bad(&body, rule);
        let schema = build(&body, true).unwrap();
        assert_eq!(schema.warnings().len(), 1);
        assert!(schema.warnings()[0].message().starts_with(rule));
    }
    let both = build(&derived(&format!("{any}<xs:anyAttribute/>"), &format!("{element}{attribute}")), true).unwrap();
    assert_eq!(both.warnings().len(), 1);
    ok(&both, "<r a='1'><e>2</e></r>");
    no(&both, "<r a='1'><e>x</e></r>", "cvc-datatype-valid");
    // What XSD 1.1 permits gives no warning.
    let global = format!("{}<xs:element name='e' type='xs:int'/>", derived(any, element));
    assert!(build(&global, true).unwrap().warnings().is_empty());
    assert!(build(&global, false).unwrap().warnings().is_empty());
    // Everything else stays an error, and is the one that is named.
    for (base, own, rule) in [
        (any, "<xs:sequence><xs:any processContents='lax'/></xs:sequence>", "cos-content-act-restrict"),
        (any, "<xs:sequence><xs:element name='e' minOccurs='0'/></xs:sequence>", "cos-content-act-restrict"),
        ("<xs:anyAttribute/>", "<xs:anyAttribute processContents='skip'/>", "derivation-ok-restriction.3"),
        (
            "<xs:sequence><xs:any/></xs:sequence><xs:attribute name='x' use='required'/>",
            "<xs:sequence><xs:element name='e'/></xs:sequence><xs:attribute name='x' use='optional'/>",
            "derivation-ok-restriction.3",
        ),
    ] {
        let error = build(&derived(base, own), true).unwrap_err();
        assert!(error.message().starts_with(rule), "{error}");
    }
    // A global declaration with another type is no missing one.
    let other = format!("{}<xs:element name='e' type='xs:date'/>", derived(any, element));
    assert!(build(&other, true).unwrap_err().message().starts_with("cos-content-act-restrict"));
    // Limits stay errors.
    let document = doc(&wrap(&derived(any, element)));
    for steps in 0..2000 {
        let limited = Schema::builder().schema(&document).allow_undeclared(true).max_steps(steps).build();
        assert!(limited.map_or_else(|e| e.is("XPDY0130"), |s| s.warnings().len() == 1), "{steps}");
    }
}

#[test]
fn restriction_compares_languages() {
    // The structure differs completely, the language is a subset.
    schema(
        "<xs:complexType name='b'><xs:choice maxOccurs='unbounded'><xs:element name='a'/><xs:element name='b'/></xs:choice></xs:complexType>
         <xs:complexType name='c'><xs:complexContent><xs:restriction base='b'><xs:sequence><xs:element name='a'/>
           <xs:sequence minOccurs='2' maxOccurs='4'><xs:element name='b'/><xs:element name='a'/></xs:sequence></xs:sequence>
         </xs:restriction></xs:complexContent></xs:complexType>",
    );
    schema(
        "<xs:complexType name='b'><xs:sequence><xs:any processContents='lax' maxOccurs='10'/></xs:sequence></xs:complexType>
         <xs:complexType name='c'><xs:complexContent><xs:restriction base='b'><xs:sequence><xs:element name='a' maxOccurs='10'/></xs:sequence>
         </xs:restriction></xs:complexContent></xs:complexType>",
    );
    bad(
        "<xs:complexType name='b'><xs:sequence><xs:any processContents='lax' maxOccurs='10'/></xs:sequence></xs:complexType>
         <xs:complexType name='c'><xs:complexContent><xs:restriction base='b'><xs:sequence><xs:element name='a' maxOccurs='11'/></xs:sequence>
         </xs:restriction></xs:complexContent></xs:complexType>",
        "cos-content-act-restrict",
    );
    bad(
        "<xs:complexType name='b'><xs:sequence><xs:any processContents='strict'/></xs:sequence></xs:complexType>
         <xs:complexType name='c'><xs:complexContent><xs:restriction base='b'><xs:sequence><xs:any processContents='lax'/></xs:sequence>
         </xs:restriction></xs:complexContent></xs:complexType>",
        "cos-content-act-restrict",
    );
}

#[test]
fn final_and_circular_types() {
    bad(
        "<xs:complexType name='b' final='extension'/><xs:complexType name='c'><xs:complexContent><xs:extension base='b'/></xs:complexContent></xs:complexType>",
        "cos-ct-extends.1.1",
    );
    bad(
        "<xs:complexType name='b' final='#all'/><xs:complexType name='c'><xs:complexContent><xs:restriction base='b'/></xs:complexContent></xs:complexType>",
        "derivation-ok-restriction.1",
    );
    bad(
        "<xs:complexType name='b'><xs:complexContent><xs:extension base='c'/></xs:complexContent></xs:complexType>
         <xs:complexType name='c'><xs:complexContent><xs:extension base='b'/></xs:complexContent></xs:complexType>",
        "ct-props-correct.3",
    );
    bad("<xs:group name='g'><xs:sequence><xs:group ref='g'/></xs:sequence></xs:group>", "mg-props-correct.2");
    // Recursion through elements is fine.
    let s = schema(
        "<xs:group name='g'><xs:sequence><xs:element name='e' minOccurs='0'><xs:complexType><xs:group ref='g'/></xs:complexType></xs:element></xs:sequence></xs:group>
         <xs:element name='r'><xs:complexType><xs:group ref='g'/></xs:complexType></xs:element>",
    );
    ok(&s, "<r><e><e><e/></e></e></r>");
    no(&s, "<r><e><e><f/></e></e></r>", "cvc-complex-type.2.4");
}

#[test]
fn extensions_after_restrictions() {
    // cos-ct-extends.1.5: what a restriction removed can only come back as
    // a restriction of what it was.
    let types = |added: &str| {
        format!(
            "<xs:complexType name='a'><xs:sequence><xs:element name='x' type='xs:integer' minOccurs='0'/></xs:sequence><xs:attribute name='p' type='xs:integer'/></xs:complexType>
             <xs:complexType name='b'><xs:complexContent><xs:restriction base='a'><xs:sequence/><xs:attribute name='p' use='prohibited'/></xs:restriction></xs:complexContent></xs:complexType>
             <xs:complexType name='c'><xs:complexContent><xs:extension base='b'>{added}</xs:extension></xs:complexContent></xs:complexType>"
        )
    };
    schema(&types("<xs:sequence><xs:element name='y'/></xs:sequence><xs:attribute name='q'/>"));
    schema(&types(
        "<xs:sequence><xs:element name='x' type='xs:int'/></xs:sequence><xs:attribute name='p' type='xs:int'/>",
    ));
    bad(&types("<xs:sequence><xs:element name='x' type='xs:string'/></xs:sequence>"), "cos-ct-extends.1.6");
    bad(&types("<xs:attribute name='p' type='xs:string'/>"), "cos-ct-extends.1.5");
    // The same for properties of elements other than the type.
    let types = |removed: &str, restricted: &str, added: &str| {
        format!(
            "<xs:complexType name='a'>{removed}</xs:complexType>
             <xs:complexType name='b'><xs:complexContent><xs:restriction base='a'>{restricted}</xs:restriction></xs:complexContent></xs:complexType>
             <xs:complexType name='c'><xs:complexContent><xs:extension base='b'>{added}</xs:extension></xs:complexContent></xs:complexType>"
        )
    };
    let x = |group: &str, attributes: &str| {
        format!("<xs:{group}><xs:element name='x' type='xs:int' {attributes}/></xs:{group}>")
    };
    for group in ["sequence", "all"] {
        let empty = format!("<xs:{group}/>");
        let fixed = x(group, "minOccurs='0' fixed='1'");
        schema(&types(&fixed, &empty, &x(group, "fixed='1'")));
        schema(&types(&fixed, &empty, &x(group, "fixed='01' minOccurs='0'")));
        bad(&types(&fixed, &empty, &x(group, "fixed='2'")), "cos-ct-extends.1.5");
        bad(&types(&fixed, &empty, &x(group, "")), "cos-ct-extends.1.5");
        let plain = x(group, "minOccurs='0'");
        schema(&types(&plain, &empty, &x(group, "fixed='2'")));
        bad(&types(&plain, &empty, &x(group, "nillable='true'")), "cos-ct-extends.1.5");
        bad(
            &types(&plain, &empty, &format!("<xs:{group}><xs:any processContents='lax'/></xs:{group}>")),
            "cos-ct-extends.1.5",
        );
        schema(&types(&plain, &empty, &format!("<xs:{group}><xs:any namespace='urn:other'/></xs:{group}>")));
    }
    // After what is left of the base type, the element is a new one.
    let first =
        "<xs:sequence><xs:element name='x' type='xs:int' minOccurs='0' fixed='1'/><xs:element name='y'/></xs:sequence>";
    let rest = "<xs:sequence><xs:element name='y'/></xs:sequence>";
    schema(&types(first, rest, &x("sequence", "fixed='2'")));
    // A type that allows everything restricts nothing.
    let any = "<xs:sequence><xs:any minOccurs='0' processContents='lax'/></xs:sequence>";
    schema(&types(any, "<xs:sequence/>", &x("sequence", "fixed='2'")));

    // Wildcards in the first type.
    for group in ["sequence", "all"] {
        let particles = |inner: &str| format!("<xs:{group}>{inner}</xs:{group}>");
        let empty = particles("");
        let strict = particles("<xs:any namespace='urn:o' minOccurs='0'/>");
        // Where the wildcard was, there may be another one that is as strict,
        // or one for other namespaces, or a declaration.
        schema(&types(&strict, &empty, &particles("<xs:any namespace='urn:o'/>")));
        schema(&types(&strict, &empty, &particles("<xs:any namespace='urn:p' processContents='skip'/>")));
        schema(&types(&strict, &empty, &x(group, "")));
        for mode in ["lax", "skip"] {
            let weaker = particles(&format!("<xs:any namespace='urn:o' processContents='{mode}'/>"));
            bad(&types(&strict, &empty, &weaker), "cos-ct-extends.1.5");
            // Names that the wildcard excludes are no exception.
            let without = strict.replace("minOccurs", "notQName='q:x' xmlns:q='urn:o' minOccurs");
            bad(&types(&without, &empty, &weaker), "cos-ct-extends.1.5");
        }
        // Elements beside the wildcard.
        let both = particles(
            "<xs:any namespace='urn:o' minOccurs='0'/><xs:element name='x' type='xs:int' fixed='1' minOccurs='0'/>",
        );
        schema(&types(&both, &empty, &x(group, "fixed='1'")));
        bad(&types(&both, &empty, &x(group, "fixed='2'")), "cos-ct-extends.1.5");
        // A declaration takes precedence over a strict wildcard, which has no
        // use for an element without a global declaration.
        let all = particles("<xs:any minOccurs='0'/>");
        schema(&types(&all, &empty, &x(group, "fixed='2'")));
        bad(&types(&all, &empty, &particles("<xs:any processContents='lax'/>")), "cos-ct-extends.1.5");
        // But not over a wildcard that needs the element.
        let needed = particles("<xs:any processContents='lax'/>");
        schema(&types(&needed, &x(group, ""), &particles("<xs:element name='y'/>")));
        // Open content.
        let open = |inner: &str| format!("<xs:openContent><xs:any namespace='urn:o'/></xs:openContent>{inner}");
        let fixed = x(group, "minOccurs='0' fixed='1'");
        schema(&types(&open(&fixed), &empty, &x(group, "fixed='1'")));
        schema(&types(&open(&fixed), &open(&empty), &open("<xs:sequence/>")));
        bad(&types(&open(&fixed), &empty, &x(group, "fixed='2'")), "cos-ct-extends.1.5");
    }
    // An element that follows what it preceded is new.
    let (a, b) = ("<xs:element name='a' type='xs:int' minOccurs='0'/>", "<xs:element name='b' minOccurs='0'/>");
    let (ab, b) = (format!("<xs:sequence>{a}{b}</xs:sequence>"), format!("<xs:sequence>{b}</xs:sequence>"));
    schema(&types(&ab, &b, &x("sequence", "").replace("'x'", "'a'")));
    bad(&types(&ab, &b, &x("sequence", "nillable='true'").replace("'x'", "'a'")), "cos-ct-extends.1.5");
}

#[test]
fn mixed_and_simple_content() {
    let s = schema(
        "<xs:complexType name='m' mixed='true'><xs:sequence><xs:element name='a' minOccurs='0'/></xs:sequence></xs:complexType>
         <xs:complexType name='me'><xs:complexContent mixed='true'><xs:extension base='m'><xs:attribute name='x'/></xs:extension></xs:complexContent></xs:complexType>
         <xs:complexType name='s'><xs:simpleContent><xs:extension base='xs:decimal'><xs:attribute name='u'/></xs:extension></xs:simpleContent></xs:complexType>
         <xs:complexType name='sr'><xs:simpleContent><xs:restriction base='s'><xs:maxInclusive value='10'/></xs:restriction></xs:simpleContent></xs:complexType>
         <xs:complexType name='ms'><xs:simpleContent><xs:restriction base='m'><xs:simpleType><xs:restriction base='xs:int'/></xs:simpleType></xs:restriction></xs:simpleContent></xs:complexType>
         <xs:element name='me' type='me'/><xs:element name='sr' type='sr'/><xs:element name='ms' type='ms'/>",
    );
    ok(&s, "<me x='1'>text<a/>more</me>");
    let d = ok(&s, "<sr u='kg'> 9.5<!--c--> </sr>");
    assert_eq!(first(&d.root()).string_value(), "9.5");
    no(&s, "<sr>11</sr>", "cvc-datatype-valid");
    no(&s, "<sr><a/></sr>", "cvc-complex-type.2.2");
    no(&s, "<ms>x</ms>", "cvc-datatype-valid");
    bad("<xs:complexType name='b'><xs:sequence><xs:element name='a'/></xs:sequence></xs:complexType>
         <xs:complexType name='c'><xs:complexContent mixed='true'><xs:extension base='b'/></xs:complexContent></xs:complexType>", "cos-ct-extends.1.4");
    bad(
        "<xs:complexType name='c'><xs:complexContent><xs:extension base='xs:int'/></xs:complexContent></xs:complexType>",
        "cos-ct-extends.2.1",
    );
    bad(
        "<xs:complexType name='c'><xs:simpleContent><xs:restriction base='xs:int'/></xs:simpleContent></xs:complexType>",
        "ct-props-correct.2",
    );
    bad(
        "<xs:complexType name='c' mixed='true'><xs:complexContent mixed='false'><xs:restriction base='xs:anyType'/></xs:complexContent></xs:complexType>",
        "src-ct.5",
    );
}

#[test]
fn substitution_groups() {
    let s = schema(
        "<xs:element name='head' type='xs:integer' abstract='true'/>
         <xs:element name='m1' type='xs:int' substitutionGroup='head'/>
         <xs:element name='m2' substitutionGroup='m1'/>
         <xs:element name='blocked' type='xs:integer' block='substitution'/>
         <xs:element name='m3' type='xs:int' substitutionGroup='blocked'/>
         <xs:element name='r'><xs:complexType><xs:choice><xs:element ref='head' maxOccurs='3'/><xs:element ref='blocked'/></xs:choice></xs:complexType></xs:element>",
    );
    ok(&s, "<r><m1>1</m1><m2>2</m2></r>");
    no(&s, "<r><head>1</head></r>", "cvc-elt.2");
    no(&s, "<r><m3>1</m3></r>", "cvc-complex-type.2.4");
    ok(&s, "<r><blocked>1</blocked></r>");
    let d = s.components().element_declaration(&nimloth_xdm::QName::local("head")).unwrap();
    assert_eq!(d.members.len(), 2);
    bad(
        "<xs:element name='h' type='xs:int'/><xs:element name='m' type='xs:string' substitutionGroup='h'/>",
        "e-props-correct.4",
    );
    bad(
        "<xs:element name='h' type='xs:integer' final='restriction'/><xs:element name='m' type='xs:int' substitutionGroup='h'/>",
        "e-props-correct.4",
    );
    bad(
        "<xs:element name='h' substitutionGroup='m'/><xs:element name='m' substitutionGroup='h'/>",
        "e-props-correct.5",
    );
}

#[test]
fn conditional_types() {
    let s = schema(
        "<xs:complexType name='any'><xs:simpleContent><xs:extension base='xs:string'><xs:attribute name='kind'/></xs:extension></xs:simpleContent></xs:complexType>
         <xs:complexType name='num'><xs:simpleContent><xs:restriction base='any'><xs:pattern value='[0-9]+'/></xs:restriction></xs:simpleContent></xs:complexType>
         <xs:element name='r'><xs:complexType><xs:sequence><xs:element name='v' type='any' maxOccurs='unbounded'>
           <xs:alternative test='@kind=\"num\"' type='num'/><xs:alternative test='@kind=\"bad\"' type='xs:error'/><xs:alternative type='any'/>
         </xs:element></xs:sequence><xs:attribute name='kind' inheritable='true'/></xs:complexType></xs:element>",
    );
    ok(&s, "<r><v kind='num'>12</v><v>x</v></r>");
    no(&s, "<r><v kind='num'>x</v></r>", "cvc-datatype-valid");
    no(&s, "<r><v kind='bad'>x</v></r>", "cvc-");
    no(&s, "<r kind='num'><v>x</v></r>", "cvc-datatype-valid");
    ok(&s, "<r kind='num'><v kind='text'>x</v></r>");
    bad(
        "<xs:element name='v' type='xs:int'><xs:alternative type='xs:int'/><xs:alternative test='1' type='xs:int'/></xs:element>",
        "src-element.5",
    );
    bad(
        "<xs:element name='v' type='xs:int'><xs:alternative test='1' type='xs:string'/></xs:element>",
        "e-props-correct.7",
    );
    bad("<xs:element name='v' type='xs:int'><xs:alternative test='$value' type='xs:int'/></xs:element>", "xpath-valid");
}

#[test]
fn assertions_on_types() {
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence><xs:element name='min' type='xs:int'/><xs:element name='max' type='xs:int'/></xs:sequence>
           <xs:attribute name='d' type='xs:int' default='3'/>
           <xs:assert test='min le max'/><xs:assert test='@d eq 3'/><xs:assert test='empty(..)'/></xs:complexType></xs:element>
         <xs:element name='s'><xs:complexType><xs:simpleContent><xs:extension base='xs:int'><xs:attribute name='m' type='xs:int'/><xs:assert test='$value mod @m = 0'/></xs:extension></xs:simpleContent></xs:complexType></xs:element>",
    );
    ok(&s, "<r><min>9</min><max>10</max></r>");
    no(&s, "<r><min>10</min><max>9</max></r>", "cvc-assertion");
    no(&s, "<r d='4'><min>1</min><max>9</max></r>", "cvc-assertion");
    ok(&s, "<s m='3'>9</s>");
    no(&s, "<s m='3'>10</s>", "cvc-assertion");
    // Dynamic errors make the assertion false.
    no(&s, "<s m='0'>10</s>", "cvc-assertion");
    bad("<xs:complexType name='t'><xs:assert test='1 +'/></xs:complexType>", "xpath-valid");
}

#[test]
fn identity_constraints() {
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence>
           <xs:element name='k' maxOccurs='unbounded'><xs:complexType><xs:attribute name='id' type='xs:decimal'/><xs:attribute name='o'/></xs:complexType></xs:element>
           <xs:element name='f' minOccurs='0' maxOccurs='unbounded'><xs:complexType><xs:attribute name='ref' type='xs:decimal'/></xs:complexType></xs:element>
         </xs:sequence></xs:complexType>
         <xs:key name='key'><xs:selector xpath='k'/><xs:field xpath='@id'/></xs:key>
         <xs:unique name='uni'><xs:selector xpath='.//k'/><xs:field xpath='@o'/></xs:unique>
         <xs:keyref name='kr' refer='key'><xs:selector xpath='f'/><xs:field xpath='@ref'/></xs:keyref>
         </xs:element>",
    );
    ok(&s, "<r><k id='1' o='a'/><k id='2'/><f ref='1.0'/><f/></r>");
    no(&s, "<r><k id='1'/><k id='1.0'/></r>", "cvc-identity-constraint.4");
    no(&s, "<r><k/></r>", "cvc-identity-constraint.4.2.1");
    no(&s, "<r><k id='1' o='a'/><k id='2' o='a'/></r>", "cvc-identity-constraint.4");
    no(&s, "<r><k id='1'/><f ref='3'/></r>", "cvc-identity-constraint.4.3");
    bad(
        "<xs:element name='a'><xs:key name='k'><xs:selector xpath='/b'/><xs:field xpath='.'/></xs:key></xs:element>",
        "c-selector-xpath",
    );
    bad(
        "<xs:element name='a'><xs:keyref name='k' refer='q'><xs:selector xpath='b'/><xs:field xpath='.'/></xs:keyref></xs:element>",
        "src-resolve",
    );
    bad(
        "<xs:element name='a'><xs:key name='k'><xs:selector xpath='b'/><xs:field xpath='.'/></xs:key><xs:keyref name='q' refer='k'><xs:selector xpath='b'/><xs:field xpath='.'/><xs:field xpath='@x'/></xs:keyref></xs:element>",
        "c-props-correct.2",
    );
    bad(
        "<xs:element name='a'><xs:key name='k'><xs:selector xpath='b'/><xs:field xpath='.'/></xs:key><xs:key name='k'><xs:selector xpath='b'/><xs:field xpath='.'/></xs:key></xs:element>",
        "sch-props-correct.2",
    );
}

/// Identity constraints and assertions in documents with other violations:
/// independent violations are listed, consequences are not.
#[test]
fn constraints_after_violations() {
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence>
           <xs:element name='k' maxOccurs='unbounded'><xs:complexType><xs:attribute name='id' type='xs:int'/><xs:attribute name='n' type='xs:int'/><xs:assert test='not(@n = 0)'/></xs:complexType></xs:element>
           <xs:element name='f' type='xs:int' minOccurs='0' maxOccurs='unbounded'/>
           <xs:element name='e' type='xs:IDREF' minOccurs='0'/>
         </xs:sequence><xs:assert test='count(k) lt 4'/></xs:complexType>
         <xs:key name='key'><xs:selector xpath='k'/><xs:field xpath='@id'/></xs:key>
         <xs:keyref name='kr' refer='key'><xs:selector xpath='f'/><xs:field xpath='.'/></xs:keyref>
         </xs:element>",
    );
    let rules = |text: &str| -> Vec<String> {
        let v = assess(&s, text);
        assert!(!v.is_valid());
        let found = v.violations().iter().map(|v| format!("{} {}", v.rule, v.path)).collect();
        assert!(v.into_document().is_err());
        found
    };
    let (attribute, content) = ("cvc-attribute.3", "cvc-datatype-valid");
    let (twice, dangling) = ("cvc-identity-constraint.4", "cvc-identity-constraint.4.3");
    // All of them at once.
    assert_eq!(
        rules("<r><k id='1'/><k id='1'/><k id='2' n='0'/><f>x</f><f>7</f></r>"),
        [
            format!("{content} /r/f[1]"),
            format!("{twice} /r/k[2]"),
            format!("{dangling} /r/f[2]"),
            "cvc-assertion /r/k[3]".to_owned()
        ]
    );
    // The key that is not valid could be the one referred to. It is not
    // missing, and the assertions of the elements around it say nothing.
    assert_eq!(
        rules("<r><k id='x' n='0'/><k id='1'/><k id='1'/><k id='3'/><f>7</f></r>"),
        [format!("{attribute} /r/k[1]"), format!("{twice} /r/k[3]")]
    );
    // An element that is not allowed, with and without a declaration.
    assert_eq!(rules("<r><k id='1'/><f>1</f><k id='2'/><f>3</f></r>"), ["cvc-complex-type.2.4 /r/k[2]"]);
    assert_eq!(rules("<r><k id='1'/><x/><f>3</f></r>"), ["cvc-complex-type.2.4 /r/x"]);
    // A reference to no ID does not change what the elements contain.
    assert_eq!(rules("<r><k id='1'/><f>3</f><e>a</e></r>"), ["cvc-id.1 /r/e".to_owned(), format!("{dangling} /r/f")]);
    // Content that is not looked at may have the keys.
    assert_eq!(rules("<r><k id='1'><k id='3'/></k><f>3</f></r>"), ["cvc-complex-type.2.1 /r/k"]);

    // With the maximum reached, nothing else is looked for.
    let options = ValidationOptions { max_violations: 1, ..ValidationOptions::default() };
    let v = s.assess(&doc("<r><k id='x'/><k id='1'/><k id='1'/></r>"), &options).unwrap();
    assert_eq!(v.violations().len(), 1);
}

#[test]
fn keys_of_descendants() {
    // Node tables travel up; equal keys in different children cancel out.
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence>
           <xs:element name='g' maxOccurs='unbounded'><xs:complexType><xs:sequence><xs:element name='k' type='xs:int' maxOccurs='unbounded'/></xs:sequence></xs:complexType>
             <xs:key name='key'><xs:selector xpath='k'/><xs:field xpath='.'/></xs:key></xs:element>
           <xs:element name='f' type='xs:int' minOccurs='0' maxOccurs='unbounded'/>
         </xs:sequence></xs:complexType>
         <xs:keyref name='kr' refer='key'><xs:selector xpath='f'/><xs:field xpath='.'/></xs:keyref></xs:element>",
    );
    ok(&s, "<r><g><k>1</k></g><g><k>2</k></g><f>1</f><f>2</f></r>");
    no(&s, "<r><g><k>1</k></g><g><k>1</k></g><f>1</f></r>", "cvc-identity-constraint.4.3");
    ok(&s, "<r><g><k>1</k></g><g><k>1</k></g></r>");
}

#[test]
fn ids() {
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence><xs:element name='e' maxOccurs='unbounded'><xs:complexType><xs:sequence><xs:element name='id' type='xs:ID' minOccurs='0'/></xs:sequence>
         <xs:attribute name='i' type='xs:ID'/><xs:attribute name='j' type='xs:ID'/><xs:attribute name='ref' type='xs:IDREFS'/></xs:complexType></xs:element></xs:sequence></xs:complexType></xs:element>",
    );
    let d = ok(&s, "<r><e i='a' ref='b c'/><e j='b'><id>c</id></e></r>");
    assert_eq!(d.element_with_id("c").unwrap().name().unwrap().local_name(), "e");
    assert_eq!(d.idref_attributes().len(), 1);
    ok(&s, "<r><e i='a' j='a'/></r>");
    no(&s, "<r><e i='a'/><e i='a'/></r>", "cvc-id.2");
    no(&s, "<r><e ref='x'/></r>", "cvc-id.1");
    let root = schema("<xs:element name='r' type='xs:ID'/>");
    no(&root, "<r>a</r>", "cvc-id.1");
}

#[test]
fn entities_and_notations() {
    let s = schema(
        "<xs:notation name='gif' public='image/gif'/>
         <xs:simpleType name='n'><xs:restriction base='xs:NOTATION'><xs:enumeration value='gif'/></xs:restriction></xs:simpleType>
         <xs:element name='r'><xs:complexType><xs:attribute name='e' type='xs:ENTITY'/><xs:attribute name='n' type='n'/></xs:complexType></xs:element>",
    );
    ok(&s, "<!DOCTYPE r [<!NOTATION gif SYSTEM 'gif'><!ENTITY pic SYSTEM 'p.gif' NDATA gif>]><r e='pic' n='gif'/>");
    no(&s, "<r e='pic'/>", "cvc-simple-type.3");
    no(&s, "<r n='png'/>", "cvc-attribute.3");
    bad("<xs:element name='a' type='xs:NOTATION'/>", "enumeration-required-notation");
    bad(
        "<xs:simpleType name='n'><xs:restriction base='xs:NOTATION'><xs:enumeration value='gif'/></xs:restriction></xs:simpleType>",
        "src-resolve",
    );
}

#[test]
fn type_annotations() {
    let s = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence><xs:element name='a' type='xs:int'/><xs:any processContents='skip' minOccurs='0'/></xs:sequence></xs:complexType></xs:element>",
    );
    let d = ok(&s, "<r>\n <a> 1 </a>\n <z q='1'><a>x</a></z>\n</r>");
    let r = first(&d.root());
    let c: Vec<Node> = r.children().collect();
    assert_eq!(c.len(), 2, "whitespace in element-only content is dropped");
    assert_eq!(c[0].type_annotation().unwrap().name.as_ref().unwrap().local_name(), "int");
    assert_eq!(c[1].type_annotation().unwrap().name.as_ref().unwrap().local_name(), "untyped");
    assert!(r.typed_value().unwrap_err().is("FOTY0012"));
    let v = lax(&s, "<other><r/></other>");
    assert_eq!(v.violations().len(), 1);
    assert!(lax(&s, "<other x='1'>text</other>").is_valid());
    assert!(!doc("<r/>").is_typed());
}

#[test]
fn deep_documents_do_not_overflow() {
    let s = schema(
        "<xs:element name='a'><xs:complexType><xs:sequence><xs:element ref='a' minOccurs='0'/></xs:sequence></xs:complexType></xs:element>",
    );
    let n = 900;
    ok(&s, &format!("{}{}", "<a>".repeat(n), "</a>".repeat(n)));
}
