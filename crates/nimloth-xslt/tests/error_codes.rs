//! One example for each error code that no other test of this crate needs.
//! `tests/integration/tests/error_codes.rs` checks that none is missing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{compile_with, document, fails, files, invalid, refuses, sheet};
use nimloth_xslt::{Stylesheet, Transformation};

/// A declaration of elements for tests with types.
const SCHEMA: &str = "<xsl:import-schema><xs:schema>\
    <xs:element name='q' type='xs:QName'/><xs:attribute name='q' type='xs:QName'/>\
    <xs:simpleType name='name'><xs:restriction base='xs:QName'/></xs:simpleType>\
    <xs:complexType name='c'><xs:sequence/></xs:complexType>\
    <xs:element name='ids'><xs:complexType><xs:sequence>\
      <xs:element name='i' type='xs:IDREF' maxOccurs='9'/></xs:sequence></xs:complexType></xs:element>\
    </xs:schema></xsl:import-schema>";

#[track_caller]
fn typed(content: &str, code: &str) {
    fails(&format!("{SCHEMA}<xsl:template match='/'>{content}</xsl:template>"), "<a/>", code);
}

/// The content of a template, which must be wrong before it runs.
#[track_caller]
fn bad(content: &str, code: &str) {
    invalid(&format!("<xsl:template match='/'>{content}</xsl:template>"), code);
}

#[test]
fn names_and_uris() {
    refuses("<xsl:element name='{\"p:a\"}'/>", "<a/>", "XTDE0830");
    refuses("<xsl:sequence select=\"key('p:k', 'a')\"/>", "<a/>", "XTDE1260");
    refuses("<xsl:result-document method='{\"p:m\"}'/>", "<a/>", "XTDE0290");
    refuses("<a><xsl:attribute name='a' namespace='http://www.w3.org/2000/xmlns/'/></a>", "<a/>", "XTDE0865");
    refuses("<a><xsl:namespace name='a' select=\"'http://www.w3.org/2000/xmlns/'\"/></a>", "<a/>", "XTDE0905");
    bad("<xsl:call-template name='p:a'/>", "XTSE0280");
    bad("<a xsl:exclude-result-prefixes='#default'/>", "XTSE0809");
    bad("<a xsl:extension-element-prefixes='none'/>", "XTSE1430");
    invalid("<xsl:namespace-alias stylesheet-prefix='none' result-prefix='f'/>", "XTSE0812");
    invalid(
        "<xsl:namespace-alias stylesheet-prefix='f' result-prefix='xs'/>\
         <xsl:namespace-alias stylesheet-prefix='f' result-prefix='fn'/>",
        "XTSE0810",
    );
}

#[test]
fn documents() {
    refuses(
        "<xsl:variable name='t' as='text()'><xsl:text>in.xml</xsl:text></xsl:variable><xsl:sequence select='document($t)'/>",
        "<a/>",
        "XTDE1162",
    );
    let run = |select: &str| {
        let sheet = sheet(&format!("<xsl:template match='/'><xsl:sequence select=\"{select}\"/></xsl:template>"));
        let sheet = Stylesheet::builder().compile(&document("main.xsl", &sheet).root()).unwrap();
        let source = document("in.xml", "<a/>");
        let resources = files(&[("other.xml", "<b xml:id='x'>1</b>")]);
        Transformation::new(&sheet)
            .source(source.root())
            .resources(resources)
            .run()
            .into_result()?
            .principal()
            .serialize()
    };
    assert_eq!(run("string(document('other.xml#x'))").unwrap(), "1");
    assert_eq!(run("count(document('other.xml#y'))").unwrap(), "0");
    assert_eq!(run("string(document('other.xml#%78'))").unwrap(), "1");
    assert_eq!(run("string(document('other.xml#element(/1)'))").unwrap(), "1");
    assert_eq!(run("count(document('other.xml#'))").unwrap(), "1");
    for wrong in ["xpointer(", "1", "%25", "%ff"] {
        assert!(run(&format!("document('other.xml#{wrong}')")).unwrap_err().is("XTDE1160"), "{wrong}");
    }
    // The same relative reference with the base URI of the stylesheet is fine.
    assert_eq!(run("string(document('other.xml'))").unwrap(), "1");
}

