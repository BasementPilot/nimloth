//! Mistakes that a search for them found. Each case failed before.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::{bad, no, ok, schema};

const XSI: &str = "xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xmlns:xs='http://www.w3.org/2001/XMLSchema'";

/// The member of a union is found with the text as it was written: `xs:string` keeps white space that `xs:integer` drops.
#[test]
fn members_of_unions_and_white_space() {
    let types = "<xs:simpleType name='M'><xs:restriction base='xs:string'><xs:pattern value='1'/></xs:restriction></xs:simpleType>\
        <xs:simpleType name='U'><xs:union memberTypes='M xs:integer'/></xs:simpleType>";
    let elements = schema(&format!(
        "{types}<xs:element name='r'><xs:complexType><xs:sequence><xs:element name='e' type='U' maxOccurs='9'/></xs:sequence></xs:complexType>\
         <xs:unique name='u'><xs:selector xpath='e'/><xs:field xpath='.'/></xs:unique></xs:element>"
    ));
    // An integer and a string, and two integers.
    ok(&elements, "<r><e> 1 </e><e>1</e></r>");
    no(&elements, "<r><e> 1 </e><e>01</e></r>", "cvc-identity-constraint");
    let typed = |text: &str| {
        let document = ok(&elements, text);
        let element = document.root().children().next().unwrap().children().next().unwrap();
        element.typed_value().unwrap().iter().map(|item| format!("{item:?}")).collect::<String>()
    };
    assert!(typed("<r><e> 1 </e></r>").contains("integer"), "{}", typed("<r><e> 1 </e></r>"));
    assert!(typed("<r><e>1</e></r>").starts_with("M("), "{}", typed("<r><e>1</e></r>"));
    // The same for attributes and default values.
    let attributes = schema(&format!(
        "{types}<xs:element name='r'><xs:complexType><xs:attribute name='a' type='U' default=' 1 '/><xs:assert test='data(@a) instance of xs:integer'/>\
         </xs:complexType></xs:element>"
    ));
    ok(&attributes, "<r/>");
    ok(&attributes, "<r a=' 1 '/>");
    no(&attributes, "<r a='1'/>", "cvc-assertion");
}

/// §3.16.6.3: a member is derived from its union by restriction, as far as `block` is concerned.
#[test]
fn members_of_unions_that_are_blocked() {
    let element = |attributes: &str| {
        schema(&format!(
            "<xs:simpleType name='U'><xs:union memberTypes='xs:integer xs:string'/></xs:simpleType><xs:element name='e' type='U' {attributes}/>"
        ))
    };
    let member = format!("<e {XSI} xsi:type='xs:integer'>1</e>");
    ok(&element(""), &member);
    ok(&element("block='extension'"), &member);
    no(&element("block='restriction'"), &member, "cvc-elt");
    no(&element("block='#all'"), &member, "cvc-elt");
    ok(
        &element("block='restriction'"),
        &format!("<e {XSI} xsi:type='xs:string'>1</e>").replace("xsi:type='xs:string'", ""),
    );
}

/// §4.3.7 to §4.3.10 of the datatypes: a bound is a value of the base type.
#[test]
fn bounds_that_the_base_does_not_have() {
    let odd = "<xs:simpleType name='A'><xs:restriction base='xs:integer'><xs:enumeration value='1'/><xs:enumeration value='3'/></xs:restriction></xs:simpleType>";
    let restricted = |base: &str, facet: &str, value: &str| {
        format!(
            "{odd}<xs:simpleType name='B'><xs:restriction base='{base}'><xs:{facet} value='{value}'/></xs:restriction></xs:simpleType><xs:element name='e' type='B'/>"
        )
    };
    for facet in ["minInclusive", "maxInclusive", "minExclusive", "maxExclusive"] {
        bad(&restricted("A", facet, "2"), &format!("{facet}-valid-restriction"));
    }
    ok(&schema(&restricted("A", "minInclusive", "3")), "<e>3</e>");
    // An exclusive bound is no value of its own type, but can be repeated.
    let repeated = "<xs:simpleType name='A'><xs:restriction base='xs:integer'><xs:maxExclusive value='5'/></xs:restriction></xs:simpleType>\
         <xs:simpleType name='B'><xs:restriction base='A'><xs:maxExclusive value='5'/></xs:restriction></xs:simpleType><xs:element name='e' type='B'/>";
    ok(&schema(repeated), "<e>4</e>");
    no(&schema(repeated), "<e>5</e>", "cvc-");
}

