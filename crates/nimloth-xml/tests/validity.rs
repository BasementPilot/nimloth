//! Validation against DTDs: the validity constraints of XML 1.0.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use nimloth_xdm::Result;
use nimloth_xml::{DtdValidation, ParseOptions, ResourceResolver, parse_str, serialize_node, validate_document};

/// One external entity for every URI.
struct Entity(&'static str);

impl ResourceResolver for Entity {
    fn load(&self, uri: &str, _: Option<&str>) -> Result<Option<Vec<u8>>> {
        Ok((!uri.contains("missing")).then(|| self.0.as_bytes().to_vec()))
    }
}

fn validate(text: &str) -> DtdValidation {
    validate_document(text.as_bytes(), &ParseOptions::default(), 100).unwrap_or_else(|e| panic!("{e}: {text}"))
}

/// Validates with the external subset `dtd`.
fn validate_with(dtd: &'static str, text: &str) -> DtdValidation {
    let options = ParseOptions::default().resolver(Some(Arc::new(Entity(dtd))));
    validate_document(text.as_bytes(), &options, 100).unwrap_or_else(|e| panic!("{e}: {text}"))
}

fn constraints(validation: &DtdValidation) -> String {
    validation.violations().iter().map(|v| v.constraint).collect::<Vec<_>>().join(", ")
}

#[track_caller]
fn check(declarations: &str, content: &str, expected: &str) {
    let text = format!("<!DOCTYPE a [{declarations}]>{content}");
    let validation = validate(&text);
    assert_eq!(constraints(&validation), expected, "{text}: {:?}", validation.violations());
    assert_eq!(validation.is_valid(), expected.is_empty());
}

#[test]
fn element_content() {
    let dtd = "<!ELEMENT a (b, (c | d)*, e?)+><!ELEMENT b EMPTY><!ELEMENT c EMPTY><!ELEMENT d EMPTY><!ELEMENT e EMPTY>";
    for valid in ["<b/>", "<b/><b/>", "<b/><c/><d/><c/>", "<b/><e/><b/><d/>", "\n<b/> <!--x--><?p?><e></e>\n"] {
        check(dtd, &format!("<a>{valid}</a>"), "");
    }
    for invalid in ["", "<c/>", "<b/><e/><e/>", "<b/><e/><c/>", "<b/>x", "x<b/>", "<b/>&#32;", "<b/><![CDATA[ ]]>"] {
        check(dtd, &format!("<a>{invalid}</a>"), "Element Valid");
    }
    // What follows the first problem in an element says nothing more.
    check(dtd, "<a><c/>text<e/><e/></a>", "Element Valid");
    let validation = validate(&format!("<!DOCTYPE a [{dtd}]>\n<a><b/><e/><c/></a>"));
    let violation = &validation.violations()[0];
    assert!(violation.message.contains("<c> is not allowed here in <a>; expected <b>"), "{violation}");
    assert_eq!(violation.location.unwrap().line, 2);
}

#[test]
fn other_content() {
    let dtd = "<!ELEMENT a (#PCDATA | b)*><!ELEMENT b EMPTY><!ELEMENT c ANY><!ENTITY e ''>";
    check(dtd, "<a>x<b/>y<b></b></a>", "");
    check(dtd, "<a>x<c/><c/></a>", "Element Valid, Element Valid");
    for content in [" ", "<!--x-->", "<?p?>", "&e;", "<b/>", "&#32;"] {
        check(dtd, &format!("<a><b>{content}</b></a>"), "Element Valid");
    }
    check("<!ELEMENT a ANY><!ELEMENT b (#PCDATA)>", "<a>x<b>y</b><a/></a>", "");
    check("<!ELEMENT a ANY>", "<a><b/></a>", "Element Valid");
    // References: to white space itself, and to a reference to it.
    let spaces = "<!ELEMENT a (b)><!ELEMENT b EMPTY><!ENTITY s ' '><!ENTITY r '&#38;#32;'><!ENTITY b '<b/>'>";
    check(spaces, "<a>&s;&b;</a>", "");
    check(spaces, "<a>&r;&b;</a>", "Element Valid");
}

#[test]
fn attributes() {
    let element = "<!ELEMENT a ANY>";
    let check = |attributes: &str, content: &str, expected: &str| {
        check(&format!("{element}<!ATTLIST a {attributes}>"), content, expected);
    };
    check("x CDATA #REQUIRED", "<a x=''/>", "");
    check("x CDATA #REQUIRED", "<a/>", "Required Attribute");
    check("x CDATA #IMPLIED", "<a y=''/>", "Attribute Value Type");
    check("x CDATA #FIXED 'v'", "<a/>", "");
    check("x CDATA #FIXED 'v'", "<a x='v'/>", "");
    check("x CDATA #FIXED 'v'", "<a x='w'/>", "Fixed Attribute Default");
    check("x NMTOKENS #FIXED ' a  b'", "<a x='a b '/>", "");
    check("x (p|q) 'p'", "<a x=' q '/>", "");
    check("x (p|q) 'p'", "<a x='r'/>", "Enumeration");
    check("x (p|q) 'r'", "<a/>", "Attribute Default Value Syntactically Correct, Enumeration");
    check("x (p|q|p) 'p'", "<a/>", "No Duplicate Tokens");
    check("x NMTOKEN #IMPLIED", "<a x='-1'/>", "");
    check("x NMTOKEN #IMPLIED", "<a x='1 2'/>", "Name Token");
    check("x NMTOKENS #IMPLIED", "<a x='1 2'/>", "");
    check("x NMTOKENS #IMPLIED", "<a x=' '/>", "Name Token");
    // Tokens are separated by spaces, not by references to other characters.
    check("x NMTOKENS #IMPLIED", "<a x='1&#9;2'/>", "Name Token");
    check("xml:space (default|preserve) 'preserve'", "<a/>", "");
    check("xml:space CDATA #IMPLIED", "<a/>", "White Space Handling");
    // Namespace declarations are attributes as well.
    check("y CDATA #IMPLIED", "<a xmlns='urn:x'/>", "Attribute Value Type");
    check("xmlns CDATA #FIXED 'urn:x'", "<a/>", "");
}

#[test]
fn identifiers() {
    let dtd = "<!ELEMENT a ANY><!ATTLIST a i ID #IMPLIED r IDREF #IMPLIED s IDREFS #IMPLIED>";
    // References can go forward and back.
    check(dtd, "<a r='y'><a i='x'/><a i='y' s='x y  x'/></a>", "");
    check(dtd, "<a><a i='x'/><a i='x'/></a>", "ID");
    check(dtd, "<a i='1'/>", "ID");
    check(dtd, "<a i='x' r='X'/>", "IDREF");
    check(dtd, "<a i='x' s='x y z'/>", "IDREF, IDREF");
    check(dtd, "<a r='x y' s=''/>", "IDREF, IDREF");
    check(dtd, "<a i='p:x' r='p:x'/>", "Namespace Validity, Namespace Validity");
    check("<!ELEMENT a ANY><!ATTLIST a i ID 'x'>", "<a/>", "ID Attribute Default");
    check("<!ELEMENT a ANY><!ATTLIST a i ID #IMPLIED><!ATTLIST a j ID #IMPLIED>", "<a/>", "One ID per Element Type");
    // Only the first declaration of an attribute counts.
    check("<!ELEMENT a ANY><!ATTLIST a i ID #IMPLIED i ID 'x'>", "<a/>", "");
    let d = validate(&format!("<!DOCTYPE a [{dtd}]><a>\n<a r='x'/>\n<a s='y'/></a>"));
    let lines: Vec<usize> = d.violations().iter().map(|v| v.location.unwrap().line).collect();
    assert_eq!(lines, [2, 3]);
}

#[test]
fn entities_and_notations() {
    let dtd = "<!ELEMENT a ANY><!ATTLIST a e ENTITY #IMPLIED f ENTITIES #IMPLIED n NOTATION (p|q) #IMPLIED>\
        <!ENTITY u SYSTEM 'u' NDATA p><!ENTITY t 'text'><!NOTATION p SYSTEM 'p'><!NOTATION q PUBLIC 'q'>";
    check(dtd, "<a e='u' f='u u' n='q'/>", "");
    check(dtd, "<a e='t'/>", "Entity Name");
    check(dtd, "<a f='u x'/>", "Entity Name");
    check(dtd, "<a n='r'/>", "Notation Attributes");
    check("<!ELEMENT a ANY><!ENTITY u SYSTEM 'u' NDATA p>", "<a/>", "Notation Declared");
    check("<!ELEMENT a ANY><!ATTLIST a n NOTATION (p) #IMPLIED>", "<a/>", "Notation Attributes");
    check("<!ELEMENT a ANY><!NOTATION p SYSTEM 'p'><!NOTATION p SYSTEM 'q'>", "<a/>", "Unique Notation Name");
    let notation = "<!NOTATION p SYSTEM 'p'><!ATTLIST a n NOTATION (p) #IMPLIED>";
    check(&format!("{notation}<!ELEMENT a EMPTY>"), "<a/>", "No Notation on Empty Element");
    let second = format!("{notation}<!ATTLIST a m NOTATION (p) #IMPLIED><!ELEMENT a ANY>");
    check(&second, "<a/>", "One Notation Per Element Type");
}

#[test]
fn declarations() {
    check("<!ELEMENT a EMPTY>", "<a/>", "");
    check("<!ELEMENT b EMPTY>", "<b/>", "Root Element Type");
    check("", "<a x=''/>", "Element Valid");
    check("<!ELEMENT a EMPTY><!ELEMENT a ANY>", "<a/>", "Unique Element Type Declaration");
    check("<!ELEMENT a (#PCDATA|b|b)*>", "<a/>", "No Duplicate Types");
    let validation = validate("<a><b/></a>");
    assert_eq!(constraints(&validation), "Document Type Declaration");
    let error = validation.into_document().unwrap_err();
    assert_eq!(error.code().local_name(), "NMLT0007");
    assert!(error.message().contains("no document type declaration") && error.location().is_some());
}

#[test]
fn parameter_entities() {
    let a = "<!DOCTYPE a SYSTEM 'd'><a><b/></a>";
    let check = |dtd: &'static str, expected: &str| {
        let validation = validate_with(dtd, a);
        assert_eq!(constraints(&validation), expected, "{dtd}: {:?}", validation.violations());
    };
    check("<!ELEMENT b EMPTY><!ENTITY % m '(b)'><!ELEMENT a %m;>", "");
    check("<!ELEMENT b EMPTY><!ENTITY % m 'b|c'><!ELEMENT a (%m;)>", "");
    check("<!ELEMENT b EMPTY><!ENTITY % m '(b'><!ELEMENT a %m;)>", "Proper Group/PE Nesting");
    check(
        "<!ELEMENT b EMPTY><!ENTITY % m 'b)>'><!ELEMENT a (%m;",
        "Proper Group/PE Nesting, Proper Declaration/PE Nesting",
    );
    check("<!ELEMENT b EMPTY><!ELEMENT a (b)>%none;", "Entity Declared");
    check(
        "<!ELEMENT b EMPTY><!ENTITY % i 'INCLUDE['><![%i;<!ELEMENT a (b)>]]>",
        "Proper Conditional Section/PE Nesting",
    );
    let declaration = "Proper Declaration/PE Nesting";
    check("<!ENTITY % m 'EMPTY> <!--c-->'><!ELEMENT a (b)><!ELEMENT b %m;", declaration);
    // Declarations in the rest of an entity are as good as others.
    check("<!ENTITY % m '(b)> <!ELEMENT b EMPTY>'><!ELEMENT a %m;", declaration);
    check("<!ENTITY % m '(b)> <!ELEMENT b'><!ELEMENT a %m; EMPTY>", &format!("{declaration}, {declaration}"));
    let section = "Proper Conditional Section/PE Nesting";
    let both = format!("{declaration}, {section}");
    check("<!ELEMENT b EMPTY><!ENTITY % m '(b)> ]]>'><![INCLUDE[<!ELEMENT a %m;", &both);
    check("<!ELEMENT b EMPTY><!ENTITY % m '(b)> <![INCLUDE['><!ELEMENT a %m; ]]>", &both);
    check("<!ELEMENT b EMPTY><!ENTITY % m '(b)> <![IGNORE['><!ELEMENT a %m; ]]>", &both);
    check("<!ELEMENT b EMPTY><!ENTITY % m '(b)> <![INCLUDE[]]> <![IGNORE[]]>'><!ELEMENT a %m;", declaration);
}

