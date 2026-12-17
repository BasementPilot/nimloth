//! Predicates that compare a key of a node with a value from elsewhere, as in
//! `item[@id = $order/@item]` and in joins (ADR 0029).

use std::sync::atomic::{AtomicU64, Ordering};

use pegnix_xdm::atomic::ComparisonOp;
use pegnix_xdm::node::Axis;
use pegnix_xdm::types::KindTest;
use pegnix_xdm::{QName, namespaces};

use super::infer::position_independent;
use super::ir::{Ir, IrKind, LookupKey, StepKey};
use super::query::ClauseIr;
use crate::ast::NodeTest;

/// Whether the function cannot see the focus. Hosts have functions such as `fn:key` that
/// do, so only some of the standard functions are known.
fn is_context_free(name: &QName, arity: usize) -> bool {
    if name.namespace() != Some(namespaces::FN) {
        return true;
    }
    match name.local_name() {
        "current" => arity == 0,
        "string" | "data" | "normalize-space" => arity == 1,
        "concat" | "lower-case" | "upper-case" | "substring" | "substring-before" | "substring-after"
        | "string-join" | "tokenize" | "distinct-values" | "replace" | "translate" => true,
        _ => false,
    }
}

/// Whether the value is the same for every context item, position and size.
fn is_independent(ir: &Ir) -> bool {
    let mut pending = vec![ir];
    while let Some(ir) = pending.pop() {
        match &ir.kind {
            // These have a focus of their own behind their first operand.
            IrKind::Path { lhs, .. } | IrKind::SimpleMap { lhs, .. } | IrKind::Filter { base: lhs, .. } => {
                pending.push(lhs);
            }
            IrKind::Call { function, args } if !is_context_free(function.name(), args.len()) => return false,
            IrKind::Const(_)
            | IrKind::LocalVar { .. }
            | IrKind::ExternalVar { .. }
            | IrKind::Call { .. }
            | IrKind::Concat(..)
            | IrKind::Arithmetic(..)
            | IrKind::Unary { .. }
            | IrKind::Sequence(_)
            | IrKind::Cast { .. }
            | IrKind::Lookup { base: Some(_), key: LookupKey::Name(_) | LookupKey::Integer(_) | LookupKey::Expr(_) } => {
                pending.extend(ir.children());
            }
            _ => return false,
        }
    }
    true
}

/// Whether the expression contains a variable.
fn varies(ir: &Ir) -> bool {
    let mut pending = vec![ir];
    while let Some(ir) = pending.pop() {
        if matches!(ir.kind, IrKind::LocalVar { .. } | IrKind::ExternalVar { .. } | IrKind::Call { .. }) {
            return true;
        }
        pending.extend(ir.children());
    }
    false
}

/// Whether the expression only goes down from the context node.
fn is_key(ir: &Ir) -> bool {
    match &ir.kind {
        IrKind::ContextItem => true,
        IrKind::Step { axis, predicates, .. } => {
            predicates.is_empty() && matches!(axis, Axis::Attribute | Axis::Child | Axis::SelfAxis)
        }
        IrKind::Path { lhs, rhs } => is_key(lhs) && is_key(rhs),
        _ => false,
    }
}

/// Whether the expression yields at most one node: an attribute with a name, or the context.
fn is_single(ir: &Ir) -> bool {
    match &ir.kind {
        IrKind::ContextItem => true,
        IrKind::Step { axis: Axis::Attribute, test, .. } => matches!(**test, NodeTest::Name(_)),
        _ => false,
    }
}

/// The key for a step with these predicates, if an index can find its nodes.
pub(super) fn of_step(axis: Axis, predicates: &[Ir]) -> Option<StepKey> {
    if !has_index(axis) || !predicates.iter().all(position_independent) {
        return None;
    }
    of_predicate(predicates.first()?)
}

/// The same for `$nodes[predicate]`. Others than variables have new items every time.
pub(super) fn of_filter(base: &Ir, predicate: &Ir) -> Option<StepKey> {
    let is_variable = matches!(base.kind, IrKind::LocalVar { .. } | IrKind::ExternalVar { .. });
    (is_variable && position_independent(predicate)).then(|| of_predicate(predicate)).flatten()
}

