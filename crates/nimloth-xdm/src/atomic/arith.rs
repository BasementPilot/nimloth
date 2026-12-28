//! Arithmetic on numeric atomic values (XPath 3.1 §3.5, F&O 3.1 §4.2).

use super::cast::double_to_integer;
use std::sync::Arc;

use super::{AtomicType, AtomicValue, DateTime, Decimal, Duration, Integer};
use crate::error::{Error, Result};

/// A binary arithmetic operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArithmeticOp {
    /// `+`
    Add,
    /// `-`
    Subtract,
    /// `*`
    Multiply,
    /// `div`
    Divide,
    /// `idiv`
    IntegerDivide,
    /// `mod`
    Modulo,
}

impl ArithmeticOp {
    /// The operator as written in XPath.
    pub fn symbol(self) -> &'static str {
        match self {
            ArithmeticOp::Add => "+",
            ArithmeticOp::Subtract => "-",
            ArithmeticOp::Multiply => "*",
            ArithmeticOp::Divide => "div",
            ArithmeticOp::IntegerDivide => "idiv",
            ArithmeticOp::Modulo => "mod",
        }
    }
}

/// Numeric promotion level (integer < decimal < float < double).
fn level(v: &AtomicValue) -> Option<u8> {
    match v {
        AtomicValue::Integer(..) => Some(0),
        AtomicValue::Decimal(_) => Some(1),
        AtomicValue::Float(_) => Some(2),
        AtomicValue::Double(_) => Some(3),
        _ => None,
    }
}

fn untyped_to_double(v: &AtomicValue) -> Result<AtomicValue> {
    match v {
        AtomicValue::UntypedAtomic(s) => super::cast_from_str(s, AtomicType::Double),
        other => Ok(other.clone()),
    }
}

fn overflow() -> Error {
    Error::new("FOAR0002", "numeric operation overflow (exceeds implementation limits)")
}

fn division_by_zero() -> Error {
    Error::new("FOAR0001", "division by zero")
}

fn as_integer(v: &AtomicValue) -> Integer {
    match v {
        AtomicValue::Integer(i, _) => i.clone(),
        _ => Integer::ZERO,
    }
}

fn as_decimal(v: &AtomicValue) -> Result<Decimal> {
    match v {
        AtomicValue::Integer(i, _) => Decimal::from_integer(i).ok_or_else(overflow),
        AtomicValue::Decimal(d) => Ok(d.clone()),
        _ => Ok(Decimal::ZERO),
    }
}

/// Applies a binary arithmetic operator to two atomic operands.
///
/// `xs:untypedAtomic` operands are cast to `xs:double` first. Numeric,
/// duration and date/time operands follow the operator mapping of XPath 3.1
/// Appendix B.2; `implicit_timezone` (minutes) is used when subtracting
/// date/time values without a timezone. Other combinations raise `XPTY0004`.
pub fn arithmetic(op: ArithmeticOp, a: &AtomicValue, b: &AtomicValue, implicit_timezone: i16) -> Result<AtomicValue> {
    let (a, b) = (a.plain(), b.plain());
    // What most are.
    match (a, b) {
        (AtomicValue::Integer(a, _), AtomicValue::Integer(b, _)) => return integer_op(op, a, b),
        (AtomicValue::Double(a), AtomicValue::Double(b)) if op != ArithmeticOp::IntegerDivide => {
            return Ok(AtomicValue::Double(double_op(op, *a, *b)));
        }
        _ => {}
    }
    let a = untyped_to_double(a)?;
    let b = untyped_to_double(b)?;
    if is_temporal(&a) || is_temporal(&b) {
        return temporal(op, &a, &b, implicit_timezone);
    }
    let (la, lb) = match (level(&a), level(&b)) {
        (Some(x), Some(y)) => (x, y),
        _ => {
            return Err(Error::new(
                "XPTY0004",
                format!(
                    "operator '{}' is not defined for xs:{} and xs:{}",
                    op.symbol(),
                    a.atomic_type().local_name(),
                    b.atomic_type().local_name()
                ),
            ));
        }
    };
    match la.max(lb) {
        0 => integer_op(op, &as_integer(&a), &as_integer(&b)),
        1 => decimal_op(op, &as_decimal(&a)?, &as_decimal(&b)?),
        2 => {
            let (x, y) = (promoted_to_float(&a), promoted_to_float(&b));
            match op {
                // The quotient is an xs:float as well: 0.5 idiv 0.1 is 5 (F&O §4.2.5).
                ArithmeticOp::IntegerDivide => float_idiv(f64::from(x), f64::from(y), f64::from(x / y)),
                _ => Ok(AtomicValue::Float(float_op(op, x, y))),
            }
        }
        _ => {
            let x = a.to_f64().unwrap_or(f64::NAN);
            let y = b.to_f64().unwrap_or(f64::NAN);
            match op {
                ArithmeticOp::IntegerDivide => float_idiv(x, y, x / y),
                _ => Ok(AtomicValue::Double(double_op(op, x, y))),
            }
        }
    }
}

