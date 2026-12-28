//! Predicates that compare a key of a node with a value from elsewhere, as in
//! `item[@id = $order/@item]` and in joins (ADR 0029).

use std::sync::atomic::{AtomicU64, Ordering};

use nimloth_functions::FunctionDefinition;
use nimloth_xdm::atomic::ComparisonOp;
use nimloth_xdm::node::Axis;
use nimloth_xdm::types::KindTest;
use nimloth_xdm::{QName, namespaces};

use super::infer::position_independent;
use super::ir::{Bound, Ir, IrKind, Lookup, LookupKey, SetOp, Sides, StepKey};
use super::query::{BesideIr, ClauseIr, QueryIr};
use crate::ast::NodeTest;

/// Whether the function is one of the standard ones that cannot see the focus.
fn is_standard(function: &FunctionDefinition, arity: usize) -> bool {
    function.name().namespace() == Some(namespaces::FN) && is_context_free(function, arity)
}

/// Whether the function cannot see the focus. Hosts have functions such as `fn:key` that
/// do, so only some of the standard functions are known; others must say that they do not.
fn is_context_free(function: &FunctionDefinition, arity: usize) -> bool {
    let name = function.name();
    if name.namespace() != Some(namespaces::FN) {
        return !function.is_focus_dependent();
    }
    match name.local_name() {
        "current" => arity == 0,
        "string" | "data" | "normalize-space" | "number" | "string-length" | "name" | "local-name" | "node-name"
        | "namespace-uri" | "generate-id" => arity == 1,
        "concat"
        | "boolean"
        | "not"
        | "exists"
        | "empty"
        | "contains"
        | "starts-with"
        | "ends-with"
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
            IrKind::Call { function, args } if !is_context_free(function, args.len()) => return false,
            IrKind::Query(query) if matches!(**query, QueryIr::Kept { .. }) => pending.extend(ir.children()),
            IrKind::Const(_)
            | IrKind::LocalVar { .. }
            | IrKind::ExternalVar { .. }
            | IrKind::Call { .. }
            | IrKind::Concat(..)
            | IrKind::Arithmetic(..)
            | IrKind::Unary { .. }
            | IrKind::Sequence(_)
            | IrKind::Cast { .. }
            | IrKind::Lookup { base: Some(_), .. } => {
                pending.extend(ir.children());
            }
            _ => return false,
        }
    }
    true
}

/// How large an expression can be for [`is_same_for_all`]: it is looked at each time that it is evaluated.
const MAX_NODES: usize = 24;

