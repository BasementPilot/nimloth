//! Results and their serialization (§25, §26).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::{compile, document, fails, invalid, local, refuses};
use nimloth_xslt::Transformation;

fn serialized(output: &str, content: &str) -> String {
    let text = common::sheet(&format!("<xsl:template name='xsl:initial-template'>{content}</xsl:template>"));
    let indent = if output.contains("indent=") { "" } else { "indent='no'" };
    let text = text
        .replace("omit-xml-declaration='yes' indent='no'", &format!("{output} omit-xml-declaration='yes' {indent}"));
    let sheet = nimloth_xslt::Stylesheet::parse(&text).unwrap();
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
    assert!(Transformation::new(&sheet).initial_template(local("t")).run().into_result().unwrap_err().is("SENR0001"));
}

/// Results become trees by sequence normalization, so what cannot be in them is
/// an error of serialization, not one of constructing a node (§2.3.6.1).
#[test]
fn items_that_no_result_can_have() {
    let code = |body: &str| {
        let sheet = compile(&format!("<xsl:template name='t'>{body}</xsl:template>")).unwrap();
        let run = Transformation::new(&sheet).initial_template(local("t")).output_uri("http://example.com/x").run();
        run.into_result().unwrap_err().code().local_name().to_owned()
    };
    for (item, inside) in [
        ("<xsl:sequence select='map{}'/>", "XTDE0450"),
        ("<xsl:sequence select='abs#1'/>", "XTDE0450"),
        ("<xsl:attribute name='a'/>", "XTDE0420"),
        ("<xsl:namespace name='a'>urn:a</xsl:namespace>", "XTDE0420"),
    ] {
        assert_eq!(code(item), "SENR0001", "{item}");
        assert_eq!(code(&format!("<a/>{item}")), "SENR0001", "{item}");
        assert_eq!(code(&format!("<xsl:result-document href='y'>{item}</xsl:result-document>")), "SENR0001", "{item}");
        assert_eq!(code(&format!("<xsl:document>{item}</xsl:document>")), inside, "{item}");
        assert_eq!(code(&format!("<xsl:variable name='v'>{item}</xsl:variable>{{$v}}")), inside, "{item}");
    }
    assert_eq!(code("<a><xsl:sequence select='map{}'/></a>"), "XTDE0450");
    assert_eq!(code("<a><b/><xsl:attribute name='a'/></a>"), "XTDE0410");
}

/// The result with `disable-output-escaping` in effect, and without.
#[track_caller]
fn unescaped(declarations: &str, with: &str, without: &str) {
    for (allow, expected) in [(true, with), (false, without)] {
        let builder = nimloth_xslt::Stylesheet::builder().allow_unescaped_output(allow);
        let sheet = common::compile_with(builder, declarations).unwrap_or_else(|e| panic!("{e}\n{declarations}"));
        assert_eq!(sheet.warnings().is_empty(), allow, "{declarations}");
        let source = document("in.xml", "<r>&lt;</r>");
        let results = Transformation::new(&sheet).source(source.root()).run().into_result().unwrap();
        assert_eq!(results.principal().serialize().unwrap(), expected, "{declarations}");
    }
}

/// A text node that is not escaped.
const RAW: &str = "<xsl:text disable-output-escaping='yes'>&lt;b>&amp;</xsl:text>";

#[test]
fn output_without_escaping() {
    let body = |content: &str, with: &str, without: &str| {
        unescaped(&format!("<xsl:template match='/'>{content}</xsl:template>"), with, without);
    };
    let escaped = "&lt;b&gt;&amp;";
    // Only these characters, also within one text node.
    body(
        &format!("<a>&lt;{RAW}&lt;{RAW}{RAW}></a>"),
        "<a>&lt;<b>&&lt;<b>&<b>&&gt;</a>",
        &format!("<a>&lt;{escaped}&lt;{escaped}{escaped}&gt;</a>"),
    );
    body("<a><xsl:value-of select='r' disable-output-escaping='yes'/></a>", "<a><</a>", "<a>&lt;</a>");
    body("<a><xsl:text disable-output-escaping='yes'>{r}&lt;</xsl:text></a>", "<a><<</a>", "<a>&lt;&lt;</a>");
    body(RAW, "<b>&", escaped);
    // Through instructions and templates that write to the result.
    let rule = format!("<xsl:template match='r' as='item()*'>{RAW}</xsl:template><xsl:template match='/'>");
    let content = "<a><xsl:apply-templates/><xsl:try><xsl:apply-templates/><xsl:catch/></xsl:try>\
                   <xsl:where-populated><c><xsl:apply-templates/></c></xsl:where-populated></a></xsl:template>";
    unescaped(
        &format!("{rule}{content}"),
        "<a><b>&<b>&<c><b>&</c></a>",
        &format!("<a>{escaped}{escaped}<c>{escaped}</c></a>"),
    );
    // Not in temporary output state, nor in what has no text nodes.
    let ignored = format!(
        "<a><xsl:variable name='v'>{RAW}</xsl:variable><xsl:copy-of select='$v'/><xsl:variable name='s' as='text()'>{RAW}</xsl:variable>\
         <xsl:sequence select='$s'/><xsl:value-of>{RAW}</xsl:value-of></a>"
    );
    let expected = format!("<a>{escaped}{escaped}{escaped}</a>");
    body(&ignored, &expected, &expected);
    let attribute = format!("<a><xsl:attribute name='x'>{RAW}</xsl:attribute><xsl:comment>{RAW}</xsl:comment></a>");
    body(&attribute, "<a x=\"&lt;b&gt;&amp;\"><!--<b>&--></a>", "<a x=\"&lt;b&gt;&amp;\"><!--<b>&--></a>");
}

