//! Simple types and facets (XSD 1.1 Part 2).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{bad, no, ok, schema};

/// A schema whose element `v` has a restriction of `base` with `facets`.
fn restricted(base: &str, facets: &str) -> String {
    format!(
        "<xs:element name='v'><xs:simpleType><xs:restriction base='{base}'>{facets}</xs:restriction></xs:simpleType></xs:element>"
    )
}

fn facet(name: &str, value: &str) -> String {
    format!("<xs:{name} value='{value}'/>")
}

/// Checks which texts are valid for a restriction.
#[track_caller]
fn check(base: &str, facets: &str, valid: &[&str], invalid: &[&str]) {
    let s = schema(&restricted(base, facets));
    for text in valid {
        ok(&s, &format!("<v>{text}</v>"));
    }
    for text in invalid {
        no(&s, &format!("<v>{text}</v>"), "cvc-datatype-valid");
    }
}

#[test]
fn builtin_types() {
    for (ty, valid, invalid) in [
        ("boolean", "true| 1 |false", "TRUE|yes|"),
        ("decimal", "1.5|-.5|+3.|007", "1e3|.|"),
        ("float", "1e3|INF|+INF|-INF|NaN", "inf|1e|"),
        ("double", "1.5E-3|-0", "x|+NaN"),
        ("integer", "-12|+5", "1.0|"),
        ("byte", "127|-128", "128"),
        ("unsignedLong", "18446744073709551615", "-1|18446744073709551616"),
        ("positiveInteger", "1", "0"),
        ("date", "2024-02-29|-0001-01-01|2000-01-01+14:00|0000-01-01", "2023-02-29|2000-1-1|2000-01-01+14:01"),
        ("dateTime", "2000-01-01T24:00:00|2000-01-01T00:00:00.123Z", "2000-01-01|2000-01-01T24:00:01"),
        ("dateTimeStamp", "2000-01-01T00:00:00Z", "2000-01-01T00:00:00"),
        ("time", "23:59:59|24:00:00", "25:00:00"),
        ("gYearMonth", "2000-12", "2000-13"),
        ("gMonthDay", "--02-29", "--02-30"),
        ("gDay", "---31", "---32"),
        ("gMonth", "--12Z", "--13"),
        ("gYear", "12000|0001", "01"),
        ("duration", "P1Y2M3DT4H5M6.7S|-P1D", "P|P1S|PT"),
        ("dayTimeDuration", "P1DT1H", "P1Y"),
        ("yearMonthDuration", "P1Y", "P1D"),
        ("hexBinary", "0aFF|", "0|xx"),
        ("base64Binary", "AQID|A Q I D|", "A|===="),
        ("QName", "a|xml:b", "a:b|1a"),
        ("NCName", "a-b.c", "a:b|-a"),
        ("Name", "a:b|:", "1"),
        ("NMTOKEN", "1a:b", "a b|"),
        ("NMTOKENS", "a b", ""),
        ("language", "de-DE", "toolonglanguage|1"),
        ("token", "a  b", ""),
        ("anyURI", "http://x/%20|a b|", ""),
    ] {
        let s = schema(&format!("<xs:element name='v' type='xs:{ty}'/>"));
        for text in valid.split('|') {
            ok(&s, &format!("<v>{text}</v>"));
        }
        for text in invalid.split('|').filter(|t| !t.is_empty() || ty == "NMTOKENS") {
            no(&s, &format!("<v>{text}</v>"), "cvc-datatype-valid");
        }
    }
}

#[test]
fn bounds() {
    let f = [facet("minInclusive", "1.5"), facet("maxExclusive", "3")].concat();
    check("xs:decimal", &f, &["1.5", "2.999"], &["1.4", "3", "3.0"]);
    check("xs:double", &facet("maxInclusive", "INF"), &["INF", "5"], &["NaN"]);
    check(
        "xs:date",
        &facet("minInclusive", "2000-01-01"),
        &["2000-01-01", "2001-01-01Z"],
        &["1999-12-31", "2000-01-01Z"],
    );
    check("xs:duration", &facet("maxInclusive", "P1M"), &["P27D", "P1M"], &["P29D", "P32D"]);
    bad(
        &restricted("xs:int", &[facet("minInclusive", "5"), facet("maxInclusive", "4")].concat()),
        "minInclusive-less-than-equal-to-maxInclusive",
    );
    bad(
        &restricted("xs:int", &[facet("minInclusive", "5"), facet("minExclusive", "4")].concat()),
        "minInclusive-minExclusive",
    );
    bad(&restricted("xs:int", &facet("minInclusive", "x")), "minInclusive-valid-restriction");
    bad(&restricted("xs:string", &facet("minInclusive", "1")), "cos-applicable-facets");
}

