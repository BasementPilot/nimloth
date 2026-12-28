//! XML Schema through the public API: reading schemas, validating, and
//! typed trees in XPath.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};

use nimloth::{Document, RootMode, Schema, ValidationOptions, XPath};

const ORDER: &str = "
<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' xmlns:o='urn:o' targetNamespace='urn:o' elementFormDefault='qualified'>
  <xs:simpleType name='sku'><xs:restriction base='xs:string'><xs:pattern value='[A-Z]{2}\\d+'/></xs:restriction></xs:simpleType>
  <xs:simpleType name='size'><xs:union memberTypes='xs:int o:sku'/></xs:simpleType>
  <xs:simpleType name='small'><xs:restriction base='xs:int'><xs:maxInclusive value='9'/></xs:restriction></xs:simpleType>
  <xs:element name='order'><xs:complexType><xs:sequence>
    <xs:element ref='o:item' maxOccurs='unbounded'/>
    <xs:element name='ref' type='xs:IDREF' minOccurs='0'/>
  </xs:sequence></xs:complexType></xs:element>
  <xs:element name='item' type='o:itemType'/>
  <xs:element name='gift' type='o:itemType' substitutionGroup='o:item'/>
  <xs:complexType name='itemType'><xs:sequence>
      <xs:element name='code' type='xs:ID'/>
      <xs:element name='count' type='o:small' nillable='true'/>
      <xs:element name='size' type='o:size' minOccurs='0'/>
      <xs:element name='tags' type='xs:NMTOKENS' minOccurs='0'/>
  </xs:sequence><xs:attribute name='price' type='xs:decimal' default='1.50'/></xs:complexType>
</xs:schema>";

const INSTANCE: &str = "
<order xmlns='urn:o' xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance'>
  <item price='10'><code>a1</code><count>2</count><size>AB12</size><tags>x y</tags></item>
  <gift><code>a2</code><count>10</count></gift>
  <ref>a2</ref>
</order>";

fn evaluate(schema: &Schema, document: &Document, expression: &str) -> nimloth::Result<String> {
    let result = XPath::builder()
        .namespace("o", "urn:o")?
        .namespace("xs", "http://www.w3.org/2001/XMLSchema")?
        .namespace("f", "http://www.w3.org/2005/xpath-functions")?
        .schema(schema)
        .compile(expression)?
        .evaluate(document)?;
    Ok(result.iter().map(|i| i.string_value().unwrap()).collect::<Vec<_>>().join("|"))
}

fn typed() -> (Schema, Document) {
    let schema = Schema::parse(ORDER).unwrap();
    let document = schema.validate(&Document::parse(&INSTANCE.replace(">10<", ">9<")).unwrap()).unwrap();
    (schema, document)
}

#[track_caller]
fn all(cases: &[(&str, &str)]) {
    let (schema, document) = typed();
    for (expression, expected) in cases {
        match evaluate(&schema, &document, expression) {
            Ok(result) => assert_eq!(&result, expected, "{expression}"),
            Err(e) => assert_eq!(e.code().local_name(), *expected, "{expression}: {e}"),
        }
    }
}

#[test]
fn typed_values() {
    all(&[
        ("sum(//o:count)", "11"),
        ("sum(//@price)", "11.5"),
        ("//o:count = '2'", "XPTY0004"),
        ("data(//o:tags)", "x|y"),
        ("//o:tags = 'y'", "true"),
        ("data(//o:size) instance of o:sku", "true"),
        ("data(//o:count[1])[1] instance of o:small", "true"),
        ("data(/o:order)", "FOTY0012"),
        ("data(/o:order) castable as xs:string", "FOTY0012"),
        ("concat castable as xs:string", "false"),
        ("//o:item/o:count * 2", "4"),
        // Without element content there are no typed values to mix up.
        ("string(/o:order/o:ref)", "a2"),
    ]);
}

