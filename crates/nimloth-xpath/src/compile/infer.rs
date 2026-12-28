//! Static type inference, static type errors and type-driven rewrites.
//!
//! The pass annotates every IR node with a [`StaticType`], tracking the
//! static type of the focus (through paths, simple maps and predicates) and
//! of local variables.
//!
//! **Static type errors.** XPath 3.1 §2.3.1 allows an implementation that
//! does not support the Static Typing Feature to report a type error during
//! static analysis when an expression, if evaluated, would *necessarily*
//! raise it. Nimloth does so only when the operand types are known exactly:
//! it applies the real runtime operation (arithmetic, comparison, cast,
//! function argument conversion) to representative sample values of those
//! types and reports `XPTY0004` only if that fails with `XPTY0004`. This
//! keeps static and dynamic behaviour consistent by construction.

use nimloth_functions::convert_argument;
use nimloth_xdm::atomic::{ArithmeticOp, ComparisonOp, arithmetic, cast, negate, value_compare};
use nimloth_xdm::node::Axis;
use nimloth_xdm::schema::Variety;
use nimloth_xdm::stack::StackGuard;
use nimloth_xdm::types::{KindTest, Occurrence, SequenceType};
use nimloth_xdm::{AtomicType, Error, NodeKind, Result, WorkBudget, namespaces};

use super::ir::{Compatibility, InlineFunctionDef, Ir, IrKind, StepKey};
use super::query::QueryIr;
use super::types::{ItemKind, Max, StaticType, concrete_atomic, may_be, sample, sample_sequence};
use crate::ast::{CastTarget, NodeTest};
use crate::static_context::StaticContext;

/// Annotates `ir` with static types, raising static type errors and
/// applying type-driven rewrites.
pub(crate) fn annotate(ir: &mut Ir, slots: usize, context: &StaticContext, budget: &WorkBudget) -> Result<()> {
    let guard = StackGuard::new(context.max_stack_bytes());
    let variables = vec![StaticType::any(); slots];
    let mut inference = Inference { variables, bound_in: Vec::new(), loops: 1, guard, budget, deferred: 0 };
    let focus = context.context_item_type().map(|t| StaticType::of_sequence_type(&SequenceType::one(t.clone())).item);
    inference.visit(ir, focus.as_ref())
}

pub(super) struct Inference<'a> {
    pub(super) variables: Vec<StaticType>,
    /// In how many loops each of them is bound: none for those that the caller of a function binds.
    bound_in: Vec<usize>,
    /// How many loops are around the current place, and one more for the expression itself.
    pub(super) loops: usize,
    /// How many `try` expressions are around the current place. Errors in
    /// them are raised by the evaluation, which catches them.
    pub(super) deferred: usize,
    guard: StackGuard,
    budget: &'a WorkBudget,
}

fn type_error(message: impl Into<String>, ir: &Ir) -> Error {
    Error::new("XPTY0004", message).with_span(ir.span)
}

/// Whether the value certainly contains at least one item and no nodes.
fn certainly_atomic(ty: &StaticType) -> bool {
    ty.min_one && never_node(&ty.item)
}

fn is_atomic_kind(kind: &ItemKind) -> bool {
    matches!(kind, ItemKind::Atomic(_) | ItemKind::Numeric | ItemKind::AnyAtomic)
}

/// Whether no item of this kind is a node.
fn never_node(kind: &ItemKind) -> bool {
    is_atomic_kind(kind) || *kind == ItemKind::Function
}

