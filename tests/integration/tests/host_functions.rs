//! Functions in Rust that expressions call (`XPathBuilder::function`).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::Cell;

use nimloth::{
    AtomicValue, DateTime, Decimal, Document, Error, EvaluationLimits, Expression, FunctionCall, FunctionHost,
    FunctionUseKind, QName, Result, Sequence, XPath, XPathBuilder,
};

fn builder() -> XPathBuilder {
    XPath::builder().namespace("my", "urn:my").unwrap()
}

fn double(arguments: &[Sequence]) -> Result<Sequence> {
    let values = arguments[0].atomize()?;
    let doubled = values.iter().map(|v| v.string_value().parse::<i64>().map(|n| AtomicValue::from(n * 2).into()));
    doubled
        .collect::<std::result::Result<Vec<_>, _>>()
        .map(Sequence::from)
        .map_err(|e| Error::new("FORG0001", e.to_string()))
}

fn doubling(expression: &str) -> Result<Expression> {
    builder().function("my:double", &["xs:integer*"], "xs:integer*", double)?.compile(expression)
}

fn text(result: &Sequence) -> String {
    result.iter().map(|item| item.string_value().unwrap()).collect::<Vec<_>>().join(" ")
}

#[test]
fn calls() {
    for (expression, expected) in [
        ("my:double((1, 2))", "2 4"),
        ("my:double(())", ""),
        ("sum(my:double(1 to 10))", "110"),
        ("(1, 2) ! my:double(.)", "2 4"),
        ("for-each((3, 4), my:double#1)", "6 8"),
        ("3 => my:double() => my:double()", "12"),
        ("Q{urn:my}double(5)", "10"),
        ("function-lookup(QName('urn:my', 'double'), 1)(7)", "14"),
    ] {
        assert_eq!(text(&doubling(expression).unwrap().evaluate_without_context().unwrap()), expected, "{expression}");
    }
}

#[test]
fn arguments_are_converted() {
    let document = Document::parse("<a><n>1</n><n>2</n></a>").unwrap();
    assert_eq!(text(&doubling("my:double(//n)").unwrap().evaluate(&document).unwrap()), "2 4");
    let wrong = |e: &str| match doubling(e) {
        Ok(expression) => expression.evaluate_without_context().unwrap_err(),
        Err(error) => error,
    };
    assert!(wrong("my:double('a')").is("XPTY0004"));
    assert!(wrong("my:double()").is("XPST0017"));
    assert!(wrong("my:double(1, 2)").is("XPST0017"));
}

#[test]
fn several_arities_and_names() {
    let expression = builder()
        .function("my:f", &[], "xs:string", |_| Ok(AtomicValue::from("none").into()))
        .unwrap()
        .function("Q{urn:my}f", &["item()*"], "xs:string", |a| Ok(AtomicValue::from(a[0].len()).into()))
        .unwrap()
        .compile("my:f()")
        .unwrap();
    assert_eq!(text(&expression.evaluate_without_context().unwrap()), "none");
}

#[test]
fn results_are_checked() {
    let wrong = builder().function("my:f", &[], "xs:string", |_| Ok(AtomicValue::from(1).into())).unwrap();
    let error = wrong.compile("my:f()").unwrap().evaluate_without_context().unwrap_err();
    assert!(error.is("XPTY0004"), "{error}");
}

#[test]
fn errors_are_passed_on() {
    let failing = builder().function("my:f", &[], "item()*", |_| Err(Error::new("FOER0000", "no luck"))).unwrap();
    let error = failing.compile("1, my:f()").unwrap().evaluate_without_context().unwrap_err();
    assert!(error.is("FOER0000") && error.message().contains("no luck"), "{error}");
}

#[test]
fn wrong_declarations() {
    let declare = |name: &str, parameters: &[&str], result: &str| {
        builder().function(name, parameters, result, |_| Ok(Sequence::empty())).map(|_| ()).unwrap_err()
    };
    assert_eq!(declare("f", &[], "item()*").code().local_name(), "NMLT0005");
    assert_eq!(declare("no:f", &[], "item()*").code().local_name(), "NMLT0005");
    assert!(declare("my:f", &["xs:strin"], "item()*").is("XPST0051"));
    assert!(declare("my:f", &[], "item(").is("XPST0003"));
    let fn_abs = "Q{http://www.w3.org/2005/xpath-functions}abs";
    assert_eq!(declare(fn_abs, &["item()*"], "item()*").code().local_name(), "NMLT0005");
}

/// An expression with the declared functions `my:get` and `my:fail`.
fn declared(expression: &str) -> Expression {
    let builder = builder().declare_function("my:get", &["xs:string"], "xs:integer*").unwrap();
    builder.declare_function("my:fail", &[], "item()*").unwrap().compile(expression).unwrap()
}

