//! Aggregate functions (F&O 3.1 §14.4).

use std::cmp::Ordering;

use pegnix_xdm::atomic::{ArithmeticOp, arithmetic, cast, cast_from_str, compare};
use pegnix_xdm::{AtomicType, AtomicValue, Error, Result, Sequence};

use super::Registrar;
use super::util::check_collation;
use crate::context::FunctionContext;

pub(super) fn register(r: &mut Registrar<'_>) {
    r.add("count", &["item()*"], "xs:integer", |_, args| Ok(Sequence::from(AtomicValue::from(args[0].len()))));
    r.add("sum", &["xs:anyAtomicType*"], "xs:anyAtomicType", |_, args| sum(&args[0], Some(AtomicValue::integer(0))));
    r.add("sum", &["xs:anyAtomicType*", "xs:anyAtomicType?"], "xs:anyAtomicType?", |_, args| {
        sum(&args[0], args[1].first().and_then(|i| i.as_atomic()).cloned())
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

/// Values for numeric aggregation: untyped values become doubles.
fn numeric_values(seq: &Sequence) -> Result<Vec<AtomicValue>> {
    seq.iter()
        .map(|item| {
            let a = item.atomize();
            match a {
                AtomicValue::UntypedAtomic(s) => cast_from_str(&s, AtomicType::Double),
                a if a.is_numeric() => Ok(a),
                other => Err(Error::new(
                    "FORG0006",
                    format!("cannot aggregate values of type xs:{}", other.atomic_type().local_name()),
                )),
            }
        })
        .collect()
}

fn sum(seq: &Sequence, zero: Option<AtomicValue>) -> Result<Sequence> {
    let values = numeric_values(seq)?;
    let mut iter = values.into_iter();
    let Some(mut total) = iter.next() else {
        return Ok(zero.map(Sequence::from).unwrap_or_default());
    };
    for v in iter {
        total = arithmetic(ArithmeticOp::Add, &total, &v)?;
    }
    Ok(Sequence::from(total))
}

fn strip_derived(v: AtomicValue) -> AtomicValue {
    match v {
        AtomicValue::Integer(i, _) => AtomicValue::integer(i),
        other => other,
    }
}

fn fn_avg(_: &mut dyn FunctionContext, args: &[Sequence]) -> Result<Sequence> {
    let count = args[0].len();
    if count == 0 {
        return Ok(Sequence::empty());
    }
    let total = sum(&args[0], None)?;
    let Some(total) = total.first().and_then(|i| i.as_atomic()) else {
        return Ok(Sequence::empty());
    };
    let n = AtomicValue::from(count);
    Ok(Sequence::from(arithmetic(ArithmeticOp::Divide, total, &n)?))
}

fn level(v: &AtomicValue) -> u8 {
    match v {
        AtomicValue::Integer(..) => 0,
        AtomicValue::Decimal(_) => 1,
        AtomicValue::Float(_) => 2,
        _ => 3,
    }
}

fn extreme(ctx: &mut dyn FunctionContext, args: &[Sequence], wanted: Ordering) -> Result<Sequence> {
    check_collation(ctx, args.get(1))?;
    let mut values = Vec::with_capacity(args[0].len());
    for item in args[0].iter() {
        values.push(match item.atomize() {
            AtomicValue::UntypedAtomic(s) => cast_from_str(&s, AtomicType::Double)?,
            other => other,
        });
    }
    let Some(first) = values.first() else {
        return Ok(Sequence::empty());
    };
    let all_numeric = values.iter().all(AtomicValue::is_numeric);
    if !all_numeric {
        let comparable = |v: &AtomicValue| {
            matches!(
                (first, v),
                (AtomicValue::String(..) | AtomicValue::AnyUri(_), AtomicValue::String(..) | AtomicValue::AnyUri(_))
                    | (AtomicValue::Boolean(_), AtomicValue::Boolean(_))
            )
        };
        if !values.iter().all(comparable) {
            return Err(Error::new("FORG0006", "fn:max/fn:min arguments are not mutually comparable"));
        }
    }
    let mut best = first.clone();
    for v in &values[1..] {
        if v.is_nan() {
            best = v.clone();
            break;
        }
        if best.is_nan() {
            break;
        }
        if compare(v, &best)? == Some(wanted) {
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
    } else if matches!(best, AtomicValue::AnyUri(_)) && values.iter().any(|v| matches!(v, AtomicValue::String(..))) {
        // xs:anyURI is promoted to xs:string when compared with strings.
        best = AtomicValue::string(best.string_value());
    }
    Ok(Sequence::from(best))
}