/// §4.3.7.1: `fixed` is about the facet of this name, not about the other one for the same side.
#[test]
fn fixed_bounds_of_the_other_kind() {
    let types = |steps: &[&str]| {
        let mut out = String::new();
        for (i, facet) in steps.iter().enumerate() {
            let base = if i == 0 { "xs:decimal".to_owned() } else { format!("T{}", i - 1) };
            out += &format!(
                "<xs:simpleType name='T{i}'><xs:restriction base='{base}'><xs:{facet}/></xs:restriction></xs:simpleType>"
            );
        }
        schema_text(&out, steps.len() - 1)
    };
    fn schema_text(types: &str, last: usize) -> String {
        format!("{types}<xs:element name='e' type='T{last}'/>")
    }
    let fixed = "maxInclusive value='100' fixed='true'";
    let other = schema(&types(&[fixed, "maxExclusive value='50'"]));
    ok(&other, "<e>49.9</e>");
    no(&other, "<e>50</e>", "cvc-");
    ok(&schema(&types(&[fixed, "maxExclusive value='50'", "maxExclusive value='40'"])), "<e>39</e>");
    ok(&schema(&types(&["minExclusive value='1' fixed='true'", "minInclusive value='2'"])), "<e>2</e>");
    ok(&schema(&types(&[fixed, "maxInclusive value='100.0'"])), "<e>100</e>");
    for (steps, name) in [
        (&[fixed, "maxInclusive value='50'"][..], "maxInclusive"),
        // The facet stays fixed when one of the other kind is narrower.
        (&[fixed, "maxExclusive value='50'", "maxInclusive value='40'"], "maxInclusive"),
        (&[fixed, "maxExclusive value='50'", "maxExclusive value='45'", "maxInclusive value='40'"], "maxInclusive"),
        (&[fixed, "maxExclusive value='50' fixed='true'", "maxExclusive value='40'"], "maxExclusive"),
        (&[fixed, "maxExclusive value='101'"], "maxExclusive"),
    ] {
        bad(&types(steps), &format!("{name}-valid-restriction"));
    }
}

/// Each member was parsed twice at every level.
#[test]
fn unions_in_unions() {
    let mut types = "<xs:simpleType name='R0'><xs:restriction base='xs:string'><xs:pattern value='a*'/></xs:restriction></xs:simpleType>".to_owned();
    for i in 1..40 {
        types += &format!(
            "<xs:simpleType name='U{i}'><xs:union memberTypes='R{}'/></xs:simpleType><xs:simpleType name='R{i}'><xs:restriction base='U{i}'><xs:pattern value='a*'/></xs:restriction></xs:simpleType>",
            i - 1
        );
    }
    let schema = schema(&format!("{types}<xs:element name='e' type='R39'/>"));
    ok(&schema, "<e>aaaa</e>");
    no(&schema, "<e>b</e>", "cvc-");
}

/// Long durations were compared in a way that lost digits.
#[test]
fn bounds_of_long_durations() {
    let from = |bound: &str| {
        schema(&format!(
            "<xs:element name='e'><xs:simpleType><xs:restriction base='xs:duration'><xs:minInclusive value='{bound}'/></xs:restriction></xs:simpleType></xs:element>"
        ))
    };
    for (bound, valid, invalid) in [
        ("P1099511627777M", "P1099511627777M", "P1099511627776M"),
        ("P1099511627777M", "P1099511627777MT1S", "P1099511627776M30D"),
        ("P106751991167299D", "P106751991167300D", "P106751991167298D"),
        ("P1Y", "P367D", "P364D"),
        ("P400Y", "P146097D", "P146096D"),
        // Neither is less: that depends on the year.
        ("P1Y", "P1Y", "P365D"),
        ("P1Y", "P1Y", "P366D"),
    ] {
        ok(&from(bound), &format!("<e>{valid}</e>"));
        no(&from(bound), &format!("<e>{invalid}</e>"), "cvc-");
    }
}

/// §3.4.2.5: the wildcard of an extension keeps its own `processContents`, whatever that of the base is.
#[test]
fn wildcards_of_extensions() {
    for (base, own) in [("strict", "lax"), ("lax", "strict"), ("skip", "strict")] {
        let schema = schema(&format!(
            "<xs:complexType name='A'><xs:sequence/><xs:anyAttribute processContents='{base}'/></xs:complexType>\
             <xs:complexType name='B'><xs:complexContent><xs:restriction base='A'><xs:sequence/></xs:restriction></xs:complexContent></xs:complexType>\
             <xs:complexType name='C'><xs:complexContent><xs:extension base='B'><xs:anyAttribute processContents='{own}'/></xs:extension></xs:complexContent></xs:complexType>\
             <xs:element name='e' type='C'/>"
        ));
        if own == "strict" {
            no(&schema, "<e unknown='1'/>", "cvc-");
        } else {
            ok(&schema, "<e unknown='1'/>");
        }
    }
}

#[test]
fn messages_about_missing_elements() {
    let schema = schema(
        "<xs:element name='e'><xs:complexType><xs:sequence><xs:element name='a'/><xs:any namespace='##other' processContents='lax'/></xs:sequence></xs:complexType></xs:element>",
    );
    let first = |text: &str| common::assess(&schema, text).violations()[0].to_string();
    assert!(first("<e/>").contains("'a'") || first("<e/>").contains(" a"), "{}", first("<e/>"));
    assert!(!first("<e><a/></e>").contains("expected: )"), "{}", first("<e><a/></e>"));
}

