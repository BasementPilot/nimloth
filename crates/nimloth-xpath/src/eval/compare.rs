//! General, value and node comparisons (XPath 3.1 §3.7).

use nimloth_xdm::atomic::{ComparisonOp, cast_from_str, value_compare};
use nimloth_xdm::budget::atomic_cost;
use nimloth_xdm::{AtomicType, AtomicValue, Error, Item, Node, Result, Sequence, WorkBudget};

use crate::compile::ir::NodeComparison;

/// What bounds the work of a comparison.
#[derive(Clone, Copy)]
pub(super) struct Limits<'a> {
    pub budget: &'a WorkBudget,
    pub max_sequence_length: usize,
}

impl Limits<'_> {
    pub(super) fn atomize(self, value: &Sequence) -> Result<Vec<AtomicValue>> {
        value.atomize_within(self.budget, self.max_sequence_length)
    }
}

/// Converts an operand of a value comparison: untyped values compare as
/// strings (§3.7.1).
fn value_operand(seq: &Sequence, limits: Limits<'_>) -> Result<Option<AtomicValue>> {
    let single = match seq.as_slice() {
        [] => return Ok(None),
        [Item::Atomic(a)] => Some(a.clone()),
        [Item::Node(n)] if !n.document().is_typed() => Some(n.untyped_value_within(limits.budget)?),
        _ => None,
    };
    if let Some(a) = single {
        limits.budget.spend(atomic_cost(&a))?;
        return Ok(Some(match a.into_plain() {
            AtomicValue::UntypedAtomic(s) => AtomicValue::string(s),
            other => other,
        }));
    }
    let mut atoms = limits.atomize(seq)?;
    match atoms.len() {
        0 => Ok(None),
        1 => Ok(Some(match atoms.swap_remove(0).into_plain() {
            AtomicValue::UntypedAtomic(s) => AtomicValue::string(s),
            other => other,
        })),
        n => Err(Error::new("XPTY0004", format!("a value comparison requires single items, got {n} items"))),
    }
}

/// Compares two atomic values; strings use the default collation when it
/// is not the codepoint collation (§3.7.1).
fn compare_atomic(
    a: &AtomicValue,
    b: &AtomicValue,
    op: ComparisonOp,
    tz: i16,
    collation: Option<&nimloth_functions::Collation>,
    budget: &WorkBudget,
) -> Result<bool> {
    if let (Some(c), Some(x), Some(y)) = (collation, a.as_str(), b.as_str()) {
        if !matches!(a, AtomicValue::UntypedAtomic(_)) && !matches!(b, AtomicValue::UntypedAtomic(_)) {
            c.charge(x.len() + y.len(), budget)?;
            let ordering = c.compare_strings(x, y);
            return Ok(match op {
                ComparisonOp::Eq => ordering.is_eq(),
                ComparisonOp::Ne => ordering.is_ne(),
                ComparisonOp::Lt => ordering.is_lt(),
                ComparisonOp::Le => ordering.is_le(),
                ComparisonOp::Gt => ordering.is_gt(),
                ComparisonOp::Ge => ordering.is_ge(),
            });
        }
    }
    value_compare(a, b, op, tz)
}

/// `eq`, `ne`, `lt`, `le`, `gt`, `ge`.
pub(super) fn value(
    op: ComparisonOp,
    l: &Sequence,
    r: &Sequence,
    tz: i16,
    collation: Option<&nimloth_functions::Collation>,
    limits: Limits<'_>,
) -> Result<Sequence> {
    match (value_operand(l, limits)?, value_operand(r, limits)?) {
        (Some(a), Some(b)) => Ok(Sequence::from(compare_atomic(&a, &b, op, tz, collation, limits.budget)?)),
        _ => Ok(Sequence::empty()),
    }
}

/// Applies the untyped-value conversions of general comparisons (§3.7.2)
/// to one pair of atomic values.
/// The namespaces for prefixes in untyped values.
pub(super) type Prefixes<'a> = &'a dyn Fn(Option<&str>) -> Option<String>;

fn general_pair(
    op: ComparisonOp,
    a: &AtomicValue,
    b: &AtomicValue,
    tz: i16,
    collation: Option<&nimloth_functions::Collation>,
    budget: &WorkBudget,
    resolve: Prefixes<'_>,
) -> Result<bool> {
    fn convert(untyped: &str, other: &AtomicValue, resolve: Prefixes<'_>) -> Result<AtomicValue> {
        match other {
            AtomicValue::QName(_) => nimloth_xdm::atomic::cast_string_to_qname(untyped, resolve),
            AtomicValue::UntypedAtomic(_) | AtomicValue::String(..) | AtomicValue::AnyUri(_) => {
                Ok(AtomicValue::string(untyped))
            }
            o if o.is_numeric() => cast_from_str(untyped, AtomicType::Double),
            // Cast to the primitive type of the other operand (§3.7.2),
            // except that the ordered duration types are kept.
            o => cast_from_str(
                untyped,
                match o.atomic_type() {
                    t @ (AtomicType::DayTimeDuration | AtomicType::YearMonthDuration) => t,
                    t => t.primitive(),
                },
            ),
        }
    }
    let (a, b) = (a.plain(), b.plain());
    match (a, b) {
        (AtomicValue::UntypedAtomic(x), _) => {
            let x = convert(x, b, resolve)?;
            let y = match b {
                AtomicValue::UntypedAtomic(s) => AtomicValue::string(s.clone()),
                other => other.clone(),
            };
            compare_atomic(&x, &y, op, tz, collation, budget)
        }
        (_, AtomicValue::UntypedAtomic(y)) => {
            let y = convert(y, a, resolve)?;
            compare_atomic(a, &y, op, tz, collation, budget)
        }
        _ => compare_atomic(a, b, op, tz, collation, budget),
    }
}

/// `=`, `!=`, `<`, `<=`, `>`, `>=`: existentially quantified over the
/// atomized operands.
pub(super) fn general(
    op: ComparisonOp,
    l: &Sequence,
    r: &Sequence,
    tz: i16,
    collation: Option<&nimloth_functions::Collation>,
    limits: Limits<'_>,
    resolve: Prefixes<'_>,
) -> Result<bool> {
    let left = limits.atomize(l)?;
    if left.is_empty() {
        return Ok(false);
    }
    let right = limits.atomize(r)?;
    for a in &left {
        let cost = atomic_cost(a);
        for b in &right {
            limits.budget.spend(1 + cost.max(atomic_cost(b)))?;
            if general_pair(op, a, b, tz, collation, limits.budget, resolve)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn single_node(seq: &Sequence) -> Result<Option<Node>> {
    match seq.as_slice() {
        [] => Ok(None),
        [Item::Node(n)] => Ok(Some(n.clone())),
        [_] => Err(Error::new("XPTY0004", "node comparison operands must be nodes")),
        _ => Err(Error::new("XPTY0004", "node comparison operands must be single nodes")),
    }
}

/// `is`, `<<`, `>>`.
pub(super) fn node(op: NodeComparison, l: &Sequence, r: &Sequence) -> Result<Sequence> {
    match (single_node(l)?, single_node(r)?) {
        (Some(a), Some(b)) => Ok(Sequence::from(match op {
            NodeComparison::Is => a == b,
            NodeComparison::Precedes => a < b,
            NodeComparison::Follows => a > b,
        })),
        _ => Ok(Sequence::empty()),
    }
}
