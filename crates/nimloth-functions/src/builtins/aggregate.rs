//! Aggregate functions (F&O 3.1 §14.4).

use std::cmp::Ordering;

use nimloth_xdm::atomic::{ArithmeticOp, arithmetic, cast, cast_from_str, compare};
use nimloth_xdm::{AtomicType, AtomicValue, Error, Result, Sequence};

use super::Registrar;
use super::util::{Collation, atomize, collation};
use crate::context::FunctionContext;

pub(super) fn register(r: &mut Registrar<'_>) {
    r.add("count", &["item()*"], "xs:integer", |_, args| Ok(Sequence::from(AtomicValue::from(args[0].len()))));
    r.add("sum", &["xs:anyAtomicType*"], "xs:anyAtomicType", |ctx, args| {
        sum(ctx, &args[0], Some(AtomicValue::integer(0)))
    });
    r.add("sum", &["xs:anyAtomicType*", "xs:anyAtomicType?"], "xs:anyAtomicType?", |ctx, args| {
        sum(ctx, &args[0], args[1].first().and_then(|i| i.as_atomic()).cloned())
    });
    r.add("avg", &["xs:anyAtomicType*"], "xs:anyAtomicType?", fn_avg);
    r.add("max", &["xs:anyAtomicType*"], "xs:anyAtomicType?", |ctx, args| extreme(ctx, args, Ordering::Greater));
    r.add("max", &["xs:anyAtomicType*", "xs:string"], "xs:anyAtomicType?", |ctx, args| {
        extreme(ctx, args, Ordering::Greater)
    });
    r.add("min", &["xs:anyAtomicType*"], "xs:anyAtomicType?", |ctx, args| extreme(ctx, args, Ordering::Less));
    r.add("min", &["xs:anyAtomicType*", "xs:string"], "xs:anyAtomicType?", |ctx, args| {
        extreme(ctx, args, Ordering::Less)
    });
}

/// The kinds of values that can be summed and averaged together.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Additive {
    Numeric,
    YearMonth,
    DayTime,
}

fn additive_kind(v: &AtomicValue) -> Option<Additive> {
    match v.atomic_type() {
        t if t.is_numeric() => Some(Additive::Numeric),
        AtomicType::YearMonthDuration => Some(Additive::YearMonth),
        AtomicType::DayTimeDuration => Some(Additive::DayTime),
        _ => None,
    }
}

/// Values for `fn:sum`/`fn:avg`: untyped values become doubles; all values
/// must be numeric, or all yearMonthDurations, or all dayTimeDurations.
fn additive_values(ctx: &dyn FunctionContext, seq: &Sequence) -> Result<Vec<AtomicValue>> {
    let mut values = Vec::with_capacity(seq.len());
    let mut kind = None;
    for v in atomize(ctx, seq)? {
        let v = match v.into_plain() {
            AtomicValue::UntypedAtomic(s) => cast_from_str(&s, AtomicType::Double)?,
            other => other,
        };
        let k = additive_kind(&v);
        if k.is_none() || (kind.is_some() && kind != k) {
            return Err(Error::new(
                "FORG0006",
                format!("cannot sum or average a sequence containing xs:{}", v.atomic_type().local_name()),
            ));
        }
        kind = k;
        values.push(v);
    }
    Ok(values)
}

fn sum(ctx: &mut dyn FunctionContext, seq: &Sequence, zero: Option<AtomicValue>) -> Result<Sequence> {
    let tz = ctx.implicit_timezone();
    let values = additive_values(ctx, seq)?;
    let mut iter = values.into_iter();
    let Some(mut total) = iter.next() else {
        return Ok(zero.map(Sequence::from).unwrap_or_default());
    };
    for v in iter {
        total = arithmetic(ArithmeticOp::Add, &total, &v, tz)?;
    }
    Ok(Sequence::from(total))
}

