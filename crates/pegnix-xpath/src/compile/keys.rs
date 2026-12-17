//! Predicates that compare a key of a node with a value from elsewhere, as in
//! `item[@id = $order/@item]` and in joins (ADR 0029).

use std::sync::atomic::{AtomicU64, Ordering};

use pegnix_xdm::atomic::ComparisonOp;
use pegnix_xdm::node::Axis;
use pegnix_xdm::types::KindTest;
use pegnix_xdm::{QName, namespaces};

use super::infer::position_independent;
use super::ir::{Bound, Ir, IrKind, Lookup, LookupKey, Sides, StepKey};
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
        "string" | "data" | "normalize-space" | "number" | "string-length" => arity == 1,
        "concat"
        | "lower-case"
        | "upper-case"
        | "substring"
        | "substring-before"
        | "substring-after"
        | "string-join"
        | "tokenize"
        | "distinct-values"
        | "replace"
        | "translate"
        | "abs"
        | "floor"
        | "ceiling"
        | "round"
        | "min"
        | "max"
        | "sum"
        | "avg"
        | "count"
        | "year-from-date"
        | "month-from-date"
        | "day-from-date"
        | "year-from-dateTime"
        | "month-from-dateTime"
        | "day-from-dateTime" => true,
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

/// What an expression computes a key from with casts, simple functions and constants:
/// `@from` for `xs:date(@from)`. Every level has one such operand, so this is no recursion.
fn source(ir: &Ir) -> &Ir {
    let is_constant = |ir: &Ir| !varies(ir) && is_independent(ir);
    let mut ir = ir;
    loop {
        ir = match &ir.kind {
            IrKind::Cast { expr, .. } => expr,
            IrKind::Unary { operand, .. } => operand,
            IrKind::Arithmetic(_, a, b) if is_constant(b) => a,
            IrKind::Arithmetic(_, a, b) if is_constant(a) => b,
            IrKind::Call { function, args } => match args.split_first() {
                Some((first, others)) if is_simple(function.name(), args.len()) && others.iter().all(is_constant) => {
                    first
                }
                _ => return ir,
            },
            _ => return ir,
        }
    }
}

/// The same to change it.
fn source_mut(ir: &mut Ir) -> Option<&mut Ir> {
    let is_constant = |ir: &Ir| !varies(ir) && is_independent(ir);
    let mut ir = ir;
    loop {
        // What has no such operand is the source itself.
        let operand = match &ir.kind {
            IrKind::Cast { .. } | IrKind::Unary { .. } => 0,
            IrKind::Arithmetic(_, _, b) if is_constant(b) => 0,
            IrKind::Arithmetic(_, a, _) if is_constant(a) => 1,
            IrKind::Call { function, args }
                if is_simple(function.name(), args.len()) && args.iter().skip(1).all(is_constant) =>
            {
                0
            }
            _ => return Some(ir),
        };
        ir = match &mut ir.kind {
            IrKind::Cast { expr, .. } => expr,
            IrKind::Unary { operand, .. } => operand,
            IrKind::Arithmetic(_, a, b) => {
                if operand == 0 {
                    a
                } else {
                    b
                }
            }
            IrKind::Call { args, .. } => args.first_mut()?,
            _ => return None,
        };
    }
}

fn is_simple(name: &QName, arity: usize) -> bool {
    arity > 0 && name.namespace() == Some(namespaces::FN) && is_context_free(name, arity)
}

/// Whether the expression only has something of the context node and those below it.
fn is_key(ir: &Ir) -> bool {
    goes_down(source(ir))
}

fn goes_down(ir: &Ir) -> bool {
    match &ir.kind {
        IrKind::ContextItem => true,
        IrKind::Step { axis, predicates, .. } => {
            predicates.is_empty() && matches!(axis, Axis::Attribute | Axis::Child | Axis::SelfAxis)
        }
        IrKind::Path { lhs, rhs } => goes_down(lhs) && goes_down(rhs),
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

fn new_key(first: Bound, second: Option<Bound>) -> StepKey {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    StepKey { id: NEXT.fetch_add(1, Ordering::Relaxed), first, second, whole: false }
}

/// The comparison of a key, if `fits` accepts one operand as the key and the other as its value.
fn bound(condition: &Ir, fits: &dyn Fn(&Ir, &Ir) -> bool) -> Option<Bound> {
    let (op, a, b, single) = match &condition.kind {
        IrKind::GeneralCompare(op, a, b) => (*op, a, b, false),
        IrKind::ValueCompare(op, a, b) => (*op, a, b, true),
        _ => return None,
    };
    if op == ComparisonOp::Ne {
        return None;
    }
    if fits(a, b) {
        return Some(Bound { op, swapped: false, single });
    }
    fits(b, a).then(|| Bound { op: op.swapped(), swapped: true, single })
}

fn is_below(op: ComparisonOp) -> bool {
    matches!(op, ComparisonOp::Lt | ComparisonOp::Le)
}

/// How much an index is worth: most for `=`, then for two bounds, and then for one.
fn worth(first: &Bound, second: Option<&Bound>) -> u32 {
    match (first.op, second) {
        (ComparisonOp::Eq, _) => 4,
        (op, Some(second)) if is_below(op) != is_below(second.op) => 3,
        (_, Some(_)) => 2,
        (_, None) => 1,
    }
}

/// What an index can use of a conjunction: one condition, or two that are bounds.
type Chosen<'i> = ((&'i Ir, Bound), Option<(&'i Ir, Bound)>);

fn choose<'i>(conditions: &[&'i Ir], fits: &dyn Fn(&Ir, &Ir) -> bool) -> Option<Chosen<'i>> {
    let bounds: Vec<(&Ir, Bound)> = conditions.iter().filter_map(|c| Some((*c, bound(c, fits)?))).collect();
    if let Some(equality) = bounds.iter().find(|(_, b)| b.op == ComparisonOp::Eq) {
        return Some((*equality, None));
    }
    let (first, others) = bounds.split_first()?;
    let opposite = others.iter().find(|(_, b)| is_below(b.op) != is_below(first.1.op));
    Some((*first, opposite.or(others.first()).copied()))
}

