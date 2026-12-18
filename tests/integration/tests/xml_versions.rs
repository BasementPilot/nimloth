//! Expressions, queries and stylesheets that follow XML 1.1.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use nimloth::xquery::{Execution, ModuleFunction, Query, QueryBuilder};
use nimloth::xslt::{Stylesheet, TransformFunction, Transformation};
use nimloth::{Document, Error, OutputParams, Resources, XPath, XmlVersion};

use XmlVersion::{V1_0, V1_1};

fn evaluate(version: XmlVersion, resources: &Arc<Resources>, source: &str) -> Result<String, Error> {
    let expression = XPath::builder().xml_version(version).compile(source)?;
    let result = expression.context().resources(Arc::clone(resources)).evaluate()?;
    Ok(result.iter().map(|i| i.string_value().unwrap()).collect::<Vec<_>>().join(" "))
}

/// The result with XML 1.1 and the error with XML 1.0.
#[track_caller]
fn only_later(source: &str, expected: &str, code: &str) {
    let resources = Arc::default();
    assert_eq!(evaluate(V1_1, &resources, source).expect(source), expected, "{source}");
    let error = evaluate(V1_0, &resources, source).expect_err(source);
    assert!(error.is(code), "{source}: {error}");
}

/// The result with both versions.
#[track_caller]
fn each(source: &str, earlier: &str, later: &str) {
    let resources = Arc::default();
    assert_eq!(evaluate(V1_0, &resources, source).expect(source), earlier, "{source}");
    assert_eq!(evaluate(V1_1, &resources, source).expect(source), later, "{source}");
}

fn query(version: XmlVersion, text: &str) -> Result<String, Error> {
    let builder = Query::builder().xml_version(version);
    run(builder.namespace("output", "http://www.w3.org/2010/xslt-xquery-serialization")?, text)
}

fn run(builder: QueryBuilder, text: &str) -> Result<String, Error> {
    Execution::new(&builder.compile(text)?).run()?.serialize()
}

#[track_caller]
fn gives(text: &str, expected: &str) {
    assert_eq!(query(V1_1, text).expect(text), expected, "{text}");
}

#[track_caller]
fn fails(version: XmlVersion, text: &str, code: &str) {
    let error = query(version, text).expect_err(text);
    assert!(error.is(code), "{text}: {error}");
}

#[test]
fn names_of_versions() {
    assert_eq!(XmlVersion::default(), V1_0);
    assert_eq!("1.0".parse::<XmlVersion>().unwrap(), V1_0);
    assert_eq!("1.1".parse::<XmlVersion>().unwrap(), V1_1);
    for wrong in ["", "1", "1.2", " 1.1", "2.0"] {
        assert!(wrong.parse::<XmlVersion>().unwrap_err().to_string().contains("NMLT0005"), "{wrong}");
    }
}

#[test]
fn characters_of_functions() {
    only_later("codepoints-to-string((97, 1, 31, 98))", "a\u{1}\u{1F}b", "FOCH0001");
    only_later("string-length(codepoints-to-string(1 to 31))", "31", "FOCH0001");
    // Some are missing in both.
    for code in ["0", "65534", "65535", "55296", "1114112", "-1"] {
        for version in [V1_0, V1_1] {
            let error = evaluate(version, &Arc::default(), &format!("codepoints-to-string({code})")).unwrap_err();
            assert!(error.is("FOCH0001"), "{code}: {error}");
        }
    }
    only_later("string-to-codepoints('\u{1}')", "1", "XPST0003");
    // Functions that are called by others, and those found by name.
    only_later("string-join((7, 8) ! codepoints-to-string#1(.))", "\u{7}\u{8}", "FOCH0001");
    only_later("function-lookup(xs:QName('fn:codepoints-to-string'), 1)(7)", "\u{7}", "FOCH0001");
    only_later("apply(codepoints-to-string#1, [7])", "\u{7}", "FOCH0001");
}

