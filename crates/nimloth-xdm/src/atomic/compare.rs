//! Comparison of atomic values (XPath 3.1 §3.7.1, F&O 3.1 §4.3, §5.3).
//!
//! Strings are compared with the Unicode codepoint collation, the only
//! collation Nimloth supports so far. Byte-wise comparison of UTF-8 encoded
//! Rust strings yields exactly codepoint order.

use std::cmp::Ordering;

use super::{AtomicType, AtomicValue, Decimal, Duration, Integer};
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

enum Num<'a> {
    Integer(&'a Integer),
    Decimal(&'a Decimal),
    Float(f32),
    Double(f64),
}

fn numeric(v: &AtomicValue) -> Option<Num<'_>> {
    Some(match v {
        AtomicValue::Integer(i, _) => Num::Integer(i),
        AtomicValue::Decimal(d) => Num::Decimal(d),
        AtomicValue::Float(f) => Num::Float(*f),
        AtomicValue::Double(d) => Num::Double(*d),
        _ => return None,
    })
}

fn num_to_f64(n: &Num<'_>) -> f64 {
    match n {
        Num::Integer(i) => i.to_f64(),
        Num::Decimal(d) => d.to_f64(),
        Num::Float(f) => f64::from(*f),
        Num::Double(d) => *d,
    }
}

fn num_to_f32(n: &Num<'_>) -> f32 {
    match n {
        Num::Integer(i) => i.to_f32(),
        Num::Decimal(d) => d.to_f32(),
        Num::Float(f) => *f,
        Num::Double(d) => *d as f32,
    }
}

fn num_to_decimal(n: &Num<'_>) -> Decimal {
    match n {
        Num::Integer(i) => Decimal::from_integer(i).unwrap_or(Decimal::ZERO),
        Num::Decimal(d) => (*d).clone(),
        _ => Decimal::ZERO,
    }
}

