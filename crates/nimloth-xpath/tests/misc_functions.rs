//! URI escaping, tokens, collations, random numbers and node functions
//! added with milestone 6.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::{assert_error, assert_eval};

use nimloth_xpath::{DynamicContext, StaticContext, compile};

const UCA: &str = "http://www.w3.org/2013/collation/UCA";

#[test]
fn uri_functions() {
    assert_eval("encode-for-uri('100% organic/é')", "100%25%20organic%2F%C3%A9");
    assert_eval("iri-to-uri('http://x/a b/é?q=<1>')", "http://x/a%20b/%C3%A9?q=%3C1%3E");
    assert_eval("escape-html-uri('http://x/a b/é')", "http://x/a b/%C3%A9");
    assert_eval("encode-for-uri(())", "");
}

#[test]
fn tokens() {
    assert_eval("contains-token('red green blue', 'green')", "true");
    assert_eval("contains-token(('a b', 'c'), ' c ')", "true");
    assert_eval("contains-token('red green', 'gre')", "false");
    assert_eval("contains-token('red', '')", "false");
    assert_eval(
        "contains-token('RED', 'red', 'http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive')",
        "true",
    );
}

#[test]
fn uca_collation() {
    assert_eval(&format!("compare('database', 'DATABASE', '{UCA}?strength=secondary')"), "0");
    assert_eval(&format!("compare('database', 'DÂTABASE', '{UCA}?strength=secondary')"), "-1");
    assert_eval(&format!("compare('Strasse', 'Straße', '{UCA}?lang=de;strength=primary')"), "0");
    assert_eval(&format!("compare('Chap2', 'Chap10', '{UCA}?numeric=yes')"), "-1");
    assert_eval(&format!("contains('dâtabase', 'TAB', '{UCA}?strength=primary')"), "true");
    assert_eval(&format!("substring-before('dâtabase', 'TAB', '{UCA}?strength=primary')"), "dâ");
    assert_eval(&format!("substring-after('dâtabase', 'TAB', '{UCA}?strength=primary')"), "ase");
    assert_eval(&format!("distinct-values(('a', 'A', 'b'), '{UCA}?strength=primary') => count()"), "2");
    assert_eval(&format!("index-of(('a', 'A', 'b'), 'a', '{UCA}?strength=secondary')"), "1 2");
    assert_eval(&format!("sort(('b', 'A', 'a'), '{UCA}') => string-join()"), "aAb");
    assert_eval(&format!("max(('b', 'C', 'a'), '{UCA}')"), "C");
    assert_eval(&format!("deep-equal(('a', 'b'), ('A', 'B'), '{UCA}?strength=primary')"), "true");
    assert_error(&format!("compare('a', 'b', '{UCA}?fallback=no;reorder=Nope')"), "FOCH0002");
    assert_eval(&format!("compare('a', 'b', '{UCA}?fallback=no')"), "-1");
    assert_error("compare('a', 'b', 'http://example.com/no-such-collation')", "FOCH0002");
}

#[test]
fn collations_of_languages() {
    let words = "('zon', 'ära', 'apa', 'ål', 'öl')";
    assert_eval(&format!("sort({words}, '{UCA}?lang=sv;fallback=no')"), "apa zon ål ära öl");
    assert_eval(&format!("sort({words}, '{UCA}?lang=de;fallback=no')"), "ål apa ära öl zon");
    assert_eval(&format!("compare('α', 'a', '{UCA}?reorder=Grek,Latn;fallback=no')"), "-1");
    assert_eval(&format!("contains('chata', 'c', '{UCA}?lang=cs')"), "false");
    assert_eval(&format!("contains('chata', 'CH', '{UCA}?lang=cs;strength=primary')"), "true");
    assert_eval(&format!("collation-key('z', '{UCA}?lang=da') lt collation-key('æ', '{UCA}?lang=da')"), "true");
    assert_eval(&format!("compare('z', 'å', '{UCA}?lang=tlh')"), "1");
    assert_error(&format!("compare('z', 'å', '{UCA}?lang=tlh;fallback=no')"), "FOCH0002");
}

#[test]
fn default_collation() {
    let mut context = StaticContext::default();
    context.set_default_collation(&format!("{UCA}?strength=primary")).unwrap();
    let eval = |source: &str| {
        let expr = compile(source, &context).unwrap();
        let result = expr.evaluate(&DynamicContext::new()).unwrap();
        result.iter().map(|i| i.string_value().unwrap()).collect::<Vec<_>>().join(" ")
    };
    assert_eq!(eval("'abc' eq 'ABC'"), "true");
    assert_eq!(eval("'abc' = ('x', 'ABC')"), "true");
    assert_eq!(eval("compare('a', 'A')"), "0");
    assert_eq!(eval("default-collation()"), format!("{UCA}?strength=primary"));
    assert!(StaticContext::default().set_default_collation("http://example.com/x").is_err());
}

