//! Many small cases: whether a schema, or a document, is valid.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::{doc, wrap};
use nimloth_xsd::{Schema, ValidationOptions};
const XSI: &str = "xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xmlns:xs='http://www.w3.org/2001/XMLSchema'";

fn simple(body: &str) -> String {
    format!("<xs:element name='r'><xs:simpleType>{body}</xs:simpleType></xs:element>")
}
fn res(base: &str, f: &str) -> String {
    simple(&format!("<xs:restriction base='{base}'>{f}</xs:restriction>"))
}
fn ct(body: &str) -> String {
    format!("<xs:element name='r'><xs:complexType>{body}</xs:complexType></xs:element>")
}

/// Whether the schema is valid, and the document too unless it is empty.
fn decide(schema: &str, document: &str) -> (bool, String) {
    let text = if schema.starts_with("<xs:schema") { schema.to_owned() } else { wrap(schema) };
    let schema = match Schema::parse(&text) {
        Ok(schema) => schema,
        Err(e) => return (false, format!("schema: {e}")),
    };
    if document.is_empty() {
        return (true, String::new());
    }
    let document = doc(&document.replacen("<r", &format!("<r {XSI}"), 1));
    let result = schema.assess(&document, &ValidationOptions::default()).unwrap();
    let violations: Vec<String> = result.violations().iter().map(ToString::to_string).collect();
    (result.is_valid(), violations.join("; "))
}

#[derive(Default)]
struct Table(Vec<String>);

impl Table {
    fn check(&mut self, schema: &str, document: &str, expected: bool) {
        let (valid, why) = decide(schema, document);
        if std::env::var("NIMLOTH_SHOW").is_ok() && !expected && !valid {
            println!("no: {}", why.chars().take(170).collect::<String>());
        }
        if valid != expected {
            self.0.push(format!("expected {expected}: {schema}\n   {document}\n   {why}"));
        }
    }

    #[track_caller]
    fn finish(self) {
        assert!(self.0.is_empty(), "{} mismatches\n{}", self.0.len(), self.0.join("\n"));
    }
}

