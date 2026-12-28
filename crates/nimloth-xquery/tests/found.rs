//! What once went wrong.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::{Duration, Instant};

use common::{fails, gives, refused, run, run_with};
use nimloth_functions::DecimalFormat;
use nimloth_xdm::QName;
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

/// §3.12.8: numbers of several types are compared as values of one.
#[test]
fn order_of_numbers_of_several_types() {
    for order in ["(16777217, xs:float(16777216), 16777216.5e0)", "(16777216.5e0, 16777217, xs:float(16777216))"] {
        gives(&format!("for $x in {order} order by $x return $x"), "1.6777216E7 1.67772165E7 16777217");
    }
    gives(
        "for $x in (16777217, 16777216.5, 16777216) order by $x descending return $x",
        "16777217 16777216.5 16777216",
    );
    gives("for $x in (2, (), xs:float('NaN'), 1e0) order by $x return string($x)", "NaN 1 2");
    gives("for $x in ([2], [], [1e0]) order by $x empty greatest return count($x?*)", "1 1 0");
    fails("for $x in (2, 'a') order by $x return $x", "XPTY0004");
}

#[test]
fn values_of_derived_types() {
    gives("let $n as xs:decimal := 3 return 1 to $n", "1 2 3");
    fails("let $n as xs:decimal := 3.5 return 1 to $n", "XPTY0004");
    let f = "declare function local:g($x as xs:NCName) { $x };";
    gives(&format!("{f} let $s as xs:string := xs:NCName('a') return local:g($s)"), "a");
    fails(&format!("{f} let $s as xs:string := 'a' return local:g($s)"), "XPTY0004");
}

/// `try` around a reference to a variable does not catch the errors of its declaration (§3.17), but all others, also
/// after there has been one of these that did not matter.
#[test]
fn errors_of_global_variables() {
    let bad = "declare variable $bad := 1 div 0;";
    fails(&format!("{bad} try {{ $bad }} catch * {{ 'caught' }}"), "FOAR0001");
    fails(&format!("{bad} try {{ $bad + 1 }} catch err:FOAR0001 {{ 'caught' }}"), "FOAR0001");
    fails(&format!("{bad} declare variable $g := $bad; try {{ $g }} catch * {{ 'caught' }}"), "FOAR0001");
    fails(
        &format!("{bad} declare function local:f() {{ $bad }}; try {{ local:f() }} catch * {{ 'caught' }}"),
        "FOAR0001",
    );
    fails("declare variable $g := $h; declare variable $h := $g; try { $g } catch * { 'caught' }", "XQDY0054");
    // In the declaration itself it catches them.
    gives("declare variable $g := try { 1 div 0 } catch * { 'caught' }; $g", "caught");
    gives(&format!("{bad} 'unused'"), "unused");
    gives(
        &format!(
            "{bad} let $e := (1 to 3)[. > 5] return (count($e[$bad]), try {{ xs:integer('x') }} catch * {{ 'caught' }})"
        ),
        "0 caught",
    );
    gives(
        &format!("{bad} (1 = 1 or $bad), try {{ 1 div 0 }} catch err:FOAR0001 {{ $err:description != '' }}"),
        "true true",
    );
}

/// §4.17 with `copy-namespaces no-inherit`: what an element is put into does not give its prefixes to what is below.
#[test]
fn namespaces_that_are_not_inherited() {
    let copied = |mode: &str| {
        format!(
            "declare copy-namespaces preserve, {mode}; let $r := <r xmlns:p='urn:2'><j/></r>
             return count(in-scope-prefixes(<o xmlns:p='urn:1' xmlns:q='urn:q'>{{$r}}</o>/r)[. = 'q'])"
        )
    };
    gives(&copied("inherit"), "1");
    gives(&copied("no-inherit"), "0");
}

