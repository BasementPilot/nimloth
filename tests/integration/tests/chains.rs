//! Long rows of operators. From 33 on they do not nest any more, which must not be visible. The tests run on
//! the default test thread (2 MiB stack).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::RefCell;

use nimloth::xquery::{Execution, Query};
use nimloth::{AtomicValue, Document, EvaluationLimits, Expression, FunctionCall, Result, Sequence, WorkBudget, XPath};

const SOURCE: &str = "<a n='4'><b>1</b><b>2.5</b><c/><d>x</d></a>";

fn compile(source: &str) -> Result<Expression> {
    XPath::builder().stack_budget(1 << 20).variable("x")?.variable("none")?.compile(source)
}

/// The value or error, with its place, and the steps.
fn outcome(source: &str) -> (String, u64) {
    let budget = WorkBudget::unlimited();
    let document = Document::parse(SOURCE).unwrap();
    let evaluate = |expression: Expression| {
        let context = expression.context().document(&document).variable("x", AtomicValue::from(3))?;
        context.variable("none", Sequence::empty())?.evaluate_within(&budget)
    };
    let text = match compile(source).and_then(evaluate) {
        Ok(value) => value.iter().map(|item| format!("{item:?};")).collect(),
        Err(error) => format!("{} {}", error.code(), error.message()),
    };
    (text, budget.spent())
}

/// Operands with their operators, as one row, and in groups so small that they are nested.
fn both(terms: &[(&str, &str)]) -> (String, String, u64) {
    let write =
        |terms: &[(&str, &str)]| terms.iter().map(|(op, operand)| format!(" {op} {operand}")).collect::<String>();
    let (_, first) = terms[0];
    let mut groups = 0;
    let mut nested = first.to_owned();
    for part in terms[1..].chunks(30) {
        nested = format!("({nested}{})", write(part));
        groups += 1;
    }
    (format!("{first}{}", write(&terms[1..])), nested, groups)
}

#[test]
fn calculations_are_the_same_as_nested_ones() {
    let in_parentheses = outcome("($x)").1 - outcome("$x").1;
    let operands = ["1", "$x", "@n", "2.5", "b[1]", "1e0", "count(b)", "7", "(b[2] + 1)", "-2"];
    let odd = ["$none", "d", "b", "'a'", "0", "current-date()", "xs:dayTimeDuration('P1D')", "error()", "(1 to 2)"];
    let mut random = 1u64;
    let mut next = |below: usize| {
        random = random.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (random >> 33) as usize % below
    };
    let mut failed = 0;
    for round in 0..600 {
        let operators: &[&str] = if round % 2 == 0 { &["+", "-"] } else { &["*", "div", "*", "div", "idiv"] };
        let length = 25 + next(45);
        let mut terms: Vec<_> =
            (0..length).map(|_| (operators[next(operators.len())], operands[next(operands.len())])).collect();
        if round % 3 > 0 {
            terms[next(length)].1 = odd[next(odd.len())];
        }
        let (row, nested, groups) = both(&terms);
        let (value, steps) = outcome(&row);
        let (expected, expected_steps) = outcome(&nested);
        assert_eq!(value, expected, "{row}");
        failed += usize::from(value.contains("err:"));
        if !value.contains("err:") {
            // Parentheses around a constant are gone when the expression is evaluated.
            assert!(steps <= expected_steps && steps + groups * in_parentheses >= expected_steps, "{row}");
        }
    }
    assert!((100..500).contains(&failed), "{failed}");
}

#[test]
fn logical_operators_stop_where_nested_ones_stop() {
    for (op, stops) in [("and", "false"), ("or", "true")] {
        for length in [10, 33, 34, 35, 64, 100, 257] {
            for stop in [0, 1, 31, 32, 33, 34, 50, 99, 256, 1000] {
                let calls = RefCell::new(Vec::new());
                let host = |call: &FunctionCall<'_>| {
                    let number = call.arguments()[0].first().unwrap().string_value()?.parse::<usize>().unwrap();
                    calls.borrow_mut().push(number);
                    Ok(AtomicValue::from((number == stop) == (stops == "true")).into())
                };
                let row: Vec<_> = (0..length).map(|i| format!("my:f({i})")).collect();
                let builder = XPath::builder().namespace("my", "urn:my").unwrap();
                let builder = builder.declare_function("my:f", &["xs:integer"], "xs:boolean").unwrap();
                let expression = builder.compile(&row.join(&format!(" {op} "))).unwrap();
                let value = expression.context().functions(&host).evaluate().unwrap();
                let is_stopped = stop < length;
                assert_eq!(value.first().unwrap().string_value().unwrap() == stops, is_stopped, "{op} {length} {stop}");
                let last = if is_stopped { stop + 1 } else { length };
                assert_eq!(*calls.borrow(), (0..last).collect::<Vec<_>>(), "{op} {length} {stop}");
            }
        }
    }
}

