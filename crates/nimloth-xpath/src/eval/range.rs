//! Range expressions evaluated without materializing them.
//!
//! `1 to 3000000000` must not allocate three billion items when it is only
//! counted, sliced, iterated or compared. `stream.rs` has the iteration where
//! the first items can be enough. These fast paths apply when a range
//! expression appears syntactically in such a position; everywhere else the
//! range is materialized subject to the sequence-length limit.

use nimloth_functions::FunctionDefinition;
use nimloth_xdm::atomic::{ComparisonOp, cast_from_str, round_half_up, value_compare};
use nimloth_xdm::{AtomicType, AtomicValue, Integer, Item, Result, Sequence, namespaces};

use super::{Evaluator, Focus};
use crate::compile::ir::{Ir, IrKind};

/// Inclusive integer bounds of a non-empty range.
#[derive(Clone, Copy)]
pub(super) struct Bounds {
    pub from: i128,
    pub to: i128,
}

impl Bounds {
    pub fn len(self) -> i128 {
        self.to - self.from + 1
    }
}

pub(super) fn integer(i: i128) -> AtomicValue {
    AtomicValue::integer(Integer::from_i128(i))
}

impl Evaluator<'_> {
    /// For a range expression, its bounds (`Some(None)` when empty);
    /// `None` when `ir` is not a range expression.
    pub(super) fn range_of(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<Option<Option<Bounds>>> {
        let IrKind::Range(a, b) = &ir.kind else {
            return Ok(None);
        };
        let from = self.range_bound(a, focus)?;
        let to = self.range_bound(b, focus)?;
        let (Some(from), Some(to)) = (from, to) else {
            return Ok(Some(None));
        };
        if from > to {
            return Ok(Some(None));
        }
        match (from.to_i128(), to.to_i128()) {
            (Some(from), Some(to)) if to.checked_sub(from).is_some_and(|d| d < i128::MAX) => {
                Ok(Some(Some(Bounds { from, to })))
            }
            _ => Err(nimloth_xdm::Error::dynamic_limit("range bounds exceed implementation limits")),
        }
    }

    /// Materializes a range, enforcing the sequence-length limit.
    pub(super) fn materialize(&self, bounds: Option<Bounds>) -> Result<Sequence> {
        let Some(b) = bounds else {
            return Ok(Sequence::empty());
        };
        let len = usize::try_from(b.len()).unwrap_or(usize::MAX);
        self.check_length(len)?;
        self.spend(len)?;
        Ok((b.from..=b.to).map(|i| Item::Atomic(integer(i))).collect())
    }

    /// `fn:count`, `fn:empty`, `fn:exists` and `fn:subsequence` applied
    /// directly to a range expression.
    #[inline(never)]
    pub(super) fn call_on_range(
        &mut self,
        function: &FunctionDefinition,
        args: &[Ir],
        focus: Option<&Focus>,
    ) -> Result<Option<Sequence>> {
        let Some(first) = args.first() else {
            return Ok(None);
        };
        if !matches!(first.kind, IrKind::Range(..)) {
            return Ok(None);
        }
        let name = function.name();
        if name.namespace() != Some(namespaces::FN) {
            return Ok(None);
        }
        match (name.local_name(), args.len()) {
            ("count", 1) | ("empty", 1) | ("exists", 1) | ("subsequence", 2 | 3) => {}
            _ => return Ok(None),
        }
        let Some(bounds) = self.range_of(first, focus)? else {
            return Ok(None);
        };
        let len = bounds.map_or(0, Bounds::len);
        Ok(Some(match name.local_name() {
            "count" => Sequence::from(integer(len)),
            "empty" => Sequence::from(len == 0),
            "exists" => Sequence::from(len > 0),
            _ => {
                let start = self.double_argument(&args[1], focus)?;
                let length = match args.get(2) {
                    Some(l) => Some(self.double_argument(l, focus)?),
                    None => None,
                };
                self.materialize(subsequence(bounds, start, length))?
            }
        }))
    }

    fn double_argument(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<f64> {
        let value = self.eval(ir, focus)?;
        let converted = self.convert(
            value,
            &nimloth_xdm::types::SequenceType::atomic(AtomicType::Double, nimloth_xdm::types::Occurrence::One),
        )?;
        Ok(converted.first().and_then(|i| i.as_atomic()).and_then(AtomicValue::to_f64).unwrap_or(f64::NAN))
    }

    /// A general comparison where one operand is a range: existential
    /// semantics computed from the bounds.
    pub(super) fn compare_with_range(
        &mut self,
        op: ComparisonOp,
        lhs: &Ir,
        rhs: &Ir,
        focus: Option<&Focus>,
    ) -> Result<Option<bool>> {
        let (range_ir, other_ir, op) = if matches!(rhs.kind, IrKind::Range(..)) {
            (rhs, lhs, op)
        } else if matches!(lhs.kind, IrKind::Range(..)) {
            (lhs, rhs, op.swapped())
        } else {
            return Ok(None);
        };
        // Operands are evaluated in source order.
        let (other, bounds) = if std::ptr::eq(other_ir, lhs) {
            let o = if let IrKind::Range(..) = lhs.kind {
                self.spend(1)?;
                let a = self.range_of(lhs, focus)?.flatten();
                if let Some(a) = a.filter(|a| a.len() > self.env.limits.max_sequence_length as i128) {
                    // The items do not fit in memory.
                    let b = self.range_of(rhs, focus)?.flatten();
                    return Ok(Some(b.is_some_and(|b| ranges_compare(op, a, b))));
                }
                self.materialize(a)?
            } else {
                self.eval(other_ir, focus)?
            };
            (o, self.range_of(range_ir, focus)?.flatten())
        } else {
            let b = self.range_of(range_ir, focus)?.flatten();
            (self.eval(other_ir, focus)?, b)
        };
        let Some(bounds) = bounds else {
            return Ok(Some(false));
        };
        for atom in self.atomize(&other)? {
            // Untyped values are compared with integers as doubles (§3.7.2).
            let a = match atom.into_plain() {
                AtomicValue::UntypedAtomic(s) => cast_from_str(&s, AtomicType::Double)?,
                other => other,
            };
            if exists_in_range(op, &a, bounds)? {
                return Ok(Some(true));
            }
        }
        Ok(Some(false))
    }

    /// `(1 to 5)[2]` and `(1 to 5)[last()]`: the item of a range at a constant position.
    pub(super) fn item_of_range(
        &mut self,
        base: &Ir,
        predicate: &Ir,
        focus: Option<&Focus>,
    ) -> Result<Option<Sequence>> {
        if super::path::is_last(predicate) {
            let Some(bounds) = self.range_of(base, focus)? else { return Ok(None) };
            let Some(bounds) = bounds else { return Ok(Some(Sequence::empty())) };
            // The steps for asking for each item.
            self.spend(usize::try_from(bounds.len()).unwrap_or(usize::MAX).saturating_mul(3))?;
            return Ok(Some(Sequence::from(integer(bounds.to))));
        }
        let Some(position) = predicate.as_const().and_then(super::path::selected_place) else { return Ok(None) };
        let Some(bounds) = self.range_of(base, focus)? else { return Ok(None) };
        let item = bounds.zip(position).and_then(|(b, p)| {
            let offset = p - 1;
            (offset < b.len()).then(|| Sequence::from(integer(b.from + offset)))
        });
        Ok(Some(item.unwrap_or_default()))
    }

    /// Iterates a `for` clause over a range without materializing it.
    pub(super) fn for_over_range(
        &mut self,
        slot: usize,
        bounds: Option<Bounds>,
        body: &Ir,
        focus: Option<&Focus>,
    ) -> Result<Sequence> {
        let mut out = Vec::new();
        if let Some(b) = bounds {
            for i in b.from..=b.to {
                self.set_local(slot, Sequence::from(integer(i)));
                let value = self.eval(body, focus)?;
                self.append(&mut out, &value)?;
            }
        }
        Ok(Sequence::from_vec(out))
    }
}

/// Whether some integer `b` in the range satisfies `a op b`.
fn exists_in_range(op: ComparisonOp, a: &AtomicValue, b: Bounds) -> Result<bool> {
    let lo = integer(b.from);
    let hi = integer(b.to);
    Ok(match op {
        ComparisonOp::Eq => {
            value_compare(a, &lo, ComparisonOp::Ge, 0)? && value_compare(a, &hi, ComparisonOp::Le, 0)? && is_integral(a)
        }
        ComparisonOp::Ne => {
            // Raises XPTY0004 for incomparable types, like the item-wise rule.
            // Different integers can be the same as xs:double or xs:float.
            value_compare(a, &lo, ComparisonOp::Ne, 0)? || value_compare(a, &hi, ComparisonOp::Ne, 0)?
        }
        ComparisonOp::Lt => value_compare(a, &hi, ComparisonOp::Lt, 0)?,
        ComparisonOp::Le => value_compare(a, &hi, ComparisonOp::Le, 0)?,
        ComparisonOp::Gt => value_compare(a, &lo, ComparisonOp::Gt, 0)?,
        ComparisonOp::Ge => value_compare(a, &lo, ComparisonOp::Ge, 0)?,
    })
}

/// Whether `x op y` holds for some integers of the two ranges.
fn ranges_compare(op: ComparisonOp, a: Bounds, b: Bounds) -> bool {
    match op {
        ComparisonOp::Eq => a.from <= b.to && b.from <= a.to,
        ComparisonOp::Ne => a.from != b.from || a.to != b.to || a.from != a.to,
        ComparisonOp::Lt => a.from < b.to,
        ComparisonOp::Le => a.from <= b.to,
        ComparisonOp::Gt => a.to > b.from,
        ComparisonOp::Ge => a.to >= b.from,
    }
}

fn is_integral(a: &AtomicValue) -> bool {
    match a.plain() {
        AtomicValue::Integer(..) => true,
        AtomicValue::Decimal(d) => d.is_integral(),
        AtomicValue::Float(f) => f.fract() == 0.0,
        AtomicValue::Double(d) => d.fract() == 0.0,
        _ => false,
    }
}

/// `fn:subsequence` positions (F&O §14.1.10) mapped onto a range.
fn subsequence(bounds: Option<Bounds>, start: f64, length: Option<f64>) -> Option<Bounds> {
    let b = bounds?;
    let first = round_half_up(start);
    let end = match length {
        Some(l) => first + round_half_up(l),
        None => f64::INFINITY,
    };
    // Positions p (1-based) with first <= p < end, within 1..=len.
    let len = b.len() as f64;
    let lo = if first.is_nan() { return None } else { first.max(1.0) };
    let hi = if end.is_nan() { return None } else { (end - 1.0).min(len) };
    if lo > hi {
        return None;
    }
    let lo = lo.ceil() as i128;
    // As a double, the length can be more.
    let hi = (hi.floor() as i128).min(b.len());
    if lo > hi {
        return None;
    }
    Some(Bounds { from: b.from + lo - 1, to: b.from + hi - 1 })
}
