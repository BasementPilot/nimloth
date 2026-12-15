//! General, value and node comparisons (XPath 3.1 §3.7).

use pegnix_xdm::atomic::{ComparisonOp, cast_from_str, value_compare};
use pegnix_xdm::{AtomicType, AtomicValue, Error, Item, Node, Result, Sequence};

use crate::compile::ir::NodeComparison;

/// Converts an operand of a value comparison: untyped values compare as
/// strings (§3.7.1).
fn value_operand(seq: &Sequence) -> Result<Option<AtomicValue>> {
    let single = match seq.as_slice() {
        [] => return Ok(None),
        [Item::Atomic(a)] => Some(a.clone()),
        [Item::Node(n)] => Some(n.typed_value()),
        _ => None,
    };
    if let Some(a) = single {
        return Ok(Some(match a {
            AtomicValue::UntypedAtomic(s) => AtomicValue::string(s),
            other => other,
        }));
    }
    let mut atoms = seq.atomize()?;
    match atoms.len() {
        0 => Ok(None),
        1 => Ok(Some(match atoms.swap_remove(0) {
            AtomicValue::UntypedAtomic(s) => AtomicValue::string(s),
            other => other,
        })),
        n => Err(Error::new("XPTY0004", format!("a value comparison requires single items, got {n} items"))),
    }
}

/// `eq`, `ne`, `lt`, `le`, `gt`, `ge`.
pub(super) fn value(op: ComparisonOp, l: &Sequence, r: &Sequence, tz: i16) -> Result<Sequence> {
    match (value_operand(l)?, value_operand(r)?) {
        (Some(a), Some(b)) => Ok(Sequence::from(value_compare(&a, &b, op, tz)?)),
        _ => Ok(Sequence::empty()),
    }
}

/// Applies the untyped-value conversions of general comparisons (§3.7.2)
/// to one pair of atomic values.
fn general_pair(op: ComparisonOp, a: &AtomicValue, b: &AtomicValue, tz: i16) -> Result<bool> {
    fn convert(untyped: &str, other: &AtomicValue) -> Result<AtomicValue> {
        match other {
            AtomicValue::UntypedAtomic(_) | AtomicValue::String(..) | AtomicValue::AnyUri(_) => {
                Ok(AtomicValue::string(untyped))
            }
            o if o.is_numeric() => cast_from_str(untyped, AtomicType::Double),
            // Cast to the dynamic type of the other operand (§3.7.2).
            o => cast_from_str(untyped, o.atomic_type()),
        }
    }
    match (a, b) {
        (AtomicValue::UntypedAtomic(x), _) => {
            let x = convert(x, b)?;
            let y = match b {
                AtomicValue::UntypedAtomic(s) => AtomicValue::string(s.clone()),
                other => other.clone(),
            };
            value_compare(&x, &y, op, tz)
        }
        (_, AtomicValue::UntypedAtomic(y)) => {
            let y = convert(y, a)?;
            value_compare(a, &y, op, tz)
        }
        _ => value_compare(a, b, op, tz),
    }
}

/// `=`, `!=`, `<`, `<=`, `>`, `>=`: existentially quantified over the
/// atomized operands.
pub(super) fn general(op: ComparisonOp, l: &Sequence, r: &Sequence, tz: i16) -> Result<bool> {
    let left = l.atomize()?;
    if left.is_empty() {
        return Ok(false);
    }
    let right = r.atomize()?;
    for a in &left {
        for b in &right {
            if general_pair(op, a, b, tz)? {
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