#[test]
fn cases() {
    let mut table = Table::default();
    let mut t = |schema: String, document: &str, expected: bool| table.check(&schema, document, expected);
    // Datatypes
    for (ty, v, w) in [
        ("xs:dateTime", "2000-01-01T24:00:00", true),
        ("xs:dateTime", "2000-01-01T24:00:01", false),
        ("xs:dateTime", "0000-01-01T00:00:00", true),
        ("xs:dateTime", "-0001-02-29T00:00:00", false),
        ("xs:dateTime", "-0004-02-29T00:00:00", true),
        ("xs:date", "0000-02-29", true),
        ("xs:date", "2001-02-29", false),
        ("xs:date", "12000-01-01", true),
        ("xs:date", "01200-01-01", false),
        ("xs:date", "2000-01-01+14:00", true),
        ("xs:date", "2000-01-01+14:01", false),
        ("xs:time", "24:00:00", true),
        ("xs:time", "12:60:00", false),
        ("xs:gMonthDay", "--02-29", true),
        ("xs:gMonthDay", "--02-30", false),
        ("xs:gDay", "---31Z", true),
        ("xs:gMonth", "--13", false),
        ("xs:gMonth", "--12--", false),
        ("xs:gYear", "-0000", true),
        ("xs:gYearMonth", "2000-13", false),
        ("xs:duration", "P", false),
        ("xs:duration", "PT", false),
        ("xs:duration", "P1YT", false),
        ("xs:duration", "-P1Y2M3DT4H5M6.7S", true),
        ("xs:duration", "P1.5D", false),
        ("xs:dayTimeDuration", "P1Y", false),
        ("xs:yearMonthDuration", "P1D", false),
        ("xs:yearMonthDuration", "P1Y2M", true),
        ("xs:dateTimeStamp", "2000-01-01T00:00:00", false),
        ("xs:dateTimeStamp", "2000-01-01T00:00:00Z", true),
        ("xs:float", "+INF", true),
        ("xs:float", "INF", true),
        ("xs:float", "inf", false),
        ("xs:float", "1e400", true),
        ("xs:double", "-0E0", true),
        ("xs:double", "1.", true),
        ("xs:double", ".", false),
        ("xs:decimal", "1e3", false),
        ("xs:decimal", ".5", true),
        ("xs:decimal", "+5.", true),
        ("xs:integer", "1.0", false),
        ("xs:integer", "-0", true),
        ("xs:nonNegativeInteger", "-0", true),
        ("xs:negativeInteger", "0", false),
        ("xs:unsignedLong", "18446744073709551615", true),
        ("xs:unsignedLong", "18446744073709551616", false),
        ("xs:byte", "-129", false),
        ("xs:boolean", "TRUE", false),
        ("xs:boolean", " 1 ", true),
        ("xs:hexBinary", "abc", false),
        ("xs:hexBinary", "", true),
        ("xs:base64Binary", "YQ==", true),
        ("xs:base64Binary", "YR==", false),
        ("xs:base64Binary", "Y Q = =", true),
        ("xs:base64Binary", "YQ=", false),
        ("xs:language", "en-US", true),
        ("xs:language", "en_US", false),
        ("xs:language", "toolongtag", false),
        ("xs:Name", "a:b", true),
        ("xs:NCName", "a:b", false),
        ("xs:NMTOKEN", "-a", true),
        ("xs:NMTOKENS", "", false),
        ("xs:Name", "1a", false),
        ("xs:anyURI", "a b", true),
        ("xs:anyURI", "", true),
        ("xs:token", "  a   b ", true),
        ("xs:normalizedString", "a\tb", true),
        ("xs:ENTITY", "e", false),
        ("xs:IDREF", "e", false),
        ("xs:ID", "e", false),
        ("xs:QName", "p:e", false),
    ] {
        t(format!("<xs:element name='r' type='{ty}'/>"), &format!("<r>{v}</r>"), w);
    }
    // Patterns
    for (p, v, w) in [
        (r"\i\c*", "a:1", true),
        ("[a-z-[aeiou]]+", "bcd", true),
        ("[a-z-[aeiou]]+", "bad", false),
        (r"\p{IsBasicLatin}*", "abé", false),
        (r"\p{IsGreek}", "α", true),
        ("a|b", "ab", false),
        ("^a$", "a", false),
        ("^a$", "^a$", true),
        (".", "\n", false),
        (r"[\-a]", "-", true),
        ("a{2,}", "a", false),
        (r"\p{Lu}\P{Lu}", "Ab", true),
        ("(a", "a", false),
        ("a{2,1}", "aa", false),
        ("", "", true),
        ("", "a", false),
        (r"\d", "٣", true),
        ("[^a-c]", "d", true),
        ("[a-]", "-", true),
        ("(a|)", "", true),
        (r"\w", "_", false),
        (r"[\i-[:]][\c-[:]]*", "a:b", false),
        ("a?{2}", "a", false),
    ] {
        t(res("xs:string", &format!("<xs:pattern value='{p}'/>")), &format!("<r>{v}</r>"), w);
    }
    // Facets
    t(res("xs:string", "<xs:length value='2'/>"), "<r>😀é</r>", true);
    t(res("xs:string", "<xs:length value='2'/><xs:maxLength value='1'/>"), "", false);
    t(res("xs:string", "<xs:length value='2'/><xs:minLength value='1'/>"), "", false);
    t(res("xs:string", "<xs:minLength value='3'/><xs:maxLength value='2'/>"), "", false);
    t(res("xs:string", "<xs:length value='-1'/>"), "", false);
    t(res("xs:string", "<xs:length value='1'/><xs:length value='1'/>"), "", false);
    t(res("xs:hexBinary", "<xs:length value='2'/>"), "<r>abcd</r>", true);
    t(res("xs:base64Binary", "<xs:length value='2'/>"), "<r>YWI=</r>", true);
    t(res("xs:NMTOKENS", "<xs:length value='2'/>"), "<r>abcd a</r>", true);
    t(res("xs:int", "<xs:minInclusive value='3'/><xs:minExclusive value='3'/>"), "", false);
    t(res("xs:int", "<xs:minExclusive value='3'/><xs:maxExclusive value='3'/>"), "", true);
    t(res("xs:int", "<xs:minExclusive value='4'/><xs:maxExclusive value='3'/>"), "", false);
    t(res("xs:int", "<xs:minExclusive value='3'/><xs:maxInclusive value='3'/>"), "", false);
    t(res("xs:int", "<xs:maxInclusive value='99999999999'/>"), "", false);
    t(res("xs:int", "<xs:length value='3'/>"), "", false);
    t(res("xs:string", "<xs:maxInclusive value='3'/>"), "", false);
    t(res("xs:decimal", "<xs:totalDigits value='3'/><xs:fractionDigits value='4'/>"), "", false);
    t(res("xs:decimal", "<xs:totalDigits value='0'/>"), "", false);
    t(res("xs:decimal", "<xs:totalDigits value='3'/>"), "<r>00012.3000</r>", true);
    t(res("xs:decimal", "<xs:totalDigits value='2'/>"), "<r>0.001</r>", false);
    t(res("xs:integer", "<xs:fractionDigits value='1'/>"), "", false);
    t(res("xs:integer", "<xs:fractionDigits value='0'/>"), "", true);
    t(res("xs:float", "<xs:minInclusive value='NaN'/>"), "<r>1</r>", false);
    t(res("xs:float", "<xs:enumeration value='NaN'/>"), "<r>NaN</r>", true);
    t(res("xs:float", "<xs:enumeration value='0'/>"), "<r>-0</r>", true);
    t(res("xs:duration", "<xs:minInclusive value='P1M'/>"), "<r>P30D</r>", false);
    t(res("xs:duration", "<xs:minInclusive value='P1M'/>"), "<r>P31D</r>", false);
    t(res("xs:duration", "<xs:minInclusive value='P1M'/>"), "<r>P32D</r>", true);
    t(res("xs:dateTime", "<xs:maxInclusive value='2000-01-01T12:00:00Z'/>"), "<r>2000-01-01T12:00:00</r>", false);
    t(res("xs:dateTime", "<xs:maxInclusive value='2000-01-01T12:00:00Z'/>"), "<r>1999-12-31T00:00:00</r>", true);
    t(res("xs:date", "<xs:explicitTimezone value='prohibited'/>"), "<r>2000-01-01Z</r>", false);
    t(res("xs:dateTimeStamp", "<xs:explicitTimezone value='optional'/>"), "", false);
    t(res("xs:string", "<xs:whiteSpace value='collapse'/><xs:enumeration value='a b'/>"), "<r> a  b </r>", true);
    t(res("xs:token", "<xs:whiteSpace value='preserve'/>"), "", false);
    t(res("xs:int", "<xs:whiteSpace value='collapse' fixed='true'/>"), "", true);
    t(res("xs:boolean", "<xs:enumeration value='1'/>"), "", false);
    t(res("xs:boolean", "<xs:pattern value='[01]'/>"), "<r>true</r>", false);
    for (first, second, w) in [
        ("<xs:length value='2'/>", "<xs:minLength value='1'/>", false),
        ("<xs:minLength value='1'/>", "<xs:length value='2'/>", true),
        ("<xs:maxLength value='3'/>", "<xs:length value='2'/><xs:maxLength value='2'/>", false),
        ("<xs:maxLength value='1'/>", "<xs:length value='2'/>", false),
    ] {
        t(
            simple(&format!(
                "<xs:restriction><xs:simpleType><xs:restriction base='xs:string'>{first}</xs:restriction></xs:simpleType>{second}</xs:restriction>"
            )),
            "",
            w,
        );
    }
    t(
        simple(
            "<xs:restriction><xs:simpleType><xs:restriction base='xs:string'><xs:minLength value='1'/></xs:restriction></xs:simpleType><xs:length value='2'/><xs:minLength value='1'/></xs:restriction>",
        ),
        "<r>ab</r>",
        true,
    );
    t(
        simple(
            "<xs:restriction><xs:simpleType><xs:union memberTypes='xs:int xs:string'/></xs:simpleType><xs:whiteSpace value='collapse'/></xs:restriction>",
        ),
        "",
        false,
    );
    t(res("xs:QName", "<xs:length value='1'/>"), "<r>abc</r>", true);
    t(res("xs:NOTATION", ""), "", false);
    t("<xs:notation name='gif' public='g'/><xs:element name='r'><xs:simpleType><xs:restriction base='xs:NOTATION'><xs:enumeration value='gif'/></xs:restriction></xs:simpleType></xs:element>".into(), "<r>gif</r>", true);
    t(simple("<xs:list itemType='xs:NMTOKENS'/>"), "", false);
    t(
        simple("<xs:list><xs:simpleType><xs:restriction base='xs:int'/></xs:simpleType></xs:list>"),
        "<r>1\n 2</r>",
        true,
    );
    t(
        simple("<xs:list itemType='xs:int'><xs:simpleType><xs:restriction base='xs:int'/></xs:simpleType></xs:list>"),
        "",
        false,
    );
    t(simple("<xs:union memberTypes='xs:NMTOKENS xs:int'/>"), "<r>a b</r>", true);
    t(
        simple(
            "<xs:restriction base='xs:int'><xs:simpleType><xs:restriction base='xs:int'/></xs:simpleType></xs:restriction>",
        ),
        "",
        false,
    );
    t(simple("<xs:restriction/>"), "", false);
    t(simple(""), "", false);
    // Structures
    t(ct("<xs:sequence minOccurs='2' maxOccurs='1'/>"), "", false);
    t(ct("<xs:sequence><xs:element name='a' minOccurs='0' maxOccurs='0'/></xs:sequence>"), "<r/>", true);
    t(ct("<xs:sequence/>"), "<r> </r>", false);
    t(ct(""), "<r> </r>", false);
    t(ct(""), "<r><!--c--><?p?></r>", true);
    t(ct("<xs:sequence><xs:element name='a'/></xs:sequence>"), "<r><![CDATA[ ]]><a/></r>", true);
    t(ct("<xs:sequence><xs:element name='a'/></xs:sequence>"), "<r>x<a/></r>", false);
    t(ct("<xs:sequence><xs:element name='a'/><xs:element name='a' type='xs:int'/></xs:sequence>"), "", false);
    t(
        ct("<xs:sequence><xs:element name='a' type='xs:int'/><xs:element name='a' type='xs:int'/></xs:sequence>"),
        "<r><a>1</a><a>2</a></r>",
        true,
    );
    t(ct("<xs:all><xs:element name='a'/><xs:element name='a'/></xs:all>"), "", false);
    t(
        ct("<xs:all><xs:element name='a' maxOccurs='2'/><xs:any namespace='##other' processContents='lax'/></xs:all>"),
        "<r><a/><b xmlns='u'/><a/></r>",
        true,
    );
    t(ct("<xs:all minOccurs='0'><xs:element name='a'/></xs:all>"), "<r/>", true);
    t(ct("<xs:attribute name='a'/><xs:attribute name='a'/>"), "", false);
    t(ct("<xs:attribute name='xmlns'/>"), "", false);
    t(ct("<xs:attribute name='a' type='xs:ID'/><xs:attribute name='b' type='xs:ID'/>"), "<r a='x' b='y'/>", true);
    t(ct("<xs:attribute name='a' type='xs:ID'/><xs:attribute name='b' type='xs:ID'/>"), "<r a='x' b='x'/>", true);
    t(ct("<xs:attribute name='a' type='xs:ID' default='q'/>"), "<r/>", true);
    t(ct("<xs:attribute name='a' use='required' default='q'/>"), "", false);
    t(ct("<xs:attribute name='a' use='prohibited' fixed='q'/>"), "", false);
    t(ct("<xs:attribute name='a' default='q' fixed='q'/>"), "", false);
    t(ct("<xs:attribute name='a' type='xs:int' fixed='1'/>"), "<r a=' 01 '/>", true);
    t(ct("<xs:attribute name='a' type='xs:int' default='x'/>"), "", false);
    t(ct("<xs:attribute ref='xml:lang'/>"), "", false); // needs an import
    t(
        format!(
            "<xs:import namespace='http://www.w3.org/XML/1998/namespace'/>{}",
            ct("<xs:attribute ref='xml:lang'/>")
        ),
        "<r xml:lang='en'/>",
        true,
    );
    t(
        format!(
            "<xs:import namespace='http://www.w3.org/XML/1998/namespace'/>{}",
            ct("<xs:attribute ref='xml:space'/>")
        ),
        "<r xml:space='x'/>",
        false,
    );
    t(ct("<xs:anyAttribute namespace='##local' processContents='strict'/>"), "<r a='1'/>", false);
    t(ct("<xs:anyAttribute namespace='##local' processContents='lax'/>"), "<r a='1'/>", true);
    t(ct("<xs:anyAttribute notQName='a' processContents='skip'/>"), "<r a='1'/>", false);
    t(ct("<xs:anyAttribute notQName='##defined' processContents='skip'/>"), "<r b='1'/>", true);
    t(ct("<xs:sequence><xs:any notNamespace='##local' processContents='skip'/></xs:sequence>"), "<r><a/></r>", false);
    t(ct("<xs:sequence><xs:any namespace='##any' notNamespace='##local'/></xs:sequence>"), "", false);
    t(ct("<xs:sequence><xs:any processContents='skip'/></xs:sequence>"), "<r><r>x</r></r>", true);
    t(ct("<xs:sequence><xs:any processContents='strict'/></xs:sequence>"), "<r><z/></r>", false);
    t(
        ct(
            "<xs:openContent><xs:any processContents='skip'/></xs:openContent><xs:sequence><xs:element name='a'/></xs:sequence>",
        ),
        "<r><x/><a/><y/></r>",
        true,
    );
    t(
        ct(
            "<xs:openContent mode='suffix'><xs:any processContents='skip'/></xs:openContent><xs:sequence><xs:element name='a'/></xs:sequence>",
        ),
        "<r><x/><a/></r>",
        false,
    );
    t(ct("<xs:openContent><xs:any processContents='skip'/></xs:openContent>"), "<r><x/></r>", true);
    t(
        ct("<xs:simpleContent><xs:extension base='xs:int'><xs:attribute name='a'/></xs:extension></xs:simpleContent>"),
        "<r a=''> 3 </r>",
        true,
    );
    t(ct("<xs:simpleContent><xs:restriction base='xs:int'/></xs:simpleContent>"), "", false);
    t(ct("<xs:complexContent><xs:extension base='xs:int'/></xs:complexContent>"), "", false);
    t(
        ct(
            "<xs:complexContent><xs:restriction base='xs:anyType'><xs:sequence><xs:element name='a'/></xs:sequence></xs:restriction></xs:complexContent>",
        ),
        "<r><a/></r>",
        true,
    );
    t(
        ct(
            "<xs:complexContent><xs:extension base='xs:anyType'><xs:sequence><xs:element name='a'/></xs:sequence></xs:extension></xs:complexContent>",
        ),
        "",
        false,
    );
    t(
        ct("<xs:complexContent mixed='true'><xs:extension base='xs:anyType'/></xs:complexContent>"),
        "<r>x<a/></r>",
        true,
    );
    t(ct("<xs:assert test='@a'/><xs:attribute name='a'/>"), "", false);
    t(ct("<xs:attribute name='a'/><xs:assert test='@a = &apos;x&apos;'/>"), "<r a='x'/>", true);
    t(ct("<xs:assert test='1 +'/>"), "", false);
    t(ct("<xs:assert test='$x'/>"), "", false);
    t(
        ct(
            "<xs:sequence><xs:element name='a' type='xs:int' maxOccurs='3'/></xs:sequence><xs:assert test='sum(a) = 6 and a[1] instance of element(a, xs:int)'/>",
        ),
        "<r><a>1</a><a>2</a><a>3</a></r>",
        true,
    );
    // Substitution, abstract, block
    let sub = |h: &str, m: &str| {
        format!(
            "<xs:element name='h' {h}/><xs:element name='m' substitutionGroup='h' {m}/>{}",
            ct("<xs:sequence><xs:element ref='h'/></xs:sequence>")
        )
    };
    t(sub("abstract='true'", ""), "<r><h/></r>", false);
    t(sub("abstract='true'", ""), "<r><m/></r>", true);
    t(sub("block='substitution'", ""), "<r><m/></r>", false);
    t(sub("type='xs:int' block='restriction'", "type='xs:byte'"), "<r><m>1</m></r>", false);
    t(sub("type='xs:int' final='restriction'", "type='xs:byte'"), "", false);
    t(sub("type='xs:int'", "type='xs:string'"), "", false);
    t(sub("type='xs:int' final='#all'", ""), "", true);
    t("<xs:element name='a' substitutionGroup='b'/><xs:element name='b' substitutionGroup='a'/>".into(), "", false);
    t(
        format!(
            "<xs:complexType name='t' abstract='true'/><xs:complexType name='u'><xs:complexContent><xs:extension base='t'/></xs:complexContent></xs:complexType>{}",
            "<xs:element name='r' type='t'/>"
        ),
        "<r/>",
        false,
    );
    t(
        format!(
            "<xs:complexType name='t' abstract='true'/><xs:complexType name='u'><xs:complexContent><xs:extension base='t'/></xs:complexContent></xs:complexType>{}",
            "<xs:element name='r' type='t'/>"
        ),
        "<r xsi:type='u'/>",
        true,
    );
    t(
        "<xs:complexType name='t'><xs:complexContent><xs:extension base='t'/></xs:complexContent></xs:complexType>"
            .into(),
        "",
        false,
    );
    t("<xs:element name='r'/><xs:element name='r'/>".into(), "", false);
    t(
        "<xs:complexType name='r'/><xs:simpleType name='r'><xs:restriction base='xs:int'/></xs:simpleType>".into(),
        "",
        false,
    );
    t("<xs:element name='r' type='xs:int'><xs:simpleType><xs:restriction base='xs:int'/></xs:simpleType></xs:element>".into(), "", false);
    t("<xs:element name='r' default='x' type='xs:ID'/>".into(), "", true);
    t("<xs:element name='r' default='x'><xs:complexType><xs:sequence><xs:element name='a'/></xs:sequence></xs:complexType></xs:element>".into(), "", false);
    t("<xs:element name='r' default='x'><xs:complexType mixed='true'><xs:sequence><xs:element name='a' minOccurs='0'/></xs:sequence></xs:complexType></xs:element>".into(), "<r/>", true);
    t("<xs:element name='r' fixed='x'><xs:complexType mixed='true'><xs:sequence><xs:element name='a' minOccurs='0'/></xs:sequence></xs:complexType></xs:element>".into(), "<r>x<a/></r>", false);
    // Type alternatives
    let alt = "<xs:complexType name='b'><xs:attribute name='k'/></xs:complexType><xs:complexType name='c'><xs:complexContent><xs:extension base='b'><xs:sequence><xs:element name='x'/></xs:sequence></xs:extension></xs:complexContent></xs:complexType>";
    t(
        format!(
            "{alt}<xs:element name='r' type='b'><xs:alternative test='@k=1' type='c'/><xs:alternative type='xs:error'/></xs:element>"
        ),
        "<r k='1'><x/></r>",
        true,
    );
    t(
        format!(
            "{alt}<xs:element name='r' type='b'><xs:alternative test='@k=1' type='c'/><xs:alternative type='xs:error'/></xs:element>"
        ),
        "<r k='2'/>",
        false,
    );
    t(
        format!(
            "{alt}<xs:element name='r' type='b'><xs:alternative type='c'/><xs:alternative test='@k=1' type='c'/></xs:element>"
        ),
        "",
        false,
    );
    t(
        format!("{alt}<xs:element name='r' type='b'><xs:alternative test='@k=1' type='xs:int'/></xs:element>"),
        "",
        false,
    );
    t(format!("{alt}<xs:element name='r' type='b'><xs:alternative test='x' type='c'/></xs:element>"), "<r/>", true);
    // Schema document syntax
    t("<xs:element/>".into(), "", false);
    t("<xs:element name='a b'/>".into(), "", false);
    t("<xs:element name='a' foo='1'/>".into(), "", false);
    t("<xs:element name='a' xmlns:q='urn:q' q:foo='1'/>".into(), "", true);
    t("<xs:element name='a' xs:foo='1'/>".into(), "", false);
    t("<xs:element name='a' minOccurs='1'/>".into(), "", false);
    t("<xs:element name='a' id='x'/><xs:element name='b' id='x'/>".into(), "", false);
    t("text".into(), "", false);
    t(
        "<xs:annotation><xs:documentation>a<b/></xs:documentation><xs:appinfo source='x'/></xs:annotation>".into(),
        "",
        true,
    );
    t("<xs:element name='a'><xs:annotation/><xs:annotation/></xs:element>".into(), "", false);
    t("<xs:foo/>".into(), "", false);
    t("<xs:element name='a'/><xs:include schemaLocation='x'/>".into(), "", false);
    t("<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' targetNamespace=''/>".into(), "", false);
    t(
        "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' version='1' xml:lang='en' finalDefault='#all'/>".into(),
        "",
        true,
    );
    table.finish();
}