/// Whether there are indexes for steps along the axis.
fn has_index(axis: Axis) -> bool {
    matches!(axis, Axis::Child | Axis::Descendant | Axis::DescendantOrSelf)
}

fn of_predicate(predicate: &Ir) -> Option<StepKey> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let predicate = match &predicate.kind {
        IrKind::Hint(condition) => condition,
        _ => predicate,
    };
    let (a, b, single) = match &predicate.kind {
        IrKind::GeneralCompare(ComparisonOp::Eq, a, b) => (a, b, false),
        IrKind::ValueCompare(ComparisonOp::Eq, a, b) => (a, b, true),
        _ => return None,
    };
    let fits =
        |own: &Ir, other: &Ir| is_key(own) && (!single || is_single(own)) && varies(other) && is_independent(other);
    let swapped = !fits(a, b);
    if swapped && !fits(b, a) {
        return None;
    }
    Some(StepKey { id: NEXT.fetch_add(1, Ordering::Relaxed), swapped, single })
}

/// Whether the expression contains the variable.
pub(super) fn uses(ir: &Ir, slot: usize) -> bool {
    let mut pending = vec![ir];
    while let Some(ir) = pending.pop() {
        if matches!(ir.kind, IrKind::LocalVar { slot: s, .. } if s == slot) {
            return true;
        }
        pending.extend(ir.children());
    }
    false
}

/// Whether the expression is a path from the variable that only goes down.
fn is_key_of(ir: &Ir, slot: usize) -> bool {
    match &ir.kind {
        IrKind::LocalVar { slot: s, .. } => *s == slot,
        IrKind::Path { lhs, rhs } => is_key_of(lhs, slot) && is_key(rhs),
        _ => false,
    }
}

/// Makes the context item of the variable that a path starts with. There is no recursion
/// deeper than that of [`is_key_of`].
fn from_context(ir: &mut Ir) {
    let context = IrKind::ContextItem;
    match &mut ir.kind {
        IrKind::Path { lhs, rhs } if matches!(lhs.kind, IrKind::LocalVar { .. }) => {
            *ir = std::mem::replace(&mut **rhs, Ir::new(context, ir.span));
        }
        IrKind::Path { lhs, .. } => from_context(lhs),
        kind => *kind = context,
    }
}

/// Moves the condition of `for $x in E/a where $x/@b = $y return R` into the step
/// as `E/a[@b = $y]`, where it has an index.
pub(super) fn join(slot: usize, input: &mut Ir, body: &mut Ir) {
    if !move_condition(slot, input, body) {
        narrow_by_body(slot, input, body);
    }
}

fn move_condition(slot: usize, input: &mut Ir, body: &mut Ir) -> bool {
    let mut last = input;
    while matches!(last.kind, IrKind::Path { .. }) {
        let IrKind::Path { rhs, .. } = &mut last.kind else { return false };
        last = rhs;
    }
    let IrKind::Step { axis: Axis::Child | Axis::Descendant, test, predicates, .. } = &mut last.kind else {
        return false;
    };
    if matches!(**test, NodeTest::Kind(KindTest::Document(_))) || !predicates.is_empty() {
        return false;
    }
    let IrKind::If { condition, then_branch, else_branch } = &mut body.kind else { return false };
    if !is_nothing(else_branch) {
        return false;
    }
    let (a, b) = match &mut condition.kind {
        IrKind::GeneralCompare(ComparisonOp::Eq, a, b) | IrKind::ValueCompare(ComparisonOp::Eq, a, b) => (a, b),
        _ => return false,
    };
    let fits =
        |own: &Ir, other: &Ir| is_key_of(own, slot) && !uses(other, slot) && varies(other) && is_independent(other);
    if fits(a, b) {
        from_context(a);
    } else if fits(b, a) {
        from_context(b);
    } else {
        return false;
    }
    let span = body.span;
    let nothing = || Box::new(Ir::new(IrKind::ContextItem, span));
    let condition = std::mem::replace(condition, nothing());
    let then_branch = std::mem::replace(then_branch, nothing());
    predicates.push(*condition);
    *body = *then_branch;
    true
}

