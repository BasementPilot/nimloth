//! XDM sequences.

use std::fmt;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

use crate::atomic::{AtomicValue, Decimal};
use crate::budget::{WorkBudget, atomic_cost};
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
    /// Two sequences, of which the items are only put together when they are needed.
    Joined(Arc<Joined>),
}

/// From how many items on sequences are joined without copying them.
const LONG: usize = 64;

/// How many items are put together at once where a joined sequence grows by a few.
const CHUNK: usize = 32;

/// One sequence after another. Programs build long sequences by adding to them again and again, as in
/// `fold-left($all, (), function($done, $x) { $done, f($x) })`, and only look at the last one.
struct Joined {
    len: usize,
    /// Taken when the items are put together.
    parts: Mutex<Option<(Sequence, Sequence)>>,
    items: OnceLock<Arc<[Item]>>,
    /// The first and the last item, so that a look at them does not put the items together.
    ends: (Item, Item),
    /// The last two tests that all items passed, see [`Sequence::all_pass`], or 0.
    passed: [AtomicU32; 2],
}

impl Joined {
    fn parts(&self) -> MutexGuard<'_, Option<(Sequence, Sequence)>> {
        self.parts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The items in one place. Parts can have parts themselves, to any depth.
    fn items(&self) -> &Arc<[Item]> {
        self.items.get_or_init(|| {
            let mut out = Vec::with_capacity(self.len);
            let mut pending = Vec::new();
            let parts = self.parts().take();
            if let Some((first, second)) = parts {
                pending.extend([second, first]);
            }
            while let Some(part) = pending.pop() {
                if let Repr::Joined(joined) = &part.repr {
                    if joined.items.get().is_none() {
                        let parts = joined.parts().clone();
                        // Without any, another thread is putting them together.
                        if let Some((first, second)) = parts {
                            pending.extend([second, first]);
                            continue;
                        }
                    }
                }
                out.extend_from_slice(part.as_slice());
            }
            Arc::from(out)
        })
    }
}

impl Drop for Joined {
    fn drop(&mut self) {
        let parts = self.parts.get_mut().unwrap_or_else(PoisonError::into_inner).take();
        let Some((first, second)) = parts else { return };
        if !matches!((&first.repr, &second.repr), (Repr::Joined(_), _) | (_, Repr::Joined(_))) {
            return;
        }
        // One after the other, as they can be nested deeply.
        let mut pending = vec![first, second];
        while let Some(mut part) = pending.pop() {
            if let Repr::Joined(joined) = &mut part.repr {
                if let Some(joined) = Arc::get_mut(joined) {
                    let parts = joined.parts.get_mut().unwrap_or_else(PoisonError::into_inner).take();
                    pending.extend(parts.into_iter().flat_map(|(first, second)| [first, second]));
                }
            }
        }
    }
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
            Repr::Joined(joined) => Some(SequenceIdentity(Arc::downgrade(joined.items()))),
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

    /// The same sequence. If it is a single node, that has a counter of its own for handles, see
    /// [`Document::detached`](crate::Document::detached). Longer sequences stay as they are, as they would
    /// have to be copied.
    #[must_use]
    pub fn detached(self) -> Self {
        match self.into_one() {
            Ok(item) => Self::one(item.detached()),
            Err(sequence) => sequence,
        }
    }

