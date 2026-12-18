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
    let one = ValidationOptions { max_violations: 1, ..ValidationOptions::default() };
    assert_eq!(schema.assess(&document, &one).unwrap().violations().len(), 1);

    let other = Document::parse("<other/>").unwrap();
    assert!(!schema.assess(&other, &options).unwrap().is_valid());
    let lax = ValidationOptions { root: RootMode::Lax, ..ValidationOptions::default() };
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
