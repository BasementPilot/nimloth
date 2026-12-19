//! Short ways for the small expressions that programs have many of, such as `@id`, `@* | node()`
//! or `$price > 10`. They need no evaluator, and take the same steps from the budget.

use nimloth_xdm::atomic::{ArithmeticOp, ComparisonOp, arithmetic, value_compare};
use nimloth_xdm::budget::atomic_cost;
use nimloth_xdm::node::Axis;
use nimloth_xdm::{AtomicValue, Item, Node, Result, Sequence, WorkBudget};

use super::ops::number;
use super::{Externals, Focus, path};
use crate::ast::NodeTest;
use crate::compile::ir::{Compatibility, Ir, IrKind, SetOp};

/// How deep the expressions are at most.
pub(crate) const MAX_DEPTH: usize = 4;

/// What a short way needs of the context.
pub(crate) struct Short<'a> {
    pub externals: &'a Externals<'a>,
    pub budget: &'a WorkBudget,
    pub max_length: usize,
    pub implicit_timezone: i16,
    pub focus: Option<&'a Focus>,
}

/// Whether there is a short way for an expression, at least for most values.
pub(crate) fn is_short(ir: &Ir) -> bool {
    has_short_way(ir, MAX_DEPTH)
}

fn has_short_way(ir: &Ir, depth: usize) -> bool {
    let Some(depth) = depth.checked_sub(1) else { return false };
    match &ir.kind {
        IrKind::ExternalVar { .. } | IrKind::ContextItem | IrKind::Const(_) => true,
        IrKind::Step { .. } => plain_step(ir).is_some(),
        IrKind::Set(SetOp::Union, a, b) => {
            matches!((plain_step(a), plain_step(b)), (Some((Axis::Attribute, _)), Some((Axis::Child, _))))
        }
        IrKind::Compatible(_, operand) => has_short_way(operand, depth),
        IrKind::CompatibleCompare(_, a, b) | IrKind::Arithmetic(_, a, b) => {
            has_short_way(a, depth) && has_short_way(b, depth)
        }
        _ => false,
    }
}

/// A step to children or attributes without predicates.
fn plain_step(ir: &Ir) -> Option<(Axis, &NodeTest)> {
    match &ir.kind {
        IrKind::Step { axis: axis @ (Axis::Child | Axis::Attribute), test, predicates, key: None }
            if predicates.is_empty() =>
        {
            Some((*axis, test))
        }
        _ => None,
    }
}