/// The limit names the type that reaches it.
#[test]
fn content_models_that_are_too_complex() {
    let content = (0..5000).map(|i| format!("<xs:element name='a{i}' minOccurs='0'/>")).collect::<String>();
    let text = common::wrap(&format!(
        "<xs:complexType name='Fine'/>\n<xs:complexType name='Large'><xs:sequence>{content}</xs:sequence></xs:complexType>"
    ));
    let error = nimloth_xsd::Schema::parse(&text).unwrap_err();
    assert_eq!(error.category(), nimloth_xdm::ErrorCategory::Limit, "{error}");
    assert!(error.message().ends_with("(at /xs:schema/xs:complexType[@name='Large'])"), "{error}");
}

/// There is one reason why a document has not the type that the caller asks for.
#[test]
fn types_that_do_not_exist() {
    let schema = schema("<xs:element name='a' type='xs:int'/>");
    let assess = |name: &str| {
        let options = nimloth_xsd::ValidationOptions::default().root_type(nimloth_xdm::QName::local(name));
        let document = nimloth_xml::parse_str("<a>1</a>", &nimloth_xml::ParseOptions::default()).unwrap();
        let validation = schema.assess(&document, &options).unwrap();
        validation.violations().iter().map(ToString::to_string).collect::<Vec<_>>()
    };
    let violations = assess("U");
    assert!(violations.len() == 1 && violations[0].contains("the type U is not defined"), "{violations:?}");
}

const ALTERNATIVES: &str = "<xs:complexType name='T'><xs:attribute name='k'/><xs:attribute name='b'/></xs:complexType>\
    <xs:complexType name='T1'><xs:complexContent><xs:restriction base='T'><xs:attribute name='b' use='prohibited'/></xs:restriction></xs:complexContent></xs:complexType>";

/// §3.8.6.3: without an alternative for all other cases, the declared type is that for them.
#[test]
fn type_tables_and_their_defaults() {
    let element = |ty: &str, default: &str| {
        format!("<xs:element name='a' type='{ty}'><xs:alternative test=\"@k='1'\" type='T1'/>{default}</xs:element>")
    };
    let twice = |first: &str, second: &str| {
        format!(
            "{ALTERNATIVES}<xs:complexType name='C'><xs:sequence>{first}<xs:element name='m'/>{second}</xs:sequence></xs:complexType>"
        )
    };
    let default = |ty: &str| format!("<xs:alternative type='{ty}'/>");
    schema(&twice(&element("T", ""), &element("T", &default("T"))));
    schema(&twice(&element("T", &default("T")), &element("T", "")));
    bad(&twice(&element("T", ""), &element("T", &default("T1"))), "cos-element-consistent");
    bad(&twice(&element("T", ""), "<xs:element name='a' type='T'/>"), "cos-element-consistent");
    let restricted = |general: &str, own: &str| {
        format!(
            "{ALTERNATIVES}<xs:complexType name='B'><xs:sequence>{general}</xs:sequence></xs:complexType><xs:complexType name='R'>\
             <xs:complexContent><xs:restriction base='B'><xs:sequence>{own}</xs:sequence></xs:restriction></xs:complexContent></xs:complexType>"
        )
    };
    schema(&restricted(&element("T", ""), &element("T", &default("T"))));
    bad(&restricted(&element("T", ""), &element("T1", "")), "cos-content-act-restrict");
    bad(&restricted(&element("T", &default("T")), &element("T1", &default("T1"))), "cos-content-act-restrict");
}

/// §3.11.4: a field that selects two nodes is wrong, also if another one selects none.
#[test]
fn fields_that_select_too_much_beside_empty_ones() {
    for (kind, valid) in [("unique", true), ("key", false)] {
        for fields in [["@k", "v"], ["v", "@k"]] {
            let fields = fields.map(|field| format!("<xs:field xpath='{field}'/>")).concat();
            let schema = schema(&format!(
                "<xs:element name='r'><xs:complexType><xs:sequence><xs:element name='i' maxOccurs='9'><xs:complexType><xs:sequence>\
                 <xs:element name='v' type='xs:string' minOccurs='0' maxOccurs='9'/></xs:sequence><xs:attribute name='k'/></xs:complexType></xs:element>\
                 </xs:sequence></xs:complexType><xs:{kind} name='u'><xs:selector xpath='i'/>{fields}</xs:{kind}></xs:element>"
            ));
            // That a key has no value is told as well.
            let both = common::assess(&schema, "<r><i><v>1</v><v>2</v></i></r>");
            assert!(both.violations().iter().any(|v| v.rule == "cvc-identity-constraint.3"), "{:?}", both.violations());
            no(&schema, "<r><i k='1'><v>1</v><v>2</v></i></r>", "cvc-identity-constraint.3");
            ok(&schema, "<r><i k='1'><v>1</v></i><i k='1'><v>2</v></i></r>");
            for text in ["<r><i><v>1</v></i><i><v>1</v></i></r>", "<r><i/></r>"] {
                if valid {
                    ok(&schema, text);
                } else {
                    no(&schema, text, "cvc-identity-constraint.4.2.1");
                }
            }
        }
    }
}