#[test]
fn sequence_types() {
    all(&[
        ("/o:order/* instance of schema-element(o:item)+", "false"),
        ("/o:order/*[position() lt 3] instance of schema-element(o:item)+", "true"),
        ("count(/o:order/schema-element(o:item))", "2"),
        ("//o:gift instance of element(*, o:itemType)", "true"),
        ("//o:gift instance of element(o:item)", "false"),
        ("count(//element(*, xs:numeric))", "2"),
        ("count(//element(*, xs:int))", "2"),
        ("count(//attribute(*, xs:decimal))", "2"),
        ("//o:gift instance of schema-element(o:nope)", "XPST0008"),
        ("//o:gift instance of element(*, o:nope)", "XPST0008"),
        ("1 instance of o:itemType", "XPST0051"),
    ]);
}

#[test]
fn constructors_of_user_types() {
    all(&[
        ("o:small('7') + 1", "8"),
        ("o:small('10')", "FORG0001"),
        ("'10' castable as o:small", "false"),
        ("'AB1' cast as o:size instance of o:sku", "true"),
        ("'5' cast as o:size instance of xs:int", "true"),
        ("'x' castable as o:size", "false"),
        ("o:small(())", ""),
        ("let $f := o:small#1 return $f(3)", "3"),
        ("function($x as o:size) { $x }('a')", "XPTY0004"),
        ("function($x as o:size) { $x }(5) instance of xs:integer", "XPTY0004"),
        ("function($x as o:size) { $x }(xs:int(5))", "5"),
    ]);
}

#[test]
fn ids_of_typed_trees() {
    all(&[
        ("local-name(id('a1'))", "code"),
        ("local-name(element-with-id('a1'))", "item"),
        ("local-name(id(//o:ref))", "code"),
        ("local-name(idref('a2'))", "ref"),
        ("count(id('a1 a2 a3'))", "2"),
    ]);
}

#[test]
fn typed_function_results() {
    all(&[
        ("json-to-xml('[1, true]', map{'validate': true()})/*/* ! data()", "1|true"),
        ("data(json-to-xml('[1]')//f:number) instance of xs:untypedAtomic", "true"),
        ("json-to-xml('{\"a\":1,\"a\":2}', map{'validate': true()})", "FOJS0003"),
        ("json-to-xml('{}', map{'validate': true(), 'duplicates': 'retain'})", "FOJS0005"),
        ("string-join(analyze-string('a1', '\\d')/*, ',')", "a,1"),
    ]);
    // The types have names in expressions only if the schema imports them.
    let schema = Schema::parse(
        "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:import namespace='http://www.w3.org/2005/xpath-functions'/></xs:schema>",
    )
    .unwrap();
    for expression in [
        "json-to-xml('[1]', map{'validate': true()})//f:number instance of element(*, f:numberType)",
        "analyze-string('a1', '\\d') instance of element(*, f:analyze-string-result-type)",
        "json-to-xml('[1]', map{'validate': true()}) instance of document-node(schema-element(f:array))",
    ] {
        assert_eq!(evaluate(&schema, &Document::parse("<a/>").unwrap(), expression).unwrap(), "true", "{expression}");
    }
    // Without a schema there is nothing to validate with.
    let expression = XPath::compile("json-to-xml('1', map{'validate': true()})").unwrap();
    assert_eq!(expression.evaluate_without_context().unwrap_err().code().local_name(), "FOJS0004");
}

#[test]
fn untyped_documents_stay_untyped() {
    let schema = Schema::parse(ORDER).unwrap();
    let document = Document::parse(INSTANCE).unwrap();
    assert_eq!(evaluate(&schema, &document, "//o:count = '2'").unwrap(), "true");
    assert_eq!(evaluate(&schema, &document, "//o:item instance of element(*, o:itemType)").unwrap(), "false");
    assert_eq!(evaluate(&schema, &document, "count(//@price)").unwrap(), "1");
}

