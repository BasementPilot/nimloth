//! Documents that are validated while they are read (§2.12, §18.1.1, ADR 0031).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use std::io::Cursor;
use std::sync::Arc;

use common::{BASE, compile};
use nimloth_functions::Resources;
use nimloth_xdm::QName;
use nimloth_xslt::{Outcome, Transformation};

/// Orders with keys, references to them, IDs, defaults, a list, and a type
/// with an assertion.
const ORDERS: &str = "<xsl:import-schema><xs:schema elementFormDefault='qualified'>
  <xs:element name='orders'>
    <xs:complexType><xs:sequence>
      <xs:element name='note' type='xs:string' minOccurs='0'/>
      <xs:element name='order' type='order' minOccurs='0' maxOccurs='unbounded'/>
      <xs:element name='range' type='range' minOccurs='0' maxOccurs='unbounded'/>
      <xs:element name='ref' type='xs:int' minOccurs='0' maxOccurs='unbounded'/>
      <xs:element name='id' type='xs:IDREF' minOccurs='0' maxOccurs='unbounded'/>
    </xs:sequence></xs:complexType>
    <xs:key name='number'><xs:selector xpath='order'/><xs:field xpath='@n'/></xs:key>
    <xs:keyref name='known' refer='number'><xs:selector xpath='ref'/><xs:field xpath='.'/></xs:keyref>
    <xs:unique name='once'><xs:selector xpath='.//item'/><xs:field xpath='sku'/><xs:field xpath='@side|size'/></xs:unique>
  </xs:element>
  <xs:complexType name='order'><xs:sequence>
      <xs:element name='item' minOccurs='0' maxOccurs='unbounded'><xs:complexType><xs:sequence>
        <xs:element name='sku' type='xs:decimal'/><xs:element name='size' type='xs:decimal' minOccurs='0'/>
      </xs:sequence><xs:attribute name='side' type='xs:decimal'/></xs:complexType></xs:element>
      <xs:element name='tags' type='tags' default='a b' minOccurs='0'/>
      <xs:element name='gone' type='xs:date' nillable='true' minOccurs='0'/>
    </xs:sequence>
    <xs:attribute name='n' type='xs:int' use='required'/><xs:attribute name='open' type='xs:boolean' default='1'/>
    <xs:attribute name='key' type='xs:ID'/>
  </xs:complexType>
  <xs:complexType name='range'><xs:sequence><xs:element name='part' type='part' maxOccurs='unbounded'/></xs:sequence>
    <xs:attribute name='min' type='xs:int'/><xs:attribute name='max' type='xs:int'/>
    <xs:assert test='@min le @max'/><xs:assert test='count(part) le 3'/></xs:complexType>
  <xs:complexType name='part'><xs:simpleContent><xs:extension base='xs:int'>
    <xs:attribute name='of' type='xs:int'/><xs:assert test='$value le @of'/></xs:extension></xs:simpleContent></xs:complexType>
  <xs:simpleType name='tags'><xs:list itemType='xs:NCName'/></xs:simpleType>
</xs:schema></xsl:import-schema>";

fn start() -> QName {
    QName::new(Some("http://www.w3.org/1999/XSL/Transform"), "initial-template")
}

fn run(declarations: &str, source: &str, remembered: Option<usize>) -> Outcome {
    let sheet = compile(declarations).unwrap_or_else(|e| panic!("{e}\n{declarations}"));
    let bytes = source.as_bytes().to_vec();
    let mut resources = Resources::new();
    resources.add_reader(&format!("{BASE}in.xml"), move || Ok(Box::new(Cursor::new(bytes.clone()))));
    resources.add_reader(&format!("{BASE}2.xml"), || Ok(Box::new(Cursor::new("<orders><order n='5'/></orders>"))));
    let mut run = Transformation::new(&sheet).resources(Arc::new(resources)).initial_template(start());
    if let Some(size) = remembered {
        run = run.remembered_part_size(size);
    }
    run.run()
}

