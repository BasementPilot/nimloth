//! Path expressions and axes over a real document (milestone 2).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use nimloth::Document;
use nimloth_integration_tests::{eval, fixture};

#[track_caller]
fn check(xpath: &str, expected: &str) {
    let doc = fixture("books.xml");
    match eval(&doc, xpath) {
        Ok(v) => assert_eq!(v, expected, "{xpath}"),
        Err(e) => panic!("{xpath}: {e}"),
    }
}

#[track_caller]
fn check_error(xpath: &str, code: &str) {
    let doc = fixture("books.xml");
    match eval(&doc, xpath) {
        Ok(v) => panic!("{xpath}: expected {code}, got {v}"),
        Err(e) => assert!(e.is(code), "{xpath}: expected {code}, got {e}"),
    }
}

#[test]
fn positional_semantics_are_distinct() {
    // //book[1] selects the first book child of each parent.
    check("//book[1]", "b1 b3");
    // (//book)[1] selects the first book in document order.
    check("(//book)[1]", "b1");
    // ancestor::*[1] is the nearest ancestor (reverse axis position).
    check("//title[. = 'Franconian Rivers']/ancestor::*[1]", "b3");
    // (ancestor::*)[1] is the outermost ancestor (document order).
    check("//title[. = 'Franconian Rivers']/(ancestor::*)[1]", "library");
    check("//book[@id = 'b2']/preceding-sibling::*[1]", "b1");
    check("//book[@id = 'b3']/preceding::book[1]", "b2");
    check("//book[@id = 'b3']/(preceding::book)[1]", "b1");
}

#[test]
fn constant_positional_predicates_on_steps() {
    check("//shelf[1]/book[0]", "");
    check("//shelf[1]/book[1.5]", "");
    check("//shelf[1]/book[2.0]", "b2");
    check("//shelf[1]/book[2e0]", "b2");
    check("//shelf[1]/book[3]", "");
    check("//shelf[1]/book[1][@price = 15]", "");
    check("//shelf[1]/book[@price = 15][1]", "b2");
    check("//book[@id = 'b3']/preceding::*[2]/string()", "Ana");
    check("//book[@id = 'b2']/ancestor-or-self::*[2]", "s1");
    check("count(//book/preceding-sibling::*[1])", "1");
}

#[test]
fn descendant_rewrite_preserves_positional_semantics() {
    check("//book[@price > 20]", "b1 b3");
    check("//book[@price > 20][1]", "b1 b3");
    check("(//book[@price > 20])[1]", "b1");
    check("//book[position() = 1]", "b1 b3");
    check("//book[last()]", "b2 b3");
    check("//book[not(author = 'Tim')]", "b2 b3");
    check("//author[exists(../title)][2]/string()", "Bo");
    check("//*[@id][contains(@id, 'b')][1]", "b1 b3");
    check("count(//title[. instance of element()])", "3");
    check("//book[@Q{urn:extra}rating]", "b3");
    check("//book[author][2]", "b2");
    check("//book[title][1]", "b1 b3");
    check("//book[string(@price)]", "b1 b2 b3");
    check("//author[../@id = 'b2'][last()]/string()", "Bo");
}

#[test]
fn innermost_and_outermost() {
    check("innermost((//shelf, //book, //title))", "title title title");
    check("outermost((//title, //book, /library))", "library");
    check("outermost((//title, //book[1]))", "b1 title b3");
    check("innermost(())", "");
}

#[test]
fn abbreviated_syntax() {
    check("count(//book)", "3");
    check("/library/shelf/@id", "s1 s2");
    check("//book[@price > 20]", "b1 b3");
    check("//book[author = 'Bo']/title/string()", "XPath Essentials");
    check("//author[2]", "author");
    check("//title/..", "b1 b2 b3");
    check("//shelf[2]/book/@Q{urn:extra}rating", "5");
    check_error("//@x:rating", "XPST0081");
    check("//book[last()]", "b2 b3");
    check("sum(//book/@price)", "87");
    check("//book[title][author][2]", "b2");
}

#[test]
fn all_axes() {
    check("/library/shelf[1]/child::book", "b1 b2");
    check("count(/library/descendant::book)", "3");
    check("count(/library/descendant-or-self::*)", "13");
    check("//book[@id='b2']/following-sibling::*", "");
    check("//book[@id='b1']/following-sibling::*", "b2");
    check("//book[@id='b1']/following::book", "b2 b3");
    check("//book[@id='b3']/parent::*", "s2");
    check("//book[@id='b3']/ancestor::*", "library s2");
    check("//book[@id='b3']/ancestor-or-self::*", "library s2 b3");
    check("//book[@id='b2']/preceding-sibling::*", "b1");
    check("//book[@id='b3']/self::book", "b3");
    check("//book[@id='b3']/self::shelf", "");
    check("//book[@id='b1']/attribute::*", "b1 42 2021");
    check("//book[@id='b1']/@*/name()", "id price year");
    check("//book[@id='b1']/namespace::*/name()", "xml x");
    check_error("//book/namespaces::*", "XPST0003");
}

