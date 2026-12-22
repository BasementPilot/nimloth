//! Mistakes that a search for them found: values, numbers, dates, strings and JSON. Each case failed before.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::{Duration, Instant};

use nimloth::XPath;

fn result(expression: &str) -> String {
    let value = XPath::compile(expression).and_then(|e| e.evaluate_without_context());
    match value {
        Ok(value) => value.iter().map(|i| i.string_value().unwrap()).collect::<Vec<_>>().join(" "),
        Err(error) => error.code().to_string(),
    }
}

fn all(cases: &[(&str, &str)]) {
    for (expression, expected) in cases {
        assert_eq!(result(expression), *expected, "{expression}");
    }
}

/// The number of days was rounded, not the next lower one.
#[test]
fn very_small_parts_of_seconds() {
    all(&[
        (
            "xs:dateTime('2000-01-01T00:00:00Z') - xs:dayTimeDuration('PT0.00000000000001S')",
            "1999-12-31T23:59:59.99999999999999Z",
        ),
        ("xs:time('00:00:00') - xs:dayTimeDuration('PT0.00000000000001S')", "23:59:59.99999999999999"),
        (
            "xs:dateTime('1969-12-31T23:59:59.9999999999999999999999999999Z') + xs:dayTimeDuration('PT0S')",
            "1969-12-31T23:59:59.9999999999999999999999999999Z",
        ),
        (
            "adjust-time-to-timezone(xs:time('23:59:59.99999999999999Z'), xs:dayTimeDuration('PT0S'))",
            "23:59:59.99999999999999Z",
        ),
        ("xs:dateTime('1960-01-01T00:00:00Z') - xs:dayTimeDuration('P1D')", "1959-12-31T00:00:00Z"),
    ]);
}

#[test]
fn whole_days_do_not_change_a_time() {
    all(&[
        ("xs:time('01:00:00') + xs:dayTimeDuration('P75000000000000DT1H')", "02:00:00"),
        ("xs:time('01:00:00') - xs:dayTimeDuration('P75000000000000DT2H')", "23:00:00"),
    ]);
}

#[test]
fn empty_groups_before_others() {
    let groups = |input: &str, regex: &str| {
        result(&format!("string-join(analyze-string('{input}', '{regex}')//*:group/concat(@nr, '=', .), ',')"))
    };
    assert_eq!(groups("b", "(a?)(b)"), "1=,2=b");
    assert_eq!(groups("xab", "(x)(q?)(a)(z*)(b)"), "1=x,2=,3=a,4=,5=b");
    assert_eq!(groups("ab", "((a)(b))"), "1=ab,2=a,3=b");
}

