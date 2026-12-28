//! Casting between atomic types (F&O 3.1 §19).

use std::sync::Arc;

use super::binary::{parse_base64, parse_hex};
use super::decimal::DecimalParseError;
use super::format::parse_double_lexical;
use super::{AtomicType, AtomicValue, Decimal, Integer};
use super::{DateTime, Duration};
use crate::chars::{
    collapse_whitespace, is_name, is_ncname, is_nmtoken, is_qname, replace_whitespace, trim_xml_whitespace,
};
use crate::error::{Error, Result};
use crate::qname::QName;

/// Casts `value` to `target` following F&O 3.1 §19.
///
/// Casting a string to `xs:QName` needs namespace bindings; use
/// [`cast_string_to_qname`] for that case (this function raises `XPTY0117`).
pub fn cast(value: &AtomicValue, target: AtomicType) -> Result<AtomicValue> {
    let value = value.plain();
    if target == AtomicType::AnyAtomic {
        return Err(Error::new("XPST0080", "cannot cast to the abstract type xs:anyAtomicType"));
    }
    if value.atomic_type() == target {
        return Ok(value.clone());
    }
    if let AtomicValue::String(s, _) | AtomicValue::UntypedAtomic(s) = value {
        return cast_from_str(s, target);
    }
    match target.primitive() {
        AtomicType::String => {
            let s = value.string_value();
            if target == AtomicType::String {
                Ok(AtomicValue::String(Arc::from(s), AtomicType::String))
            } else {
                cast_from_str(&s, target)
            }
        }
        AtomicType::UntypedAtomic => Ok(AtomicValue::UntypedAtomic(Arc::from(value.string_value()))),
        AtomicType::AnyUri => match value {
            AtomicValue::AnyUri(s) => Ok(AtomicValue::AnyUri(s.clone())),
            _ => Err(not_castable(value, target)),
        },
        AtomicType::Boolean => match value {
            AtomicValue::Boolean(b) => Ok(AtomicValue::Boolean(*b)),
            AtomicValue::Integer(i, _) => Ok(AtomicValue::Boolean(!i.is_zero())),
            AtomicValue::Decimal(d) => Ok(AtomicValue::Boolean(!d.is_zero())),
            AtomicValue::Float(f) => Ok(AtomicValue::Boolean(!(*f == 0.0 || f.is_nan()))),
            AtomicValue::Double(d) => Ok(AtomicValue::Boolean(!(*d == 0.0 || d.is_nan()))),
            _ => Err(not_castable(value, target)),
        },
        AtomicType::Decimal | AtomicType::Float | AtomicType::Double => numeric_cast(value, target),
        AtomicType::QName => match value {
            AtomicValue::QName(q) | AtomicValue::Notation(q) => Ok(AtomicValue::QName(q.clone())),
            _ => Err(not_castable(value, target)),
        },
        t if t.is_date_time() => date_time_cast(value, target),
        AtomicType::Duration => match value {
            AtomicValue::Duration(d, _) => Ok(AtomicValue::Duration(Arc::new(d.project(target)), target)),
            _ => Err(not_castable(value, target)),
        },
        AtomicType::HexBinary | AtomicType::Base64Binary => match value {
            AtomicValue::Binary(b, _) => Ok(AtomicValue::Binary(b.clone(), target)),
            _ => Err(not_castable(value, target)),
        },
        _ => Err(not_castable(value, target)),
    }
}

/// Casts between date/time types (F&O §19.1.6): dateTime casts to every
/// date/time type, date to every one except xs:time, the others only to
/// themselves.
fn date_time_cast(value: &AtomicValue, target: AtomicType) -> Result<AtomicValue> {
    let AtomicValue::DateTime(d, source) = value else {
        return Err(not_castable(value, target));
    };
    let source = if *source == AtomicType::DateTimeStamp { AtomicType::DateTime } else { *source };
    let allowed = match source {
        AtomicType::DateTime => true,
        AtomicType::Date => target != AtomicType::Time,
        other => other == target || (other == AtomicType::DateTime && target == AtomicType::DateTimeStamp),
    };
    if !allowed {
        return Err(not_castable(value, target));
    }
    if target == AtomicType::DateTimeStamp && d.timezone().is_none() {
        return Err(Error::new("FORG0001", "xs:dateTimeStamp requires a timezone"));
    }
    Ok(AtomicValue::DateTime(Arc::new(d.project(target)), target))
}

