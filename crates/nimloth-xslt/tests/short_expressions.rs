//! The short ways for small expressions give the same values and errors as the evaluator and take
//! the same steps.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::any::Any;
use std::rc::Rc;
use std::sync::Arc;

use nimloth_functions::{Clock, EvaluationLimits, Resources};
use nimloth_xdm::stack::StackGuard;
use nimloth_xdm::{AtomicValue, Error, Item, Node, QName, Result, Sequence, WorkBudget};
use nimloth_xml::{ParseOptions, parse_str};
use nimloth_xpath::{CompiledExpression, Documents, Focus, Host, PreparedContext, ProgramContext, StaticContext};

struct NoHost;

impl Host for NoHost {
    fn state(self: Rc<Self>) -> Rc<dyn Any> {
        self
    }
}

fn program(limits: EvaluationLimits, steps: u64) -> ProgramContext {
    ProgramContext {
        guard: StackGuard::new(limits.max_stack_bytes),
        limits,
        budget: WorkBudget::new(steps),
        implicit_timezone: 0,
        clock: Clock::absent(),
        resources: Arc::new(Resources::new()),
        trace: None,
        functions: None,
        documents: Documents::default(),
    }
}

fn compile(source: &str, compatible: bool) -> CompiledExpression {
    let mut context = StaticContext::new();
    context.declare_namespace("p", "urn:p").unwrap();
    context.set_compatible(compatible);
    PreparedContext::new(context).compile(source, &WorkBudget::unlimited(), &|_: &QName| true).expect(source)
}

const DOCUMENT: &str =
    "<r xmlns:p='urn:p' a='1' b='x' p:c='2.5'><!--c-->text<e>12</e><e>7</e><?q r?><p:e>-1</p:e><n/><big>1e3</big></r>";

fn contexts() -> Vec<Option<Item>> {
    let root = parse_str(DOCUMENT, &ParseOptions::default()).unwrap().root();
    let mut all = vec![None, Some(Item::Atomic(AtomicValue::from(5))), Some(Item::Atomic(AtomicValue::string("7")))];
    let mut add = |node: &Node| all.push(Some(Item::Node(node.clone())));
    add(&root);
    let element = root.children().next().unwrap();
    add(&element);
    element.attributes().for_each(|n| add(&n));
    element.children().for_each(|n| add(&n));
    all
}

/// The values that the variables have, one after the other.
fn values() -> Vec<Sequence> {
    let Some(Some(Item::Node(node))) = contexts().into_iter().nth(4) else { panic!() };
    let attribute = node.attributes().next().unwrap();
    vec![
        Sequence::empty(),
        Sequence::from(AtomicValue::from(10)),
        Sequence::from(AtomicValue::Double(f64::NAN)),
        Sequence::from(AtomicValue::Double(12.0)),
        Sequence::from("text"),
        Sequence::from("12"),
        Sequence::from(true),
        Sequence::one(Item::Node(attribute)),
        node.children().map(Item::Node).collect(),
        Sequence::from_vec(vec![Item::from(AtomicValue::from(1)), Item::from(AtomicValue::from(20))]),
    ]
}

fn outcome(result: Result<Sequence>) -> std::result::Result<Sequence, String> {
    result.map_err(|e| format!("{e:?}"))
}

/// Compares both ways, and returns whether there was a short one.
#[track_caller]
fn compare(expression: &CompiledExpression, item: Option<&Item>, value: &Sequence, limits: &EvaluationLimits) -> bool {
    let focus = item.map(|item| Focus { item: item.clone(), position: 2, size: 3 });
    let variable = |_| Ok(value.clone());
    let short = program(limits.clone(), u64::MAX);
    let found = expression.evaluate_short(&short, focus.as_ref(), &variable);
    let whole = program(limits.clone(), u64::MAX);
    let host: Rc<dyn Host> = Rc::new(NoHost);
    let expected = expression.evaluate_hosted(&whole, &host, focus.as_ref(), item, &variable);
    let place = format!("{} for {item:?} with {value:?}", expression.source());
    let found = match found {
        Ok(None) => {
            assert_eq!(short.budget.spent(), 0, "{place}");
            return false;
        }
        Ok(Some(value)) => Ok(value),
        Err(e) => Err(e),
    };
    let is_error = found.is_err();
    assert_eq!(format!("{:?}", outcome(found)), format!("{:?}", outcome(expected)), "{place}");
    if !is_error {
        assert_eq!(short.budget.spent(), whole.budget.spent(), "steps of {place}");
    }
    true
}

