//! Path expressions, axis steps, predicates and node-set operators
//! (XPath 3.1 §3.3, §3.4.2).

use pegnix_xdm::atomic::{ComparisonOp, value_compare};
use pegnix_xdm::node::Axis;
use pegnix_xdm::{AtomicValue, Error, Item, Node, Result, Sequence};

use super::{Evaluator, Focus};
use crate::ast::NodeTest;
use crate::compile::ir::{Ir, IrKind, SetOp};

fn matches(test: &NodeTest, axis: Axis, node: &Node) -> bool {
    let principal = || node.kind() == axis.principal_node_kind();
    match test {
        NodeTest::Kind(k) => k.matches(node),
        NodeTest::AnyName => principal(),
        NodeTest::Name(q) => principal() && node.name() == Some(q),
        NodeTest::Namespace(ns) => principal() && node.name().is_some_and(|n| n.namespace() == ns.as_deref()),
        NodeTest::LocalName(local) => principal() && node.name().is_some_and(|n| n.local_name() == &**local),
    }
}

/// Sorts nodes into document order and removes duplicates.
fn document_order(mut nodes: Vec<Node>) -> Vec<Item> {
    nodes.sort_unstable();
    nodes.dedup();
    nodes.into_iter().map(Item::Node).collect()
}

fn nodes_of(seq: &Sequence, operator: &str) -> Result<Vec<Node>> {
    seq.iter()
        .map(|i| {
            i.as_node()
                .cloned()
                .ok_or_else(|| Error::new("XPTY0004", format!("the operands of '{operator}' must be nodes")))
        })
        .collect()
}

/// `union`, `intersect` and `except`.
pub(super) fn set_operation(op: SetOp, l: &Sequence, r: &Sequence) -> Result<Sequence> {
    let name = match op {
        SetOp::Union => "union",
        SetOp::Intersect => "intersect",
        SetOp::Except => "except",
    };
    let mut left = nodes_of(l, name)?;
    let mut right = nodes_of(r, name)?;
    let result = match op {
        SetOp::Union => {
            left.append(&mut right);
            left
        }
        SetOp::Intersect | SetOp::Except => {
            right.sort_unstable();
            let keep = op == SetOp::Intersect;
            left.into_iter().filter(|n| right.binary_search(n).is_ok() == keep).collect()
        }
    };
    Ok(Sequence::from_vec(document_order(result)))
}

/// For a constant numeric predicate, the position it selects: `Some(Some(k))`
/// for a positive integral value, `Some(None)` for values that select nothing
/// (zero, negative, fractional, NaN), `None` for non-constant predicates.
fn constant_position(predicate: &Ir) -> Option<Option<usize>> {
    let constant = predicate.as_const()?;
    let [Item::Atomic(a)] = constant.as_slice() else {
        return None;
    };
    if !a.is_numeric() {
        return None;
    }
    let f = a.to_f64()?;
    if f >= 1.0 && f.fract() == 0.0 && f < 9.0e15 { Some(Some(f as usize)) } else { Some(None) }
}

/// For a predicate `position() op N` (or `N op position()`) with a numeric
/// constant `N`, the positions it selects as (items to skip, items to
/// take); `None` for other predicates.
fn position_window(predicate: &Ir) -> Option<(usize, Option<usize>)> {
    use crate::compile::ir::IrKind as K;
    let (op, lhs, rhs) = match &predicate.kind {
        K::GeneralCompare(op, l, r) | K::ValueCompare(op, l, r) => (*op, l.as_ref(), r.as_ref()),
        _ => return None,
    };
    let is_position = |ir: &Ir| match &ir.kind {
        K::Call { function, args } => {
            args.is_empty()
                && function.name().namespace() == Some(pegnix_xdm::namespaces::FN)
                && function.name().local_name() == "position"
        }
        _ => false,
    };
    let constant = |ir: &Ir| -> Option<f64> {
        match ir.as_const()?.as_slice() {
            [Item::Atomic(a)] if a.is_numeric() => a.to_f64().filter(|f| !f.is_nan()),
            _ => None,
        }
    };
    let (op, n) = if is_position(lhs) {
        (op, constant(rhs)?)
    } else if is_position(rhs) {
        (op.swapped(), constant(lhs)?)
    } else {
        return None;
    };
    let clamp = |f: f64| f.clamp(0.0, 9.0e15) as usize;
    Some(match op {
        ComparisonOp::Eq => {
            if n >= 1.0 && n.fract() == 0.0 && n < 9.0e15 {
                (n as usize - 1, Some(1))
            } else {
                (0, Some(0))
            }
        }
        ComparisonOp::Lt => (0, Some(clamp(n.ceil() - 1.0))),
        ComparisonOp::Le => (0, Some(clamp(n.floor()))),
        ComparisonOp::Gt => (clamp(n.floor()), None),
        ComparisonOp::Ge => (clamp(n.ceil() - 1.0), None),
        ComparisonOp::Ne => return None,
    })
}

