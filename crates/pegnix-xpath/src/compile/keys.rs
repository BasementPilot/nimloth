//! Predicates that compare a key of a node with a value from elsewhere, as in
//! `item[@id = $order/@item]` and in joins (ADR 0029).

use std::sync::atomic::{AtomicU64, Ordering};

use pegnix_xdm::atomic::ComparisonOp;
use pegnix_xdm::node::Axis;
use pegnix_xdm::types::KindTest;
use pegnix_xdm::{QName, namespaces};

use super::infer::position_independent;
use super::ir::{Ir, IrKind, LookupKey, StepKey};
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
    static NEXT: AtomicU64 = AtomicU64::new(1);
    if !matches!(axis, Axis::Child | Axis::Descendant | Axis::DescendantOrSelf)
        || !predicates.iter().all(position_independent)
    {
        return None;
    }
    let (a, b, single) = match &predicates.first()?.kind {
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
    let mut last = input;
    while matches!(last.kind, IrKind::Path { .. }) {
        let IrKind::Path { rhs, .. } = &mut last.kind else { return };
        last = rhs;
    }
    let IrKind::Step { axis: Axis::Child | Axis::Descendant, test, predicates, .. } = &mut last.kind else { return };
    if matches!(**test, NodeTest::Kind(KindTest::Document(_))) || !predicates.is_empty() {
        return;
    }
    let IrKind::If { condition, then_branch, else_branch } = &mut body.kind else { return };
    if !matches!(&else_branch.kind, IrKind::Const(v) if v.is_empty())
        && !matches!(&else_branch.kind, IrKind::Sequence(v) if v.is_empty())
    {
        return;
    }
    let (a, b) = match &mut condition.kind {
        IrKind::GeneralCompare(ComparisonOp::Eq, a, b) | IrKind::ValueCompare(ComparisonOp::Eq, a, b) => (a, b),
        _ => return,
    };
    let fits =
        |own: &Ir, other: &Ir| is_key_of(own, slot) && !uses(other, slot) && varies(other) && is_independent(other);
    if fits(a, b) {
        from_context(a);
    } else if fits(b, a) {
        from_context(b);
    } else {
        return;
    }
    let span = body.span;
    let nothing = || Box::new(Ir::new(IrKind::ContextItem, span));
    let condition = std::mem::replace(condition, nothing());
    let then_branch = std::mem::replace(then_branch, nothing());
    predicates.push(*condition);
    *body = *then_branch;
}
