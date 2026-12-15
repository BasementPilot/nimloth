//! The Milestone 1 vertical slice: every expression listed in the project
//! brief must evaluate correctly.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::{assert_error, assert_eval, eval_typed};

#[test]
fn required_expressions() {
    assert_eval("1 + 2 * 3", "7");
    assert_eval("(1 + 2) * 3", "9");
    assert_eval("10 idiv 3", "3");
    assert_eval("10 mod 3", "1");
    assert_eval("1 to 5", "1 2 3 4 5");
    assert_eval("(1, 2, 3)", "1 2 3");
    assert_eval("'Hello' || ' World'", "Hello World");
    assert_eval("true()", "true");
    assert_eval("false()", "false");
    assert_eval("1 eq 1", "true");
    assert_eval("if (true()) then 42 else 0", "42");
    assert_eval("count((1, 2, 3))", "3");
}

#[test]
fn result_types() {
    assert_eq!(eval_typed("1 + 2 * 3").unwrap(), "integer:7");
    assert_eq!(eval_typed("10 div 4").unwrap(), "decimal:2.5");
    assert_eq!(eval_typed("10 div 5").unwrap(), "decimal:2");
    assert_eq!(eval_typed("1.5 + 1").unwrap(), "decimal:2.5");
    assert_eq!(eval_typed("1e0 + 1").unwrap(), "double:2");
    assert_eq!(eval_typed("'a' || 1").unwrap(), "string:a1");
    assert_eq!(eval_typed("()").unwrap(), "");
}

#[test]
fn integers_have_arbitrary_precision() {
    assert_eval("170141183460469231731687303715884105727 + 1", "170141183460469231731687303715884105728");
    assert_eval(
        "99999999999999999999999999999999999999999999 * 99999999999999999999999999999999999999999999",
        "9999999999999999999999999999999999999999999800000000000000000000000000000000000000000001",
    );
    assert_eval(
        "(2 * 3 * 5 * 7 * 11 * 13 * 17 * 19 * 23 * 29 * 31 * 37 * 41 * 43 * 47 * 53 * 59 * 61 * 67 * 71 * 73 * 79 * 83 * 89 * 97 * 101 * 103 * 107) idiv 1000000000000000000000000000000",
        "2566376117594",
    );
    assert_eval("-170141183460469231731687303715884105728 idiv -1", "170141183460469231731687303715884105728");
    assert_error("1 idiv 0", "FOAR0001");
    assert_error("1 div 0", "FOAR0001");
    assert_error("1 mod 0", "FOAR0001");
}

#[test]
fn syntax_errors() {
    assert_error("1 +", "XPST0003");
    assert_error("(1, 2", "XPST0003");
    assert_error("1 = 2 = 3", "XPST0003");
    assert_error("if (1) then 2", "XPST0003");
    assert_error("10div 3", "XPST0003");
    assert_error("1 2", "XPST0003");
}

#[test]
fn error_locations() {
    let e = common::eval("1 +\n  $undeclared").unwrap_err();
    assert!(e.is("XPST0008"));
    let loc = e.location().unwrap();
    assert_eq!((loc.line, loc.column), (2, 3));
}