#[test]
fn standalone_documents() {
    let dtd = "<!ELEMENT a (b*)><!ELEMENT b (#PCDATA)><!ATTLIST b t NMTOKENS #IMPLIED d CDATA 'x'><!ENTITY e 'e'>";
    let check = |standalone: &str, content: &str, expected: &str| {
        let text = format!("<?xml version='1.0' standalone='{standalone}'?><!DOCTYPE a SYSTEM 'd'>{content}");
        assert_eq!(constraints(&validate_with(dtd, &text)), expected, "{text}");
    };
    let constraint = "Standalone Document Declaration";
    check("yes", "<a><b d='x' t='1 2'> </b></a>", "");
    check("yes", "<a><b/></a>", constraint);
    check("yes", "<a><b d='' t=' 1'/></a>", constraint);
    check("yes", "<a> </a>", constraint);
    check("no", "<a> <b t=' 1'>&e;</b></a>", "");
    // The reference is not well-formed then.
    let options = ParseOptions::default().resolver(Some(Arc::new(Entity(dtd))));
    let text = "<?xml version='1.0' standalone='yes'?><!DOCTYPE a SYSTEM 'd'><a><b d=''>&e;</b></a>";
    assert_eq!(validate_document(text.as_bytes(), &options, 1).unwrap_err().code().local_name(), "NMLT0003");
}