#[test]
fn every_evaluation_has_its_own_host() {
    let expression = declared("sum(my:get('a')) + count((1 to 3) ! my:get('b'))");
    for factor in 1..4 {
        // The host borrows data that lives as long as this evaluation.
        let record = [factor; 2];
        let calls = Cell::new(0);
        let host = |call: &FunctionCall<'_>| {
            calls.set(calls.get() + 1);
            assert_eq!((call.name().namespace(), call.name().local_name()), (Some("urn:my"), "get"));
            let is_a = text(&call.arguments()[0]) == "a";
            Ok(if is_a { record.iter().map(|n| AtomicValue::from(*n).into()).collect() } else { vec![] }.into())
        };
        let result = expression.context().functions(&host).evaluate().unwrap();
        assert_eq!(text(&result), (2 * factor).to_string());
        assert!(calls.get() >= 2);
    }
}

#[test]
fn hosts_can_be_types() {
    struct Store(i64);
    impl FunctionHost for Store {
        fn call(&self, call: &FunctionCall<'_>) -> Result<Sequence> {
            call.budget().spend(1000)?;
            Ok(AtomicValue::from(self.0).into())
        }
    }
    let get = |e: &str| declared(e).context().functions(&Store(7)).evaluate();
    assert_eq!(text(&get("for-each('a', my:get#1)").unwrap()), "7");
    assert_eq!(text(&get("function-lookup(QName('urn:my', 'get'), 1)('a')").unwrap()), "7");
    assert_eq!(text(&get("my:get(?)('a')").unwrap()), "7");
    let limits = EvaluationLimits::default().max_steps(500);
    let error = declared("my:get('a')").context().functions(&Store(7)).limits(limits).evaluate().unwrap_err();
    assert!(error.is("XPDY0130"), "{error}");
}

#[test]
fn declared_functions_need_a_host() {
    let expression = declared("if (. = 1) then my:get('a') else 2");
    let run = |n: i64| expression.context().item(AtomicValue::from(n)).evaluate();
    assert!(run(1).unwrap_err().is("XPDY0002"));
    assert_eq!(text(&run(2).unwrap()), "2");
    let wrong = |_: &FunctionCall<'_>| Ok(AtomicValue::from("a").into());
    let error = expression.context().item(AtomicValue::from(1)).functions(&wrong).evaluate().unwrap_err();
    assert!(error.is("XPTY0004"), "{error}");
    assert!(builder().declare_function("f", &[], "item()*").is_err());
}

#[derive(Debug, PartialEq)]
struct Offline {
    table: u32,
}

impl std::fmt::Display for Offline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "table {} is offline", self.table)
    }
}

impl std::error::Error for Offline {}

#[test]
fn errors_of_the_host_come_out_unchanged() {
    let host = |_: &FunctionCall<'_>| {
        Err(Error::custom(QName::new(Some("urn:host"), "offline"), "no data").with_source(Offline { table: 3 }))
    };
    let document = Document::parse("<a><b n='1'/><b n='2'/></a>").unwrap();
    for expression in [
        "my:fail()",
        "1, my:fail()",
        "count(my:fail())",
        "my:fail() = 1",
        "my:fail() + 1",
        "my:get(my:fail())",
        "not(my:fail())",
        "true() and my:fail()",
        "my:fail() castable as xs:integer",
        "my:fail() instance of xs:integer",
        "(1 to 3)[my:fail()]",
        "//b[@n = my:fail()]",
        "//b[my:fail() = @n]",
        "//b[my:fail()]",
        "for $x in (1, 2) return my:fail()",
        "let $x := my:fail() return ($x, $x)",
        "some $x in (1, 2) satisfies $x = my:fail()",
        "every $x in //b/@n satisfies not($x = my:fail())",
        "for-each((1, 2), function($x) { my:fail() })",
        "sort((2, 1), (), function($x) { my:fail() })",
        "my:fail#0()",
        "map { 'a': my:fail() }",
        "[my:fail()]?1",
        "//b/my:fail()",
        "//b ! my:fail()",
    ] {
        let error = declared(expression).context().document(&document).functions(&host).evaluate().unwrap_err();
        assert_eq!(error.code().eqname(), "Q{urn:host}offline", "{expression}");
        assert_eq!(error.message(), "no data", "{expression}");
        assert_eq!(error.source_as::<Offline>(), Some(&Offline { table: 3 }), "{expression}");
        let source = std::error::Error::source(&error).unwrap();
        assert!(source.is::<Offline>(), "{expression}");
        assert!(error.location().is_some(), "{expression}");
    }
    assert!(Error::new("FOER0000", "x").source_as::<Offline>().is_none());
}

