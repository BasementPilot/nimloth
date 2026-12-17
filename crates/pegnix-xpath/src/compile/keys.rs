//! Predicates that compare a key of a node with a value from elsewhere, as in
//! `item[@id = $order/@item]` and in joins (ADR 0029).

use std::sync::atomic::{AtomicU64, Ordering};

use pegnix_xdm::atomic::ComparisonOp;
use pegnix_xdm::node::Axis;
use pegnix_xdm::types::KindTest;
use pegnix_xdm::{QName, namespaces};

use super::infer::position_independent;
use super::ir::{Ir, IrKind, Lookup, LookupKey, StepKey};
use super::query::{ClauseIr, QueryIr};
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

fn new_key(swapped: bool, single: bool) -> StepKey {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    StepKey { id: NEXT.fetch_add(1, Ordering::Relaxed), swapped, single, whole: false }
}

fn of_predicate(predicate: &Ir) -> Option<StepKey> {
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
    Some(new_key(swapped, single))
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
pub(super) fn join(slot: usize, input: &mut Ir, body: &mut Ir) -> Option<Box<Lookup>> {
    if move_condition(slot, input, body) {
        return None;
    }
    prepare_by_body(slot, input, body)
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
    while matches!(&last.kind, IrKind::Path { .. } | IrKind::Query(_)) {
        last = match &mut last.kind {
            IrKind::Path { rhs, .. } => &mut **rhs,
            // A type declared for each item: all were checked before there is an index.
            IrKind::Query(query) => match &mut **query {
                QueryIr::Checked { expr, each: true, .. } => expr,
                _ => return None,
            },
            _ => return None,
        };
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
fn narrow(slot: usize, input: &mut Ir, condition: &Ir, later: &[usize]) -> bool {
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

/// Whether the value is the same for every item of a loop, if it is evaluated with the focus
/// of the loop.
fn is_independent_of_item(ir: &Ir) -> bool {
    let mut pending = vec![ir];
    while let Some(ir) = pending.pop() {
        match &ir.kind {
            IrKind::ContextItem | IrKind::Root | IrKind::Step { .. } => {}
            IrKind::Path { lhs, .. } => pending.push(lhs),
            IrKind::Call { function, args } if !is_context_free(function.name(), args.len()) => return false,
            IrKind::Call { .. }
            | IrKind::Concat(..)
            | IrKind::Arithmetic(..)
            | IrKind::Unary { .. }
            | IrKind::Sequence(_)
            | IrKind::Cast { .. } => pending.extend(ir.children()),
            _ if is_independent(ir) => {}
            _ => return false,
        }
    }
    true
}

/// Whether a predicate only looks at the node and its place.
fn is_pure(predicate: &Ir) -> bool {
    let mut pending = vec![predicate];
    while let Some(ir) = pending.pop() {
        let is_known = match &ir.kind {
            IrKind::Const(_)
            | IrKind::ContextItem
            | IrKind::Step { .. }
            | IrKind::Path { .. }
            | IrKind::Or(..)
            | IrKind::And(..)
            | IrKind::GeneralCompare(..)
            | IrKind::ValueCompare(..)
            | IrKind::Arithmetic(..)
            | IrKind::Unary { .. } => true,
            IrKind::Call { function, .. } => {
                let name = function.name();
                let known = [
                    "position",
                    "last",
                    "not",
                    "exists",
                    "empty",
                    "count",
                    "boolean",
                    "true",
                    "false",
                    "string",
                    "data",
                    "number",
                    "normalize-space",
                    "string-length",
                    "contains",
                    "starts-with",
                    "ends-with",
                    "name",
                    "local-name",
                ];
                name.namespace() == Some(namespaces::FN) && known.contains(&name.local_name())
            }
            _ => false,
        };
        if !is_known {
            return false;
        }
        pending.extend(ir.children());
    }
    true
}

/// Whether the expression is a variable, or a path that always leads from the same start to
/// the same nodes.
fn is_fixed(ir: &Ir) -> bool {
    let is_step = |ir: &Ir| matches!(&ir.kind, IrKind::Step { predicates, .. } if predicates.iter().all(is_pure));
    let mut current = ir;
    while let IrKind::Path { lhs, rhs } = &current.kind {
        if !is_step(rhs) {
            return false;
        }
        current = lhs;
    }
    match &current.kind {
        IrKind::Root | IrKind::ContextItem | IrKind::LocalVar { .. } | IrKind::ExternalVar { .. } => true,
        IrKind::Call { function, args } => {
            function.name().namespace() == Some(namespaces::FN)
                && function.name().local_name() == "doc"
                && matches!(args.as_slice(), [arg] if matches!(arg.kind, IrKind::Const(_)))
        }
        _ => is_step(current),
    }
}

/// Whether `lhs/rhs` is a step with predicates behind a fixed path that has steps itself.
#[inline(never)]
pub(super) fn has_fixed_start(lhs: &Ir, rhs: &Ir) -> bool {
    matches!(&rhs.kind, IrKind::Step { predicates, .. } if !predicates.is_empty())
        && matches!(lhs.kind, IrKind::Path { .. } | IrKind::Step { .. })
        && is_fixed(lhs)
}

/// Notes in the key of a step that its path starts like that.
#[inline(never)]
pub(super) fn mark_whole(step: &mut Ir, whole: bool) {
    if let IrKind::Step { key: Some(key), .. } = &mut step.kind {
        key.whole = whole;
    }
}

/// How an index for a loop was prepared.
pub(super) enum Prepared {
    /// With a hint in its input.
    Hint,
    Lookup(Box<Lookup>),
}

impl Prepared {
    pub fn into_lookup(self) -> Option<Box<Lookup>> {
        match self {
            Prepared::Hint => None,
            Prepared::Lookup(lookup) => Some(lookup),
        }
    }
}

/// A lookup for one of the conditions, where a hint is not possible: if places in the whole
/// input are needed, or the condition has something of the context item of the loop.
fn lookup(slot: usize, input: &Ir, condition: &Ir, later: &[usize]) -> Option<Box<Lookup>> {
    if !is_fixed(input) {
        return None;
    }
    conjuncts(condition).into_iter().find_map(|conjunct| {
        let (a, b) = equality(conjunct)?;
        let single = matches!(conjunct.kind, IrKind::ValueCompare(..));
        let fits = |own: &Ir, other: &Ir| {
            is_key_of(own, slot)
                && !uses(other, slot)
                && !later.iter().any(|slot| uses(other, *slot))
                && !matches!(other.kind, IrKind::Const(_))
                && is_independent_of_item(other)
        };
        let (own, other) = if fits(a, b) {
            (a, b)
        } else if fits(b, a) {
            (b, a)
        } else {
            return None;
        };
        let left = &mut MAX_COPIED.clone();
        let (mut own, other) = (copy(own, left)?, copy(other, left)?);
        from_context(&mut own);
        (!single || is_single(&own)).then(|| Box::new(Lookup { key: new_key(false, single), own, other }))
    })
}

/// Prepares an index for a loop over `input` that only needs the items that satisfy the
/// condition.
pub(super) fn prepare(slot: usize, input: &mut Ir, condition: &Ir, later: &[usize]) -> Option<Prepared> {
    if narrow(slot, input, condition, later) {
        return Some(Prepared::Hint);
    }
    lookup(slot, input, condition, later).map(Prepared::Lookup)
}

/// Looks for the conditions in `for $x in E let $y := F where C return R` and the like.
fn prepare_by_body(slot: usize, input: &mut Ir, body: &Ir) -> Option<Box<Lookup>> {
    let mut later = Vec::new();
    let mut body = body;
    loop {
        body = match &body.kind {
            IrKind::Let { slot, body, .. } | IrKind::For { slot, body, .. } => {
                later.push(*slot);
                body
            }
            IrKind::If { condition, then_branch, else_branch } if is_nothing(else_branch) => {
                if let Some(prepared) = prepare(slot, input, condition, &later) {
                    return prepared.into_lookup();
                }
                then_branch
            }
            _ => return None,
        };
    }
}

/// The same for the clauses of a FLWOR expression. Clauses that number or collect tuples
/// need all of them.
pub(super) fn join_clauses(clauses: &mut [ClauseIr]) {
    for i in 0..clauses.len() {
        let (before, after) = clauses.split_at_mut(i + 1);
        let Some(ClauseIr::For { slot, position, allow_empty, input, lookup: place, .. }) = before.last_mut() else {
            continue;
        };
        // A hint changes places, and without any item left the input would look empty.
        let needs_input = position.is_some() || *allow_empty;
        let mut later: Vec<usize> = position.iter().copied().collect();
        for clause in after.iter() {
            match clause {
                ClauseIr::Let { slot, .. } => later.push(*slot),
                ClauseIr::For { slot, position, .. } => later.extend(std::iter::once(*slot).chain(*position)),
                ClauseIr::Where(condition) => {
                    let prepared = if needs_input {
                        lookup(*slot, input, condition, &later).map(Prepared::Lookup)
                    } else {
                        prepare(*slot, input, condition, &later)
                    };
                    if let Some(prepared) = prepared {
                        *place = prepared.into_lookup();
                        break;
                    }
                }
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