/// The type to which numbers are cast before they are ordered together, as by `fn:max` (F&O 3.1 §14.4.3) and
/// `order by` (XQuery 3.1 §3.12.8): `xs:double` or `xs:float`, or `None` if they have the same primitive type.
/// Comparing two of them in the type that these two have in common is not transitive.
pub fn common_numeric_type<'v>(values: impl IntoIterator<Item = &'v AtomicValue>) -> Option<AtomicType> {
    let (mut exact, mut float, mut double) = (false, false, false);
    for value in values {
        match value.plain() {
            AtomicValue::Integer(..) | AtomicValue::Decimal(_) => exact = true,
            AtomicValue::Float(_) => float = true,
            AtomicValue::Double(_) => double = true,
            _ => {}
        }
    }
    match (exact, float, double) {
        (true, _, true) | (_, true, true) => Some(AtomicType::Double),
        (true, true, false) => Some(AtomicType::Float),
        _ => None,
    }
}

/// The nearest whole number, the higher one of two (`fn:round`), as for positions in `fn:substring`.
pub fn round_half_up(x: f64) -> f64 {
    // Adding a half first would be rounded itself: 0.49999999999999994 + 0.5 is 1.
    let lower = x.floor();
    if x - lower >= 0.5 { lower + 1.0 } else { lower }
}

/// A number as it is cast to `xs:float`: rounded once, not to a double before.
fn promoted_to_float(value: &AtomicValue) -> f32 {
    match value {
        AtomicValue::Float(f) => *f,
        AtomicValue::Integer(i, _) => i.to_f32(),
        AtomicValue::Decimal(d) => d.to_f32(),
        other => other.to_f64().unwrap_or(f64::NAN) as f32,
    }
}

fn integer_op(op: ArithmeticOp, a: &Integer, b: &Integer) -> Result<AtomicValue> {
    let result = match op {
        ArithmeticOp::Add => a.checked_add(b).ok_or_else(overflow)?,
        ArithmeticOp::Subtract => a.checked_sub(b).ok_or_else(overflow)?,
        ArithmeticOp::Multiply => a.checked_mul(b).ok_or_else(overflow)?,
        ArithmeticOp::Divide => {
            let x = Decimal::from_integer(a).ok_or_else(overflow)?;
            let y = Decimal::from_integer(b).ok_or_else(overflow)?;
            return decimal_op(op, &x, &y);
        }
        ArithmeticOp::IntegerDivide | ArithmeticOp::Modulo => {
            if b.is_zero() {
                return Err(division_by_zero());
            }
            let r = if op == ArithmeticOp::IntegerDivide { a.checked_div(b) } else { a.checked_rem(b) };
            r.ok_or_else(overflow)?
        }
    };
    Ok(AtomicValue::integer(result))
}

fn decimal_op(op: ArithmeticOp, a: &Decimal, b: &Decimal) -> Result<AtomicValue> {
    if matches!(op, ArithmeticOp::Divide | ArithmeticOp::IntegerDivide | ArithmeticOp::Modulo) && b.is_zero() {
        return Err(division_by_zero());
    }
    let result = match op {
        ArithmeticOp::Add => a.checked_add(b),
        ArithmeticOp::Subtract => a.checked_sub(b),
        ArithmeticOp::Multiply => a.checked_mul(b),
        ArithmeticOp::Divide => a.checked_div(b),
        ArithmeticOp::Modulo => a.checked_rem(b),
        ArithmeticOp::IntegerDivide => {
            return a.checked_idiv(b).map(AtomicValue::integer).ok_or_else(overflow);
        }
    };
    result.map(AtomicValue::Decimal).ok_or_else(overflow)
}