/// Whether the expression is `()`.
fn is_nothing(ir: &Ir) -> bool {
    match &ir.kind {
        IrKind::Const(v) => v.is_empty(),
        IrKind::Sequence(v) => v.is_empty(),
        _ => false,
    }
}

/// How large the conditions are that are repeated as a hint. This also limits the recursion
/// of [`copy`].
const MAX_COPIED: usize = 64;

/// A copy of an expression of the kinds that conditions for an index consist of.
fn copy(ir: &Ir, left: &mut usize) -> Option<Ir> {
    *left = left.checked_sub(1)?;
    let mut pair = |a: &Ir, b: &Ir| Some((Box::new(copy(a, left)?), Box::new(copy(b, left)?)));
    let kind = match &ir.kind {
        IrKind::ContextItem => IrKind::ContextItem,
        IrKind::Root => IrKind::Root,
        IrKind::Const(value) => IrKind::Const(value.clone()),
        IrKind::LocalVar { slot, name } => IrKind::LocalVar { slot: *slot, name: name.clone() },
        IrKind::ExternalVar { index, name } => IrKind::ExternalVar { index: *index, name: name.clone() },
        IrKind::Path { lhs, rhs } => {
            let (lhs, rhs) = pair(lhs, rhs)?;
            IrKind::Path { lhs, rhs }
        }
        IrKind::Concat(a, b) => {
            let (a, b) = pair(a, b)?;
            IrKind::Concat(a, b)
        }
        IrKind::Arithmetic(op, a, b) => {
            let (a, b) = pair(a, b)?;
            IrKind::Arithmetic(*op, a, b)
        }
        IrKind::GeneralCompare(op, a, b) => {
            let (a, b) = pair(a, b)?;
            IrKind::GeneralCompare(*op, a, b)
        }
        IrKind::ValueCompare(op, a, b) => {
            let (a, b) = pair(a, b)?;
            IrKind::ValueCompare(*op, a, b)
        }
        IrKind::Unary { negate, operand } => IrKind::Unary { negate: *negate, operand: Box::new(copy(operand, left)?) },
        IrKind::Cast { expr, target, optional } => {
            IrKind::Cast { expr: Box::new(copy(expr, left)?), target: target.clone(), optional: *optional }
        }
        IrKind::Call { function, args } => {
            let args = args.iter().map(|arg| copy(arg, left)).collect::<Option<_>>()?;
            IrKind::Call { function: std::sync::Arc::clone(function), args }
        }
        IrKind::Step { axis, test, predicates, .. } => {
            let predicates = predicates.iter().map(|p| copy(p, left)).collect::<Option<_>>()?;
            IrKind::Step { axis: *axis, test: test.clone(), predicates, key: None }
        }
        _ => return None,
    };
    Some(Ir { kind, span: ir.span, ty: ir.ty.clone() })
}

/// The operands of `and`, or the condition itself.
fn conjuncts(condition: &Ir) -> Vec<&Ir> {
    let mut out = Vec::new();
    let mut pending = vec![condition];
    while let Some(ir) = pending.pop() {
        match &ir.kind {
            IrKind::And(a, b) => pending.extend([&**b, &**a]),
            _ => out.push(ir),
        }
    }
    out
}

fn equality(ir: &Ir) -> Option<(&Ir, &Ir)> {
    match &ir.kind {
        IrKind::GeneralCompare(ComparisonOp::Eq, a, b) | IrKind::ValueCompare(ComparisonOp::Eq, a, b) => Some((a, b)),
        _ => None,
    }
}

fn hint(condition: Ir) -> Ir {
    let span = condition.span;
    let mut hint = Ir::new(IrKind::Hint(Box::new(condition)), span);
    hint.ty = super::types::StaticType::boolean();
    hint
}

/// The place for a hint about the items of an expression.
fn place_of_hint(input: &mut Ir) -> Option<&mut Ir> {
    let mut last = input;
    while matches!(last.kind, IrKind::Path { .. }) {
        let IrKind::Path { rhs, .. } = &mut last.kind else { return None };
        last = rhs;
    }
    let fits = match &last.kind {
        IrKind::Step { axis: Axis::Child | Axis::Descendant, test, predicates, .. } => {
            !matches!(**test, NodeTest::Kind(KindTest::Document(_)))
                && !predicates.iter().any(|p| matches!(p.kind, IrKind::Hint(_)))
        }
        IrKind::LocalVar { .. } | IrKind::ExternalVar { .. } => true,
        _ => false,
    };
    fits.then_some(last)
}

