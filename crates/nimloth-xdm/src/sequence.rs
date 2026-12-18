//! XDM sequences.

use std::fmt;
use std::sync::{Arc, Weak};

use crate::atomic::{AtomicValue, Decimal};
use crate::budget::WorkBudget;
use crate::error::{Error, Result};
use crate::item::Item;
use crate::node::Node;

/// An immutable, cheaply clonable sequence of items.
///
/// Sequences are flat: they never contain other sequences. Empty and
/// singleton sequences are stored without heap allocation of a buffer.
#[derive(Clone, Default)]
pub struct Sequence {
    repr: Repr,
}

#[derive(Clone, Default)]
enum Repr {
    #[default]
    Empty,
    One(Item),
    Many(Arc<[Item]>),
    /// The items of a longer sequence from `start` to `end`: at least half of them, so
    /// that no memory is kept for a few items.
    Part {
        items: Arc<[Item]>,
        start: u32,
        end: u32,
    },
}

/// Tells the items of one sequence of two or more from those of every other sequence, also
/// after the sequence is gone. It does not keep the items alive.
#[derive(Clone, Debug)]
pub struct SequenceIdentity(Weak<[Item]>);

impl PartialEq for SequenceIdentity {
    fn eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }
}

impl Eq for SequenceIdentity {}

impl Sequence {
    /// What tells this sequence from others that are not copies of it. Nothing for
    /// sequences with fewer than two items, which do not share their memory.
    pub fn identity(&self) -> Option<SequenceIdentity> {
        match &self.repr {
            Repr::Many(items) => Some(SequenceIdentity(Arc::downgrade(items))),
            _ => None,
        }
    }

    /// The empty sequence.
    pub fn empty() -> Self {
        Self { repr: Repr::Empty }
    }

    /// A singleton sequence.
    pub fn one(item: impl Into<Item>) -> Self {
        Self { repr: Repr::One(item.into()) }
    }

    /// A sequence from a vector of items.
    pub fn from_vec(mut items: Vec<Item>) -> Self {
        match items.len() {
            0 => Self::empty(),
            1 => match items.pop() {
                Some(item) => Self::one(item),
                None => Self::empty(),
            },
            _ => Self { repr: Repr::Many(Arc::from(items)) },
        }
    }

    /// The items as a slice.
    pub fn as_slice(&self) -> &[Item] {
        match &self.repr {
            Repr::Empty => &[],
            Repr::One(item) => std::slice::from_ref(item),
            Repr::Many(items) => items,
            Repr::Part { items, start, end } => items.get(*start as usize..*end as usize).unwrap_or_default(),
        }
    }

