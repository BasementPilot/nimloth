//! Milestone 5: function items, closures, maps, arrays and lookups.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::{assert_error, assert_eval, eval_typed};

#[test]
fn inline_functions_and_closures() {
    assert_eval("function($x) { $x * 2 }(21)", "42");
    assert_eval("let $f := function($a, $b) { $a + $b } return $f(1, 2)", "3");
    assert_eval("let $n := 10 return function($x) { $x + $n }(5)", "15");
    assert_eval("let $add := function($n) { function($x) { $x + $n } } return $add(3)(4)", "7");
    assert_eval("for $i in 1 to 3 return (function() { $i * 10 })()", "10 20 30");
    assert_eval("let $f := function() {} return count($f())", "0");
    // Closures capture values, not variables.
    assert_eval("let $x := 1, $f := function() { $x }, $x := 2 return $f()", "1");
    // Recursion through an explicit self parameter.
    assert_eval(
        "let $fact := function($f, $n) { if ($n le 1) then 1 else $n * $f($f, $n - 1) } return $fact($fact, 20)",
        "2432902008176640000",
    );
    assert_eval("function($x as xs:integer) as xs:integer { $x }(xs:untypedAtomic('5'))", "5");
    assert_error("function($x as xs:integer) { $x }('a')", "XPTY0004");
    assert_error("function() as xs:integer { 'a' }()", "XPTY0004");
    assert_error("function() { . }()", "XPDY0002");
    assert_error("function($a, $a) { 1 }", "XQST0039");
}

#[test]
fn named_function_references() {
    assert_eval("abs#1(-3)", "3");
    assert_eval("fn:concat#3('a', 'b', 'c')", "abc");
    assert_eval("xs:integer#1('42') + 1", "43");
    assert_eval("function-name(abs#1)", "fn:abs");
    assert_eval("function-arity(substring#3)", "3");
    assert_eval("empty(function-name(function() {}))", "true");
    assert_eval("(1, 2, 3) ! position#0()", "1 2 3");
    assert_eval("let $p := (10, 20) ! last#0 return $p[1]()", "2");
    assert_error("abs#2", "XPST0017");
    assert_error("no-such#1", "XPST0017");
    assert_error("attribute#0", "XPST0003");
    assert_error("xs:integer#2", "XPST0017");
}

#[test]
fn dynamic_calls_and_partial_application() {
    assert_eval("let $f := substring(?, 2) return $f('hello')", "ello");
    assert_eval("let $f := substring('hello', ?, ?) return $f(2, 3)", "ell");
    assert_eval("let $add := function($a, $b) { $a + $b }, $inc := $add(1, ?) return $inc(41)", "42");
    assert_eval("function-arity(concat(?, 'x', ?))", "2");
    assert_eval("(1, 2, 3) ! string(?)(.)", "1 2 3");
    assert_eval("'abc' => upper-case#1()".replace("upper-case#1()", "(upper-case#1)()").as_str(), "ABC");
    assert_eval("let $f := upper-case#1 return 'abc' => $f()", "ABC");
    assert_error("abs#1(1, 2)", "XPTY0004");
    assert_error("1(2)", "XPTY0004");
    assert_error("(abs#1, abs#1)(1)", "XPTY0004");
    assert_error("abs(?, ?)", "XPST0017");
}

#[test]
fn maps() {
    assert_eval("map { 'a': 1, 'b': 2 }?b", "2");
    assert_eval("map { 'name': 'Nimloth', 'version': 1 }?name", "Nimloth");
    assert_eval("map { 1: 'one' }(1)", "one");
    assert_eval("map { 1: 'one' }(1.0)", "one");
    assert_eval("map { 1: 'one' }('1')", "");
    assert_eval("count(map { 'a': (1, 2), 'b': () }?*)", "2");
    assert_eval("map:size(map { 'a': 1, 'b': 2 })", "2");
    assert_eval("sort(map:keys(map { 'b': 1, 'a': 2 }))", "a b");
    assert_eval("map:contains(map { 'a': () }, 'a')", "true");
    assert_eval("map:get(map:put(map { 'a': 1 }, 'a', 9), 'a')", "9");
    assert_eval("map:size(map:remove(map { 'a': 1, 'b': 2 }, ('a', 'x')))", "1");
    assert_eval("map:merge((map { 'a': 1 }, map { 'a': 2, 'b': 3 }))?a", "1");
    assert_eval("map:merge((map { 'a': 1 }, map { 'a': 2 }), map { 'duplicates': 'use-last' })?a", "2");
    assert_eval("map:merge((map { 'a': 1 }, map { 'a': 2 }), map { 'duplicates': 'combine' })?a", "1 2");
    assert_error("map:merge((map { 'a': 1 }, map { 'a': 2 }), map { 'duplicates': 'reject' })", "FOJS0003");
    assert_error("map:merge((), map { 'duplicates': 'bogus' })", "FOJS0005");
    assert_eval("map:entry('k', 'v')?k", "v");
    assert_eval("map:find([map { 'a': 1 }, map { 'b': map { 'a': 2 } }], 'a')?*", "1 2");
    assert_eval("sort(map:for-each(map { 'a': 1, 'b': 2 }, function($k, $v) { $k || $v }))", "a1 b2");
    assert_error("map { 'a': 1, 'a': 2 }", "XQDY0137");
    assert_error("map { (1, 2): 'x' }", "XPTY0004");
    assert_eval("map { xs:double('1.1'): 1 }?(xs:decimal('1.1'))", "");
    assert_eval("map { 0e0 div 0e0: 'nan' }(xs:float('NaN'))", "nan");
}