#[test]
fn functions_that_need_a_node() {
    let key = "<xsl:key name='k' match='a' use='1'/>";
    let tree = "<xsl:variable name='e' as='element()'><a/></xsl:variable>";
    let in_function = |body: &str| {
        format!(
            "{key}<xsl:function name='f:f'>{body}</xsl:function><xsl:template match='/'><xsl:sequence select='f:f()'/></xsl:template>"
        )
    };
    fails(&in_function("<xsl:sequence select=\"key('k', 1)\"/>"), "<a/>", "XTDE1270");
    fails(
        &format!("{key}<xsl:template match='/'>{tree}<xsl:sequence select=\"key('k', 1, $e)\"/></xsl:template>"),
        "<a/>",
        "XTDE1270",
    );
    fails(&in_function("<xsl:sequence select='current()'/>"), "<a/>", "XTDE1360");
    refuses(&format!("{tree}{{$e/unparsed-entity-uri('e')}}"), "<a/>", "XTDE1370");
    refuses(&format!("{tree}{{$e/unparsed-entity-public-id('e')}}"), "<a/>", "XTDE1380");
    refuses(&format!("{tree}{{$e/id('a')}}"), "<a/>", "FODC0001");
    refuses(&format!("{tree}{{$e/idref('a')}}"), "<a/>", "FODC0001");
    let accumulator =
        "<xsl:accumulator name='n' initial-value='0'><xsl:accumulator-rule match='a' select='1'/></xsl:accumulator>";
    let before = "<xsl:sequence select=\"accumulator-before('n')\"/>";
    fails(&format!("{accumulator}{}", in_function(before)), "<a/>", "XTDE3350");
    // The mode does not name the accumulator.
    fails(&format!("{accumulator}<xsl:template match='/'>{before}</xsl:template>"), "<a/>", "XTDE3362");
    fails(&in_function("<xsl:apply-templates/>"), "<a/>", "XTTE0510");
    fails(&in_function("<xsl:copy/>"), "<a/>", "XTTE0945");
}

#[test]
fn versions_1_0_and_rollback() {
    refuses("<a xsl:version='1.0'><xsl:value-of select='f:none(1)'/></a>", "<a/>", "XTDE1425");
    // Not evaluated, so no error.
    common::yields(
        "<a xsl:version='1.0'><xsl:if test='false()'><xsl:value-of select='f:none(1)'/></xsl:if></a>",
        "<a/>",
        "<a/>",
    );
    refuses(
        "<xsl:try rollback-output='no'><b/><xsl:sequence select='error()'/><xsl:catch>c</xsl:catch></xsl:try>",
        "<a/>",
        "XTDE3530",
    );
}

#[test]
fn structure_of_stylesheets() {
    bad("<xsl:import href='a.xsl'/>", "XTSE0190");
    invalid("<xsl:strip-space elements='a'>a</xsl:strip-space>", "XTSE0260");
    bad("<xsl:value-of-none/>", "XTSE0010");
    invalid("<xsl:output xml:space='preserve'> </xsl:output>", "XTSE0260");
    invalid("<xsl:template match='a + b'/>", "XTSE0340");
    invalid("<xsl:template match='a' priority='high'/>", "XTSE0530");
    invalid("<xsl:template match='a' priority='1e0'/>", "XTSE0530");
    bad("<xsl:perform-sort select='a'><xsl:sort/><b/></xsl:perform-sort>", "XTSE1040");
    invalid("<xsl:template match='a[current-group()]'/>", "XTSE1060");
    invalid("<xsl:template match='a[current-grouping-key()]'/>", "XTSE1070");
    invalid("<xsl:template match='a[current-merge-group()]'/>", "XTSE3470");
    invalid("<xsl:template match='a[current-merge-key()]'/>", "XTSE3500");
    invalid("<xsl:key name='k' match='a' use='1' collation='urn:none'/>", "XTSE1210");
    invalid(
        "<xsl:key name='k' match='a' use='1'/>\
         <xsl:key name='k' match='b' use='1' collation='http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive'/>",
        "XTSE1220",
    );
    invalid("<xsl:decimal-format zero-digit='1'/>", "XTSE1295");
    bad("<xsl:iterate select='a'><xsl:break select='1'>a</xsl:break></xsl:iterate>", "XTSE3125");
    invalid("<xsl:function name='f:f' streamability='absorbing'/>", "XTSE3155");
    bad("<xsl:map><xsl:map-entry key='1' select='2'>a</xsl:map-entry></xsl:map>", "XTSE3280");
    invalid("<xsl:global-context-item use='optional'/><xsl:global-context-item use='absent'/>", "XTSE3087");
    invalid("<xsl:global-context-item use='absent' as='element()'/>", "XTSE3089");
}

