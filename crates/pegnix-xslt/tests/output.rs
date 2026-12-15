//! Results and their serialization (§25, §26).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::{compile, document, fails, invalid, local, refuses};
use pegnix_xslt::Transformation;

fn serialized(output: &str, content: &str) -> String {
    let text = common::sheet(&format!("<xsl:template name='xsl:initial-template'>{content}</xsl:template>"));
    let indent = if output.contains("indent=") { "" } else { "indent='no'" };
    let text = text
        .replace("omit-xml-declaration='yes' indent='no'", &format!("{output} omit-xml-declaration='yes' {indent}"));
    let sheet = pegnix_xslt::Stylesheet::parse(&text).unwrap();
    Transformation::new(&sheet).run().into_result().unwrap().principal().serialize().unwrap()
}

#[test]
fn output_declarations() {
    assert_eq!(serialized("indent='yes'", "<a><b/></a>"), "<a>\n  <b/>\n</a>");
    assert_eq!(serialized("method='text'", "<a>x&lt;</a>"), "x<");
    assert_eq!(
        serialized("method='json'", "<xsl:map><xsl:map-entry key='\"a\"' select='1'/></xsl:map>").replace(' ', ""),
        "{\"a\":1}"
    );
    assert_eq!(serialized("method='html' html-version='5'", "<html><br/></html>"), "<!DOCTYPE html><html><br></html>");
    assert_eq!(serialized("doctype-system='s'", "<a/>"), "<!DOCTYPE a SYSTEM \"s\"><a/>");
    assert_eq!(serialized("cdata-section-elements='b'", "<a><b>&lt;</b></a>"), "<a><b><![CDATA[<]]></b></a>");
    assert_eq!(serialized("item-separator='|'", "<xsl:sequence select='1 to 3'/>"), "1|2|3");
    assert_eq!(serialized("method='adaptive' build-tree='no'", "<xsl:sequence select='1, \"a\"'/>"), "1\n\"a\"");
    assert_eq!(
        serialized("method='xhtml'", "<p xmlns='http://www.w3.org/1999/xhtml'/>"),
        "<p xmlns=\"http://www.w3.org/1999/xhtml\"></p>"
    );
    // Declarations are merged.
    assert_eq!(
        serialized("cdata-section-elements='b'/><xsl:output cdata-section-elements='c'", "<a><b>x</b><c>y</c></a>"),
        "<a><b><![CDATA[x]]></b><c><![CDATA[y]]></c></a>"
    );
    invalid("<xsl:output indent='yes'/>", "XTSE1560");
    invalid("<xsl:output method='other'/>", "XTSE1570");
    invalid("<xsl:output use-character-maps='none'/>", "XTSE1590");
}

#[test]
fn character_maps() {
    let map = "<xsl:character-map name='m' use-character-maps='n'><xsl:output-character character='x' string='&lt;X>'/></xsl:character-map>\
               <xsl:character-map name='n'><xsl:output-character character='y' string='Y'/></xsl:character-map>";
    let sheet = compile(&format!("{map}<xsl:output use-character-maps='m'/><xsl:template name='xsl:initial-template'><a b='x'>xyz</a></xsl:template>")).unwrap();
    let text = Transformation::new(&sheet).run().into_result().unwrap().principal().serialize().unwrap();
    assert_eq!(text, "<a b=\"<X>\"><X>Yz</a>");
    invalid("<xsl:character-map name='m' use-character-maps='m'/>", "XTSE1600");
    invalid("<xsl:character-map name='m' use-character-maps='n'/>", "XTSE1590");
    invalid("<xsl:character-map name='m'/><xsl:character-map name='m'/>", "XTSE1580");
}

#[test]
fn result_documents() {
    let sheet = compile(
        "<xsl:output name='t' method='text'/><xsl:template match='/'><xsl:result-document href='a.txt' format='t'><x>1&lt;</x></xsl:result-document>\
         <xsl:result-document href='b.xml' indent='{\"no\"}'><b/></xsl:result-document>main{current-output-uri()}</xsl:template>",
    )
    .unwrap();
    let source = document("in.xml", "<r/>");
    let run = Transformation::new(&sheet).source(source.root()).output_uri("http://example.com/out/main.xml").run();
    let results = run.into_result().unwrap();
    assert_eq!(results.principal().serialize().unwrap(), "mainhttp://example.com/out/main.xml");
    assert_eq!(results.principal().uri(), Some("http://example.com/out/main.xml"));
    assert!(!results.principal_is_absent());
    let others: Vec<_> = results.secondary().iter().map(|r| (r.uri().unwrap(), r.serialize().unwrap())).collect();
    assert_eq!(
        others,
        [("http://example.com/out/a.txt", "1<".to_owned()), ("http://example.com/out/b.xml", "<b/>".to_owned())]
    );
    let twice = "<xsl:result-document href='{1}'/><xsl:result-document href='1'/>";
    refuses(twice, "<r/>", "XTDE1490");
    refuses("x<xsl:result-document>y</xsl:result-document>", "<r/>", "XTDE1490");
    refuses("<xsl:variable name='v'><xsl:result-document href='a'/></xsl:variable>{$v}", "<r/>", "XTDE1480");
    refuses("<xsl:result-document href='a' format='{\"none\"}'/>", "<r/>", "XTDE1460");
    refuses("<xsl:result-document href='a' method='{\"none\"}'/>", "<r/>", "XTSE1570");
    fails(
        "<xsl:function name='f:f'><xsl:result-document href='a'/></xsl:function><xsl:template match='/'>{f:f()}</xsl:template>",
        "<r/>",
        "XTDE1480",
    );
    // A document that is read and written.
    let both = "<xsl:variable name='d' select='doc(\"in.xml\")'/>{$d}<xsl:result-document href='in.xml'/>";
    let sheet = compile(&format!("<xsl:template match='/'>{both}</xsl:template>")).unwrap();
    let resources = common::files(&[("in.xml", "<r/>")]);
    let run =
        Transformation::new(&sheet).source(source.root()).resources(resources).output_uri("http://example.com/x").run();
    assert!(run.into_result().unwrap_err().is("XTDE1500"));
}

#[test]
fn raw_results() {
    let sheet =
        compile("<xsl:template name='t' as='item()*'><xsl:sequence select='1 to 3, abs#1'/></xsl:template>").unwrap();
    let run = Transformation::new(&sheet).initial_template(local("t")).build_tree(false).run();
    let results = run.into_result().unwrap();
    assert_eq!(results.principal().value().len(), 4);
    assert!(results.principal().document().is_none());
    assert!(results.principal().serialize().unwrap_err().is("SENR0001"));
    assert!(Transformation::new(&sheet).initial_template(local("t")).run().into_result().unwrap_err().is("XTDE0450"));
}
