//! Functions in Rust that expressions call (`XPathBuilder::function`).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use nimloth::{AtomicValue, Document, Error, Expression, Result, Sequence, XPath, XPathBuilder};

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