#[test]
fn kind_tests_and_wildcards() {
    check("count(//shelf[2]/node())", "7");
    check("//shelf[2]/comment()/string()", " end of shelf ");
    check("//processing-instruction()/name()", "catalog");
    check("//processing-instruction('catalog')/string()", "updated");
    check("count(//text()[normalize-space()])", "7");
    check("count(/library/*)", "2");
    check("//@*:rating/string()", "5");
    check("//@Q{urn:extra}*/string()", "5");
    check("//element(book)[1]", "b1 b3");
    check("//attribute(price)/string()", "42 15 30");
    check("(/) instance of document-node(element(library))", "true");
    check("(/) instance of document-node(element(shelf))", "false");
    check_error("/ instance of document-node()", "XPST0003");
    check("//book[1] instance of element(book)+", "true");
    check("count(//book/@price[. instance of attribute(price, xs:untypedAtomic)])", "3");
}

#[test]
fn set_operations_and_node_comparisons() {
    check("(//book[@id='b3'] | //book[@id='b1'])", "b1 b3");
    check("//book intersect //shelf[1]/book", "b1 b2");
    check("//book except //shelf[1]/book", "b3");
    check("(//book)[1] is (//book[@price = 42])", "true");
    check("(//book)[1] << (//book)[2]", "true");
    check("(//book)[1] >> (//book)[2]", "false");
    check_error("(//book, 1) | //shelf", "XPTY0004");
}

#[test]
fn root_and_mixed_paths() {
    check("/", "#document-node");
    check("/*", "library");
    check("//book/title/string-length()", "14 16 17");
    check("//book/@price/(. * 2)", "84 30 60");
    check_error("//book/(., 1)", "XPTY0018");
    check("//book ! @id ! string()", "b1 b2 b3");
    check("for $b in //book return $b/@year/string()", "2021 1999 2010");
    check("//book[some $a in author satisfies starts-with($a, 'P')]", "b3");
}

#[test]
fn node_functions() {
    check("name(/*)", "library");
    check("local-name(//@Q{urn:extra}rating)", "rating");
    check("namespace-uri(//@*:rating)", "urn:extra");
    check("//book[1]/root() is /", "true");
    check("count(innermost(//shelf | //book))", "3");
    check("count(outermost(//shelf | //book))", "2");
    check("has-children((//book)[1])", "true");
    check("in-scope-prefixes(/*)", "xml x");
}

#[test]
#[cfg_attr(target_family = "wasm", ignore = "needs paths of the host")]
fn base_and_document_uris() {
    let doc = fixture("books.xml");
    let uri = eval(&doc, "document-uri(/)").unwrap();
    assert!(uri.starts_with("file:///") && uri.ends_with("/tests/fixtures/books.xml"), "{uri}");
    assert_eq!(eval(&doc, "base-uri((//book)[1]) = document-uri(/)").unwrap(), "true");

    let options = nimloth::ParseOptions::default().document_uri("http://example.org/a/doc.xml".to_owned());
    let doc = nimloth::Document::parse_with(
        "<r xml:base='sub/'><s xml:base='../other/x.xml' k='v'><t/></s><u xml:base='http://abs.example/'/></r>",
        &options,
    )
    .unwrap();
    for (expr, expected) in [
        ("base-uri(/r)", "http://example.org/a/sub/"),
        ("base-uri(//s)", "http://example.org/a/other/x.xml"),
        ("base-uri(//t)", "http://example.org/a/other/x.xml"),
        ("base-uri(//s/@k)", "http://example.org/a/other/x.xml"),
        ("base-uri(//u)", "http://abs.example/"),
        ("base-uri(/)", "http://example.org/a/doc.xml"),
    ] {
        assert_eq!(eval(&doc, expr).unwrap(), expected, "{expr}");
    }
}

