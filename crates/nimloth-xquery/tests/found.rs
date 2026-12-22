//! What once went wrong.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::{Duration, Instant};

use common::{fails, gives, refused, run, run_with};
use nimloth_xquery::Query;

#[test]
fn types_of_results_at_the_end_of_functions_without_one() {
    let g = |ty: &str, call: &str| {
        format!("declare function local:f($x) {{ local:g($x) }}; declare function local:g($x) as {ty} {{ $x }}; {call}")
    };
    fails(&g("xs:integer", "local:f('a')"), "XPTY0004");
    fails(&g("empty-sequence()", "local:f((1, 2, 3))"), "XPTY0004");
    gives(&g("xs:integer", "local:f(<a>5</a>) instance of xs:integer"), "true");
    gives(&g("xs:double", "local:f(7) instance of xs:double"), "true");
    // Calls of functions with the same type, and of those without, still take no stack.
    gives(
        "declare function local:f($n as xs:integer) { if ($n = 0) then 'end' else local:g($n - 1) };
         declare function local:g($n) { local:f($n) }; local:f(100000)",
        "end",
    );
    gives(
        "declare function local:f($n) as xs:string { if ($n = 0) then <a>end</a> else local:f($n - 1) }; local:f(100000)",
        "end",
    );
}

#[test]
fn references_keep_their_static_context() {
    let with = |body: &str| {
        let library = "module namespace l = 'urn:l'; declare base-uri 'http://lib.example/';
            declare default collation 'http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive';
            declare function l:cmp() { compare#2 }; declare function l:part() { contains(?, 'b') };
            declare function l:apply($f, $a) { apply($f, $a) };";
        let builder = Query::builder().module("urn:l", None, library);
        run_with(
            builder,
            &format!("declare base-uri 'http://main.example/'; import module namespace l = 'urn:l'; {body}"),
        )
        .unwrap()
    };
    assert_eq!(with("l:cmp()('a', 'A'), l:part()('aBc')"), "0 true");
    assert_eq!(with("l:apply(compare#2, ['a', 'A']), l:apply(compare('a', ?), ['A'])"), "1 1");
    assert_eq!(with("l:apply(contains(?, 'b'), ['aBc'])"), "false");
    assert_eq!(with("l:apply(sort#1, [('b', 'A', 'a', 'B')])"), "A B a b");
    assert_eq!(with("l:apply(resolve-uri#1, ['x'])"), "http://main.example/x");
    assert_eq!(with("l:apply(default-collation#0, []) = default-collation()"), "true");
}

#[test]
fn functions_get_the_signature_that_is_expected() {
    let f = "declare function local:h($f as function(xs:integer) as item()*) { $f };";
    fails(&format!("{f} local:h(function($x as xs:decimal) {{ $x }})(1.5)"), "XPTY0004");
    fails(&format!("{f} local:h(function($x) {{ $x }})('a')"), "XPTY0004");
    gives(&format!("{f} local:h(function($x) {{ $x }})(<a>1</a>) instance of xs:integer"), "true");
    gives(&format!("{f} local:h(map {{ 1: 'a' }})(1), local:h(['b'])(1)"), "a b");
    // Maps and arrays are functions like others then.
    fails(&format!("{f} local:h(map {{ 1: 'a' }})('x')"), "XPTY0004");
    gives(
        &format!("{f} local:h(map {{ 1: 'a' }}) instance of map(*), local:h(['b']) instance of array(*)"),
        "false false",
    );
    gives("filter((1, 2, 3), map { 1: true(), 2: false(), 3: true() }), for-each(1, ['b'])", "1 3 b");
    // Handing it on again and again does not wrap it again and again.
    gives(
        "declare function local:r($n, $f as function(xs:integer) as item()*) { if ($n = 0) then $f(1) else local:r($n - 1, $f) };
         local:r(20000, function($x) { $x + 1 })",
        "2",
    );
}

#[test]
fn operands_of_simple_maps() {
    refused("declare namespace p = 'u'; (#p:q#) { 1 } ! 2", "XPST0003");
    refused("validate lax { <a/> } ! name()", "XPST0003");
    gives("declare namespace p = 'u'; ((#p:q#) { 1 }) ! (. + 1)", "2");
    gives("declare namespace p = 'u'; (#p:q#) { 1 ! (. + 1) } => string()", "2");
}

#[test]
fn long_character_references() {
    let zeros = "0".repeat(200);
    gives(&format!("'&#x{zeros}41;', '&#{zeros}66;'"), "A B");
    gives(&format!("<a>&#x{zeros}41;</a>"), "<a>A</a>");
    for wrong in ["'&lt'", "'& amp;'", "'&;'", "'&#;'", "'&#x;'", "'&none;'", "'&#1a;'", "'&"] {
        refused(wrong, "XPST0003");
    }
    refused(&format!("'&#x{zeros};'"), "XQST0090");
    refused("'&#99999999999999999999;'", "XQST0090");
}

#[test]
fn many_parts_in_constructors() {
    let start = Instant::now();
    let parts = "x`{1}` ]` ".repeat(60_000);
    assert_eq!(run(&format!("string-length(``[{parts}]``)")).unwrap(), (60_000 * 6).to_string());
    let prefixes: String = (0..60_000).map(|i| format!(" xmlns:p{i}='u'")).collect();
    assert_eq!(run(&format!("count(in-scope-prefixes(<a{prefixes}/>))")).unwrap(), "60001");
    refused(&format!("<a{prefixes} xmlns:p7='v'/>"), "XQST0071");
    let prefixes: String = (0..5_000).map(|i| format!(" xmlns:p{i}='u'")).collect();
    let many = format!("count(<a{prefixes}>{{for $i in 1 to 100 return <p1:b/>}}</a>/*)");
    assert_eq!(run(&many).unwrap(), "100");
    assert!(start.elapsed() < Duration::from_secs(60), "{:?}", start.elapsed());
}