/// Adds a hint to `input` if one of the conditions that all items have to satisfy to be of
/// use compares a key of the variable `slot`, which has them, with something else. The
/// variables in `later` are not known yet when the items are visited.
///
/// The condition also stays where it is, so that only errors can get lost: those of items
/// that do not satisfy it, which XPath 3.1 §2.3.4 allows.
pub(super) fn narrow(slot: usize, input: &mut Ir, condition: &Ir, later: &[usize]) -> bool {
    let Some(place) = place_of_hint(input) else { return false };
    for conjunct in conjuncts(condition) {
        let Some((a, b)) = equality(conjunct) else { continue };
        let fits = |own: &Ir, other: &Ir| {
            is_key_of(own, slot)
                && !uses(other, slot)
                && !later.iter().any(|slot| uses(other, *slot))
                && varies(other)
                && is_independent(other)
        };
        let swapped = !fits(a, b);
        if swapped && !fits(b, a) {
            continue;
        }
        let Some(mut condition) = copy(conjunct, &mut MAX_COPIED.clone()) else { continue };
        if let IrKind::GeneralCompare(_, a, b) | IrKind::ValueCompare(_, a, b) = &mut condition.kind {
            from_context(if swapped { b } else { a });
        }
        let condition = hint(condition);
        if let IrKind::Step { predicates, .. } = &mut place.kind {
            predicates.push(condition);
        } else {
            let span = place.span;
            let base = Box::new(std::mem::replace(place, Ir::new(IrKind::ContextItem, span)));
            *place = Ir::new(IrKind::Filter { base, predicate: Box::new(condition), key: None }, span);
        }
        return true;
    }
    false
}

/// Looks for the conditions in `for $x in E let $y := F where C return R` and the like.
fn narrow_by_body(slot: usize, input: &mut Ir, body: &Ir) {
    let mut later = Vec::new();
    let mut body = body;
    loop {
        body = match &body.kind {
            IrKind::Let { slot, body, .. } | IrKind::For { slot, body, .. } => {
                later.push(*slot);
                body
            }
            IrKind::If { condition, then_branch, else_branch } if is_nothing(else_branch) => {
                if narrow(slot, input, condition, &later) {
                    return;
                }
                then_branch
            }
            _ => return,
        };
    }
}

/// The same for the clauses of a FLWOR expression. Clauses that number or collect tuples
/// need all of them.
pub(super) fn join_clauses(clauses: &mut [ClauseIr]) {
    for i in 0..clauses.len() {
        let (before, after) = clauses.split_at_mut(i + 1);
        let Some(ClauseIr::For { slot, ty: None, allow_empty: false, position: None, input }) = before.last_mut()
        else {
            continue;
        };
        let mut later = Vec::new();
        for clause in after.iter() {
            match clause {
                ClauseIr::Let { slot, .. } => later.push(*slot),
                ClauseIr::For { slot, position, .. } => later.extend(std::iter::once(*slot).chain(*position)),
                ClauseIr::Where(condition) if narrow(*slot, input, condition, &later) => break,
                ClauseIr::Where(_) => {}
                _ => break,
            }
        }
    }
}

/// Puts a condition in front of the predicates of a step for which there is an index, if
/// the first one is none: a hint from elsewhere, or one for a part of a predicate with `and`.
pub(super) fn arrange(axis: Axis, predicates: &mut Vec<Ir>) {
    if !has_index(axis) || !predicates.iter().all(position_independent) || of_step(axis, predicates).is_some() {
        return;
    }
    if let Some(place) = predicates.iter().position(|p| matches!(p.kind, IrKind::Hint(_))) {
        let hint = predicates.remove(place);
        predicates.insert(0, hint);
        return;
    }
    let found = predicates.iter().flat_map(conjuncts).find(|c| of_predicate(c).is_some());
    if let Some(condition) = found.and_then(|c| copy(c, &mut MAX_COPIED.clone())) {
        predicates.insert(0, hint(condition));
    }
}
