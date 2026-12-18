//! Built-in function library tests.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::{assert_error, assert_eval, eval_typed};

#[test]
fn strings() {
    assert_eval("concat('a', 1, (), 'b')", "a1b");
    assert_error("concat('a')", "XPST0017");
    assert_eval("string-join((1, 2, 3), '-')", "1-2-3");
    assert_eval("string-join(())", "");
    assert_eval("substring('motor car', 6)", " car");
    assert_eval("substring('metadata', 4, 3)", "ada");
    assert_eval("substring('12345', 1.5, 2.6)", "234");
    assert_eval("substring('12345', 0, 3)", "12");
    assert_eval("substring('12345', 5, -3)", "");
    assert_eval("substring('12345', -3, 5)", "1");
    assert_eval("substring('12345', 0 div 0e0, 3)", "");
    assert_eval("substring('12345', -42, 1 div 0e0)", "12345");
    assert_eval("substring('\u{1F600}ab', 2)", "ab");
    assert_eval("string-length('\u{1F600}ab')", "3");
    assert_eval("normalize-space('  a \t b\n ')", "a b");
    assert_eval("upper-case('straße')", "STRASSE");
    assert_eval("lower-case('ÄB')", "äb");
    assert_eval("lower-case('ΟΔΟΣ Σ')", "οδος σ");
    // Letters of Unicode 18, whatever the compiler knows.
    assert_eval(
        "string-to-codepoints(upper-case('&#xA7CF;')) = 42958".replace("&#xA7CF;", "\u{A7CF}").as_str(),
        "true",
    );
    assert_eval("matches('\u{A7CE}', '^[\u{A7CF}]$', 'i') and matches('\u{A7CF}', '\u{A7CE}', 'i')", "true");
    // Circled letters are symbols, so they can separate groups of digits.
    assert_eval("format-integer(1234, '0\u{24D0}000')", "1\u{24D0}234");
    assert_eval("translate('bar', 'abc', 'ABC')", "BAr");
    assert_eval("translate('--aaa--', 'abc-', 'ABC')", "AAA");
    assert_eval("contains('tattoo', 'tat')", "true");
    assert_eval("contains('', ())", "true");
    assert_eval("starts-with('tattoo', 'tat')", "true");
    assert_eval("ends-with('tattoo', 'too')", "true");
    assert_eval("substring-before('tattoo', 'attoo')", "t");
    assert_eval("substring-after('tattoo', 'tat')", "too");
    assert_eval("substring-after('tattoo', 'x')", "");
    assert_eval("codepoints-to-string((80, 101, 103))", "Peg");
    assert_eval("string-to-codepoints('Ab')", "65 98");
    assert_error("codepoints-to-string(0)", "FOCH0001");
    assert_eval("compare('a', 'b')", "-1");
    assert_eval("compare('b', 'b')", "0");
    assert_eval("compare((), 'b')", "");
    assert_eval("codepoint-equal('a', 'a')", "true");
    assert_error("contains('a', 'b', 'http://example.org/collation')", "FOCH0002");
    assert_eval("contains('a', 'a', 'http://www.w3.org/2005/xpath-functions/collation/codepoint')", "true");
    assert_eval("string(12.50)", "12.5");
    assert_eval("string(())", "");
}

#[test]
fn sequences() {
    assert_eval("empty(())", "true");
    assert_eval("exists((1))", "true");
    assert_eval("head((1, 2))", "1");
    assert_eval("tail((1, 2, 3))", "2 3");
    assert_eval("insert-before((1, 2, 3), 2, ('a', 'b'))", "1 a b 2 3");
    assert_eval("insert-before((1, 2), 0, 'x')", "x 1 2");
    assert_eval("insert-before((1, 2), 10, 'x')", "1 2 x");
    assert_eval("remove((1, 2, 3), 2)", "1 3");
    assert_eval("remove((1, 2, 3), 0)", "1 2 3");
    assert_eval("reverse(1 to 3)", "3 2 1");
    assert_eval("subsequence((1, 2, 3, 4), 2)", "2 3 4");
    assert_eval("subsequence((1, 2, 3, 4), 2, 2)", "2 3");
    assert_eval("subsequence((1, 2, 3, 4), 1.5, 1.5)", "2 3");
    assert_eval("distinct-values((1, 1.0, 1e0, 'a', 'a', 0e0 div 0e0, 0e0 div 0e0))", "1 a NaN");
    assert_eval("index-of((10, 20, 30, 20), 20)", "2 4");
    assert_eval("index-of(('a', 1), 1)", "2");
    assert_eval("deep-equal((1, 2), (1, 2))", "true");
    assert_eval("deep-equal((1, 2), (1, 2, 3))", "false");
    assert_eval("deep-equal(0e0 div 0e0, 0e0 div 0e0)", "true");
    assert_eval("zero-or-one(())", "");
    assert_error("zero-or-one((1, 2))", "FORG0003");
    assert_error("one-or-more(())", "FORG0004");
    assert_error("exactly-one((1, 2))", "FORG0005");
    assert_eval("unordered((3, 1))", "3 1");
}

