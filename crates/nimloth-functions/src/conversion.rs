//! The function conversion rules (XPath 3.1 §3.1.5.2).

use nimloth_xdm::atomic::cast;
use nimloth_xdm::budget::{atomic_cost, cast_cost};
use std::sync::Arc;

use nimloth_xdm::schema::{ValueContext, Variety};
use nimloth_xdm::types::{FunctionTest, ItemType, SequenceType};
use nimloth_xdm::{AtomicType, AtomicValue, Error, FunctionItem, Item, Result, SchemaType, Sequence, WorkBudget};

use crate::context::EvaluationLimits;

/// Converts an argument value to the expected parameter type: atomization,
/// casting of `xs:untypedAtomic`, numeric promotion and URI promotion,
/// followed by a type check that raises `XPTY0004` on mismatch. The steps
/// are taken from `budget`.
pub fn convert_argument(
    value: Sequence,
    expected: &SequenceType,
    limits: &EvaluationLimits,
    budget: &WorkBudget,
) -> Result<Sequence> {
    convert_value(value, expected, limits, budget, false)
}

/// The same for a built-in function. It only calls the functions it gets, with items of the
/// expected type, so that nobody sees whether one that fits anyway has the expected signature.
pub fn convert_builtin_argument(
    value: Sequence,
    expected: &SequenceType,
    limits: &EvaluationLimits,
    budget: &WorkBudget,
) -> Result<Sequence> {
    convert_value(value, expected, limits, budget, true)
}

fn convert_value(
    value: Sequence,
    expected: &SequenceType,
    limits: &EvaluationLimits,
    budget: &WorkBudget,
    keeps_functions: bool,
) -> Result<Sequence> {
    // Most arguments have the type already. These are the steps of the general way.
    // Other long sequences are not looked at: they may not be in one place yet.
    let first = if value.len() == 1 { value.first() } else { None };
    if let (Some(ItemType::Atomic(target)), Some(Item::Atomic(a))) = (&expected.item, first) {
        let same = !matches!(a, AtomicValue::Annotated(_)) && a.atomic_type() == *target;
        if same && limits.max_sequence_length > 0 && expected.occurrence.allows(1) {
            budget.spend(2 + atomic_cost(a))?;
            return Ok(value);
        }
    }
    let atomize = |value: &Sequence| value.atoms_within(budget, limits.max_sequence_length);
    let converted = match &expected.item {
        Some(ItemType::Atomic(target)) => {
            let target = *target;
            // Nothing to convert: long sequences are not copied.
            let fits = |item: &Item| match item {
                Item::Atomic(a) => {
                    (target == AtomicType::AnyAtomic || !matches!(a, AtomicValue::UntypedAtomic(_)))
                        && ItemType::Atomic(target).matches(item)
                }
                _ => false,
            };
            if value.len() > 1 && value.all_pass(1 + target as u32, &mut { fits }) {
                budget.spend_items(value.len())?;
                limits.check_sequence_length(value.len())?;
                return if expected.occurrence.allows(value.len()) {
                    Ok(value)
                } else {
                    Err(type_mismatch(&value, expected))
                };
            }
            atomize(&value)?.convert(|a| {
                budget.spend(cast_cost(&a, target))?;
                convert_atomic(a, target)
            })?
        }
        Some(ItemType::Schema(target)) => {
            let mut out = Vec::with_capacity(value.len());
            for a in atomize(&value)? {
                if matches!(a, AtomicValue::UntypedAtomic(_)) {
                    out.extend(convert_untyped(&a, target, budget)?.into_iter().map(Item::Atomic));
                } else {
                    out.push(Item::Atomic(a));
                }
            }
            Sequence::from_vec(out)
        }
        Some(numeric @ ItemType::Numeric)
            if value.len() > 1 && value.all_pass(CHEAP_NUMBERS, &mut |item| is_cheap_number(numeric, item)) =>
        {
            // The steps of the general way.
            budget.spend_items(value.len())?;
            limits.check_sequence_length(value.len())?;
            value
        }
        Some(ItemType::Numeric) => atomize(&value)?.convert(|a| match a {
            AtomicValue::UntypedAtomic(s) => nimloth_xdm::atomic::cast_from_str(&s, AtomicType::Double),
            other => Ok(other),
        })?,
        // Function coercion (§3.1.5.3): any function item of the right
        // arity is accepted and wrapped so that its result is converted to
        // the expected type when it is called.
        Some(ItemType::TypedFunction(test)) => {
            let mut out = Vec::with_capacity(value.len());
            for item in value.iter() {
                out.push(coerce_function(item, test, keeps_functions)?);
            }
            Sequence::from_vec(out)
        }
        _ => value,
    };
    if expected.matches_within(&converted, budget)? { Ok(converted) } else { Err(type_mismatch(&converted, expected)) }
}