#[test]
fn what_cannot_be_read() {
    let code = |text: &str, options: &ParseOptions| {
        validate_document(text.as_bytes(), options, 1).unwrap_err().code().local_name().to_owned()
    };
    let without = ParseOptions::default();
    // Validation needs everything, also what the parser can do without.
    for text in [
        "<!DOCTYPE a SYSTEM 'missing'><a/>",
        "<!DOCTYPE a [<!ELEMENT a ANY><!ENTITY % p SYSTEM 'missing'>%p;]><a/>",
        "<!DOCTYPE a [<!ELEMENT a ANY><!ENTITY e SYSTEM 'missing'>]><a>&e;</a>",
    ] {
        assert_eq!(code(text, &without), "NMLT0002", "{text}");
        let resolver = ParseOptions::default().resolver(Some(Arc::new(Entity(""))));
        assert_eq!(code(text, &resolver), "NMLT0002", "{text}");
    }
    assert_eq!(code("<!DOCTYPE a [<!ELEMENT a (b>]><a/>", &without), "NMLT0003");
    assert_eq!(code("<!DOCTYPE a []><a>", &without), "NMLT0003");
    // An undeclared entity is a violation if it may be declared elsewhere, and
    // else an error.
    let validation = validate_with("<!ELEMENT a ANY>", "<!DOCTYPE a SYSTEM 'd'><a b='&x;'>1&x;2</a>");
    assert_eq!(constraints(&validation), "Entity Declared, Attribute Value Type, Entity Declared");
    assert_eq!(validation.document().root().string_value(), "12");
    assert_eq!(code("<!DOCTYPE a [<!ELEMENT a ANY>]><a>&x;</a>", &without), "NMLT0003");
}