#[test]
fn arrays() {
    assert_eval("[1, (2, 3), ()]?2", "2 3");
    assert_eval("array:size([1, (2, 3), ()])", "3");
    assert_eval("array:size(array { 1, (2, 3), () })", "3");
    assert_eval("[1, 2, 3](2)", "2");
    assert_eval("[1, 2, 3]?*", "1 2 3");
    assert_eval("[[1, 2], [3]]?*?*", "1 2 3");
    assert_error("[1, 2]?3", "FOAY0001");
    assert_error("[1, 2](0)", "FOAY0001");
    assert_error("[1, 2]?a", "XPTY0004");
    assert_eval("array:get(array:put([1, 2], 1, 'x'), 1)", "x");
    assert_eval("array:append([1], 2)?*", "1 2");
    assert_eval("array:subarray([1, 2, 3, 4], 2, 2)?*", "2 3");
    assert_error("array:subarray([1, 2], 2, -1)", "FOAY0002");
    assert_eval("array:remove([1, 2, 3], 2)?*", "1 3");
    assert_eval("array:insert-before([1, 3], 2, 2)?*", "1 2 3");
    assert_eval("array:head([4, 5])", "4");
    assert_eval("array:tail([4, 5])?*", "5");
    assert_error("array:head([])", "FOAY0001");
    assert_eval("array:reverse([1, 2])?*", "2 1");
    assert_eval("array:join(([1], [2, 3]))?*", "1 2 3");
    assert_eval("array:flatten(([1, [2, [3]]], 4))", "1 2 3 4");
    assert_eval("array:for-each([1, 2], function($m) { $m * 10 })?*", "10 20");
    assert_eval("array:filter([1, 2, 3], function($m) { $m gt 1 })?*", "2 3");
    assert_eval("array:fold-left([1, 2, 3], 0, function($a, $m) { $a + $m })", "6");
    assert_eval("array:fold-right([1, 2, 3], (), function($m, $a) { ($a, $m) })", "3 2 1");
    assert_eval("array:for-each-pair([1, 2], [10, 20], function($a, $b) { $a + $b })?*", "11 22");
    assert_eval("array:sort([3, 1, 2])?*", "1 2 3");
    assert_eval("data([1, [2, 3]])", "1 2 3");
    assert_eval("[1, 2] = 2", "true");
}

#[test]
fn higher_order_functions() {
    assert_eval("for-each(1 to 3, function($x) { $x * $x })", "1 4 9");
    assert_eval("filter(1 to 10, function($x) { $x mod 3 = 0 })", "3 6 9");
    assert_eval("fold-left(1 to 5, 0, function($a, $b) { $a + $b })", "15");
    assert_eval("fold-right(1 to 3, (), function($x, $a) { ($a, $x) })", "3 2 1");
    assert_eval("for-each-pair((1, 2), (3, 4), function($a, $b) { $a * $b })", "3 8");
    assert_eval("sort((3, 1, 2))", "1 2 3");
    assert_eval(
        "sort(('b', 'A', 'a'), 'http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive')",
        "A a b",
    );
    assert_eval("sort((1, -3, 2), (), function($x) { abs($x) })", "1 2 -3");
    assert_eval("sort((xs:double('NaN'), 1, 0))", "NaN 0 1");
    assert_error("sort((1, 'a'))", "XPTY0004");
    assert_eval("apply(concat#3, ['a', 'b', 'c'])", "abc");
    assert_error("apply(concat#3, ['a', 'b'])", "FOAP0001");
    assert_eval("function-lookup(xs:QName('fn:abs'), 1)(-5)", "5");
    assert_eval("empty(function-lookup(xs:QName('fn:abs'), 9))", "true");
    assert_eval("function-lookup(xs:QName('xs:integer'), 1)('7') + 1", "8");
    // Function coercion: an untyped inline function is accepted where a
    // typed function is expected and its result is checked when called.
    assert_eval("filter((1, 2), function($x) { $x = 2 })", "2");
    assert_error("filter((1, 2), function($x) { 'yes' })", "XPTY0004");
    assert_error("for-each((1, 2), function($a, $b) { 1 })", "XPTY0004");
}