#[test]
fn reports_every_violation() {
    let schema = Schema::parse(ORDER).unwrap();
    let text = INSTANCE.replace("price='10'", "price='x'");
    let document = Document::parse(&text).unwrap();
    let options = ValidationOptions::default();
    let result = schema.assess(&document, &options).unwrap();
    assert!(!result.is_valid());
    assert_eq!(result.violations().len(), 2);
    assert!(result.violations()[1].to_string().contains("/order/gift/count"), "{}", result.violations()[1]);
    assert_eq!(result.into_document().unwrap_err().code().local_name(), "NMLT0007");
    assert_eq!(schema.validate(&document).unwrap_err().code().local_name(), "NMLT0007");
    let one = ValidationOptions::default().max_violations(1);
    assert_eq!(schema.assess(&document, &one).unwrap().violations().len(), 1);

    let other = Document::parse("<other/>").unwrap();
    assert!(!schema.assess(&other, &options).unwrap().is_valid());
    let lax = ValidationOptions::default().root(RootMode::Lax);
    assert!(schema.assess(&other, &lax).unwrap().is_valid());
}

#[test]
fn rejected_schemas() {
    for (text, code) in [
        ("<a/>", "NMLT0006"),
        ("<a>", "NMLT0003"),
        (
            "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:element name='a' type='xs:nope'/></xs:schema>",
            "NMLT0006",
        ),
        // A type of the data model, not of XML Schema.
        (
            "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:element name='a' type='xs:numeric'/></xs:schema>",
            "NMLT0006",
        ),
        (
            "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:element name='a' type='xs:untypedAtomic'/></xs:schema>",
            "NMLT0006",
        ),
    ] {
        assert_eq!(Schema::parse(text).unwrap_err().code().local_name(), code, "{text}");
    }
}

/// A directory below `target`, removed at the end of the test.
struct Files(PathBuf);

