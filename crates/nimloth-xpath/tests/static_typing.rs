//! Static type inference: compile-time type errors, inferred types and
//! type-driven rewrites.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::assert_eval;
use nimloth_xpath::{DynamicContext, StaticContext, compile};

/// Asserts that compilation itself (not evaluation) fails with `code`.
#[track_caller]
fn static_error(source: &str, code: &str) {
    match compile(source, &StaticContext::default()) {
        Ok(_) => panic!("{source}: expected static error {code}"),
        Err(e) => assert!(e.is(code), "{source}: expected {code}, got {e}"),
    }
}

/// Asserts that compilation succeeds.
#[track_caller]
fn compiles(source: &str) {
    if let Err(e) = compile(source, &StaticContext::default()) {
        panic!("{source}: unexpected static error {e}");
    }
}

/// The root type shown by explain.
fn root_type(source: &str) -> String {
    let explained = compile(source, &StaticContext::default()).unwrap().explain();
    explained.lines().next().unwrap().rsplit(":: ").next().unwrap().to_owned()
}

#[test]
fn necessarily_failing_expressions_are_rejected_statically() {
    static_error("1 + 'a'", "XPTY0004");
    static_error("'a' * 2", "XPTY0004");
    static_error("xs:date('2000-01-01') + 1", "XPTY0004");
    static_error("'a' eq 1", "XPTY0004");
    static_error("xs:gYear('2000') lt xs:gYear('2001')", "XPTY0004");
    static_error("string-length(1)", "XPTY0004");
    static_error("abs('x')", "XPTY0004");
    static_error("count(1, 2)", "XPST0017");
    static_error("root(1)", "XPTY0004");
    static_error("xs:date(1)", "XPTY0004");
    static_error("1 to 'a'", "XPTY0004");
    static_error("(1, 2)/a", "XPTY0019");
    static_error("1 ! child::a", "XPTY0020");
    static_error("'x' ! /", "XPTY0020");
    static_error("1 is 1", "XPTY0004");
    static_error("1 union 2", "XPTY0004");
    static_error("-'a'", "XPTY0004");
    static_error("for $x in (1, 2) return $x + 'a'", "XPTY0004");
    static_error("let $s := 'a' return $s * 2", "XPTY0004");
    static_error("() cast as xs:integer", "XPTY0004");
}

#[test]
fn possibly_succeeding_expressions_are_not_rejected() {
    // Empty operands make the result empty instead of an error.
    compiles("() + 'a'");
    compiles("'a'[false()] + 1");
    // Untyped values are cast at run time and may succeed.
    compiles("xs:untypedAtomic('1') + 1");
    compiles("//a + 1");
    compiles("@price * 2");
    // Unknown types.
    compiles("data(.) + 1");
    compiles("number('x')");
    compiles("xs:dateTime('2000-01-01T00:00:00') - xs:date('2000-01-01') cast as xs:dateTime");
    // Dynamic (non-type) errors are raised only when evaluated.
    assert_eval("if (false()) then 1 div 0 else 0", "0");
    compiles("true() and (1 div 0 = 1)");
    compiles("xs:integer('x')");
    compiles("() cast as xs:integer?");
    compiles("exactly-one(())");
    // A declared xs:duration may hold a subtype that supports arithmetic.
    assert_eval("(xs:yearMonthDuration('P1Y') treat as xs:duration) + xs:yearMonthDuration('P1M')", "P1Y1M");
}

#[test]
fn inferred_types() {
    assert_eq!(root_type("1 + 2"), "xs:integer");
    assert_eq!(root_type("1 div 2"), "xs:decimal");
    assert_eq!(root_type("1 + 2.5e0"), "xs:double");
    assert_eq!(root_type("(1, 'a')"), "xs:anyAtomicType+");
    assert_eq!(root_type("(1, 2.5)"), "xs:decimal+");
    assert_eq!(root_type("//title"), "element()*");
    assert_eq!(root_type("//@id"), "attribute()*");
    assert_eq!(root_type("for $x in 1 to 3 return $x * 2"), "xs:integer*");
    assert_eq!(root_type("if (exists(.)) then 'a' else ()"), "xs:string?");
    assert_eq!(root_type("count(//a)"), "xs:integer");
    assert_eq!(root_type("xs:date('2000-01-01') - xs:date('1999-01-01')"), "xs:dayTimeDuration");
    assert_eq!(root_type("'a' cast as xs:integer?"), "xs:integer");
    assert_eq!(root_type("() cast as xs:integer?"), "empty-sequence()");
    assert_eq!(root_type("data(.) cast as xs:integer?"), "xs:integer?");
    assert_eq!(root_type("let $d := current-date() return $d - $d"), "xs:dayTimeDuration");
    assert_eq!(root_type("/"), "document-node()");
    assert_eq!(root_type("."), "item()");
}

