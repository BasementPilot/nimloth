//! The tree-walking evaluator over the compiled IR.
//!
//! Evaluation is explicit about its context: the focus is passed down as a
//! parameter, local variables live in a slot vector owned by the
//! [`Evaluator`], and there is no global mutable state.

mod call;
mod compare;
pub(crate) mod function;
mod ops;
mod path;
mod range;

use std::collections::HashMap;
use std::sync::Arc;

use pegnix_functions::{EvaluationLimits, convert_argument};
use pegnix_xdm::atomic::{cast, cast_string_to_qname};
use pegnix_xdm::budget::atomic_cost;
use pegnix_xdm::schema::ValueContext;
use pegnix_xdm::types::SequenceType;
use pegnix_xdm::{AtomicType, AtomicValue, Error, Item, Result, Sequence, WorkBudget};

use crate::ast::CastTarget;
use crate::compile::ir::{Ir, IrKind};
use crate::static_context::StaticContext;

/// The focus: context item, position and size (XPath 3.1 §2.1.2).
#[derive(Clone, Debug)]
pub(crate) struct Focus {
    pub item: Item,
    pub position: usize,
    pub size: usize,
}

/// Everything the evaluator needs besides the IR.
pub(crate) struct Environment<'a> {
    pub externals: &'a [Sequence],
    pub limits: &'a EvaluationLimits,
    /// Where every part of the evaluation takes its steps from.
    pub budget: &'a WorkBudget,
    pub namespaces: &'a HashMap<String, String>,
    pub default_element_namespace: Option<&'a str>,
    pub base_uri: Option<&'a str>,
    /// Minutes east of UTC.
    pub implicit_timezone: i16,
    /// Stable for the whole evaluation (F&O §9: current-dateTime).
    pub current_date_time: &'a pegnix_xdm::atomic::DateTime,
    /// User-defined types (for constructor functions looked up by name).
    pub schema: Option<&'a Arc<dyn pegnix_xdm::SchemaComponents>>,
    /// The function library (for `fn:function-lookup`).
    pub functions: &'a pegnix_functions::FunctionLibrary,
    /// Decimal formats for `fn:format-number`.
    pub decimal_formats: &'a HashMap<Option<pegnix_xdm::QName>, pegnix_functions::DecimalFormat>,
    /// The default collation URI.
    pub default_collation: &'a str,
    /// The default collation when it is not the codepoint collation.
    pub collation: Option<&'a pegnix_functions::Collation>,
    /// Collation URIs declared by the host, mapped to supported ones.
    pub collations: &'a HashMap<String, String>,
    /// External resources (absent during constant folding).
    pub resources: Option<&'a pegnix_functions::Resources>,
    /// Documents loaded by `fn:doc` during this evaluation, by URI.
    pub documents: std::cell::RefCell<HashMap<String, pegnix_xdm::Node>>,
}

pub(crate) struct Evaluator<'a> {
    env: &'a Environment<'a>,
    locals: Vec<Sequence>,
    pub(crate) depth: usize,
    /// Set once a path visit had to be given up because of nested context
    /// nodes: later visits that could fail the same way are not tried, so
    /// nested predicates cannot multiply the repeated work.
    pub(crate) nested_contexts: bool,
    pub(crate) guard: pegnix_xdm::stack::StackGuard,
}

/// The most steps spent on one constant expression at compile time.
const MAX_FOLDING_STEPS: u64 = 100_000;

/// Evaluates a closed constant expression at compile time.
pub(crate) fn evaluate_constant(ir: &Ir, context: &StaticContext) -> Result<Sequence> {
    // Expressions that take longer are left to the evaluation, which the
    // host can bound and cancel.
    let limits = EvaluationLimits {
        max_steps: MAX_FOLDING_STEPS,
        max_sequence_length: 100_000,
        max_string_length: 1 << 20,
        ..EvaluationLimits::default()
    };
    let budget = WorkBudget::new(limits.max_steps);
    // Folding never evaluates context-dependent expressions (see fold.rs),
    // so the clock and timezone used here are irrelevant placeholders.
    let epoch = pegnix_xdm::atomic::DateTime::from_unix_seconds(&pegnix_xdm::Decimal::ZERO, 0)?;
    let default_collation = context.default_collation_object();
    let env = Environment {
        externals: &[],
        limits: &limits,
        budget: &budget,
        namespaces: context.namespaces(),
        default_element_namespace: context.default_element_namespace(),
        base_uri: context.base_uri(),
        implicit_timezone: 0,
        current_date_time: &epoch,
        schema: context.schema(),
        functions: context.functions(),
        decimal_formats: context.decimal_formats(),
        default_collation: context.default_collation(),
        collation: default_collation.as_ref(),
        collations: context.collations(),
        resources: None,
        documents: std::cell::RefCell::new(HashMap::new()),
    };
    Evaluator::new(&env, 0).eval(ir, None)
}