/// The bytes of a query are read as its declaration says, and nothing else is one.
#[test]
fn encodings_of_queries() {
    let read = |bytes: &[u8]| nimloth_xquery::decode(bytes, nimloth_xdm::XmlVersion::V1_0);
    let latin = |text: &str| text.chars().map(|c| c as u8).collect::<Vec<u8>>();
    for head in [
        "xquery version '3.1' encoding 'ISO-8859-1';",
        "xquery encoding \"iso-8859-1\";",
        "(: encoding 'utf-16' (: x :) :) xquery (::) version '3.1'\n encoding 'latin1' ;",
    ] {
        let text = format!("{head} '\u{E4}'");
        assert_eq!(read(&latin(&text)).unwrap(), text);
    }
    for text in [
        "(: xquery encoding 'iso-8859-1'; :) '\u{E4}'",
        "'encoding \"iso-8859-1\"', '\u{E4}'",
        "xquery version '3.1'; '\u{E4}'",
    ] {
        assert_eq!(read(text.as_bytes()).unwrap(), text);
        assert!(
            read(&latin(text)).unwrap_err().is("FOUT1190") || read(&latin(text)).unwrap_err().is("FOUT1200"),
            "{text}"
        );
    }
    // A mark at the beginning tells more than the text.
    let marked = ["\u{FEFF}".as_bytes(), "xquery encoding 'iso-8859-1'; '\u{E4}'".as_bytes()].concat();
    assert!(read(&marked).unwrap().ends_with("'\u{E4}'"));
    assert!(read(b"xquery encoding 'no-such'; 1").unwrap_err().is("FOUT1190"));
    // The parser tells that this is not a name.
    assert_eq!(read(b"xquery encoding '1x'; 1").unwrap(), "xquery encoding '1x'; 1");
    refused("xquery encoding '1x'; 1", "XQST0087");
}

/// The last call takes no stack in the branches of `switch` and `typeswitch` either.
#[test]
fn calls_at_the_end_of_branches() {
    gives(
        "declare function local:f($n) { switch ($n) case 0 return 'end' case 1 case 2 return local:f($n - 1) default return local:f($n - 1) };
         local:f(100000)",
        "end",
    );
    gives(
        "declare function local:f($n) { typeswitch ($n) case $s as xs:string return $s
            case $i as xs:integer return local:f(if ($i = 0) then 'end' else $i - 1) default return () };
         local:f(100000), count(local:f(1.5))",
        "end 0",
    );
    // The branches still give what they gave, and errors have their place.
    gives(
        "for $x in (1, 'a', 2.5) return switch ($x) case 1 return 'one' case 'a' return 'A' default return 'other'",
        "one A other",
    );
    fails("declare function local:f($n) { switch ($n) case 1 return 1 default return 2 }; local:f((1, 2))", "XPTY0004");
    let error = run(
        "declare function local:f($n) {\n  typeswitch ($n) case xs:integer return error() default return 1 };\nlocal:f(1)",
    );
    assert_eq!(error.unwrap_err().location().map(|l| l.line), Some(2));
}

/// What cannot be computed is not tried again for every use.
#[test]
fn variables_that_fail_again_and_again() {
    let start = Instant::now();
    let slow = "declare variable $v := count(for $i in 1 to 300000 return xs:string($i)) idiv 0;
        count(for $i in 1 to 5000 return try { $v } catch * { 'e' })";
    fails(slow, "FOAR0001");
    let caught =
        "declare variable $v := try { count(for $i in 1 to 300000 return xs:string($i)) idiv 0 } catch * { 7 };
        count(for $i in 1 to 5000 return $v)";
    gives(caught, "5000");
    assert!(start.elapsed() < Duration::from_secs(20), "{:?}", start.elapsed());
}

/// §3.12.7: a key without `:=` stands for the value of its variable, which only changes after the clause.
#[test]
fn keys_of_groups_that_are_variables() {
    gives("for $x in <a>1</a>, $y in (1, 2) let $n := $x instance of element() group by $x return $n", "true true");
    gives("for $x in <a>1</a>, $y in (1, 2) let $n := name($x) group by $x return $n", "a a");
    gives(
        "for $o in <o id='7'><i/><i/></o> let $id := $o/@id for $i in $o/i let $p := $id/../name() group by $id return ($id, $p)",
        "7 o o",
    );
    // Later keys see the values as well.
    gives("for $x in <a id='7'/> group by $x, $n := $x/@id return $n", "7");
    gives("for $x in <a id='7'/> group by $k := $x/@id, $n := name($k) return $n", "id");
    gives("for $x in (1, 2, 3) group by $x := $x mod 2, $y := $x return $x || $y", "11 00");
    // After the clause it is the key.
    gives("for $x in <a>1</a> group by $x return $x instance of xs:untypedAtomic", "true");
    gives(
        "for $x in <a>1</a> group by $k := $x return $k instance of xs:untypedAtomic, count(for $x in <a>1</a> group by $k := $x return $x/self::a)",
        "true 1",
    );
    fails("for $x in <a>1</a> group by $x return $x/self::a", "XPTY0019");
    // Untyped keys stay untyped, and are equal to strings.
    gives("for $x in (<a y='7'/>, <a y='30'/>) group by $y := $x/@y where $y > 20 return $y + 1", "31");
    gives("for $x in (<a>7</a>, '7', xs:anyURI('7'), 7) let $y := $x group by $x return count($y)", "3 1");
    gives("sum(for $x in (<a>7</a>, <a>7</a>, <a>8</a>) group by $x return $x)", "15");
    gives("for $x in (<a>1</a>, <a>2</a>, <a>1</a>) group by $x order by $x return $x || count($x)", "11 21");
}