fn not_castable(value: &AtomicValue, target: AtomicType) -> Error {
    Error::new(
        "XPTY0004",
        format!("cannot cast a value of type xs:{} to xs:{}", value.atomic_type().local_name(), target.local_name()),
    )
}

fn invalid_lexical(s: &str, target: AtomicType) -> Error {
    Error::new("FORG0001", format!("'{s}' is not a valid lexical form of xs:{}", target.local_name()))
}

fn numeric_cast(value: &AtomicValue, target: AtomicType) -> Result<AtomicValue> {
    if target.is_integer() {
        let i = match value {
            AtomicValue::Integer(i, _) => i.clone(),
            AtomicValue::Decimal(d) => d.trunc_to_integer(),
            AtomicValue::Float(_) | AtomicValue::Double(_) => {
                let f = value.to_f64().unwrap_or(f64::NAN);
                double_to_integer(f)?
            }
            AtomicValue::Boolean(b) => Integer::from(u8::from(*b)),
            _ => return Err(not_castable(value, target)),
        };
        return check_integer_bounds(i, target);
    }
    match target {
        AtomicType::Decimal => match value {
            AtomicValue::Integer(i, _) => Decimal::from_integer(i)
                .map(AtomicValue::Decimal)
                .ok_or_else(|| Error::new("FOCA0001", "integer too large for xs:decimal")),
            AtomicValue::Decimal(d) => Ok(AtomicValue::Decimal(d.clone())),
            AtomicValue::Float(_) | AtomicValue::Double(_) => {
                let f = value.to_f64().unwrap_or(f64::NAN);
                if !f.is_finite() {
                    return Err(Error::new("FOCA0002", format!("cannot cast {f} to xs:decimal")));
                }
                // The exact value of the binary floating-point number: with
                // unlimited decimal precision it is the closest decimal
                // (F&O §19.1.2.3), and it keeps casts consistent with
                // op:same-key.
                let d = Decimal::from_f64_exact(f);
                d.map(AtomicValue::Decimal).ok_or_else(|| Error::new("FOCA0001", "value too large for xs:decimal"))
            }
            AtomicValue::Boolean(b) => Ok(AtomicValue::Decimal(Decimal::from_parts(i128::from(u8::from(*b)), 0))),
            _ => Err(not_castable(value, target)),
        },
        AtomicType::Float => match value {
            AtomicValue::Boolean(b) => Ok(AtomicValue::Float(if *b { 1.0 } else { 0.0 })),
            AtomicValue::Decimal(d) => Ok(AtomicValue::Float(d.to_f32())),
            AtomicValue::Integer(i, _) => Ok(AtomicValue::Float(i.to_f32())),
            AtomicValue::Double(d) => Ok(AtomicValue::Float(*d as f32)),
            AtomicValue::Float(f) => Ok(AtomicValue::Float(*f)),
            _ => Err(not_castable(value, target)),
        },
        AtomicType::Double => match value {
            AtomicValue::Boolean(b) => Ok(AtomicValue::Double(if *b { 1.0 } else { 0.0 })),
            v if v.is_numeric() => Ok(AtomicValue::Double(v.to_f64().unwrap_or(f64::NAN))),
            _ => Err(not_castable(value, target)),
        },
        _ => Err(not_castable(value, target)),
    }
}

/// Truncates a double to an integer, raising `FOCA0002` for NaN/INF and
/// `FOCA0003` when out of the supported range.
pub(crate) fn double_to_integer(f: f64) -> Result<Integer> {
    if !f.is_finite() {
        return Err(Error::new("FOCA0002", format!("cannot convert {f} to xs:integer")));
    }
    Integer::from_f64_integral(f.trunc()).ok_or_else(|| Error::new("FOCA0003", "value too large for xs:integer"))
}