/// The static type of the nodes selected by an axis step (before predicates).
fn step_type(axis: Axis, test: &NodeTest) -> StaticType {
    let kind = match test {
        NodeTest::Kind(k) => match k {
            KindTest::AnyNode => ItemKind::AnyNode,
            KindTest::Document(_) => ItemKind::Node(NodeKind::Document),
            KindTest::Element(_) | KindTest::SchemaElement(_) => ItemKind::Node(NodeKind::Element),
            KindTest::Attribute(_) | KindTest::SchemaAttribute(_) => ItemKind::Node(NodeKind::Attribute),
            KindTest::Text => ItemKind::Node(NodeKind::Text),
            KindTest::Comment => ItemKind::Node(NodeKind::Comment),
            KindTest::ProcessingInstruction(_) => ItemKind::Node(NodeKind::ProcessingInstruction),
            KindTest::NamespaceNode => ItemKind::Node(NodeKind::Namespace),
        },
        _ => ItemKind::Node(axis.principal_node_kind()),
    };
    match axis {
        Axis::SelfAxis | Axis::Parent => StaticType::optional(kind),
        _ => StaticType::many(kind),
    }
}

/// Whether the expression can read the focus position or size (conservatively
/// anywhere in the subtree): by calls, by references such as `position#0`, or by
/// `fn:function-lookup`, which can give one.
pub(crate) fn reads_position(ir: &Ir) -> bool {
    calls(ir, &["position", "last"])
}

/// The same for the size only.
pub(crate) fn reads_size(ir: &Ir) -> bool {
    calls(ir, &["last"])
}

/// Whether there is a reference to a function with the focus, such as `last#0`,
/// or `fn:function-lookup`, which can give one.
pub(crate) fn may_refer_to_size(ir: &Ir) -> bool {
    let mut pending = vec![ir];
    while let Some(node) = pending.pop() {
        if matches!(node.kind, IrKind::FocusFunctionRef { .. }) {
            return true;
        }
        pending.extend(node.children());
    }
    calls(ir, &[])
}

fn calls(ir: &Ir, names: &[&str]) -> bool {
    let mut pending = vec![ir];
    while let Some(node) = pending.pop() {
        if let IrKind::Call { function, .. } | IrKind::FocusFunctionRef { function, .. } = &node.kind {
            let local = function.name().local_name();
            if function.name().namespace() == Some(namespaces::FN)
                && (names.contains(&local) || local == "function-lookup")
            {
                return true;
            }
        }
        pending.extend(node.children());
    }
    false
}

/// A predicate whose value can never be numeric and that never reads the
/// position or size selects the same items regardless of position.
pub(crate) fn position_independent(predicate: &Ir) -> bool {
    predicate.ty.never_numeric() && !reads_position(predicate)
}