/// A base type `b`, and an element `r` whose type restricts or extends it.
fn derived(base: &str, method: &str, own: &str) -> String {
    format!(
        "<xs:element name='g'/><xs:attribute name='ga' type='xs:int'/><xs:complexType name='b'>{base}</xs:complexType>
         <xs:element name='r'><xs:complexType><xs:complexContent><xs:{method} base='b'>{own}</xs:{method}></xs:complexContent></xs:complexType></xs:element>"
    )
}

#[test]
fn derivations() {
    let mut table = Table::default();
    let mut seq = |base: &str, own: &str, expected: bool| {
        let s = |x: &str| format!("<xs:sequence>{x}</xs:sequence>");
        table.check(&derived(&s(base), "restriction", &s(own)), "", expected);
    };
    let e = |name: &str, rest: &str| format!("<xs:element name='{name}' {rest}/>");
    seq(&e("a", "minOccurs='0'"), "", true);
    seq(&e("a", ""), "", false);
    seq(&e("a", "maxOccurs='5'"), &e("a", "minOccurs='2' maxOccurs='3'"), true);
    seq(&e("a", "maxOccurs='5'"), &format!("{}{}", e("a", ""), e("a", "maxOccurs='4'")), true);
    seq(&e("a", "maxOccurs='5'"), &format!("{}{}", e("a", ""), e("a", "maxOccurs='5'")), false);
    seq(&e("a", "type='xs:int'"), &e("a", "type='xs:byte'"), true);
    seq(&e("a", "type='xs:int'"), &e("a", "type='xs:string'"), false);
    seq(&e("a", "nillable='true'"), &e("a", ""), true);
    seq(&e("a", ""), &e("a", "nillable='true'"), false);
    seq(&e("a", "fixed='1'"), &e("a", ""), false);
    seq(&e("a", "fixed='1'"), &e("a", "fixed='1'"), true);
    seq(&e("a", "default='1'"), &e("a", "default='2'"), true);
    seq(&e("a", "block='extension'"), &e("a", ""), false);
    seq(&e("a", ""), &e("a", "block='extension'"), true);
    seq("<xs:any processContents='lax'/>", &e("a", ""), true);
    seq("<xs:any processContents='skip'/>", &e("a", ""), true);
    seq("<xs:any/>", &e("a", ""), false);
    seq("<xs:any/>", "<xs:element ref='g'/>", true);
    seq("<xs:any namespace='##other'/>", "<xs:element ref='g'/>", false);
    seq("<xs:any namespace='u v'/>", "<xs:any namespace='u'/>", true);
    seq("<xs:any namespace='u'/>", "<xs:any namespace='u v'/>", false);
    seq("<xs:any/>", "<xs:any processContents='lax'/>", false);
    seq("<xs:any processContents='lax'/>", "<xs:any/>", true);
    seq("<xs:any notQName='a'/>", "<xs:any/>", false);
    seq("<xs:any/>", "<xs:any notQName='a'/>", true);
    seq("<xs:element ref='g'/>", "<xs:element ref='g'/>", true);
    let choice = format!("<xs:choice>{}{}</xs:choice>", e("a", ""), e("b", ""));
    seq(&choice, &e("b", ""), true);
    seq(&e("b", ""), &choice, false);
    seq(&format!("{}{}", e("a", "minOccurs='0'"), e("b", "")), &e("b", ""), true);

    let mut att = |base: &str, own: &str, expected: bool| {
        table.check(&derived(base, "restriction", own), "", expected);
    };
    let a = |rest: &str| format!("<xs:attribute name='a' {rest}/>");
    att(&a(""), &a("use='required'"), true);
    att(&a("use='required'"), &a(""), false);
    att(&a("use='required'"), &a("use='prohibited'"), false);
    att(&a("type='xs:int'"), &a("type='xs:string'"), false);
    att(&a("fixed='1'"), &a(""), false);
    att(&a("default='1'"), &a("fixed='2'"), true);
    att("", &a(""), false);
    att("<xs:anyAttribute processContents='lax'/>", &a(""), true);
    att("<xs:anyAttribute processContents='lax'/>", "<xs:attribute ref='ga'/>", true);
    att("<xs:anyAttribute processContents='lax'/>", "<xs:attribute name='ga' type='xs:string'/>", false);
    att("<xs:anyAttribute/>", &a(""), false);
    att("<xs:anyAttribute namespace='u'/>", "<xs:anyAttribute/>", false);
    att("<xs:anyAttribute/>", "<xs:anyAttribute namespace='u'/>", true);
    att("", "<xs:anyAttribute/>", false);

    let mut ext = |base: &str, own: &str, document: &str, expected: bool| {
        table.check(&derived(base, "extension", own), document, expected);
    };
    let s = |x: &str| format!("<xs:sequence>{x}</xs:sequence>");
    let all = |x: &str| format!("<xs:all>{x}</xs:all>");
    ext(&s(&e("a", "")), &s(&e("b", "")), "<r><a/><b/></r>", true);
    ext(&s(&e("a", "")), &s(&e("b", "")), "<r><b/><a/></r>", false);
    ext(&s(&e("a", "")), &s(&e("a", "")), "<r><a/><a/></r>", true);
    ext(&s(&e("a", "minOccurs='0'")), &s(&e("a", "")), "", false);
    ext(&all(&e("a", "")), &all(&e("b", "")), "<r><b/><a/></r>", true);
    ext(&all(&e("a", "")), &s(&e("b", "")), "", false);
    ext(&s(&e("a", "")), &all(&e("b", "")), "", false);
    ext("", &all(&e("b", "")), "<r><b/></r>", true);
    ext(&all(&e("a", "")), "", "<r><a/></r>", true);
    ext(&a(""), &a(""), "", false);
    ext(&a(""), "<xs:attribute name='b'/>", "<r a='' b=''/>", true);
    ext(&s(&e("a", "type='xs:int'")), &s(&e("a", "type='xs:string'")), "", false);
    let open = |mode: &str, ns: &str| {
        format!("<xs:openContent mode='{mode}'><xs:any namespace='{ns}' processContents='skip'/></xs:openContent>")
    };
    ext(
        &format!("{}{}", open("interleave", "u"), s(&e("a", ""))),
        &s(&e("b", "")),
        "<r><x xmlns='u'/><a/><x xmlns='u'/><b/></r>",
        true,
    );
    ext(&format!("{}{}", open("interleave", "u"), s("")), &format!("{}{}", open("suffix", "v"), s("")), "", false);
    ext(
        &format!("{}{}", open("suffix", "u"), s(&e("a", ""))),
        &format!("{}{}", open("interleave", "v"), s("")),
        "<r><x xmlns='v'/><a/><x xmlns='u'/></r>",
        true,
    );
    ext(&format!("{}{}", open("suffix", "u"), s("")), "<xs:openContent mode='none'/>", "<r><x xmlns='u'/></r>", true);
    table.finish();
}