/// `exists`, `empty`, `boolean`, `not` and EBV over paths stop at the first
/// node; they must agree with counting the full result.
#[test]
fn early_exit_matches_full_evaluation() {
    let doc = nimloth_integration_tests::fixture("books.xml");
    let paths = [
        "//book",
        "//book[@id = 'nope']",
        "//book/title",
        "/*/*/*/*",
        "//author/ancestor::*[@id]",
        "//title/following-sibling::*",
        "//title/preceding::book",
        "//*[not(*)]/parent::*/@*",
        "(//book)[1]/descendant-or-self::node()",
        "//book[title][author]/self::book",
        "//book[position() = 2]/title",
        "//book[last()]/title",
        "/descendant::book/child::title[. = 'x']",
        "//@*",
    ];
    for p in paths {
        let full = nimloth_integration_tests::eval(&doc, &format!("count({p}) > 0")).unwrap();
        for (expr, expected) in [
            (format!("exists({p})"), full.clone()),
            (format!("boolean({p})"), full.clone()),
            (format!("if ({p}) then 'true' else 'false'"), full.clone()),
            (format!("empty({p})"), if full == "true" { "false".into() } else { "true".into() }),
            (format!("not({p})"), if full == "true" { "false".into() } else { "true".into() }),
        ] {
            assert_eq!(nimloth_integration_tests::eval(&doc, &expr).unwrap(), expected, "{expr}");
        }
    }
    // Errors that full evaluation reports are still reported.
    assert!(nimloth_integration_tests::eval(&doc, "exists((1, 2)/a)").is_err());
}

/// Leading `position() op N` predicates slice the axis; results must equal
/// the general predicate evaluation (the `+ 0` defeats the shortcut).
#[test]
fn positional_windows_match_general_predicates() {
    let doc = nimloth_integration_tests::fixture("books.xml");
    for axis in
        ["//book/child::*", "//title/ancestor::*", "//book/preceding::*", "/descendant::*", "//author/following::*"]
    {
        for (op, n) in [
            ("=", "2"),
            ("<", "3"),
            ("<=", "2.5"),
            (">", "1"),
            (">=", "2"),
            ("<", "0"),
            ("=", "1.5"),
            (">", "100"),
            ("<", "-3"),
            ("!=", "1"),
        ] {
            let fast = format!("{axis}[position() {op} {n}]/name()");
            let slow = format!("{axis}[position() + 0 {op} {n}]/name()");
            let swapped = format!(
                "{axis}[{n} {} position()]/name()",
                match op {
                    "<" => ">",
                    "<=" => ">=",
                    ">" => "<",
                    ">=" => "<=",
                    o => o,
                }
            );
            let expected = nimloth_integration_tests::eval(&doc, &slow).unwrap();
            assert_eq!(nimloth_integration_tests::eval(&doc, &fast).unwrap(), expected, "{fast}");
            assert_eq!(nimloth_integration_tests::eval(&doc, &swapped).unwrap(), expected, "{swapped}");
        }
    }
    assert_eq!(
        nimloth_integration_tests::eval(&doc, "count(//*[position() le 1][last()])").unwrap(),
        nimloth_integration_tests::eval(&doc, "count(//*[position() + 0 le 1][last()])").unwrap()
    );
}

/// `some`/`every` over paths visit nodes without building the sequence;
/// results must match the materialized evaluation (`(path, ())` defeats it).
#[test]
fn quantifiers_over_paths_match_full_evaluation() {
    let doc = nimloth_integration_tests::fixture("books.xml");
    for path in ["//book", "//book/title", "//title/ancestor::*", "//@*", "//book[@id = 'none']"] {
        for cond in ["exists($x/@id)", "name($x) = 'book'", "string-length(string($x)) > 3", "$x is $x"] {
            for q in ["some", "every"] {
                let fast = format!("{q} $x in {path} satisfies {cond}");
                let slow = format!("{q} $x in ({path}, ()) satisfies {cond}");
                assert_eq!(
                    nimloth_integration_tests::eval(&doc, &fast).unwrap(),
                    nimloth_integration_tests::eval(&doc, &slow).unwrap(),
                    "{fast}"
                );
            }
        }
    }
}

/// A small deterministic generator for documents with heavily nested
/// elements of few names.
fn nested_document(seed: u64, nodes: usize) -> nimloth::Document {
    let mut state = seed;
    let mut next = move |n: u64| {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (state >> 33) % n
    };
    let mut xml = String::from("<r>");
    let mut open: Vec<&str> = Vec::new();
    for i in 0..nodes {
        if next(5) < 2 {
            if let Some(name) = open.pop() {
                xml.push_str(&format!("</{name}>"));
            }
        }
        let name = ["a", "b", "c"][next(3) as usize];
        xml.push_str(&format!("<{name} id=\"{i}\">"));
        open.push(name);
    }
    while let Some(name) = open.pop() {
        xml.push_str(&format!("</{name}>"));
    }
    xml.push_str("</r>");
    nimloth::Document::parse(&xml).unwrap()
}