impl Inference<'_> {
    pub(super) fn visit(&mut self, ir: &mut Ir, focus: Option<&ItemKind>) -> Result<()> {
        if self.guard.exhausted() {
            return Err(Error::limit_of(
                nimloth_xdm::LimitKind::Depth,
                "expression too deeply nested for static analysis",
            )
            .with_span(ir.span));
        }
        self.budget.spend(1)?;
        ir.ty = match self.infer(ir, focus) {
            Err(e) if self.deferred > 0 && e.category() == nimloth_xdm::ErrorCategory::Type => {
                ir.kind = IrKind::Query(Box::new(QueryIr::Raise(Box::new(e))));
                StaticType::any()
            }
            ty => ty?,
        };
        Ok(())
    }

    fn infer(&mut self, ir: &mut Ir, focus: Option<&ItemKind>) -> Result<StaticType> {
        let span_ir = Ir::new(IrKind::ContextItem, ir.span);
        Ok(match &mut ir.kind {
            IrKind::Query(query) => self.query(query, focus)?,
            IrKind::FocusFunctionRef { .. } => StaticType::one(ItemKind::Function),
            IrKind::InlineFunction { def, captures } => self.inline_function(def, captures, focus)?,
            IrKind::DynamicCall { function, args } => {
                self.visit(function, focus)?;
                for arg in args.iter_mut().flatten() {
                    self.visit(arg, focus)?;
                }
                if args.iter().any(Option::is_none) {
                    StaticType::one(ItemKind::Function)
                } else {
                    match function.as_const().map(|s| s.as_slice()) {
                        Some([nimloth_xdm::Item::Function(f)]) => StaticType::of_sequence_type(&f.return_type()),
                        _ => StaticType::any(),
                    }
                }
            }
            IrKind::MapConstructor(entries) => {
                for (k, v) in entries.iter_mut() {
                    self.visit(k, focus)?;
                    self.visit(v, focus)?;
                }
                StaticType::one(ItemKind::Function)
            }
            IrKind::ArrayConstructor { members, .. } => {
                for m in members.iter_mut() {
                    self.visit(m, focus)?;
                }
                StaticType::one(ItemKind::Function)
            }
            IrKind::Lookup { base, key } => {
                if let Some(base) = base {
                    self.visit(base, focus)?;
                }
                if let super::ir::LookupKey::Expr(e) = key {
                    self.visit(e, focus)?;
                }
                StaticType::any()
            }
            IrKind::Const(value) => StaticType::of_value(value),
            IrKind::LocalVar { slot, .. } => self.variables.get(*slot).cloned().unwrap_or_else(StaticType::any),
            IrKind::ExternalVar { .. } => StaticType::any(),
            IrKind::ContextItem => StaticType::one(focus.cloned().unwrap_or(ItemKind::Any)),
            IrKind::Root => {
                if focus.is_some_and(never_node) {
                    return Err(Error::new("XPTY0020", "the context item for '/' is never a node").with_span(ir.span));
                }
                StaticType::one(ItemKind::Node(NodeKind::Document))
            }
            IrKind::Sequence(items) => {
                let mut ty = StaticType::empty();
                for item in items.iter_mut() {
                    self.visit(item, focus)?;
                    ty = ty.concat(&item.ty);
                }
                ty
            }
            IrKind::Call { function, args } => {
                for arg in args.iter_mut() {
                    self.visit(arg, focus)?;
                }
                let signature = function.signature();
                for (i, arg) in args.iter().enumerate() {
                    if let Some(param) = signature.param_type(i) {
                        check_argument(arg, param, &signature.name, i)?;
                    }
                }
                super::keys::keep_searched(function.name(), args);
                let ty = StaticType::of_sequence_type(&signature.return_type);
                super::keys::keep_aggregate(ir, &|slot| self.is_outer(slot));
                ty
            }
            IrKind::Filter { .. } => self.filter_expression(ir, focus)?,
            IrKind::Hint(condition) => return self.hint(condition, focus),
            IrKind::Step { axis, test, predicates, key } => {
                if focus.is_some_and(never_node) {
                    return Err(Error::new("XPTY0020", "the context item for an axis step is never a node")
                        .with_span(span_ir.span));
                }
                self.step(*axis, test, predicates, key)?
            }
            IrKind::Path { lhs, rhs } => self.path(lhs, rhs, focus)?,
            IrKind::SimpleMap { lhs, rhs } => {
                self.visit(lhs, focus)?;
                let item = lhs.ty.item.clone();
                self.visit_each(rhs, Some(&item))?;
                lhs.ty.repeat(&rhs.ty)
            }
            IrKind::Or(a, b) | IrKind::And(a, b) => {
                self.visit(a, focus)?;
                self.visit(b, focus)?;
                StaticType::boolean()
            }
            IrKind::GeneralCompare(op, a, b) => {
                let op = *op;
                self.visit(a, focus)?;
                self.visit(b, focus)?;
                check_comparison(op, a, b, &span_ir)?;
                super::keys::keep_operands(a, b);
                super::keys::look_beside(ir);
                StaticType::boolean()
            }
            IrKind::CompatibleCompare(_, a, b) => {
                self.visit(a, focus)?;
                self.visit(b, focus)?;
                super::keys::keep_operands(a, b);
                super::keys::look_beside(ir);
                StaticType::boolean()
            }
            IrKind::Compatible(rule, operand) => {
                let rule = *rule;
                self.visit(operand, focus)?;
                match rule {
                    Compatibility::First => {
                        let ty = &operand.ty;
                        StaticType { item: ty.item.clone(), min_one: ty.min_one, max: Max::One }
                    }
                    Compatibility::String => StaticType::one(ItemKind::Atomic(AtomicType::String)),
                    Compatibility::Number => StaticType::one(ItemKind::Atomic(AtomicType::Double)),
                }
            }
            IrKind::ValueCompare(op, a, b) => {
                let op = *op;
                self.visit(a, focus)?;
                self.visit(b, focus)?;
                check_comparison(op, a, b, &span_ir)?;
                super::keys::keep_operands(a, b);
                let ty = StaticType::boolean();
                // An empty array is one item, but no value.
                if a.ty.atomized().min_one && b.ty.atomized().min_one { ty } else { ty.or_empty() }
            }
            IrKind::NodeCompare(_, a, b) => {
                self.visit(a, focus)?;
                self.visit(b, focus)?;
                for operand in [&**a, &**b] {
                    if certainly_atomic(&operand.ty) {
                        return Err(type_error("node comparison operands must be nodes", operand));
                    }
                }
                StaticType::optional(ItemKind::Atomic(AtomicType::Boolean))
            }
            IrKind::Concat(a, b) => {
                self.visit(a, focus)?;
                self.visit(b, focus)?;
                StaticType::atomic(AtomicType::String)
            }
            IrKind::Range(a, b) => {
                self.visit(a, focus)?;
                self.visit(b, focus)?;
                for operand in [&**a, &**b] {
                    if let Some(t) = concrete_atomic(&operand.ty) {
                        // The type of a constant is exactly known.
                        let fits =
                            if operand.as_const().is_some() { t.is_integer() } else { may_be(t, AtomicType::Integer) };
                        if operand.ty.min_one && !fits {
                            return Err(type_error(
                                format!("range operands must be xs:integer, not xs:{}", t.local_name()),
                                operand,
                            ));
                        }
                    }
                }
                StaticType::many(ItemKind::Atomic(AtomicType::Integer))
            }
            IrKind::Arithmetic(op, a, b) => {
                let op = *op;
                self.visit(a, focus)?;
                self.visit(b, focus)?;
                arithmetic_type(op, a, b, &span_ir)?
            }
            IrKind::Calculation { first, slot, links } => self.calculation(first, *slot, links, focus)?,
            IrKind::Set(_, a, b) => {
                self.visit(a, focus)?;
                self.visit(b, focus)?;
                for operand in [&**a, &**b] {
                    if certainly_atomic(&operand.ty) {
                        return Err(type_error("the operands of union, intersect and except must be nodes", operand));
                    }
                }
                StaticType::many(super::types::join(&a.ty.item, &b.ty.item))
            }
            IrKind::Unary { negate, operand } => self.unary(*negate, operand, focus)?,
            IrKind::If { condition, then_branch, else_branch } => {
                self.visit(condition, focus)?;
                self.visit(then_branch, focus)?;
                self.visit(else_branch, focus)?;
                then_branch.ty.union(&else_branch.ty)
            }
            IrKind::For { slot, input, body, lookup } => {
                let slot = *slot;
                self.visit(input, focus)?;
                self.lookup(lookup, &input.ty.item, focus);
                self.loops += 1;
                self.set_variable(slot, StaticType::one(input.ty.item.clone()));
                let visited = self.visit(body, focus);
                self.loops -= 1;
                visited?;
                input.ty.repeat(&body.ty)
            }
            IrKind::Let { slot, value, body } => {
                let slot = *slot;
                self.visit(value, focus)?;
                self.set_variable(slot, value.ty.clone());
                self.visit(body, focus)?;
                body.ty.clone()
            }
            IrKind::Quantified { slot, input, body, lookup, .. } => {
                let slot = *slot;
                self.visit(input, focus)?;
                self.lookup(lookup, &input.ty.item, focus);
                self.loops += 1;
                self.set_variable(slot, StaticType::one(input.ty.item.clone()));
                let visited = self.visit(body, focus);
                self.loops -= 1;
                visited?;
                StaticType::boolean()
            }
            IrKind::InstanceOf { expr, .. } => {
                self.visit(expr, focus)?;
                StaticType::boolean()
            }
            IrKind::TreatAs { expr, ty } => {
                self.visit(expr, focus)?;
                StaticType::of_sequence_type(ty)
            }
            IrKind::Cast { expr, target, optional } => {
                let optional = *optional;
                self.visit(expr, focus)?;
                check_cast(expr, target, optional)?;
                let item = match target {
                    CastTarget::Atomic(t) => ItemKind::Atomic(*t),
                    CastTarget::Schema(t) => match &t.variety {
                        Variety::Atomic(t) => ItemKind::Atomic(*t),
                        _ => return Ok(StaticType::many(ItemKind::AnyAtomic)),
                    },
                    CastTarget::Numeric => ItemKind::Numeric,
                    CastTarget::Error => ItemKind::Nothing,
                    CastTarget::List(t) => return Ok(StaticType::many(ItemKind::Atomic(*t))),
                };
                if optional && !expr.ty.atomized().min_one { StaticType::optional(item) } else { StaticType::one(item) }
            }
            IrKind::Castable { expr, .. } => {
                self.visit(expr, focus)?;
                StaticType::boolean()
            }
        })
    }

    /// Infers the types in a lookup. Errors are for the condition that it repeats.
    pub(super) fn lookup(
        &mut self,
        lookup: &mut Option<Box<super::ir::Lookup>>,
        item: &ItemKind,
        focus: Option<&ItemKind>,
    ) {
        if let Some(l) = lookup {
            let sides = std::iter::once(&mut l.first).chain(&mut l.second);
            for sides in sides {
                if self.visit(&mut sides.own, Some(item)).is_err() || self.visit(&mut sides.other, focus).is_err() {
                    *lookup = None;
                    return;
                }
            }
        }
    }

    // These are functions of their own to keep the frame of `infer` small.
    #[inline(never)]
    fn calculation(
        &mut self,
        first: &mut Ir,
        slot: usize,
        links: &mut [Ir],
        focus: Option<&ItemKind>,
    ) -> Result<StaticType> {
        self.visit(first, focus)?;
        let mut ty = first.ty.clone();
        for link in links {
            self.set_variable(slot, ty);
            self.visit(link, focus)?;
            ty = link.ty.clone();
        }
        Ok(ty)
    }

    #[inline(never)]
    fn path(&mut self, lhs: &mut Box<Ir>, rhs: &mut Box<Ir>, focus: Option<&ItemKind>) -> Result<StaticType> {
        let fixed = super::keys::has_fixed_start(lhs, rhs);
        self.visit(lhs, focus)?;
        if certainly_atomic(&lhs.ty) {
            return Err(Error::new("XPTY0019", "the left-hand side of '/' never contains nodes").with_span(lhs.span));
        }
        // What is no node is the error of the left side, once there is an item (§3.3.1.1).
        let item = Some(lhs.ty.item.clone()).filter(|item| !never_node(item));
        self.visit_each(rhs, item.as_ref())?;
        let ty = lhs.ty.repeat(&rhs.ty);
        rewrite_descendant(lhs, rhs);
        super::keys::mark_whole(rhs, fixed);
        Ok(ty)
    }

    #[inline(never)]
    fn inline_function(
        &mut self,
        def: &mut std::sync::Arc<InlineFunctionDef>,
        captures: &mut [(Ir, usize)],
        focus: Option<&ItemKind>,
    ) -> Result<StaticType> {
        for (capture, _) in captures.iter_mut() {
            self.visit(capture, focus)?;
        }
        // The body runs in its own frame with an absent focus.
        if let Some(def) = std::sync::Arc::get_mut(def) {
            let mut frame = vec![StaticType::any(); def.slots];
            for (i, p) in def.params.iter().enumerate() {
                if let Some(cell) = frame.get_mut(i) {
                    *cell = StaticType::of_sequence_type(p);
                }
            }
            for (capture, slot) in captures.iter() {
                if let Some(cell) = frame.get_mut(*slot) {
                    *cell = capture.ty.clone();
                }
            }
            let saved = std::mem::replace(&mut self.variables, frame);
            let bound_in = std::mem::take(&mut self.bound_in);
            let result = self.visit(&mut def.body, None);
            self.variables = saved;
            self.bound_in = bound_in;
            result?;
        }
        Ok(StaticType::one(ItemKind::Function))
    }

    #[inline(never)]
    fn unary(&mut self, minus: bool, operand: &mut Ir, focus: Option<&ItemKind>) -> Result<StaticType> {
        self.visit(operand, focus)?;
        let atomized = operand.ty.atomized();
        let item = match concrete_atomic(&atomized).and_then(sample) {
            Some(v) => {
                let result = if minus {
                    negate(&v)
                } else if v.is_numeric() {
                    Ok(v)
                } else {
                    Err(Error::new("XPTY0004", "unary plus requires a numeric operand"))
                };
                match result {
                    Ok(r) => ItemKind::Atomic(r.atomic_type()),
                    // Without an operand there is no result (XPath §3.5).
                    Err(e) if e.is("XPTY0004") && atomized.min_one => {
                        let sign = if minus { "minus" } else { "plus" };
                        let message = format!("unary {sign} is not defined for {atomized}");
                        return Err(type_error(message, operand).with_cause(e));
                    }
                    Err(_) => ItemKind::Numeric,
                }
            }
            None => ItemKind::Numeric,
        };
        Ok(StaticType { item, min_one: atomized.min_one, max: Max::One })
    }

    /// `base[predicate]`, which becomes a step with the predicate where that has an index.
    #[inline(never)]
    fn filter_expression(&mut self, ir: &mut Ir, focus: Option<&ItemKind>) -> Result<StaticType> {
        let IrKind::Filter { base, predicate, key } = &mut ir.kind else { return Ok(StaticType::any()) };
        let ty = self.filter(base, predicate, key, focus)?;
        if super::keys::move_into_step(base, predicate) {
            let step = std::mem::replace(&mut **base, Ir::new(IrKind::ContextItem, ir.span));
            ir.kind = step.kind;
        }
        Ok(ty)
    }

    #[inline(never)]
    fn filter(
        &mut self,
        base: &mut Ir,
        predicate: &mut Ir,
        key: &mut Option<StepKey>,
        focus: Option<&ItemKind>,
    ) -> Result<StaticType> {
        self.visit(base, focus)?;
        let item = base.ty.item.clone();
        self.visit_each(predicate, Some(&item))?;
        super::keys::arrange_filter(base, predicate, &|slot| self.is_outer(slot));
        *key = super::keys::of_filter(base, predicate);
        Ok(base.ty.or_empty())
    }

    #[inline(never)]
    fn hint(&mut self, condition: &mut Ir, focus: Option<&ItemKind>) -> Result<StaticType> {
        self.visit(condition, focus)?;
        Ok(StaticType::boolean())
    }

    #[inline(never)]
    fn step(
        &mut self,
        axis: Axis,
        test: &NodeTest,
        predicates: &mut Vec<Ir>,
        key: &mut Option<StepKey>,
    ) -> Result<StaticType> {
        let ty = step_type(axis, test);
        if predicates.is_empty() {
            return Ok(ty);
        }
        for predicate in predicates.iter_mut() {
            self.visit_each(predicate, Some(&ty.item))?;
        }
        super::keys::arrange(axis, predicates);
        *key = super::keys::of_step(axis, predicates);
        Ok(ty.or_empty())
    }

    pub(super) fn set_variable(&mut self, slot: usize, ty: StaticType) {
        if slot >= self.variables.len() {
            self.variables.resize(slot + 1, StaticType::any());
        }
        self.variables[slot] = ty;
        if slot >= self.bound_in.len() {
            self.bound_in.resize(slot + 1, 0);
        }
        self.bound_in[slot] = self.loops;
    }

    /// Whether a variable has the same value for all turns of the loop around the current place.
    pub(super) fn is_outer(&self, slot: usize) -> bool {
        self.bound_in.get(slot).is_none_or(|loops| *loops < self.loops)
    }

    /// Visits what is evaluated for each item.
    fn visit_each(&mut self, ir: &mut Ir, item: Option<&ItemKind>) -> Result<()> {
        self.loops += 1;
        let visited = self.visit(ir, item);
        self.loops -= 1;
        visited
    }
}

