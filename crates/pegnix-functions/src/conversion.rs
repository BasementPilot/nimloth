//! The function conversion rules (XPath 3.1 §3.1.5.2).

use pegnix_xdm::atomic::cast;
use pegnix_xdm::types::{ItemType, SequenceType};
use pegnix_xdm::{AtomicType, AtomicValue, Error, Item, Result, Sequence};

/// Converts an argument value to the expected parameter type: atomization,
/// casting of `xs:untypedAtomic`, numeric promotion and URI promotion,
/// followed by a type check that raises `XPTY0004` on mismatch.
pub fn convert_argument(value: Sequence, expected: &SequenceType) -> Result<Sequence> {
    let converted = match &expected.item {
        Some(ItemType::Atomic(target)) => {
            let target = *target;
            let mut out = Vec::with_capacity(value.len());
            for item in value.iter() {
                out.push(Item::Atomic(convert_atomic(item.atomize(), target)?));
            }
            Sequence::from_vec(out)
        }
        Some(ItemType::Numeric) => {
            let mut out = Vec::with_capacity(value.len());
            for item in value.iter() {
                let a = match item.atomize() {
                    AtomicValue::UntypedAtomic(s) => pegnix_xdm::atomic::cast_from_str(&s, AtomicType::Double)?,
                    other => other,
                };
                out.push(Item::Atomic(a));
            }
            Sequence::from_vec(out)
        }
        _ => value,
    };
    if expected.matches(&converted) { Ok(converted) } else { Err(type_mismatch(&converted, expected)) }
}

fn convert_atomic(value: AtomicValue, target: AtomicType) -> Result<AtomicValue> {
    match value {
        AtomicValue::UntypedAtomic(_) if target != AtomicType::AnyAtomic => {
            if target == AtomicType::QName {
                return Err(Error::new("XPTY0117", "an untyped value cannot be converted to xs:QName"));
            }
            cast(&value, target)
        }
        // Numeric promotion (§B.1).
        AtomicValue::Integer(..) | AtomicValue::Decimal(_)
            if matches!(target, AtomicType::Float | AtomicType::Double) =>
        {
            cast(&value, target)
        }
        AtomicValue::Float(_) if target == AtomicType::Double => cast(&value, target),
        // URI promotion.
        AtomicValue::AnyUri(s) if target == AtomicType::String => Ok(AtomicValue::string(s)),
        other => Ok(other),
    }
}

fn type_mismatch(value: &Sequence, expected: &SequenceType) -> Error {
    let actual = match value.len() {
        0 => "an empty sequence".to_owned(),
        1 => describe(&value.as_slice()[0]),
        n => format!("a sequence of {n} items"),
    };
    Error::new("XPTY0004", format!("expected {expected}, got {actual}"))
}

fn describe(item: &Item) -> String {
    match item {
        Item::Atomic(a) => format!("xs:{}", a.atomic_type().local_name()),
        Item::Node(n) => format!("{}()", n.kind().name()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signature::parse_sequence_type;

    fn t(s: &str) -> SequenceType {
        parse_sequence_type(s).unwrap()
    }

    #[test]
    fn promotion_and_casting() {
        let r = convert_argument(Sequence::from(1), &t("xs:double")).unwrap();
        assert_eq!(r.first().unwrap().as_atomic().unwrap().atomic_type(), AtomicType::Double);
        let r = convert_argument(Sequence::from(AtomicValue::untyped("2")), &t("xs:integer")).unwrap();
        assert_eq!(r.first().unwrap().string_value(), "2");
        let r = convert_argument(Sequence::from(AtomicValue::untyped("2")), &t("xs:numeric?")).unwrap();
        assert_eq!(r.first().unwrap().as_atomic().unwrap().atomic_type(), AtomicType::Double);
    }

    #[test]
    fn mismatches() {
        assert!(convert_argument(Sequence::from("x"), &t("xs:integer")).unwrap_err().is("XPTY0004"));
        assert!(convert_argument(Sequence::empty(), &t("xs:integer")).unwrap_err().is("XPTY0004"));
        assert!(
            convert_argument(Sequence::from(AtomicValue::untyped("x")), &t("xs:integer")).unwrap_err().is("FORG0001")
        );
    }
}
