//! Constant folding.
//!
//! A subexpression whose operands are all constants and whose evaluation
//! does not depend on the dynamic context is evaluated at compile time.
//! Evaluation errors are *not* raised at compile time: the subexpression is
//! kept, so that a dynamic error is only raised if it is actually evaluated
//! (for example `if (false()) then 1 div 0 else 0` must succeed).

use std::sync::Arc;

use nimloth_xdm::{AtomicValue, Item, Result, WorkBudget, namespaces};

use super::ir::{Ir, IrKind};
use crate::eval::{self, StaticPart};

/// Folded results larger than this are left to run time.
const MAX_FOLDED_LENGTH: usize = 1024;

/// The most steps spent on one constant expression. Those that take longer
/// are left to the evaluation.
const MAX_FOLDING_STEPS: u64 = 100_000;

pub(super) fn fold(ir: Ir, stat: &Arc<StaticPart>, budget: &WorkBudget) -> Result<Ir> {
    if let IrKind::If { condition, .. } = &ir.kind {
        if let Some(c) = condition.as_const() {
            if let Ok(b) = c.effective_boolean_value() {
                if let IrKind::If { then_branch, else_branch, .. } = ir.kind {
                    return Ok(if b { *then_branch } else { *else_branch });
                }
            }
        }
        return Ok(ir);
    }
    if !is_foldable(&ir) || !ir.children().iter().all(|c| c.as_const().is_some()) {
        return Ok(ir);
    }
    // Results involving date/time values without a timezone depend on the
    // implicit timezone, which is only known at evaluation time. A function
    // may make such values: `sort($strings, (), xs:dateTime#1)`.
    if ir.children().iter().filter_map(|c| c.as_const()).any(|seq| seq.iter().any(is_timezone_dependent)) {
        return Ok(ir);
    }
    // An untyped value that is compared with a date becomes one, which can be without a timezone (XPath §3.7.2).
    if let IrKind::GeneralCompare(_, a, b) = &ir.kind {
        let has = |ir: &Ir, wanted: fn(&AtomicValue) -> bool| {
            let mut items = ir.as_const().into_iter().flat_map(|seq| seq.iter());
            items.any(|item| matches!(item, Item::Atomic(value) if wanted(value.plain())))
        };
        let untyped = |ir: &Ir| has(ir, |value| matches!(value, AtomicValue::UntypedAtomic(_)));
        let dated = |ir: &Ir| has(ir, |value| matches!(value, AtomicValue::DateTime(..)));
        if untyped(a) && dated(b) || untyped(b) && dated(a) {
            return Ok(ir);
        }
    }
    let value = budget.within(MAX_FOLDING_STEPS, |part| eval::evaluate_constant(&ir, stat, part))?;
    Ok(match value {
        Ok(value) if value.len() <= MAX_FOLDED_LENGTH => Ir::new(IrKind::Const(Box::new(value)), ir.span),
        _ => ir,
    })
}

fn is_foldable(ir: &Ir) -> bool {
    match &ir.kind {
        IrKind::Sequence(_)
        | IrKind::Arithmetic(..)
        | IrKind::ValueCompare(..)
        | IrKind::GeneralCompare(..)
        | IrKind::Concat(..)
        | IrKind::Unary { .. }
        | IrKind::And(..)
        | IrKind::Or(..)
        | IrKind::Cast { .. }
        | IrKind::Castable { .. }
        | IrKind::InstanceOf { .. }
        | IrKind::TreatAs { .. } => true,
        IrKind::Call { function, .. } => {
            let name = function.name();
            !function.is_focus_dependent()
                && !function.is_context_dependent()
                && !function.is_of_host()
                && name.namespace() == Some(namespaces::FN)
                && !matches!(name.local_name(), "error" | "trace" | "default-collation" | "static-base-uri")
        }
        _ => false,
    }
}

fn is_timezone_dependent(item: &Item) -> bool {
    match item {
        Item::Atomic(a) => matches!(a.plain(), AtomicValue::DateTime(d, _) if d.timezone().is_none()),
        Item::Function(function) => function.name().is_none_or(|name| {
            let local = name.local_name().to_ascii_lowercase();
            match name.namespace() {
                Some(namespaces::XS) => local.contains("date") || local.contains("time") || local.starts_with('g'),
                Some(namespaces::FN) => local.contains("date") || local.contains("time"),
                Some(namespaces::MAP | namespaces::ARRAY | namespaces::MATH) => false,
                _ => true,
            }
        }),
        _ => false,
    }
}