/// Restrictions of `xs:all` with a wildcard, whose combinations are too many to try them all.
#[test]
fn restrictions_of_large_all_groups_with_wildcards() {
    let elements = |count: usize, min: u32| {
        (0..count).map(|i| format!("<xs:element name='a{i}' minOccurs='{min}'/>")).collect::<String>()
    };
    let any = |attributes: &str| format!("<xs:any {attributes}/>");
    let derive = |base: &str, own: &str| {
        format!(
            "<xs:complexType name='B'>{base}</xs:complexType><xs:complexType name='R'><xs:complexContent><xs:restriction base='B'>{own}\
             </xs:restriction></xs:complexContent></xs:complexType><xs:element name='e' type='R'/>"
        )
    };
    let all = |content: &str| format!("<xs:all>{content}</xs:all>");
    let other = "namespace='##other' minOccurs='0' processContents='lax'";
    let many = elements(60, 0);
    let good = schema(&derive(&all(&(many.clone() + &any(other))), &all(&(many.clone() + &any(other)))));
    ok(&good, "<e><a3/><x:o xmlns:x='http://www.w3.org/1999/xhtml'/><a1/></e>");
    // Fewer elements, and what a wildcard of the base type permits.
    let strict = "namespace='##other' minOccurs='0' processContents='strict'";
    let skip = "namespace='##any' minOccurs='0' maxOccurs='unbounded' processContents='skip'";
    schema(&derive(&all(&(many.clone() + &any(skip))), &all(&(many.clone() + &any(other)))));
    schema(&derive(&all(&(elements(30, 0) + &any(skip))), &all(&many)));
    schema(&derive(&all(&(elements(30, 1) + &any(skip))), &all(&elements(60, 1))));
    let open = |content: &str| format!("<xs:openContent><xs:any processContents='lax'/></xs:openContent>{content}");
    schema(&derive(&open(&all(&many)), &open(&all(&many))));
    // An extension of a restriction, of which there must be a restriction of an extension.
    schema(
        &(derive(&all(&many), &all(&elements(50, 0)))
            + "<xs:complexType name='E'><xs:complexContent><xs:extension base='R'><xs:all><xs:element name='z' minOccurs='0'/></xs:all></xs:extension></xs:complexContent></xs:complexType>"),
    );
    // What is wrong is found nevertheless.
    for (base, own) in [
        (elements(60, 0) + &any(strict), elements(60, 0) + &any(other)),
        (elements(60, 0), elements(60, 0) + &any(other)),
        (
            elements(60, 0) + &any(other),
            elements(59, 0) + &any("namespace='##any' minOccurs='0' processContents='lax'"),
        ),
        (elements(60, 0) + &any(other), elements(61, 0) + &any(other)),
        (
            elements(5, 0) + &any(other),
            elements(5, 0) + &any("namespace='##other' minOccurs='0' maxOccurs='2' processContents='lax'"),
        ),
        (elements(5, 0) + &any("namespace='##other' processContents='lax'"), elements(5, 0) + &any(other)),
    ] {
        bad(&derive(&all(&base), &all(&own)), "cos-content-act-restrict");
    }
}

/// What differs is named.
#[test]
fn messages_about_inheritable_attributes_and_ruled_out_elements() {
    let restriction = |base: &str, own: &str| {
        nimloth_xsd::Schema::parse(&common::wrap(&format!(
            "<xs:complexType name='b'><xs:attribute name='k' {base}/></xs:complexType>
             <xs:complexType name='d'><xs:complexContent><xs:restriction base='b'><xs:attribute name='k' {own}/></xs:restriction></xs:complexContent></xs:complexType>"
        )))
        .err()
        .map(|e| e.message().to_owned())
        .unwrap_or_default()
    };
    assert_eq!(restriction("type='xs:token' inheritable='true'", "type='xs:token' inheritable='true'"), "");
    let message = restriction("type='xs:token' inheritable='true'", "type='xs:token'");
    assert!(message.contains("k is inheritable in only one of the types"), "{message}");
    let message = restriction("type='xs:token' inheritable='true'", "type='xs:string'");
    assert!(message.contains("k is less constrained"), "{message}");
    // The alternatives of a type table use `xs:error` for elements that must not be there.
    let table = schema(
        "<xs:element name='r'><xs:complexType><xs:sequence><xs:element name='e' type='xs:string' maxOccurs='9'>\
         <xs:alternative test=\"@k='x'\" type='xs:error'/></xs:element></xs:sequence></xs:complexType></xs:element>",
    );
    ok(&table, "<r><e>1</e></r>");
    let found = common::assess(&table, "<r><e k='x'>1</e></r>");
    let first = found.violations().first().unwrap().to_string();
    assert!(first.contains("the alternatives for the type of e do not allow the element"), "{first}");
}