/// §3.1.5.1: what a partial application binds is converted then and there.
#[test]
fn arguments_of_partial_applications() {
    fails("function-arity(substring((1, 2), ?))", "XPTY0004");
    fails("let $f := function($a as xs:integer, $b) { $b } return function-arity($f('a', ?))", "XPTY0004");
    fails("function-arity(fold-left(?, 0, function($a) { $a }))", "XPTY0004");
    fails(
        "function-arity(map { 1: 2 }(?)) + function-arity([1](?)) + function-arity(substring(?, ?, 'x'))",
        "XPTY0004",
    );
    gives("function-arity(map { 1: 2 }(?)) + function-arity([1](?)) + function-arity(substring(?, ?, 1))", "4");
    gives("declare function local:f($x) { try { substring($x, ?) } catch * { 'bad' } }; local:f((1, 2))", "bad");
    gives("let $f := function($a as xs:integer, $b) { $a instance of xs:integer } return $f(<a>1</a>, ?)(0)", "true");
    gives(
        "substring(<a>abc</a>, ?)(2), concat('a', ?, 'c')(<b>b</b>), sort(?, (), string-length#1)(('bb', 'a'))",
        "bc abc a bb",
    );
    gives("fold-left(?, 0, function($a, $b) { $a + $b })(1 to 4), contains(?, 'b')('abc')", "10 true");
    let start = Instant::now();
    gives(
        "let $s := (1 to 50000) ! <i>{.}</i> let $f := function($s as xs:integer*, $i) { $s[$i] }($s, ?) return sum((1 to 2000) ! $f(.))",
        "2001000",
    );
    assert!(start.elapsed() < Duration::from_secs(20), "{:?}", start.elapsed());
}

/// Functions that pass on what they get, without its first item or with more, do not look at all of it each time.
#[test]
fn long_sequences_with_types() {
    let start = Instant::now();
    // Calls of functions with other types take room on the stack, of which WebAssembly has little.
    let calls = if cfg!(target_family = "wasm") { 100 } else { 60_000 };
    for (ty, items) in
        [("element()*", "(1 to 60000) ! <a/>"), ("xs:integer*", "1 to 60000"), ("item()+", "(1 to 60000) ! string()")]
    {
        gives(
            &format!(
                "declare function local:f($s as {ty}, $a as xs:integer) as xs:integer {{ if (count($s) eq 1) then $a else local:f(tail($s), $a + 1) }};
                 let $s := {items} return local:f($s, 1)"
            ),
            "60000",
        );
        gives(
            &format!(
                "declare function local:f($s as {ty}, $n as xs:integer) as {ty} {{ if ($n eq 0) then $s else local:g($s, $n - 1) }};
                 declare function local:g($s as item()*, $n as xs:integer) as item()* {{ if ($n eq 0) then $s else local:f($s, $n - 1) }};
                 let $s := {items} return count(local:f($s, {calls}))"
            ),
            "60000",
        );
    }
    fails(
        "declare function local:f($s as xs:integer*) as xs:integer { if (count($s) lt 5) then 0 else local:f((tail($s), 'a')) };
         local:f(1 to 1000)",
        "XPTY0004",
    );
    assert!(start.elapsed() < Duration::from_secs(60), "{:?}", start.elapsed());
}

/// The namespaces around an element cost nothing for every element in it.
#[test]
fn elements_with_many_namespaces_around() {
    let start = Instant::now();
    let around: String = (0..1000).map(|i| format!(" xmlns:a{i}='u{i}'")).collect();
    let inner: String = (0..1000).map(|i| format!("<a{i}:b><a1:c x='1'/></a{i}:b>")).collect();
    gives(
        &format!("let $r := <a{around}>{inner}</a> return (count($r//*), count(in-scope-prefixes($r/*[9]/*)))"),
        "2000 1001",
    );
    assert!(start.elapsed() < Duration::from_secs(20), "{:?}", start.elapsed());
    // What an element in between declares itself.
    let few: String = (0..20).map(|i| format!(" xmlns:a{i}='u{i}'")).collect();
    gives(
        &format!(
            "let $r := <r{few}><a1:b><a2:c/></a1:b><a1:b xmlns:a1='v' xmlns:n='w'><a1:c><a2:d/></a1:c></a1:b><a1:b><a2:c/></a1:b></r>
             return $r//* ! (namespace-uri(.), count(in-scope-prefixes(.)), string(namespace-uri-for-prefix('a1', .)))"
        ),
        "u1 21 u1 u2 21 u1 v 22 v v 22 v u2 22 v u1 21 u1 u2 21 u1",
    );
    gives(&format!("<r{few}><a1:b><a2:c/></a1:b></r>/*/*"), &{
        let mut numbers: Vec<String> = (0..20).map(|i: i32| i.to_string()).collect();
        numbers.sort();
        format!("<a2:c{}/>", numbers.iter().map(|i| format!(" xmlns:a{i}=\"u{i}\"")).collect::<String>())
    });
}