#[test]
fn output_without_escaping_and_parameters() {
    let body = |output: &str, content: &str, with: &str, without: &str| {
        unescaped(&format!("{output}<xsl:template match='/'>{content}</xsl:template>"), with, without);
    };
    // No CDATA sections (§26.2).
    let content = format!("<t>x&lt;{RAW}y</t>");
    body(
        "<xsl:output cdata-section-elements='t'/>",
        &content,
        "<t><![CDATA[x<]]><b>&<![CDATA[y]]></t>",
        "<t><![CDATA[x<<b>&y]]></t>",
    );
    // No character maps.
    let map = "<xsl:character-map name='m'><xsl:output-character character='b' string='!'/></xsl:character-map>\
               <xsl:output use-character-maps='m'/>";
    body(map, &format!("<a>b{RAW}</a>"), "<a>!<b>&</a>", "<a>!&lt;!&gt;&amp;</a>");
    // Characters that the encoding lacks stay references.
    let content = "<a><xsl:text disable-output-escaping='yes'>&lt;&#x20AC;></xsl:text></a>";
    body("<xsl:output encoding='us-ascii'/>", content, "<a><&#x20AC;></a>", "<a>&lt;&#x20AC;&gt;</a>");
    body("<xsl:output method='html' version='5'/>", &format!("<p>{RAW}</p>"), "<p><b>&</p>", "<p>&lt;b&gt;&amp;</p>");
    body("<xsl:output method='text'/>", RAW, "<b>&", "<b>&");
    // Normalization does not reach over them.
    let content = "<a>e<xsl:text disable-output-escaping='yes'>&lt;</xsl:text>e&#x301;</a>";
    body("<xsl:output normalization-form='NFC'/>", content, "<a>e<\u{E9}</a>", "<a>e&lt;\u{E9}</a>");
    invalid("<xsl:template match='/'><xsl:text disable-output-escaping='maybe'/></xsl:template>", "XTSE0020");
}

#[test]
fn validated_output_without_escaping() {
    let schema = "<xsl:import-schema><xs:schema><xs:element name='a'><xs:complexType mixed='true'><xs:sequence>\
                  <xs:element name='s' type='xs:string'/><xs:element name='t' type='xs:token'/></xs:sequence></xs:complexType>\
                  </xs:element></xs:schema></xsl:import-schema>";
    let content = format!("<xsl:copy validation='strict'><a>{RAW}<s>x{RAW}</s><t>{RAW}</t></a></xsl:copy>");
    let escaped = "&lt;b&gt;&amp;";
    unescaped(
        &format!("{schema}<xsl:template match='/'>{content}</xsl:template>"),
        "<a><b>&<s>x<b>&</s><t><b>&</t></a>",
        &format!("<a>{escaped}<s>x{escaped}</s><t>{escaped}</t></a>"),
    );
}

#[test]
fn default_version_of_html() {
    let run = |output: &str, content: &str, version: &str| {
        let text = format!("<xsl:output {output}/><xsl:template match='/'>{content}</xsl:template>");
        let sheet = compile(&text).unwrap();
        let source = document("in.xml", "<r/>");
        let run = Transformation::new(&sheet).source(source.root()).default_html_version(version);
        run.run().into_result().and_then(|r| r.principal().serialize())
    };
    assert_eq!(run("method='html'", "<html><br/></html>", "4.01").unwrap(), "<html><br></html>");
    assert_eq!(run("method='html'", "<html><br/></html>", "5").unwrap(), "<!DOCTYPE html><html><br></html>");
    // The stylesheet has the last word.
    let html5 = "<!DOCTYPE html><html><br></html>";
    assert_eq!(run("method='html' version='5'", "<html><br/></html>", "4.01").unwrap(), html5);
    assert_eq!(run("method='html' html-version='5'", "<html><br/></html>", "4.01").unwrap(), html5);
    assert!(run("method='html'", "<p>&#x9F;</p>", "4.01").unwrap_err().is("SERE0014"));
    assert!(run("method='html'", "<p/>", "7").unwrap_err().is("SESU0013"));
    assert_eq!(run("method='xml'", "<p/>", "7").unwrap(), "<p/>");
    // For nodes in JSON as well, and the meta element for a `head` of XHTML.
    let head =
        "<xsl:map><xsl:map-entry key='1'><x:head xmlns:x='http://www.w3.org/1999/xhtml'/></xsl:map-entry></xsl:map>";
    let json = run("method='json' json-node-output-method='html' build-tree='no'", head, "4.01").unwrap();
    assert!(json.contains("charset=UTF-8\\\"><\\/x:meta><\\/x:head>"), "{json}");
}

#[test]
fn default_language() {
    let mut resources = nimloth_functions::Resources::new();
    resources.set_default_language("fr-CA").unwrap();
    let resources = std::sync::Arc::new(resources);
    let content = "<xsl:template match='/'><xsl:number value='2' format='w'/>;<xsl:number value='2' format='w' lang='de'/> \
                   {default-language()} {format-integer(3, 'w')} {format-date(xs:date('2026-02-01'), '[MNn]')}</xsl:template>";
    let sheet = compile(content).unwrap();
    let source = document("in.xml", "<r/>");
    let run = Transformation::new(&sheet).resources(resources).source(source.root());
    let text = run.run().into_result().unwrap().principal().serialize().unwrap();
    assert_eq!(text, "deux;zwei fr-CA trois F\u{E9}vrier");
}
