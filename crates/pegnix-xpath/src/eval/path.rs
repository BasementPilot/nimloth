//! Path expressions, axis steps, predicates and node-set operators
//! (XPath 3.1 §3.3, §3.4.2).

use pegnix_xdm::atomic::{ComparisonOp, value_compare};
use pegnix_xdm::node::Axis;
use pegnix_xdm::{AtomicValue, Error, Item, Node, Result, Sequence};

use super::{Evaluator, Focus};
use crate::ast::NodeTest;
use crate::compile::ir::{Ir, SetOp};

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

impl Evaluator<'_> {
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
        let (mut items, remaining): (Vec<Item>, &[Ir]) = match first {
            Some((position, rest)) => {
                (position.and_then(|k| matching.nth(k - 1)).map(Item::Node).into_iter().collect(), rest)
            }
            None => (matching.map(Item::Node).collect(), predicates),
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
                if result.iter().all(|r| r.as_node().is_some())
                    && matches!(rhs.kind, crate::compile::ir::IrKind::Step { .. })
                {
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