/// Maps grow in `fold-left` without copies of all entries.
#[test]
fn merging_a_large_map_with_small_ones() {
    let start = Instant::now();
    gives("map:size(fold-left(1 to 60000, map {}, function($m, $x) { map:merge(($m, map { $x: 1 })) }))", "60000");
    assert!(start.elapsed() < Duration::from_secs(20), "{:?}", start.elapsed());
    let merged = |duplicates: &str| {
        let query = format!(
            "let $m := map:merge((map {{ 'a': 1, 'b': 2 }}, map {{ 'b': 3, 'c': 4 }}, map {{ 'a': 5 }}), map {{ 'duplicates': '{duplicates}' }})
             return ('a', 'b', 'c') ! string-join($m(.))"
        );
        run(&query).map_err(|e| e.code().to_string())
    };
    assert_eq!(merged("use-first").as_deref(), Ok("1 2 4"));
    assert_eq!(merged("use-last").as_deref(), Ok("5 3 4"));
    assert_eq!(merged("combine").as_deref(), Ok("15 23 4"));
    assert!(merged("reject").unwrap_err().contains("FOJS0003"));
    gives(
        "map:size(map:merge(())), map:size(map:merge(map { 1: 2 })), let $m := map { 1: 2 } return (map:size(map:merge(($m, map { 3: 4 }))), map:size($m))",
        "0 1 2 1",
    );
}

/// The place is that of the declaration, in the module where it is.
#[test]
fn places_of_declarations() {
    let place = |library: &str, query: &str| {
        let builder = Query::builder().module("urn:l", Some("http://example.com/l.xqm"), library);
        run_with(builder, query).unwrap_err().to_string()
    };
    let import = "import module namespace l = 'urn:l';";
    let library = "module namespace l = 'urn:l';\n\n\ndeclare function l:v() external;";
    let message = place(library, &format!("{import} 1"));
    assert!(
        message.contains("XPST0017") && message.contains("line 4, column 1 of http://example.com/l.xqm"),
        "{message}"
    );
    let library =
        "module namespace l = 'urn:l';\ndeclare context item as xs:string external; declare variable $l:a := 1;";
    let message = place(library, &format!("{import}\n\ndeclare context item := 5; ."));
    assert!(
        message.contains("XPTY0004") && message.contains("line 2, column 1 of http://example.com/l.xqm"),
        "{message}"
    );
    let message = run("1,\n'a'\n= 1").unwrap_err().to_string();
    assert!(message.contains("xs:string and xs:integer cannot be compared") && !message.contains("Eq"), "{message}");
    let message = run("\ndeclare context item as xs:string := 5; .").unwrap_err().to_string();
    assert!(message.contains("line 2, column 1"), "{message}");
    let builder = Query::builder()
        .module(
            "urn:l",
            Some("http://example.com/a.xqm"),
            "module namespace l = 'urn:l'; declare variable $l:a := 1; declare function l:f() { 1 };",
        )
        .module(
            "urn:l",
            Some("http://example.com/b.xqm"),
            "module namespace l = 'urn:l';\ndeclare function l:f() { 2 };",
        );
    let both = "import module namespace l = 'urn:l' at 'http://example.com/a.xqm', 'http://example.com/b.xqm'; l:f()";
    let message = run_with(builder, both).unwrap_err().to_string();
    assert!(
        message.contains("XQST0034") && message.contains("line 2, column 1 of http://example.com/b.xqm"),
        "{message}"
    );
}