#[test]
fn random_number_generator() {
    assert_eval("random-number-generator(42)?number = random-number-generator(42)?number", "true");
    assert_eval("random-number-generator(42)?number ne random-number-generator(43)?number", "true");
    assert_eval("let $n := random-number-generator(1)?number return $n ge 0 and $n lt 1", "true");
    assert_eval("random-number-generator(1)?next()?number ne random-number-generator(1)?number", "true");
    assert_eval("sort(random-number-generator(7)?permute(1 to 20)) = 1 to 20", "true");
    assert_eval("count(random-number-generator(7)?permute(1 to 20))", "20");
    assert_eval("random-number-generator()?number = random-number-generator()?number", "true");
}

#[test]
fn node_functions() {
    let doc = "parse-xml('<!DOCTYPE r [<!ATTLIST e id ID #IMPLIED ref IDREFS #IMPLIED>]><r><e id=\"a\"/><e id=\"b\" ref=\"a c\"/><f xml:id=\" c \"/></r>')";
    assert_eval(&format!("id('a b', {doc}) ! @id/string()"), "a b");
    assert_eval(&format!("id('c', {doc}) ! name()"), "f");
    assert_eval(&format!("element-with-id('b', {doc}) ! @id/string()"), "b");
    assert_eval(&format!("idref('a', {doc}) ! name()"), "ref");
    assert_eval(&format!("({doc})//f/@xml:id/string()"), "c");
    assert_eval(&format!("path(({doc})//e[2]/@id)"), "/Q{}r[1]/Q{}e[2]/@id");
    assert_eval(&format!("path({doc})"), "/");
    assert_eval(&format!("path(({doc})//text())"), "");
    assert_eval(&format!("nilled(({doc})/r)"), "false");
    assert_eval(&format!("count(nilled(({doc})/r/@x))"), "0");
    assert_eval(&format!("let $d := {doc} return generate-id($d/r) = generate-id($d/r)"), "true");
    assert_eval(&format!("let $d := {doc} return generate-id($d/r) = generate-id($d/r/e[1])"), "false");
    assert_eval("generate-id(())", "");
    assert_eval("default-language()", "en");
    assert_error("load-xquery-module('urn:x')", "FOQM0006");
    assert_error("transform(map{})", "FOXT0004");
}

#[test]
fn language_of_the_host() {
    let gives = |language: &str, expression: &str| {
        let mut resources = nimloth_functions::Resources::new();
        resources.set_default_language(language)?;
        let mut context = DynamicContext::new();
        context.set_resources(std::sync::Arc::new(resources));
        let value = compile(expression, &StaticContext::new())?.evaluate(&context)?;
        Ok::<_, nimloth_xdm::Error>(value.iter().map(|i| i.string_value().unwrap()).collect::<Vec<_>>().join("|"))
    };
    assert_eq!(gives("fr-CA", "default-language(), default-language() instance of xs:language").unwrap(), "fr-CA|true");
    // Where no language is given, or none that is known. Constants do not
    // become words when the expression is compiled.
    let dates =
        "let $d := xs:date('2026-03-02') return (format-date($d, '[MNn]'), format-date($d, '[MNn]', 'en', (), ()),
                 format-date($d, '[MNn]', 'tlh', (), ()))";
    assert_eq!(gives("de-AT", dates).unwrap(), "M\u{E4}rz|March|[Language: de]M\u{E4}rz");
    let words = "format-integer(2, 'w'), format-integer(2, 'w', 'en'), format-integer(2, 'w', 'tlh'), format-integer(2, 'w', ())";
    assert_eq!(gives("de", words).unwrap(), "zwei|two|zwei|zwei");
    assert_eq!(gives("tlh", &format!("default-language(), {words}")).unwrap(), "tlh|two|two|two|two");
    for wrong in ["", "de_AT", "toolonglanguage"] {
        assert!(gives(wrong, "1").unwrap_err().is("FORG0001"), "{wrong}");
    }
}

#[test]
fn ideographic_numbers() {
    assert_eval("format-integer(2025, '\u{4E00}')", "\u{4E8C}\u{5343}\u{4E8C}\u{5341}\u{4E94}");
    assert_eval("format-integer(-1, '\u{4E00}')", "-\u{4E00}");
    assert_eval(
        "format-date(xs:date('2025-12-01'), '[Y\u{4E00}]/[M\u{4E00}]/[D\u{4E00}]')",
        "\u{4E8C}\u{5343}\u{4E8C}\u{5341}\u{4E94}/\u{5341}\u{4E8C}/\u{4E00}",
    );
}
