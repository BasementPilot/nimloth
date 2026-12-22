//! Core expression language tests (milestone 3 scope).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::{assert_error, assert_eval, eval_typed};

#[test]
fn arithmetic_and_unary() {
    assert_eval("-3 + 1", "-2");
    assert_eval("- - 3", "3");
    assert_eval("-(1, 2)[2]", "-2");
    assert_eval("7 idiv -2", "-3");
    assert_eval("-7 mod 2", "-1");
    assert_eval("1.5 * 2", "3");
    assert_eval("0.1 + 0.2", "0.3");
    assert_eval("0.1e0 + 0.2e0", "0.30000000000000004");
    assert_eval("1 div 0e0", "INF");
    assert_eval("-1 div 0e0", "-INF");
    assert_eval("0e0 div 0e0", "NaN");
    assert_eval("() + 1", "");
    assert_error("(1, 2) + 1", "XPTY0004");
    assert_error("'a' + 1", "XPTY0004");
    assert_error("1e0 idiv 0", "FOAR0001");
}

#[test]
fn unary_plus_on_string_is_a_type_error() {
    assert_error("+'1'", "XPTY0004");
}

#[test]
fn comparisons() {
    assert_eval("1 = (1, 2)", "true");
    assert_eval("(1, 2) = (3, 4)", "false");
    assert_eval("(1, 2) != (1, 2)", "true");
    assert_eval("() = ()", "false");
    assert_eval("1 lt 2", "true");
    assert_eval("'a' lt 'b'", "true");
    assert_eval("() eq 1", "");
    assert_eval("1 eq 1.0", "true");
    assert_eval("1 eq 1e0", "true");
    assert_eval("0e0 div 0e0 = 0e0 div 0e0", "false");
    assert_error("1 eq 'a'", "XPTY0004");
    assert_error("(1, 2) eq 1", "XPTY0004");
    assert_error("1 = 'a'", "XPTY0004");
}

#[test]
fn logic() {
    assert_eval("true() and false()", "false");
    assert_eval("true() or false()", "true");
    assert_eval("not(())", "true");
    assert_eval("boolean('')", "false");
    assert_eval("boolean('0')", "true");
    assert_eval("boolean(0.0)", "false");
    assert_error("boolean((1, 2))", "FORG0006");
    assert_error("if ((1, 2)) then 1 else 2", "FORG0006");
}

#[test]
fn sequences_and_ranges() {
    assert_eval("(1, (2, 3), ())", "1 2 3");
    assert_eval("5 to 1", "");
    assert_eval("count(1 to 1000)", "1000");
    assert_eval("(1 to 10)[. mod 2 = 0]", "2 4 6 8 10");
    assert_eval("(1 to 10)[3]", "3");
    assert_eval("(1 to 10)[last()]", "10");
    assert_eval("(1 to 10)[position() > 8]", "9 10");
    assert_eval("(5, 6, 7)[2.5]", "");
    // More items than fit into 32 bits, or than doubles can count.
    assert_eval("(1 to 5000000000)[5000000000]", "5000000000");
    assert_eval("(1 to 5000000000)[6000000000]", "");
    assert_eval("(1 to 10000000000000000)[9000000000000000]", "9000000000000000");
    assert_eval("(1 to 9007199254740993)[9007199254740993]", "9007199254740993");
    assert_eval("subsequence(1 to 5000000000, 4999999999)", "4999999999 5000000000");
    assert_eval("(1 to 5)[-1], (1 to 5)[0], (1 to 5)[4294967297]", "");
    assert_error("1 to 'a'", "XPTY0004");
    assert_error("1 to 1.5", "XPTY0004");
}