/// Every shortcut over paths must agree with the general evaluation, which
/// `(path, ())` forces, also where context nodes are nested.
#[test]
fn path_shortcuts_agree_on_nested_documents() {
    let steps = ["/a", "//a", "//b", "/c", "//*", "/descendant-or-self::b", "/descendant::c[@id]", "//a[b]"];
    let last = ["", "/@id", "/self::a", "/..", "/ancestor::b", "/following-sibling::*", "/following::c"];
    for seed in 1..6 {
        let doc = nested_document(seed, 40);
        for first in ["/r", "/"] {
            for s1 in steps {
                for s2 in steps {
                    for l in last {
                        let first = if first == "/" { "" } else { first };
                        let path = format!("{first}{s1}{s2}{l}");
                        // Pairs of (shortcut, general) with positions as output.
                        let general = format!("({path}, ())");
                        let ids = "! (@id, .)[1] ! string()";
                        for template in [
                            format!("head(PATH) {ids}"),
                            format!("(PATH)[1] {ids}"),
                            format!("(PATH)[3] {ids}"),
                            format!("(PATH)[position() < 4] {ids}"),
                            format!("(PATH)[position() = 2] {ids}"),
                            format!("(PATH)[position() > 2] {ids}"),
                            "exists(PATH)".to_owned(),
                            "some $x in PATH satisfies $x/@id = '7'".to_owned(),
                            "every $x in PATH satisfies name($x) != 'b'".to_owned(),
                        ] {
                            let fast = template.replace("PATH", &path);
                            let slow = template.replace("PATH", &general);
                            assert_eq!(
                                nimloth_integration_tests::eval(&doc, &fast).unwrap(),
                                nimloth_integration_tests::eval(&doc, &slow).unwrap(),
                                "seed {seed}: {fast}"
                            );
                        }
                    }
                }
            }
        }
    }
}

/// Repeated descendant steps over deeply nested elements must not visit
/// nodes once per combination of ancestors.
#[test]
fn nested_descendant_steps_stay_polynomial() {
    let doc = nimloth::Document::parse(&format!("{}{}", "<a>".repeat(400), "</a>".repeat(400))).unwrap();
    let path = "//a".repeat(8);
    for (expression, expected) in [
        (format!("exists({path}/b)"), "false"),
        (format!("every $x in {path} satisfies name($x) = 'a'"), "true"),
        (format!("count({path})"), "393"),
    ] {
        assert_eq!(nimloth_integration_tests::eval(&doc, &expression).unwrap(), expected, "{expression}");
    }
}

#[test]
fn positions_are_compared_exactly() {
    check("//shelf[1]/book[1.00000000000000000000000000001]", "");
    check("(//book)[1.00000000000000000000000000001]", "");
    check("//shelf[1]/book[position() = 1.00000000000000000000000000001]", "");
    check("//shelf[1]/book[position() < 1.00000000000000000000000000001]", "b1");
    check("//shelf[1]/book[position() <= 0.99999999999999999999999999999]", "");
    check("//shelf[1]/book[position() ge 1.00000000000000000000000000001][1]", "b2");
    check("//shelf[1]/book[1.0]", "b1");
    check("//shelf[1]/book[1e0]", "b1");
}

#[test]
fn predicates_that_are_variables() {
    check("for $i in (2, 1, 0, 9, -1, 1.5, 1.00000000000000000000000000001) return (//book)[$i]", "b2 b1");
    check("let $i := xs:double('NaN') return (//book)[$i]", "");
    check("let $i := true() return (//shelf[1]/book)[$i]", "b1 b2");
    check("let $i := () return (//book)[$i]", "");
    check("let $i := 'x' return (//book)[$i][1]", "b1");
    check_error("let $i := (1, 2) return (//book)[$i]", "FORG0006");
    check_error("let $i := xs:date('2020-01-01') return (//book)[$i]", "FORG0006");
    check("let $i := (1, 2) return ()[$i]", "");
}