/// Whether the expression has the same value for every item of a sequence, which it can have the size of, but not the
/// position and not the item. `None` if it is not known, otherwise whether it has the size.
pub(crate) fn is_same_for_all(ir: &Ir) -> Option<bool> {
    fn look(ir: &Ir, left: &mut usize, has_size: &mut bool) -> bool {
        let Some(less) = left.checked_sub(1) else { return false };
        *left = less;
        match &ir.unkept().kind {
            IrKind::Const(_) | IrKind::LocalVar { .. } | IrKind::ExternalVar { .. } => true,
            // These have a focus of their own behind their first operand.
            IrKind::Path { lhs, .. } | IrKind::SimpleMap { lhs, .. } | IrKind::Filter { base: lhs, .. } => {
                look(lhs, left, has_size)
            }
            IrKind::Call { function, args } => {
                let is_last = args.is_empty() && function.name().is(Some(namespaces::FN), "last");
                *has_size |= is_last;
                is_last || is_standard(function, args.len()) && args.iter().all(|arg| look(arg, left, has_size))
            }
            IrKind::Arithmetic(_, a, b)
            | IrKind::Concat(a, b)
            | IrKind::Or(a, b)
            | IrKind::And(a, b)
            | IrKind::GeneralCompare(_, a, b)
            | IrKind::ValueCompare(_, a, b)
            | IrKind::CompatibleCompare(_, a, b) => look(a, left, has_size) && look(b, left, has_size),
            IrKind::If { condition, then_branch, else_branch } => {
                look(condition, left, has_size)
                    && look(then_branch, left, has_size)
                    && look(else_branch, left, has_size)
            }
            // Functions do not see the focus of who calls them.
            IrKind::DynamicCall { function, args } => {
                look(function, left, has_size) && args.iter().flatten().all(|arg| look(arg, left, has_size))
            }
            IrKind::Unary { operand, .. } | IrKind::Compatible(_, operand) => look(operand, left, has_size),
            IrKind::Cast { expr, .. } => look(expr, left, has_size),
            IrKind::Sequence(parts) => parts.iter().all(|part| look(part, left, has_size)),
            IrKind::Lookup { base: Some(base), key } => {
                look(base, left, has_size)
                    && match key {
                        LookupKey::Name(_) | LookupKey::Integer(_) => true,
                        LookupKey::Expr(key) => look(key, left, has_size),
                        _ => false,
                    }
            }
            _ => false,
        }
    }
    let (mut left, mut has_size) = (MAX_NODES, false);
    look(ir, &mut left, &mut has_size).then_some(has_size)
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

/// Functions of the context item that a key can have instead of one of an argument.
const OF_CONTEXT: &[&str] = &[
    "string",
    "data",
    "normalize-space",
    "number",
    "string-length",
    "name",
    "local-name",
    "node-name",
    "namespace-uri",
    "generate-id",
];

/// What keys are computed from.
#[derive(Clone, Copy)]
enum Start {
    Context,
    Variable(usize),
}

impl Start {
    fn is(self, ir: &Ir) -> bool {
        match (self, &ir.kind) {
            (Start::Context, IrKind::ContextItem) => true,
            (Start::Variable(slot), IrKind::LocalVar { slot: s, .. }) => *s == slot,
            _ => false,
        }
    }
}

/// Whether the expression only has something of `start` and the nodes around it, and constants:
/// `@from`, `xs:date(@from)`, `../@id/string()`, `concat(@a, '|', @b)` or `?id` for the context item.
/// Every item has the same keys each time then.
fn is_computed_from(ir: &Ir, start: Start) -> bool {
    let mut found = false;
    let mut pending = vec![(ir, start)];
    while let Some((ir, start)) = pending.pop() {
        if start.is(ir) {
            found = true;
            continue;
        }
        match &ir.unkept().kind {
            IrKind::Const(_) => {}
            IrKind::Step { .. } => {
                if !matches!(start, Start::Context) || !is_near(ir) {
                    return false;
                }
                found = true;
            }
            IrKind::Path { lhs, rhs } | IrKind::SimpleMap { lhs, rhs } => {
                if !leads_from(lhs, start) {
                    return false;
                }
                found = true;
                pending.push((rhs, Start::Context));
            }
            IrKind::Cast { .. }
            | IrKind::Unary { .. }
            | IrKind::Arithmetic(..)
            | IrKind::Concat(..)
            | IrKind::Sequence(_) => pending.extend(ir.children().into_iter().map(|ir| (ir, start))),
            IrKind::Lookup { base: Some(base), key } if is_constant(key) => pending.push((base, start)),
            IrKind::Lookup { base: None, key } if is_constant(key) && matches!(start, Start::Context) => found = true,
            IrKind::Call { function, args } if args.is_empty() => {
                let name = function.name();
                let is_known = name.namespace() == Some(namespaces::FN) && OF_CONTEXT.contains(&name.local_name());
                if !is_known || !matches!(start, Start::Context) {
                    return false;
                }
                found = true;
            }
            // Keys are computed for all items, also for those that a guard would leave out: functions
            // of the program could take long or call the same join again.
            IrKind::Call { function, args } if is_standard(function, args.len()) || is_entry(function) => {
                pending.extend(args.iter().map(|ir| (ir, start)));
            }
            _ => return false,
        }
    }
    found
}

/// Whether the expression is a step to attributes, children, the node itself or what it is in, with predicates
/// that only look at these.
fn is_near(ir: &Ir) -> bool {
    use Axis::{Ancestor, AncestorOrSelf, Attribute, Child, Parent, SelfAxis};
    matches!(&ir.kind, IrKind::Step { axis: Attribute | Child | SelfAxis | Parent | Ancestor | AncestorOrSelf, predicates, .. }
        if predicates.iter().all(is_pure))
}

/// Whether the function is `map:get` or `array:get`.
fn is_entry(function: &FunctionDefinition) -> bool {
    let name = function.name();
    matches!(name.namespace(), Some(namespaces::MAP | namespaces::ARRAY)) && name.local_name() == "get"
}

/// Whether a lookup finds the same each time: `?id`, `?1` or `?*`.
pub(crate) fn is_constant(key: &LookupKey) -> bool {
    match key {
        LookupKey::Name(_) | LookupKey::Integer(_) | LookupKey::Wildcard => true,
        LookupKey::Expr(key) => key.as_const().is_some(),
    }
}

/// Whether the expression is `start`, or a path with such steps from there.
fn leads_from(ir: &Ir, start: Start) -> bool {
    let mut ir = ir;
    while let IrKind::Path { lhs, rhs } = &ir.kind {
        if !is_near(rhs) {
            return false;
        }
        ir = lhs;
    }
    start.is(ir) || (matches!(start, Start::Context) && is_near(ir))
}

/// Whether the expression is a key of the context item.
fn is_key(ir: &Ir) -> bool {
    is_computed_from(ir, Start::Context)
}

/// The key for a step with these predicates, if an index can find its nodes.
pub(super) fn of_step(axis: Axis, predicates: &[Ir]) -> Option<StepKey> {
    // Positions in later predicates are those of the nodes that the index finds.
    let first = predicates.first().filter(|first| has_index(axis) && position_independent(first))?;
    // From one node, a constant finds the same each time, but not from one of its siblings after the other.
    // If only a certain one of them is wanted, it is found on the way sooner than all of them in an index.
    let has_position = !predicates.iter().all(position_independent);
    let key = of_predicate(first, varies);
    let key = key.or_else(|| of_predicate(first, |_| goes_beside(axis) && !has_position));
    key.filter(|key| suits(axis, &key.first, key.second.as_ref()))
}

/// The same for `$nodes[predicate]` and `$map?rows?*[predicate]`. Others have new items every time.
pub(super) fn of_filter(base: &Ir, predicate: &Ir) -> Option<StepKey> {
    (is_known_each_time(base) && position_independent(predicate)).then(|| of_predicate(predicate, varies)).flatten()
}

/// Whether the expression is a variable, or what lookups with constant keys find in one.
fn is_known_each_time(ir: &Ir) -> bool {
    let mut current = ir;
    while let IrKind::Lookup { base: Some(base), key } = &current.kind {
        if !is_constant(key) {
            return false;
        }
        current = base;
    }
    matches!(current.kind, IrKind::LocalVar { .. } | IrKind::ExternalVar { .. })
}

/// Whether there are indexes for steps along the axis.
fn has_index(axis: Axis) -> bool {
    matches!(axis, Axis::Child | Axis::Descendant | Axis::DescendantOrSelf | Axis::Attribute) || goes_beside(axis)
}

/// Whether an axis goes to nodes that have a place before or after the context node. The index is for
/// all nodes around it, and only finds equal keys.
pub(crate) fn goes_beside(axis: Axis) -> bool {
    matches!(axis, Axis::PrecedingSibling | Axis::FollowingSibling | Axis::Preceding | Axis::Following)
}

fn suits(axis: Axis, first: &Bound, second: Option<&Bound>) -> bool {
    !goes_beside(axis) || (first.op == ComparisonOp::Eq && second.is_none())
}

fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn new_key(first: Bound, second: Option<Bound>) -> StepKey {
    StepKey { id: next_id(), first, second, whole: false }
}

/// The comparison of a key, if `fits` accepts one operand as the key and the other as its value.
fn bound(condition: &Ir, fits: &dyn Fn(&Ir, &Ir) -> bool) -> Option<Bound> {
    let (op, a, b, single, compatible) = match &condition.kind {
        IrKind::GeneralCompare(op, a, b) => (*op, a, b, false, false),
        IrKind::ValueCompare(op, a, b) => (*op, a, b, true, false),
        // Others than `=` compare strings as numbers.
        IrKind::CompatibleCompare(op @ ComparisonOp::Eq, a, b) => (*op, a, b, false, true),
        _ => return None,
    };
    if op == ComparisonOp::Ne {
        return None;
    }
    // Value comparisons with several ancestors are errors, which an index would find for all nodes.
    let fits = |own: &Ir, other: &Ir| fits(own, other) && !(single && has_ancestors(own));
    if fits(a, b) {
        return Some(Bound { op, swapped: false, single, compatible });
    }
    fits(b, a).then(|| Bound { op: op.swapped(), swapped: true, single, compatible })
}

fn has_ancestors(ir: &Ir) -> bool {
    let mut pending = vec![ir];
    while let Some(ir) = pending.pop() {
        if matches!(ir.kind, IrKind::Step { axis: Axis::Ancestor | Axis::AncestorOrSelf, .. }) {
            return true;
        }
        pending.extend(ir.children());
    }
    false
}

fn is_below(op: ComparisonOp) -> bool {
    matches!(op, ComparisonOp::Lt | ComparisonOp::Le)
}

/// How much an index is worth: most for `=`, then for two of them with `or`, for two bounds, and
/// then for one.
fn worth(first: &Bound, second: Option<&Bound>) -> u32 {
    match (first.op, second) {
        (ComparisonOp::Eq, None) => 5,
        (ComparisonOp::Eq, Some(_)) => 4,
        (op, Some(second)) if is_below(op) != is_below(second.op) => 3,
        (_, Some(_)) => 2,
        (_, None) => 1,
    }
}

/// What an index can use of a conjunction: one condition, or two that are bounds, or two with
/// `=` of which one has to hold.
type Chosen<'i> = ((&'i Ir, Bound), Option<(&'i Ir, Bound)>);

/// `fits` accepts a key and its value, and `changes` tells whether it is worth an index for that
/// value. Of two conditions with `or`, one can be the same each time.
fn choose<'i>(
    conditions: &[&'i Ir],
    fits: &dyn Fn(&Ir, &Ir) -> bool,
    changes: &dyn Fn(&Ir) -> bool,
) -> Option<Chosen<'i>> {
    let changing = |own: &Ir, other: &Ir| changes(other) && fits(own, other);
    let bounds: Vec<(&Ir, Bound)> = conditions.iter().filter_map(|c| Some((*c, bound(c, &changing)?))).collect();
    if let Some(equality) = bounds.iter().find(|(_, b)| b.op == ComparisonOp::Eq) {
        return Some((*equality, None));
    }
    let either = conditions.iter().find_map(|condition| {
        let IrKind::Or(a, b) = &condition.kind else { return None };
        let (first, second) = (equality(a, fits)?, equality(b, fits)?);
        let is_worth_it = equality(a, &changing).is_some() || equality(b, &changing).is_some();
        is_worth_it.then_some(((&**a, first), Some((&**b, second))))
    });
    if either.is_some() {
        return either;
    }
    let (first, others) = bounds.split_first()?;
    let opposite = others.iter().find(|(_, b)| is_below(b.op) != is_below(first.1.op));
    Some((*first, opposite.or(others.first()).copied()))
}