/// Errors that show when expressions are compiled had the line in the module, but not the module.
#[test]
fn places_of_errors_in_expressions_of_modules() {
    let import = "import module namespace l = 'urn:l';";
    for (code, body) in [
        ("XPST0008", "$nope"),
        ("XPST0017", "nope()"),
        ("XPST0017", "1 => nope()"),
        ("XPTY0004", "abs('a')"),
        ("XPTY0004", "1 + 'a'"),
        ("XPST0003", "1 +* 2"),
        ("FOAR0001", "1 idiv $l:null"),
    ] {
        for declaration in [
            format!("declare function l:f() {{\n  {body} }};"),
            format!("declare function l:f() {{ $l:v }}; declare variable $l:v :=\n  {body};"),
            format!("declare function l:f() {{ for-each(1, function($x) {{\n  {body} }}) }};"),
        ] {
            let library = format!("module namespace l = 'urn:l'; declare variable $l:null := 0;\n{declaration}");
            let builder = Query::builder().module("urn:l", Some("http://example.com/l.xqm"), &library);
            let message = run_with(builder, &format!("{import} l:f()")).unwrap_err().to_string();
            assert!(message.starts_with(&format!("[{code}]")), "{library}: {message}");
            assert!(
                message.contains("(line 3, column ") && message.contains(" of http://example.com/l.xqm)"),
                "{message}"
            );
        }
    }
    // Those of the query itself are in the file that it is from.
    let query = |base: &str| {
        let query = Query::builder().base_uri(base).compile("1,\n$nope");
        query.map(|_| ()).unwrap_err().to_string()
    };
    assert!(query("http://example.com/q.xq").ends_with("(line 2, column 1 of http://example.com/q.xq)"));
    assert!(query("http://example.com/").ends_with("(line 2, column 1)"));
}

/// Formats of the host follow the same rules as those of a prolog.
#[test]
fn decimal_formats_of_the_host() {
    let with = |change: fn(&mut DecimalFormat)| {
        let mut format = DecimalFormat::default();
        change(&mut format);
        let builder = Query::builder().decimal_format(Some(QName::local("f")), format);
        run_with(builder, "format-number(1234.5, '#.##0,0', 'f')").map_err(|e| e.code().local_name().to_owned())
    };
    let swapped = |format: &mut DecimalFormat| (format.decimal_separator, format.grouping_separator) = (',', '.');
    assert_eq!(with(swapped), Ok("1.234,5".to_owned()));
    assert_eq!(with(|format| format.decimal_separator = ','), Err("XQST0098".to_owned()));
    assert_eq!(with(|format| format.digit = '7'), Err("XQST0098".to_owned()));
    assert_eq!(with(|format| format.zero_digit = '1'), Err("XQST0098".to_owned()));
    assert_eq!(with(|format| format.zero_digit = 'x'), Err("XQST0098".to_owned()));
}

/// Elements that are validated keep their base URI, also with a relative xml:base.
#[test]
fn base_uris_of_validated_elements() {
    let head = "declare base-uri 'http://x/'; ";
    gives(
        &format!("{head}base-uri(<q xml:base='k/'/>), base-uri(validate lax {{ <q xml:base='k/'/> }})"),
        "http://x/k/ http://x/k/",
    );
    gives(&format!("{head}(validate lax {{ <q xml:base='k/'><p xml:base='l/'/></q> }})/p/base-uri()"), "http://x/k/l/");
    gives(&format!("{head}base-uri((validate lax {{ document {{ <q xml:base='k/'/> }} }})/q)"), "http://x/k/");
}

/// §3.21: an attribute xml:id has the type xs:ID after validation, whether there is a declaration of it or not.
#[test]
fn identifiers_without_a_declaration() {
    let typed =
        "return ($v/@xml:id/data() instance of xs:ID, $v/@xml:id instance of attribute(*, xs:ID), string($v/@xml:id))";
    gives(&format!("let $v := validate lax {{ <z xml:id=' k '/> }} {typed}"), "true true k");
    gives("(validate lax { document { <z><y xml:id='k'/></z> } })/id('k')/name()", "y");
    fails("validate lax { parse-xml('<z xml:id=\"1 2\"/>') }", "XQDY0027");
    fails("validate lax { document { <z xml:id='a'><y xml:id='a'/></z> } }", "XQDY0027");
    for process in ["strict", "lax", "skip"] {
        let text = format!(
            "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:element name='w'><xs:complexType>\
             <xs:anyAttribute processContents='{process}'/></xs:complexType></xs:element></xs:schema>"
        );
        let schema = nimloth_xml::parse_str(&text, &nimloth_xml::ParseOptions::default()).unwrap();
        let builder = || Query::builder().schema(&schema.root());
        let query = format!("import schema ''; let $v := validate {{ <w xml:id='k'/> }} {typed}");
        assert_eq!(run_with(builder(), &query).unwrap(), "true true k", "{process}");
        let query = "import schema ''; validate { parse-xml('<w xml:id=\"1 2\"/>') }";
        assert!(run_with(builder(), query).unwrap_err().is("XQDY0027"), "{process}");
    }
}