#[test]
fn results_and_limits() {
    let text = "<!DOCTYPE a [<!ELEMENT a ANY><!ATTLIST a d NMTOKEN ' 1 '>]><a><b/><c/><d/></a>";
    let validation = validate(text);
    assert_eq!(validation.violations().len(), 3);
    let parsed = parse_str(text, &ParseOptions::default()).unwrap();
    assert_eq!(serialize_node(&validation.document().root()), serialize_node(&parsed.root()));
    let limited = validate_document(text.as_bytes(), &ParseOptions::default(), 2).unwrap();
    assert_eq!(limited.violations().len(), 2);
    assert_eq!(validate(&text.replace("<b/><c/><d/>", "")).into_document().unwrap().root().children().count(), 1);
    // Names in messages are cut.
    let long = "n".repeat(100_000);
    let validation = validate(&format!("<!DOCTYPE a [<!ELEMENT a ANY>]><a><{long}/></a>"));
    assert!(validation.violations()[0].message.len() < 600);
    // Steps count.
    let children = "<b/>".repeat(1000);
    let text = format!("<!DOCTYPE a [<!ELEMENT a (b|c)*><!ELEMENT b EMPTY>]><a>{children}</a>");
    let options = ParseOptions::default().max_steps(500);
    assert_eq!(validate_document(text.as_bytes(), &options, 1).unwrap_err().code().local_name(), "XPDY0130");
    assert!(validate(&text).is_valid());
}