fn double_op(op: ArithmeticOp, a: f64, b: f64) -> f64 {
    match op {
        ArithmeticOp::Add => a + b,
        ArithmeticOp::Subtract => a - b,
        ArithmeticOp::Multiply => a * b,
        ArithmeticOp::Divide => a / b,
        // IEEE fmod: the result has the sign of the dividend, as required
        // by op:numeric-mod.
        ArithmeticOp::Modulo | ArithmeticOp::IntegerDivide => a % b,
    }
}

fn float_op(op: ArithmeticOp, a: f32, b: f32) -> f32 {
    match op {
        ArithmeticOp::Add => a + b,
        ArithmeticOp::Subtract => a - b,
        ArithmeticOp::Multiply => a * b,
        ArithmeticOp::Divide => a / b,
        ArithmeticOp::Modulo | ArithmeticOp::IntegerDivide => a % b,
    }
}

/// `op:numeric-integer-divide` for float and double operands.
fn float_idiv(a: f64, b: f64, quotient: f64) -> Result<AtomicValue> {
    if b == 0.0 {
        return Err(division_by_zero());
    }
    if a.is_nan() || b.is_nan() || a.is_infinite() {
        return Err(Error::new("FOAR0002", "idiv operand is NaN or the dividend is infinite"));
    }
    double_to_integer(quotient.trunc()).map(AtomicValue::integer).map_err(|_| overflow())
}

/// Unary minus (`op:numeric-unary-minus`).
pub fn negate(v: &AtomicValue) -> Result<AtomicValue> {
    let v = v.plain();
    match untyped_to_double(v)? {
        AtomicValue::Integer(i, _) => i.checked_neg().map(AtomicValue::integer).ok_or_else(overflow),
        AtomicValue::Decimal(d) => d.checked_neg().map(AtomicValue::Decimal).ok_or_else(overflow),
        AtomicValue::Float(f) => Ok(AtomicValue::Float(-f)),
        AtomicValue::Double(d) => Ok(AtomicValue::Double(-d)),
        AtomicValue::Duration(d, t) => {
            let negated = Duration::new(
                d.months().checked_neg().ok_or_else(duration_overflow)?,
                d.seconds().checked_neg().ok_or_else(duration_overflow)?,
            )?;
            Ok(duration_value(negated, t))
        }
        other => Err(Error::new(
            "XPTY0004",
            format!("unary minus is not defined for xs:{}", other.atomic_type().local_name()),
        )),
    }
}

fn is_temporal(v: &AtomicValue) -> bool {
    matches!(v, AtomicValue::DateTime(..) | AtomicValue::Duration(..))
}

fn not_defined(op: ArithmeticOp, a: &AtomicValue, b: &AtomicValue) -> Error {
    Error::new(
        "XPTY0004",
        format!(
            "operator '{}' is not defined for xs:{} and xs:{}",
            op.symbol(),
            a.atomic_type().local_name(),
            b.atomic_type().local_name()
        ),
    )
}

fn duration_overflow() -> Error {
    Error::new("FODT0002", "duration overflow")
}

fn duration_value(d: Duration, t: AtomicType) -> AtomicValue {
    AtomicValue::Duration(Arc::new(d), t)
}

/// The numeric operand of duration multiplication/division as a decimal
/// (the operand type is xs:double, F&O §8.4).
fn factor(v: &AtomicValue) -> Result<Option<f64>> {
    if !v.is_numeric() {
        return Ok(None);
    }
    let f = v.to_f64().unwrap_or(f64::NAN);
    if f.is_nan() {
        return Err(Error::new("FOCA0005", "NaN supplied as a duration factor"));
    }
    Ok(Some(f))
}