/// Function conversion rules applied to a sample of the argument's exact
/// type: if conversion fails with XPTY0004, every value of that type fails.
fn check_argument(
    arg: &Ir,
    param: &nimloth_xdm::types::SequenceType,
    name: &nimloth_xdm::QName,
    index: usize,
) -> Result<()> {
    let required = matches!(param.occurrence, Occurrence::One | Occurrence::OneOrMore) && param.item.is_some();
    let fail = |detail: String| {
        Err(Error::new("XPTY0004", format!("argument {} of {name}: {detail}", index + 1)).with_span(arg.span))
    };
    if required && arg.ty.max == Max::Zero {
        return fail(format!("expected {param}, got an empty sequence"));
    }
    if !arg.ty.min_one {
        return Ok(());
    }
    // The static type of a value says nothing about user-defined types.
    if matches!(param.item, Some(nimloth_xdm::types::ItemType::Schema(_))) {
        return Ok(());
    }
    let expects_nodes = matches!(param.item, Some(nimloth_xdm::types::ItemType::Kind(_)));
    if expects_nodes && is_atomic_kind(&arg.ty.item) {
        return fail(format!("expected {param}, got {}", arg.ty));
    }
    let known = concrete_atomic(&arg.ty).filter(|t| match param.item {
        Some(nimloth_xdm::types::ItemType::Atomic(required)) => arg.as_const().is_some() || !may_be(*t, required),
        _ => true,
    });
    if let Some(sample) = known.and_then(sample_sequence) {
        if let Err(e) =
            convert_argument(sample, param, &nimloth_functions::EvaluationLimits::default(), &WorkBudget::unlimited())
        {
            if e.is("XPTY0004") {
                return fail(format!("expected {param}, got {}", arg.ty));
            }
        }
    }
    Ok(())
}