#[test]
fn identity_paths() {
    let mut table = Table::default();
    let mut path = |selector: &str, field: &str, expected: bool| {
        let s = format!(
            "<xs:element name='r'><xs:unique name='u'><xs:selector xpath='{selector}'/><xs:field xpath='{field}'/></xs:unique></xs:element>"
        );
        table.check(&s, "", expected);
    };
    for (selector, expected) in [
        ("a", true),
        (".", true),
        ("./a", true),
        (".//a", true),
        (" .//a / b ", true),
        ("a|b", true),
        ("*", true),
        ("xs:*", true),
        ("child::a", true),
        ("//a", false),
        ("/a", false),
        ("a//b", false),
        ("@a", false),
        ("a[1]", false),
        ("..", false),
        ("", false),
        ("a|", false),
        ("q:a", false),
        ("attribute::a", false),
        ("self::a", false),
        ("a/.", true),
        (".//.", true),
        ("text()", false),
        ("*:a", false),
    ] {
        path(selector, "@x", expected);
    }
    for (field, expected) in [
        ("@a", true),
        ("a/@b", true),
        ("@*", true),
        ("@xs:*", true),
        (".//@a", true),
        ("attribute::a", true),
        ("@a/b", false),
        (".", true),
        (".//a|@b", true),
        ("a/b/c", true),
        ("a and b", false),
        ("child::a/attribute::b", true),
        ("@ a", true),
    ] {
        path("a", field, expected);
    }
    let keys = |constraints: &str| {
        format!(
            "<xs:element name='r'><xs:complexType><xs:sequence><xs:element name='p' maxOccurs='9'><xs:complexType><xs:sequence>
               <xs:element name='k' type='xs:int' minOccurs='0' maxOccurs='9'/><xs:element name='f' type='xs:int' minOccurs='0' maxOccurs='9'/>
             </xs:sequence></xs:complexType><xs:key name='k'><xs:selector xpath='k'/><xs:field xpath='.'/></xs:key></xs:element></xs:sequence></xs:complexType>{constraints}</xs:element>"
        )
    };
    let reference = "<xs:keyref name='q' refer='k'><xs:selector xpath='p/f'/><xs:field xpath='.'/></xs:keyref>";
    // Keys of descendants are visible, unless they conflict.
    table.check(&keys(reference), "<r><p><k>1</k></p><p><f>1</f></p></r>", true);
    table.check(&keys(reference), "<r><p><k>1</k></p><p><f>2</f></p></r>", false);
    table.check(&keys(reference), "<r><p><k>1</k></p><p><k>1</k><f>1</f></p></r>", false);
    table.check(&keys(reference), "<r><p><k>1</k><k>1</k></p></r>", false);
    table.check(
        &keys("<xs:keyref name='q' refer='z'><xs:selector xpath='p/f'/><xs:field xpath='.'/></xs:keyref>"),
        "",
        false,
    );
    table.check(&keys("<xs:keyref name='q' refer='k'><xs:selector xpath='p/f'/><xs:field xpath='.'/><xs:field xpath='@a'/></xs:keyref>"), "", false);
    table.check(&keys("<xs:unique name='k'><xs:selector xpath='p/f'/><xs:field xpath='.'/></xs:unique>"), "", false);
    table.check(&keys("<xs:unique ref='k'/>"), "", false);
    table.check(&keys("<xs:key ref='k' name='v'/>"), "", false);
    table.finish();
}

