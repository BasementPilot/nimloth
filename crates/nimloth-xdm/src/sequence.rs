//! XDM sequences.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

use crate::atomic::{AtomicValue, Decimal};
use crate::budget::{WorkBudget, atomic_cost};
use crate::error::{Error, Result};
use crate::item::Item;
use crate::node::Node;
use crate::types::{ItemType, KindTest};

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
    /// A long sequence, or two of which the items are only put together when they are needed.
    Joined(Arc<Joined>),
    /// The items of one of those from `start` to `end`, again at least half of them.
    Range {
        whole: Arc<Joined>,
        start: u32,
        end: u32,
    },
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
    /// The last two tests that items passed, see [`Sequence::all_pass`].
    passed: Mutex<[Passed; 2]>,
}

/// A test, and the items that passed it.
#[derive(Default)]
struct Passed {
    /// Or 0.
    number: u32,
    /// The test if it is one for a name.
    named: Option<Box<KindTest>>,
    start: u32,
    end: u32,
}

/// What tells a test from others.
#[derive(Clone, Copy)]
enum TestId<'t> {
    /// 0 is for all that have nothing.
    Number(u32),
    Named(&'t KindTest),
}

impl TestId<'_> {
    fn is_of(self, passed: &Passed) -> bool {
        match self {
            TestId::Number(number) => number != 0 && passed.number == number,
            TestId::Named(test) => passed.named.as_deref() == Some(test),
        }
    }
}

impl Joined {
    /// A long sequence whose items are in one place.
    fn of(items: Arc<[Item]>) -> Option<Arc<Self>> {
        let ends = (items.first()?.clone(), items.last()?.clone());
        let len = items.len();
        Some(Arc::new(Self {
            len,
            parts: Mutex::default(),
            items: OnceLock::from(items),
            ends,
            passed: Mutex::default(),
        }))
    }

    fn passed(&self) -> MutexGuard<'_, [Passed; 2]> {
        self.passed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn has_passed(&self, id: TestId<'_>, (start, end): (u32, u32)) -> bool {
        self.passed().iter().any(|passed| passed.start <= start && end <= passed.end && id.is_of(passed))
    }

    fn has_now_passed(&self, id: TestId<'_>, (start, end): (u32, u32)) {
        let (number, named) = match id {
            TestId::Number(0) => return,
            TestId::Number(number) => (number, None),
            TestId::Named(test) => (0, Some(Box::new(test.clone()))),
        };
        // Functions that call each other can have different types.
        let mut passed = self.passed();
        let [last, before] = &mut *passed;
        if !id.is_of(last) {
            std::mem::swap(last, before);
        }
        *last = Passed { number, named, start, end };
    }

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

impl SequenceIdentity {
    /// How many items the sequence has, or 0 if it is gone.
    pub fn len(&self) -> usize {
        self.0.upgrade().map_or(0, |items| items.len())
    }

    /// Whether the sequence is gone.
    pub fn is_empty(&self) -> bool {
        self.0.strong_count() == 0
    }
}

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
            _ => {
                let items: Arc<[Item]> = Arc::from(items);
                let long = if items.len() < LONG { None } else { Joined::of(Arc::clone(&items)) };
                Self { repr: long.map_or(Repr::Many(items), Repr::Joined) }
            }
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
            Repr::Range { whole, start, end } => whole.items().get(*start as usize..*end as usize).unwrap_or_default(),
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
        let joined = Joined { len, parts, items: OnceLock::new(), ends, passed: Mutex::default() };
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
    /// grows or gets shorter again and again is not looked at from its start each time; it is 0 for tests without
    /// a number.
    pub fn all_pass(&self, number: u32, test: &mut dyn FnMut(&Item) -> bool) -> bool {
        self.all_known(TestId::Number(number), test)
    }

    /// Whether all items are instances of a type. Tests such as `element(a)` have no number, but are remembered as well.
    pub(crate) fn all_match(&self, ty: &ItemType) -> bool {
        let id = match ty {
            ItemType::Kind(test @ (KindTest::Element(name) | KindTest::Attribute(name)))
                if name.name.is_some() && name.type_name.is_none() && name.ty.is_none() =>
            {
                TestId::Named(test)
            }
            _ => TestId::Number(ty.number()),
        };
        self.all_known(id, &mut |item| ty.matches(item))
    }