/// Large content models and many identifiers stay cheap.
#[test]
fn large_documents() {
    let names: Vec<String> = (0..2000).map(|i| format!("n{i}")).collect();
    let declared: String = names.iter().map(|n| format!("<!ELEMENT {n} EMPTY>")).collect();
    let model = names.join("|");
    let children: String = (0..20_000).map(|i| format!("<n{}/>", i * 7 % 2000)).collect();
    assert!(validate(&format!("<!DOCTYPE a [<!ELEMENT a ({model})*>{declared}]><a>{children}</a>")).is_valid());
    let sequence = format!("({}?)", names.join("?,"));
    let one: String = names.iter().map(|n| format!("<{n}/>")).collect();
    assert!(validate(&format!("<!DOCTYPE a [<!ELEMENT a {sequence}>{declared}]><a>{one}</a>")).is_valid());
    let nested = format!("{}b{}", "(".repeat(50_000), ")?".repeat(50_000));
    assert!(validate(&format!("<!DOCTYPE a [<!ELEMENT a {nested}>]><a/>")).is_valid());
    let references: String = (0..50_000).map(|i| format!("<b r='i{}'/>", i + 1)).collect();
    let ids: String = (0..50_000).map(|i| format!("<b i='i{}'/>", i + 1)).collect();
    let dtd = "<!ELEMENT a (b*)><!ELEMENT b EMPTY><!ATTLIST b i ID #IMPLIED r IDREF #IMPLIED>";
    assert!(validate(&format!("<!DOCTYPE a [{dtd}]><a>{references}{ids}</a>")).is_valid());
    let missing = validate(&format!("<!DOCTYPE a [{dtd}]><a>{references}</a>"));
    assert_eq!(missing.violations().len(), 100);
}

/// Elements do not take time for each attribute that is declared.
#[test]
fn many_declared_attributes() {
    let declared: String = (0..20_000).map(|i| format!("a{i} NMTOKEN #IMPLIED ")).collect();
    let elements = "<e a7=' x '/>".repeat(20_000);
    let text = format!(
        "<!DOCTYPE r [<!ELEMENT r (e*)><!ELEMENT e EMPTY><!ATTLIST e {declared} d CDATA 'v'>]><r>{elements}</r>"
    );
    let start = std::time::Instant::now();
    let document = parse_str(&text, &ParseOptions::default()).unwrap();
    let last = document.root().children().next().unwrap().children().last().unwrap();
    assert_eq!(serialize_node(&last), "<e a7=\"x\" d=\"v\"/>");
    assert!(validate(&text).is_valid());
    assert!(start.elapsed() < std::time::Duration::from_secs(20));
}