#[test]
fn aggregates() {
    assert_eq!(eval_typed("sum((1, 2, 3))").unwrap(), "integer:6");
    assert_eq!(eval_typed("sum(())").unwrap(), "integer:0");
    assert_eq!(eval_typed("sum((), ())").unwrap(), "");
    assert_eq!(eval_typed("sum((1, 2.5))").unwrap(), "decimal:3.5");
    assert_eq!(eval_typed("avg((1, 2))").unwrap(), "decimal:1.5");
    assert_eq!(eval_typed("avg(())").unwrap(), "");
    assert_eq!(eval_typed("max((1, 2.5, 2))").unwrap(), "decimal:2.5");
    assert_eq!(eval_typed("max((1, 2e0))").unwrap(), "double:2");
    assert_eq!(eval_typed("min(('b', 'a'))").unwrap(), "string:a");
    assert_eq!(eval_typed("max((1, 0e0 div 0e0))").unwrap(), "double:NaN");
    assert_error("max((1, 'a'))", "FORG0006");
    assert_error("sum(('a', 'b'))", "FORG0006");
    assert_eval("count(())", "0");
}

#[test]
fn numerics() {
    assert_eq!(eval_typed("abs(-3)").unwrap(), "integer:3");
    assert_eq!(eval_typed("abs(xs:byte(-3))").unwrap(), "integer:3");
    assert_eq!(eval_typed("abs(-1.5)").unwrap(), "decimal:1.5");
    assert_eq!(eval_typed("floor(-1.5)").unwrap(), "decimal:-2");
    assert_eq!(eval_typed("ceiling(1.2e0)").unwrap(), "double:2");
    assert_eq!(eval_typed("ceiling(-0.5e0)").unwrap(), "double:-0");
    assert_eq!(eval_typed("round(2.5)").unwrap(), "decimal:3");
    assert_eq!(eval_typed("round(-2.5)").unwrap(), "decimal:-2");
    assert_eq!(eval_typed("round(-0.4e0)").unwrap(), "double:-0");
    assert_eq!(eval_typed("round(1.125, 2)").unwrap(), "decimal:1.13");
    assert_eq!(eval_typed("round(1234, -2)").unwrap(), "integer:1200");
    assert_eq!(eval_typed("round-half-to-even(2.5)").unwrap(), "decimal:2");
    assert_eq!(eval_typed("round-half-to-even(3.567812e0, 2)").unwrap(), "double:3.57");
    assert_eq!(eval_typed("number('12')").unwrap(), "double:12");
    assert_eq!(eval_typed("number('x')").unwrap(), "double:NaN");
    assert_eq!(eval_typed("number(())").unwrap(), "double:NaN");
    assert_eq!(eval_typed("abs(())").unwrap(), "");
}

#[test]
fn errors_and_qnames() {
    assert_error("error()", "FOER0000");
    let e = common::eval("error(QName('http://www.w3.org/2005/xqt-errors', 'err:XPTY0004'), 'custom')").unwrap_err();
    assert!(e.is("XPTY0004"));
    assert_eq!(e.message(), "custom");
    let e = common::eval("error(QName('urn:app', 'app:oops'), 'boom')").unwrap_err();
    assert_eq!(e.code().namespace(), Some("urn:app"));
    assert_eval("trace(1, 'label')", "1");
    assert_eval("local-name-from-QName(QName('urn:x', 'p:local'))", "local");
    assert_eval("namespace-uri-from-QName(QName('urn:x', 'p:local'))", "urn:x");
    assert_eval("prefix-from-QName(QName('urn:x', 'p:local'))", "p");
    assert_error("QName('', 'p:local')", "FOCA0002");
    assert_error("QName('urn:x', '1bad')", "FOCA0002");
}

#[test]
fn boolean_and_context() {
    assert_eval("not(1)", "false");
    assert_eval("(10, 20, 30)[position() = last()]", "30");
    assert_eval("(1 to 3) ! last()", "3 3 3");
    assert_eval("default-collation()", "http://www.w3.org/2005/xpath-functions/collation/codepoint");
}

#[test]
fn argument_conversion() {
    assert_error("substring(1, 1)", "XPTY0004");
    assert_error("string-length((1, 2))", "XPTY0004");
    assert_eval("string-length('abc' cast as xs:untypedAtomic)", "3");
    assert_eval("abs('-1' cast as xs:untypedAtomic)", "1");
}