/// Positions that are calculated without a look at the items give what the comparison for each item gives.
#[test]
fn predicates_that_calculate_a_position() {
    let doc = fixture("books.xml");
    let variables = "let $i := 3, $j := 2, $e := (), $u := xs:untypedAtomic('2'), $n := xs:double('NaN'), $m := map{'a': 2}, \
                     $big := 100000000000000000000, $two := (1, 2), $s := ('a', 'b', 4, 'd', 5, 'f')";
    let bases = [
        "$s",
        "()",
        "'a'",
        "(1 to 10)",
        "($j to $i)",
        "($i to $j)",
        "(//book)",
        "//shelf[1]/book",
        "//title/ancestor::*",
        "//book[@id]",
        "reverse($s)",
        "(for $k in 1 to 7 return $k * 2)",
    ];
    let values = [
        "$i - 1",
        "$i + $j - 4",
        "-$i",
        "-(-$j)",
        "last() - 1",
        "last() - $i",
        "last() + 1",
        "last() * 0.5",
        "last() idiv 2",
        "$i div 2",
        "$n + 1",
        "$big * 2",
        "$e + 1",
        "$u + 0",
        "$m?a",
        "$m?b",
        "xs:integer($u)",
        "xs:double(2)",
        "count($s) - 4",
        "count($two[. = 2]) + 1",
        "round(2.4)",
        "min(($i, $j))",
        "string-length('ab')",
        "$s[3] - 2",
    ];
    for base in bases {
        for value in values {
            let text = |predicate: &str| {
                let steps = if base.starts_with("//") { "/string()" } else { " ! string()" };
                let source = format!("{variables} return string-join({base}[{predicate}]{steps}, '|')");
                eval(&doc, &source).unwrap_or_else(|e| panic!("{source}: {e}"))
            };
            // Nothing is calculated in advance for the first of them.
            let expected = text(&format!("position() + 0 = ({value})"));
            for fast in [value.to_owned(), format!("position() = {value}"), format!("({value}) = position()")] {
                assert_eq!(text(&fast), expected, "{base}[{fast}]");
            }
        }
        // These depend on the item or its place.
        for value in ["position() - 1", "last() - position()", "string-length() - string-length() + 2"] {
            let count = |predicate: &str| {
                eval(&doc, &format!("{variables} return count({base}[{predicate}])")).unwrap_or_else(|e| panic!("{e}"))
            };
            assert_eq!(count(value), count(&format!("position() + 0 = ({value})")), "{base}[{value}]");
        }
    }
    // Values that are no numbers.
    check(
        "let $m := map{'t': true(), 'f': false(), 's': 'x'} return for $k in ('t', 'f', 's') return count((1 to 5)[$m($k)])",
        "5 0 5",
    );
    check(
        "let $m := map{'t': true(), 'f': false(), 's': 'x'} return for $k in ('t', 'f', 's') return count((1 to 5)[$m?($k)])",
        "5 0 5",
    );
    check("let $i := (1, 3) return (//book)[position() = $i]/@id/string()", "b1 b3");
    check("count((//book)[position() = (last(), 1)])", "2");
    // Errors are those of the predicate, and there are none without items.
    for (predicate, code) in [
        ("$i idiv 0", "FOAR0001"),
        ("last() idiv ($i - 3)", "FOAR0001"),
        ("$m?s - 1", "XPTY0004"),
        ("$m?a", "FORG0006"),
        ("$m?a + 1", "XPTY0004"),
    ] {
        let source =
            |base: &str| format!("let $i := 3, $m := map{{'a': (1, 2), 's': 'x'}} return count({base}[{predicate}])");
        for base in ["('a', 'b')", "(//book)", "//shelf[1]/book", "(1 to 5)"] {
            check_error(&source(base), code);
        }
        for base in ["()", "//nothing", "(2 to 1)"] {
            check(&source(base), "0");
        }
    }
    check_error("let $i := 1 return ('a', 'b')[position() = $i + current-date()]", "XPTY0004");
}

