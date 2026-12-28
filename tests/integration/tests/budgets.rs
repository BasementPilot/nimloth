//! Budgets that end within an expression: exactly where, how many steps were used, and which part of the
//! expression it was. Hosts that limit the work for each evaluation rely on this.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use nimloth::{AtomicValue, Document, Error, ErrorCategory, Expression, LimitKind, Sequence, WorkBudget, XPath};

const SOURCE: &str = "<a><b>1</b><b>2</b><c><b>3</b></c></a>";

/// The value of `$u`, 2.1. As it is bound from outside, nothing can be calculated in advance.
fn bound() -> AtomicValue {
    let value = XPath::compile("2.1").unwrap().evaluate_without_context().unwrap();
    value.iter().next().and_then(|item| item.as_atomic().cloned()).unwrap()
}

fn compile(source: &str) -> Expression {
    XPath::builder().variable("u").unwrap().compile(source).unwrap()
}

fn evaluate(expression: &Expression, budget: &WorkBudget) -> Result<Sequence, Error> {
    let document = Document::parse(SOURCE).unwrap();
    expression.context().document(&document).variable("u", bound()).unwrap().evaluate_within(budget)
}

/// Looking up neighbours takes as many steps for a long sequence as for a short one.
#[test]
fn neighbours_in_sequences() {
    for predicate in [
        "$i - 1",
        "$i + 1",
        "position() = $i - 1",
        "last() - $i",
        "position() = last() - $i",
        "xs:integer($i)",
        "$m?a",
        "count($m?a) + $i",
    ] {
        let steps = |length: usize| {
            let source =
                |loops: &str| format!("let $m := map{{'a': 5}}, $s := (1 to {length}) ! string() return ({loops})");
            let of = |source: &str| steps_of(&compile(source));
            of(&source(&format!("for $i in 2 to 50 return $s[{predicate}]"))) - of(&source("$s[$m?a]"))
        };
        assert_eq!(steps(100), steps(3000), "{predicate}");
    }
}

fn steps_of(expression: &Expression) -> u64 {
    let budget = WorkBudget::unlimited();
    evaluate(expression, &budget).unwrap();
    budget.spent()
}

/// The part of the source that an error of a budget names. The counter is at the limit then.
fn place<'s>(source: &'s str, expression: &Expression, limit: u64) -> &'s str {
    let budget = WorkBudget::new(limit);
    let error = evaluate(expression, &budget).expect_err(source);
    assert!(error.is("XPDY0130"), "{source}: {error}");
    assert_eq!((error.category(), error.limit_kind()), (ErrorCategory::Limit, Some(LimitKind::Steps)), "{source}");
    assert_eq!((budget.spent(), budget.remaining()), (limit, 0), "{source}");
    assert!(error.location().is_some(), "{source} {limit}");
    let span = error.span().unwrap_or_else(|| panic!("{source} {limit}: no place"));
    let part = source.get(span.start..span.end).unwrap();
    assert!(!part.is_empty(), "{source} {limit}: an empty place");
    part
}

/// `n` additions of a bound variable take exactly 2n + 1 steps, whether they are nested or, from 33 on, a row.
#[test]
fn additions_of_a_bound_variable() {
    for n in 1..=140_u64 {
        let source = vec!["$u"; n as usize + 1].join(" + ");
        let expression = compile(&source);
        let enough = WorkBudget::new(2 * n + 1);
        let value = evaluate(&expression, &enough).unwrap_or_else(|e| panic!("{n}: {e}"));
        let tenths = 21 * (n + 1);
        let expected = match tenths % 10 {
            0 => (tenths / 10).to_string(),
            rest => format!("{}.{rest}", tenths / 10),
        };
        assert_eq!(value.iter().next().unwrap().string_value().unwrap(), expected, "{n}");
        assert_eq!((enough.spent(), enough.remaining()), (2 * n + 1, 0), "{n}");
        // One less is not enough, and it is the last operand that is missing.
        assert_eq!(place(&source, &expression, 2 * n), "$u", "{n}");
        assert_eq!(evaluate(&expression, &WorkBudget::new(2 * n)).unwrap_err().span().unwrap().end, source.len());
    }
}

/// Whatever the budget is, the error names a part of the expression as it was written, also after constants were
/// calculated in advance, for long rows, for indexes, and in functions.
#[test]
fn every_budget_has_a_place() {
    let row = vec!["$u"; 60].join(" * ");
    for source in [
        "1 + (2 * $u)",
        "(1 + 2) * 3 + $u",
        "//b[. = '3']/string()",
        "/a/b[following-sibling::b]",
        "//b[../c]",
        "sum(for $i in 1 to 20 return $i * $u)",
        "if ($u > 1) then string-join((1 to 5) ! string(.), ',') else 'x'",
        "let $x := //b return count($x) + $u",
        "function($a) { $a + $u }(3)",
        "for-each(1 to 3, function($a) { $a + $u })",
        "fold-left(1 to 5, $u, function($a, $b) { $a + $b })",
        "sort((3, 1, 2), (), function($a) { -$a * $u })",
        "map { 'a': $u }?a + [1, $u](2)",
        "some $x in //b satisfies $x = //c/b",
        "for $x in //b, $y in //b return $x = $y",
        "matches('aaaa', concat('^a+', $u))",
        &row,
    ] {
        let expression = compile(source);
        for limit in 0..steps_of(&expression) {
            place(source, &expression, limit);
        }
    }
}

/// The parts are the innermost ones whose evaluation needed the step.
#[test]
fn places_are_the_innermost_parts() {
    let source = "1 + (2 * $u)";
    let expression = compile(source);
    let parts: Vec<_> = (0..steps_of(&expression)).map(|limit| place(source, &expression, limit)).collect();
    assert_eq!(parts, ["1 + (2 * $u)", "1 + (2 * $u)", "(2 * $u)", "(2 * $u)", "$u"]);
    // A calculation in advance does not move the places.
    let source = "(1 + 2) * 3 + $u";
    let expression = compile(source);
    assert_eq!(place(source, &expression, steps_of(&expression) - 1), "$u");
    let source = "count(//b) + sum((1 to 1000) ! (. * $u))";
    assert!("(1 to 1000) ! (. * $u)".contains(place(source, &compile(source), 1_000)));
}