#[test]
fn escaped_keys_of_json() {
    let map = |first: &str, second: &str| {
        result(&format!(
            "xml-to-json(parse-xml('<map xmlns=\"http://www.w3.org/2005/xpath-functions\"><number {first}>1</number>\
             <number {second}>2</number></map>'))"
        ))
    };
    let escaped = |key: &str| format!("key=\"{key}\" escaped-key=\"true\"");
    assert_eq!(map(&escaped("a&quot;x"), &escaped("a&quot;y")), r#"{"a\"x":1,"a\"y":2}"#);
    assert_eq!(map(&escaped("a&#9;"), &escaped("b&#9;")), r#"{"a\t":1,"b\t":2}"#);
    assert_eq!(map(&escaped("a&quot;"), "key=\"a&quot;\""), "err:FOJS0006");
    assert_eq!(map(&escaped("a\\/b"), "key=\"a/b\""), "err:FOJS0006");
}

#[test]
fn only_white_space_of_xml_in_json() {
    let json = |name: &str, rest: &str| {
        result(&format!(
            "xml-to-json(parse-xml('<{name} xmlns=\"http://www.w3.org/2005/xpath-functions\" {rest}</{name}>'))"
        ))
    };
    assert_eq!(json("number", "> 1&#10;"), "1");
    assert_eq!(json("number", ">&#xA0;1"), "err:FOJS0006");
    assert_eq!(json("boolean", ">&#x2003;true"), "err:FOJS0006");
    assert_eq!(json("string", "escaped=\"&#xA0;true\">a"), "err:FOJS0006");
}

#[test]
fn rounding_of_numbers_with_many_digits() {
    let long = "xs:integer('1' || string-join((1 to 15000) ! '4'))";
    let rounded = "xs:integer('1' || string-join((1 to 3000) ! '4') || string-join((1 to 12000) ! '0'))";
    all(&[
        ("round(xs:decimal('0.' || string-join((1 to 10005) ! '0') || '6'), 10006) gt 0", "true"),
        (&format!("round({long}, -12000) eq {rounded}"), "true"),
        ("round(5, -99999999999999999999)", "0"),
        ("round(1.5, 99999999999999999999)", "1.5"),
        ("round-half-to-even(1.5e0, -99999999999999999999)", "0"),
    ]);
}

/// Every copy of a repeated class had its characters once more: 2 GB.
#[test]
fn classes_in_nested_repetitions() {
    let start = Instant::now();
    assert_eq!(result(r"matches('a', '(((\w{32}){32}){32}){10}')"), "false");
    assert_eq!(result(r"matches('ab1c2', '^([a-c]{1,2}[0-9]){1,2}$')"), "true");
    assert!(start.elapsed() < Duration::from_secs(20));
}

/// Zeros at the end were removed one by one.
#[test]
fn decimals_with_many_zeros() {
    let start = Instant::now();
    all(&[
        (
            "let $z := string-join((1 to 100000) ! '0')
             return xs:decimal('1.' || $z || '1') - xs:decimal('0.' || $z || '1')",
            "1",
        ),
        ("1.10 * 1.0", "1.1"),
        ("0.5 * 2000", "1000"),
        ("1.25 * 0.8", "1"),
        ("0.0001 * 1230", "0.123"),
        ("0.00001 * 12000000", "120"),
    ]);
    assert!(start.elapsed() < Duration::from_secs(20));
}

#[test]
fn long_fractions_in_dates_of_mail() {
    all(&[
        ("parse-ietf-date('06 Jun 1994 07:29:35.5000000000 GMT')", "1994-06-06T07:29:35.5Z"),
        ("parse-ietf-date('06 Jun 1994 07:29:35. GMT')", "err:FORG0010"),
    ]);
}

/// Not to a double and then to a float.
#[test]
fn numbers_become_floats_in_one_step() {
    all(&[
        ("xs:float(0) + 1152921573326323713 eq xs:float(1152921573326323713)", "true"),
        ("sum((xs:float(0), 1152921573326323713)) eq xs:float(1152921573326323713)", "true"),
        ("xs:float(0) + 1152921573326323713.0 eq xs:float(1152921573326323713.0)", "true"),
    ]);
}

/// Indentation removed no-break spaces, which are text.
#[test]
fn indentation_keeps_what_is_not_white_space_of_xml() {
    let written = |content: &str, params: &str| {
        result(&format!("serialize(parse-xml('{content}'), map{{ 'indent': true(), {params} }})"))
    };
    let xml = "'omit-xml-declaration': true()";
    for space in ["&#xA0;", "&#x2003;", "&#x3000;", "&#x85;"] {
        let kept = written(&format!("<a><b/><c>{space}</c></a>"), xml);
        assert!(!kept.contains("<c></c>") && !kept.contains("<c/>"), "{space}: {kept}");
        let mixed = written(&format!("<a>{space}<b/></a>"), xml);
        assert!(!mixed.contains('\n') && mixed.contains("<b/></a>") && !mixed.contains("<a><b"), "{space}: {mixed}");
    }
    let html = written("<table><tr><td>&#xA0;</td></tr></table>", "'method': 'html'");
    assert!(html.contains("<td>&nbsp;</td>") || html.contains("<td>\u{A0}</td>"), "{html}");
    assert_eq!(written("<a> <b/> </a>", xml), "<a>\n  <b/>\n</a>");
}

/// §5 of the serialization: otherwise reading makes a line feed of it.
#[test]
fn carriage_returns_in_cdata_sections() {
    let source = "parse-xml('<c>a&#13;b&#13;</c>')";
    let written = format!(
        "serialize({source}, map{{ 'cdata-section-elements': QName('', 'c'), 'omit-xml-declaration': true() }})"
    );
    assert_eq!(result(&written), "<c><![CDATA[a]]>&#xD;<![CDATA[b]]>&#xD;</c>");
    assert_eq!(result(&format!("deep-equal({source}, parse-xml({written}))")), "true");
}

#[test]
fn separators_are_text_of_the_document() {
    let written = |separator: &str| {
        result(&format!(
            "serialize(parse-xml-fragment('<!--x--><c/>')/node(),
                map{{ 'standalone': true(), 'omit-xml-declaration': false(), 'item-separator': '{separator}' }})"
        ))
    };
    assert_eq!(written("zz"), "err:SEPM0004");
    assert!(written("").ends_with("<!--x--><c/>"));
}

#[test]
fn namespace_nodes_have_names() {
    let adaptive = |path: &str| {
        result(&format!(
            "serialize([parse-xml('<a xmlns:p=\"u&amp;\" xmlns=\"d\"/>')/*/{path}], map{{ 'method': 'adaptive' }})"
        ))
    };
    assert_eq!(adaptive("namespace::p"), r#"[xmlns:p="u&amp;"]"#);
    assert_eq!(adaptive("namespace::*[name() = '']"), r#"[xmlns="d"]"#);
}

const NUMBERED: &str = "<r><g><a n='1'><b/></a><a n='2'/><a n='3'/></g><g><a n='4'/><a n='5'/></g></r>";

/// References to `position` and `last` read the focus like calls (XPath 3.1 §3.1.6).
#[test]
fn references_to_functions_with_the_focus() {
    let document = nimloth::Document::parse(NUMBERED).unwrap();
    let value = |expression: &str| {
        let compiled = XPath::compile(expression).unwrap();
        let value = compiled.evaluate(&document).unwrap_or_else(|e| panic!("{expression}: {e}"));
        value.iter().map(|i| i.string_value().unwrap()).collect::<Vec<_>>().join(" ")
    };
    for (expression, expected) in [
        ("//a[(position#0)() = 2]/@n/string()", "2 5"),
        ("count(//a[(position#0)() = 2])", "2"),
        ("exists(//a[(position#0)() = 2])", "true"),
        ("if (r/g/a[(position#0)() = 3]) then 'y' else 'n'", "y"),
        ("some $x in //a[(position#0)() = 2] satisfies true()", "true"),
        ("count(//a[function-lookup(QName('http://www.w3.org/2005/xpath-functions', 'position'), 0)() = 2])", "2"),
        ("count(//a[function-lookup#2(QName('http://www.w3.org/2005/xpath-functions', 'position'), 0)() = 2])", "2"),
        ("count(//a[apply(position#0, []) = 2])", "2"),
        ("count(//a[let $f := last#0 return $f() = 3])", "3"),
        ("head((7, 8, 9)[(last#0)() = 3])", "7"),
        ("head((7, 8, 9) ! (last#0)())", "3"),
    ] {
        assert_eq!(value(expression), expected, "{expression}");
    }
    let sheet = "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>
        <xsl:output method='text'/><xsl:template match='/'><xsl:apply-templates select='//a'/></xsl:template>
        <xsl:template match='a[(position#0)() = 2]' priority='1'>Y</xsl:template><xsl:template match='a'>n</xsl:template>
        </xsl:stylesheet>";
    let sheet = nimloth::xslt::Stylesheet::parse(sheet).unwrap();
    let result = nimloth::xslt::Transformation::new(&sheet).source(document.root()).run().into_result().unwrap();
    assert_eq!(result.principal().serialize().unwrap(), "nYnnY");
}

/// Numbers that are equal as `xs:float` were searched one by one, and those that a double rounding
/// tells apart were not found.
#[test]
fn many_numbers_that_are_near() {
    let start = Instant::now();
    all(&[
        ("count(distinct-values(1000000000000 to 1000000099999))", "100000"),
        ("count(distinct-values((1000000000000 to 1000000099999) ! (1.7e9 + . div 1000)))", "100000"),
        ("count(distinct-values((1000000000000 to 1000000049999) ! (., xs:double(.))))", "50000"),
        ("count(distinct-values((xs:float(1152921573326323713), 1152921573326323713)))", "1"),
        ("distinct-values((1, 1.0, 1e0, xs:float(1), 2, 0e0, -0e0, xs:double('NaN'), xs:float('NaN')))", "1 2 0 NaN"),
        ("count(distinct-values((9007199254740993, 9007199254740992, 9007199254740992e0)))", "2"),
    ]);
    let query = "count(for $i in 1000000000000 to 1000000049999 group by $k := $i return $k)";
    let query = nimloth::xquery::Query::parse(query).unwrap();
    let value = nimloth::xquery::Execution::new(&query).run().unwrap();
    assert_eq!(value.value().first().unwrap().string_value().unwrap(), "50000");
    assert!(start.elapsed() < Duration::from_secs(20));
}

#[test]
fn positions_just_below_a_half() {
    all(&[
        ("count(subsequence(1 to 5, 0.49999999999999994e0, 1))", "0"),
        ("let $r := (1 to 5) return count(subsequence($r, 0.49999999999999994e0, 1))", "0"),
        ("count(subsequence((1, 2, 3), 1, 0.49999999999999994e0))", "0"),
        ("substring('hello', 0.49999999999999994e0, 1) = ''", "true"),
        ("subsequence(1 to 10000000000000000, 4503599627370497, 1)", "4503599627370497"),
        ("substring('hello', 1.5, 2.6)", "ell"),
        ("substring('hello', -0.5, 2)", "h"),
        ("substring('hello', 1, xs:double('INF'))", "hello"),
        ("substring('hello', xs:double('NaN'))", ""),
    ]);
}

#[test]
fn ranges_that_are_equal_to_one_number() {
    all(&[
        ("9007199254740992e0 != (9007199254740992 to 9007199254740993)", "false"),
        ("xs:float(16777216) != (16777216 to 16777217)", "false"),
        ("1 != (1 to 2)", "true"),
        ("2 != (1 to 2)", "true"),
        ("1.5 != (1 to 1)", "true"),
        ("1 != (1 to 1)", "false"),
    ]);
}

#[test]
fn removing_items_at_the_ends() {
    let start = Instant::now();
    all(&[
        ("remove((1, 2, 3), 1), 0, remove((1, 2, 3), 3), 0, remove((1, 2, 3), 2)", "2 3 0 1 2 0 1 3"),
        ("remove((1, 2), 0), 0, remove((1, 2), 3), 0, remove(1, 1), 0, remove((), 1), remove((), 0)", "1 2 0 1 2 0 0"),
        (
            "array:remove([1, 2, 3], 1)?*, 0, array:remove([1, 2, 3], 3)?*, 0, array:remove([1, 2, 3], (1, 3))?*",
            "2 3 0 1 2 0 2",
        ),
        ("array:size(array:remove([1], 1)), array:remove([1, 2], ())?*", "0 1 2"),
        ("array:remove([1, 2], 3)", "err:FOAY0001"),
        ("count(fold-left(1 to 10000, 1 to 10001, function($rest, $i) { remove($rest, 1) }))", "1"),
    ]);
    assert!(start.elapsed() < Duration::from_secs(20));
}

#[test]
fn very_small_decimals() {
    // 10 to the power of -(2^n)
    let tiny = |n: usize| format!("fold-left(1 to {n}, xs:decimal('0.1'), function($a, $b) {{ $a * $a }})");
    all(&[
        (&format!("1 div {} lt 1", tiny(31)), "err:FOAR0001"),
        (&format!("1 div {}", tiny(18)), "err:FOAR0002"),
        (&format!("{} eq {}, {} gt {}", tiny(17), tiny(18), tiny(17), tiny(18)), "false true"),
        // Too small for a decimal (F&O §4.2).
        (&tiny(31), "0"),
    ]);
}

#[test]
fn long_pictures() {
    let start = Instant::now();
    all(&[
        ("string-length(format-date(xs:date('2002-12-31'), '[Yw,1000000]'))", "1000000"),
        ("string-length(format-number(1, string-join((1 to 200000) ! '0,') || '0'))", "400001"),
        ("string-length(format-number(1, '0.' || string-join((1 to 200000) ! '0,') || '0'))", "400003"),
        ("format-number(1234567.891234, '#,##0.00,00,0')", "1,234,567.89,12,3"),
        ("format-number(1234567, '#,####,00')", "1,2345,67"),
        ("format-number(5, '0e0'), format-number(5, 'e0'), format-number(5, '0e')", "5e0 e5 5e"),
        ("format-time(xs:time('10:00:00.123456'), '[f001.001]')", "123.456"),
    ]);
    assert!(start.elapsed() < Duration::from_secs(20));
}

#[test]
fn many_values_for_one_key() {
    let start = Instant::now();
    all(&[
        ("count(map:merge((1 to 100000) ! map { 'a': . }, map { 'duplicates': 'combine' })?a)", "100000"),
        ("map:merge((map { 1: (1, 2) }, map { 1: () }, map { 1: 3 }), map { 'duplicates': 'combine' })?1", "1 2 3"),
    ]);
    assert!(start.elapsed() < Duration::from_secs(20));
}

#[test]
fn text_declarations_of_fragments() {
    for wrong in [
        "encodingbogus",
        "version=\"9\" encoding=",
        "encoding=\"a\" encoding=\"b\"",
        "version=\"1.0\"",
        "version=\"1.0\"encoding=\"a\"",
        "encoding=\"\"",
        "encoding=\"a\" standalone=\"yes\"",
    ] {
        assert_eq!(result(&format!("parse-xml-fragment('<?xml {wrong}?>x')")), "err:FODC0006", "{wrong}");
    }
    all(&[
        ("parse-xml-fragment('<?xml version=\"1.0\" encoding = \"UTF-8\" ?>x')", "x"),
        ("parse-xml-fragment('<?xml encoding=''utf-8''?>x')", "x"),
        ("parse-xml-fragment('<?xml-stylesheet x?>x')", "x"),
    ]);
}

/// The name of a file was a part of its URI as it is.
#[test]
#[cfg_attr(target_family = "wasm", ignore = "needs a temporary directory")]
fn files_with_special_names_in_directories() {
    let directory = std::env::temp_dir().join(format!("nimloth-found-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    for (name, content) in [("a b.xml", "<a/>"), ("a c.xml", "<other/>"), ("a%20c.xml", "<pc/>"), ("h#x.xml", "<h/>")] {
        std::fs::write(directory.join(name), content).unwrap();
    }
    let uri = nimloth::uri::file_path_to_uri(&directory.display().to_string());
    let mut resources = nimloth::Resources::new();
    resources.allow_file_access(true);
    let resources = std::sync::Arc::new(resources);
    let expression = format!(
        "let $c := collection('{uri}/') return (doc('{uri}/a%20c.xml')/name(*), $c ! doc(document-uri(.))/name(*),
         $c ! (doc(document-uri(.)) is .), $c ! substring-after(document-uri(.), '{uri}/'),
         deep-equal(uri-collection('{uri}/'), $c ! document-uri(.)))"
    );
    let value = XPath::compile(&expression).unwrap().context().resources(resources).evaluate().unwrap();
    let text: Vec<String> = value.iter().map(|i| i.string_value().unwrap()).collect();
    std::fs::remove_dir_all(&directory).unwrap();
    assert_eq!(text.join(" "), "other a other pc h true true true true a%20b.xml a%20c.xml a%2520c.xml h%23x.xml true");
}

#[test]
fn equal_decimals_with_many_digits() {
    let start = Instant::now();
    let long = "let $d := (1 to 60) ! xs:decimal('1.' || string-join((1 to 40000) ! '7') || '1')";
    assert_eq!(result(&format!("{long} return count(distinct-values(($d, $d[1] + 1)))")), "2");
    let numbers = "100000000000000000000, xs:decimal('100000000000000000000.0'), 1e20, 7, 7.0, 7.5, xs:decimal('7.50')";
    assert_eq!(result(&format!("count(distinct-values(({numbers})))")), "3");
    assert!(start.elapsed() < Duration::from_secs(60), "{:?}", start.elapsed());
}

#[test]
fn nothing_repeated_many_times() {
    let start = Instant::now();
    let nested = |levels: usize| format!("{}{}", "(?:".repeat(levels), "){32}".repeat(levels));
    assert_eq!(result(&format!("matches('a', '{}'), matches('a', '^{}b')", nested(40), nested(12))), "true false");
    assert_eq!(result("matches('aab', '^(?:(?:a){2}){1}b$'), matches('', '^(?:(){3}){3}$')"), "true true");
    assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
}

#[test]
fn empty_segments_in_paths() {
    let cases = [
        ("..", "http://a/b//c/", "http://a/b//"),
        ("../", "http://a/b//c/", "http://a/b//"),
        (".", "http://a//b", "http://a//"),
        ("/..//g", "http://a/b", "http://a//g"),
        ("../../../..//g", "http://a/b/c/d", "http://a//g"),
        ("..", "foo:bar", "foo:"),
        ("x/./../y", "foo:bar", "foo:/y"),
        ("..//g", "file:/a/b", "file:/.//g"),
        ("../../../g", "http://a/b/c/d;p?q", "http://a/g"),
        ("./../g", "http://a/b/c/d;p?q", "http://a/b/g"),
        ("./g/.", "http://a/b/c/d;p?q", "http://a/b/c/g/"),
        ("g/../h", "http://a/b/c/d;p?q", "http://a/b/c/h"),
        ("..g", "http://a/b/c/d;p?q", "http://a/b/c/..g"),
        ("", "http://a", "http://a"),
        (".", "http://a", "http://a/"),
    ];
    for (reference, base, expected) in cases {
        assert_eq!(result(&format!("resolve-uri('{reference}', '{base}')")), expected, "{reference} for {base}");
    }
}

#[test]
fn positions_beyond_all_limits() {
    let (large, huge) = ("18446744073709551617", "170141183460469231731687303715884105727");
    all(&[
        (&format!("insert-before((1, 2), {large}, 0), insert-before((1, 2), -{huge}, 0)"), "1 2 0 0 1 2"),
        (&format!("array:subarray([1, 2], 2, {huge})"), "err:FOAY0001"),
        (&format!("array:subarray([1, 2], -{huge})"), "err:FOAY0001"),
        (&format!("array:subarray([1, 2], {huge})"), "err:FOAY0001"),
        ("array:subarray([1, 2], 3)?*, 0, array:subarray([1, 2], 2, 1)?*", "0 2"),
    ]);
}

#[test]
fn escaped_keys_that_differ_in_case() {
    let keys = |code: &str| {
        let null = |code: &str| format!("<null key=\"{}u{code}\" escaped-key=\"true\"/>", '\\');
        let text = format!(
            "<map xmlns=\"http://www.w3.org/2005/xpath-functions\">{}{}</map>",
            null(code),
            null(&code.to_uppercase())
        );
        format!("xml-to-json(parse-xml('{text}'))")
    };
    all(&[(&keys("fffe"), "err:FOJS0006"), (&keys("d80a"), "err:FOJS0006")]);
}

/// White space is that of XML, not that of Unicode.
#[test]
fn white_space_around_names() {
    let text = "<!DOCTYPE a [<!ELEMENT a EMPTY><!ATTLIST a i ID #IMPLIED r IDREF #IMPLIED>]><a i=\"x\" r=\"x\"/>";
    let count = |id: &str| format!("count(idref('{id}', parse-xml('{text}')))");
    all(&[(&count("x"), "1"), (&count("\u{A0}x"), "0"), (&count(" x "), "1")]);
}