#[test]
fn rewrite_uses_predicate_types() {
    let uses_descendant =
        |s: &str| compile(s, &StaticContext::default()).unwrap().explain().contains("step descendant::");
    assert!(uses_descendant("//book"));
    assert!(uses_descendant("//book[@price]"));
    assert!(uses_descendant("//book[title = 'x']"));
    assert!(uses_descendant("//book[contains(@id, 'b')]"));
    assert!(uses_descendant("//book[string(@id)]"));
    assert!(!uses_descendant("//book[1]"));
    assert!(!uses_descendant("//book[last()]"));
    assert!(!uses_descendant("//book[position() > 1]"));
    assert!(!uses_descendant("//book[count(author)]"));
    assert!(!uses_descendant("//book[@price][1]"));
    assert!(!uses_descendant("//@id"));
}

#[test]
fn declared_context_item() {
    let compile_for = |ty: &str, expression: &str| {
        let mut context = StaticContext::default();
        context.declare_context_item(ty)?;
        compile(expression, &context)
    };
    let code = |ty: &str, expression: &str| match compile_for(ty, expression) {
        Ok(_) => "compiles".to_owned(),
        Err(e) => e.code().local_name().to_owned(),
    };
    for (ty, expression, expected) in [
        ("xs:string", "a/b", "XPTY0020"),
        ("xs:string", "//a", "XPTY0020"),
        ("xs:string", "@a", "XPTY0020"),
        ("map(*)", "price", "XPTY0020"),
        ("array(xs:integer)", "/", "XPTY0020"),
        ("map(*)", "?price", "compiles"),
        ("xs:string", ". + 1", "XPTY0004"),
        ("xs:integer", ". + 1", "compiles"),
        ("xs:string", "./a", "XPTY0019"),
        ("document-node()", "a/b", "compiles"),
        ("element(a)", "//b", "compiles"),
        ("item()", "a", "compiles"),
        // The focus of a function body is absent, of a predicate its own.
        ("xs:string", "/self::a", "XPTY0020"),
        ("xs:string", "parse-xml('<a/>')/a[b]", "compiles"),
        // Types that are none, or not those of one item.
        ("element(", "1", "XPST0003"),
        ("xs:string*", "1", "XPST0003"),
        ("empty-sequence()", "1", "XPST0003"),
        ("", "1", "XPST0003"),
        ("xs:nonsense", "1", "XPST0051"),
        ("p:t", "1", "XPST0081"),
    ] {
        assert_eq!(code(ty, expression), expected, "{ty}: {expression}");
    }
    let explain = compile_for("element(a)", ".").unwrap().explain();
    assert!(explain.contains(":: element()"), "{explain}");

    // A context item of another type never reaches the expression.
    let length = compile_for("xs:string", "string-length(.)").unwrap();
    let with = |item: nimloth_xdm::AtomicValue| {
        let mut context = DynamicContext::new();
        context.set_context_item(Some(nimloth_xdm::Item::Atomic(item)));
        length.evaluate(&context)
    };
    assert_eq!(with(nimloth_xdm::AtomicValue::string("abc")).unwrap().first().unwrap().string_value().unwrap(), "3");
    assert!(with(nimloth_xdm::AtomicValue::from(true)).unwrap_err().is("XPTY0004"));
    assert!(length.evaluate(&DynamicContext::new()).unwrap_err().is("XPDY0002"));
    assert!(compile_for("xs:string", "1").unwrap().evaluate(&DynamicContext::new()).is_ok());
}
