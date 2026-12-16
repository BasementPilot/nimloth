//! Function items, maps and arrays (XDM 3.1 §2.8).

use std::any::Any;
use std::cmp::Ordering;
use std::fmt;
use std::sync::Arc;

use crate::atomic::{AtomicValue, compare};
use crate::item::Item;
use crate::qname::QName;
use crate::sequence::Sequence;
use crate::types::SequenceType;

/// A function item. Implementations live in the language crates (closures
/// hold compiled code); XDM only needs the properties of XDM §2.8.1.
pub trait FunctionItem: Send + Sync + fmt::Debug {
    /// The function name, absent for anonymous functions.
    fn name(&self) -> Option<QName>;
    /// The number of parameters.
    fn arity(&self) -> usize;
    /// The declared parameter types.
    fn parameter_types(&self) -> Vec<SequenceType>;
    /// The declared result type.
    fn return_type(&self) -> SequenceType;
    /// Downcasting support for the evaluator that created the item.
    fn as_any(&self) -> &dyn Any;
    /// Moves out the items this function holds (captured values, bound
    /// arguments) so that deeply nested values can be dropped iteratively.
    /// Called only when the function item is about to be destroyed.
    fn detach_items(&mut self) -> Vec<Item> {
        Vec::new()
    }
}

/// Destroys items iteratively: nested arrays, maps and function items that
/// are exclusively owned hand their contents to a work list instead of
/// dropping them recursively, so arbitrarily deep values cannot overflow
/// the stack.
pub fn drop_items(items: Vec<Item>) {
    let mut pending = items;
    while let Some(item) = pending.pop() {
        match item {
            Item::Array(mut array) => {
                if let Some(members) = Arc::get_mut(&mut array.0) {
                    for mut member in members.drain(..) {
                        pending.extend(member.take_items());
                    }
                }
            }
            Item::Map(mut map) => pending.extend(map.take_items()),
            Item::Function(mut function) => {
                if let Some(f) = Arc::get_mut(&mut function) {
                    pending.extend(f.detach_items());
                }
            }
            Item::Atomic(_) | Item::Node(_) => {}
        }
    }
}

impl Drop for XdmArray {
    fn drop(&mut self) {
        if let Some(members) = Arc::get_mut(&mut self.0) {
            let mut items = Vec::new();
            for mut member in members.drain(..) {
                items.extend(member.take_items());
            }
            drop_items(items);
        }
    }
}

/// The exact mathematical value of a finite numeric value.
pub(crate) fn exact_numeric(v: &AtomicValue) -> Option<crate::Decimal> {
    match v {
        AtomicValue::Integer(i, _) => crate::Decimal::from_integer(i),
        AtomicValue::Decimal(d) => Some(d.clone()),
        AtomicValue::Float(f) => crate::Decimal::from_f64_exact(f64::from(*f)),
        AtomicValue::Double(d) => crate::Decimal::from_f64_exact(*d),
        _ => None,
    }
}

/// `op:same-key` (F&O 3.1 §17.1.1): the equality used for map keys. It is
/// transitive and context-free: numeric keys are the same if they are
/// mathematically equal (so `xs:double('1.1')` and `xs:decimal('1.1')`
/// differ), NaN equals NaN, strings compare by codepoint, and date/time
/// values with and without timezone are never the same key.
pub fn same_key(a: &AtomicValue, b: &AtomicValue) -> bool {
    let (a, b) = (a.plain(), b.plain());
    if let (AtomicValue::Integer(x, _), AtomicValue::Integer(y, _)) = (a, b) {
        return x == y;
    }
    if a.is_numeric() && b.is_numeric() {
        if a.is_nan() || b.is_nan() {
            return a.is_nan() && b.is_nan();
        }
        return match (exact_numeric(a), exact_numeric(b)) {
            (Some(x), Some(y)) => x == y,
            (None, None) => a.to_f64() == b.to_f64(),
            // An infinity.
            _ => false,
        };
    }
    if let (Some(x), Some(y)) = (a.as_str(), b.as_str()) {
        return x == y;
    }
    match (a, b) {
        (AtomicValue::DateTime(x, _), AtomicValue::DateTime(y, _)) => {
            x.timezone().is_some() == y.timezone().is_some() && matches!(compare(a, b, 0), Ok(Some(Ordering::Equal)))
        }
        _ => matches!(compare(a, b, 0), Ok(Some(Ordering::Equal))),
    }
}

/// An immutable array (XDM §2.8.3): a sequence of members, each a sequence.
#[derive(Clone, Default)]
pub struct XdmArray(Arc<Vec<Sequence>>);

impl XdmArray {
    /// An array of the given members.
    pub fn new(members: Vec<Sequence>) -> Self {
        Self(Arc::new(members))
    }

    /// The members.
    pub fn members(&self) -> &[Sequence] {
        &self.0
    }

    /// The number of members.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the array has no members.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The member at 1-based `position`.
    pub fn get(&self, position: usize) -> Option<&Sequence> {
        position.checked_sub(1).and_then(|i| self.0.get(i))
    }
}

impl fmt::Debug for XdmArray {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.0.iter()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atomic::{AtomicType, cast_from_str};

    #[test]
    fn same_key_semantics() {
        let i = AtomicValue::integer(1);
        let d = AtomicValue::Double(1.0);
        assert!(same_key(&i, &d));
        let tenth = AtomicValue::Double(0.1);
        assert!(!same_key(&tenth, &AtomicValue::Decimal(crate::Decimal::parse("0.1").unwrap())));
        assert!(same_key(&AtomicValue::Float(0.5), &AtomicValue::Decimal(crate::Decimal::parse("0.5").unwrap())));
        let nan = AtomicValue::Double(f64::NAN);
        assert!(same_key(&nan, &nan));
        assert!(same_key(&AtomicValue::string("a"), &AtomicValue::untyped("a")));
        assert!(!same_key(&AtomicValue::string("1"), &i));
        let with = cast_from_str("2000-01-01T00:00:00Z", AtomicType::DateTime).unwrap();
        let without = cast_from_str("2000-01-01T00:00:00", AtomicType::DateTime).unwrap();
        assert!(!same_key(&with, &without));
        let other_tz = cast_from_str("2000-01-01T01:00:00+01:00", AtomicType::DateTime).unwrap();
        assert!(same_key(&with, &other_tz));
    }
}