/// §3.21: an element with children cannot have the type xs:untypedAtomic, which is an error of types.
#[test]
fn validation_as_untyped_atomic() {
    fails("validate type xs:untypedAtomic { <a><b/></a> }", "XPTY0004");
    gives("(validate type xs:untypedAtomic { <a>1</a> }) instance of element(*, xs:untypedAtomic)", "true");
}

/// F&O §14.2.3: the URIs of namespace nodes are compared by codepoints, whatever the collation is.
#[test]
fn namespaces_and_collations() {
    let ignoring_case = "'http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive'";
    gives(&format!("deep-equal(namespace p {{ 'U' }}, namespace p {{ 'u' }}, {ignoring_case})"), "false");
    gives(&format!("deep-equal(namespace p {{ 'U' }}, namespace p {{ 'U' }}, {ignoring_case})"), "true");
    gives(&format!("deep-equal(namespace p {{ 'U' }}, namespace q {{ 'U' }}, {ignoring_case})"), "false");
    gives(&format!("deep-equal(<?p U?>, <?p u?>, {ignoring_case})"), "true");
}

/// Serialization 3.1 §5.1.4, and XDM 3.1 §3.3.1.1 for elements that are not validated.
#[test]
fn validated_text_and_elements() {
    let schema = "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:element name='p'><xs:complexType mixed='true'><xs:sequence>\
        <xs:any processContents='skip' maxOccurs='9'/></xs:sequence></xs:complexType></xs:element></xs:schema>";
    let schema = nimloth_xml::parse_str(schema, &nimloth_xml::ParseOptions::default()).unwrap();
    let run = |query: &str| {
        let query = format!("import schema ''; let $p := <p><b>1</b><b>2</b></p> return {query}");
        let query = Query::builder().schema(&schema.root()).compile(&query).unwrap();
        nimloth_xquery::Execution::new(&query).run().unwrap().serialize().unwrap()
    };
    assert_eq!(
        run("serialize(validate { $p }, map { 'indent': true() })"),
        "&lt;p&gt;&lt;b&gt;1&lt;/b&gt;&lt;b&gt;2&lt;/b&gt;&lt;/p&gt;"
    );
    assert!(run("serialize($p, map { 'indent': true() })").contains('\n'));
    assert_eq!(run("(validate { $p })/b[1] instance of element(*, xs:untyped)"), "true");
}

/// Errors in calls with an arrow are at the function, not at what comes before.
#[test]
fn places_of_calls_with_arrows() {
    for (query, column) in
        [("1 => no(2)", 6), ("(1, 2) => sum() => local:f(2)", 20), ("'a' => abs()", 1), ("1 + ('a' => abs())", 6)]
    {
        let error =
            Query::parse(query).and_then(|query| nimloth_xquery::Execution::new(&query).run().map(|_| ())).unwrap_err();
        let origin = error.location().unwrap();
        assert_eq!((origin.line, origin.column), (1, column), "{query}: {error}");
    }
}

/// What is left out of a schema is a warning.
#[test]
fn warnings_of_imported_schemas() {
    let schema = "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:simpleType name='t'><xs:restriction base='xs:int'>\
        <m:odd xmlns:m='urn:m'/></xs:restriction></xs:simpleType></xs:schema>";
    let schema = nimloth_xml::parse_str(schema, &nimloth_xml::ParseOptions::default()).unwrap();
    let compile = |query: &str| {
        let module = "module namespace m = 'urn:m'; import schema ''; import schema 'http://www.w3.org/2005/xpath-functions'; \
            declare function m:f() { 1 };";
        Query::builder().schema(&schema.root()).module("urn:m", None, module).compile(query)
    };
    // Once, although the module has another schema.
    let query = compile("import schema ''; import module namespace m = 'urn:m'; m:f()").unwrap();
    assert!(
        query.warnings().len() == 1 && query.warnings()[0].contains("the type t is not in the schema"),
        "{:?}",
        query.warnings()
    );
    assert!(compile("1").unwrap().warnings().is_empty());
    assert!(compile("import schema ''; 1 instance of t").unwrap_err().is("XPST0051"));
}