#[test]
fn namespace_axis() {
    let xml = "<a xmlns='urn:d' xmlns:p='urn:p' x='1'><b xmlns='' xmlns:p='urn:q' p:y='2'><c xmlns:z='urn:z'>t</c></b><!--n--></a>";
    let doc = nimloth::Document::parse(xml).unwrap();
    let check = |xpath: &str, expected: &str| match eval(&doc, xpath) {
        Ok(v) => assert_eq!(v, expected, "{xpath}"),
        Err(e) => panic!("{xpath}: {e}"),
    };
    check(
        "string-join(sort(/*/namespace::*/(name() || '=' || .)), ' ')",
        "=urn:d p=urn:p xml=http://www.w3.org/XML/1998/namespace",
    );
    // The nearest declaration counts, and the default one can be undone.
    check("string-join(sort(//b/namespace::* ! name()), ' ')", "p xml");
    check("string(//c/namespace::p)", "urn:q");
    check("count(//namespace::*)", "8");
    check("count(//c/namespace-node())", "3");
    check("count(//c/namespace::node())", "3");
    check("count(//c/namespace::element())", "0");
    check("count(//c/namespace::Q{}p) + count(//c/namespace::Q{urn:q}p) + count(//c/namespace::*:p)", "2");
    check("count((//c/text(), //@*, //comment(), /)/namespace::*)", "0");
    // Every element has nodes of its own, with their identity and order.
    check("/*/namespace::p is /*/namespace::p", "true");
    check("//c/namespace::p is //b/namespace::p", "false");
    check("count(//c/namespace::p | //c/namespace::p)", "1");
    check("generate-id(//c/namespace::p) = (generate-id(//c), generate-id(//b/namespace::p))", "false");
    check("//b << //b/namespace::p and //b/namespace::p << //b/@* and //b/namespace::p << //c", "true");
    check("name((//@x | /*/namespace::* | /*)[last()])", "x");
    // The other axes from a namespace node.
    check("//c/namespace::z/../name()", "c");
    check("string-join(//c/namespace::z/ancestor::*/name(), ' ')", "a b c");
    check("count(//c/namespace::z/ancestor-or-self::node())", "5");
    check("count(//c/namespace::z/(self::node(), descendant-or-self::node()))", "1");
    check("count(//c/namespace::z/(child::node(), descendant::node(), @*, namespace::*))", "0");
    check("count(//c/namespace::z/(following-sibling::node(), preceding-sibling::node()))", "0");
    check("count(//b/namespace::p/following::node())", "3");
    check("count(//b/namespace::p/preceding::node())", "0");
    check("count(//c/namespace::z/root())", "1");
    // Values and kinds.
    check("//c/namespace::z instance of namespace-node()", "true");
    check("//c/namespace::z instance of element()", "false");
    check("data(//c/namespace::z) instance of xs:string", "true");
    check("local-name(//c/namespace::z) || namespace-uri(//c/namespace::z)", "z");
    check("empty(/*/namespace::*[. = 'urn:d']/node-name())", "true");
    check("ends-with(path(//c/namespace::z), '/namespace::z')", "true");
    check("deep-equal(//b/namespace::p, //c/namespace::p)", "true");
    check("deep-equal(/*/namespace::p, //c/namespace::p)", "false");
    check("count(innermost((//c, //c/namespace::z)))", "1");
    assert!(eval(&doc, "serialize(//c/namespace::z)").unwrap_err().is("SENR0001"));
}

/// Unions of nodes that are in order already are not sorted, and all others still are.
#[test]
fn unions_in_every_order() {
    let document = Document::parse("<r a='1' b='2'>x<c/>y<d/></r>").unwrap();
    for (source, expected) in [
        ("/r/(@* | node())", "1 2 #text c #text d"),
        ("/r/(node() | @*)", "1 2 #text c #text d"),
        ("/r/(* | text())", "#text c #text d"),
        ("/r/(d | c)", "c d"),
        ("/r/(c | c)", "c"),
        ("/r/((c, d, c) | @a)", "1 c d"),
        ("/r/((d, c) | ())", "c d"),
        ("/r/(() | (c, c))", "c"),
        ("() | ()", ""),
        ("/r/(@* | none)", "1 2"),
        ("/r/(none | d)", "d"),
    ] {
        assert_eq!(eval(&document, source).unwrap(), expected, "{source}");
    }
    for source in ["/r/(1 | c)", "/r/(c | 1)", "1 | 2", "() | 1"] {
        let error = eval(&document, source).unwrap_err();
        assert!(error.is("XPTY0004"), "{source}: {error}");
    }
}