/// A hint with copies of the conditions.
fn hint_of(chosen: &Chosen<'_>) -> Option<Ir> {
    let left = &mut MAX_COPIED.clone();
    let ((first, _), second) = chosen;
    let mut condition = copy(first, left)?;
    if let Some((second, _)) = second {
        let span = condition.span;
        let ty = condition.ty.clone();
        condition = Ir { kind: IrKind::And(Box::new(condition), Box::new(copy(second, left)?)), span, ty };
    }
    Some(hint(condition))
}

/// Whether the operands are a key and a value for a predicate.
fn fits_predicate(own: &Ir, other: &Ir) -> bool {
    is_key(own) && varies(other) && is_independent(other)
}

fn of_predicate(predicate: &Ir) -> Option<StepKey> {
    let predicate = match &predicate.kind {
        IrKind::Hint(condition) => condition,
        _ => predicate,
    };
    if let IrKind::And(a, b) = &predicate.kind {
        let (first, second) = (bound(a, &fits_predicate)?, bound(b, &fits_predicate)?);
        let are_bounds = first.op != ComparisonOp::Eq && second.op != ComparisonOp::Eq;
        return are_bounds.then(|| new_key(first, Some(second)));
    }
    bound(predicate, &fits_predicate).map(|first| new_key(first, None))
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

/// Whether the expression only has something of the variable and the nodes below it.
fn is_key_of(ir: &Ir, slot: usize) -> bool {
    let mut ir = source(ir);
    while let IrKind::Path { lhs, rhs } = &ir.kind {
        if !goes_down(rhs) {
            return false;
        }
        ir = lhs;
    }
    matches!(ir.kind, IrKind::LocalVar { slot: s, .. } if s == slot)
}

/// Makes the context item of the variable that the source of a key starts with.
fn from_context(ir: &mut Ir) {
    let Some(mut start) = source_mut(ir) else { return };
    let span = start.span;
    let context = Ir::new(IrKind::ContextItem, span);
    while matches!(&start.kind, IrKind::Path { lhs, .. } if !matches!(lhs.kind, IrKind::LocalVar { .. })) {
        let IrKind::Path { lhs, .. } = &mut start.kind else { return };
        start = lhs;
    }
    *start = match std::mem::replace(start, context) {
        Ir { kind: IrKind::Path { rhs, .. }, .. } => *rhs,
        _ => Ir::new(IrKind::ContextItem, span),
    };
}

/// The same for the keys of a condition from [`hint_of`].
fn keys_from_context(condition: &mut Ir, chosen: &Chosen<'_>) {
    let change = |condition: &mut Ir, bound: &Bound| {
        if let IrKind::GeneralCompare(_, a, b) | IrKind::ValueCompare(_, a, b) = &mut condition.kind {
            from_context(if bound.swapped { b } else { a });
        }
    };
    let IrKind::Hint(condition) = &mut condition.kind else { return };
    match (&mut condition.kind, chosen) {
        (IrKind::And(a, b), ((_, first), Some((_, second)))) => {
            change(a, first);
            change(b, second);
        }
        (_, ((_, first), _)) => change(condition, first),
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
        IrKind::GeneralCompare(op, a, b) | IrKind::ValueCompare(op, a, b) if *op != ComparisonOp::Ne => (a, b),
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

/// The operands of `and`, or the condition itself. Also those of hints.
fn conjuncts(condition: &Ir) -> Vec<&Ir> {
    let mut out = Vec::new();
    let mut pending = vec![condition];
    while let Some(ir) = pending.pop() {
        match &ir.kind {
            IrKind::And(a, b) => pending.extend([&**b, &**a]),
            IrKind::Hint(condition) => pending.push(condition),
            _ => out.push(ir),
        }
    }
    out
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
    let fits = |own: &Ir, other: &Ir| {
        is_key_of(own, slot)
            && !uses(other, slot)
            && !later.iter().any(|slot| uses(other, *slot))
            && varies(other)
            && is_independent(other)
    };
    let Some(chosen) = choose(&conjuncts(condition), &fits) else { return false };
    let Some(mut condition) = hint_of(&chosen) else { return false };
    keys_from_context(&mut condition, &chosen);
    if let IrKind::Step { predicates, .. } = &mut place.kind {
        predicates.push(condition);
    } else {
        let span = place.span;
        let base = Box::new(std::mem::replace(place, Ir::new(IrKind::ContextItem, span)));
        *place = Ir::new(IrKind::Filter { base, predicate: Box::new(condition), key: None }, span);
    }
    true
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
    let fits = |own: &Ir, other: &Ir| {
        is_key_of(own, slot)
            && !uses(other, slot)
            && !later.iter().any(|slot| uses(other, *slot))
            && !matches!(other.kind, IrKind::Const(_))
            && is_independent_of_item(other)
    };
    let (first, second) = choose(&conjuncts(condition), &fits)?;
    let left = &mut MAX_COPIED.clone();
    let mut sides = |(condition, bound): (&Ir, Bound)| {
        let (IrKind::GeneralCompare(_, a, b) | IrKind::ValueCompare(_, a, b)) = &condition.kind else { return None };
        let (own, other) = if bound.swapped { (b, a) } else { (a, b) };
        let (mut own, other) = (copy(own, left)?, copy(other, left)?);
        from_context(&mut own);
        Some(Sides { own, other })
    };
    let key = new_key(first.1, second.map(|(_, bound)| bound));
    let (first, second) = (sides(first)?, second.map(&mut sides));
    let second = match second {
        Some(second) => Some(second?),
        None => None,
    };
    Some(Box::new(Lookup { key, first, second }))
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

/// Puts a hint in front of the predicates of a step if there is a better index for a part of
/// them, or for a hint from elsewhere, than for the first one.
pub(super) fn arrange(axis: Axis, predicates: &mut Vec<Ir>) {
    if !has_index(axis) || !predicates.iter().all(position_independent) {
        return;
    }
    let is_hint = |p: &Ir| matches!(p.kind, IrKind::Hint(_));
    let hint = {
        let conditions: Vec<&Ir> = predicates.iter().flat_map(conjuncts).collect();
        let Some(chosen) = choose(&conditions, &fits_predicate) else { return };
        let first = predicates.iter().find(|p| !is_hint(p)).and_then(of_predicate);
        let known = first.map_or(0, |key| worth(&key.first, key.second.as_ref()));
        if worth(&chosen.0.1, chosen.1.as_ref().map(|(_, b)| b)) > known { hint_of(&chosen) } else { None }
    };
    predicates.retain(|p| !is_hint(p));
    if let Some(hint) = hint {
        predicates.insert(0, hint);
    }
}

/// The same for `$nodes[predicate]`, and `$nodes[a][b]` becomes `$nodes[a and b]` for two
/// bounds.
#[inline(never)]
pub(super) fn arrange_filter(base: &mut Ir, predicate: &mut Ir) {
    if matches!(predicate.kind, IrKind::Hint(_)) || !position_independent(predicate) {
        return;
    }
    let span = predicate.span;
    let nothing = || Ir::new(IrKind::ContextItem, span);
    if let IrKind::Filter { base: inner, predicate: first, .. } = &mut base.kind {
        let are_bounds = [&**first, &*predicate].iter().all(|p| {
            matches!(p.kind, IrKind::GeneralCompare(..) | IrKind::ValueCompare(..))
                && of_filter(inner, p).is_some_and(|key| key.first.op != ComparisonOp::Eq)
        });
        if are_bounds {
            let ty = predicate.ty.clone();
            let (a, b) = (std::mem::replace(&mut **first, nothing()), std::mem::replace(predicate, nothing()));
            *predicate = Ir { kind: IrKind::And(Box::new(a), Box::new(b)), span, ty };
            let inner = std::mem::replace(&mut **inner, nothing());
            *base = inner;
        }
        return;
    }
    if !matches!(base.kind, IrKind::LocalVar { .. } | IrKind::ExternalVar { .. }) || of_predicate(predicate).is_some() {
        return;
    }
    let Some(hint) = choose(&conjuncts(predicate), &fits_predicate).as_ref().and_then(hint_of) else { return };
    let ty = base.ty.or_empty();
    let key = of_predicate(&hint);
    let inner = Box::new(std::mem::replace(base, nothing()));
    *base = Ir { kind: IrKind::Filter { base: inner, predicate: Box::new(hint), key }, span, ty };
}