impl<'a> Evaluator<'a> {
    pub(crate) fn new(env: &'a Environment<'a>, slots: usize) -> Self {
        let guard = pegnix_xdm::stack::StackGuard::new(env.limits.max_stack_bytes);
        Self { env, locals: vec![Sequence::empty(); slots], depth: 0, nested_contexts: false, guard }
    }

    pub(crate) fn eval(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<Sequence> {
        self.depth += 1;
        if self.depth > self.env.limits.max_depth || self.guard.exhausted() {
            self.depth -= 1;
            return Err(Error::dynamic_limit(format!("evaluation depth exceeds {}", self.env.limits.max_depth))
                .with_span(ir.span));
        }
        let result = match self.env.budget.spend(1) {
            Ok(()) => self.eval_inner(ir, focus),
            Err(e) => Err(e),
        };
        let result = result.map_err(|e| e.with_span(ir.span));
        self.depth -= 1;
        result
    }

    pub(super) fn ebv(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<bool> {
        // A path of axis steps yields nodes: its EBV is non-emptiness.
        if let Some(nonempty) = self.nonempty_path(ir, focus)? {
            return Ok(nonempty);
        }
        self.eval(ir, focus)?.effective_boolean_value()
    }

    /// Takes steps from the budget of the evaluation.
    pub(super) fn spend(&self, steps: usize) -> Result<()> {
        self.env.budget.spend_items(steps)
    }

    /// Appends the items of `value` to a result under construction.
    pub(super) fn append(&self, out: &mut Vec<Item>, value: &Sequence) -> Result<()> {
        self.spend(value.len())?;
        out.extend(value.iter().cloned());
        self.check_length(out.len())
    }

    /// The atomized value, within the limits.
    pub(super) fn atomize(&self, value: &Sequence) -> Result<Vec<AtomicValue>> {
        value.atomize_within(self.env.budget, self.env.limits.max_sequence_length)
    }

    /// Applies the function conversion rules.
    pub(super) fn convert(&self, value: Sequence, ty: &SequenceType) -> Result<Sequence> {
        convert_argument(value, ty, self.env.limits, self.env.budget)
    }

    /// The atomized value of an operand that takes at most one item.
    pub(super) fn single_atomic(&self, seq: Sequence, what: &str) -> Result<Option<AtomicValue>> {
        // Fast path without allocation for the common cases.
        let single = match seq.as_slice() {
            [] => return Ok(None),
            [Item::Atomic(a)] => Some(a.clone()),
            [Item::Node(n)] if !n.document().is_typed() => Some(n.untyped_value_within(self.env.budget)?),
            _ => None,
        };
        if let Some(value) = single {
            self.env.budget.spend(atomic_cost(&value))?;
            return Ok(Some(value));
        }
        let mut atoms = self.atomize(&seq)?;
        match atoms.len() {
            0 => Ok(None),
            1 => Ok(Some(atoms.swap_remove(0))),
            n => Err(Error::new("XPTY0004", format!("{what} requires a single item, got a sequence of {n} items"))),
        }
    }

    pub(super) fn set_local(&mut self, slot: usize, value: Sequence) {
        if slot >= self.locals.len() {
            self.locals.resize(slot + 1, Sequence::empty());
        }
        self.locals[slot] = value;
    }

    pub(super) fn check_length(&self, len: usize) -> Result<()> {
        self.env.limits.check_sequence_length(len)
    }

    /// Dispatches on the IR node. Every arm delegates to a separate method
    /// so that this frame, which is on the stack once per nesting level,
    /// stays small (important for deep expressions in debug builds).
    fn eval_inner(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<Sequence> {
        use IrKind::*;
        match &ir.kind {
            FocusFunctionRef { .. }
            | InlineFunction { .. }
            | DynamicCall { .. }
            | MapConstructor(_)
            | ArrayConstructor { .. }
            | Lookup { .. } => self.eval_function_kind(ir, focus),
            Const(value) => Ok((**value).clone()),
            LocalVar { slot, .. } => Ok(self.locals.get(*slot).cloned().unwrap_or_default()),
            ExternalVar { index, name } => self.external(*index, name),
            ContextItem => Self::context_item(focus),
            Root => self.root(focus),
            Sequence(items) => self.sequence(items, focus),
            Call { function, args } => self.call_expression(function, args, focus),
            Filter { base, predicate } => self.filter(base, predicate, focus),
            Step { axis, test, predicates } => self.step(*axis, test, predicates, focus),
            Path { lhs, rhs } => self.path(lhs, rhs, focus),
            SimpleMap { lhs, rhs } => self.simple_map(lhs, rhs, focus),
            Or(a, b) => self.or(a, b, focus),
            And(a, b) => self.and(a, b, focus),
            GeneralCompare(op, a, b) => self.general_comparison(*op, a, b, focus),
            ValueCompare(op, a, b) => self.value_comparison(*op, a, b, focus),
            NodeCompare(op, a, b) => self.node_comparison(*op, a, b, focus),
            Concat(a, b) => self.concat(a, b, focus),
            Range(..) => self.range_expression(ir, focus),
            Arithmetic(op, a, b) => self.arithmetic(*op, a, b, focus),
            Set(op, a, b) => self.set(*op, a, b, focus),
            Unary { negate, operand } => self.unary(*negate, operand, focus),
            If { condition, then_branch, else_branch } => self.conditional(condition, then_branch, else_branch, focus),
            For { slot, input, body } => self.for_expression(*slot, input, body, focus),
            Let { slot, value, body } => self.let_expression(*slot, value, body, focus),
            Quantified { every, slot, input, body } => self.quantified(*every, *slot, input, body, focus),
            InstanceOf { expr, ty } => self.instance_of(expr, ty, focus),
            TreatAs { expr, ty } => self.treat_as(expr, ty, focus),
            Cast { expr, target, optional } => self.cast_expression(expr, target, *optional, focus),
            Castable { expr, target, optional } => self.castable(expr, target, *optional, focus),
        }
    }

    fn root(&self, focus: Option<&Focus>) -> Result<Sequence> {
        let focus = focus.ok_or_else(|| Error::new("XPDY0002", "the context item is absent"))?;
        let node =
            focus.item.as_node().ok_or_else(|| Error::new("XPTY0020", "the context item for '/' is not a node"))?;
        let root = node.root();
        if root.kind() != pegnix_xdm::NodeKind::Document {
            return Err(Error::new(
                "XPDY0050",
                "the root of the tree containing the context node is not a document node",
            ));
        }
        Ok(Sequence::from(root))
    }

    pub(super) fn range_bound(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<Option<pegnix_xdm::Integer>> {
        let value = self.eval(ir, focus)?;
        let Some(v) = self.single_atomic(value, "a range expression")? else {
            return Ok(None);
        };
        let v = match v.into_plain() {
            AtomicValue::UntypedAtomic(s) => pegnix_xdm::atomic::cast_from_str(&s, AtomicType::Integer)?,
            other => other,
        };
        match v {
            AtomicValue::Integer(i, _) => Ok(Some(i)),
            other => Err(Error::new(
                "XPTY0004",
                format!("range operands must be xs:integer, got xs:{}", other.atomic_type().local_name()),
            )),
        }
    }

    pub(super) fn cast(&self, value: Sequence, target: &CastTarget, optional: bool) -> Result<Sequence> {
        let v = self.single_atomic(value, "a cast expression")?;
        let Some(v) = v else {
            return if optional {
                Ok(Sequence::empty())
            } else {
                Err(Error::new("XPTY0004", "cannot cast an empty sequence (use '?' to allow it)"))
            };
        };
        let resolve = |prefix: Option<&str>| match prefix {
            Some(p) => self.env.namespaces.get(p).cloned(),
            None => self.env.default_element_namespace.map(str::to_owned),
        };
        if let CastTarget::Schema(ty) = target {
            return Ok(ty
                .cast(&v, &ValueContext::new(&resolve, self.env.budget))?
                .into_iter()
                .map(Item::Atomic)
                .collect());
        }
        let v = v.into_plain();
        let target = match target {
            CastTarget::Atomic(t) => *t,
            CastTarget::Schema(t) => return Err(Error::new("XPST0051", format!("cannot cast to {}", t.describe()))),
            // xs:error has no member types: every value fails (FORG0001).
            CastTarget::Error => {
                return Err(Error::new("FORG0001", format!("cannot cast {} to xs:error", v.string_value())));
            }
            // Union cast (§3.14.2): numeric values already belong to a member
            // type; anything else is tried against the members in order,
            // xs:double first, which accepts every numeric lexical form.
            // List types (F&O §19.3.6): the whitespace-separated tokens
            // of a string, each cast to the item type; at least one.
            CastTarget::List(item) => {
                let text = match &v {
                    AtomicValue::String(s, _) | AtomicValue::UntypedAtomic(s) => s.clone(),
                    other => {
                        return Err(Error::new(
                            "XPTY0004",
                            format!("cannot cast xs:{} to a list type", other.atomic_type().local_name()),
                        ));
                    }
                };
                let tokens: Vec<&str> =
                    text.split(pegnix_xdm::chars::is_xml_whitespace).filter(|t| !t.is_empty()).collect();
                if tokens.is_empty() {
                    return Err(Error::new("FORG0001", "a list value must contain at least one item"));
                }
                return tokens
                    .into_iter()
                    .map(|t| pegnix_xdm::atomic::cast_from_str(t, *item).map(Item::Atomic))
                    .collect::<Result<Vec<_>>>()
                    .map(Sequence::from_vec);
            }
            CastTarget::Numeric => {
                return if v.is_numeric() {
                    Ok(Sequence::from(v))
                } else {
                    Ok(Sequence::from(cast(&v, AtomicType::Double)?))
                };
            }
        };
        if target == AtomicType::QName {
            if let AtomicValue::String(s, _) | AtomicValue::UntypedAtomic(s) = &v {
                return cast_string_to_qname(s, &resolve).map(Sequence::from);
            }
        }
        Ok(Sequence::from(cast(&v, target)?))
    }
}