fn equality(condition: &Ir, fits: &dyn Fn(&Ir, &Ir) -> bool) -> Option<Bound> {
    bound(condition, fits).filter(|bound| bound.op == ComparisonOp::Eq)
}

/// A hint with copies of the conditions.
fn hint_of(chosen: &Chosen<'_>) -> Option<Ir> {
    let left = &mut MAX_COPIED.clone();
    let ((first, bound), second) = chosen;
    let mut condition = copy(first, left)?;
    if let Some((second, _)) = second {
        let (span, ty) = (condition.span, condition.ty.clone());
        let (first, second) = (Box::new(condition), Box::new(copy(second, left)?));
        let is_either = bound.op == ComparisonOp::Eq;
        let kind = if is_either { IrKind::Or(first, second) } else { IrKind::And(first, second) };
        condition = Ir { kind, span, ty };
    }
    Some(hint(condition))
}

/// Whether the operands are a key and a value for a predicate.
fn fits_predicate(own: &Ir, other: &Ir) -> bool {
    is_key(own) && is_independent(other)
}

/// The same where other conditions are guards.
fn fits_guarded(own: &Ir, other: &Ir) -> bool {
    fits_predicate(own, other) && !calls_program(other)
}

/// Which of both applies to these conditions.
fn fits_among(conditions: &[&Ir]) -> fn(&Ir, &Ir) -> bool {
    if conditions.len() > 1 { fits_guarded } else { fits_predicate }
}