#[test]
fn characters_of_json() {
    each(r#"string-to-codepoints(parse-json('"\u0007"'))"#, "65533", "7");
    each(r#"string-to-codepoints(parse-json('"\b\f"'))"#, "65533 65533", "8 12");
    each(r#"parse-json('"\uFFFE"', map { 'fallback': upper-case#1 })"#, "\\UFFFE", "\\UFFFE");
    each(r#"string-to-codepoints(json-to-xml('"\u0001"'))"#, "65533", "1");
    each(r#"string(json-to-xml('"\u0001"', map { 'escape': true() }))"#, "\\u0001", "\\u0001");
    // Two keys that are the same once their escapes are read.
    each(r#"map:size(parse-json('{"\b": 1, "\u0008": 2}'))"#, "1", "1");
    // JSON itself does not allow controls.
    for version in [V1_0, V1_1] {
        let error = evaluate(version, &Arc::default(), "parse-json('[' || codepoints-to-string(12) || '1]')");
        let code = if version == V1_0 { "FOCH0001" } else { "FOJS0001" };
        assert!(error.unwrap_err().is(code));
    }
    let written = "serialize(codepoints-to-string((1, 8, 127)), map { 'method': 'json' })";
    only_later(written, r#""\u0001\b\u007F""#, "FOCH0001");
    let escaped = r#"xml-to-json(parse-xml('<string xmlns="http://www.w3.org/2005/xpath-functions">a</string>')
        ! json-to-xml('"\u0001\u0085"'))"#;
    each(escaped, "\"\u{FFFD}\\u0085\"", r#""\u0001\u0085""#);
}

#[test]
fn characters_of_texts() {
    let mut resources = Resources::new();
    resources.add_text("urn:t", b"a\x01b".to_vec());
    let resources = Arc::new(resources);
    assert_eq!(evaluate(V1_1, &resources, "string-length(unparsed-text('urn:t'))").unwrap(), "3");
    assert_eq!(evaluate(V1_1, &resources, "unparsed-text-available('urn:t')").unwrap(), "true");
    assert!(evaluate(V1_0, &resources, "unparsed-text('urn:t')").unwrap_err().is("FOUT1190"));
    assert_eq!(evaluate(V1_0, &resources, "unparsed-text-available('urn:t')").unwrap(), "false");
}

/// The output has a version of its own.
#[test]
fn documents_and_output() {
    only_later("serialize(codepoints-to-string(7), map { 'version': '1.1' })", "&#x7;", "FOCH0001");
    let error = evaluate(V1_1, &Arc::default(), "serialize(codepoints-to-string(7))").unwrap_err();
    assert!(error.is("SERE0006"), "{error}");
    let error = evaluate(V1_1, &Arc::default(), "parse-xml('<a>&#x7;</a>')").unwrap_err();
    assert!(error.is("FODC0006"), "{error}");
    each("string-to-codepoints(parse-xml('<?xml version=\"1.1\"?><a>&#x7;</a>'))", "7", "7");
}

#[test]
fn characters_of_queries() {
    for text in ["'&#x7;'", "<a>&#x7;</a>", "<a b='&#7;'/>", "``[\u{7}]``", "<a>\u{7}</a>"] {
        assert!(query(V1_1, text).is_ok(), "{text}");
    }
    // A comment has no references, so that it can be made but not written.
    gives("string-to-codepoints(<!--\u{7}-->)", "7");
    fails(V1_1, "<!--\u{7}-->", "SERE0006");
    fails(V1_0, "'&#x7;'", "XQST0090");
    fails(V1_0, "<a>&#x7;</a>", "XQST0090");
    for text in ["'\u{7}'", "<a>\u{7}</a>", "<a b='\u{7}'/>", "``[\u{7}]``", "<a><![CDATA[\u{7}]]></a>", "<?p \u{7}?>"]
    {
        fails(V1_0, text, "XPST0003");
    }
    for reference in ["&#0;", "&#xFFFE;", "&#xD800;"] {
        fails(V1_1, &format!("'{reference}'"), "XQST0090");
    }
    fails(V1_1, "'\u{0}'", "XPST0003");
    // The output follows the query, unless an option says otherwise.
    gives(
        "<a b='&#x7;&#x85;'>{codepoints-to-string((1, 133, 8232))}</a>",
        "<a b=\"&#x7;&#x85;\">&#x1;&#x85;&#x2028;</a>",
    );
    fails(V1_1, "declare option output:version '1.0'; <a>&#x7;</a>", "SERE0006");
    gives("declare option output:method 'text'; <a>&#x7;</a>", "\u{7}");
    gives("declare option output:method 'html'; declare option output:indent 'no'; <p>a</p>", "<p>a</p>");
    // Nodes in JSON are written with default parameters (Serialization 3.1 §9.1.15).
    fails(V1_1, "declare option output:method 'json'; <a>&#x7;</a>", "SERE0006");
    gives("declare option output:method 'adaptive'; <a>&#x7;</a>, '&#x7;'", "<a>&#x7;</a>\n\"\u{7}\"");
    let params = OutputParams { version: Some("1.0".to_owned()), ..OutputParams::default() };
    let error = run(Query::builder().xml_version(V1_1).output(params), "<a>&#x7;</a>").unwrap_err();
    assert!(error.is("SERE0006"), "{error}");
    // A document type declaration of XML 1.1 needs an XML declaration.
    gives(
        "declare option output:doctype-system 'a.dtd'; <a/>",
        "<?xml version=\"1.1\" encoding=\"UTF-8\"?><!DOCTYPE a SYSTEM \"a.dtd\"><a/>",
    );
    fails(
        V1_1,
        "declare option output:doctype-system 'a.dtd'; declare option output:omit-xml-declaration 'yes'; <a/>",
        "SEPM0009",
    );
}

#[test]
fn line_ends_of_queries() {
    let codes = |version, ends: &str| query(version, &format!("string-to-codepoints('{ends}')")).unwrap();
    for ends in ["\n", "\r", "\r\n", "\u{85}", "\u{2028}", "\r\u{85}"] {
        assert_eq!(codes(V1_1, ends), "10", "{ends:?}");
    }
    assert_eq!(codes(V1_1, "\r\r\n\u{85}\n\r\u{2028}"), "10 10 10 10 10 10");
    assert_eq!(codes(V1_0, "\r\u{85}\u{2028}\r\n"), "10 133 8232 10");
    // As references they are no line ends.
    assert_eq!(codes(V1_1, "&#xD;&#x85;&#x2028;"), "13 133 8232");
    // Only there they separate tokens.
    gives("1\u{85}+\u{2028}1", "2");
    fails(V1_0, "1\u{85}+ 1", "XPST0003");
    // XPath gets its text as it is.
    each("string-to-codepoints('\r\u{85}')", "13 133", "13 133");
    // The places of errors count them.
    let error = query(V1_1, "1 +\u{85}\u{2028} )").unwrap_err();
    assert_eq!(error.location().map(|l| (l.line, l.column)), Some((3, 2)));
}

#[test]
fn undeclared_prefixes() {
    let undeclare = |text: &str| format!("declare option output:undeclare-prefixes 'yes'; {text}");
    let nested = r#"<a xmlns:p="u"><b xmlns:p=""><c/></b><d/></a>"#;
    fails(V1_0, nested, "XQST0085");
    gives(&undeclare(nested), nested);
    gives(nested, r#"<a xmlns:p="u"><b><c/></b><d/></a>"#);
    let prefixes = |step: &str| format!("string-join(sort(in-scope-prefixes({nested}{step})), ' ')");
    gives(&prefixes(""), "p xml");
    gives(&prefixes("/b"), "xml");
    gives(&prefixes("/b/c"), "xml");
    gives(&prefixes("/d"), "p xml");
    // It can be declared again.
    gives(
        &undeclare(r#"<a xmlns:p="u"><b xmlns:p=""><p:c xmlns:p="v"/></b></a>"#),
        r#"<a xmlns:p="u"><b xmlns:p=""><p:c xmlns:p="v"/></b></a>"#,
    );
    // Names cannot use it, wherever they are.
    for text in [
        r#"<b xmlns:p="" p:c=""/>"#,
        r#"<p:b xmlns:p=""/>"#,
        r#"<a xmlns:p="u"><b xmlns:p=""><p:c/></b></a>"#,
        r#"<a xmlns:p="u"><b c="{/p:d}" xmlns:p=""/></a>"#,
        r#"<a xmlns:p="u"><b xmlns:p="">{ p:f() }</b></a>"#,
        r#"declare namespace p = "u"; <b xmlns:p="">{ /p:c }</b>"#,
        r#"<b xmlns:fn="">{ fn:true() }</b>"#,
    ] {
        fails(V1_1, text, "XPST0081");
    }
    // Nor does it resolve while the query runs.
    fails(V1_1, r#"<a xmlns:p="u"><b xmlns:p="">{ element { "p:" || "c" } {} }</b></a>"#, "XQDY0074");
    gives(
        r#"<a xmlns:p="u"><b xmlns:p="">{ attribute { QName("u", "p:c") } { 1 } }</b></a>/b/@*/namespace-uri()"#,
        "u",
    );
    // A single prefix cannot be undeclared twice, and some never.
    fails(V1_1, r#"<b xmlns:p="" xmlns:p=""/>"#, "XQST0071");
    fails(V1_1, r#"<b xmlns:xml=""/>"#, "XQST0070");
    fails(V1_1, r#"<b xmlns:xmlns=""/>"#, "XQST0070");
    fails(V1_1, r#"<b xmlns:p="{ () }"/>"#, "XQST0022");
    fails(V1_1, r#"<b>{ namespace p { "" } }</b>"#, "XQDY0101");
    // Copies have what the original had.
    gives(&undeclare(&format!("<x>{{ {nested}/b }}</x>")), "<x><b><c/></b></x>");
    gives(&undeclare(&format!(r#"<x xmlns:p="w">{{ {nested}/b }}</x>"#)), r#"<x xmlns:p="w"><b><c/></b></x>"#);
    let copied = undeclare(&format!(r#"<x xmlns:p="w">{{ {nested}/b }}</x>"#));
    gives(
        &format!("declare copy-namespaces preserve, no-inherit; {copied}"),
        r#"<x xmlns:p="w"><b xmlns:p=""><c/></b></x>"#,
    );
}

#[test]
fn modules_of_queries() {
    let module = "module namespace m = 'urn:m'; declare function m:f() { '&#x7;\u{85}' };";
    let main = "import module namespace m = 'urn:m'; string-to-codepoints(m:f())";
    let builder = || Query::builder().module("urn:m", None, module);
    assert_eq!(run(builder().xml_version(V1_1), main).unwrap(), "7 10");
    assert!(run(builder(), main).unwrap_err().is("XQST0090"));
    // Modules that an expression loads follow its version.
    let mut resources = Resources::new();
    resources.set_module_loader(Some(Arc::new(ModuleFunction::of(builder()))));
    let resources = Arc::new(resources);
    let load = "string-to-codepoints(load-xquery-module('urn:m')?functions?(QName('urn:m', 'f'))?0())";
    assert_eq!(evaluate(V1_1, &resources, load).unwrap(), "7 10");
    assert!(evaluate(V1_0, &resources, load).unwrap_err().is("FOQM0003"));
    // Bytes may have more characters as well.
    assert_eq!(nimloth::xquery::decode(b"'\x07'", V1_1).unwrap(), "'\u{7}'");
    assert!(nimloth::xquery::decode(b"'\x07'", V1_0).unwrap_err().is("FOUT1190"));
}

#[test]
fn stylesheets() {
    let stylesheet = |select: &str| {
        let text = format!(
            "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform' xmlns:s='urn:s'
               expand-text='yes'>
               <xsl:output method='text'/>
               <xsl:param name='v' static='yes' select='string-length(parse-json(&apos;\"\\u0007\\u0007\"&apos;))'/>
               <xsl:variable name='x'><xsl:evaluate xpath=\"'codepoints-to-string(8)'\"/></xsl:variable>
               <xsl:function name='s:f'><xsl:sequence select='codepoints-to-string(7)'/></xsl:function>
               <xsl:template name='xsl:initial-template'>{select}</xsl:template>
             </xsl:stylesheet>"
        );
        Document::parse(&text).unwrap()
    };
    let run = |version, select: &str| -> Result<String, Error> {
        let stylesheet = Stylesheet::builder().xml_version(version).compile(&stylesheet(select).root())?;
        Transformation::new(&stylesheet).run().into_result()?.principal().serialize()
    };
    for select in ["{s:f()}", "{codepoints-to-string(7)}", "<xsl:value-of select='s:f#0()'/>"] {
        assert_eq!(run(V1_1, select).expect(select), "\u{7}", "{select}");
        assert!(run(V1_0, select).unwrap_err().is("FOCH0001"), "{select}");
    }
    assert_eq!(run(V1_1, "{$x}").unwrap(), "\u{8}");
    assert_eq!(run(V1_1, "{string-to-codepoints(parse-json('\"\\u0007\"'))}").unwrap(), "7");

    // fn:transform uses the version of the expression that calls it.
    let mut resources = Resources::new();
    resources.set_transformer(Some(Arc::new(TransformFunction::new())));
    resources.add_document("urn:s", stylesheet("{s:f()}").as_xdm().clone());
    let resources = Arc::new(resources);
    let call = "transform(map { 'stylesheet-node': doc('urn:s'), 'initial-template': QName('http://www.w3.org/1999/XSL/Transform', 'initial-template'), 'delivery-format': 'raw' })?output ! string(.)";
    assert_eq!(evaluate(V1_1, &resources, call).unwrap(), "\u{7}");
    assert!(evaluate(V1_0, &resources, call).unwrap_err().is("FOCH0001"));
}