/// §2.9, §4.1: what is in the external subset or in a parameter entity, also an internal one, does not count in documents
/// with `standalone="yes"`.
#[test]
fn declarations_that_standalone_documents_do_not_have() {
    let head = "<?xml version='1.0' standalone='yes'?><!DOCTYPE a";
    let internal = |declarations: &str, content: &str| {
        let text = format!("{head} [{declarations}]>{content}");
        validate_document(text.as_bytes(), &ParseOptions::default(), 100).map(|v| constraints(&v))
    };
    let attribute = "<!ELEMENT a (#PCDATA)><!ENTITY % p \"<!ATTLIST a b CDATA 'x'>\">%p;";
    assert_eq!(internal(attribute, "<a/>").unwrap(), "Standalone Document Declaration");
    assert_eq!(internal(attribute, "<a b='x'/>").unwrap(), "");
    assert_eq!(internal("<!ELEMENT a (#PCDATA)><!ATTLIST a b CDATA 'x'>", "<a/>").unwrap(), "");
    let space = "<!ENTITY % p \"<!ELEMENT a (b)>\">%p;<!ELEMENT b EMPTY>";
    assert_eq!(internal(space, "<a> <b/></a>").unwrap(), "Standalone Document Declaration");
    assert_eq!(internal(space, "<a><b/></a>").unwrap(), "");
    let entity = "<!ELEMENT a (#PCDATA)><!ENTITY % p \"<!ENTITY e 'x'>\">%p;";
    assert!(internal(entity, "<a>&e;</a>").unwrap_err().to_string().contains("undeclared entity 'e'"));
    assert!(
        internal(&format!("{entity}<!ENTITY i '&e;'>"), "<a>&i;</a>")
            .unwrap_err()
            .to_string()
            .contains("undeclared entity 'e'")
    );
    // Without that they are declarations like others.
    let text = format!("<!DOCTYPE a [{entity}]><a>&e;</a>");
    assert_eq!(constraints(&validate(&text)), "");

    // The external subset can use what it declares itself.
    let dtd = "<!ENTITY e 'x'><!ELEMENT a EMPTY><!ATTLIST a b CDATA '&e;'>";
    let external = |content: &str| {
        let options = ParseOptions::default().resolver(Some(Arc::new(Entity(dtd))));
        validate_document(format!("{head} SYSTEM 'a.dtd'>{content}").as_bytes(), &options, 100)
    };
    assert_eq!(constraints(&external("<a b='z'/>").unwrap()), "");
    assert_eq!(constraints(&external("<a/>").unwrap()), "Standalone Document Declaration");
    assert_eq!(serialize_node(&external("<a/>").unwrap().document().root()), "<a b=\"x\"/>");
    assert!(external("<a b='&e;'/>").unwrap_err().to_string().contains("undeclared entity 'e'"));
}

/// The places are counted from the last one on, also when that comes later in the document.
#[test]
fn places_of_many_violations() {
    let mut text =
        String::from("<!DOCTYPE a [<!ELEMENT a (b|\u{e9})*><!ELEMENT b EMPTY><!ATTLIST b r IDREF #IMPLIED>]>\n<a>");
    let mut expected = Vec::new();
    for i in 0..60 {
        text.push_str(if i % 7 == 0 { "\n\u{e9}" } else { "" });
        text.push_str(if i % 2 == 0 { "<b r='n'/><b x='1'/>" } else { "<b y='1'/>" });
        let line = text.matches('\n').count() + 1;
        expected.push(line);
    }
    text.push_str("</a>");
    let found = validate_document(text.as_bytes(), &ParseOptions::default(), 1000).unwrap();
    let place = |violation: &nimloth_xml::DtdViolation| violation.location.unwrap();
    let attributes: Vec<_> = found.violations().iter().filter(|v| v.message.contains("attribute")).map(place).collect();
    assert_eq!(attributes.iter().map(|l| l.line).collect::<Vec<_>>(), expected);
    // Each one is where it is alone.
    for violation in found.violations() {
        let place = place(violation);
        let line = text.lines().nth(place.line - 1).unwrap();
        assert!(place.column <= line.chars().count() + 1, "{violation:?}");
    }
    // The references are looked at in the end, from the first one again.
    let references: Vec<_> = found.violations().iter().filter(|v| v.constraint == "IDREF").map(place).collect();
    assert_eq!(references.len(), 30);
    assert_eq!(references.first().map(|l| l.line), Some(3));
    assert!(references.is_sorted_by_key(|l| (l.line, l.column)), "{references:?}");
}