#[test]
fn texts_and_nodes_stay_in_order() {
    for length in [32, 33, 34, 63, 64, 65, 100, 1000] {
        let row: Vec<_> =
            (0..length).map(|i| if i % 7 == 0 { "$none".to_owned() } else { format!("'{i},'") }).collect();
        let expected: String = (0..length).filter(|i| i % 7 != 0).map(|i| format!("{i},")).collect();
        let value = outcome(&format!("string({}) eq '{expected}'", row.join("||"))).0;
        assert_eq!(value, outcome("true()").0, "{length}");

        let content: String = (0..length).map(|i| format!("<e{i}/>")).collect();
        let document = Document::parse(&format!("<a>{content}</a>")).unwrap();
        // Backwards and one of them twice.
        let names: Vec<_> = (0..length).rev().map(|i| format!("a/e{i}")).collect();
        let source = format!("(a/e5 | {}) ! local-name()", names.join(" | "));
        let value = XPath::compile(&source).unwrap().evaluate(&document).unwrap();
        let found: Vec<_> = value.iter().map(|item| item.string_value().unwrap().to_string()).collect();
        assert_eq!(found, (0..length).map(|i| format!("e{i}")).collect::<Vec<_>>());
    }
    let wrong = format!("a{} | 1", " | a".repeat(50));
    assert!(compile(&wrong).unwrap_err().is("XPTY0004"));
}

#[test]
fn rows_can_be_as_long_as_one_likes() {
    let limits = || EvaluationLimits::default().max_steps(10_000_000);
    for (operator, operand, expected) in [
        ("+", "$x", "60000"),
        (" - ", "$x", "-59994"),
        ("+", "1", "20000"),
        ("*", "1", "1"),
        (" and ", "$x", "true"),
        (" or ", "$none", "false"),
        ("||", "$none", ""),
        ("|", "$none", ""),
    ] {
        let expression = compile(&vec![operand; 20_000].join(operator)).unwrap();
        let context = expression.context().variable("x", AtomicValue::from(3)).unwrap();
        let value = context.variable("none", Sequence::empty()).unwrap().limits(limits()).evaluate().unwrap();
        let value = value.first().map(|item| item.string_value().unwrap().to_string()).unwrap_or_default();
        assert_eq!(value, expected, "{operand} {operator}");
        assert!(!expression.explain().is_empty());
    }
}

#[test]
fn rows_mix_with_other_operators_and_nest() {
    let ones = |n: usize| vec!["1"; n].join(" + ");
    let xs = |n: usize| vec!["$x"; n].join(" + ");
    for (source, expected) in [
        (format!("{} = 40", ones(40)), "true"),
        (format!("{} = 120 and {} = 150 or false()", xs(40), xs(50)), "true"),
        (format!("2 * {} - {}", xs(40), xs(40)), &*(6 + 39 * 3 - 3 + 39 * 3).to_string()),
        (format!("{} + ({} + ({}))", xs(40), xs(40), xs(40)), "360"),
        (format!("for $i in 1 to 2 return $i + {}", xs(40)), "121 122"),
        (format!("(function($y) {{ $y + {} + $y }})(5)", xs(40)), "130"),
        (format!("(1, 2)[. + {} = 122]", xs(40)), "2"),
        (format!("sum((1 to 3) ! (. * {}))", vec!["$x"; 36].join(" div $x * ")), &*(6 * 3).to_string()),
    ] {
        let expression = compile(&source).unwrap();
        let result = expression.context().variable("x", AtomicValue::from(3)).unwrap();
        let value = result.variable("none", Sequence::empty()).unwrap().evaluate().unwrap();
        let text: Vec<_> = value.iter().map(|item| item.string_value().unwrap().to_string()).collect();
        assert_eq!(text.join(" "), expected, "{source}");
    }
}

#[test]
fn the_functions_in_a_row_are_found() {
    let row = vec!["abs(1)"; 50].join(" - ");
    assert_eq!(compile(&row).unwrap().function_uses().unwrap().len(), 50);
    let row = vec!["true()"; 50].join(" and ");
    assert_eq!(compile(&row).unwrap().function_uses().unwrap().len(), 50);
}

#[test]
fn types_of_rows_are_known() {
    let wrong = format!("{} + 'a'", vec!["1"; 40].join(" + "));
    assert!(compile(&wrong).unwrap_err().is("XPTY0004"));
    // In a query, what catches errors catches this one as well.
    let query = Query::builder().compile(&format!("try {{ {wrong} }} catch * {{ 'caught' }}")).unwrap();
    let outcome = Execution::new(&query).run().unwrap();
    assert_eq!(outcome.value().first().unwrap().string_value().unwrap(), "caught");
}
