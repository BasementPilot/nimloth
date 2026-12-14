//! Comparison of atomic values (XPath 3.1 §3.7.1, F&O 3.1 §4.3, §5.3).
//!
//! Strings are compared with the Unicode codepoint collation, the only
//! collation Pegnix supports so far. Byte-wise comparison of UTF-8 encoded
//! Rust strings yields exactly codepoint order.

use std::cmp::Ordering;

use super::{AtomicValue, Decimal};
use crate::error::{Error, Result};

/// A value comparison operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComparisonOp {
    /// `eq` / `=`
    Eq,
    /// `ne` / `!=`
    Ne,
    /// `lt` / `<`
    Lt,
    /// `le` / `<=`
    Le,
    /// `gt` / `>`
    Gt,
    /// `ge` / `>=`
    Ge,
}

impl ComparisonOp {
    /// Evaluates the operator on a comparison outcome; `None` means the
    /// operands are unordered (NaN, or unequal QNames).
    pub fn holds(self, ordering: Option<Ordering>) -> bool {
        match ordering {
            None => self == ComparisonOp::Ne,
            Some(o) => match self {
                ComparisonOp::Eq => o == Ordering::Equal,
                ComparisonOp::Ne => o != Ordering::Equal,
                ComparisonOp::Lt => o == Ordering::Less,
                ComparisonOp::Le => o != Ordering::Greater,
                ComparisonOp::Gt => o == Ordering::Greater,
                ComparisonOp::Ge => o != Ordering::Less,
            },
        }
    }

    /// The operator with its operands swapped (`a < b` ⇔ `b > a`).
    pub fn swapped(self) -> ComparisonOp {
        match self {
            ComparisonOp::Lt => ComparisonOp::Gt,
            ComparisonOp::Le => ComparisonOp::Ge,
            ComparisonOp::Gt => ComparisonOp::Lt,
            ComparisonOp::Ge => ComparisonOp::Le,
            other => other,
        }
    }

    fn is_ordering(self) -> bool {
        !matches!(self, ComparisonOp::Eq | ComparisonOp::Ne)
    }
}

enum Num {
    Integer(i128),
    Decimal(Decimal),
    Float(f32),
    Double(f64),
}

fn numeric(v: &AtomicValue) -> Option<Num> {
    Some(match v {
        AtomicValue::Integer(i, _) => Num::Integer(i.to_i128()?),
        AtomicValue::Decimal(d) => Num::Decimal(*d),
        AtomicValue::Float(f) => Num::Float(*f),
        AtomicValue::Double(d) => Num::Double(*d),
        _ => return None,
    })
}

fn num_to_f64(n: &Num) -> f64 {
    match n {
        Num::Integer(i) => *i as f64,
        Num::Decimal(d) => d.to_f64(),
        Num::Float(f) => f64::from(*f),
        Num::Double(d) => *d,
    }
}

fn num_to_f32(n: &Num) -> f32 {
    match n {
        Num::Integer(i) => *i as f32,
        Num::Decimal(d) => d.to_f32(),
        Num::Float(f) => *f,
        Num::Double(d) => *d as f32,
    }
}

fn num_to_decimal(n: &Num) -> Decimal {
    match n {
        Num::Integer(i) => Decimal::from_parts(*i, 0),
        Num::Decimal(d) => *d,
        _ => Decimal::ZERO,
    }
}

fn compare_numbers(a: &Num, b: &Num) -> Option<Ordering> {
    match (a, b) {
        (Num::Double(_), _) | (_, Num::Double(_)) => num_to_f64(a).partial_cmp(&num_to_f64(b)),
        (Num::Float(_), _) | (_, Num::Float(_)) => num_to_f32(a).partial_cmp(&num_to_f32(b)),
        (Num::Integer(x), Num::Integer(y)) => Some(x.cmp(y)),
        _ => Some(num_to_decimal(a).cmp(&num_to_decimal(b))),
    }
}

/// Compares two atomic values that are comparable under value comparison.
///
/// `xs:untypedAtomic` is treated as `xs:string` and `xs:anyURI` is promoted
/// to `xs:string`. Returns `Ok(None)` when the values are unordered (NaN
/// operands, or distinct QNames which have no ordering), and `XPTY0004`
/// when the types are not comparable.
pub fn compare(a: &AtomicValue, b: &AtomicValue) -> Result<Option<Ordering>> {
    if let (Some(x), Some(y)) = (numeric(a), numeric(b)) {
        return Ok(compare_numbers(&x, &y));
    }
    if let (Some(x), Some(y)) = (a.as_str(), b.as_str()) {
        return Ok(Some(x.cmp(y)));
    }
    match (a, b) {
        (AtomicValue::Boolean(x), AtomicValue::Boolean(y)) => Ok(Some(x.cmp(y))),
        (AtomicValue::QName(x), AtomicValue::QName(y)) => Ok(if x == y { Some(Ordering::Equal) } else { None }),
        _ => Err(incomparable(a, b)),
    }
}

fn incomparable(a: &AtomicValue, b: &AtomicValue) -> Error {
    Error::new(
        "XPTY0004",
        format!("cannot compare xs:{} with xs:{}", a.atomic_type().local_name(), b.atomic_type().local_name()),
    )
}

/// Performs a value comparison (`eq`, `lt`, ...) on two atomic values.
pub fn value_compare(a: &AtomicValue, b: &AtomicValue, op: ComparisonOp) -> Result<bool> {
    if op.is_ordering() && matches!((a, b), (AtomicValue::QName(_), AtomicValue::QName(_))) {
        return Err(Error::new("XPTY0004", "xs:QName values can only be compared for equality"));
    }
    Ok(op.holds(compare(a, b)?))
}

/// Equality used by `fn:distinct-values`, `fn:index-of` and `fn:deep-equal`
/// (F&O 3.1 §14.2.1): NaN equals NaN and incomparable values are simply
/// unequal instead of raising an error.
pub fn values_equal_for_grouping(a: &AtomicValue, b: &AtomicValue) -> bool {
    if a.is_nan() && b.is_nan() {
        return true;
    }
    matches!(compare(a, b), Ok(Some(Ordering::Equal)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atomic::Decimal;

    fn i(v: i64) -> AtomicValue {
        AtomicValue::integer(v)
    }

    #[test]
    fn numeric_promotion() {
        let half = AtomicValue::Decimal(Decimal::parse("0.5").unwrap());
        assert!(value_compare(&i(1), &AtomicValue::Double(1.0), ComparisonOp::Eq).unwrap());
        assert!(value_compare(&half, &AtomicValue::Double(0.5), ComparisonOp::Eq).unwrap());
        assert!(value_compare(&half, &i(1), ComparisonOp::Lt).unwrap());
        let nan = AtomicValue::Double(f64::NAN);
        assert!(!value_compare(&nan, &nan, ComparisonOp::Eq).unwrap());
        assert!(value_compare(&nan, &nan, ComparisonOp::Ne).unwrap());
        assert!(values_equal_for_grouping(&nan, &nan));
    }

    #[test]
    fn strings_and_errors() {
        let a = AtomicValue::string("abc");
        let b = AtomicValue::untyped("abd");
        assert!(value_compare(&a, &b, ComparisonOp::Lt).unwrap());
        assert!(value_compare(&a, &i(1), ComparisonOp::Eq).unwrap_err().is("XPTY0004"));
        assert!(!values_equal_for_grouping(&a, &i(1)));
    }
}