/// The number of [`is_cheap_number`] for [`Sequence::all_pass`], other than those of [`AtomicType`] and
/// [`ItemType::number`].
const CHEAP_NUMBERS: u32 = 1 << 12;

/// Whether an item is a number that costs a single step.
fn is_cheap_number(numeric: &ItemType, item: &Item) -> bool {
    numeric.matches(item) && matches!(item, Item::Atomic(a) if atomic_cost(a) == 0)
}

/// Function coercion of one item to a typed function test. The result has exactly that signature,
/// unless `keeps_functions` says that one which fits is enough.
fn coerce_function(item: &Item, test: &FunctionTest, keeps_functions: bool) -> Result<Item> {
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
    let same = |f: &dyn FunctionItem| f.return_type() == test.result && f.parameter_types() == test.params;
    let fits = match item {
        Item::Function(f) if !keeps_functions => same(&**f),
        // Maps and arrays become functions as well (§3.1.5.3).
        Item::Map(_) | Item::Array(_) if !keeps_functions => false,
        _ => ItemType::TypedFunction(Box::new(test.clone())).matches(item),
    };
    if fits {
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
        nimloth_xdm::drop_items(self.detach_items());
    }
}

impl FunctionItem for CoercedFunction {
    fn held_items(&self) -> Vec<&Item> {
        vec![&self.inner]
    }

    fn detach_items(&mut self) -> Vec<Item> {
        vec![std::mem::replace(&mut self.inner, Item::Atomic(AtomicValue::Boolean(false)))]
    }