fn temporal(op: ArithmeticOp, a: &AtomicValue, b: &AtomicValue, tz: i16) -> Result<AtomicValue> {
    use ArithmeticOp::*;
    use AtomicType::{DayTimeDuration as Dt, YearMonthDuration as Ym};
    match (a, b) {
        (AtomicValue::Duration(x, tx), AtomicValue::Duration(y, ty)) if tx == ty && matches!(tx, Ym | Dt) => match op {
            Add | Subtract => {
                let (months, seconds) = if op == Add {
                    (x.months().checked_add(y.months()), x.seconds().checked_add(y.seconds()))
                } else {
                    (x.months().checked_sub(y.months()), x.seconds().checked_sub(y.seconds()))
                };
                let d = Duration::new(months.ok_or_else(duration_overflow)?, seconds.ok_or_else(duration_overflow)?)?;
                Ok(duration_value(d, *tx))
            }
            Divide => {
                let (n, d) = if *tx == Ym {
                    (Decimal::from_parts(i128::from(x.months()), 0), Decimal::from_parts(i128::from(y.months()), 0))
                } else {
                    (x.seconds().clone(), y.seconds().clone())
                };
                if d.is_zero() {
                    return Err(division_by_zero());
                }
                n.checked_div(&d).map(AtomicValue::Decimal).ok_or_else(overflow)
            }
            _ => Err(not_defined(op, a, b)),
        },
        (AtomicValue::Duration(d, t), n) | (n, AtomicValue::Duration(d, t))
            if matches!(t, Ym | Dt) && n.is_numeric() && (op == Multiply || (op == Divide && std::ptr::eq(n, b))) =>
        {
            let Some(f) = factor(n)? else {
                return Err(not_defined(op, a, b));
            };
            scale_duration(d, *t, f, op == Divide)
        }
        (AtomicValue::DateTime(x, tx), AtomicValue::DateTime(y, ty))
            if op == Subtract
                && family(*tx) == family(*ty)
                && matches!(family(*tx), AtomicType::DateTime | AtomicType::Date | AtomicType::Time) =>
        {
            let seconds = x.timeline(tz).checked_sub(&y.timeline(tz)).ok_or_else(duration_overflow)?;
            Ok(duration_value(Duration::new(0, seconds)?, Dt))
        }
        (AtomicValue::DateTime(x, tx), AtomicValue::Duration(d, td)) if matches!(op, Add | Subtract) => {
            add_duration(x, *tx, d, *td, op == Subtract)
                .map_err(|e| if e.is("XPTY0004") { not_defined(op, a, b) } else { e })
        }
        (AtomicValue::Duration(d, td), AtomicValue::DateTime(x, tx)) if op == Add => {
            add_duration(x, *tx, d, *td, false).map_err(|e| if e.is("XPTY0004") { not_defined(op, a, b) } else { e })
        }
        _ => Err(not_defined(op, a, b)),
    }
}

fn family(t: AtomicType) -> AtomicType {
    if t == AtomicType::DateTimeStamp { AtomicType::DateTime } else { t }
}

/// Duration multiplication or division by a double (F&O §8.4.3–8.4.4).
/// yearMonthDurations round to the nearest month, halves upwards.
fn scale_duration(d: &Duration, t: AtomicType, f: f64, divide: bool) -> Result<AtomicValue> {
    if divide && f == 0.0 {
        return Err(duration_overflow());
    }
    if f.is_infinite() {
        if divide {
            return Ok(duration_value(Duration::zero(), t));
        }
        return Err(duration_overflow());
    }
    let factor = Decimal::from_f64(f).ok_or_else(duration_overflow)?;
    if t == AtomicType::YearMonthDuration {
        let months = Decimal::from_parts(i128::from(d.months()), 0);
        let raw = if divide { months.checked_div(&factor) } else { months.checked_mul(&factor) };
        let rounded = raw.and_then(|m| m.round(0, super::RoundingMode::HalfUp)).ok_or_else(duration_overflow)?;
        let months = rounded.trunc_to_integer().to_i64().ok_or_else(duration_overflow)?;
        Ok(duration_value(Duration::new(months, Decimal::ZERO)?, t))
    } else {
        let raw = if divide { d.seconds().checked_div(&factor) } else { d.seconds().checked_mul(&factor) };
        Ok(duration_value(Duration::new(0, raw.ok_or_else(duration_overflow)?)?, t))
    }
}