impl Evaluator<'_> {
    /// Whether `ir` yields at least one item, decided without building the
    /// whole sequence when `ir` is a path of axis steps whose predicates do
    /// not depend on positions: the first match ends the search. `None`
    /// when the shortcut does not apply (the caller evaluates normally, so
    /// errors are reported as usual).
    pub(super) fn nonempty_path(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<Option<bool>> {
        self.visit_path(ir, focus, &mut |_, _| Ok(true))
    }

    /// Visits the nodes selected by a path of position-independent axis
    /// steps, depth first (not in document order, possibly repeating a
    /// node), until `stop` returns true. Returns whether it stopped, or
    /// `None` when `ir` is not such a path.
    pub(super) fn visit_path(
        &mut self,
        ir: &Ir,
        focus: Option<&Focus>,
        stop: &mut dyn FnMut(&mut Self, &Node) -> Result<bool>,
    ) -> Result<Option<bool>> {
        // Flatten `a/b/c` into a head expression and the axis steps after it.
        let mut steps: Vec<&Ir> = Vec::new();
        let mut current = ir;
        let mut tail: Vec<&Ir> = Vec::new();
        while let IrKind::Path { lhs, rhs } = &current.kind {
            tail.push(rhs);
            current = lhs;
        }
        // `tail` holds right operands from the outside in; a right operand
        // may itself be a path of steps.
        let head = current;
        for rhs in tail.into_iter().rev() {
            if !Self::flatten_steps(rhs, &mut steps) {
                return Ok(None);
            }
        }
        let usable = |s: &&Ir| match &s.kind {
            IrKind::Step { predicates, .. } => predicates.iter().all(crate::compile::infer::position_independent),
            _ => false,
        };
        if !steps.iter().all(usable) {
            return Ok(None);
        }
        if let IrKind::Step { .. } = head.kind {
            if !usable(&head) {
                return Ok(None);
            }
            let Some(node) = focus.and_then(|f| f.item.as_node()).cloned() else {
                return Ok(None);
            };
            let mut all = vec![head];
            all.extend(steps);
            return self.visit_steps(&all, &node, stop).map(Some);
        }
        if steps.is_empty() {
            return Ok(None);
        }
        let input = self.eval(head, focus)?;
        if input.iter().any(|i| i.as_node().is_none()) {
            return Ok(None);
        }
        for item in input.iter() {
            if let Some(node) = item.as_node() {
                if self.visit_steps(&steps, node, stop)? {
                    return Ok(Some(true));
                }
            }
        }
        Ok(Some(false))
    }

    /// Appends the axis steps of a step path; false if it contains anything
    /// else.
    fn flatten_steps<'i>(ir: &'i Ir, out: &mut Vec<&'i Ir>) -> bool {
        match &ir.kind {
            IrKind::Step { .. } => {
                out.push(ir);
                true
            }
            IrKind::Path { lhs, rhs } => Self::flatten_steps(lhs, out) && Self::flatten_steps(rhs, out),
            _ => false,
        }
    }

    /// Applies `steps` (position-independent axis steps) from `node`
    /// depth first, calling `stop` on every node reached by the last step.
    fn visit_steps(
        &mut self,
        steps: &[&Ir],
        node: &Node,
        stop: &mut dyn FnMut(&mut Self, &Node) -> Result<bool>,
    ) -> Result<bool> {
        let Some((first, rest)) = steps.split_first() else {
            return stop(self, node);
        };
        if self.guard.exhausted() {
            return Err(Error::dynamic_limit("path expression is nested too deeply"));
        }
        let IrKind::Step { axis, test, predicates } = &first.kind else {
            return Ok(false);
        };
        for candidate in node.axis(*axis).filter(|n| matches(test, *axis, n)) {
            let candidate_focus = Focus { item: Item::Node(candidate.clone()), position: 1, size: 1 };
            let mut selected = true;
            for predicate in predicates {
                if !self.eval(predicate, Some(&candidate_focus))?.effective_boolean_value()? {
                    selected = false;
                    break;
                }
            }
            if selected && self.visit_steps(rest, &candidate, stop)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether a predicate value selects the item at `position` (§3.2.1):
    /// a single numeric value is compared with the position, anything else
    /// is converted to its effective boolean value.
    fn predicate_truth(value: &Sequence, position: usize) -> Result<bool> {
        if let [Item::Atomic(a)] = value.as_slice() {
            if a.is_numeric() {
                return value_compare(a, &AtomicValue::from(position), ComparisonOp::Eq, 0);
            }
        }
        value.effective_boolean_value()
    }

    /// Applies one predicate to `items`, whose order defines the positions.
    pub(super) fn apply_predicate(&mut self, items: Vec<Item>, predicate: &Ir) -> Result<Vec<Item>> {
        // Fast path for constant numeric predicates such as `[1]`.
        if let Some(constant) = predicate.as_const() {
            if let [Item::Atomic(a)] = constant.as_slice() {
                if a.is_numeric() {
                    let index = items.len();
                    let selected = (1..=index).find(|p| Self::predicate_truth(constant, *p).unwrap_or(false));
                    return Ok(selected.and_then(|p| items.into_iter().nth(p - 1)).into_iter().collect());
                }
            }
        }
        let size = items.len();
        let mut out = Vec::new();
        for (i, item) in items.into_iter().enumerate() {
            let focus = Focus { item, position: i + 1, size };
            let value = self.eval(predicate, Some(&focus))?;
            if Self::predicate_truth(&value, i + 1)? {
                out.push(focus.item);
            }
        }
        Ok(out)
    }

    pub(super) fn step(
        &mut self,
        axis: Axis,
        test: &NodeTest,
        predicates: &[Ir],
        focus: Option<&Focus>,
    ) -> Result<Sequence> {
        let focus = focus.ok_or_else(|| Error::new("XPDY0002", "the context item for an axis step is absent"))?;
        let node = focus
            .item
            .as_node()
            .ok_or_else(|| Error::new("XPTY0020", "the context item for an axis step is not a node"))?;
        // Nodes are collected in axis order so that predicate positions are
        // relative to the axis direction (e.g. `ancestor::*[1]` is the parent).
        let mut matching = node.axis(axis).filter(|n| matches(test, axis, n));
        // A leading constant positional predicate such as `[1]` selects one
        // node without materializing the whole axis.
        let first = predicates.split_first().and_then(|(p, rest)| Some((constant_position(p)?, rest)));
        // A leading `[position() < N]` (and similar) slices the axis.
        let window = predicates.split_first().and_then(|(p, rest)| Some((position_window(p)?, rest)));
        let (mut items, remaining): (Vec<Item>, &[Ir]) = match (first, window) {
            (Some((position, rest)), _) => {
                (position.and_then(|k| matching.nth(k - 1)).map(Item::Node).into_iter().collect(), rest)
            }
            (None, Some(((skip, take), rest))) => {
                let slice = matching.skip(skip).map(Item::Node);
                (
                    match take {
                        Some(n) => slice.take(n).collect(),
                        None => slice.collect(),
                    },
                    rest,
                )
            }
            (None, None) => (matching.map(Item::Node).collect(), predicates),
        };
        self.check_length(items.len())?;
        for predicate in remaining {
            items = self.apply_predicate(items, predicate)?;
        }
        // The result of an axis step is in document order.
        if axis.is_reverse() {
            items.reverse();
        }
        Ok(Sequence::from_vec(items))
    }

    /// `E1/E2` (§3.3.1.1).
    pub(super) fn path(&mut self, lhs: &Ir, rhs: &Ir, focus: Option<&Focus>) -> Result<Sequence> {
        let input = self.eval(lhs, focus)?;
        let size = input.len();
        let mut nodes = Vec::new();
        let mut atomics = Vec::new();
        for (i, item) in input.iter().enumerate() {
            if item.as_node().is_none() {
                return Err(Error::new("XPTY0019", "the left-hand side of '/' must contain only nodes"));
            }
            let f = Focus { item: item.clone(), position: i + 1, size };
            let result = self.eval(rhs, Some(&f))?;
            if size == 1 {
                // A single context node: the right operand's own result
                // order is kept if it consists solely of nodes from a step.
                if result.iter().all(|r| r.as_node().is_some()) && matches!(rhs.kind, IrKind::Step { .. }) {
                    return Ok(result);
                }
            }
            for r in result.iter() {
                // Non-node results (atomic values and function items).
                match r {
                    Item::Node(n) => nodes.push(n.clone()),
                    _ => atomics.push(r.clone()),
                }
            }
            self.check_length(nodes.len() + atomics.len())?;
        }
        match (nodes.is_empty(), atomics.is_empty()) {
            (_, true) => Ok(Sequence::from_vec(document_order(nodes))),
            (true, false) => Ok(Sequence::from_vec(atomics)),
            (false, false) => Err(Error::new("XPTY0018", "the result of a path step mixes nodes and atomic values")),
        }
    }
}