/// The base URI of an element with a relative xml:base is the same in assertions and conditions, and stays after validation.
#[test]
fn base_uris_in_assertions() {
    let wild = "<xs:anyAttribute processContents='skip'/>";
    let elements = schema(&format!(
        "<xs:element name='r'><xs:complexType><xs:sequence><xs:element name='a' maxOccurs='2'><xs:alternative test=\"base-uri(.) = 'http://src/k/'\" type='T'/>\
         <xs:alternative type='xs:error'/></xs:element></xs:sequence>{wild}</xs:complexType></xs:element>\
         <xs:complexType name='T'>{wild}<xs:assert test=\"base-uri(.) = 'http://src/k/'\"/></xs:complexType>"
    ));
    let document = ok(&elements, "<r xml:base='http://src/'><a xml:base='k/'/></r>");
    let element = document.root().children().next().unwrap().children().next().unwrap();
    assert_eq!(element.base_uri().as_deref(), Some("http://src/k/"));
    ok(&elements, "<r xml:base='http://src/k/'><a/><a xml:base='../k/'/></r>");
    no(&elements, "<r xml:base='http://src/k/'><a xml:base='k/'/></r>", "cvc-");
}

/// Wide choices are searched by name after a while. Substitutes, wildcards and names that several have stay what they are.
#[test]
fn wide_choices() {
    let many: String = (0..40).map(|i| format!("<xs:element name='e{i}' type='xs:integer'/>")).collect();
    let elements = schema(&format!(
        "<xs:element name='h' abstract='true'/><xs:element name='s' substitutionGroup='h' type='xs:date'/><xs:element name='g' type='xs:int'/>\
         <xs:element name='r'><xs:complexType><xs:choice maxOccurs='unbounded'>{many}<xs:element ref='h'/>\
         <xs:sequence><xs:element name='p'/><xs:element name='q'/></xs:sequence><xs:any namespace='##local' processContents='lax'/></xs:choice></xs:complexType></xs:element>"
    ));
    let before = "<e1>1</e1><e39>2</e39>".repeat(20);
    let with = |more: &str| format!("<r>{before}{more}{before}</r>");
    ok(&elements, &with("<s>2020-01-01</s><p/><q/><g>7</g><other/>"));
    no(&elements, &with("<e7>x</e7>"), "cvc-datatype-valid");
    no(&elements, &with("<s>x</s>"), "cvc-datatype-valid");
    no(&elements, &with("<g>x</g>"), "cvc-datatype-valid");
    no(&elements, &with("<p/>"), "cvc-complex-type");
    no(&elements, &with("<x xmlns='urn:x'/>"), "cvc-complex-type");
    no(&elements, "<r/>", "cvc-complex-type");
}

/// A bound has to be a value of the base type, but need not be written like one: patterns are about texts.
#[test]
fn bounds_and_patterns_of_the_base() {
    let two = |facet: &str| {
        format!(
            "<xs:simpleType name='p'><xs:restriction base='xs:decimal'><xs:pattern value='[0-9]+\\.[0-9]{{2}}'/><xs:fractionDigits value='2'/>\
             <xs:maxInclusive value='500'/></xs:restriction></xs:simpleType><xs:simpleType name='q'><xs:restriction base='p'>{facet}</xs:restriction></xs:simpleType>\
             <xs:element name='r' type='q'/>"
        )
    };
    let elements = schema(&two("<xs:minExclusive value='1'/><xs:maxInclusive value='100'/>"));
    ok(&elements, "<r>5.00</r>");
    ok(&elements, "<r>100.00</r>");
    no(&elements, "<r>5</r>", "cvc-datatype-valid");
    no(&elements, "<r>100.01</r>", "cvc-datatype-valid");
    no(&elements, "<r>1.00</r>", "cvc-datatype-valid");
    // Other facets of the base are about values.
    bad(&two("<xs:maxInclusive value='501'/>"), "maxInclusive-valid-restriction");
    bad(&two("<xs:maxInclusive value='1.234'/>"), "maxInclusive-valid-restriction");
    // What an enumeration lists has to be a text of the base type (§4.3.5.3).
    bad(&two("<xs:enumeration value='5'/>"), "enumeration-valid-restriction");
    ok(&schema(&two("<xs:enumeration value='5.00'/>")), "<r>5.00</r>");
}