fn fn_avg(ctx: &mut dyn FunctionContext, args: &[Sequence]) -> Result<Sequence> {
    let count = args[0].len();
    if count == 0 {
        return Ok(Sequence::empty());
    }
    let total = sum(ctx, &args[0], None)?;
    let Some(total) = total.first().and_then(|i| i.as_atomic()) else {
        return Ok(Sequence::empty());
    };
    let n = AtomicValue::from(count);
    Ok(Sequence::from(arithmetic(ArithmeticOp::Divide, total, &n, ctx.implicit_timezone())?))
}

fn strip_derived(v: AtomicValue) -> AtomicValue {
    match v.into_plain() {
        AtomicValue::Integer(i, _) => AtomicValue::integer(i),
        other => other,
    }
}

fn level(v: &AtomicValue) -> u8 {
    match v.plain() {
        AtomicValue::Integer(..) => 0,
        AtomicValue::Decimal(_) => 1,
        AtomicValue::Float(_) => 2,
        _ => 3,
    }
}

/// The comparison family of a value for `fn:max`/`fn:min`; all values must
/// share one, and the family must be totally ordered (F&O §14.4.3).
fn family(v: &AtomicValue) -> Option<&'static str> {
    Some(match v.plain() {
        v if v.is_numeric() => "numeric",
        AtomicValue::String(..) | AtomicValue::AnyUri(_) => "string",
        AtomicValue::Boolean(_) => "boolean",
        AtomicValue::DateTime(_, t) => match t {
            AtomicType::DateTime | AtomicType::DateTimeStamp => "dateTime",
            AtomicType::Date => "date",
            AtomicType::Time => "time",
            _ => return None,
        },
        AtomicValue::Duration(_, AtomicType::YearMonthDuration) => "yearMonthDuration",
        AtomicValue::Duration(_, AtomicType::DayTimeDuration) => "dayTimeDuration",
        AtomicValue::Binary(_, AtomicType::HexBinary) => "hexBinary",
        AtomicValue::Binary(..) => "base64Binary",
        _ => return None,
    })
}

fn extreme(ctx: &mut dyn FunctionContext, args: &[Sequence], wanted: Ordering) -> Result<Sequence> {
    let c = collation(ctx, args.get(1))?;
    let tz = ctx.implicit_timezone();
    let mut values = Vec::with_capacity(args[0].len());
    for v in atomize(ctx, &args[0])? {
        values.push(match v {
            AtomicValue::UntypedAtomic(s) => cast_from_str(&s, AtomicType::Double)?,
            other => other,
        });
    }
    let Some(first) = values.first() else {
        return Ok(Sequence::empty());
    };
    let first_family = family(first);
    if first_family.is_none() || values.iter().any(|v| family(v) != first_family) {
        return Err(Error::new("FORG0006", "fn:max/fn:min arguments are not mutually comparable"));
    }
    let all_numeric = first_family == Some("numeric");
    let mut best = first.clone();
    for v in &values[1..] {
        if v.is_nan() {
            best = v.clone();
            break;
        }
        if best.is_nan() {
            break;
        }
        let ordering = match (v.as_str(), best.as_str()) {
            (Some(x), Some(y)) if c != Collation::Codepoint => {
                c.charge(x.len() + y.len(), ctx.budget())?;
                Some(c.compare(x, y))
            }
            _ => compare(v, &best, tz)?,
        };
        if ordering == Some(wanted) {
            best = v.clone();
        }
    }
    if all_numeric {
        // Values are compared after promotion to the least common numeric
        // type; the result has that type unless no promotion was needed,
        // in which case it keeps its own (possibly derived) type.
        let max_level = values.iter().map(level).max().unwrap_or(0);
        if level(&best) < max_level {
            let target = match max_level {
                1 => AtomicType::Decimal,
                2 => AtomicType::Float,
                _ => AtomicType::Double,
            };
            best = cast(&strip_derived(best), target)?;
        }
    } else if matches!(best.plain(), AtomicValue::AnyUri(_))
        && values.iter().any(|v| matches!(v.plain(), AtomicValue::String(..)))
    {
        // xs:anyURI is promoted to xs:string when compared with strings.
        best = AtomicValue::string(best.string_value());
    }
    Ok(Sequence::from(best))
}