/// Conditions of positions, also two in a row, select what the comparison for each item selects. The place of an
/// item is written as `position() + 0` for that, for which nothing is calculated in advance.
#[test]
fn predicates_that_calculate_places() {
    let doc = fixture("books.xml");
    let variables = "let $i := 3, $j := 2, $u := xs:untypedAtomic('2'), $n := xs:double('NaN'), $two := (1, 2), \
                     $big := 100000000000000000000, $f := function($x) { $x + 1 }, $s := ('a', 'b', 4, 'd', 5, 'f')";
    let bases = [
        "$s",
        "()",
        "'a'",
        "(1 to 10)",
        "($j to $i)",
        "(//book)",
        "//shelf[1]/book",
        "//title/ancestor::*",
        "//title/ancestor-or-self::node()",
        "//author/preceding::*",
        "//book/following-sibling::*",
        "//library/descendant::node()",
        "reverse($s)",
        "(for $k in 1 to 7 return $k * 2)",
        "$s[string() != 'b']",
        "(//book)[@id != 'b2']",
    ];
    let predicates = [
        "[P = $j to $i]",
        "[$j to $i = P]",
        "[P = $i to $j]",
        "[P = $j to last() - 1]",
        "[P = 0 to $j]",
        "[P = -5 to -1]",
        "[P = $big to $big]",
        "[P != $j]",
        "[P != 1]",
        "[P != last()]",
        "[P != $n]",
        "[P != 9]",
        "[P != 2.5]",
        "[P != ($i, $j)]",
        "[P = last()]",
        "[P lt $i]",
        "[$i gt P]",
        "[$i <= P]",
        "[P > 1.5]",
        "[P <= 2.5]",
        "[P < $big]",
        "[P > -$big]",
        "[P >= $j and P <= $i]",
        "[P > $j and P < last()]",
        "[P > 1 and P != last()]",
        "[P >= $i and P <= $j]",
        "[P = $j and P = $j]",
        "[P = $two and P > 1]",
        "[P > 1 and string() != 'b']",
        "[P = ($i, $j, 1)]",
        "[P = ($i, 2.5, -1, 0, $j, $j)]",
        "[P = $two]",
        "[P = ()]",
        "[P = $u]",
        "[P < $u]",
        "[P = ($u, $i)]",
        "[P = (if ($j = 2) then $i else 1)]",
        "[P = $f($j)]",
        "[P = ($i, 1)[2]]",
        "[P > $j][P = 1]",
        "[P > $j][P = 9]",
        "[P >= $j][P <= 2]",
        "[P > 1][P = $j]",
        "[P > 1][P = last()]",
        "[P < $i][P != 1]",
        "[P = $j to $i][P = $j][P = 1]",
        "[P > 1][P > 1][P < 3]",
        "[P < 4][P > 2]",
        "[P > 1][string() != 'x'][P = 1]",
        "[string() != 'a'][P = 1]",
        "[string() != 'a'][P = $j]",
        "[string() != 'a'][P < $i][string() != 'b'][P = 1]",
        "[string() = 'nothing'][P = 1]",
        "[string-length() > 1][P = last()]",
        "[string-length() > 1][P != 1]",
    ];
    for base in bases {
        for predicate in predicates {
            let steps = if base.starts_with("//") { "/(string() || name())" } else { " ! string()" };
            let text = |predicate: &str| {
                let source = format!("{variables} return string-join({base}{predicate}{steps}, '|')");
                eval(&doc, &source).unwrap_or_else(|e| panic!("{source}: {e}"))
            };
            let expected = text(&predicate.replace('P', "(position() + 0)"));
            let fast = predicate.replace('P', "position()");
            assert_eq!(text(&fast), expected, "{base}{fast}");
            // The number alone is short for a comparison with it.
            let short =
                predicate.replace("[P = 1]", "[1]").replace("[P = $j]", "[$j]").replace("[P = last()]", "[last()]");
            assert_eq!(text(&short.replace('P', "position()")), expected, "{base}{short}");
            for (form, expected) in [("exists", !expected.is_empty()), ("empty", expected.is_empty())] {
                let source = format!("{variables} return {form}({base}{fast})");
                assert_eq!(eval(&doc, &source).unwrap(), expected.to_string(), "{source}");
            }
            let first =
                |predicate: &str| eval(&doc, &format!("{variables} return string(({base}{predicate})[1])")).unwrap();
            assert_eq!(first(&fast), first(&predicate.replace('P', "(position() + 0)")), "({base}{fast})[1]");
        }
    }
}