/// Bounds that cannot be compared are not greater than each other.
#[test]
fn bounds_that_cannot_be_compared() {
    let between = |ty: &str, min: &str, max: &str| {
        format!(
            "<xs:element name='r'><xs:simpleType><xs:restriction base='xs:{ty}'><xs:minInclusive value='{min}'/><xs:maxInclusive value='{max}'/>\
             </xs:restriction></xs:simpleType></xs:element>"
        )
    };
    no(&schema(&between("duration", "P1M", "P30D")), "<r>P1M</r>", "cvc-datatype-valid");
    ok(&schema(&between("duration", "P1M", "P32D")), "<r>P1M</r>");
    schema(&between("gYear", "2000", "2000Z"));
    for (ty, min, max) in [("duration", "P2M", "P1M"), ("gYear", "2001", "2000"), ("duration", "P32D", "P1M")] {
        bad(&between(ty, min, max), "minInclusive-less-than-equal-to-maxInclusive");
    }
}

/// Structures §3.16.2 and §3.16.6.1: a type with a facet that is not known is no error, but not in the schema.
#[test]
fn types_with_unknown_facets() {
    let odd = "<m:odd xmlns:m='urn:m' value='yes'/>";
    let types = format!(
        "<xs:simpleType name='t'><xs:restriction base='xs:int'>{odd}</xs:restriction></xs:simpleType>\
         <xs:simpleType name='l'><xs:list><xs:simpleType><xs:restriction base='xs:int'><xs:maxInclusive value='3'/>{odd}\
         </xs:restriction></xs:simpleType></xs:list></xs:simpleType>"
    );
    // What does not need it works.
    let others = schema(&format!("{types}<xs:element name='e' type='xs:int'/>"));
    let warnings: Vec<String> = others.warnings().iter().map(ToString::to_string).collect();
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings[0].contains("the type t is not in the schema") && warnings[0].contains("odd"), "{warnings:?}");
    ok(&others, "<e>1</e>");
    no(&others, &format!("<e {XSI} xsi:type='t'>1</e>"), "cvc-elt.4.2");
    // Everything else would accept values that it must not.
    bad(&format!("{types}<xs:element name='e' type='t'/>"), "src-resolve");
    bad(&format!("{types}<xs:attribute name='e' type='l'/>"), "src-resolve");
    bad(&format!("{types}<xs:simpleType name='u'><xs:union memberTypes='xs:int t'/></xs:simpleType>"), "src-resolve");
    let restriction = format!("<xs:restriction base='xs:int'>{odd}</xs:restriction>");
    bad(
        &format!("<xs:element name='e'><xs:simpleType>{restriction}</xs:simpleType></xs:element>"),
        "st-props-correct.5",
    );
    bad(
        &format!(
            "<xs:complexType name='b'><xs:simpleContent><xs:extension base='xs:int'/></xs:simpleContent></xs:complexType>\
             <xs:complexType name='c'><xs:simpleContent><xs:restriction base='b'>{odd}</xs:restriction></xs:simpleContent></xs:complexType>"
        ),
        "st-props-correct.5",
    );
}

/// Structures §3.16.2: facets of implementations are in a namespace, and not in that of schemas.
#[test]
fn facets_without_a_namespace() {
    let with = |facet: &str| {
        format!(
            "<xs:simpleType name='t'><xs:restriction base='xs:int'>{facet}</xs:restriction></xs:simpleType><xs:element name='e' type='xs:int'/>"
        )
    };
    assert_eq!(schema(&with("<m:odd xmlns:m='urn:m'/>")).warnings().len(), 1);
    for facet in ["<odd value='1'/>", "<xs:odd value='1'/>", "<OTHER/>", "<xs:OTHER/>"] {
        bad(&with(facet), "s4s-elt");
    }
}

/// Structures §3.4.4.3 and §3.4.6.4: the group of the derived type can stay empty while a member of the base type takes
/// what comes from its open content, which then needs the other members.
#[test]
fn optional_groups_beside_open_content() {
    let types = |own: &str, general: &str, rest: &str| {
        let open = |namespace: &str| {
            format!("<xs:openContent><xs:any namespace='{namespace}' processContents='skip'/></xs:openContent>")
        };
        format!(
            "<xs:complexType name='b'>{}<xs:all minOccurs='0'><xs:element name='c' minOccurs='{general}'/>\
             <xs:any namespace='{rest}' notQName='c' processContents='skip' minOccurs='0' maxOccurs='unbounded'/></xs:all></xs:complexType>\
             <xs:complexType name='d'><xs:complexContent><xs:restriction base='b'>{}<xs:all minOccurs='0'>\
             <xs:element name='c' minOccurs='{own}'/></xs:all></xs:restriction></xs:complexContent></xs:complexType>\
             <xs:element name='e' type='b'/><xs:element name='f' type='d'/>",
            open("##other"),
            open("##other")
        )
    };
    // `<x xmlns='urn:x'/>` alone.
    bad(&types("1", "1", "##any"), "cos-content-act-restrict");
    bad(&types("0", "1", "##any"), "cos-content-act-restrict");
    let elements = schema(&types("1", "0", "##any"));
    ok(&elements, "<e><x xmlns='urn:x'/></e>");
    ok(&elements, "<f><x xmlns='urn:x'/></f>");
    // Open content of the base type takes it.
    let elements = schema(&types("1", "1", "##local"));
    ok(&elements, "<e><x xmlns='urn:x'/></e>");
    ok(&elements, "<f><x xmlns='urn:x'/></f>");
    no(&elements, "<e><x/></e>", "cvc-complex-type");
}