#[test]
fn blocked_functions() {
    let doc = || builder().block_function("doc").unwrap();
    for expression in
        ["doc('a')", "fn:doc('a')", "doc#1", "doc(?)", "'a' => doc()", "if (false()) then doc('a') else 1"]
    {
        assert!(doc().compile(expression).unwrap_err().is("XPST0017"), "{expression}");
        assert!(builder().compile(expression).is_ok(), "{expression}");
    }
    let run = |b: XPathBuilder, e: &str| text(&b.compile(e).unwrap().evaluate_without_context().unwrap());
    assert_eq!(run(doc(), "empty(function-lookup(xs:QName('fn:doc'), 1))"), "true");
    assert_eq!(run(doc(), "doc-available(())"), "false");
    // Every number of arguments, and names in other forms.
    for name in ["concat", "fn:concat", "$concat", "Q{http://www.w3.org/2005/xpath-functions}concat"] {
        assert!(builder().block_function(name).unwrap().compile("concat(1, 2, 3)").unwrap_err().is("XPST0017"));
    }
    assert!(builder().block_function("math:pi").unwrap().compile("math:pi()").unwrap_err().is("XPST0017"));
    // Its name is free for another one.
    let name = "Q{http://www.w3.org/2005/xpath-functions}doc";
    let own = doc().function(name, &["xs:string"], "xs:string", |_| Ok(AtomicValue::from("own").into())).unwrap();
    assert_eq!(run(own, "doc('a')"), "own");
    for wrong in ["dok", "fn:dok", "no:doc", "my:doc", "xs:date", "Q{}doc", "1"] {
        assert_eq!(builder().block_function(wrong).unwrap_err().code().local_name(), "NMLT0005", "{wrong}");
    }
}

fn uses(expression: &str) -> String {
    let expression =
        builder().declare_function("my:get", &["item()*"], "item()*").unwrap().compile(expression).unwrap();
    let shown = expression.function_uses().unwrap().into_iter().map(|found| {
        let arguments: Vec<String> =
            found.arguments.iter().map(|a| a.as_ref().map_or("_".to_owned(), |a| a.string_value())).collect();
        assert!(found.kind == FunctionUseKind::Reference || arguments.len() == found.arity);
        match found.kind {
            FunctionUseKind::Reference => format!("{}#{}", found.name.local_name(), found.arity),
            FunctionUseKind::Partial => format!("{}?({})", found.name.local_name(), arguments.join(",")),
            _ => format!("{}({})", found.name.local_name(), arguments.join(",")),
        }
    });
    shown.collect::<Vec<_>>().join(" ")
}

#[test]
fn uses_of_functions() {
    for (expression, expected) in [
        ("1 + 1", ""),
        ("my:get('a')", "get(a)"),
        // Constants are computed when compiling, but still there.
        ("concat('a', 'b')", "concat(a,b)"),
        ("if (true()) then 1 else my:get(2)", "true() get(2)"),
        ("my:get(-1), my:get(- - 1.5), my:get(+2e0), my:get(-(1 + 1))", "get(-1) get(1.5) get(2) get(_)"),
        ("my:get(()), my:get((1)), my:get((1, 2)), my:get(.)", "get(_) get(1) get(_) get(_)"),
        ("'a' => my:get() => concat('c')", "concat(_,c) get(a)"),
        ("my:get#1, concat('a', ?), abs(?)", "get#1 concat?(a,_) abs?(_)"),
        ("xs:date('2000-01-01')", "date(2000-01-01)"),
        ("//a[my:get(1)]/b[last()]", "get(1) last()"),
        (
            "map { my:get(1): my:get(2) }?(my:get(3)), [my:get(4)], array { my:get(5) }",
            "get(1) get(2) get(3) get(4) get(5)",
        ),
        ("function($x) { my:get(6) }(my:get(7)), .[my:get(8)], -my:get(9)", "get(6) get(7) get(8) get(9)"),
        ("for $x in my:get(1) return let $y := my:get(2) return my:get(3)", "get(1) get(2) get(3)"),
        ("some $x in my:get(1) satisfies my:get(2) = 1", "get(1) get(2)"),
        (
            "my:get(1) instance of item(), my:get(2) treat as item()*, my:get(3) cast as xs:string?",
            "get(1) get(2) get(3)",
        ),
        ("my:get(4) castable as xs:string, (my:get(5) ! my:get(6))/my:get(7)", "get(4) get(5) get(6) get(7)"),
        ("function-lookup(xs:QName('fn:doc'), 1)", "function-lookup(_,1) QName(fn:doc)"),
    ] {
        assert_eq!(uses(expression), expected, "{expression}");
    }
    let expression = XPath::compile("1,\n abs(2)").unwrap();
    let span = expression.function_uses().unwrap()[0].span;
    assert_eq!(&expression.source()[span.start..span.end], "abs(2)");
    // Limits of the compilation do not matter any more.
    let limited = XPath::builder().max_steps(1000).compile("abs(1)").unwrap();
    assert_eq!(limited.function_uses().unwrap().len(), 1);
}