/// Adds (or subtracts) a duration to a date/time value (F&O §9.7).
fn add_duration(x: &DateTime, tx: AtomicType, d: &Duration, td: AtomicType, subtract: bool) -> Result<AtomicValue> {
    let result = match (family(tx), td) {
        (AtomicType::DateTime | AtomicType::Date, AtomicType::YearMonthDuration) => {
            let months = if subtract { d.months().checked_neg().ok_or_else(duration_overflow)? } else { d.months() };
            x.add_months(months)?
        }
        (AtomicType::DateTime | AtomicType::Date | AtomicType::Time, AtomicType::DayTimeDuration) => {
            let seconds =
                if subtract { d.seconds().checked_neg().ok_or_else(duration_overflow)? } else { d.seconds().clone() };
            // Whole days do not change a time, so that they cannot leave the range of years either.
            let day = Decimal::from_parts(86_400, 0);
            let seconds = match family(tx) {
                AtomicType::Time => seconds.checked_rem(&day).ok_or_else(duration_overflow)?,
                _ => seconds,
            };
            x.add_seconds(&seconds)?.project(family(tx))
        }
        _ => return Err(Error::new("XPTY0004", "unsupported date/time arithmetic")),
    };
    Ok(AtomicValue::DateTime(Arc::new(result), tx))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn i(v: i64) -> AtomicValue {
        AtomicValue::integer(v)
    }

    fn eval(op: ArithmeticOp, a: AtomicValue, b: AtomicValue) -> Result<String> {
        arithmetic(op, &a, &b, 0).map(|v| format!("{}:{}", v.atomic_type().local_name(), v.string_value()))
    }

    #[test]
    fn integer_ops() {
        assert_eq!(eval(ArithmeticOp::Add, i(1), i(2)).unwrap(), "integer:3");
        assert_eq!(eval(ArithmeticOp::Divide, i(10), i(4)).unwrap(), "decimal:2.5");
        assert_eq!(eval(ArithmeticOp::IntegerDivide, i(10), i(3)).unwrap(), "integer:3");
        assert_eq!(eval(ArithmeticOp::IntegerDivide, i(-10), i(3)).unwrap(), "integer:-3");
        assert_eq!(eval(ArithmeticOp::Modulo, i(-10), i(3)).unwrap(), "integer:-1");
        assert!(eval(ArithmeticOp::Divide, i(1), i(0)).unwrap_err().is("FOAR0001"));
        assert!(eval(ArithmeticOp::Modulo, i(1), i(0)).unwrap_err().is("FOAR0001"));
        let big = AtomicValue::integer(Integer::from_i128(i128::MAX));
        assert_eq!(eval(ArithmeticOp::Add, big, i(1)).unwrap(), "integer:170141183460469231731687303715884105728");
    }

    #[test]
    fn promotion() {
        assert_eq!(eval(ArithmeticOp::Add, i(1), AtomicValue::Double(0.5)).unwrap(), "double:1.5");
        assert_eq!(eval(ArithmeticOp::Add, i(1), AtomicValue::Float(0.5)).unwrap(), "float:1.5");
        assert_eq!(eval(ArithmeticOp::Add, AtomicValue::untyped("2"), i(1)).unwrap(), "double:3");
        assert_eq!(
            eval(ArithmeticOp::Divide, AtomicValue::Double(1.0), AtomicValue::Double(0.0)).unwrap(),
            "double:INF"
        );
        assert!(
            eval(ArithmeticOp::IntegerDivide, AtomicValue::Double(1.0), AtomicValue::Double(0.0))
                .unwrap_err()
                .is("FOAR0001")
        );
        assert!(eval(ArithmeticOp::Add, AtomicValue::string("1"), i(1)).unwrap_err().is("XPTY0004"));
        assert!(eval(ArithmeticOp::Add, AtomicValue::untyped("x"), i(1)).unwrap_err().is("FORG0001"));
    }
}