fn text(outcome: Outcome) -> String {
    let result = outcome.into_result().and_then(|r| r.principal().serialize());
    result.unwrap_or_else(|e| e.code().lexical())
}

/// The result is the same for a document in memory, and for one that is
/// validated as it is read, whatever is remembered.
#[track_caller]
fn check(validation: &str, content: &str, source: &str, expected: &str) {
    let declarations = |streamable: &str| {
        format!(
            "{ORDERS}<xsl:strip-space elements='*'/><xsl:mode name='m' streamable='yes' on-no-match='shallow-copy'/>\
             <xsl:template match='@n' mode='m'><xsl:attribute name='n' select='. + 1'/></xsl:template>\
             <xsl:template name='xsl:initial-template'><xsl:source-document href='{BASE}in.xml' {validation} streamable='{streamable}'>{content}\
             </xsl:source-document></xsl:template>"
        )
    };
    assert_eq!(text(run(&declarations("no"), source, None)), expected, "in memory\n{content}");
    for remembered in [None, Some(0), Some(700)] {
        let outcome = run(&declarations("yes"), source, remembered);
        // It can also fail before the first node is there.
        let failed = expected.starts_with("err:") || expected.starts_with("nmlt:");
        assert!(failed || outcome.streamed_documents() == 1, "not streamed\n{content}");
        assert_eq!(text(outcome), expected, "streamed, {remembered:?}\n{content}");
    }
}

const SOURCE: &str = "<orders>
  <order n='1' key='k1'><item><sku>7</sku></item><item side='2'><sku>7.0</sku></item><tags/></order>
  <order n=' 2 ' open='0'><item><sku>8</sku><size>1</size></item><tags> x  y </tags><gone xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xsi:nil='true'/></order>
  <range min='1' max='2'><part of='3'>2</part> <part of='3'>3</part></range>
  <ref>1</ref><ref> 02 </ref><id>k1</id>
</orders>";

#[test]
fn types_and_values() {
    for (content, expected) in [
        // Values have their types and not only their texts.
        (
            "<xsl:for-each select='orders/order'>{@n + 1},{@open instance of attribute(*, xs:boolean)},{data(@open)} </xsl:for-each>",
            "2,true,true 3,true,false ",
        ),
        ("{sum(orders/ref)}", "3"),
        (
            "<xsl:for-each select='orders/order/tags'>{let $d := data(.) return (count($d) || ':', $d)};</xsl:for-each>",
            "2: a b;2: x y;",
        ),
        (
            "<xsl:for-each select='orders/order'><xsl:value-of select='tags ! (. instance of element(*, tags))'/></xsl:for-each>",
            "truetrue",
        ),
        ("<xsl:for-each select='orders/order/gone'>{nilled(.)}{count(data(.))}</xsl:for-each>", "true0"),
        (
            "<xsl:iterate select='orders/*'><xsl:choose><xsl:when test='. instance of element(*, order)'>o</xsl:when><xsl:otherwise>{name()} </xsl:otherwise></xsl:choose></xsl:iterate>",
            "oorange ref ref id ",
        ),
        ("<xsl:for-each select='outermost(//part)'>{. * 2} </xsl:for-each>", "4 6 "),
        // White space in content of elements only is not part of the data model (XDM §6.7.4).
        ("{count(orders/range/node())}", "2"),
        ("{count(orders/node())}", "6"),
        (
            "<xsl:apply-templates select='orders' mode='m'/>",
            "<orders><order n=\"2\" key=\"k1\" open=\"true\"><item><sku>7</sku></item><item side=\"2\"><sku>7.0</sku></item><tags>a b</tags></order>\
             <order n=\"3\" open=\"0\"><item><sku>8</sku><size>1</size></item><tags>x y</tags><gone xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" xsi:nil=\"true\"/></order>\
             <range min=\"1\" max=\"2\"><part of=\"3\">2</part><part of=\"3\">3</part></range><ref>1</ref><ref>02</ref><id>k1</id></orders>",
        ),
        (
            "<xsl:fork><xsl:sequence><a>{sum(orders/ref)}</a></xsl:sequence><xsl:sequence><b>{count(orders/order/item)}</b></xsl:sequence>\
             <xsl:sequence><c><xsl:for-each select='orders/order'>{@n * 2} </xsl:for-each></c></xsl:sequence></xsl:fork>",
            "<a>3</a><b>3</b><c>2 4 </c>",
        ),
    ] {
        let expected = expected.replace("open=\"true\"", "open=\"1\"");
        check("validation='strict'", content, SOURCE, &expected);
    }
}