/// Large models that are not complex: many optional elements, alone and restricted.
#[test]
fn many_optional_elements() {
    let elements = |count: usize, min: usize| -> String {
        (0..count).map(|i| format!("<xs:element name='a{i}' minOccurs='{min}' type='xs:string'/>")).collect()
    };
    let restricted = |base: &str, own: &str| {
        format!(
            "<xs:complexType name='b'>{base}</xs:complexType><xs:complexType name='d'><xs:complexContent><xs:restriction base='b'>{own}\
             </xs:restriction></xs:complexContent></xs:complexType><xs:element name='e' type='d'/>"
        )
    };
    let sequence = |content: String| format!("<xs:sequence>{content}</xs:sequence>");
    let all = |content: String| format!("<xs:all>{content}</xs:all>");
    let large = schema(&format!(
        "<xs:element name='e'><xs:complexType>{}</xs:complexType></xs:element>",
        sequence(elements(800, 0))
    ));
    ok(&large, "<e><a3/><a700/></e>");
    no(&large, "<e><a3/><a2/></e>", "cvc-complex-type");
    let same = schema(&restricted(&sequence(elements(300, 0)), &sequence(elements(300, 0))));
    ok(&same, "<e><a3/><a299/></e>");
    bad(&restricted(&sequence(elements(300, 0)), &sequence(elements(301, 0))), "cos-content-act-restrict");
    // The order that a sequence adds is a restriction, whatever is left out.
    let ordered = schema(&restricted(&all(elements(40, 0)), &sequence(elements(30, 0))));
    ok(&ordered, "<e><a3/><a4/></e>");
    no(&ordered, "<e><a4/><a3/></e>", "cvc-complex-type");
    schema(&restricted(&all(elements(40, 1)), &sequence(elements(40, 1))));
    bad(&restricted(&all(elements(9, 1)), &sequence(elements(9, 0))), "cos-content-act-restrict");
    let twice = elements(9, 1) + &elements(1, 0);
    bad(&restricted(&all(elements(9, 0)), &sequence(twice)), "cos-content-act-restrict");
}

/// An assertion is compiled in the middle of the types that have it, on what is left of the stack.
#[test]
#[cfg_attr(target_family = "wasm", ignore = "needs threads")]
fn assertions_in_deeply_derived_types() {
    let build = |types: usize, parentheses: usize| {
        let mut text = String::new();
        for i in (1..types).rev() {
            text.push_str(&format!(
                "<xs:complexType name='t{i}'><xs:complexContent><xs:extension base='t{}'/></xs:complexContent></xs:complexType>",
                i - 1
            ));
        }
        let (open, close) = ("(".repeat(parentheses), ")".repeat(parentheses));
        text.push_str(&format!("<xs:complexType name='t0'><xs:assert test='{open}1{close} = 1'/></xs:complexType>"));
        let text = common::wrap(&text);
        let thread = std::thread::Builder::new().stack_size(1 << 20);
        thread.spawn(move || nimloth_xsd::Schema::parse(&text).map(|_| ())).unwrap().join().unwrap()
    };
    build(20, 20).unwrap();
    for types in (100..600).step_by(12) {
        for parentheses in (100..200).step_by(10) {
            if let Err(error) = build(types, parentheses) {
                assert_eq!(error.category(), nimloth_xdm::ErrorCategory::Limit, "{types} {parentheses}: {error}");
            }
        }
    }
}

/// Chains of attribute groups are followed from each group, which takes steps.
#[test]
fn chains_of_attribute_groups() {
    let chain = |count: usize| {
        let groups: String = (0..count)
            .map(|i| {
                format!("<xs:attributeGroup name='g{i}'><xs:attributeGroup ref='g{}'/></xs:attributeGroup>", i + 1)
            })
            .collect();
        common::doc(&common::wrap(&format!(
            "{groups}<xs:attributeGroup name='g{count}'><xs:attribute name='a'/></xs:attributeGroup>"
        )))
    };
    let build =
        |count, steps| nimloth_xsd::Schema::builder().schema(&chain(count)).max_steps(steps).build().map(|_| ());
    build(100, 10_000).unwrap();
    build(2_000, 500_000).unwrap();
    assert_eq!(build(2_000, 200_000).unwrap_err().category(), nimloth_xdm::ErrorCategory::Limit);
}