impl Short<'_> {
    /// The value, or `None` if it needs the evaluator. Nothing was taken from the budget then but
    /// for global variables that had no value yet.
    pub fn eval(&self, ir: &Ir) -> Result<Option<Sequence>> {
        // Counts what the evaluator would take.
        let steps = WorkBudget::unlimited();
        let value = self.value(ir, &steps)?;
        if value.is_some() {
            self.budget.spend(steps.spent())?;
        }
        Ok(value)
    }

    fn node(&self) -> Option<&Node> {
        self.focus.and_then(|f| f.item.as_node())
    }

    fn value(&self, ir: &Ir, steps: &WorkBudget) -> Result<Option<Sequence>> {
        steps.spend(1)?;
        match &ir.kind {
            IrKind::Const(value) => Ok(Some((**value).clone())),
            IrKind::ExternalVar { index, .. } => (self.externals)(*index).map(Some),
            IrKind::ContextItem => Ok(self.focus.map(|f| Sequence::one(f.item.clone()))),
            IrKind::Step { .. } => self.step(ir, steps),
            IrKind::Set(_, a, b) => self.union(a, b, steps),
            IrKind::Compatible(rule, operand) => self.converted(*rule, operand, steps),
            IrKind::CompatibleCompare(op, a, b) => self.comparison(*op, a, b, steps),
            IrKind::Arithmetic(op, a, b) => self.calculation(*op, a, b, steps),
            _ => Ok(None),
        }
        .map_err(|e| e.with_span(ir.span))
    }

    fn step(&self, ir: &Ir, steps: &WorkBudget) -> Result<Option<Sequence>> {
        let (Some((axis, test)), Some(node)) = (plain_step(ir), self.node()) else { return Ok(None) };
        let mut scanned = 0;
        let nodes = node.axis(axis).inspect(|_| scanned += 1).filter(|n| path::matches(test, axis, n));
        let value: Sequence = nodes.map(Item::Node).collect();
        steps.spend_items(scanned)?;
        Ok((value.len() <= self.max_length).then_some(value))
    }

    /// Attributes are in front of children.
    fn union(&self, a: &Ir, b: &Ir, steps: &WorkBudget) -> Result<Option<Sequence>> {
        let (Some((_, first)), Some((_, second)), Some(node)) = (plain_step(a), plain_step(b), self.node()) else {
            return Ok(None);
        };
        let mut scanned = 0;
        let attributes = node.axis(Axis::Attribute).filter(|n| {
            scanned += 1;
            path::matches(first, Axis::Attribute, n)
        });
        let mut nodes: Vec<Item> = attributes.map(Item::Node).collect();
        for child in node.axis(Axis::Child) {
            scanned += 1;
            if path::matches(second, Axis::Child, &child) {
                nodes.push(Item::Node(child));
            }
        }
        steps.spend_items(2 + scanned + nodes.len())?;
        Ok((nodes.len() <= self.max_length).then(|| Sequence::from_vec(nodes)))
    }

    /// The conversions of XPath 1.0 that need no text of other items.
    fn converted(&self, rule: Compatibility, operand: &Ir, steps: &WorkBudget) -> Result<Option<Sequence>> {
        let Some(value) = self.value(operand, steps)? else { return Ok(None) };
        match (rule, value.first()) {
            (Compatibility::First, Some(first)) if value.len() > 1 => Ok(Some(Sequence::one(first.clone()))),
            (Compatibility::First, _) => Ok(Some(value)),
            (Compatibility::Number, Some(first)) => Ok(self.number_of(first, steps)?.map(Sequence::from)),
            _ => Ok(None),
        }
    }

    /// `fn:number` of a number or a node without type.
    fn number_of(&self, item: &Item, steps: &WorkBudget) -> Result<Option<AtomicValue>> {
        let untyped;
        let value = match item {
            Item::Atomic(value) if value.is_numeric() => value,
            Item::Node(node) if self.max_length > 0 && !node.document().is_typed() => {
                untyped = node.untyped_value_within(steps)?;
                &untyped
            }
            _ => return Ok(None),
        };
        steps.spend(1 + atomic_cost(value))?;
        Ok(Some(number(value)))
    }

    /// Comparisons of two single items of which one is a number.
    fn comparison(&self, op: ComparisonOp, a: &Ir, b: &Ir, steps: &WorkBudget) -> Result<Option<Sequence>> {
        let (Some(a), Some(b)) = (self.value(a, steps)?, self.value(b, steps)?) else { return Ok(None) };
        let ([a], [b]) = (a.as_slice(), b.as_slice()) else { return Ok(None) };
        let is_number = |i: &Item| matches!(i, Item::Atomic(a) if a.is_numeric());
        if !is_number(a) && !is_number(b) {
            return Ok(None);
        }
        let (Some(a), Some(b)) = (self.number_of(a, steps)?, self.number_of(b, steps)?) else { return Ok(None) };
        steps.spend(1)?;
        value_compare(&a, &b, op, self.implicit_timezone).map(|holds| Some(Sequence::from(holds)))
    }

    /// Arithmetic with two numbers of the type `xs:double`.
    fn calculation(&self, op: ArithmeticOp, a: &Ir, b: &Ir, steps: &WorkBudget) -> Result<Option<Sequence>> {
        let (Some(a), Some(b)) = (self.value(a, steps)?, self.value(b, steps)?) else { return Ok(None) };
        match (a.as_slice(), b.as_slice()) {
            ([Item::Atomic(a @ AtomicValue::Double(_))], [Item::Atomic(b @ AtomicValue::Double(_))]) => {
                steps.spend(atomic_cost(a) + atomic_cost(b))?;
                arithmetic(op, a, b, self.implicit_timezone).map(|value| Some(Sequence::from(value)))
            }
            _ => Ok(None),
        }
    }
}