#[test]
fn alternatives_and_inheritance() {
    let mut table = Table::default();
    let s = "<xs:complexType name='b'><xs:sequence><xs:element name='c' minOccurs='0' type='b'><xs:alternative test='@lang = \"de\"' type='d'/></xs:element></xs:sequence><xs:attribute name='lang' inheritable='true'/><xs:attribute name='own'/></xs:complexType>
         <xs:complexType name='d'><xs:complexContent><xs:restriction base='b'><xs:sequence/><xs:attribute name='own' use='required'/></xs:restriction></xs:complexContent></xs:complexType>
         <xs:element name='r' type='b'/>";
    table.check(s, "<r><c/></r>", true);
    table.check(s, "<r lang='de'><c/></r>", false);
    table.check(s, "<r lang='de'><c own=''/></r>", true);
    table.check(s, "<r lang='de'><c lang='en'/></r>", true);
    table.check(s, "<r own='de'><c lang='de'/></r>", false);
    let t = |test: &str| {
        format!(
            "<xs:complexType name='b'><xs:attribute name='k'/></xs:complexType><xs:element name='r' type='b'><xs:alternative test='{test}' type='xs:error'/></xs:element>"
        )
    };
    // Attributes are untyped, and there is nothing but the attributes.
    table.check(&t("@k &lt; 10"), "<r k='9'/>", false);
    table.check(&t("@k &lt; 10"), "<r k='x'/>", true);
    table.check(&t("exists(..) or exists(node())"), "<r k='x'/>", true);
    table.check(&t("count(@*) = 2"), "<r k='x'/>", true);
    table.check(&t("$value"), "", false);
    table.check(&t("error()"), "<r/>", true);
    table.check(&t("position() = last()"), "<r/>", false);
    table.check(&t("xs:date(@k) = xs:date(\"2000-01-01\")"), "<r k='2000-01-01'/>", false);
    table.finish();
}