/// Comparisons between values of exactly known, incomparable types.
fn check_comparison(op: ComparisonOp, a: &Ir, b: &Ir, at: &Ir) -> Result<()> {
    if !(a.ty.min_one && b.ty.min_one) {
        return Ok(());
    }
    let (Some(x), Some(y)) = (concrete_atomic(&a.ty.atomized()), concrete_atomic(&b.ty.atomized())) else {
        return Ok(());
    };
    let (Some(sx), Some(sy)) = (sample(x), sample(y)) else {
        return Ok(());
    };
    match value_compare(&sx, &sy, op, 0) {
        Err(e) if e.is("XPTY0004") => Err(type_error(
            format!("values of type xs:{} and xs:{} cannot be compared", x.local_name(), y.local_name()),
            at,
        )),
        _ => Ok(()),
    }
}

/// The result type of an arithmetic expression, or a static type error
/// when the operand types can never be combined.
fn arithmetic_type(op: ArithmeticOp, a: &Ir, b: &Ir, at: &Ir) -> Result<StaticType> {
    let (ta, tb) = (a.ty.atomized(), b.ty.atomized());
    if ta.max == Max::Zero || tb.max == Max::Zero {
        return Ok(StaticType::empty());
    }
    let min_one = ta.min_one && tb.min_one;
    let item = match (concrete_atomic(&ta).and_then(sample), concrete_atomic(&tb).and_then(sample)) {
        (Some(x), Some(y)) => match arithmetic(op, &x, &y, 0) {
            Ok(r) => ItemKind::Atomic(r.atomic_type()),
            Err(e) if e.is("XPTY0004") && min_one => {
                return Err(type_error(
                    format!(
                        "operator '{}' is not defined for xs:{} and xs:{}",
                        op.symbol(),
                        x.atomic_type().local_name(),
                        y.atomic_type().local_name()
                    ),
                    at,
                ));
            }
            Err(_) => ItemKind::AnyAtomic,
        },
        _ if matches!(ta.item, ItemKind::Numeric | ItemKind::Atomic(_))
            && matches!(tb.item, ItemKind::Numeric | ItemKind::Atomic(_)) =>
        {
            let numeric =
                |k: &ItemKind| matches!(k, ItemKind::Numeric) || matches!(k, ItemKind::Atomic(t) if t.is_numeric());
            if numeric(&ta.item) && numeric(&tb.item) { ItemKind::Numeric } else { ItemKind::AnyAtomic }
        }
        _ => ItemKind::AnyAtomic,
    };
    Ok(StaticType { item, min_one, max: Max::One })
}

