//! What a node must have so that a condition can hold, for hosts that look for the conditions that
//! hold among many, such as the template rules of XSLT (ADR 0029).

use nimloth_xdm::atomic::ComparisonOp;
use nimloth_xdm::node::Axis;
use nimloth_xdm::{AtomicValue, Item, Node, QName, Result, WorkBudget, namespaces};

use crate::ast::NodeTest;
use crate::compile::ir::{Ir, IrKind};
use crate::expression::CompiledExpression;

/// How many operands of `and` and `or` are looked at, one in the other.
const MAX_NESTING: usize = 32;

/// How many steps a [`Subject`] has at most.
const MAX_STEPS: usize = 4;

/// What a node without type must have so that a condition can hold. It may not hold even so.
#[derive(Clone, Debug)]
pub enum Requirement {
    /// One of the values of the subject is equal to one of these strings and numbers.
    Value(Subject, Vec<AtomicValue>),
    /// There is a child or an attribute with the name.
    Node(Axis, QName),
}

/// Something of a node that conditions compare, such as `@type` or `local-name()`.
#[derive(Clone, Debug, PartialEq)]
pub struct Subject {
    steps: Vec<(Axis, NodeTest)>,
    name: Option<Naming>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Naming {
    Local,
    Lexical,
}

impl Subject {
    /// Calls `found` with the string value of everything that the subject is for a node.
    ///
    /// # Errors
    ///
    /// Exceeded limits.
    pub fn visit(&self, node: &Node, budget: &WorkBudget, found: &mut dyn FnMut(&str)) -> Result<()> {
        budget.spend(1)?;
        match self.name {
            Some(Naming::Local) => found(node.name().map_or("", QName::local_name)),
            Some(Naming::Lexical) => found(&node.name().map_or_else(String::new, QName::lexical)),
            None => Self::visit_from(&self.steps, node, budget, found)?,
        }
        Ok(())
    }

    fn visit_from(
        steps: &[(Axis, NodeTest)],
        node: &Node,
        budget: &WorkBudget,
        found: &mut dyn FnMut(&str),
    ) -> Result<()> {
        let Some(((axis, test), rest)) = steps.split_first() else {
            let value = node.string_value_cow_within(budget)?;
            found(&value);
            return Ok(());
        };
        for next in node.axis_within(*axis, budget)? {
            budget.spend(1)?;
            if test.selects(*axis, &next) {
                Self::visit_from(rest, &next, budget, found)?;
            }
        }
        Ok(())
    }
}

impl CompiledExpression {
    /// What the context node must have so that the effective boolean value of the expression can be
    /// true, as far as that is simple. Where a node lacks any of it, the expression is false or has an
    /// error.
    pub fn requirements(&self) -> Vec<Requirement> {
        let mut found = Vec::new();
        // Other collations have other equal strings.
        if !self.has_collation() {
            all(self.ir(), MAX_NESTING, &mut found);
        }
        found
    }
}

/// Every operand of `and` has to be true.
fn all(ir: &Ir, nesting: usize, found: &mut Vec<Requirement>) {
    match &ir.kind {
        IrKind::And(a, b) if nesting > 0 => {
            all(a, nesting - 1, found);
            all(b, nesting - 1, found);
        }
        _ => found.extend(of(ir, nesting)),
    }
}

fn of(ir: &Ir, nesting: usize) -> Option<Requirement> {
    let nesting = nesting.checked_sub(1)?;
    match &ir.kind {
        // Both have to hold, so that either is enough to know.
        IrKind::And(a, b) => match (of(a, nesting), of(b, nesting)) {
            (Some(Requirement::Node(..)), Some(value @ Requirement::Value(..))) => Some(value),
            (a, b) => a.or(b),
        },
        IrKind::Or(a, b) => match (of(a, nesting)?, of(b, nesting)?) {
            (Requirement::Value(subject, mut values), Requirement::Value(other, more)) if subject == other => {
                values.extend(more);
                Some(Requirement::Value(subject, values))
            }
            (Requirement::Node(axis, name), Requirement::Node(a, b)) if (axis, &name) == (a, &b) => {
                Some(Requirement::Node(axis, name))
            }
            _ => None,
        },
        IrKind::GeneralCompare(ComparisonOp::Eq, a, b)
        | IrKind::ValueCompare(ComparisonOp::Eq, a, b)
        | IrKind::CompatibleCompare(ComparisonOp::Eq, a, b) => {
            let (subject, values) = match (a.as_const(), b.as_const()) {
                (None, Some(values)) => (a, values),
                (Some(values), None) => (b, values),
                _ => return None,
            };
            // Untyped values lose white space if they are compared with URIs.
            let is_text =
                |value: &AtomicValue| value.as_str().is_some() && !matches!(value.plain(), AtomicValue::AnyUri(_));
            let fits = |value: &AtomicValue| value.is_numeric() || is_text(value);
            let values = values.iter().map(|item| match item {
                Item::Atomic(value) if fits(value) => Some(value.clone()),
                _ => None,
            });
            Some(Requirement::Value(subject_of(subject)?, values.collect::<Option<_>>()?))
        }
        IrKind::Step { axis: axis @ (Axis::Child | Axis::Attribute), test, predicates, .. }
            if predicates.is_empty() =>
        {
            match &**test {
                NodeTest::Name(name) => Some(Requirement::Node(*axis, name.clone())),
                _ => None,
            }
        }
        IrKind::Call { function, args } => {
            let name = function.name();
            let is_known =
                name.namespace() == Some(namespaces::FN) && matches!(name.local_name(), "exists" | "boolean");
            // `exists(@a = 'b')` and `exists(boolean(@a))` are always true.
            let fits = |arg: &&Ir| name.local_name() == "boolean" || matches!(arg.kind, IrKind::Step { .. });
            args.first().filter(|_| is_known && args.len() == 1).filter(fits).and_then(|arg| of(arg, nesting))
        }
        _ => None,
    }
}

fn subject_of(ir: &Ir) -> Option<Subject> {
    if let IrKind::Call { function, args } = &ir.kind {
        let name = function.name();
        let of_context = matches!(args.as_slice(), [] | [Ir { kind: IrKind::ContextItem, .. }]);
        let naming = match name.local_name() {
            "local-name" => Naming::Local,
            "name" => Naming::Lexical,
            _ => return None,
        };
        let fits = of_context && name.namespace() == Some(namespaces::FN);
        return fits.then(|| Subject { steps: Vec::new(), name: Some(naming) });
    }
    let mut steps = Vec::new();
    let mut rest = ir;
    while let IrKind::Path { lhs, rhs } = &rest.kind {
        steps.push(step_of(rhs)?);
        rest = lhs;
    }
    if !matches!(rest.kind, IrKind::ContextItem) {
        steps.push(step_of(rest)?);
    }
    steps.reverse();
    (steps.len() <= MAX_STEPS).then_some(Subject { steps, name: None })
}

fn step_of(ir: &Ir) -> Option<(Axis, NodeTest)> {
    match &ir.kind {
        IrKind::Step { axis: axis @ (Axis::Child | Axis::Attribute | Axis::SelfAxis), test, predicates, .. }
            if predicates.is_empty() =>
        {
            Some((*axis, NodeTest::clone(test)))
        }
        _ => None,
    }
}