#[test]
fn several_modules() {
    let import = |main: &str, other: &str| {
        let other = sheet(other);
        let builder = Stylesheet::builder().resources(files(&[("other.xsl", &other)]));
        compile_with(builder, &format!("<xsl:import href='other.xsl'/>{main}"))
    };
    let variable = |value: &str| format!("<xsl:variable name='v' static='yes' select='{value}'/>");
    import(&variable("1"), &variable("1")).unwrap();
    assert!(import(&variable("1"), &variable("2")).unwrap_err().is("XTSE3450"));

    let module = |annotations: &str, rest: &str| {
        format!(
            "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform' input-type-annotations='{annotations}'>{rest}</xsl:stylesheet>"
        )
    };
    let build = |other: &str| {
        let other = module(other, "");
        let main = document("main.xsl", &module("strip", "<xsl:include href='other.xsl'/>"));
        Stylesheet::builder().resources(files(&[("other.xsl", &other)])).compile(&main.root())
    };
    build("unspecified").unwrap();
    build("strip").unwrap();
    assert!(build("preserve").unwrap_err().is("XTSE0265"));
    // The same with a shadow attribute, and where the package itself says nothing.
    let error = |main: &str, other: &str| {
        let main = document("main.xsl", main);
        Stylesheet::builder().resources(files(&[("other.xsl", other)])).compile(&main.root()).unwrap_err()
    };
    let main = module("strip", "<xsl:include href='other.xsl'/>");
    let shadow = module("preserve", "").replace(" input-", " _input-").replace("'preserve'", "'{\"preserve\"}'");
    assert!(error(&main, &shadow).is("XTSE0265"));
    let package = main.replace("xsl:stylesheet", "xsl:package").replace("'strip'", "'unspecified'");
    assert!(error(&package, &module("strip", "")).is("XTSE0265"));
    // The attributes of every module are checked.
    let wrong = |other: &str| {
        error(
            "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'><xsl:include href='other.xsl'/></xsl:stylesheet>",
            other,
        )
    };
    assert!(wrong(&module("none", "")).is("XTSE0020"));
    assert!(wrong(&module("strip", "").replace("version='3.0'", "version='3.0' none='1'")).is("XTSE0090"));
    assert!(wrong(&module("strip", "").replace("version='3.0'", "")).is("XTSE0010"));
}

#[test]
fn merging() {
    let merge = |sources: &str| {
        format!(
            "<xsl:merge>{sources}<xsl:merge-action><xsl:sequence select='current-merge-key()'/></xsl:merge-action></xsl:merge>"
        )
    };
    let source = |attributes: &str, keys: &str| format!("<xsl:merge-source {attributes}>{keys}</xsl:merge-source>");
    let key = "<xsl:merge-key select='.'/>";
    let two =
        |first: &str, second: &str| merge(&format!("{}{}", source("select='1'", first), source("select='2'", second)));
    common::yields(&two(key, key), "<a/>", "1 2");
    bad(&two(key, &format!("{key}{key}")), "XTSE2200");
    let named = source("name='s' select='1'", key);
    bad(&merge(&format!("{named}{named}")), "XTSE3190");
    bad(&merge(&source("select='1'", "<xsl:merge-key select='.'>a</xsl:merge-key>")), "XTSE3200");
    let mixed = format!("{}{}", source("select='1'", key), source("select=\"'a'\"", key));
    refuses(&merge(&mixed), "<a/>", "XTTE2230");
}

#[test]
fn types() {
    typed("<a><xsl:attribute name='b' type='c' select='1'/></a>", "XTSE1530");
    typed(
        "<xsl:variable name='a' as='attribute()'><xsl:attribute name='b'/></xsl:variable><xsl:copy-of select='$a' type='c'/>",
        "XTTE1535",
    );
    typed("<a><xsl:attribute name='b' type='name' select=\"'xs:a'\"/></a>", "XTTE1545");
    typed("<a><xsl:attribute name='q' validation='strict' select=\"'xs:a'\"/></a>", "XTTE1545");
    typed("<xsl:document validation='strict'><q>xs:a</q><q>xs:a</q></xsl:document>", "XTTE1550");
    typed("<xsl:document validation='strict'><ids><i>none</i></ids></xsl:document>", "XTTE1555");
    typed(
        "<xsl:variable name='q' as='element()'><q xmlns:p='urn:p' xsl:validation='strict'>p:a</q></xsl:variable>\
         <xsl:copy-of select='$q' copy-namespaces='no' validation='preserve'/>",
        "XTTE0950",
    );
    fails(
        &format!(
            "{SCHEMA}<xsl:mode name='m' typed='no'/><xsl:template match='/'><xsl:variable name='q'>\
             <q xmlns:p='urn:p' xsl:validation='strict'>p:a</q></xsl:variable><xsl:apply-templates select='$q/*' mode='m'/></xsl:template>"
        ),
        "<a/>",
        "XTTE3110",
    );
    invalid(&format!("{SCHEMA}<xsl:mode typed='strict'/><xsl:template match='none/b'/>"), "XTSE3105");
}

#[test]
fn evaluate() {
    refuses("<xsl:evaluate xpath=\"'1'\" with-params='1'/>", "<a/>", "XTTE3165");
    refuses("<xsl:evaluate xpath=\"'1'\" with-params=\"map{'a': 1}\"/>", "<a/>", "XTTE3165");
    refuses("<xsl:evaluate xpath=\"'1'\" namespace-context='1, 2'/>", "<a/>", "XTTE3170");
}