#[test]
fn same_as_the_evaluator() {
    let sources = [
        ".",
        "$v",
        "@a",
        "@*",
        "@p:c",
        "@x",
        "e",
        "p:e",
        "*",
        "p:*",
        "*:e",
        "node()",
        "text()",
        "comment()",
        "processing-instruction(q)",
        "@*|node()",
        "@* | *",
        "@a|e",
        "node()|@*",
        "@*|@a",
        "e|n",
        "@a = 1",
        "@a > $v",
        "$v > 10",
        "$v < 10",
        "10 >= $v",
        "$v = $v",
        "$v != 12",
        "$v = 'text'",
        "e = 7",
        "e > 7",
        ". > 5",
        ". = 12",
        "$v * 1.19",
        "$v + 1",
        "$v - @a",
        "$v div 0",
        "$v idiv 0",
        "$v mod 5",
        "@a * 2 > 1",
        "($v + 1) * 2 > @a * 3",
        "e[1]",
        "e[@a]",
        "../e",
        "count(e)",
        "string(@a)",
        "-$v",
        "parent::*",
        "self::e",
        "/",
        "(@a, e)",
    ];
    let mut short = 0;
    for compatible in [false, true] {
        for source in sources {
            let expression = compile(source, compatible);
            for item in contexts() {
                for value in values() {
                    short += usize::from(compare(&expression, item.as_ref(), &value, &EvaluationLimits::default()));
                }
            }
        }
    }
    // There would be nothing to compare otherwise.
    assert!(short > 3000, "{short}");
}

#[test]
fn which_have_a_short_way() {
    let all = contexts();
    let (element, number) = (all[4].as_ref(), Sequence::from(AtomicValue::Double(12.0)));
    let limits = EvaluationLimits::default();
    for (source, compatible) in [
        ("@a", false),
        ("e", false),
        ("@*|node()", false),
        ("$v", false),
        (".", false),
        ("@a", true),
        ("$v > 10", true),
        ("$v * 1.19", true),
        ("@a = 1", true),
    ] {
        assert!(compare(&compile(source, compatible), element, &number, &limits), "{source}");
    }
    for source in ["e[1]", "e/@a", "count(e)", "$v > 10", "parent::*"] {
        assert!(!compare(&compile(source, false), element, &number, &limits), "{source}");
    }
}

#[test]
fn limits_and_errors() {
    let all = contexts();
    let (element, number) = (all[4].as_ref(), Sequence::from(AtomicValue::Double(12.0)));
    // Where a limit is exceeded, the evaluator says so.
    let nodes = compile("@*|node()", false);
    assert!(!compare(&nodes, element, &number, &EvaluationLimits::default().max_sequence_length(3)));
    assert!(!compare(&nodes, element, &number, &EvaluationLimits::default().max_depth(2)));
    // There are too few steps for the nodes.
    let focus = Focus::on(element.unwrap().clone());
    let few = program(EvaluationLimits::default(), 5);
    let error = nodes.evaluate_short(&few, Some(&focus), &|_| Ok(Sequence::empty())).unwrap_err();
    assert_eq!(error.category(), nimloth_xdm::ErrorCategory::Limit);
    // Errors of variables have the place of the variable.
    let failing = |_| Err(Error::new("FOER0000", "no value"));
    let expression = compile("1 + $v", true);
    let context = program(EvaluationLimits::default(), u64::MAX);
    let found = expression.evaluate_short(&context, Some(&focus), &failing).unwrap_err();
    let host: Rc<dyn Host> = Rc::new(NoHost);
    let expected = expression.evaluate_hosted(&context, &host, Some(&focus), None, &failing).unwrap_err();
    assert_eq!(format!("{found:?}"), format!("{expected:?}"));
}
