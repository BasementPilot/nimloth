//! The function conversion rules (XPath 3.1 §3.1.5.2).

use pegnix_xdm::atomic::cast;
use std::sync::Arc;

use pegnix_xdm::types::{FunctionTest, ItemType, SequenceType};
use pegnix_xdm::{AtomicType, AtomicValue, Error, FunctionItem, Item, Result, Sequence};

/// Converts an argument value to the expected parameter type: atomization,
/// casting of `xs:untypedAtomic`, numeric promotion and URI promotion,
/// followed by a type check that raises `XPTY0004` on mismatch.
pub fn convert_argument(value: Sequence, expected: &SequenceType) -> Result<Sequence> {
    let converted = match &expected.item {
        Some(ItemType::Atomic(target)) => {
            let target = *target;
            let mut out = Vec::with_capacity(value.len());
            for a in value.atomize()? {
                out.push(Item::Atomic(convert_atomic(a, target)?));
            }
            Sequence::from_vec(out)
        }
        Some(ItemType::Numeric) => {
            let mut out = Vec::with_capacity(value.len());
            for a in value.atomize()? {
                let a = match a {
                    AtomicValue::UntypedAtomic(s) => pegnix_xdm::atomic::cast_from_str(&s, AtomicType::Double)?,
                    other => other,
                };
                out.push(Item::Atomic(a));
            }
            Sequence::from_vec(out)
        }
        // Function coercion (§3.1.5.3): any function item of the right
        // arity is accepted and wrapped so that its result is converted to
        // the expected type when it is called.
        Some(ItemType::TypedFunction(test)) => {
            let mut out = Vec::with_capacity(value.len());
            for item in value.iter() {
                out.push(coerce_function(item, test)?);
            }
            Sequence::from_vec(out)
        }
        _ => value,
    };
    if expected.matches(&converted) { Ok(converted) } else { Err(type_mismatch(&converted, expected)) }
}

/// Function coercion of one item to a typed function test.
fn coerce_function(item: &Item, test: &FunctionTest) -> Result<Item> {
    let arity = match item {
        Item::Function(f) => f.arity(),
        Item::Map(_) | Item::Array(_) => 1,
        other => {
            return Err(Error::new("XPTY0004", format!("expected a function, got {}", other.describe())));
        }
    };
    if arity != test.params.len() {
        return Err(Error::new(
            "XPTY0004",
            format!("expected a function of arity {}, got {}", test.params.len(), item.describe()),
        ));
    }
    if ItemType::TypedFunction(Box::new(test.clone())).matches(item) {
        return Ok(item.clone());
    }
    Ok(Item::Function(Arc::new(CoercedFunction { inner: item.clone(), test: test.clone() })))
}

/// A function item produced by function coercion: it has the signature of
/// the expected type; calling it calls `inner` and converts the result to
/// the expected result type (the evaluator implements the call).
#[derive(Debug)]
pub struct CoercedFunction {
    /// The coerced function item.
    pub inner: Item,
    /// The expected signature.
    pub test: FunctionTest,
}

impl Drop for CoercedFunction {
    fn drop(&mut self) {
        pegnix_xdm::drop_items(self.detach_items());
    }
}

impl FunctionItem for CoercedFunction {
    fn detach_items(&mut self) -> Vec<Item> {
        vec![std::mem::replace(&mut self.inner, Item::Atomic(AtomicValue::Boolean(false)))]
    }

    fn name(&self) -> Option<pegnix_xdm::QName> {
        match &self.inner {
            Item::Function(f) => f.name(),
            _ => None,
        }
    }

    fn arity(&self) -> usize {
        self.test.params.len()
    }

    fn parameter_types(&self) -> Vec<SequenceType> {
        self.test.params.clone()
    }

    fn return_type(&self) -> SequenceType {
        self.test.result.clone()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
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
        other => other.describe(),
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
        assert_eq!(r.first().unwrap().string_value().unwrap(), "2");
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