#[test]
fn kinds_of_validation() {
    let typed = "<xsl:for-each select='*/*'>{(. instance of element(*, xs:int), . instance of element(*, xs:untyped))} </xsl:for-each>";
    check("validation='lax'", typed, "<orders><ref>1</ref></orders>", "err:XTTE1515");
    check("validation='lax'", typed, "<other><x>1</x></other>", "false false ");
    check("validation='strict'", typed, "<other><x>1</x></other>", "err:XTTE1512");
    check("validation='preserve'", typed, "<orders><x>1</x></orders>", "false true ");
    check("type='xs:untyped'", typed, "<orders><x>1</x></orders>", "false true ");
    check("type='order'", "{*/@n + 1}", "<any n='4'/>", "5");
    check("type='order'", "{*/@n + 1}", "<any n='a'/>", "err:XTTE1540");
    check("type='xs:int'", "{data(*) + 1}", "<any> 4 <!--c--></any>", "5");
    // The annotations of the source can be unwanted.
    let sheet = |streamable: &str| {
        format!(
            "{ORDERS}<xsl:template name='xsl:initial-template'><xsl:source-document href='{BASE}in.xml' validation='strict' streamable='{streamable}'>\
             <xsl:for-each select='orders/order'>{{@n instance of attribute(*, xs:untypedAtomic)}}{{@open}}</xsl:for-each></xsl:source-document></xsl:template>"
        )
    };
    let stripped = |streamable: &str| {
        let module = common::sheet(&sheet(streamable)).replacen(
            "version='3.0'",
            "version='3.0' input-type-annotations='strip'",
            1,
        );
        let sheet = nimloth_xslt::Stylesheet::builder().compile(&common::document("main.xsl", &module).root()).unwrap();
        let mut resources = Resources::new();
        resources.add_reader(&format!("{BASE}in.xml"), || Ok(Box::new(Cursor::new(SOURCE))));
        text(Transformation::new(&sheet).resources(Arc::new(resources)).initial_template(start()).run())
    };
    assert_eq!(stripped("yes"), "true1true0");
    assert_eq!(stripped("no"), "true1true0");
}