#[test]
fn function_types() {
    assert_eval("abs#1 instance of function(*)", "true");
    assert_eval("map {} instance of function(*)", "true");
    assert_eval("[] instance of function(*)", "true");
    assert_eval("abs#1 instance of function(xs:numeric?) as xs:numeric?", "true");
    assert_eval("abs#1 instance of function(xs:integer) as xs:numeric?", "true");
    assert_eval("abs#1 instance of function(item()) as item()", "false");
    assert_eval("map { 'a': 1 } instance of map(xs:string, xs:integer)", "true");
    assert_eval("map { 'a': 'x' } instance of map(xs:string, xs:integer)", "false");
    assert_eval("map { 'a': 1 } instance of map(*)", "true");
    assert_eval("[1, 2] instance of array(xs:integer)", "true");
    assert_eval("[1, 'a'] instance of array(xs:integer)", "false");
    assert_eval("[1] instance of function(xs:integer) as item()*", "true");
    assert_eval("map { 'a': 1 } instance of function(xs:anyAtomicType) as item()*", "true");
    assert_eval("1 instance of function(*)", "false");
    assert_eq!(
        eval_typed("(map {}, [], abs#1) ! (. instance of map(*), . instance of array(*))").unwrap(),
        "boolean:true boolean:false boolean:false boolean:true boolean:false boolean:false"
    );
}

#[test]
fn function_items_have_no_string_value() {
    assert_error("string(abs#1)", "FOTY0014");
    assert_error("string(map {})", "FOTY0014");
    assert_error("data(abs#1)", "FOTY0013");
    assert_error("data(map {})", "FOTY0013");
    assert_error("abs#1 = 1", "FOTY0013");
    assert_error("boolean(abs#1)", "FORG0006");
    assert_error("deep-equal(abs#1, abs#1)", "FOTY0015");
    assert_eval("deep-equal(map { 'a': [1, 2] }, map { 'a': [1, 2] })", "true");
    assert_eval("deep-equal([1, [2]], [1, [3]])", "false");
    assert_eval("count((abs#1, map {}, []))", "3");
}

#[test]
fn unary_lookup_and_lookups_in_paths() {
    assert_eval("(map { 'a': 1 }, map { 'a': 2 }) ! ?a", "1 2");
    assert_eval("[map { 'x': 'y' }]?1?x", "y");
    assert_eval("map { 'k': 'v' }?('k', 'missing')", "v");
    assert_error("1?a", "XPTY0004");
    assert_error("?a", "XPDY0002");
}

#[test]
fn context_dependent_references_are_not_frozen_at_compile_time() {
    // adjust-date-to-timezone#1 reads the implicit timezone; with constant
    // arguments the call would be constant-folded if the reference were a
    // compile-time constant.
    let expr = nimloth_xpath::compile(
        "for-each(xs:date('2000-01-01'), adjust-date-to-timezone#1)",
        &nimloth_xpath::StaticContext::default(),
    )
    .unwrap();
    let mut ctx = nimloth_xpath::DynamicContext::new();
    ctx.set_implicit_timezone(-300).unwrap();
    assert_eq!(expr.evaluate(&ctx).unwrap().first().unwrap().string_value().unwrap(), "2000-01-01-05:00");
    let fixed =
        nimloth_xdm::atomic::DateTime::parse("2031-07-04T00:00:00Z", nimloth_xdm::AtomicType::DateTime).unwrap();
    ctx.set_current_date_time(Some(fixed));
    let clock =
        nimloth_xpath::compile("let $f := current-date#0 return $f()", &nimloth_xpath::StaticContext::default())
            .unwrap();
    assert_eq!(clock.evaluate(&ctx).unwrap().first().unwrap().string_value().unwrap(), "2031-07-04Z");
}