/// Elements in the content of a constructor are made where they belong, and not copied there. The
/// result is that of copies.
#[test]
fn content_that_is_made_in_place() {
    for (content, expected) in [
        ("for $i in 1 to 2 return <a n='{$i}'>{$i}</a>", "<a n=\"1\">1</a><a n=\"2\">2</a>"),
        ("for $i in (2, 1) let $k := $i + 1 order by $i return (<a>{$k}</a>, $i)", "<a>2</a>1<a>3</a>2"),
        ("for $i in 1 to 4 group by $g := $i mod 2 order by $g return <a>{$i}</a>", "<a>2 4</a><a>1 3</a>"),
        ("(1, 2) ! (., if (. = 1) then <a/> else ('x', .))", "1<a/>2 x 2"),
        ("1, 2, <a/>, 3, 4", "1 2<a/>3 4"),
        ("let $a := <a/> return ($a, <b>{$a}</b>, $a)", "<a/><b><a/></b><a/>"),
        ("switch (1) case 1 return <a/> default return <b/>", "<a/>"),
        ("typeswitch (1) case xs:string return <a/> default $v return <b>{$v}</b>", "<b>1</b>"),
        ("(attribute x { 1 }, <a/>)", " x=1"),
        ("for $i in 1 to 2 return (text { '' }, <a/>, 'x')", "<a/>x<a/>x"),
        ("for $i in () return <a/>", ""),
        ("try { <a/>, error() } catch * { <c/> }", "<c/>"),
    ] {
        let expected = match expected.strip_prefix(" x=1") {
            Some(_) => "<r x=\"1\"><a/></r>".to_owned(),
            None if expected.is_empty() => "<r/>".to_owned(),
            None => format!("<r>{expected}</r>"),
        };
        gives(&format!("<r>{{{content}}}</r>"), &expected);
        gives(&format!("let $c := ({content}) return <r>{{$c}}</r>"), &expected);
        gives(&format!("element r {{ {content} }}"), &expected);
        gives(&format!("document {{ <r>{{{content}}}</r> }}"), &expected);
    }
    for (content, code) in [
        ("for $i in 1 to 2 return (<a/>, attribute x { $i })", "XQTY0024"),
        ("(attribute x { 1 }, for $i in 1 return attribute x { 2 }, <a/>)", "XQDY0025"),
        ("for $i in 1 to 2 return (<a/>, abs#1)", "XQTY0105"),
        ("for $i in (1, 0) return <a>{1 idiv $i}</a>", "FOAR0001"),
    ] {
        fails(&format!("<r>{{{content}}}</r>"), code);
    }
    // Each of them has the parent that it is in, and one identity.
    gives(
        "let $r := <r>{for $i in 1 to 3 return <a/>}</r> return (count($r/a/..), count($r/a), $r/a[2] is ($r//a)[2])",
        "1 3 true",
    );
    let shown = "<r xmlns:q='urn:q'>{namespace z { 'urn:z' }, for $i in 1 return <a xmlns:u='urn:u'/>}</r>/a ! sort(in-scope-prefixes(.))";
    gives(shown, "q u xml z");
    gives(&format!("declare copy-namespaces preserve, no-inherit; {shown}"), "q u xml");
    gives(&format!("declare copy-namespaces no-preserve, no-inherit; {shown}"), "xml");
}

/// What a copied element has from the element around it (§3.9.1.3), whether it is made there or copied.
#[test]
fn namespaces_of_copied_elements() {
    let both = |prolog: &str, outer: [&str; 2], content: &str, show: &str, expected: &str| {
        let [start, end] = outer;
        for query in [
            format!("{prolog} let $r := {start}{{for $i in 1 return {content}}}{end} return {show}"),
            format!("{prolog} let $c := {content} let $r := {start}{{$c}}{end} return {show}"),
        ] {
            gives(&query, expected);
        }
    };
    let p = "declare namespace p = 'urn:p';";
    let e = ["element { QName('urn:e', 'e') } ", ""];
    // That there is no default namespace is like a namespace.
    let kept = "<e xmlns=\"urn:e\"><p:a xmlns=\"\" xmlns:p=\"urn:p\"/></e>";
    both(p, e, "<p:a xmlns=''/>", "$r", kept);
    both(p, e, "<p:a/>", "$r", kept);
    both(
        p,
        e,
        "<p:a><c/></p:a>",
        "string-join($r/descendant-or-self::* ! string(namespace-uri-for-prefix('', .)), '|')",
        "urn:e||",
    );
    both(p, e, "<a/>", "$r", "<e xmlns=\"urn:e\"><a xmlns=\"\"/></e>");
    // Without `preserve`, only what names use is kept.
    let no_preserve = format!("declare copy-namespaces no-preserve, inherit; {p}");
    both(&no_preserve, e, "<p:a/>", "$r", "<e xmlns=\"urn:e\"><p:a xmlns:p=\"urn:p\"/></e>");
    // In a constructor with a declaration, it is that of the constructors in it.
    let within = "declare namespace p = 'urn:p'; <e xmlns='urn:e'>{for $i in 1 return <p:a/>}</e>";
    gives(within, "<e xmlns=\"urn:e\"><p:a xmlns:p=\"urn:p\"/></e>");
    // That of the prolog is not one of an element with a prefix.
    let prolog = format!("{p} declare default element namespace 'urn:e';");
    let nested = "sort(in-scope-prefixes($r/b/p:b))";
    both(&prolog, ["<c>", "</c>"], "<b><p:b/></b>", nested, "p xml");
    both(&prolog, ["<c>", "</c>"], "<b>{<p:b/>}</b>", nested, "p xml");
    // An element in between does not hide the prefix of the constructed one.
    let prefixes = "sort(in-scope-prefixes($r//c))";
    both(p, ["<p:b>", "</p:b>"], "<p:a><c/></p:a>", prefixes, "p xml");
    both(p, ["<b>", "</b>"], "<p:a><c/></p:a>", prefixes, "xml");
    let other = ["element { QName('urn:q', 'p:b') } ", ""];
    both(p, other, "<p:a><c/></p:a>", "namespace-uri-for-prefix('p', $r//c)", "urn:q");
    both(
        &format!("declare copy-namespaces preserve, no-inherit; {p}"),
        ["<p:b>", "</p:b>"],
        "<p:a><c/></p:a>",
        prefixes,
        "xml",
    );
}