#[test]
fn facets_can_only_be_tightened() {
    let two = |base: &str, derived: &str| {
        format!(
            "<xs:simpleType name='b'><xs:restriction base='xs:decimal'>{base}</xs:restriction></xs:simpleType>
             <xs:simpleType name='d'><xs:restriction base='b'>{derived}</xs:restriction></xs:simpleType>"
        )
    };
    schema(&two(&facet("maxInclusive", "5"), &facet("maxExclusive", "5")));
    schema(&two(&facet("maxInclusive", "5"), &facet("maxInclusive", "4")));
    bad(&two(&facet("maxInclusive", "5"), &facet("maxInclusive", "6")), "maxInclusive-valid-restriction");
    bad(&two(&facet("maxExclusive", "5"), &facet("maxInclusive", "5")), "maxInclusive-valid-restriction");
    bad(&two(&facet("totalDigits", "5"), &facet("totalDigits", "6")), "totalDigits-valid-restriction");
    bad(&two("<xs:totalDigits value='5' fixed='true'/>", &facet("totalDigits", "4")), "totalDigits-valid-restriction");
    bad(&two(&facet("totalDigits", "0"), ""), "s4s-att-invalid-value");
    bad(&two(&[facet("totalDigits", "2"), facet("fractionDigits", "3")].concat(), ""), "fractionDigits-totalDigits");
    bad(&restricted("xs:integer", &facet("fractionDigits", "1")), "fractionDigits-valid-restriction");
    bad(&restricted("xs:token", &facet("whiteSpace", "preserve")), "whiteSpace-valid-restriction");
    bad(
        &restricted("xs:int", &[facet("totalDigits", "2"), facet("totalDigits", "3")].concat()),
        "src-single-facet-value",
    );
}

#[test]
fn lengths_and_digits() {
    check("xs:string", &facet("length", "2"), &["ab", "ä😀"], &["a", "abc"]);
    check("xs:hexBinary", &facet("maxLength", "1"), &["", "ff"], &["ffff"]);
    check("xs:NMTOKENS", &facet("minLength", "2"), &["a b"], &["abc"]);
    check(
        "xs:decimal",
        &[facet("totalDigits", "3"), facet("fractionDigits", "1")].concat(),
        &["12.5", "0012.50"],
        &["12.55", "1234"],
    );
    bad(
        &restricted("xs:string", &[facet("length", "2"), facet("minLength", "1")].concat()),
        "length-minLength-maxLength",
    );
    bad(
        &restricted("xs:string", &[facet("minLength", "2"), facet("maxLength", "1")].concat()),
        "minLength-less-than-equal-to-maxLength",
    );
    bad(&restricted("xs:int", &facet("length", "2")), "cos-applicable-facets");
}

#[test]
fn patterns() {
    check("xs:string", &[facet("pattern", "a+"), facet("pattern", "b")].concat(), &["aa", "b"], &["ab", ""]);
    // ^ and $ are ordinary characters.
    check("xs:string", &facet("pattern", "^a$"), &["^a$"], &["a"]);
    check("xs:string", &facet("pattern", r"\i\c*"), &["a1"], &["1a"]);
    check("xs:int", &facet("pattern", "[0-9]{2}"), &[" 12 "], &["+12", "1"]);
    bad(&restricted("xs:string", &facet("pattern", "(")), "pattern-valid");
    bad(&restricted("xs:string", &facet("pattern", "a*?")), "pattern-valid");
    // Patterns of several steps all apply.
    let s = schema(
        "<xs:simpleType name='a'><xs:restriction base='xs:string'><xs:pattern value='.b'/></xs:restriction></xs:simpleType>
         <xs:element name='v'><xs:simpleType><xs:restriction base='a'><xs:pattern value='a.'/></xs:restriction></xs:simpleType></xs:element>",
    );
    ok(&s, "<v>ab</v>");
    no(&s, "<v>ac</v>", "cvc-datatype-valid");
    no(&s, "<v>bb</v>", "cvc-datatype-valid");
}

