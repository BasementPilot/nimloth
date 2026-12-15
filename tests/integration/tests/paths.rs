//! Path expressions and axes over a real document (milestone 2).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use pegnix_integration_tests::{eval, fixture};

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
    check_error("//book/namespace::*", "XPST0010");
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
fn base_and_document_uris() {
    let doc = fixture("books.xml");
    let uri = eval(&doc, "document-uri(/)").unwrap();
    assert!(uri.starts_with("file:///") && uri.ends_with("/tests/fixtures/books.xml"), "{uri}");
    assert_eq!(eval(&doc, "base-uri((//book)[1]) = document-uri(/)").unwrap(), "true");

    let options =
        pegnix::ParseOptions { document_uri: Some("http://example.org/a/doc.xml".into()), ..Default::default() };
    let doc = pegnix::Document::parse_with(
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