#[test]
fn collations() {
    assert_eval(
        "contains('iNPut', 'PU', 'http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive')",
        "true",
    );
    assert_eval(
        "substring-before('aXbX', 'x', 'http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive')",
        "a",
    );
    assert_eval(
        "compare('ABC', 'abd', 'http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive')",
        "-1",
    );
    assert_eval("compare('a', 'b', 'http://www.w3.org/2013/collation/UCA?lang=en')", "-1");
    assert_error("compare('a', 'b', 'http://www.w3.org/2013/collation/UCA?lang=xx;fallback=no')", "FOCH0002");
}

#[test]
fn relative_collation_uris_use_the_static_base_uri() {
    let mut ctx = nimloth_xpath::StaticContext::default();
    ctx.set_base_uri(Some("http://www.w3.org/2005/xpath-functions/"));
    let expr = nimloth_xpath::compile("substring-after('banana', 'a', 'collation/codepoint')", &ctx).unwrap();
    let r = expr.evaluate(&nimloth_xpath::DynamicContext::new()).unwrap();
    assert_eq!(r.first().unwrap().string_value().unwrap(), "nana");
}

#[test]
fn numeric_union_and_error_types() {
    assert_eq!(eval_typed("xs:numeric('12')").unwrap(), "double:12");
    assert_eq!(eval_typed("xs:numeric(12)").unwrap(), "integer:12");
    assert_eq!(eval_typed("'1.5' cast as xs:numeric").unwrap(), "double:1.5");
    assert_error("xs:numeric('12.5f2')", "FORG0001");
    assert_eval("xs:error(())", "");
    assert_error("xs:error(1)", "FORG0001");
    assert_error("xs:error(()) cast as xs:error", "XPTY0004");
    assert_eval("1 instance of xs:error", "false");
    assert_eval("'a' instance of xs:NOTATION", "false");
    assert_error("1 treat as xs:error", "XPDY0050");
    assert_eval("1 castable as xs:error", "false");
}

#[test]
fn aggregate_result_types() {
    assert_eq!(eval_typed("sum(xs:unsignedShort('1'))").unwrap(), "unsignedShort:1");
    assert_eq!(eval_typed("max((xs:positiveInteger(123), xs:unsignedShort(124)))").unwrap(), "unsignedShort:124");
    assert_eq!(eval_typed("max((xs:token('z'), xs:anyURI('http://b.com')))").unwrap(), "token:z");
    assert_eq!(eval_typed("min((xs:token('z'), xs:anyURI('http://b.com')))").unwrap(), "string:http://b.com");
}

#[test]
fn uris() {
    assert_eval("resolve-uri('b/c', 'http://a/x/y')", "http://a/x/b/c");
    assert_eval("resolve-uri('../g', 'http://a/b/c/d')", "http://a/b/g");
    assert_eval("resolve-uri('urn:x', 'http://a/')", "urn:x");
    assert_eval("resolve-uri((), 'http://a/')", "");
    assert_error("resolve-uri(':', 'http://a/')", "FORG0002");
    assert_error("resolve-uri('x', 'http:%%')", "FORG0002");
    assert_error("resolve-uri('x', 'relative')", "FORG0002");
    assert_error("resolve-uri('x')", "FONS0005");
}

#[test]
fn literal_limits() {
    assert_eval(
        "0.000000000000000000000000000000000000000000000000001",
        "0.000000000000000000000000000000000000000000000000001",
    );
    assert_eval(
        "9999999999999999999999999999999999999999999999.5 + 0.5",
        "10000000000000000000000000000000000000000000000",
    );
    assert_eval("1 div 3", "0.333333333333333333");
    assert_eval("1.0000000000000000000000001 div 1", "1.0000000000000000000000001");
}

#[test]
fn evaluation_limits_use_xpdy0130() {
    assert_error("reverse(1 to 3000000000)", "XPDY0130");
}

#[test]
fn distinct_values_scales_and_keeps_first_occurrence() {
    assert_eq!(eval_typed("distinct-values((1.0, 1, 1e0, xs:float(1)))").unwrap(), "decimal:1");
    assert_eq!(eval_typed("distinct-values((0e0, -0e0, 0))").unwrap(), "double:0");
    assert_eq!(eval_typed("distinct-values((xs:decimal('1.2'), xs:float('1.2')))").unwrap(), "decimal:1.2");
    assert_eq!(eval_typed("distinct-values(('a', xs:untypedAtomic('a'), xs:anyURI('a')))").unwrap(), "string:a");
    assert_eq!(eval_typed("distinct-values((true(), 1, 'true'))").unwrap(), "boolean:true integer:1 string:true");
    assert_eval("count(distinct-values(for $i in 1 to 200000 return $i mod 1000))", "1000");
}