fn check_integer_bounds(i: Integer, target: AtomicType) -> Result<AtomicValue> {
    let (min, max) = target.integer_bounds();
    let below = min.is_some_and(|m| i < Integer::from_i128(m));
    let above = max.is_some_and(|m| i > Integer::from_i128(m));
    if below || above {
        // Writing down a large number takes much longer than comparing it.
        let number = if i.words() > 32 { "a number with hundreds of digits".to_owned() } else { i.to_string() };
        return Err(Error::new("FORG0001", format!("{number} is out of range for xs:{}", target.local_name())));
    }
    Ok(AtomicValue::Integer(i, target))
}

fn is_language(s: &str) -> bool {
    let mut parts = s.split('-');
    let first_ok =
        parts.next().is_some_and(|p| (1..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphabetic()));
    first_ok && parts.all(|p| (1..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// Casts a string (or `xs:untypedAtomic`) lexical form to `target`.
pub fn cast_from_str(s: &str, target: AtomicType) -> Result<AtomicValue> {
    use AtomicType as T;
    match target {
        T::AnyAtomic => Err(Error::new("XPST0080", "cannot cast to xs:anyAtomicType")),
        T::String => Ok(AtomicValue::String(Arc::from(s), T::String)),
        T::UntypedAtomic => Ok(AtomicValue::UntypedAtomic(Arc::from(s))),
        T::NormalizedString => Ok(AtomicValue::String(Arc::from(replace_whitespace(s)), target)),
        T::Token | T::Language | T::NmToken | T::Name | T::NcName | T::Id | T::IdRef | T::Entity => {
            let v = collapse_whitespace(s);
            let valid = match target {
                T::Token => true,
                T::Language => is_language(&v),
                T::NmToken => is_nmtoken(&v),
                T::Name => is_name(&v),
                _ => is_ncname(&v),
            };
            if valid { Ok(AtomicValue::String(Arc::from(v), target)) } else { Err(invalid_lexical(s, target)) }
        }
        T::AnyUri => Ok(AtomicValue::AnyUri(Arc::from(collapse_whitespace(s)))),
        T::Boolean => match trim_xml_whitespace(s) {
            "true" | "1" => Ok(AtomicValue::Boolean(true)),
            "false" | "0" => Ok(AtomicValue::Boolean(false)),
            _ => Err(invalid_lexical(s, target)),
        },
        T::Decimal => match Decimal::parse(trim_xml_whitespace(s)) {
            Ok(d) => Ok(AtomicValue::Decimal(d)),
            Err(DecimalParseError::Invalid) => Err(invalid_lexical(s, target)),
            Err(DecimalParseError::TooManyDigits) => {
                Err(Error::new("FOCA0006", format!("'{s}' has too many digits for xs:decimal")))
            }
        },
        T::Float => {
            let t = trim_xml_whitespace(s);
            match parse_double_lexical(t) {
                Some(d) if d.is_finite() => {
                    t.parse::<f32>().map(AtomicValue::Float).map_err(|_| invalid_lexical(s, target))
                }
                Some(d) => Ok(AtomicValue::Float(d as f32)),
                None => Err(invalid_lexical(s, target)),
            }
        }
        T::Double => parse_double_lexical(trim_xml_whitespace(s))
            .map(AtomicValue::Double)
            .ok_or_else(|| invalid_lexical(s, target)),
        T::QName => Err(Error::new("XPTY0117", "casting to xs:QName requires a string literal and namespace context")),
        t if t.is_date_time() => {
            DateTime::parse(&collapse_whitespace(s), t).map(|d| AtomicValue::DateTime(Arc::new(d), t))
        }
        t if t.is_duration() => {
            Duration::parse(&collapse_whitespace(s), t).map(|d| AtomicValue::Duration(Arc::new(d), t))
        }
        T::HexBinary => parse_hex(s)
            .map(|b| AtomicValue::Binary(Arc::from(b), T::HexBinary))
            .ok_or_else(|| invalid_lexical(s, target)),
        T::Base64Binary => parse_base64(s)
            .map(|b| AtomicValue::Binary(Arc::from(b), T::Base64Binary))
            .ok_or_else(|| invalid_lexical(s, target)),
        t if t.is_integer() => match Integer::parse(trim_xml_whitespace(s)) {
            Ok(i) => check_integer_bounds(i, t),
            Err(false) => Err(invalid_lexical(s, target)),
            Err(true) => Err(Error::new("FOCA0003", format!("'{s}' is too large for xs:integer"))),
        },
        _ => Err(invalid_lexical(s, target)),
    }
}

/// Casts a lexical QName to `xs:QName`, resolving its prefix with
/// `resolve` (`None` asks for the default namespace for unprefixed names).
pub fn cast_string_to_qname(s: &str, resolve: &dyn Fn(Option<&str>) -> Option<String>) -> Result<AtomicValue> {
    let t = trim_xml_whitespace(s);
    if !is_qname(t) {
        return Err(invalid_lexical(s, AtomicType::QName));
    }
    match t.split_once(':') {
        Some((prefix, local)) => {
            let ns = resolve(Some(prefix))
                .ok_or_else(|| Error::new("FONS0004", format!("no namespace binding for prefix '{prefix}'")))?;
            Ok(AtomicValue::QName(QName::with_prefix(Some(prefix), Some(&ns), local)))
        }
        None => {
            let ns = resolve(None);
            Ok(AtomicValue::QName(QName::new(ns.as_deref(), t)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AtomicType as T;

    fn s(v: &AtomicValue) -> String {
        v.string_value()
    }

    #[test]
    fn string_to_numbers() {
        assert_eq!(s(&cast_from_str(" 42 ", T::Integer).unwrap()), "42");
        assert!(cast_from_str("4.2", T::Integer).unwrap_err().is("FORG0001"));
        assert!(cast_from_str("300", T::UnsignedByte).unwrap_err().is("FORG0001"));
        assert_eq!(s(&cast_from_str("1.50", T::Decimal).unwrap()), "1.5");
        assert_eq!(s(&cast_from_str("-INF", T::Double).unwrap()), "-INF");
        assert_eq!(s(&cast_from_str("1e7", T::Double).unwrap()), "1.0E7");
        assert_eq!(s(&cast_from_str("0.1", T::Float).unwrap()), "0.1");
        assert!(cast_from_str("abc", T::Double).unwrap_err().is("FORG0001"));
    }

    #[test]
    fn numeric_conversions() {
        let d = AtomicValue::Double(3.9);
        assert_eq!(s(&cast(&d, T::Integer).unwrap()), "3");
        assert!(cast(&AtomicValue::Double(f64::NAN), T::Integer).unwrap_err().is("FOCA0002"));
        assert!(cast(&AtomicValue::Double(f64::INFINITY), T::Decimal).unwrap_err().is("FOCA0002"));
        assert_eq!(s(&cast(&AtomicValue::Double(1e30), T::Integer).unwrap()), "1000000000000000019884624838656");
        assert_eq!(s(&cast(&AtomicValue::Boolean(true), T::Double).unwrap()), "1");
        assert_eq!(s(&cast(&AtomicValue::Double(0.0), T::Boolean).unwrap()), "false");
        assert_eq!(s(&cast(&AtomicValue::integer(5), T::Short).unwrap()), "5");
    }

    #[test]
    fn strings() {
        assert_eq!(s(&cast_from_str("  a   b ", T::Token).unwrap()), "a b");
        assert!(cast_from_str("a b", T::NcName).unwrap_err().is("FORG0001"));
        assert!(cast_from_str("en-US", T::Language).is_ok());
        assert!(cast_from_str("toolonglanguage", T::Language).is_err());
        assert_eq!(s(&cast(&AtomicValue::integer(7), T::Token).unwrap()), "7");
        assert!(cast(&AtomicValue::integer(7), T::AnyUri).unwrap_err().is("XPTY0004"));
    }

    #[test]
    fn qnames() {
        let r = |p: Option<&str>| match p {
            Some("x") => Some("urn:x".to_owned()),
            _ => None,
        };
        let q = cast_string_to_qname("x:a", &r).unwrap();
        assert_eq!(s(&q), "x:a");
        assert!(cast_string_to_qname("y:a", &r).unwrap_err().is("FONS0004"));
        assert!(cast_string_to_qname("1a", &r).unwrap_err().is("FORG0001"));
    }
}