/// Values of predicates that are no numbers decide for all items, and their errors count if there is an item.
#[test]
fn predicates_with_the_same_value_for_all() {
    let values = "let $m := map { 't': true(), 'f': false(), 's': 'x', 'e': (), 'n': 2, 'd': xs:date('2020-01-01') }";
    for (key, selected) in [("t", "all"), ("f", "0"), ("s", "all"), ("e", "0"), ("n", "1"), ("none", "0")] {
        for predicate in ["$m?KEY", "$m('KEY')", "data($m?KEY)", "if ($m?t) then $m?KEY else 1", "($m?KEY, ())[1]"] {
            let predicate = predicate.replace("KEY", key);
            for (base, all) in [("(//book)", "3"), ("('a', 'b', 'c')", "3"), ("(1 to 4)", "4"), ("//book", "3")] {
                let count = if selected == "all" { all } else { selected };
                check(&format!("{values} return count({base}[{predicate}])"), count);
            }
        }
    }
    for (predicate, code) in [
        ("$m?d", "FORG0006"),
        ("$m?none + error()", "FOER0000"),
        ("error()", "FOER0000"),
        ("position() = error()", "FOER0000"),
        ("position() = $m?s", "XPTY0004"),
        ("position() = $m?d", "XPTY0004"),
        ("position() = xs:untypedAtomic('x')", "FORG0001"),
        ("position() = 1 to error()", "FOER0000"),
        ("position() = 1 to $m?s", "XPTY0004"),
        ("position() > 0 and position() = error()", "FOER0000"),
        ("position() = error() and position() > 0", "FOER0000"),
    ] {
        for base in ["(//book)", "('a', 'b')", "(1 to 4)", "//book", "//book[@id]"] {
            check_error(&format!("{values} return count({base}[{predicate}])"), code);
        }
        for base in ["()", "//nothing", "//book[@id = 'none']", "(2 to 1)", "('a', 'b')[. = 'c']"] {
            check(&format!("{values} return count({base}[{predicate}])"), "0");
        }
    }
    // What is behind the last place is not looked at. WebAssembly has 32 bits, too few for longer ranges.
    check("(1 to 2000000000)[. mod 7 = 0][position() = 2 to 3]", "14 21");
    check("(1 to 2000000000)[position() != 1][2]", "3");
    check("count((1, error())[position() = 1 to 1])", "1");
    check("let $i := 1999999998 return exists((1 to 2000000000)[position() > $i])", "true");
    check("let $i := 1999999998 return (1 to 2000000000)[position() > $i]", "1999999999 2000000000");
    check("let $i := 1999999999 return (1 to 2000000000)[position() = ($i, 5, $i + 7)]", "5 1999999999");
    check("let $i := 1999999999 return exists((7 to 2000000000)[position() = ($i, $i + 1)])", "false");
    check("let $i := 9 return (7 to 2000000000)[position() = (3, $i, 0, -1, 2.5)][2]", "15");
    check("let $i := 3 return (5 to 9)[position() = ($i, 9)]", "7");
    check_error("let $m := map {} return (1 to 2000000000)[error()]", "FOER0000");
    check_error("let $i := 0 return (1 to 2000000000)[1 idiv $i]", "FOAR0001");
}

/// Values that depend only on a parent or an ancestor are kept for all nodes that share it. Written with an empty
/// sequence beside the path, they are not.
#[test]
fn values_of_shared_ancestors() {
    let nested = |depth: usize| {
        let mut text = String::new();
        for i in 0..depth {
            text += &format!("<s n='{i}'>{}", (0..12).map(|k| format!("<p n='{k}'>{}</p>", i * k)).collect::<String>());
        }
        text + &"</s>".repeat(depth) + "<t><s n='9'><p n='5'>7</p></s><p n='1'/></t>"
    };
    let doc = Document::parse(&format!("<r n='100'>{}{}</r>", nested(4), nested(2))).unwrap();
    for start in [
        "..",
        "../..",
        "../../..",
        "ancestor::s",
        "ancestor::s[1]",
        "ancestor::s[2]",
        "ancestor::s[last()]",
        "ancestor::*[2]",
        "ancestor::r",
        "ancestor-or-self::s",
        "ancestor-or-self::*[1]",
        "ancestor-or-self::node()[3]",
        "ancestor::t",
        "ancestor::none",
        "ancestor::s[@n = 1]",
        "ancestor::s[0]",
        "ancestor::s[1.5]",
        "ancestor::node()",
    ] {
        for path in ["//p", "/p/@n", "/*/@n", "/p[@n > 3]", "/p[2]", "/..//p", "/p/..", "/s/p/(@n * 2)", "/@n", ""] {
            for call in [
                "count(X)",
                "sum(X ! number())",
                "max(X ! number())",
                "string-join(distinct-values(X ! string()), '-')",
                "string((X)[last()])",
            ] {
                let of = |x: &str| {
                    let body = call.replace('X', x);
                    eval(&doc, &format!("string-join(//node()/string({body}), '|')"))
                        .unwrap_or_else(|e| panic!("{body}: {e}"))
                };
                let path = format!("{start}{path}");
                // Attributes and the document have ancestors, or none, as well.
                assert_eq!(of(&path), of(&format!("({path}, ())")), "{call} {path}");
            }
        }
    }
    let same = "string-join((/, //@*, //p) ! string(sum(ancestor::s[1]//p/number())), '|')";
    assert_eq!(
        eval(&doc, same).unwrap(),
        eval(&doc, &same.replace("ancestor::s[1]//p", "(ancestor::s[1]//p, ())")).unwrap()
    );
}