impl Files {
    fn new(name: &str, files: &[(&str, &str)]) -> Files {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("schemas {name}"));
        std::fs::create_dir_all(&dir).unwrap();
        for (file, content) in files {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let xs = "xmlns:xs='http://www.w3.org/2001/XMLSchema'";
            std::fs::write(path, content.replace("<xs:schema", &format!("<xs:schema {xs}"))).unwrap();
        }
        Files(dir)
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn schemas_in_files() {
    let files = Files::new(
        "ü",
        &[
            (
                "main.xsd",
                "<xs:schema><xs:include schemaLocation='sub/part%20a.xsd'/><xs:import namespace='urn:i' schemaLocation='i.xsd'/><xs:element name='r'><xs:complexType><xs:sequence><xs:element name='a' type='t'/><xs:element xmlns:i='urn:i' ref='i:e'/></xs:sequence></xs:complexType></xs:element></xs:schema>",
            ),
            (
                "sub/part a.xsd",
                "<xs:schema><xs:include schemaLocation='../main.xsd'/><xs:simpleType name='t'><xs:restriction base='xs:int'/></xs:simpleType></xs:schema>",
            ),
            ("i.xsd", "<xs:schema targetNamespace='urn:i'><xs:element name='e' type='xs:date'/></xs:schema>"),
            (
                "missing.xsd",
                "<xs:schema><xs:include schemaLocation='gone.xsd'/><xs:element name='r' type='xs:int'/></xs:schema>",
            ),
            (
                "needed.xsd",
                "<xs:schema><xs:include schemaLocation='gone.xsd'/><xs:element name='r' type='t'/></xs:schema>",
            ),
            ("broken.xsd", "<xs:schema><xs:include schemaLocation='bad.xsd'/></xs:schema>"),
            ("bad.xsd", "<xs:schema>"),
            (
                "web.xsd",
                "<xs:schema><xs:include schemaLocation='//server/share/x.xsd'/><xs:element name='r' type='xs:int'/></xs:schema>",
            ),
        ],
    );
    let load = |name: &str| Schema::from_file(files.0.join(name));
    let schema = load("main.xsd").unwrap();
    schema.validate(&Document::parse("<r><a>1</a><e xmlns='urn:i'>2000-01-01</e></r>").unwrap()).unwrap();
    schema.validate(&Document::parse("<r><a>x</a><e xmlns='urn:i'>2000-01-01</e></r>").unwrap()).unwrap_err();
    load("missing.xsd").unwrap();
    load("web.xsd").unwrap();
    let code = |name: &str| load(name).unwrap_err().code().local_name().to_owned();
    assert_eq!(code("needed.xsd"), "NMLT0006");
    assert_eq!(code("broken.xsd"), "NMLT0003");
    assert_eq!(code("none.xsd"), "NMLT0004");
    // Without file access the location is not followed.
    let main = Document::from_file(files.0.join("main.xsd")).unwrap();
    assert_eq!(Schema::builder().schema(&main).build().unwrap_err().code().local_name(), "NMLT0006");
}

#[test]
fn declared_context_item_of_a_schema() {
    let (schema, document) = typed();
    let builder = || XPath::builder().namespace("o", "urn:o").unwrap().schema(&schema);
    let expression = builder().context_item("document-node(schema-element(o:order))").unwrap();
    let expression = expression.compile("count(o:order/o:item)").unwrap();
    assert_eq!(expression.evaluate(&document).unwrap().first().unwrap().string_value().unwrap(), "1");
    // The document is not validated, so it is none of this type.
    let untyped = Document::parse(INSTANCE).unwrap();
    assert!(expression.evaluate(&untyped).unwrap_err().is("XPTY0004"));

    let small = builder().context_item("o:small").unwrap();
    assert!(small.clone().compile("o:item").unwrap_err().is("XPTY0020"));
    assert!(small.compile(". + 1").is_ok());
    assert!(builder().context_item("o:missing").err().unwrap().is("XPST0051"));
    assert!(builder().context_item("schema-element(o:missing)").err().unwrap().is("XPST0008"));
}

/// Violations as rule and line.
fn found(violations: &[nimloth::Violation]) -> Vec<(&str, Option<u32>)> {
    violations.iter().map(|v| (v.rule, v.line)).collect()
}

#[test]
fn violations_while_a_document_is_read() {
    let schema = Schema::parse(
        "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'>
           <xs:element name='l'>
             <xs:complexType><xs:sequence><xs:element ref='e' maxOccurs='unbounded'/></xs:sequence></xs:complexType>
             <xs:key name='k'><xs:selector xpath='e'/><xs:field xpath='@k'/></xs:key>
             <xs:keyref name='r' refer='k'><xs:selector xpath='e'/><xs:field xpath='@r'/></xs:keyref>
           </xs:element>
           <xs:element name='e'><xs:complexType>
             <xs:attribute name='k' type='xs:int'/><xs:attribute name='r' type='xs:int'/><xs:attribute name='i' type='xs:ID'/>
             <xs:assert test='@k lt 10'/></xs:complexType></xs:element>
         </xs:schema>",
    )
    .unwrap();
    let options = ValidationOptions::default();
    let read = |text: &str, options: &ValidationOptions| {
        let input = std::io::Cursor::new(text.as_bytes().to_vec());
        schema.assess_reader(input, &nimloth::ParseOptions::default(), options)
    };
    let both = |text: &str| {
        let document = Document::parse_with(text, &nimloth::ParseOptions::default().line_numbers(true)).unwrap();
        let tree = schema.assess(&document, &options).unwrap();
        let stream = read(text, &options).unwrap();
        (found(tree.violations()).iter().map(|(r, l)| (r.to_string(), *l)).collect::<Vec<_>>(), stream)
    };
    for (text, expected) in [
        ("<l>\n<e k='1' r='2'/>\n<e k='2'/></l>", vec![]),
        ("<l>\n<e k='1'/>\n<e k='1'/></l>", vec![("cvc-identity-constraint.4", Some(3))]),
        ("<l>\n<e k='1'/>\n<e k='2' r='3'/></l>", vec![("cvc-identity-constraint.4.3", Some(3))]),
        ("<l>\n<e k='1'/>\n<e k='20'/></l>", vec![("cvc-assertion", Some(3))]),
        ("<l>\n<e k='1' i='a'/>\n<e k='2' i='a'/></l>", vec![("cvc-id.2", Some(3))]),
        // The key that is missing, and the assertion, are consequences.
        ("<l>\n<e k='x'/>\n<e k='2' r='1'/></l>", vec![("cvc-attribute.3", Some(2))]),
    ] {
        let (tree, stream) = both(text);
        let expected_tree: Vec<_> = expected.iter().map(|(rule, line)| (rule.to_string(), *line)).collect();
        assert_eq!(tree, expected_tree, "{text}");
        assert_eq!(found(&stream), expected, "{text}");
    }
    // Everything is found, up to the limit.
    let many = format!("<l>{}</l>", "\n<e k='x'/>".repeat(5));
    assert_eq!(read(&many, &options).unwrap().len(), 5);
    let few = read(&many, &ValidationOptions::default().max_violations(2)).unwrap();
    assert_eq!(found(&few), [("cvc-attribute.3", Some(2)), ("cvc-attribute.3", Some(3))]);
    assert_eq!(few[1].to_string().rsplit_once(" (").unwrap().1, "at /l/e, line 3)");
    assert!(read("<l><e></l>", &options).unwrap_err().to_string().contains("[NMLT0003]"));
    assert!(read(&many, &ValidationOptions::default().max_steps(5)).unwrap_err().is("XPDY0130"));
}

#[test]
fn one_report_for_a_schema_and_rules() {
    let structure = Schema::parse(
        "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:element name='n' type='xs:int'/></xs:schema>",
    )
    .unwrap();
    let rules = |test: &str| {
        nimloth::schematron::Schema::parse(&format!(
            "<schema xmlns='http://purl.oclc.org/dsdl/schematron' queryBinding='xslt2'><pattern><rule context='n'>\
             <assert test='{test}' id='a' flag='f'>no</assert></rule></pattern></schema>"
        ))
        .unwrap()
    };
    let number = |text: &str| Document::parse(text).unwrap();
    let validator = nimloth::Validator::new().schema(structure).rules(rules(". > 5")).rules(rules("9 > ."));
    assert!(nimloth::Validator::new().run(&number("<x/>")).unwrap().is_valid());
    assert!(validator.run(&number("<n>7</n>")).unwrap().is_valid());
    let report = validator.run(&number("<n>9</n>")).unwrap();
    assert!(!report.is_valid() && report.conforms_to_schema() && report.rule_reports().len() == 2);
    let [problem] = report.problems() else { panic!("{:?}", report.problems()) };
    assert_eq!(problem.to_string(), "a: no (at /Q{}n[1])");
    assert!(matches!(problem.cause(), nimloth::ProblemCause::Rule { schema: 1, .. }));
    assert!(validator.clone().hint("f").run(&number("<n>9</n>")).unwrap().is_valid());
    // The comparison would be an error.
    let report = validator.run(&number("<n>x</n>")).unwrap();
    assert!(!report.conforms_to_schema() && report.problems().len() == 1 && report.rule_reports().is_empty());
    assert_eq!(report.problems()[0].code(), Some("cvc-datatype-valid"));
    assert_eq!(report.warnings().count(), 0);
    assert!(validator.rules_always(true).run(&number("<n>x</n>")).unwrap_err().is("FORG0001"));
    // An error in a context hides what the rule would find, so it is told.
    let context = nimloth::schematron::Schema::parse(
        "<schema xmlns='http://purl.oclc.org/dsdl/schematron' queryBinding='xslt2'><pattern><rule context='n[. > 5]'>\
         <assert test='false()'>no</assert></rule></pattern></schema>",
    )
    .unwrap();
    let validator = nimloth::Validator::new().rules(rules("true()")).rules(context);
    let report = validator.run(&number("<n>x</n>")).unwrap();
    assert!(report.is_valid());
    let warnings: Vec<_> = report.warnings().collect();
    assert!(warnings.len() == 1 && warnings[0].contains("[FORG0001]"), "{warnings:?}");
    assert_eq!(validator.run(&number("<n>7</n>")).unwrap().warnings().count(), 0);
}

/// Documents of a resolver need not have a URI: parts of them are found all the same, and read once.
#[test]
fn resolvers_that_parse_without_a_uri() {
    use std::sync::{Arc, Mutex};
    let schema =
        |content: &str| format!("<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'>{content}</xs:schema>");
    let asked = Arc::new(Mutex::new(Vec::new()));
    // A base URI alone is not enough to know the documents again.
    let has_base = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (list, with_base) = (Arc::clone(&asked), Arc::clone(&has_base));
    let resolver = move |uri: &str| {
        list.lock().unwrap().push(uri.to_owned());
        let content = match uri {
            "http://h/sub/b.xsd" => "<xs:include schemaLocation='c.xsd'/><xs:element name='b' type='c'/>",
            // This also leads back.
            "http://h/sub/c.xsd" => {
                "<xs:include schemaLocation='../sub/b.xsd'/><xs:simpleType name='c'><xs:restriction base='xs:int'/></xs:simpleType>"
            }
            _ => return None,
        };
        let base = with_base.load(std::sync::atomic::Ordering::Relaxed).then(|| uri.to_owned());
        Some(Document::parse_with(&schema(content), &nimloth::ParseOptions::default().base_uri(base)))
    };
    let options = nimloth::ParseOptions::default().document_uri("http://h/a.xsd".to_owned());
    let main = Document::parse_with(&schema("<xs:include schemaLocation='sub/b.xsd'/>"), &options).unwrap();
    for base in [false, true] {
        has_base.store(base, std::sync::atomic::Ordering::Relaxed);
        let schema = Schema::builder().schema(&main).resolver(resolver.clone()).build().unwrap();
        assert!(schema.validate(&Document::parse("<b>1</b>").unwrap()).is_ok());
        assert!(schema.validate(&Document::parse("<b>x</b>").unwrap()).is_err());
        let asked = std::mem::take(&mut *asked.lock().unwrap());
        assert_eq!(asked, ["http://h/sub/b.xsd", "http://h/sub/c.xsd", "http://h/sub/b.xsd"], "{base}");
    }
}

/// The same document can come in several ways, and `xml:base` is relative to where it is from.
#[test]
fn documents_without_a_uri_that_come_twice() {
    let schema = |content: &str| {
        let text = format!("<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'>{content}</xs:schema>");
        Document::parse(&text)
    };
    let resolver = move |uri: &str| {
        let content = match uri {
            "http://h/a.xsd" => "<xs:simpleType name='u'><xs:restriction base='xs:int'/></xs:simpleType>",
            "http://h/b.xsd" => {
                "<xs:include schemaLocation='a.xsd'/><xs:simpleType name='v'><xs:restriction base='u'/></xs:simpleType>"
            }
            "http://h/c.xsd" => "<xs:include xml:base='s/' schemaLocation='d.xsd'/><xs:element name='e' type='d'/>",
            "http://h/s/d.xsd" => "<xs:simpleType name='d'><xs:restriction base='u'/></xs:simpleType>",
            _ => return None,
        };
        Some(schema(content))
    };
    let main = "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:include schemaLocation='a.xsd'/>
        <xs:override schemaLocation='b.xsd'><xs:simpleType name='v'><xs:restriction base='xs:string'/></xs:simpleType>
        </xs:override><xs:include schemaLocation='c.xsd'/></xs:schema>";
    let options = nimloth::ParseOptions::default().document_uri("http://h/main.xsd".to_owned());
    let main = Document::parse_with(main, &options).unwrap();
    let schema = Schema::builder().schema(&main).resolver(resolver).build().unwrap();
    assert!(schema.validate(&Document::parse("<e>1</e>").unwrap()).is_ok());
    assert!(schema.validate(&Document::parse("<e>x</e>").unwrap()).is_err());
}

/// Errors in files name the file and the line, also in one that another one includes.
#[test]
fn programs_and_documents_in_files() {
    use nimloth::xslt::{Stylesheet, Transformation};
    let xsl = |content: &str| {
        format!(
            "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>{content}</xsl:stylesheet>"
        )
    };
    let files = Files::new(
        "programs",
        &[
            ("main.xsl", &xsl("<xsl:include href='sub/part.xsl'/>")),
            (
                "sub/part.xsl",
                &xsl("\n<xsl:template match='/'><o><xsl:value-of select='count(//n)'/></o></xsl:template>"),
            ),
            ("wrong.xsl", &xsl("<xsl:include href='sub/wrong.xsl'/>")),
            ("sub/wrong.xsl", &xsl("\n\n<xsl:template match='/'><xsl:value-of select='1 +'/></xsl:template>")),
            ("broken.xsl", "<a>\n </b>"),
            ("includes broken.xsl", &xsl("<xsl:include href='broken.xsl'/>")),
            ("rules.sch", "<schema xmlns='http://purl.oclc.org/dsdl/schematron'>\n<pattern><rule/></pattern></schema>"),
            ("in.xml", "<r><n/><n/></r>"),
        ],
    );
    let path = |name: &str| files.0.join(name);
    let sheet = Stylesheet::from_file(path("main.xsl")).unwrap();
    let source = Document::from_file(path("in.xml")).unwrap();
    let results = Transformation::new(&sheet).source(source.root()).run().into_result().unwrap();
    assert!(results.principal().serialize().unwrap().ends_with("<o>2</o>"));
    let place = |error: &nimloth::Error| {
        let origin = error.origin().unwrap_or_else(|| panic!("{error}"));
        let module = origin.module.as_deref().unwrap_or_default().rsplit('/').next().unwrap_or_default().to_owned();
        (error.code().local_name().to_owned(), module, origin.line)
    };
    let error = Stylesheet::from_file(path("wrong.xsl")).unwrap_err();
    assert_eq!(place(&error), ("XPST0003".into(), "wrong.xsl".into(), Some(3)));
    for error in [
        Stylesheet::from_file(path("broken.xsl")).unwrap_err(),
        Document::from_file(path("broken.xsl")).unwrap_err(),
        nimloth::schematron::Schema::from_file(path("broken.xsl")).unwrap_err(),
    ] {
        assert_eq!(place(&error), ("NMLT0003".into(), "broken.xsl".into(), Some(2)));
        assert_eq!(error.location().map(|l| l.line), Some(2));
        assert!(error.to_string().ends_with("broken.xsl)"), "{error}");
    }
    let error = Stylesheet::from_file(path("includes broken.xsl")).unwrap_err();
    assert!(error.to_string().contains("broken.xsl"), "{error}");
    let error = nimloth::schematron::Schema::from_file(path("rules.sch")).unwrap_err();
    assert!(error.to_string().contains("line 2"), "{error}");
    let error = Stylesheet::from_file(path("none.xsl")).unwrap_err();
    assert_eq!(error.code().local_name(), "NMLT0004");
    // From a text, there is no file, and nothing is read.
    let text = xsl("<xsl:include href='sub/part.xsl'/>");
    assert!(Stylesheet::parse(&text).unwrap_err().is("XTSE0165"));
}
