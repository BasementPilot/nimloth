//! Path expressions, axis steps, predicates and node-set operators
//! (XPath 3.1 §3.3, §3.4.2).

use nimloth_xdm::atomic::{ComparisonOp, value_compare};
use nimloth_xdm::budget::atomic_cost;
use nimloth_xdm::node::{Axis, AxisIter};
use nimloth_xdm::types::KindTest;
use nimloth_xdm::{AtomicValue, Error, Item, Node, NodeKind, Result, Sequence};

use super::places::{Places, selection};
use super::{Evaluator, Focus, index};
use crate::ast::NodeTest;
use crate::compile::ir::{Ir, IrKind, SetOp, StepKey};

pub(crate) fn matches(test: &NodeTest, axis: Axis, node: &Node) -> bool {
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
pub(super) fn document_order(mut nodes: Vec<Node>) -> Vec<Item> {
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

/// The union of nodes that are in document order, all those of one operand before those of
/// the other, such as `@* | node()`.
fn union_of_ordered(l: &[Item], r: &[Item]) -> Option<Sequence> {
    let is_before = |a: &Item, b: &Item| matches!((a, b), (Item::Node(a), Item::Node(b)) if a < b);
    let in_order = |items: &[Item]| {
        items.iter().all(|i| i.as_node().is_some()) && items.windows(2).all(|w| is_before(&w[0], &w[1]))
    };
    if !in_order(l) || !in_order(r) {
        return None;
    }
    let (first, second) = match (l.first(), l.last(), r.first(), r.last()) {
        (Some(_), Some(end), Some(start), Some(_)) if is_before(end, start) => (l, r),
        (Some(start), Some(_), Some(_), Some(end)) if is_before(end, start) => (r, l),
        (Some(_), Some(_), Some(_), Some(_)) => return None,
        _ => (l, r),
    };
    Some(first.iter().chain(second).cloned().collect())
}

/// `union`, `intersect` and `except`.
pub(super) fn set_operation(op: SetOp, l: &Sequence, r: &Sequence) -> Result<Sequence> {
    let name = match op {
        SetOp::Union => "union",
        SetOp::Intersect => "intersect",
        SetOp::Except => "except",
    };
    if let (SetOp::Union, Some(joined)) = (&op, union_of_ordered(l.as_slice(), r.as_slice())) {
        return Ok(joined);
    }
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

/// A numeric value as `f64`, unless rounding made an integer of a number
/// that is none.
pub(super) fn exact_enough(a: &AtomicValue) -> Option<f64> {
    let f = a.to_f64()?;
    if !matches!(a.plain(), AtomicValue::Decimal(_)) {
        return Some(f);
    }
    let rounded = f.fract() == 0.0 && f.abs() < 9.0e15 && {
        let integer = AtomicValue::from(f as i64);
        !value_compare(a, &integer, ComparisonOp::Eq, 0).unwrap_or(false)
    };
    (!rounded).then_some(f)
}

/// The position that a predicate with a numeric value selects: `Some(None)`
/// for values that select nothing (zero, negative, fractional, NaN), `None`
/// if the value is not a number.
pub(super) fn selected_position(value: &Sequence) -> Option<Option<usize>> {
    // No sequence in memory has positions that do not fit.
    Some(selected_place(value)?.and_then(|position| usize::try_from(position).ok()))
}

/// The position that a number is, if it is one.
pub(super) fn usize_position(number: &AtomicValue) -> Option<usize> {
    number.to_position().and_then(|position| usize::try_from(position).ok())
}

/// The same for ranges, which can be longer than what fits in memory.
pub(super) fn selected_place(value: &Sequence) -> Option<Option<i128>> {
    let [Item::Atomic(a)] = value.as_slice() else {
        return None;
    };
    if !a.is_numeric() {
        return None;
    }
    Some(a.to_position())
}

/// The variable of a predicate such as `[$i]` or `[position() = $i]`. Both select a position if its
/// value is a number.
pub(super) fn position_variable(predicate: &Ir) -> Option<&Ir> {
    let is_variable = |ir: &Ir| matches!(ir.kind, IrKind::LocalVar { .. } | IrKind::ExternalVar { .. });
    match &predicate.kind {
        IrKind::GeneralCompare(ComparisonOp::Eq, a, b)
        | IrKind::ValueCompare(ComparisonOp::Eq, a, b)
        | IrKind::CompatibleCompare(ComparisonOp::Eq, a, b) => {
            if is_position(a) && is_variable(b) {
                Some(b)
            } else {
                (is_position(b) && is_variable(a)).then_some(a)
            }
        }
        _ => is_variable(predicate).then_some(predicate),
    }
}

/// Whether the expression is `position()`.
pub(super) fn is_position(ir: &Ir) -> bool {
    is_call_without_arguments(ir, "position")
}

/// Whether the expression is `last()`.
pub(super) fn is_last(ir: &Ir) -> bool {
    is_call_without_arguments(ir, "last")
}

fn is_call_without_arguments(ir: &Ir, name: &str) -> bool {
    match &ir.kind {
        IrKind::Call { function, args } => {
            args.is_empty()
                && function.name().namespace() == Some(nimloth_xdm::namespaces::FN)
                && function.name().local_name() == name
        }
        _ => false,
    }
}

/// [`selected_position`] of a constant predicate.
pub(super) fn constant_position(predicate: &Ir) -> Option<Option<usize>> {
    selected_position(predicate.as_const()?)
}

/// For a predicate `position() op N` (or `N op position()`) with a numeric
/// constant `N`, the positions it selects as (items to skip, items to
/// take); `None` for other predicates.
pub(super) fn position_window(predicate: &Ir) -> Option<(usize, Option<usize>)> {
    use crate::compile::ir::IrKind as K;
    let (op, lhs, rhs) = match &predicate.kind {
        K::GeneralCompare(op, l, r) | K::ValueCompare(op, l, r) => (*op, l.as_ref(), r.as_ref()),
        _ => return None,
    };
    let constant = |ir: &Ir| -> Option<f64> {
        match ir.as_const()?.as_slice() {
            // A long number would be converted each time.
            [Item::Atomic(a)] if a.is_numeric() && atomic_cost(a) == 0 => exact_enough(a).filter(|f| !f.is_nan()),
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
            if n >= 1.0 && n.fract() == 0.0 && n < 9.0e15 && n <= usize::MAX as f64 {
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

/// Whether a predicate selects a place, or those up to or from one, and says so without being evaluated.
fn is_place(predicate: &Ir) -> bool {
    constant_position(predicate).is_some()
        || position_variable(predicate).is_some()
        || position_window(predicate).is_some()
}

/// The same for predicates with a value that has to be calculated once.
fn is_calculated_place(predicate: &Ir) -> bool {
    selection(predicate).is_some_and(|selection| !selection.needs_size)
}

/// Whether a predicate is a constant position or a limit for positions, which
/// [`needed_prefix`] and the evaluation of filters treat on their own.
pub(super) fn selects_position(predicate: &Ir) -> bool {
    constant_position(predicate).is_some()
        || position_window(predicate).is_some()
        || matches!(predicate.kind, IrKind::LocalVar { .. })
}

/// How many leading items decide a positional predicate with a constant
/// bound, if it does not need the whole sequence.
pub(super) fn needed_prefix(predicate: &Ir) -> Option<usize> {
    match constant_position(predicate) {
        Some(position) => position,
        None => {
            let (skip, take) = position_window(predicate)?;
            take.map(|t| skip.saturating_add(t)).filter(|n| *n > 0)
        }
    }
}

/// What a visit of a path guarantees about the visited nodes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Visit {
    /// Nothing: enough to find out whether there is a node.
    Any,
    /// Every node is visited once, in any order.
    Distinct,
    /// Every node is visited once, in document order.
    Ordered,
}

enum Visited {
    Done,
    Stopped,
    Unsuitable,
}

fn step_axis(ir: &Ir) -> Option<Axis> {
    match &ir.kind {
        IrKind::Step { axis, .. } => Some(*axis),
        _ => None,
    }
}

fn descends(ir: &Ir) -> bool {
    matches!(step_axis(ir), Some(Axis::Descendant | Axis::DescendantOrSelf))
}

/// The steps after those at the start that lead from one node to others of which each is there once, whatever the
/// axis: `..` any number of times, then one more.
fn after_single_node<'s, 'i>(mut steps: &'s [&'i Ir]) -> &'s [&'i Ir] {
    while let Some((first, rest)) = steps.split_first() {
        steps = rest;
        if !matches!(step_axis(first), Some(Axis::SelfAxis | Axis::Parent)) {
            break;
        }
    }
    steps
}

/// Whether `visit_steps` can keep the guarantees of `mode` for these steps
/// without repeating work: predicates must not depend on positions, and
/// every step but the last must go down the tree. The first ones need not if
/// only the existence of a node matters.
fn suitable_steps(steps: &[&Ir], mode: Visit) -> bool {
    let position_independent = |s: &&Ir| match &s.kind {
        IrKind::Step { predicates, .. } => predicates.iter().all(crate::compile::infer::position_independent),
        _ => false,
    };
    let Some((last, init)) = steps.split_last() else {
        return false;
    };
    let below = if mode == Visit::Any { after_single_node(init) } else { init };
    if !steps.iter().all(position_independent)
        || !below.iter().all(|s| descends(s) || step_axis(s) == Some(Axis::Child))
    {
        return false;
    }
    match step_axis(last) {
        Some(Axis::Child | Axis::Descendant | Axis::DescendantOrSelf | Axis::Attribute | Axis::SelfAxis) => true,
        // Other axes can reach a node from several contexts.
        Some(axis) => match mode {
            Visit::Any => true,
            Visit::Distinct => init.is_empty(),
            Visit::Ordered => init.is_empty() && !axis.is_reverse(),
        },
        None => false,
    }
}

/// The nodes of a step from a list of the document, if it has one for the step and it is worth it.
pub(super) fn named_nodes(node: &Node, axis: Axis, test: &NodeTest) -> Option<AxisIter> {
    match (axis, test) {
        (Axis::Descendant | Axis::DescendantOrSelf, NodeTest::Name(name)) => node.named_descendants(axis, name),
        _ => None,
    }
}

/// Whether a step is `descendant-or-self::node()`.
fn is_all_nodes(step: &Ir) -> bool {
    match &step.kind {
        IrKind::Step { axis: Axis::DescendantOrSelf, test, predicates, .. } => {
            predicates.is_empty() && matches!(**test, NodeTest::Kind(KindTest::AnyNode))
        }
        _ => false,
    }
}

/// The attributes of a path that ends with `//@name`, from a list of the document, and their predicates.
fn attributes_below<'i>(first: &Ir, rest: &[&'i Ir], node: &Node) -> Option<(AxisIter, &'i [Ir])> {
    let [last] = rest else { return None };
    let IrKind::Step { axis: Axis::Attribute, test, predicates, .. } = &last.kind else { return None };
    match &**test {
        NodeTest::Name(name) if is_all_nodes(first) => {
            Some((node.named_descendants(Axis::Attribute, name)?, predicates))
        }
        _ => None,
    }
}

/// See [`Evaluator::places_behind`].
type PlacesBehind<'p> = (&'p [Ir], Places, usize, &'p [Ir]);

impl<'a> Evaluator<'a> {
    /// Whether `ir` yields at least one item, decided without building the
    /// whole sequence when `ir` is a path of axis steps whose predicates do
    /// not depend on positions: the first match ends the search. `None`
    /// when the shortcut does not apply (the caller evaluates normally, so
    /// errors are reported as usual).
    pub(crate) fn nonempty_path(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<Option<bool>> {
        self.visit_path(ir, focus, Visit::Any, &mut |_, _| Ok(true))
    }

    /// The first `limit` nodes of a path in document order, without
    /// evaluating the rest of it; `None` when the shortcut does not apply.
    pub(super) fn first_nodes(&mut self, ir: &Ir, focus: Option<&Focus>, limit: usize) -> Result<Option<Vec<Item>>> {
        let mut out = Vec::new();
        if limit == 0 {
            return Ok(None);
        }
        let visited = self.visit_path(ir, focus, Visit::Ordered, &mut |ev, node| {
            out.push(Item::Node(node.clone()));
            ev.check_length(out.len())?;
            Ok(out.len() >= limit)
        })?;
        Ok(visited.map(|_| out))
    }

    /// Visits the nodes selected by a path of position-independent axis
    /// steps until `stop` returns true, with the guarantees of `mode`.
    /// Returns whether it stopped, or `None` when the path is not suitable
    /// (nodes may already have been visited then; the caller starts over
    /// with the general evaluation).
    pub(super) fn visit_path(
        &mut self,
        ir: &Ir,
        focus: Option<&Focus>,
        mode: Visit,
        stop: &mut dyn FnMut(&mut Self, &Node) -> Result<bool>,
    ) -> Result<Option<bool>> {
        if let Some(stopped) = self.read_path(ir, focus, stop)? {
            return Ok(Some(stopped));
        }
        // Flatten `a/b/c` into a head expression and the axis steps after it.
        let mut current = ir;
        let mut tail: Vec<&Ir> = Vec::new();
        let mut found = None;
        let mut known = None;
        while let IrKind::Path { lhs, rhs } = &current.kind {
            if let Some(origin) = self.origin_of_path(lhs, rhs, focus)? {
                found = self.nodes_of_path(&origin, lhs, rhs, focus)?;
                if found.is_some() {
                    break;
                }
                known = Some(origin);
            }
            tail.push(rhs);
            current = lhs;
        }
        if let Some(nodes) = found.take_if(|_| tail.is_empty()) {
            for node in nodes.nodes() {
                if stop(self, &node)? {
                    return Ok(Some(true));
                }
            }
            return Ok(Some(false));
        }
        let head = current;
        let head_is_step = found.is_none() && matches!(head.kind, IrKind::Step { .. });
        let mut steps: Vec<&Ir> = if head_is_step { vec![head] } else { Vec::new() };
        // `tail` holds right operands from the outside in; a right operand
        // may itself be a path of steps.
        for rhs in tail.into_iter().rev() {
            if !Self::flatten_steps(rhs, &mut steps) {
                return Ok(None);
            }
        }
        if !suitable_steps(&steps, mode) {
            return Ok(None);
        }
        let contexts: Vec<Node> = if let Some(nodes) = found {
            if nodes.most() > 1 && mode != Visit::Any {
                return Ok(None);
            }
            nodes.nodes().collect()
        } else if head_is_step {
            match focus.and_then(|f| f.item.as_node()) {
                Some(node) => vec![node.clone()],
                None => return Ok(None),
            }
        } else {
            // Evaluating another head twice (here and in the fallback)
            // must not repeat work or create new nodes.
            if !matches!(
                head.kind,
                IrKind::Root | IrKind::ContextItem | IrKind::LocalVar { .. } | IrKind::ExternalVar { .. }
            ) {
                return Ok(None);
            }
            let input = self.eval(head, focus)?;
            match input.iter().map(|i| i.as_node().cloned()).collect::<Option<Vec<Node>>>() {
                Some(nodes) if nodes.len() <= 1 || mode == Visit::Any => nodes,
                _ => return Ok(None),
            }
        };
        let before = self.env.budget.spent();
        let mut result = Some(false);
        for node in &contexts {
            result = match self.visit_steps(&steps, node, mode, stop)? {
                Visited::Stopped => Some(true),
                Visited::Unsuitable => None,
                Visited::Done => continue,
            };
            break;
        }
        if result.is_some() {
            self.note_work(known, self.env.budget.spent() - before);
        }
        Ok(result)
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

    /// Whether a node reached by a step satisfies its predicates.
    pub(super) fn selected(&mut self, node: &Node, predicates: &[Ir]) -> Result<bool> {
        if predicates.is_empty() {
            return Ok(true);
        }
        let focus = Focus { item: Item::Node(node.clone()), position: 1, size: 1 };
        for predicate in predicates {
            if !self.ebv(predicate, Some(&focus))? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Applies `steps` from `node`, calling `stop` on every node reached by
    /// the last step.
    ///
    /// The nodes of one step come in document order and without
    /// repetitions because (1) a node inside an already visited node is
    /// skipped before a descendant step (its descendants were visited), and
    /// (2) a child step after nested nodes, whose children would interleave,
    /// makes the path unsuitable where order matters.
    fn visit_steps(
        &mut self,
        steps: &[&Ir],
        node: &Node,
        mode: Visit,
        stop: &mut dyn FnMut(&mut Self, &Node) -> Result<bool>,
    ) -> Result<Visited> {
        let Some((first, rest)) = steps.split_first() else {
            return Ok(if stop(self, node)? { Visited::Stopped } else { Visited::Done });
        };
        if self.guard.exhausted() {
            return Err(Error::dynamic_limit_of(nimloth_xdm::LimitKind::Depth, "path expression is nested too deeply"));
        }
        let IrKind::Step { axis, test, predicates, key } = &first.kind else {
            return Ok(Visited::Unsuitable);
        };
        let next_descends = rest.first().is_some_and(|s| descends(s));
        // Children of nested nodes are out of order; that matters for an
        // ordered visit and for skipping nested nodes in a later step.
        let no_nesting = !next_descends
            && rest.first().is_some_and(|s| step_axis(s) == Some(Axis::Child))
            && descends(first)
            && (mode == Visit::Ordered || rest.iter().skip(1).any(|s| descends(s)));
        if no_nesting && self.nested_contexts {
            return Ok(Visited::Unsuitable);
        }
        if let Some((attributes, predicates)) = attributes_below(first, rest, node) {
            return self.visit_attributes(attributes, predicates, stop);
        }
        let keyed = match key {
            Some(key) => self.keyed_nodes(key, node, *axis, test, predicates, mode == Visit::Any && rest.is_empty())?,
            None => None,
        };
        let is_keyed = keyed.is_some();
        // Those of the index satisfy the first predicate.
        let predicates = predicates.get(usize::from(is_keyed)..).unwrap_or_default();
        let mut keyed = keyed.into_iter().flat_map(index::Found::nodes);
        let named = if is_keyed { None } else { named_nodes(node, *axis, test) };
        let is_listed = is_keyed || named.is_some();
        let mut others = match named {
            None if !is_keyed => Some(node.axis_within(*axis, self.env.budget)?),
            named => named,
        };
        let mut previous: Option<Node> = None;
        let mut scanned = 0;
        loop {
            let Some(candidate) = (match &mut others {
                Some(others) => others.next(),
                None => keyed.next(),
            }) else {
                break;
            };
            self.spend(1)?;
            scanned += 1;
            if scanned == index::MIN_LENGTH && !is_keyed {
                self.note_step(key.as_ref(), node, *axis, scanned);
            }
            if !is_listed && !matches(test, *axis, &candidate) {
                continue;
            }
            if next_descends && previous.as_ref().is_some_and(|p| p.is_ancestor_of(&candidate)) {
                continue;
            }
            if !self.selected(&candidate, predicates)? {
                continue;
            }
            if no_nesting {
                // Look one node ahead: in document order, a node inside
                // `p` would come right after it.
                if let Some(p) = previous.replace(candidate.clone()) {
                    if p.is_ancestor_of(&candidate) {
                        self.nested_contexts = true;
                        return Ok(Visited::Unsuitable);
                    }
                    match self.visit_steps(rest, &p, mode, stop)? {
                        Visited::Done => {}
                        other => return Ok(other),
                    }
                }
                continue;
            }
            match self.visit_steps(rest, &candidate, mode, stop)? {
                Visited::Done => {}
                other => return Ok(other),
            }
            if next_descends {
                previous = Some(candidate);
            }
        }
        match previous {
            Some(last) if no_nesting => self.visit_steps(rest, &last, mode, stop),
            _ => Ok(Visited::Done),
        }
    }

    /// Visits attributes that satisfy predicates.
    #[inline(never)]
    fn visit_attributes(
        &mut self,
        attributes: AxisIter,
        predicates: &[Ir],
        stop: &mut dyn FnMut(&mut Self, &Node) -> Result<bool>,
    ) -> Result<Visited> {
        for attribute in attributes {
            self.spend(1)?;
            if self.selected(&attribute, predicates)? && stop(self, &attribute)? {
                return Ok(Visited::Stopped);
            }
        }
        Ok(Visited::Done)
    }

    /// The nodes of `start//@name`, if the start is a single node that is found without effort.
    #[inline(never)]
    fn attributes_of_path(&mut self, lhs: &Ir, rhs: &Ir, focus: Option<&Focus>) -> Result<Option<Sequence>> {
        let IrKind::Step { axis: Axis::Attribute, predicates, .. } = &rhs.kind else { return Ok(None) };
        let (start, step) = match &lhs.kind {
            IrKind::Path { lhs: start, rhs: step } => (Some(start), step.as_ref()),
            _ => (None, lhs),
        };
        if !predicates.is_empty() || !is_all_nodes(step) {
            return Ok(None);
        }
        let here = focus.and_then(|f| f.item.as_node());
        let node = match start.map(|start| &start.kind) {
            None | Some(IrKind::ContextItem) => here.cloned(),
            // Without a document at the root, `/` is an error.
            Some(IrKind::Root) => here.map(Node::root).filter(|root| root.kind() == NodeKind::Document),
            Some(_) => None,
        };
        let Some((attributes, _)) = node.and_then(|node| attributes_below(step, &[rhs], &node)) else {
            return Ok(None);
        };
        let found: Sequence = attributes.map(Item::Node).collect();
        self.spend(found.len())?;
        self.check_length(found.len())?;
        Ok(Some(found))
    }

    /// Whether a predicate value selects the item at `position` (§3.2.1):
    /// a single numeric value is compared with the position, anything else
    /// is converted to its effective boolean value.
    pub(super) fn predicate_truth(value: &Sequence, position: usize) -> Result<bool> {
        if let [Item::Atomic(a)] = value.as_slice() {
            if a.is_numeric() {
                return Ok(a.to_position().is_some_and(|place| usize::try_from(place) == Ok(position)));
            }
        }
        value.effective_boolean_value()
    }

    /// Whether a predicate selects the item of the focus. Of a path, the first node is enough.
    pub(super) fn holds(&mut self, predicate: &Ir, focus: &Focus) -> Result<bool> {
        if matches!(predicate.kind, IrKind::Step { .. } | IrKind::Path { .. }) {
            if let Some(nonempty) = self.nonempty_path(predicate, Some(focus))? {
                return Ok(nonempty);
            }
        }
        let value = self.eval(predicate, Some(focus))?;
        Self::predicate_truth(&value, focus.position)
    }

    /// The position that a variable selects. Errors are for the predicate to raise, which is not evaluated without
    /// items.
    #[inline(never)]
    pub(super) fn position_in(&mut self, variable: &Ir) -> Result<Option<Option<usize>>> {
        match self.eval(variable, None) {
            Err(e) if e.category() == nimloth_xdm::ErrorCategory::Limit => Err(e),
            Err(_) => Ok(None),
            Ok(value) => Ok(selected_position(&value)),
        }
    }

    /// Applies one predicate to `items`, whose order defines the positions.
    pub(super) fn apply_predicate(&mut self, items: Vec<Item>, predicate: &Ir) -> Result<Vec<Item>> {
        if matches!(predicate.kind, IrKind::Hint(_)) {
            return Ok(items);
        }
        // Fast path for constant numeric predicates such as `[1]`.
        if let Some(constant) = predicate.as_const() {
            if let Some(position) = selected_position(constant) {
                return Ok(position.and_then(|p| items.into_iter().nth(p - 1)).into_iter().collect());
            }
        }
        let size = items.len();
        if let Some(selection) = selection(predicate).filter(|_| size > 1 && position_window(predicate).is_none()) {
            let first = items.first().map(|item| Focus { item: item.clone(), position: 1, size });
            if let Some(places) = self.places(&selection, first.as_ref())? {
                return places.of(items);
            }
        }
        let mut out = Vec::new();
        for (i, item) in items.into_iter().enumerate() {
            let focus = Focus { item, position: i + 1, size };
            if self.holds(predicate, &focus)? {
                out.push(focus.item);
            }
        }
        Ok(out)
    }

    #[inline(never)]
    pub(super) fn step(
        &mut self,
        axis: Axis,
        test: &NodeTest,
        predicates: &[Ir],
        key: Option<&StepKey>,
        focus: Option<&Focus>,
    ) -> Result<Sequence> {
        let focus = focus.ok_or_else(|| Error::new("XPDY0002", "the context item for an axis step is absent"))?;
        let node = focus
            .item
            .as_node()
            .ok_or_else(|| Error::new("XPTY0020", "the context item for an axis step is not a node"))?;
        if let Some(key) = key {
            if let Some(nodes) = self.keyed_nodes(key, node, axis, test, predicates, false)? {
                self.spend(nodes.most())?;
                let mut items: Vec<Item> = nodes.collect();
                // Positions count in the direction of the axis.
                let turned = axis.is_reverse() && predicates.len() > 1;
                if turned {
                    items.reverse();
                }
                for predicate in predicates.iter().skip(1) {
                    items = self.apply_predicate(items, predicate)?;
                }
                if turned {
                    items.reverse();
                }
                return Ok(Sequence::from_vec(items));
            }
        }
        // Nodes are collected in axis order so that predicate positions are
        // relative to the axis direction (e.g. `ancestor::*[1]` is the parent).
        // A leading predicate that selects places, such as `[1]` or `[position() < $i]`, is known
        // without materializing the whole axis.
        let mut first = None;
        if let Some((predicate, rest)) = predicates.split_first().filter(|_| self.env.documents.has_lists(axis)) {
            if is_place(predicate) {
                first = self.places_on_axis(predicate)?.map(|places| (places, rest));
            }
            if let Some((Places::One(Some(position)), rest)) = first {
                if let Some(found) = self.nth_with(node, axis, test, position, rest)? {
                    return Ok(found);
                }
            }
        }
        let mut scanned = 0;
        let named = named_nodes(node, axis, test);
        let is_named = named.is_some();
        let candidates = match named {
            Some(nodes) => nodes,
            None => node.axis_within(axis, self.env.budget)?,
        };
        let mut matching = candidates.filter(|n| {
            scanned += 1;
            is_named || matches(test, axis, n)
        });
        // Predicates only matter if there is a node: most of those that `//a[1]` goes through have none.
        let mut head = None;
        if let Some((predicate, rest)) = predicates.split_first() {
            head = matching.next();
            if head.is_none() {
                self.spend(scanned)?;
                self.note_step(key, node, axis, scanned);
                return Ok(Sequence::empty());
            }
            if first.is_none() && (is_place(predicate) || is_calculated_place(predicate)) {
                first = self.places_on_axis(predicate)?.map(|places| (places, rest));
            }
        }
        // `[position() > $i][1]` is one place.
        while let Some((places @ Places::Range(..), rest)) = &first {
            let Some((next, rest)) = rest.split_first().filter(|(p, _)| is_place(p) || is_calculated_place(p)) else {
                break;
            };
            let Some(places) = self.places_on_axis(next)?.and_then(|next| places.then(&next)) else { break };
            first = Some((places, rest));
        }
        if let Some((Places::One(Some(position)), rest)) = first {
            if let Some(found) = self.nth_with(node, axis, test, position, rest)? {
                return Ok(found);
            }
        }
        let mut matching = head.into_iter().chain(matching.by_ref());
        let (mut items, remaining): (Vec<Item>, &[Ir]) = match first {
            // Without other predicates the nodes are the result.
            Some((Places::One(position), [])) => {
                let found = position.and_then(|k| matching.nth(k - 1)).map(Item::Node);
                self.spend(scanned)?;
                self.note_step(key, node, axis, scanned);
                if let Some(position) = position {
                    self.note_nth(node, axis, test, position, scanned);
                }
                return Ok(Sequence::from_iter(found));
            }
            None if predicates.is_empty() && !axis.is_reverse() => {
                let whole: Sequence = matching.by_ref().map(Item::Node).collect();
                self.spend(scanned)?;
                self.note_step(key, node, axis, scanned);
                self.check_length(whole.len())?;
                return Ok(whole);
            }
            Some((Places::One(position), rest)) => {
                (position.and_then(|k| matching.nth(k - 1)).map(Item::Node).into_iter().collect(), rest)
            }
            // `[position() < N]` slices the axis.
            Some((Places::Range(skip, take), rest)) => {
                (matching.skip(skip).take(take.unwrap_or(usize::MAX)).map(Item::Node).collect(), rest)
            }
            Some((places, rest)) => {
                let end = places.end().unwrap_or(usize::MAX);
                (places.of(matching.take(end).map(Item::Node).collect())?, rest)
            }
            None => match self.places_behind(predicates)? {
                // `[not(self::a)][1]`: the nodes behind the last place do not matter.
                Some((conditions, places, end, rest)) => {
                    let mut out = Vec::new();
                    for node in matching.by_ref() {
                        let focus = Focus { item: Item::Node(node), position: 1, size: 1 };
                        if self.holds_all(conditions, &focus)? {
                            out.push(focus.item);
                            if out.len() >= end {
                                break;
                            }
                        }
                    }
                    (places.of(out)?, rest)
                }
                None => (matching.map(Item::Node).collect(), predicates),
            },
        };
        self.spend(scanned)?;
        self.note_step(key, node, axis, scanned);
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

    /// The node at a position on an axis, if there is a list and it satisfies the other predicates.
    fn nth_with(
        &mut self,
        node: &Node,
        axis: Axis,
        test: &NodeTest,
        position: usize,
        rest: &[Ir],
    ) -> Result<Option<Sequence>> {
        let Some(found) = self.nth_listed(node, axis, test, position)? else { return Ok(None) };
        self.spend(1)?;
        let mut items: Vec<Item> = found.map(Item::Node).into_iter().collect();
        for predicate in rest {
            items = self.apply_predicate(items, predicate)?;
        }
        Ok(Some(Sequence::from_vec(items)))
    }

    /// The places that a predicate selects on an axis, if it says so without knowing how many nodes there are.
    #[inline(never)]
    fn places_on_axis(&mut self, predicate: &Ir) -> Result<Option<Places>> {
        if let Some(position) = constant_position(predicate) {
            return Ok(Some(Places::One(position)));
        }
        if let Some(variable) = position_variable(predicate) {
            return Ok(self.position_in(variable)?.map(Places::One));
        }
        if let Some((skip, take)) = position_window(predicate) {
            return Ok(Some(Places::Range(skip, take)));
        }
        match selection(predicate).filter(|selection| !selection.needs_size) {
            Some(selection) => self.places(&selection, None),
            None => Ok(None),
        }
    }

    /// Conditions that do not depend on positions with places behind them that end somewhere: the conditions, the
    /// places, their end, and the predicates that follow.
    #[inline(never)]
    fn places_behind<'p>(&mut self, predicates: &'p [Ir]) -> Result<Option<PlacesBehind<'p>>> {
        let is_any_place = |p: &Ir| is_place(p) || is_calculated_place(p);
        let Some(at) = predicates.iter().position(is_any_place) else { return Ok(None) };
        let (conditions, rest) = predicates.split_at(at);
        let is_condition = |p: &Ir| matches!(p.kind, IrKind::Hint(_)) || crate::compile::infer::position_independent(p);
        let Some((predicate, rest)) = rest.split_first().filter(|_| at > 0 && conditions.iter().all(is_condition))
        else {
            return Ok(None);
        };
        let places = self.places_on_axis(predicate)?;
        Ok(places
            .and_then(|places| Some((places.end().filter(|end| *end > 0)?, places)))
            .map(|(end, places)| (conditions, places, end, rest)))
    }

    /// Whether a node satisfies conditions that do not depend on positions.
    fn holds_all(&mut self, conditions: &[Ir], focus: &Focus) -> Result<bool> {
        for condition in conditions {
            if !matches!(condition.kind, IrKind::Hint(_)) && !self.holds(condition, focus)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// `E1/E2` (§3.3.1.1).
    #[inline(never)]
    pub(super) fn path(&mut self, lhs: &Ir, rhs: &Ir, focus: Option<&Focus>) -> Result<Sequence> {
        if let Some(attributes) = self.attributes_of_path(lhs, rhs, focus)? {
            return Ok(attributes);
        }
        match self.origin_of_path(lhs, rhs, focus)? {
            Some(origin) => self.path_from(origin, lhs, rhs, focus, false),
            None => self.every_step(lhs, rhs, focus, false),
        }
    }

    /// The same for a path whose nodes an index can have.
    #[inline(never)]
    fn path_from(
        &mut self,
        origin: index::Known,
        lhs: &Ir,
        rhs: &Ir,
        focus: Option<&Focus>,
        followed: bool,
    ) -> Result<Sequence> {
        if let Some(nodes) = self.nodes_of_path(&origin, lhs, rhs, focus)? {
            self.spend(nodes.most())?;
            return Ok(Sequence::from_vec(nodes.collect()));
        }
        let before = self.env.budget.spent();
        let result = self.every_step(lhs, rhs, focus, followed)?;
        self.note_work(Some(origin), self.env.budget.spent() - before);
        Ok(result)
    }

    /// Evaluates both operands. With `followed`, another step follows: then there must not
    /// be atomic values at all.
    fn every_step(&mut self, lhs: &Ir, rhs: &Ir, focus: Option<&Focus>, followed: bool) -> Result<Sequence> {
        let input = match &lhs.kind {
            IrKind::Path { lhs: first, rhs: second } => {
                self.enter(lhs)?;
                let spent = self.spend(1);
                // Not a function of its own, as long paths nest deeply.
                let result = match spent.and_then(|()| self.origin_of_path(first, second, focus)) {
                    Ok(Some(origin)) => self.path_from(origin, first, second, focus, true),
                    Ok(None) => self.every_step(first, second, focus, true),
                    Err(e) => Err(e),
                };
                self.depth -= 1;
                result.map_err(|e| e.with_span(lhs.span))?
            }
            _ => self.eval(lhs, focus)?,
        };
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
            self.spend(result.len())?;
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
            (false, false) if followed => {
                Err(Error::new("XPTY0019", "the left-hand side of '/' must contain only nodes"))
            }
            (false, false) => Err(Error::new("XPTY0018", "the result of a path step mixes nodes and atomic values")),
        }
    }
}