#[test]
fn static_types() {
    for (expression, expected) in [
        ("1", "xs:integer"),
        ("()", "empty-sequence()"),
        ("(1, 'a')", "xs:anyAtomicType+"),
        ("//a", "element()*"),
        ("@a", "attribute()*"),
        ("..", "node()?"),
        ("//text()", "text()*"),
        ("//comment()", "comment()*"),
        ("/", "document-node()"),
        ("count(//a)", "xs:integer"),
        ("string(.)", "xs:string"),
        ("a = 1", "xs:boolean"),
        ("map { }", "function(*)"),
        (".", "item()"),
        ("my:get(1)", "item()*"),
    ] {
        let compiled = builder().declare_function("my:get", &["item()*"], "item()*").unwrap().compile(expression);
        assert_eq!(compiled.unwrap().static_type().to_string(), expected, "{expression}");
    }
}

#[test]
fn clocks() {
    let run = |e: &str| XPath::compile(e).unwrap().context().without_clock().evaluate();
    for expression in [
        "current-dateTime()",
        "current-date()",
        "current-time()",
        "current-dateTime#0()",
        "function-lookup(xs:QName('fn:current-date'), 0)()",
        "true() and exists(current-time())",
    ] {
        assert!(run(expression).unwrap_err().is("XPDY0002"), "{expression}");
        assert!(XPath::compile(expression).unwrap().evaluate_without_context().is_ok(), "{expression}");
    }
    for expression in [
        "1 + 1",
        "implicit-timezone()",
        "random-number-generator()?number",
        "xs:date('2000-01-01') + xs:dayTimeDuration('P1D')",
    ] {
        assert_eq!(text(&run(expression).unwrap()), text(&run(expression).unwrap()), "{expression}");
    }
    let fixed = DateTime::from_unix_seconds(&Decimal::ZERO, 60).unwrap();
    let now = XPath::compile("current-dateTime()").unwrap();
    let result = now.context().without_clock().current_date_time(fixed).evaluate().unwrap();
    assert_eq!(text(&result), "1970-01-01T01:00:00+01:00");
    let stable = "every $x in (1 to 100000) ! current-dateTime() satisfies $x eq current-dateTime()";
    assert_eq!(text(&XPath::compile(stable).unwrap().evaluate_without_context().unwrap()), "true");
    let zone = XPath::compile("timezone-from-dateTime(current-dateTime()) eq implicit-timezone()").unwrap();
    assert_eq!(text(&zone.context().implicit_timezone(90).unwrap().evaluate().unwrap()), "true");
}

#[test]
fn clocks_of_queries_and_stylesheets() {
    use nimloth::{xquery, xslt};
    let query = |e: &str| xquery::Query::parse(e).unwrap();
    assert!(xquery::Execution::new(&query("current-date()")).without_clock().run().unwrap_err().is("XPDY0002"));
    assert!(xquery::Execution::new(&query("1")).without_clock().run().is_ok());
    let sheet = xslt::Stylesheet::parse(
        "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>
           <xsl:template name='xsl:initial-template'><a><xsl:value-of select='current-date()'/></a></xsl:template>
         </xsl:stylesheet>",
    );
    let sheet = sheet.unwrap();
    assert!(xslt::Transformation::new(&sheet).without_clock().run().into_result().unwrap_err().is("XPDY0002"));
    assert!(xslt::Transformation::new(&sheet).run().into_result().is_ok());
}

#[test]
fn hosts_know_which_declaration_is_called() {
    let declared = builder()
        .declare_function("my:a", &["xs:integer"], "xs:integer")
        .unwrap()
        // This one is not left to the host, and does not count.
        .function("my:double", &["xs:integer*"], "xs:integer*", double)
        .unwrap()
        .declare_function("my:a", &[], "xs:integer")
        .unwrap()
        .declare_function("my:b", &[], "xs:integer")
        .unwrap();
    assert!(declared.clone().declare_function("my:b", &[], "xs:integer").is_err());
    let expression =
        declared.compile("my:b(), my:a(), my:double(my:a(5)), my:a#0(), function-lookup(xs:QName('my:b'), 0)()");
    let host = |call: &FunctionCall<'_>| Ok(AtomicValue::from(call.index() as i64).into());
    assert_eq!(text(&expression.unwrap().context().functions(&host).evaluate().unwrap()), "2 1 0 1 2");
}