    fn all_known(&self, id: TestId<'_>, test: &mut dyn FnMut(&Item) -> bool) -> bool {
        const ALL: (u32, u32) = (0, u32::MAX);
        let (whole, range) = match &self.repr {
            Repr::Joined(whole) => (whole, ALL),
            Repr::Range { whole, start, end } => (whole, (*start, *end)),
            _ => return self.iter().all(test),
        };
        if whole.has_passed(id, range) {
            return true;
        }
        let mut pending = vec![self.clone()];
        while let Some(part) = pending.pop() {
            let is_known = match &part.repr {
                Repr::Joined(joined) => joined.has_passed(id, ALL),
                Repr::Range { whole, start, end } => whole.has_passed(id, (*start, *end)),
                _ => false,
            };
            if is_known {
                continue;
            }
            if let Repr::Joined(joined) = &part.repr {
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
        whole.has_now_passed(id, range);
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
            Repr::Joined(joined) | Repr::Range { whole: joined, .. } => Self::take_joined(joined),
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
        let (length, offset) = match &self.repr {
            Repr::Many(items) => (items.len(), 0),
            Repr::Part { items, start, .. } => (items.len(), *start as usize),
            Repr::Joined(joined) if end == 1 && start == 0 => return Self::one(joined.ends.0.clone()),
            Repr::Joined(joined) if start + 1 == joined.len && start < end => {
                return Self::one(joined.ends.1.clone());
            }
            // What is a part of a part, and so on, would be put together in too many steps.
            Repr::Joined(joined) => (joined.items().len(), 0),
            Repr::Range { whole, start, .. } => (whole.len, *start as usize),
            _ => return Self::empty(),
        };
        if end - start >= 2 && end - start >= length / 2 {
            if let (Ok(start), Ok(end)) = (u32::try_from(offset + start), u32::try_from(offset + end)) {
                match &self.repr {
                    Repr::Many(items) | Repr::Part { items, .. } => {
                        return Self { repr: Repr::Part { items: Arc::clone(items), start, end } };
                    }
                    Repr::Joined(whole) | Repr::Range { whole, .. } => {
                        return Self { repr: Repr::Range { whole: Arc::clone(whole), start, end } };
                    }
                    _ => {}
                }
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
        let gone = grown.slice(1, 5).identity().unwrap();
        assert!(gone.is_empty() && !grown.identity().unwrap().is_empty());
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
    fn remembered_tests() {
        let long: Sequence = (0..1000).map(|i: i64| Item::from(AtomicValue::from(i))).collect();
        let count = std::cell::Cell::new(0);
        let passes = |s: &Sequence, number: u32, least: usize| {
            count.set(0);
            let result = s.all_pass(number, &mut |item| {
                count.set(count.get() + 1);
                item.string_value().unwrap().parse::<usize>().unwrap() >= least
            });
            (result, count.get())
        };
        // Parts of what has passed, the tests of two functions, and those without a number.
        assert_eq!(passes(&long.slice(1, 1000), 7, 1), (true, 999));
        assert_eq!(passes(&long.slice(1, 1000), 7, 1), (true, 0));
        assert_eq!(passes(&long.slice(5, 900), 7, 1), (true, 0));
        assert_eq!(passes(&long.slice(2, 1000).slice(1, 700), 7, 1), (true, 0));
        assert_eq!(passes(&long, 7, 1), (false, 1));
        assert_eq!(passes(&long.slice(1, 1000), 8, 0), (true, 999));
        assert_eq!(passes(&long, 8, 0), (true, 1000));
        assert_eq!(passes(&long.slice(100, 1000), 7, 1), (true, 0));
        assert_eq!(passes(&long, 9, 0), (true, 1000));
        assert_eq!(passes(&long.slice(100, 1000), 7, 1), (true, 900));
        assert_eq!(passes(&long, 0, 0), (true, 1000));
        assert_eq!(passes(&long, 0, 0), (true, 1000));
        // What comes after a part.
        let part = long.slice(10, 1000);
        assert_eq!(passes(&part, 5, 0), (true, 990));
        let more = part.clone().followed_by(Sequence::from(3));
        assert_eq!(passes(&more, 5, 0), (true, 1));
        assert_eq!(passes(&more, 5, 3), (true, 0));
        assert_eq!(passes(&more, 6, 4), (false, 991));
        assert_eq!(more.slice(1, usize::MAX).iter().map(|i| i.string_value().unwrap()).next_back().unwrap(), "3");
        // Few items.
        let few = long.slice(0, 3);
        assert_eq!((passes(&few, 5, 0), passes(&few, 5, 0)), ((true, 3), (true, 3)));
    }

    /// Tests for names are told apart by kind and name.
    #[test]
    fn remembered_names() {
        use crate::types::NodeNameTest;
        let mut builder = crate::DocumentBuilder::new();
        builder.start_element(crate::QName::local("r"), &[]).unwrap();
        for _ in 0..200 {
            builder.start_element(crate::QName::local("a"), &[]).unwrap();
            builder.end_element().unwrap();
        }
        builder.end_element().unwrap();
        let document = builder.finish().unwrap();
        let nodes: Sequence =
            document.root().children().flat_map(|r| r.children().collect::<Vec<_>>()).map(Item::Node).collect();
        assert_eq!(nodes.len(), 200);
        let name = |name: &str| NodeNameTest {
            name: Some(crate::QName::local(name)),
            type_name: None,
            nillable: false,
            ty: None,
        };
        let types = [
            (KindTest::Element(name("a")), true),
            (KindTest::Element(name("b")), false),
            (KindTest::Attribute(name("a")), false),
            (KindTest::Element(NodeNameTest { name: None, ..name("a") }), true),
            (KindTest::Text, false),
        ];
        for _ in 0..3 {
            for (test, expected) in &types {
                assert_eq!(nodes.slice(1, 200).all_match(&ItemType::Kind(test.clone())), *expected, "{test:?}");
                assert_eq!(nodes.all_match(&ItemType::Kind(test.clone())), *expected, "{test:?}");
            }
        }
    }

    /// A queue: the first item is taken off, and another one is added.
    #[test]
    fn first_in_first_out() {
        let mut queue: Sequence = (0..100).map(|i: i64| Item::from(AtomicValue::from(i))).collect();
        for i in 100..200_000_usize {
            queue = queue.slice(1, usize::MAX).followed_by(Sequence::from(i));
        }
        let values: Vec<String> = queue.iter().map(|i| i.string_value().unwrap()).collect();
        assert_eq!((values.len(), values[0].as_str(), values[99].as_str()), (100, "199900", "199999"));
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