fn compare_numbers(a: &Num<'_>, b: &Num<'_>) -> Option<Ordering> {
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
/// to `xs:string`. Date/time values without a timezone are compared using
/// `implicit_timezone` (minutes). Returns `Ok(None)` when the values are
/// unordered (NaN operands, unequal values of types that only support
/// equality such as QNames, gYear or mixed duration subtypes), and
/// `XPTY0004` when the types are not comparable at all.
pub fn compare(a: &AtomicValue, b: &AtomicValue, implicit_timezone: i16) -> Result<Option<Ordering>> {
    let (a, b) = (a.plain(), b.plain());
    if let (Some(x), Some(y)) = (numeric(a), numeric(b)) {
        return Ok(compare_numbers(&x, &y));
    }
    if let (Some(x), Some(y)) = (a.as_str(), b.as_str()) {
        return Ok(Some(x.cmp(y)));
    }
    match (a, b) {
        (AtomicValue::Boolean(x), AtomicValue::Boolean(y)) => Ok(Some(x.cmp(y))),
        (AtomicValue::QName(x), AtomicValue::QName(y)) | (AtomicValue::Notation(x), AtomicValue::Notation(y)) => {
            Ok(if x == y { Some(Ordering::Equal) } else { None })
        }
        (AtomicValue::DateTime(x, tx), AtomicValue::DateTime(y, ty))
            if date_time_family(*tx) == date_time_family(*ty) =>
        {
            let ordering = x.timeline(implicit_timezone).cmp(&y.timeline(implicit_timezone));
            Ok(if is_ordered_date_time(*tx) || ordering == Ordering::Equal { Some(ordering) } else { None })
        }
        (AtomicValue::Duration(x, tx), AtomicValue::Duration(y, ty)) => Ok(compare_durations(x, *tx, y, *ty)),
        (AtomicValue::Binary(x, tx), AtomicValue::Binary(y, ty)) if tx == ty => Ok(Some(x.cmp(y))),
        _ => Err(incomparable(a, b)),
    }
}

/// The primitive date/time type (dateTimeStamp compares as dateTime).
fn date_time_family(t: AtomicType) -> AtomicType {
    if t == AtomicType::DateTimeStamp { AtomicType::DateTime } else { t }
}

/// dateTime, date and time are totally ordered; the Gregorian types only
/// support equality (F&O §9.4).
fn is_ordered_date_time(t: AtomicType) -> bool {
    matches!(t, AtomicType::DateTime | AtomicType::DateTimeStamp | AtomicType::Date | AtomicType::Time)
}

/// Durations of any subtype compare for equality; only two
/// yearMonthDurations or two dayTimeDurations are ordered (F&O §8.2).
fn compare_durations(x: &Duration, tx: AtomicType, y: &Duration, ty: AtomicType) -> Option<Ordering> {
    match (tx, ty) {
        (AtomicType::YearMonthDuration, AtomicType::YearMonthDuration) => Some(x.months().cmp(&y.months())),
        (AtomicType::DayTimeDuration, AtomicType::DayTimeDuration) => Some(x.seconds().cmp(y.seconds())),
        _ => (x == y).then_some(Ordering::Equal),
    }
}

/// Whether ordering comparisons (`lt`, `gt`, ...) are defined for the pair.
fn supports_ordering(a: &AtomicValue, b: &AtomicValue) -> bool {
    match (a, b) {
        (AtomicValue::QName(_), AtomicValue::QName(_)) | (AtomicValue::Notation(_), AtomicValue::Notation(_)) => false,
        (AtomicValue::DateTime(_, t), AtomicValue::DateTime(..)) => is_ordered_date_time(*t),
        (AtomicValue::Duration(_, x), AtomicValue::Duration(_, y)) => {
            x == y && matches!(x, AtomicType::YearMonthDuration | AtomicType::DayTimeDuration)
        }
        _ => true,
    }
}

fn incomparable(a: &AtomicValue, b: &AtomicValue) -> Error {
    Error::new(
        "XPTY0004",
        format!("cannot compare xs:{} with xs:{}", a.atomic_type().local_name(), b.atomic_type().local_name()),
    )
}

/// Performs a value comparison (`eq`, `lt`, ...) on two atomic values.
pub fn value_compare(a: &AtomicValue, b: &AtomicValue, op: ComparisonOp, implicit_timezone: i16) -> Result<bool> {
    let (a, b) = (a.plain(), b.plain());
    let ordering = compare(a, b, implicit_timezone)?;
    if op.is_ordering() && !supports_ordering(a, b) {
        return Err(Error::new(
            "XPTY0004",
            format!(
                "values of type xs:{} and xs:{} can only be compared for equality",
                a.atomic_type().local_name(),
                b.atomic_type().local_name()
            ),
        ));
    }
    Ok(op.holds(ordering))
}

/// Equality used by `fn:distinct-values`, `fn:index-of` and `fn:deep-equal`
/// (F&O 3.1 §14.2.1): NaN equals NaN and incomparable values are simply
/// unequal instead of raising an error.
pub fn values_equal_for_grouping(a: &AtomicValue, b: &AtomicValue, implicit_timezone: i16) -> bool {
    let (a, b) = (a.plain(), b.plain());
    if a.is_nan() && b.is_nan() {
        return true;
    }
    matches!(compare(a, b, implicit_timezone), Ok(Some(Ordering::Equal)))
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
        assert!(value_compare(&i(1), &AtomicValue::Double(1.0), ComparisonOp::Eq, 0).unwrap());
        assert!(value_compare(&half, &AtomicValue::Double(0.5), ComparisonOp::Eq, 0).unwrap());
        assert!(value_compare(&half, &i(1), ComparisonOp::Lt, 0).unwrap());
        let nan = AtomicValue::Double(f64::NAN);
        assert!(!value_compare(&nan, &nan, ComparisonOp::Eq, 0).unwrap());
        assert!(value_compare(&nan, &nan, ComparisonOp::Ne, 0).unwrap());
        assert!(values_equal_for_grouping(&nan, &nan, 0));
    }

    #[test]
    fn strings_and_errors() {
        let a = AtomicValue::string("abc");
        let b = AtomicValue::untyped("abd");
        assert!(value_compare(&a, &b, ComparisonOp::Lt, 0).unwrap());
        assert!(value_compare(&a, &i(1), ComparisonOp::Eq, 0).unwrap_err().is("XPTY0004"));
        assert!(!values_equal_for_grouping(&a, &i(1), 0));
    }
}