/// An untyped value that is compared with a URI becomes one, which has no white space around it (XPath 3.1 §3.7.2 d).
#[test]
fn untyped_values_and_uris() {
    gives("xs:untypedAtomic(' a  b ') = xs:anyURI('a b')", "true");
    gives("xs:anyURI('a') = <a> a&#10;</a>", "true");
    gives("xs:untypedAtomic(' a') < xs:anyURI('a')", "false");
    // Not with a string, and not in a value comparison, for which the untyped value is a string.
    gives("xs:untypedAtomic(' a ') = 'a', xs:untypedAtomic(' a ') eq xs:anyURI('a')", "false false");
    let data = "let $d := <r>{ for $i in 1 to 40 return <x u=' u{$i} ' v='u{$i}'/> }</r>, $us := (1 to 40) ! xs:anyURI('u' || .) return ";
    for (query, expected) in [
        ("for $i in (3, 9, 27, 41) return count($d/x[@u = xs:anyURI('u' || $i)])", "1 1 1 0"),
        ("for $i in (3, 9, 27, 41) return count($d/x[@v = xs:anyURI('u' || $i)])", "1 1 1 0"),
        ("for $i in (3, 9, 27, 41) return count($d/x[@u = 'u' || $i])", "0 0 0 0"),
        ("for $x in $d/x[position() < 5] return count($us[. = $x/@u])", "1 1 1 1"),
        ("for $x in $d/x[position() < 5] return count(for $u in $us where $u = $x/@u return $u)", "1 1 1 1"),
        ("count($d/x[@u = $us]), count($d/x[@v = $us]), count($d/x[@u = $us ! string()])", "40 40 0"),
        ("let $all := $d/x/@u return (count($us[. = $all]), count($us[string() = $all]))", "40 0"),
        ("count($d/x[@u = ($us, 'x')]), count($d/x[@v < xs:anyURI('u2')])", "40 11"),
    ] {
        gives(&format!("{data} ({query})"), expected);
    }
}

/// A constructor directly in the content of another makes no copy, so that `no-preserve` and `no-inherit` do not
/// concern it (XQuery 3.1 §3.9.1.3 1.d).
#[test]
fn nested_constructors_are_not_copied() {
    let query = |mode: &str, query: &str| run(&format!("declare copy-namespaces {mode}; {query}")).unwrap();
    for mode in ["preserve, inherit", "no-preserve, inherit", "preserve, no-inherit", "no-preserve, no-inherit"] {
        let nested = "<a><b xmlns:x='urn:x'/></a>";
        assert_eq!(query(mode, nested), "<a><b xmlns:x=\"urn:x\"/></a>", "{mode}");
        let prefixes = "sort(<a xmlns:x='urn:x'><b><c xmlns:y='urn:y'/></b></a>/b/c/in-scope-prefixes(.))";
        assert_eq!(query(mode, prefixes), "x xml y", "{mode}");
    }
    // What an enclosed expression has is copied.
    let enclosed = "<a>{<b xmlns:x='urn:x'/>}</a>";
    assert_eq!(query("no-preserve, inherit", enclosed), "<a><b/></a>");
    assert_eq!(query("preserve, inherit", enclosed), "<a><b xmlns:x=\"urn:x\"/></a>");
    let within = "sort(<a xmlns:x='urn:x'><b>{<c xmlns:y='urn:y'/>}</b></a>/b/c/in-scope-prefixes(.))";
    assert_eq!(query("no-preserve, no-inherit", within), "xml");
    assert_eq!(query("no-preserve, inherit", within), "x xml");
}