#[test]
fn enumerations() {
    check("xs:decimal", &[facet("enumeration", "1"), facet("enumeration", "2.50")].concat(), &["1.0", "2.5"], &["2"]);
    check("xs:NMTOKENS", &facet("enumeration", "a b"), &["a  b"], &["a", "b a"]);
    check("xs:double", &facet("enumeration", "NaN"), &["NaN"], &["1"]);
    bad(&restricted("xs:int", &facet("enumeration", "x")), "enumeration-valid-restriction");
}

#[test]
fn timezones() {
    check("xs:date", &facet("explicitTimezone", "required"), &["2000-01-01Z"], &["2000-01-01"]);
    check("xs:date", &facet("explicitTimezone", "prohibited"), &["2000-01-01"], &["2000-01-01Z"]);
    bad(&restricted("xs:dateTimeStamp", &facet("explicitTimezone", "optional")), "timezone-valid-restriction");
}

#[test]
fn assertion_facets() {
    check("xs:int", "<xs:assertion test='$value mod 2 = 0'/>", &["2", "0"], &["3"]);
    check("xs:NMTOKENS", "<xs:assertion test='count(distinct-values($value)) = count($value)'/>", &["a b"], &["a a"]);
    bad(&restricted("xs:int", "<xs:assertion test='$other'/>"), "xpath-valid");
}

#[test]
fn lists_and_unions() {
    let s = schema(
        "<xs:simpleType name='u'><xs:union memberTypes='xs:int xs:boolean'><xs:simpleType><xs:restriction base='xs:token'><xs:enumeration value='all'/></xs:restriction></xs:simpleType></xs:union></xs:simpleType>
         <xs:simpleType name='l'><xs:list itemType='u'/></xs:simpleType>
         <xs:simpleType name='l3'><xs:restriction base='l'><xs:maxLength value='3'/></xs:restriction></xs:simpleType>
         <xs:simpleType name='ur'><xs:restriction base='u'><xs:pattern value='[0-9a-z]+'/></xs:restriction></xs:simpleType>
         <xs:element name='l' type='l3'/><xs:element name='u' type='ur'/><xs:element name='e' type='l'/>",
    );
    let d = ok(&s, "<l>1 true  all</l>");
    let names: Vec<String> = d
        .root()
        .children()
        .next()
        .unwrap()
        .typed_value()
        .unwrap()
        .iter()
        .map(|v| v.atomic_type().local_name().to_owned())
        .collect();
    assert_eq!(names, ["int", "boolean", "token"]);
    no(&s, "<l>1 2 3 4</l>", "cvc-datatype-valid");
    no(&s, "<l>1 x</l>", "cvc-datatype-valid");
    ok(&s, "<e/>");
    ok(&s, "<u>all</u>");
    no(&s, "<u>-1</u>", "cvc-datatype-valid");
    bad("<xs:simpleType name='a'><xs:list itemType='xs:NMTOKENS'/></xs:simpleType>", "cos-st-restricts.2.1");
    bad("<xs:simpleType name='a'><xs:list/></xs:simpleType>", "src-simple-type.3");
    bad("<xs:simpleType name='a'><xs:union/></xs:simpleType>", "src-union-memberTypes-or-simpleTypes");
    bad("<xs:simpleType name='a'><xs:union memberTypes='a'/></xs:simpleType>", "cos-st-restricts.3.3");
    bad(
        "<xs:simpleType name='a'><xs:restriction base='b'/></xs:simpleType><xs:simpleType name='b'><xs:restriction base='a'/></xs:simpleType>",
        "st-props-correct.2",
    );
    bad("<xs:simpleType name='a'><xs:restriction base='xs:anySimpleType'/></xs:simpleType>", "cos-st-restricts.1.1");
    bad(
        "<xs:simpleType name='a' final='list'><xs:restriction base='xs:int'/></xs:simpleType><xs:simpleType name='b'><xs:list itemType='a'/></xs:simpleType>",
        "cos-st-restricts.2.3.1.1",
    );
    bad(
        "<xs:simpleType name='a' final='#all'><xs:restriction base='xs:int'/></xs:simpleType><xs:simpleType name='b'><xs:restriction base='a'/></xs:simpleType>",
        "st-props-correct.3",
    );
}