    fn name(&self) -> Option<nimloth_xdm::QName> {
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

/// Casts an untyped value to a user-defined type. Namespace-sensitive
/// types would need the context of the value (`XPTY0117`).
fn convert_untyped(value: &AtomicValue, target: &Arc<SchemaType>, budget: &WorkBudget) -> Result<Vec<AtomicValue>> {
    fn namespace_sensitive(t: &SchemaType) -> bool {
        match &t.variety {
            Variety::Atomic(b) => matches!(b, AtomicType::QName | AtomicType::Notation),
            Variety::Union(members) => members.iter().any(|m| namespace_sensitive(m)),
            _ => false,
        }
    }
    if namespace_sensitive(target) {
        return Err(Error::new(
            "XPTY0117",
            format!("an untyped value cannot be converted to the namespace-sensitive type {}", target.describe()),
        ));
    }
    target.cast(value, &ValueContext::new(&|_| None, budget))
}

/// The value as a built-in function sees it: functions with parameters of
/// a specific type work on built-in types, so user-defined annotations are
/// removed (the value is an instance of the built-in type either way).
pub fn strip_annotations(value: Sequence, expected: &SequenceType) -> Sequence {
    let specific = match &expected.item {
        Some(ItemType::Atomic(t)) => *t != AtomicType::AnyAtomic,
        Some(ItemType::Numeric) => true,
        _ => false,
    };
    if !specific || !value.iter().any(|i| matches!(i, Item::Atomic(AtomicValue::Annotated(_)))) {
        return value;
    }
    value
        .iter()
        .map(|i| match i {
            Item::Atomic(a) => Item::Atomic(a.plain().clone()),
            other => other.clone(),
        })
        .collect()
}

fn convert_atomic(value: AtomicValue, target: AtomicType) -> Result<AtomicValue> {
    let promoted = match value.plain() {
        AtomicValue::Integer(..) | AtomicValue::Decimal(_) => matches!(target, AtomicType::Float | AtomicType::Double),
        AtomicValue::Float(_) => target == AtomicType::Double,
        AtomicValue::AnyUri(_) => target == AtomicType::String,
        _ => false,
    };
    let value = if promoted { value.into_plain() } else { value };
    match value {
        AtomicValue::UntypedAtomic(text) if target == AtomicType::String => Ok(AtomicValue::string(text)),
        AtomicValue::UntypedAtomic(_) if target != AtomicType::AnyAtomic => {
            if matches!(target, AtomicType::QName | AtomicType::Notation) {
                let message = format!("an untyped value cannot be converted to xs:{}", target.local_name());
                return Err(Error::new("XPTY0117", message));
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
        Item::Atomic(a) => a.type_name(),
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

    fn convert(value: Sequence, expected: &SequenceType) -> Result<Sequence> {
        convert_argument(value, expected, &EvaluationLimits::default(), &WorkBudget::unlimited())
    }

    #[test]
    fn promotion_and_casting() {
        let r = convert(Sequence::from(1), &t("xs:double")).unwrap();
        assert_eq!(r.first().unwrap().as_atomic().unwrap().atomic_type(), AtomicType::Double);
        let r = convert(Sequence::from(AtomicValue::untyped("2")), &t("xs:integer")).unwrap();
        assert_eq!(r.first().unwrap().string_value().unwrap(), "2");
        let r = convert(Sequence::from(AtomicValue::untyped("2")), &t("xs:numeric?")).unwrap();
        assert_eq!(r.first().unwrap().as_atomic().unwrap().atomic_type(), AtomicType::Double);
    }

    /// Values that have the type already take the same steps as those with a user-defined type, which
    /// go the general way.
    #[test]
    fn values_of_the_expected_type() {
        let steps = |value: &AtomicValue, ty: &str| {
            let budget = WorkBudget::new(1 << 30);
            let value = Sequence::from(value.clone());
            let result = convert_argument(value, &t(ty), &EvaluationLimits::default(), &budget).unwrap();
            (result.first().unwrap().string_value().unwrap(), budget.spent())
        };
        let values = [
            (AtomicValue::string("x".repeat(1000)), "xs:string?"),
            (AtomicValue::string(""), "xs:string"),
            (AtomicValue::from(5), "xs:integer*"),
            (AtomicValue::Double(0.5), "xs:double+"),
            (AtomicValue::from(true), "xs:boolean"),
        ];
        for (value, ty) in values {
            let annotated = value.clone().annotate(&SchemaType::of_atomic(value.atomic_type()));
            assert!(matches!(annotated, AtomicValue::Annotated(_)));
            assert_eq!(steps(&value, ty), steps(&annotated, ty), "{ty}");
        }
        let limits = EvaluationLimits::default().max_sequence_length(0);
        let result = convert_argument(Sequence::from("x"), &t("xs:string"), &limits, &WorkBudget::unlimited());
        assert!(result.is_err());
        let text = convert(Sequence::from(AtomicValue::untyped("a")), &t("xs:string")).unwrap();
        assert_eq!(text.first().unwrap().as_atomic().unwrap().atomic_type(), AtomicType::String);
    }

    #[test]
    fn mismatches() {
        assert!(convert(Sequence::from("x"), &t("xs:integer")).unwrap_err().is("XPTY0004"));
        assert!(convert(Sequence::empty(), &t("xs:integer")).unwrap_err().is("XPTY0004"));
        assert!(convert(Sequence::from(AtomicValue::untyped("x")), &t("xs:integer")).unwrap_err().is("FORG0001"));
    }
}