#[test]
fn violations() {
    let copy = "<xsl:copy-of select='.'/>";
    for (from, to, code) in [
        // Content models, values, attributes.
        ("<ref>1</ref>", "<x/>", "XTTE1510"),
        ("<ref>1</ref>", "<ref>a</ref>", "XTTE1510"),
        (" n='1'", "", "XTTE1510"),
        ("<sku>8</sku>", "", "XTTE1510"),
        ("<tags/>", "text", "XTTE1510"),
        // Assertions, also of a type with simple content in another such element.
        ("min='1'", "min='3'", "XTTE1510"),
        ("of='3'>3", "of='2'>3", "XTTE1510"),
        // Keys and references, with the value and not the text.
        ("n=' 2 '", "n='01'", "XTTE1510"),
        ("<ref>1</ref>", "<ref>3</ref>", "XTTE1510"),
        ("side='2'", "side='2' ><sku>7</sku></item><item side='2.0'", "XTTE1510"),
        // IDs
        ("<id>k1</id>", "<id>k2</id>", "XTTE1555"),
        (" open='0'", " key='k1'", "XTTE1555"),
        // Not well-formed after all.
        ("</orders>", "</order>", "nmlt:NMLT0003"),
    ] {
        assert!(SOURCE.contains(from), "{from}");
        let code = if code.starts_with("nmlt") { code.to_owned() } else { format!("err:{code}") };
        check("validation='strict'", copy, &SOURCE.replacen(from, to, 1), &code);
    }
    // An error of the instruction that reads the document, and not of one in it.
    let caught = "<xsl:try><xsl:value-of select='sum(orders/ref)'/><xsl:catch>caught</xsl:catch></xsl:try>";
    let invalid = SOURCE.replacen("<ref>1</ref>", "<ref>a</ref>", 1);
    let sheet = format!(
        "{ORDERS}<xsl:template name='xsl:initial-template'><xsl:try><xsl:source-document href='{BASE}in.xml' validation='strict' streamable='yes'>{caught}\
         </xsl:source-document><xsl:catch errors='err:XTTE1510' xmlns:err='http://www.w3.org/2005/xqt-errors'>outside</xsl:catch></xsl:try></xsl:template>"
    );
    assert_eq!(text(run(&sheet, &invalid, None)), "outside");
    // The message says where it is.
    let sheet = sheet.replace("<xsl:try>", "").replace("</xsl:try>", "");
    let sheet = sheet.replace("<xsl:catch>caught</xsl:catch>", "");
    let sheet = sheet.replace(
        "<xsl:catch errors='err:XTTE1510' xmlns:err='http://www.w3.org/2005/xqt-errors'>outside</xsl:catch>",
        "",
    );
    let error = run(&sheet, &invalid, None).into_result().map(|_| ()).unwrap_err();
    assert!(error.to_string().contains("at /orders/ref, line 5"), "{error}");
}

#[test]
fn merging() {
    let sheet = |validation: &str, streamable: &str| {
        format!(
            "{ORDERS}<xsl:template name='xsl:initial-template'><xsl:merge><xsl:merge-source for-each-source=\"'{BASE}in.xml', '{BASE}2.xml'\" \
             select='orders/order' {validation} streamable='{streamable}'><xsl:merge-key select='@n'/></xsl:merge-source>\
             <xsl:merge-action>{{current-merge-key() instance of xs:int}}{{current-merge-key()}} </xsl:merge-action></xsl:merge></xsl:template>"
        )
    };
    let source = "<orders><order n='1'/><order n='10'/></orders>";
    let outcome = run(&sheet("validation='strict'", "yes"), source, None);
    assert_eq!(outcome.streamed_documents(), 2);
    assert_eq!(text(outcome), "true1 true5 true10 ");
    assert_eq!(text(run(&sheet("validation='strict'", "no"), source, None)), "true1 true5 true10 ");
    let error = text(run(&sheet("validation='strict'", "yes"), "<orders><order n='x'/></orders>", None));
    assert_eq!(error, "err:XTTE1510");
}

/// What is needed for a document does not grow with it, also if it has keys and
/// many small elements with assertions.
#[test]
fn large_documents() {
    let items = 1000;
    let ranges = "<range min='1' max='2'><part of='3'>2</part></range>\n";
    let orders = (0..items).map(|i| format!("<order n='{i}'><item><sku>{i}</sku></item></order>"));
    let source = format!("<orders>{}{}<ref>77</ref></orders>", orders.collect::<String>(), ranges.repeat(items));
    check("validation='strict'", "{count(orders/order/item/sku)}", &source, "1000");
    check(
        "validation='strict'",
        "<xsl:fork><xsl:sequence>{sum(orders/order/@n)} </xsl:sequence><xsl:sequence>{sum(orders/range/part)}</xsl:sequence></xsl:fork>",
        &source,
        "499500 2000",
    );
    let twice = source.replace("<order n='999'>", "<order n='1'>");
    check("validation='strict'", "{count(orders/order/item/sku)}", &twice, "err:XTTE1510");
}