/// The key for a predicate, if `changes` accepts what is compared with it.
fn of_predicate(predicate: &Ir, changes: impl Fn(&Ir) -> bool) -> Option<StepKey> {
    let predicate = match &predicate.kind {
        IrKind::Hint(condition) => condition,
        _ => predicate,
    };
    let changing = |own: &Ir, other: &Ir| changes(other) && fits_predicate(own, other);
    if matches!(predicate.kind, IrKind::Or(..)) {
        let ((_, first), second) = choose(&[predicate], &fits_predicate, &changes)?;
        return Some(new_key(first, second.map(|(_, bound)| bound)));
    }
    if let IrKind::And(a, b) = &predicate.kind {
        let (first, second) = (bound(a, &changing)?, bound(b, &changing)?);
        let are_bounds = first.op != ComparisonOp::Eq && second.op != ComparisonOp::Eq;
        return are_bounds.then(|| new_key(first, Some(second)));
    }
    bound(predicate, &changing).map(|first| new_key(first, None))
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

/// Whether the expression is a key of the variable.
fn is_key_of(ir: &Ir, slot: usize) -> bool {
    is_computed_from(ir, Start::Variable(slot))
}

/// Makes the context item of the variable that a key is computed from.
fn from_context(ir: &mut Ir, slot: usize) {
    let start = Start::Variable(slot);
    let mut pending = vec![ir];
    while let Some(ir) = pending.pop() {
        let goes_on = matches!(&ir.kind, IrKind::Path { lhs, .. } | IrKind::SimpleMap { lhs, .. } if start.is(lhs));
        if goes_on || start.is(ir) {
            // A path brings what comes in another order, or twice, into the order of the document.
            let keeps_path = matches!(&ir.kind, IrKind::Path { rhs, .. }
                if matches!(rhs.kind, IrKind::Sequence(_) | IrKind::SimpleMap { .. }));
            if keeps_path {
                if let IrKind::Path { lhs, .. } = &mut ir.kind {
                    lhs.kind = IrKind::ContextItem;
                }
                continue;
            }
            let kind = std::mem::replace(&mut ir.kind, IrKind::ContextItem);
            if let IrKind::Path { rhs, .. } | IrKind::SimpleMap { rhs, .. } = kind {
                *ir = *rhs;
            }
            continue;
        }
        match &mut ir.kind {
            IrKind::Path { lhs, .. } | IrKind::SimpleMap { lhs, .. } => pending.push(lhs),
            IrKind::Cast { expr, .. } => pending.push(expr),
            IrKind::Lookup { base: Some(base), .. } => pending.push(base),
            IrKind::Unary { operand, .. } => pending.push(operand),
            IrKind::Arithmetic(_, a, b) | IrKind::Concat(a, b) => pending.extend([&mut **a, &mut **b]),
            IrKind::Sequence(args) | IrKind::Call { args, .. } => pending.extend(args),
            _ => {}
        }
    }
}

/// The same for the keys of a condition from [`hint_of`].
fn keys_from_context(condition: &mut Ir, slot: usize, chosen: &Chosen<'_>) {
    let change = |condition: &mut Ir, bound: &Bound| {
        if let IrKind::GeneralCompare(_, a, b) | IrKind::ValueCompare(_, a, b) | IrKind::CompatibleCompare(_, a, b) =
            &mut condition.kind
        {
            from_context(if bound.swapped { b } else { a }, slot);
        }
    };
    let IrKind::Hint(condition) = &mut condition.kind else { return };
    match (&mut condition.kind, chosen) {
        (IrKind::And(a, b) | IrKind::Or(a, b), ((_, first), Some((_, second)))) => {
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
        from_context(a, slot);
    } else if fits(b, a) {
        from_context(b, slot);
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
    copy_with(ir, left, &[])
}

/// The values of variables that `let` binds after the one of a loop.
type Values<'i> = [(usize, &'i Ir)];

/// The same with the values in place of their variables. A value can have the variables before it.
fn copy_with(ir: &Ir, left: &mut usize, values: &Values<'_>) -> Option<Ir> {
    *left = left.checked_sub(1)?;
    if let IrKind::LocalVar { slot, .. } = &ir.kind {
        if let Some(place) = values.iter().rposition(|(known, _)| known == slot) {
            let (before, _) = values.split_at(place);
            return copy_with(values.get(place)?.1, left, before);
        }
    }
    let mut copy = |ir: &Ir| copy_with(ir, left, values);
    let mut pair = |a: &Ir, b: &Ir| Some((Box::new(copy(a)?), Box::new(copy(b)?)));
    let kind = match &ir.kind {
        IrKind::Query(query) => match &**query {
            QueryIr::Kept { expr, .. } => return copy(expr),
            _ => return None,
        },
        IrKind::ContextItem => IrKind::ContextItem,
        IrKind::Root => IrKind::Root,
        IrKind::Const(value) => IrKind::Const(value.clone()),
        IrKind::LocalVar { slot, name } => IrKind::LocalVar { slot: *slot, name: name.clone() },
        IrKind::ExternalVar { index, name } => IrKind::ExternalVar { index: *index, name: name.clone() },
        IrKind::Path { lhs, rhs } => {
            let (lhs, rhs) = pair(lhs, rhs)?;
            IrKind::Path { lhs, rhs }
        }
        IrKind::SimpleMap { lhs, rhs } => {
            let (lhs, rhs) = pair(lhs, rhs)?;
            IrKind::SimpleMap { lhs, rhs }
        }
        IrKind::Or(a, b) => {
            let (a, b) = pair(a, b)?;
            IrKind::Or(a, b)
        }
        IrKind::Sequence(items) => IrKind::Sequence(items.iter().map(copy).collect::<Option<_>>()?),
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
        IrKind::CompatibleCompare(op, a, b) => {
            let (a, b) = pair(a, b)?;
            IrKind::CompatibleCompare(*op, a, b)
        }
        IrKind::Unary { negate, operand } => IrKind::Unary { negate: *negate, operand: Box::new(copy(operand)?) },
        IrKind::Cast { expr, target, optional } => {
            IrKind::Cast { expr: Box::new(copy(expr)?), target: target.clone(), optional: *optional }
        }
        IrKind::Call { function, args } => {
            let args = args.iter().map(&mut copy).collect::<Option<_>>()?;
            IrKind::Call { function: std::sync::Arc::clone(function), args }
        }
        IrKind::Step { axis, test, predicates, .. } => {
            let predicates = predicates.iter().map(copy).collect::<Option<_>>()?;
            IrKind::Step { axis: *axis, test: test.clone(), predicates, key: None }
        }
        IrKind::Lookup { base, key } => {
            let base = match base {
                Some(base) => Some(Box::new(copy(base)?)),
                None => None,
            };
            let key = match key {
                LookupKey::Name(name) => LookupKey::Name(name.clone()),
                LookupKey::Integer(number) => LookupKey::Integer(number.clone()),
                LookupKey::Expr(key) => LookupKey::Expr(Box::new(copy(key)?)),
                LookupKey::Wildcard => LookupKey::Wildcard,
            };
            IrKind::Lookup { base, key }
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

/// The places for hints about the items of an expression: one for each of its parts that
/// can have an index.
fn places_of_hints(input: &mut Ir) -> Vec<&mut Ir> {
    let mut places = Vec::new();
    let mut pending = vec![input];
    while let Some(ir) = pending.pop() {
        let fits = match &ir.kind {
            IrKind::Step { axis: Axis::Child | Axis::Descendant, test, predicates, .. } => {
                !matches!(**test, NodeTest::Kind(KindTest::Document(_)))
                    && !predicates.iter().any(|p| matches!(p.kind, IrKind::Hint(_)))
            }
            _ => is_known_each_time(ir),
        };
        if fits {
            places.push(ir);
            continue;
        }
        match &mut ir.kind {
            IrKind::Path { rhs, .. } => pending.push(rhs),
            // Items that are left out of the others do not matter if they would be left out later.
            IrKind::Set(SetOp::Union, a, b) => pending.extend([&mut **a, &mut **b]),
            IrKind::Set(SetOp::Intersect | SetOp::Except, a, _) => pending.push(a),
            IrKind::Sequence(parts) => pending.extend(parts),
            // A type declared for each item: all were checked before there is an index.
            IrKind::Query(query) => {
                if let QueryIr::Checked { expr, each: true, .. } = &mut **query {
                    pending.push(expr);
                }
            }
            _ => {}
        }
    }
    places
}

/// The variables that are bound after that of a loop.
#[derive(Clone, Default)]
pub(super) struct Later<'i> {
    slots: Vec<usize>,
    /// Those of `let`, if their values can be used in their place.
    values: Vec<(usize, &'i Ir)>,
    /// A `where` comes before the condition. The values of the condition are evaluated for a hint
    /// also where it is false, so they must not call functions of the program, which could call
    /// the same expression again without end.
    guarded: bool,
}

impl<'i> Later<'i> {
    fn bind(&mut self, slot: usize, value: &'i Ir) {
        self.slots.push(slot);
        if !self.guarded && is_independent(value) {
            self.values.push((slot, value));
        }
    }

    /// The comparisons of a condition that have such variables, with their values instead.
    fn replaced(&self, condition: &Ir) -> Vec<Ir> {
        let mut out = Vec::new();
        if self.values.is_empty() {
            return out;
        }
        for condition in conjuncts(condition) {
            let is_comparison =
                matches!(condition.kind, IrKind::GeneralCompare(..) | IrKind::ValueCompare(..) | IrKind::Or(..));
            if is_comparison && self.values.iter().any(|(slot, _)| uses(condition, *slot)) {
                out.extend(copy_with(condition, &mut MAX_COPIED.clone(), &self.values));
            }
        }
        out
    }

    /// The same for a condition: its other parts are guards too.
    fn within(&self, condition: &Ir) -> Later<'i> {
        let mut later = self.clone();
        later.guarded |= conjuncts(condition).len() > 1;
        later
    }

    /// Whether the variables are not needed, nor anything that a guard is for.
    fn are_unused(&self, ir: &Ir) -> bool {
        !self.slots.iter().any(|slot| uses(ir, *slot)) && !(self.guarded && calls_program(ir))
    }
}

/// Whether the expression calls a function that is not a standard one.
fn calls_program(ir: &Ir) -> bool {
    let mut pending = vec![ir];
    while let Some(ir) = pending.pop() {
        match &ir.kind {
            IrKind::Call { function, .. } if function.name().namespace() != Some(namespaces::FN) => return true,
            IrKind::DynamicCall { .. } => return true,
            IrKind::Query(query) if !matches!(**query, QueryIr::Kept { .. }) => return true,
            _ => pending.extend(ir.children()),
        }
    }
    false
}

/// Adds a hint to `input` if one of the conditions that all items have to satisfy to be of
/// use compares a key of the variable `slot`, which has them, with something else. The
/// variables in `later` are not known yet when the items are visited.
///
/// The condition also stays where it is, so that only errors can get lost: those of items
/// that do not satisfy it, which XPath 3.1 §2.3.4 allows.
fn narrow(slot: usize, input: &mut Ir, conditions: &[&Ir], later: &Later<'_>) -> bool {
    let fits = |own: &Ir, other: &Ir| {
        is_key_of(own, slot) && !uses(other, slot) && later.are_unused(other) && is_independent(other)
    };
    let Some(chosen) = choose(conditions, &fits, &varies) else { return false };
    let mut narrowed = false;
    for place in places_of_hints(input) {
        let Some(mut condition) = hint_of(&chosen) else { break };
        keys_from_context(&mut condition, slot, &chosen);
        if let IrKind::Step { predicates, .. } = &mut place.kind {
            predicates.push(condition);
        } else {
            let span = place.span;
            let base = Box::new(std::mem::replace(place, Ir::new(IrKind::ContextItem, span)));
            *place = Ir::new(IrKind::Filter { base, predicate: Box::new(condition), key: None }, span);
        }
        narrowed = true;
    }
    narrowed
}

/// Whether the value is the same for every item of a loop, if it is evaluated with the focus
/// of the loop.
fn is_independent_of_item(ir: &Ir) -> bool {
    let mut pending = vec![ir];
    while let Some(ir) = pending.pop().map(Ir::unkept) {
        match &ir.kind {
            IrKind::ContextItem | IrKind::Root | IrKind::Step { .. } => {}
            IrKind::Path { lhs, .. } => pending.push(lhs),
            IrKind::Call { function, args } if !is_context_free(function, args.len()) => return false,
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
    variables_of(predicate).is_some_and(|variables| variables.is_empty())
}

/// How many variables there can be in the predicates of a path that is kept.
const MAX_VARIABLES: usize = 4;

/// The variables in a predicate that only looks at them, the node and its place.
fn variables_of(predicate: &Ir) -> Option<Vec<&Ir>> {
    let mut variables = Vec::new();
    let mut pending = vec![predicate];
    while let Some(ir) = pending.pop().map(Ir::unkept) {
        let is_known = match &ir.kind {
            IrKind::Const(_)
            | IrKind::ContextItem
            | IrKind::Step { .. }
            | IrKind::Path { .. }
            | IrKind::Or(..)
            | IrKind::And(..)
            | IrKind::GeneralCompare(..)
            | IrKind::ValueCompare(..)
            | IrKind::CompatibleCompare(..)
            | IrKind::Compatible(..)
            | IrKind::Arithmetic(..)
            | IrKind::Concat(..)
            | IrKind::Cast { .. }
            | IrKind::Unary { .. } => true,
            IrKind::Lookup { key, .. } => is_constant(key),
            IrKind::LocalVar { .. } | IrKind::ExternalVar { .. } => {
                variables.push(ir);
                variables.len() <= MAX_VARIABLES
            }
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
                    "node-name",
                    "namespace-uri",
                    "generate-id",
                    "lower-case",
                    "upper-case",
                    "substring",
                    "substring-before",
                    "substring-after",
                    "translate",
                    "round",
                    "abs",
                ];
                name.namespace() == Some(namespaces::FN) && known.contains(&name.local_name())
            }
            _ => false,
        };
        if !is_known {
            return None;
        }
        pending.extend(ir.children());
    }
    Some(variables)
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
        IrKind::Root | IrKind::ContextItem => true,
        _ if is_known_each_time(current) => true,
        IrKind::Call { function, args } => {
            function.name().namespace() == Some(namespaces::FN)
                && function.name().local_name() == "doc"
                && matches!(args.as_slice(), [arg] if matches!(arg.kind, IrKind::Const(_)))
        }
        _ => is_step(current),
    }
}

/// Marks what is the same each time that the comparison is evaluated, as `/r/limit` in
/// `/r/a[@n = /r/limit]` or `max(/r/a/@n)` in `/r/a[@n = max(/r/a/@n)]`.
#[inline(never)]
pub(super) fn keep_operands(a: &mut Ir, b: &mut Ir) {
    let mut pending = vec![a, b];
    while let Some(ir) = pending.pop() {
        if keep_operand(ir) {
            continue;
        }
        match &mut ir.kind {
            IrKind::Arithmetic(_, a, b) | IrKind::Concat(a, b) => pending.extend([&mut **a, &mut **b]),
            IrKind::Cast { expr, .. } => pending.push(expr),
            IrKind::Unary { operand, .. } => pending.push(operand),
            IrKind::Call { function, args } if is_context_free(function, args.len()) => pending.extend(args),
            _ => {}
        }
    }
}

/// Keeps an operand if it is a long path or made of one. Those that version 0.4.0 has kept as well take a step each
/// time that they are needed.
fn keep_operand(ir: &mut Ir) -> bool {
    let Some(kept) = to_keep(ir.unkept(), None) else { return false };
    match &mut ir.kind {
        IrKind::Query(query) => {
            if let QueryIr::Kept { free, .. } = &mut **query {
                *free = kept.is_new;
            }
        }
        _ => {
            let free = kept.is_new;
            keep(ir, kept, free);
        }
    }
    true
}

fn keep(ir: &mut Ir, kept: ToKeep, free: bool) {
    let (span, ty) = (ir.span, ir.ty.clone());
    let expr = std::mem::replace(ir, Ir::new(IrKind::ContextItem, span));
    let kept = QueryIr::Kept { id: next_id(), start: kept.start, variables: kept.variables, expr, free };
    *ir = Ir { kind: IrKind::Query(Box::new(kept)), span, ty };
}

/// The same for the sequence that `fn:index-of` searches.
#[inline(never)]
pub(super) fn keep_searched(function: &QName, args: &mut [Ir]) {
    if let ([all, _], "index-of", Some(namespaces::FN)) = (args, function.local_name(), function.namespace()) {
        keep_operand(all);
    }
}

/// The same for `count(//a)` and other calls that make one value of many nodes, wherever they are. They are often
/// in a loop or a template, and give the same each time. `is_outer` tells whether a variable is bound outside of the loop.
#[inline(never)]
pub(super) fn keep_aggregate(ir: &mut Ir, is_outer: &dyn Fn(usize) -> bool) {
    if matches!(ir.kind, IrKind::Call { .. }) {
        if let Some(kept) = to_keep(ir, Some(is_outer)) {
            keep(ir, kept, true);
        }
    }
}

/// The same for `(//a)[$i]` and `$s[@b][$i + 1]`, which are in a loop most of the time.
fn keep_input(base: &mut Ir, predicate: &Ir, is_outer: &dyn Fn(usize) -> bool) {
    let is_variable = matches!(predicate.kind, IrKind::LocalVar { .. } | IrKind::ExternalVar { .. });
    if is_variable || crate::eval::is_calculated(predicate) {
        if let Some(kept) = to_keep(base, Some(is_outer)) {
            keep(base, kept, true);
        }
    }
}

/// Prepares an index for a comparison such as `@id = preceding-sibling::a/@id`.
#[inline(never)]
pub(super) fn look_beside(ir: &mut Ir) {
    let Some((key, axis, test, sides)) = beside(ir) else { return };
    let mut plain = std::mem::replace(ir, Ir::new(IrKind::ContextItem, ir.span));
    plain.ty = super::types::StaticType::boolean();
    ir.kind = IrKind::Query(Box::new(QueryIr::Beside(Box::new(BesideIr { key, axis, test, sides, plain }))));
}

/// The step to the nodes beside the context node that a path starts with.
fn step_beside(ir: &Ir) -> Option<(Axis, NodeTest)> {
    let mut head = ir;
    while let IrKind::Path { lhs, .. } = &head.kind {
        head = lhs;
    }
    match &head.kind {
        IrKind::Step { axis, test, predicates, .. } if goes_beside(*axis) && predicates.is_empty() => {
            Some((*axis, NodeTest::clone(test)))
        }
        _ => None,
    }
}

fn beside(ir: &Ir) -> Option<(StepKey, Axis, NodeTest, Sides)> {
    let fits = |own: &Ir, other: &Ir| step_beside(own).is_some() && (is_key(other) || is_independent_of_item(other));
    let first = equality(ir, &fits).filter(|bound| !bound.single)?;
    let (IrKind::GeneralCompare(_, a, b) | IrKind::CompatibleCompare(_, a, b)) = &ir.kind else { return None };
    let (own, other) = if first.swapped { (b, a) } else { (a, b) };
    let (axis, test) = step_beside(own)?;
    let left = &mut MAX_COPIED.clone();
    let (mut own, other) = (copy(own, left)?, copy(other, left)?);
    without_start(&mut own);
    is_key(&own).then(|| (new_key(first, None), axis, test, Sides { own, other }))
}

/// Makes `b/c` of `a/b/c`, and the context item of a single step.
fn without_start(ir: &mut Ir) {
    match &mut ir.kind {
        IrKind::Path { lhs, .. } if matches!(lhs.kind, IrKind::Path { .. }) => without_start(lhs),
        IrKind::Path { rhs, .. } => {
            let rest = std::mem::replace(&mut **rhs, Ir::new(IrKind::ContextItem, ir.span));
            *ir = rest;
        }
        _ => ir.kind = IrKind::ContextItem,
    }
}

/// Whether a call looks at all items of its argument.
fn goes_through(ir: &Ir) -> bool {
    matches!(&ir.kind, IrKind::Call { function, .. }
        if matches!(function.name().local_name(), "max" | "min" | "sum" | "avg" | "distinct-values"))
}

/// Whether a path only goes up: `..`, `../..`, `$a/..`, `ancestor::x` or `ancestor::x[1]`. It leads to the same node from
/// many others.
fn goes_up(ir: &Ir) -> bool {
    let mut current = ir;
    while let IrKind::Path { lhs, rhs } = &current.kind {
        if !is_parent(rhs) {
            return false;
        }
        current = lhs;
    }
    match &current.kind {
        IrKind::Step { axis: Axis::Ancestor | Axis::AncestorOrSelf, predicates, .. } if std::ptr::eq(current, ir) => {
            matches!(predicates.as_slice(), [] | [Ir { kind: IrKind::Const(_), .. }])
        }
        IrKind::LocalVar { .. } | IrKind::ExternalVar { .. } => !std::ptr::eq(current, ir),
        _ => is_parent(current),
    }
}

fn is_parent(ir: &Ir) -> bool {
    matches!(&ir.kind, IrKind::Step { axis: Axis::Parent, predicates, .. } if predicates.is_empty())
}

/// Whether there is at most one item for each item before it, which is found as fast as it could be remembered.
fn selects_one(ir: &Ir) -> bool {
    let mut pending = vec![ir];
    while let Some(ir) = pending.pop() {
        match &ir.kind {
            IrKind::ContextItem | IrKind::Const(_) => {}
            IrKind::Step { axis: Axis::Attribute, test, .. } if matches!(**test, NodeTest::Name(_)) => {}
            IrKind::Step { axis: Axis::Parent | Axis::SelfAxis, .. } => {}
            IrKind::Path { .. } | IrKind::SimpleMap { .. } | IrKind::Cast { .. } | IrKind::Call { .. } => {
                pending.extend(ir.children());
            }
            _ => return false,
        }
    }
    true
}

/// What the value of a path depends on that is long enough to keep its nodes, or what a function computes from them.
struct ToKeep {
    start: Ir,
    /// The variables in its predicates.
    variables: Vec<Ir>,
    /// Whether version 0.4.0 did not keep it.
    is_new: bool,
}

/// Whether, and with what, to keep a value. Behind a local variable there have to be two steps, or it is one
/// that `is_outer` accepts: the variable of a loop has another value each time.
fn to_keep(ir: &Ir, is_outer: Option<&dyn Fn(usize) -> bool>) -> Option<ToKeep> {
    let mut path = ir;
    while let IrKind::Call { function, args } = &path.kind {
        let name = function.name();
        let is_known = name.namespace() == Some(namespaces::FN)
            && matches!(name.local_name(), "max" | "min" | "sum" | "avg" | "count" | "distinct-values" | "data");
        let (first, others) = args.split_first()?;
        if !is_known || !others.iter().all(|arg| matches!(arg.kind, IrKind::Const(_))) {
            return None;
        }
        path = first.unkept();
    }
    let (mut steps, mut is_new, mut is_long, mut is_entry) = (0, false, false, false);
    let mut variables: Vec<&Ir> = Vec::new();
    let mut is_fixed = |ir| variables_of(ir).map(|found| variables.extend(found)).is_some();
    while !goes_up(path) {
        let start = match &path.kind {
            IrKind::Path { lhs, rhs } | IrKind::SimpleMap { lhs, rhs } if is_fixed(rhs) => {
                is_long |= !selects_one(rhs);
                lhs
            }
            IrKind::Filter { base, predicate, .. } if is_fixed(predicate) => {
                is_new = true;
                base
            }
            IrKind::Path { .. } | IrKind::SimpleMap { .. } | IrKind::Filter { .. } => return None,
            IrKind::Lookup { base: Some(base), key } if is_constant(key) => {
                (is_new, is_entry) = (true, true);
                is_long |= matches!(key, LookupKey::Wildcard);
                base
            }
            _ => break,
        };
        steps += 1;
        path = start.unkept();
    }
    // An entry of a map is found as fast as it could be remembered.
    if is_entry && !is_long && is_outer.is_none() {
        return None;
    }
    // `max($s)` goes through all of it.
    if steps == 0 && !(is_outer.is_some() && goes_through(ir)) {
        return None;
    }
    match &path.kind {
        IrKind::Root | IrKind::ExternalVar { .. } => {}
        IrKind::LocalVar { slot, .. } if is_outer.map_or(steps >= 2, |is_outer| is_outer(*slot)) => {}
        // `$nodes/@id` can be many.
        IrKind::LocalVar { .. } if is_outer.is_none() && path.ty.max == super::types::Max::Many => is_new = true,
        // `../a` is the same for all siblings, and so is `$a/../a`.
        _ if is_long && goes_up(path) => is_new = true,
        _ => return None,
    }
    let start = copy(path, &mut MAX_COPIED.clone())?;
    if variables.is_empty() {
        return Some(ToKeep { start, variables: Vec::new(), is_new });
    }
    let is_loop =
        |ir: &Ir| matches!((&ir.kind, is_outer), (IrKind::LocalVar { slot, .. }, Some(is_outer)) if !is_outer(*slot));
    if variables.len() > MAX_VARIABLES || variables.iter().any(|ir| is_loop(ir)) {
        return None;
    }
    let variables = variables.into_iter().map(|ir| copy(ir, &mut MAX_COPIED.clone())).collect::<Option<_>>()?;
    Some(ToKeep { start, variables, is_new: true })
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
    if let IrKind::Step { axis, key: Some(key), predicates, .. } = &mut step.kind {
        // Positions count from the node that a step starts at, which is the parent for these axes.
        let has_places = || matches!(axis, Axis::Child | Axis::Attribute);
        key.whole = whole && (predicates.iter().all(position_independent) || has_places());
    }
}

pub(super) fn is_not(name: &QName) -> bool {
    name.namespace() == Some(namespaces::FN) && name.local_name() == "not"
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
fn lookup(slot: usize, input: &Ir, conditions: &[&Ir], later: &Later<'_>) -> Option<Box<Lookup>> {
    if !is_fixed(input) {
        return None;
    }
    let fits = |own: &Ir, other: &Ir| {
        is_key_of(own, slot) && !uses(other, slot) && later.are_unused(other) && is_independent_of_item(other)
    };
    let (first, second) = choose(conditions, &fits, &|other: &Ir| !matches!(other.kind, IrKind::Const(_)))?;
    let left = &mut MAX_COPIED.clone();
    let mut sides = |(condition, bound): (&Ir, Bound)| {
        let (IrKind::GeneralCompare(_, a, b) | IrKind::ValueCompare(_, a, b) | IrKind::CompatibleCompare(_, a, b)) =
            &condition.kind
        else {
            return None;
        };
        let (own, other) = if bound.swapped { (b, a) } else { (a, b) };
        let (mut own, other) = (copy(own, left)?, copy(other, left)?);
        from_context(&mut own, slot);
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
pub(super) fn prepare(slot: usize, input: &mut Ir, condition: &Ir, later: &Later<'_>) -> Option<Prepared> {
    let later = &later.within(condition);
    let replaced = later.replaced(condition);
    let mut conditions: Vec<&Ir> = conjuncts(condition).into_iter().chain(&replaced).collect();
    let implied = implied_by(&conditions);
    conditions.extend(&implied);
    if narrow(slot, input, &conditions, later) {
        return Some(Prepared::Hint);
    }
    lookup(slot, input, &conditions, later).map(Prepared::Lookup)
}

/// The same where a hint would change the positions of the items.
fn prepare_lookup(slot: usize, input: &Ir, condition: &Ir, later: &Later<'_>) -> Option<Prepared> {
    let later = &later.within(condition);
    let replaced = later.replaced(condition);
    let mut conditions: Vec<&Ir> = conjuncts(condition).into_iter().chain(&replaced).collect();
    let implied = implied_by(&conditions);
    conditions.extend(&implied);
    lookup(slot, input, &conditions, later).map(Prepared::Lookup)
}

/// Looks for the conditions in `for $x in E let $y := F where C return R` and the like.
fn prepare_by_body(slot: usize, input: &mut Ir, body: &Ir) -> Option<Box<Lookup>> {
    let mut later = Later::default();
    let mut body = body;
    loop {
        body = match &body.kind {
            IrKind::Let { slot, value, body } => {
                later.bind(*slot, value);
                body
            }
            IrKind::For { slot, body, .. } => {
                later.slots.push(*slot);
                body
            }
            IrKind::If { condition, then_branch, else_branch } if is_nothing(else_branch) => {
                if let Some(prepared) = prepare(slot, input, condition, &later) {
                    return prepared.into_lookup();
                }
                later.guarded = true;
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
        let mut later = Later { slots: position.iter().copied().collect(), values: Vec::new(), guarded: false };
        for clause in after.iter() {
            match clause {
                ClauseIr::Let { slot, value } => later.bind(*slot, value),
                ClauseIr::For { slot, position, .. } => later.slots.extend(std::iter::once(*slot).chain(*position)),
                ClauseIr::Where(condition) => {
                    let prepared = if needs_input {
                        prepare_lookup(*slot, input, condition, &later)
                    } else {
                        prepare(*slot, input, condition, &later)
                    };
                    if let Some(prepared) = prepared {
                        *place = prepared.into_lookup();
                        break;
                    }
                    later.guarded = true;
                }
                _ => break,
            }
        }
    }
}

/// What holds for each node that a condition with a step like `c[@ref = $x]` accepts, if there can be an index for it:
/// `c/@ref = $x`.
fn implied(condition: &Ir) -> Option<Ir> {
    let mut path = condition;
    while let IrKind::Call { function, args } = &path.kind {
        let name = function.name();
        let is_exists = name.is(Some(namespaces::FN), "exists");
        path = args.first().filter(|_| is_exists || name.is(Some(namespaces::FN), "boolean"))?;
        // `exists(boolean(…))` is always true.
        if is_exists {
            break;
        }
    }
    let path = path.unkept();
    let (start, step) = match &path.kind {
        IrKind::Path { lhs, rhs } => (Some(lhs), &**rhs),
        _ => (None, path),
    };
    let IrKind::Step { axis, test, predicates, .. } = &step.kind else { return None };
    let fits = |own: &Ir, other: &Ir| varies(other) && fits_guarded(own, other);
    // Also behind positions, which leave out more.
    let mut conditions = predicates.iter().flat_map(conjuncts);
    let (inner, bound) = conditions.find_map(|c| Some((c, equality(c, &fits).filter(|bound| !bound.single)?)))?;
    let left = &mut MAX_COPIED.clone();
    let any = |kind| Ir::new(kind, condition.span);
    let mut nodes = any(IrKind::Step { axis: *axis, test: test.clone(), predicates: Vec::new(), key: None });
    if let Some(start) = start {
        nodes = any(IrKind::Path { lhs: Box::new(copy(start, left)?), rhs: Box::new(nodes) });
    }
    let mut implied = copy(inner, left)?;
    if let IrKind::GeneralCompare(_, a, b) | IrKind::CompatibleCompare(_, a, b) = &mut implied.kind {
        let own = if bound.swapped { b } else { a };
        let key = std::mem::replace(&mut **own, any(IrKind::ContextItem));
        **own = any(IrKind::Path { lhs: Box::new(nodes), rhs: Box::new(key) });
    }
    Some(implied)
}

fn implied_by(conditions: &[&Ir]) -> Vec<Ir> {
    conditions.iter().filter_map(|condition| implied(condition)).collect()
}

/// Puts a hint in front of the predicates of a step if there is a better index for a part of
/// them, or for a hint from elsewhere, than for the first one.
pub(super) fn arrange(axis: Axis, predicates: &mut Vec<Ir>) {
    // Those behind a position do not say what is counted for it.
    let ahead = predicates.iter().take_while(|p| position_independent(p)).count();
    if !has_index(axis) || ahead == 0 {
        return;
    }
    let is_hint = |p: &Ir| matches!(p.kind, IrKind::Hint(_));
    // See `of_step`.
    let any = goes_beside(axis) && ahead == predicates.len();
    let hint = {
        let predicates = &predicates[..ahead];
        let mut conditions: Vec<&Ir> = predicates.iter().flat_map(conjuncts).collect();
        let implied = implied_by(&conditions);
        conditions.extend(&implied);
        let fits = fits_among(&conditions);
        let chosen = choose(&conditions, &fits, &varies);
        let Some(chosen) = chosen.or_else(|| choose(&conditions, &fits, &|_| any)) else { return };
        if !suits(axis, &chosen.0.1, chosen.1.as_ref().map(|(_, bound)| bound)) {
            return;
        }
        let first = predicates.iter().find(|p| !is_hint(p));
        let first = first.and_then(|p| of_predicate(p, |other| varies(other) || any));
        let known = first.map_or(0, |key| worth(&key.first, key.second.as_ref()));
        if worth(&chosen.0.1, chosen.1.as_ref().map(|(_, b)| b)) > known { hint_of(&chosen) } else { None }
    };
    predicates.retain(|p| !is_hint(p));
    if let Some(hint) = hint {
        predicates.insert(0, hint);
    }
}

/// Makes `path/step[predicate]` of `(path/step)[predicate]`, if there is an index for the
/// predicate, which does not depend on positions.
#[inline(never)]
pub(super) fn move_into_step(base: &mut Ir, predicate: &mut Ir) -> bool {
    let conditions = conjuncts(predicate);
    if !position_independent(predicate) || choose(&conditions, &fits_among(&conditions), &varies).is_none() {
        return false;
    }
    let span = predicate.span;
    let fixed = match &base.kind {
        IrKind::Path { lhs, rhs } if matches!(rhs.kind, IrKind::Step { .. }) => {
            Some(is_fixed(lhs) && matches!(lhs.kind, IrKind::Path { .. } | IrKind::Step { .. }))
        }
        IrKind::Step { .. } => Some(false),
        _ => None,
    };
    let Some(fixed) = fixed else { return false };
    let step = if let IrKind::Path { rhs, .. } = &mut base.kind { rhs } else { base };
    let IrKind::Step { axis, predicates, key, .. } = &mut step.kind else { return false };
    if !has_index(*axis) || goes_beside(*axis) {
        return false;
    }
    predicates.push(std::mem::replace(predicate, Ir::new(IrKind::ContextItem, span)));
    arrange(*axis, predicates);
    *key = of_step(*axis, predicates);
    mark_whole(step, fixed);
    true
}

/// The same for `$nodes[predicate]`, and `$nodes[a][b]` becomes `$nodes[a and b]` for two
/// bounds.
#[inline(never)]
pub(super) fn arrange_filter(base: &mut Ir, predicate: &mut Ir, is_outer: &dyn Fn(usize) -> bool) {
    keep_input(base, predicate, is_outer);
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
    if !is_known_each_time(base) || of_predicate(predicate, varies).is_some() {
        return;
    }
    let mut conditions = conjuncts(predicate);
    let implied = implied_by(&conditions);
    conditions.extend(&implied);
    let Some(hint) = choose(&conditions, &fits_among(&conditions), &varies).as_ref().and_then(hint_of) else { return };
    let ty = base.ty.or_empty();
    let key = of_predicate(&hint, varies);
    let inner = Box::new(std::mem::replace(base, nothing()));
    *base = Ir { kind: IrKind::Filter { base: inner, predicate: Box::new(hint), key }, span, ty };
}