/// The paths of many violations were each counted from the first sibling. They must be the same as those of a few.
#[test]
fn paths_of_many_violations() {
    let schema = schema(
        "<xs:element name='r'><xs:complexType><xs:choice maxOccurs='unbounded'><xs:element name='a' type='xs:int'/>\
         <xs:element name='b' type='xs:int'/><xs:element name='g'><xs:complexType><xs:sequence>\
         <xs:element name='a' type='xs:int' maxOccurs='9'/></xs:sequence></xs:complexType></xs:element></xs:choice></xs:complexType></xs:element>",
    );
    let mut text = String::from("<r><b>x</b>");
    let mut expected = vec!["/r/b".to_owned()];
    let mut count = 0;
    for i in 1..=40 {
        count += 1;
        if i % 3 == 0 {
            text.push_str("<!--c--><a>1</a>");
            count += 1;
        }
        text.push_str("<a>x</a>");
        expected.push(format!("/r/a[{count}]"));
        if i % 10 == 0 {
            text.push_str("<g><a>x</a></g><g><a>1</a><a>x</a></g>");
            let group = i / 5;
            expected.extend([format!("/r/g[{}]/a", group - 1), format!("/r/g[{group}]/a[2]")]);
        }
    }
    text.push_str("</r>");
    let options = nimloth_xsd::ValidationOptions::default().max_violations(1000);
    let result = schema.assess(&common::doc(&text), &options).unwrap();
    let found: Vec<_> = result.violations().iter().map(|v| v.path.clone()).collect();
    assert_eq!(found, expected);
}

/// A chain of groups whose wildcards exclude names took the cube of its length.
#[test]
fn chains_of_wildcards_that_exclude_names() {
    let chain = |count: usize| {
        let groups: String = (0..count)
            .map(|i| {
                format!(
                    "<xs:attributeGroup name='g{i}'><xs:attributeGroup ref='g{}'/><xs:anyAttribute notQName='n{i}' \
                     notNamespace='u{i}' processContents='skip'/></xs:attributeGroup>",
                    i + 1
                )
            })
            .collect();
        format!(
            "{groups}<xs:attributeGroup name='g{count}'><xs:anyAttribute notQName='last' processContents='skip'/></xs:attributeGroup>\
             <xs:element name='r'><xs:complexType><xs:attributeGroup ref='g0'/></xs:complexType></xs:element>"
        )
    };
    let small = schema(&chain(5));
    ok(&small, "<r a='1'/>");
    ok(&small, "<r xmlns:p='u9' p:n1='1'/>");
    for wrong in ["<r n0='1'/>", "<r n4='1'/>", "<r last='1'/>", "<r xmlns:p='u3' p:x='1'/>"] {
        no(&small, wrong, "cvc-complex-type.3.2.2");
    }
    let start = std::time::Instant::now();
    no(&schema(&chain(400)), "<r n399='1'/>", "cvc-complex-type.3.2.2");
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}

/// The type of an element can be derived as it should be, and `block` does not permit it.
#[test]
fn messages_about_blocked_types_in_restrictions() {
    let build = |attributes: &str, ty: &str| {
        let text = common::wrap(&format!(
            "<xs:complexType name='b'><xs:sequence><xs:element name='e' type='t'/></xs:sequence></xs:complexType>\
             <xs:complexType name='t'{attributes}><xs:sequence><xs:element name='x' minOccurs='0'/></xs:sequence></xs:complexType>\
             <xs:complexType name='u'><xs:complexContent><xs:restriction base='t'><xs:sequence/></xs:restriction>\
             </xs:complexContent></xs:complexType>\
             <xs:complexType name='w'><xs:complexContent><xs:extension base='t'><xs:sequence><xs:element name='y'/></xs:sequence>\
             </xs:extension></xs:complexContent></xs:complexType>\
             <xs:complexType name='d'><xs:complexContent><xs:restriction base='b'><xs:sequence>\
             <xs:element name='e' type='{ty}'/></xs:sequence></xs:restriction></xs:complexContent></xs:complexType>"
        ));
        nimloth_xsd::Schema::parse(&text).err().map(|e| e.to_string())
    };
    assert_eq!(build("", "u"), None);
    for (attributes, ty, reason) in [
        (" block='restriction'", "u", "its 'block' does not permit the derivation"),
        (" block='#all'", "u", "its 'block' does not permit the derivation"),
        ("", "w", "derived from that in the base type, but not by restriction"),
        ("", "xs:string", "is not derived from that in the base type"),
    ] {
        let error = build(attributes, ty).unwrap_or_default();
        assert!(error.contains("derivation-ok-restriction.4") && error.contains(reason), "{ty}: {error}");
    }
}