    /// The item of a sequence that has one, or else the sequence.
    pub fn into_one(self) -> std::result::Result<Item, Self> {
        match self.repr {
            Repr::One(item) => Ok(item),
            repr => Err(Self { repr }),
        }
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
            Repr::Joined(joined) => joined.items(),
        }
    }

    /// Iterates over the items.
    pub fn iter(&self) -> std::slice::Iter<'_, Item> {
        self.as_slice().iter()
    }

    /// The number of items.
    pub fn len(&self) -> usize {
        match &self.repr {
            Repr::Joined(joined) => joined.len,
            _ => self.as_slice().len(),
        }
    }

    /// The items of this sequence and then those of `other`. Long sequences are not copied before the
    /// items are needed, so that adding to one again and again takes time in proportion to the
    /// length of the last one and not to its square.
    #[must_use]
    pub fn followed_by(self, other: Sequence) -> Sequence {
        let len = self.len().saturating_add(other.len());
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        if len < LONG {
            return self.iter().chain(other.iter()).cloned().collect();
        }
        let (Some(first), Some(last)) = (self.first(), other.last()) else { return Self::empty() };
        let ends = (first.clone(), last.clone());
        let parts = Mutex::new(Some(Self::gathered(self, other)));
        let joined = Joined { len, parts, items: OnceLock::new(), ends, passed: Default::default() };
        Self { repr: Repr::Joined(Arc::new(joined)) }
    }

    /// Parts with the same items, where a few next to each other are in one of them.
    fn gathered(first: Sequence, second: Sequence) -> (Sequence, Sequence) {
        let together = |a: &Sequence, b: &Sequence| -> Option<Sequence> {
            (a.len() + b.len() <= CHUNK).then(|| a.iter().chain(b.iter()).cloned().collect())
        };
        let parts = |s: &Sequence| match &s.repr {
            Repr::Joined(joined) if joined.items.get().is_none() => joined.parts().clone(),
            _ => None,
        };
        if second.len() < CHUNK {
            if let Some((start, end)) = parts(&first) {
                if let Some(end) = together(&end, &second) {
                    return (start, end);
                }
            }
        }
        if first.len() < CHUNK {
            if let Some((start, end)) = parts(&second) {
                if let Some(start) = together(&first, &start) {
                    return (start, end);
                }
            }
        }
        (first, second)
    }

    /// Whether all items pass a test. Other than with [`iter`](Self::iter), the items of long sequences that
    /// were joined are not put together. They remember `number`, which stands for the test, so that one that
    /// grows again and again is not looked at from its start each time; it is 0 for tests without a number.
    pub fn all_pass(&self, number: u32, test: &mut dyn FnMut(&Item) -> bool) -> bool {
        let Repr::Joined(whole) = &self.repr else { return self.iter().all(test) };
        let has_passed = |joined: &Joined| {
            number != 0 && joined.passed.iter().any(|passed| passed.load(Ordering::Relaxed) == number)
        };
        if has_passed(whole) {
            return true;
        }
        let mut pending = vec![self.clone()];
        while let Some(part) = pending.pop() {
            if let Repr::Joined(joined) = &part.repr {
                if has_passed(joined) {
                    continue;
                }
                let parts = if joined.items.get().is_none() { joined.parts().clone() } else { None };
                if let Some((first, second)) = parts {
                    pending.extend([second, first]);
                    continue;
                }
            }
            if !part.iter().all(&mut *test) {
                return false;
            }
        }
        // Functions that call each other can have different types.
        let [last, before] = &whole.passed;
        before.store(last.swap(number, Ordering::Relaxed), Ordering::Relaxed);
        true
    }

    /// Whether the sequence is empty.
    pub fn is_empty(&self) -> bool {
        matches!(self.repr, Repr::Empty)
    }

    /// The first item.
    pub fn first(&self) -> Option<&Item> {
        match &self.repr {
            Repr::Joined(joined) => Some(&joined.ends.0),
            _ => self.as_slice().first(),
        }
    }

    /// The last item.
    pub fn last(&self) -> Option<&Item> {
        match &self.repr {
            Repr::Joined(joined) => Some(&joined.ends.1),
            _ => self.as_slice().last(),
        }
    }

    /// Moves the items out if this sequence owns them exclusively (used to
    /// tear down deeply nested values without recursion); shared storage
    /// is left alone because other owners keep it alive.
    pub fn take_items(&mut self) -> Vec<Item> {
        match std::mem::take(&mut self.repr) {
            Repr::Joined(joined) => Self::take_joined(joined),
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

    fn take_joined(joined: Arc<Joined>) -> Vec<Item> {
        let mut out = Vec::new();
        let mut pending = vec![Self { repr: Repr::Joined(joined) }];
        while let Some(mut part) = pending.pop() {
            let Repr::Joined(joined) = &mut part.repr else {
                out.append(&mut part.take_items());
                continue;
            };
            let Some(joined) = Arc::get_mut(joined) else { continue };
            let parts = joined.parts.get_mut().unwrap_or_else(PoisonError::into_inner).take();
            pending.extend(parts.into_iter().flat_map(|(first, second)| [first, second]));
            pending.extend(joined.items.take().map(|items| Self { repr: Repr::Many(items) }));
        }
        out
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
            Repr::Joined(joined) if end == 1 && start == 0 => return Self::one(joined.ends.0.clone()),
            Repr::Joined(joined) if start + 1 == joined.len && start < end => {
                return Self::one(joined.ends.1.clone());
            }
            Repr::Joined(joined) => (joined.items(), 0),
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

    /// The same, which needs no memory for the value of a single item.
    ///
    /// # Errors
    ///
    /// Those of [`Sequence::atomize_within`].
    pub fn atoms_within(&self, budget: &WorkBudget, max_length: usize) -> Result<Atoms> {
        let value = match self.as_slice() {
            [] => return Ok(Atoms::None),
            [Item::Atomic(a)] if max_length > 0 => a.clone(),
            [Item::Node(n)] if max_length > 0 && !n.document().is_typed() => n.untyped_value_within(budget)?,
            _ => return self.atomize_within(budget, max_length).map(Atoms::Many),
        };
        budget.spend(1 + atomic_cost(&value))?;
        Ok(Atoms::One(value))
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

/// The values of an atomized sequence.
#[derive(Clone, Debug, Default)]
pub enum Atoms {
    /// No value.
    #[default]
    None,
    /// The only value.
    One(AtomicValue),
    /// The values of other sequences.
    Many(Vec<AtomicValue>),
}

impl Atoms {
    /// The last value.
    pub fn pop(&mut self) -> Option<AtomicValue> {
        match self {
            Atoms::Many(values) => values.pop(),
            _ => match std::mem::take(self) {
                Atoms::One(value) => Some(value),
                _ => None,
            },
        }
    }

    /// The sequence of the values after `change`.
    ///
    /// # Errors
    ///
    /// The first one of `change`.
    pub fn convert(self, mut change: impl FnMut(AtomicValue) -> Result<AtomicValue>) -> Result<Sequence> {
        match self {
            Atoms::None => Ok(Sequence::empty()),
            Atoms::One(value) => change(value).map(Sequence::one),
            Atoms::Many(values) => {
                let items: Result<Vec<Item>> = values.into_iter().map(|v| change(v).map(Item::Atomic)).collect();
                items.map(Sequence::from_vec)
            }
        }
    }
}

impl std::ops::Deref for Atoms {
    type Target = [AtomicValue];
    fn deref(&self) -> &[AtomicValue] {
        match self {
            Atoms::None => &[],
            Atoms::One(value) => std::slice::from_ref(value),
            Atoms::Many(values) => values,
        }
    }
}

impl<'a> IntoIterator for &'a Atoms {
    type Item = &'a AtomicValue;
    type IntoIter = std::slice::Iter<'a, AtomicValue>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl IntoIterator for Atoms {
    type Item = AtomicValue;
    type IntoIter = std::iter::Chain<std::option::IntoIter<AtomicValue>, std::vec::IntoIter<AtomicValue>>;
    fn into_iter(self) -> Self::IntoIter {
        let (one, many) = match self {
            Atoms::None => (None, Vec::new()),
            Atoms::One(value) => (Some(value), Vec::new()),
            Atoms::Many(values) => (None, values),
        };
        one.into_iter().chain(many)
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
        // Most sequences have at most one item, which needs no memory of its own.
        let mut iter = iter.into_iter();
        let Some(first) = iter.next() else { return Self::empty() };
        let Some(second) = iter.next() else { return Self::one(first) };
        let mut items = Vec::with_capacity(2 + iter.size_hint().0);
        items.push(first);
        items.push(second);
        items.extend(iter);
        Self::from_vec(items)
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
    fn joined() {
        let one = |i: usize| Sequence::from(i);
        let values = |s: &Sequence| s.iter().map(|i| i.string_value().unwrap()).collect::<Vec<_>>();
        let expected: Vec<String> = (0..1000).map(|i| i.to_string()).collect();
        let grown = (0..1000).fold(Sequence::empty(), |s, i| s.followed_by(one(i)));
        assert_eq!(grown.len(), 1000);
        let copy = grown.clone();
        assert_eq!(values(&grown.slice(0, usize::MAX)), expected);
        assert_eq!(values(&copy), expected);
        assert!(grown.identity() == copy.identity() && grown.identity().is_some());
        assert_eq!(values(&grown.slice(990, 2000)), expected[990..]);
        let in_front = (0..1000).rev().fold(Sequence::empty(), |s, i| one(i).followed_by(s));
        assert_eq!(values(&in_front), expected);
        // Earlier ones stay as they are, also if they were looked at.
        let mut all = vec![Sequence::empty()];
        for i in 0..300 {
            let last = all.last().unwrap().clone();
            if i % 7 == 0 {
                assert_eq!(last.iter().count(), i);
            }
            all.push(last.followed_by(one(i)));
        }
        for (i, s) in all.iter().enumerate() {
            assert_eq!(values(s), expected[..i]);
        }
        let twice = grown.clone().followed_by(in_front.clone());
        assert_eq!(values(&twice), [&expected[..], &expected[..]].concat());
        assert_eq!(grown.clone().followed_by(Sequence::empty()).len(), 1000);
    }

    #[test]
    fn joined_to_any_depth() {
        let long: Sequence = (0..100).map(|i: i64| Item::from(AtomicValue::from(i))).collect();
        let nested = || (0..200_000).fold(Sequence::empty(), |s, _| s.followed_by(long.slice(0, 40)));
        drop(nested());
        let mut taken = nested();
        assert_eq!(taken.take_items().len(), 200_000 * 40);
        assert_eq!(nested().iter().count(), 200_000 * 40);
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