/// Casts that necessarily fail: a statically empty operand without `?`,
/// or an exactly known type that is never castable to the target.
fn check_cast(expr: &Ir, target: &CastTarget, optional: bool) -> Result<()> {
    if !optional && expr.ty.max == Max::Zero {
        return Err(type_error("cannot cast an empty sequence (use '?' to allow it)", expr));
    }
    let CastTarget::Atomic(target) = *target else {
        return Ok(());
    };
    if !expr.ty.min_one {
        return Ok(());
    }
    let atomized = expr.ty.atomized();
    let Some(source) = concrete_atomic(&atomized) else {
        return Ok(());
    };
    // Casting a string to xs:QName depends on the value and namespaces.
    if target == AtomicType::QName {
        return Ok(());
    }
    if let Some(v) = sample(source) {
        if let Err(e) = cast(&v, target) {
            if e.is("XPTY0004") {
                return Err(type_error(
                    format!(
                        "a value of type xs:{} can never be cast to xs:{}",
                        source.local_name(),
                        target.local_name()
                    ),
                    expr,
                ));
            }
        }
    }
    Ok(())
}

/// Rewrites `E/descendant-or-self::node()/child::T[P]` (the expansion of
/// `E//T[P]`) to `E/descendant::T[P]` when no predicate depends on position.
/// With a positional predicate such as `[1]` positions are relative to each
/// parent's children, so `//book[1]` is not `/descendant::book[1]`.
fn rewrite_descendant(lhs: &mut Box<Ir>, rhs: &mut Box<Ir>) {
    let child_step = matches!(&rhs.kind, IrKind::Step { axis: Axis::Child, predicates, .. }
        if predicates.iter().all(position_independent));
    let inner_is_descendant_or_self = matches!(&lhs.kind, IrKind::Path { rhs: inner, .. }
        if matches!(&inner.kind, IrKind::Step { axis: Axis::DescendantOrSelf, test, predicates, .. }
            if matches!(**test, NodeTest::Kind(KindTest::AnyNode)) && predicates.is_empty()));
    if !(child_step && inner_is_descendant_or_self) {
        return;
    }
    let placeholder = Ir::new(IrKind::ContextItem, lhs.span);
    let IrKind::Path { lhs: outer, .. } = std::mem::replace(&mut lhs.kind, placeholder.kind) else {
        return;
    };
    *lhs = outer;
    if let IrKind::Step { axis, .. } = &mut rhs.kind {
        *axis = Axis::Descendant;
    }
}