#[test]
fn flwor_and_quantifiers() {
    assert_eval("for $x in 1 to 3 return $x * $x", "1 4 9");
    assert_eval("for $x in 1 to 2, $y in 1 to 2 return $x * 10 + $y", "11 12 21 22");
    assert_eval("let $x := 2, $y := $x * 3 return $y", "6");
    assert_eval("for $x in 1 to 3 return let $y := $x return $x + $y", "2 4 6");
    assert_eval("some $x in 1 to 5 satisfies $x > 4", "true");
    assert_eval("every $x in 1 to 5 satisfies $x > 4", "false");
    assert_eval("every $x in () satisfies false()", "true");
    assert_eval("some $x in (1, 2), $y in (2, 3) satisfies $x = $y", "true");
    assert_eval("let $x := 1 return (let $x := 2 return $x) + $x", "3");
    assert_error("$x", "XPST0008");
    assert_error("for $x in 1 return $y", "XPST0008");
}

#[test]
fn simple_map_and_arrows() {
    assert_eval("(1, 2, 3) ! (. * 2)", "2 4 6");
    assert_eval("(1, 2) ! position()", "1 2");
    assert_eval("'abc' => upper-case()", "ABC");
    assert_eval("(1, 2, 3) => count()", "3");
    assert_error("'a b' => no-such-function()", "XPST0017");
}

#[test]
fn casts_and_types() {
    assert_eq!(eval_typed("'42' cast as xs:integer").unwrap(), "integer:42");
    assert_eq!(eval_typed("xs:integer('42')").unwrap(), "integer:42");
    assert_eq!(eval_typed("xs:double('1e3')").unwrap(), "double:1000");
    assert_eq!(eval_typed("xs:decimal(1.50)").unwrap(), "decimal:1.5");
    assert_eq!(eval_typed("xs:short(5)").unwrap(), "short:5");
    assert_eq!(eval_typed("() cast as xs:integer?").unwrap(), "");
    assert_eval("'x' castable as xs:integer", "false");
    assert_eval("'5' castable as xs:integer", "true");
    assert_eval("5 instance of xs:integer", "true");
    assert_eval("5 instance of xs:decimal", "true");
    assert_eval("5 instance of xs:string", "false");
    assert_eval("(1, 2) instance of xs:integer+", "true");
    assert_eval("() instance of empty-sequence()", "true");
    assert_eval("xs:byte(1) instance of xs:short", "true");
    assert_eval("1 instance of xs:numeric", "true");
    assert_eval("5 treat as xs:integer", "5");
    assert_error("'5' treat as xs:integer", "XPDY0050");
    assert_error("() cast as xs:integer", "XPTY0004");
    assert_error("'abc' cast as xs:integer", "FORG0001");
    assert_error("1 cast as xs:anyAtomicType", "XPST0080");
    assert_error("1 cast as xs:anySimpleType", "XPST0080");
    assert_error("1 cast as xs:NOTATION", "XPST0080");
    assert_error("1 cast as xs:anyType", "XQST0052");
    assert_error("1 cast as xs:untyped", "XQST0052");
    assert_error("1 cast as xs:bogus", "XQST0052");
    assert_error("xs:bogus(1)", "XPST0017");
    assert_error("xs:byte(300)", "FORG0001");
    assert_eval("xs:QName('xs:integer') eq xs:QName('xs:integer')", "true");
}

#[test]
fn constructor_names_resolve_in_xs_namespace() {
    assert_eval("Q{http://www.w3.org/2001/XMLSchema}integer('7')", "7");
}

#[test]
fn comments_and_names() {
    assert_eval("1 (: one :) + (: two (: nested :) :) 2", "3");
    assert_eval("fn:count((1, 2))", "2");
    assert_eval("Q{http://www.w3.org/2005/xpath-functions}count((1, 2))", "2");
    assert_error("undeclared:f()", "XPST0081");
    assert_error("count()", "XPST0017");
    assert_error("no-such-function(1)", "XPST0017");
}

#[test]
fn context_errors() {
    assert_error(".", "XPDY0002");
    assert_error("position()", "XPDY0002");
    assert_error("/", "XPDY0002");
    assert_error("child::a", "XPDY0002");
    assert_error("1 ! child::a", "XPTY0020");
    assert_error("(1, 2)/a", "XPTY0019");
}

#[test]
fn dynamic_errors_in_unevaluated_branches_are_not_raised() {
    assert_eval("if (false()) then 1 div 0 else 0", "0");
    assert_eval("false() and (1 div 0 = 1)", "false");
}
