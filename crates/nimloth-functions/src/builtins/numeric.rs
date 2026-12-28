//! Numeric functions (F&O 3.1 §4.4 and §4.5).

use nimloth_xdm::atomic::{RoundingMode, cast};
use nimloth_xdm::{AtomicType, AtomicValue, Decimal, Error, Item, Result, Sequence};

use super::Registrar;
use super::util::{context_item, integer_arg, opt_atomic};

pub(super) fn register(r: &mut Registrar<'_>) {
    r.add("abs", &["xs:numeric?"], "xs:numeric?", |_, a| unary(a, abs));
    r.add("ceiling", &["xs:numeric?"], "xs:numeric?", |_, a| unary(a, |v| round_value(v, 0, RoundingMode::Ceiling)));
    r.add("floor", &["xs:numeric?"], "xs:numeric?", |_, a| unary(a, |v| round_value(v, 0, RoundingMode::Floor)));
    r.add("round", &["xs:numeric?"], "xs:numeric?", |_, a| unary(a, |v| round_value(v, 0, RoundingMode::HalfUp)));
    r.add("round", &["xs:numeric?", "xs:integer"], "xs:numeric?", |_, a| {
        let p = precision(&a[1])?;
        unary(a, |v| round_value(v, p, RoundingMode::HalfUp))
    });
    r.add("round-half-to-even", &["xs:numeric?"], "xs:numeric?", |_, a| {
        unary(a, |v| round_value(v, 0, RoundingMode::HalfEven))
    });
    r.add("round-half-to-even", &["xs:numeric?", "xs:integer"], "xs:numeric?", |_, a| {
        let p = precision(&a[1])?;
        unary(a, |v| round_value(v, p, RoundingMode::HalfEven))
    });
    r.add_focus("number", &[], "xs:double", |ctx, _| {
        let value = context_item(ctx)?.atomize_within(ctx.budget())?;
        Ok(number(Some(&value)))
    });
    r.add("number", &["xs:anyAtomicType?"], "xs:double", |_, a| Ok(number(opt_atomic(&a[0]))));
}

fn precision(arg: &Sequence) -> Result<i64> {
    let p = integer_arg(arg)?;
    // No number has as many digits before or after the point.
    Ok(p.clamp(-(1 << 40), 1 << 40) as i64)
}

fn unary(args: &[Sequence], f: impl Fn(&AtomicValue) -> Result<AtomicValue>) -> Result<Sequence> {
    match opt_atomic(&args[0]) {
        Some(v) => Ok(Sequence::from(f(v)?)),
        None => Ok(Sequence::empty()),
    }
}

fn overflow() -> Error {
    Error::new("FOAR0002", "numeric overflow")
}

fn abs(v: &AtomicValue) -> Result<AtomicValue> {
    Ok(match v {
        // Results of derived integer types are xs:integer (F&O §4.4.1).
        AtomicValue::Integer(i, _) => AtomicValue::integer(i.checked_abs().ok_or_else(overflow)?),
        AtomicValue::Decimal(d) => AtomicValue::Decimal(d.checked_abs().ok_or_else(overflow)?),
        AtomicValue::Float(f) => AtomicValue::Float(f.abs()),
        AtomicValue::Double(d) => AtomicValue::Double(d.abs()),
        other => other.clone(),
    })
}

/// Rounds a float or double as a decimal. `to` converts the result, once.
fn round_double(x: f64, precision: i64, mode: RoundingMode, to: impl Fn(&Decimal) -> f64) -> f64 {
    if !x.is_finite() || x == 0.0 {
        return x;
    }
    let rounded = Decimal::from_f64_exact(x).and_then(|d| d.round(precision, mode)).map_or(x, |d| to(&d));
    // A negative argument that rounds to zero yields negative zero.
    if rounded == 0.0 && x < 0.0 { -0.0 } else { rounded }
}

fn round_value(v: &AtomicValue, precision: i64, mode: RoundingMode) -> Result<AtomicValue> {
    Ok(match v {
        AtomicValue::Integer(i, _) => {
            if precision >= 0 {
                AtomicValue::integer(i.clone())
            } else {
                let d = Decimal::from_integer(i).ok_or_else(overflow)?;
                let r = d.round(precision, mode).ok_or_else(overflow)?;
                AtomicValue::integer(r.trunc_to_integer())
            }
        }
        AtomicValue::Decimal(d) => AtomicValue::Decimal(d.round(precision, mode).ok_or_else(overflow)?),
        AtomicValue::Float(f) => {
            let to_float = |d: &Decimal| f64::from(d.to_f32());
            AtomicValue::Float(round_double(f64::from(*f), precision, mode, to_float) as f32)
        }
        AtomicValue::Double(d) => AtomicValue::Double(round_double(*d, precision, mode, Decimal::to_f64)),
        other => other.clone(),
    })
}

fn number(v: Option<&AtomicValue>) -> Sequence {
    let d = match v {
        None => f64::NAN,
        Some(v) => match cast(v, AtomicType::Double) {
            Ok(AtomicValue::Double(d)) => d,
            _ => f64::NAN,
        },
    };
    Sequence::one(Item::Atomic(AtomicValue::Double(d)))
}