    /// Iterates over the items.
    pub fn iter(&self) -> std::slice::Iter<'_, Item> {
        self.as_slice().iter()
    }

    /// The number of items.
    pub fn len(&self) -> usize {
        self.as_slice().len()
    }

    /// Whether the sequence is empty.
    pub fn is_empty(&self) -> bool {
        matches!(self.repr, Repr::Empty)
    }

    /// The first item.
    pub fn first(&self) -> Option<&Item> {
        self.as_slice().first()
    }

    /// Moves the items out if this sequence owns them exclusively (used to
    /// tear down deeply nested values without recursion); shared storage
    /// is left alone because other owners keep it alive.
    pub fn take_items(&mut self) -> Vec<Item> {
        match std::mem::take(&mut self.repr) {
            Repr::Empty => Vec::new(),
            Repr::One(item) => vec![item],
            Repr::Many(mut items) | Repr::Part { mut items, .. } => match Arc::get_mut(&mut items) {
                Some(slots) => slots
                    .iter_mut()
                    .map(|slot| std::mem::replace(slot, Item::Atomic(AtomicValue::Boolean(false))))
                    .collect(),
                None => Vec::new(),
            },
        }
    }

    /// The items from index `start` up to `end` (not included), without those that do not
    /// exist. Long parts share the memory of the sequence, so that taking the first item
    /// off again and again, as recursive functions do, takes time in proportion to the
    /// length and not to its square.
    #[must_use]
    pub fn slice(&self, start: usize, end: usize) -> Self {
        let end = end.min(self.len());
        let start = start.min(end);
        if end - start == self.len() {
            return self.clone();
        }
        let (items, offset) = match &self.repr {
            Repr::Many(items) => (items, 0),
            Repr::Part { items, start, .. } => (items, *start as usize),
            _ => return Self::empty(),
        };
        if end - start >= 2 && end - start >= items.len() / 2 {
            if let (Ok(start), Ok(end)) = (u32::try_from(offset + start), u32::try_from(offset + end)) {
                return Self { repr: Repr::Part { items: Arc::clone(items), start, end } };
            }
        }
        Self::from_vec(self.as_slice().get(start..end).unwrap_or_default().to_vec())
    }

    /// Copies the items into a vector.
    pub fn to_vec(&self) -> Vec<Item> {
        self.as_slice().to_vec()
    }

    /// Atomizes every item (`fn:data`): arrays are flattened; function
    /// items and maps raise `FOTY0013`.
    pub fn atomize(&self) -> Result<Vec<AtomicValue>> {
        self.atomize_within(&WorkBudget::unlimited(), usize::MAX)
    }

    /// Like [`Sequence::atomize`], but takes its steps from `budget` and
    /// fails with `err:XPDY0130` for more than `max_length` values. (Nested
    /// arrays that share their members can stand for far more values than
    /// they need memory.)
    ///
    /// # Errors
    ///
    /// Those of [`Sequence::atomize`]; `err:XPDY0130` if the budget has no steps left,
    /// `nmlt:NMLT0008` if it was cancelled.
    pub fn atomize_within(&self, budget: &WorkBudget, max_length: usize) -> Result<Vec<AtomicValue>> {
        let mut out = Vec::with_capacity(self.len());
        for item in self.iter() {
            item.atomize_into(&mut out, budget, max_length)?;
        }
        Ok(out)
    }

    /// The effective boolean value (XPath 3.1 §2.4.3).
    pub fn effective_boolean_value(&self) -> Result<bool> {
        let items = self.as_slice();
        let first = match items.first() {
            None => return Ok(false),
            Some(Item::Node(_)) => return Ok(true),
            Some(Item::Atomic(a)) => a,
            Some(other) => {
                return Err(Error::new(
                    "FORG0006",
                    format!("effective boolean value is not defined for {}", other.describe()),
                ));
            }
        };
        if items.len() > 1 {
            return Err(Error::new(
                "FORG0006",
                "effective boolean value is not defined for a sequence of two or more items starting with an atomic value",
            ));
        }
        match first.plain() {
            AtomicValue::Boolean(b) => Ok(*b),
            AtomicValue::String(s, _) | AtomicValue::UntypedAtomic(s) | AtomicValue::AnyUri(s) => Ok(!s.is_empty()),
            AtomicValue::Integer(i, _) => Ok(!i.is_zero()),
            AtomicValue::Decimal(d) => Ok(!d.is_zero()),
            AtomicValue::Float(f) => Ok(!(*f == 0.0 || f.is_nan())),
            AtomicValue::Double(d) => Ok(!(*d == 0.0 || d.is_nan())),
            other => Err(Error::new(
                "FORG0006",
                format!("effective boolean value is not defined for xs:{}", other.atomic_type().local_name()),
            )),
        }
    }
}

impl<'a> IntoIterator for &'a Sequence {
    type Item = &'a Item;
    type IntoIter = std::slice::Iter<'a, Item>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl FromIterator<Item> for Sequence {
    fn from_iter<I: IntoIterator<Item = Item>>(iter: I) -> Self {
        Self::from_vec(iter.into_iter().collect())
    }
}

impl From<Vec<Item>> for Sequence {
    fn from(v: Vec<Item>) -> Self {
        Self::from_vec(v)
    }
}

impl From<Item> for Sequence {
    fn from(v: Item) -> Self {
        Self::one(v)
    }
}

impl From<AtomicValue> for Sequence {
    fn from(v: AtomicValue) -> Self {
        Self::one(v)
    }
}

impl From<crate::map::XdmMap> for Sequence {
    fn from(v: crate::map::XdmMap) -> Self {
        Self::one(Item::Map(v))
    }
}

impl From<crate::array::XdmArray> for Sequence {
    fn from(v: crate::array::XdmArray) -> Self {
        Self::one(Item::Array(v))
    }
}

impl From<Node> for Sequence {
    fn from(v: Node) -> Self {
        Self::one(v)
    }
}

macro_rules! sequence_from_atomic {
    ($($t:ty),*) => {$(
        impl From<$t> for Sequence {
            fn from(v: $t) -> Self { Self::one(AtomicValue::from(v)) }
        }
    )*};
}
sequence_from_atomic!(bool, i32, i64, usize, f64, &str, String, Decimal);

impl fmt::Debug for Sequence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn construction() {
        assert!(Sequence::from_vec(vec![]).is_empty());
        assert_eq!(Sequence::from(1).len(), 1);
        let s: Sequence = (1..=3).map(|i: i64| Item::from(AtomicValue::from(i))).collect();
        assert_eq!(s.len(), 3);
    }

    #[test]
    fn ebv() {
        assert!(!Sequence::empty().effective_boolean_value().unwrap());
        assert!(Sequence::from("x").effective_boolean_value().unwrap());
        assert!(!Sequence::from("").effective_boolean_value().unwrap());
        assert!(!Sequence::from(f64::NAN).effective_boolean_value().unwrap());
        let two: Sequence = vec![Item::from(AtomicValue::from(1)), Item::from(AtomicValue::from(2))].into();
        assert!(two.effective_boolean_value().unwrap_err().is("FORG0006"));
    }
}
