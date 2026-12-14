//! Arithmetic on numeric atomic values (XPath 3.1 §3.5, F&O 3.1 §4.2).

use super::cast::double_to_integer;
use super::{AtomicType, AtomicValue, Decimal, Integer};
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
        AtomicValue::Decimal(d) => Ok(*d),
        _ => Ok(Decimal::ZERO),
    }
}

/// Applies a binary arithmetic operator to two atomic operands.
///
/// `xs:untypedAtomic` operands are cast to `xs:double` first. Non-numeric
/// operands raise `XPTY0004` (date/time and duration arithmetic is not
/// implemented yet).
pub fn arithmetic(op: ArithmeticOp, a: &AtomicValue, b: &AtomicValue) -> Result<AtomicValue> {
    let a = untyped_to_double(a)?;
    let b = untyped_to_double(b)?;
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
            let x = a.to_f64().unwrap_or(f64::NAN) as f32;
            let y = b.to_f64().unwrap_or(f64::NAN) as f32;
            let x = if let AtomicValue::Float(f) = a { f } else { x };
            let y = if let AtomicValue::Float(f) = b { f } else { y };
            match op {
                ArithmeticOp::IntegerDivide => float_idiv(f64::from(x), f64::from(y)),
                _ => Ok(AtomicValue::Float(float_op(op, x, y))),
            }
        }
        _ => {
            let x = a.to_f64().unwrap_or(f64::NAN);
            let y = b.to_f64().unwrap_or(f64::NAN);
            match op {
                ArithmeticOp::IntegerDivide => float_idiv(x, y),
                _ => Ok(AtomicValue::Double(double_op(op, x, y))),
            }
        }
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
fn float_idiv(a: f64, b: f64) -> Result<AtomicValue> {
    if b == 0.0 {
        return Err(division_by_zero());
    }
    if a.is_nan() || b.is_nan() || a.is_infinite() {
        return Err(Error::new("FOAR0002", "idiv operand is NaN or the dividend is infinite"));
    }
    let q = (a / b).trunc();
    double_to_integer(q).map(AtomicValue::integer).map_err(|_| overflow())
}

/// Unary minus (`op:numeric-unary-minus`).
pub fn negate(v: &AtomicValue) -> Result<AtomicValue> {
    match untyped_to_double(v)? {
        AtomicValue::Integer(i, _) => i.checked_neg().map(AtomicValue::integer).ok_or_else(overflow),
        AtomicValue::Decimal(d) => d.checked_neg().map(AtomicValue::Decimal).ok_or_else(overflow),
        AtomicValue::Float(f) => Ok(AtomicValue::Float(-f)),
        AtomicValue::Double(d) => Ok(AtomicValue::Double(-d)),
        other => Err(Error::new(
            "XPTY0004",
            format!("unary minus is not defined for xs:{}", other.atomic_type().local_name()),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn i(v: i64) -> AtomicValue {
        AtomicValue::integer(v)
    }

    fn eval(op: ArithmeticOp, a: AtomicValue, b: AtomicValue) -> Result<String> {
        arithmetic(op, &a, &b).map(|v| format!("{}:{}", v.atomic_type().local_name(), v.string_value()))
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
        assert!(eval(ArithmeticOp::Add, big, i(1)).unwrap_err().is("FOAR0002"));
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
