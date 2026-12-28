//! Arrays (XDM 3.1 §2.8.3).
//!
//! Long arrays consist of chunks that versions share, so that programs can build an
//! array member by member (ADR 0028).

use std::fmt;
use std::sync::{Arc, Weak};

use crate::function::drop_items;
use crate::item::Item;
use crate::sequence::Sequence;

/// The members in each chunk but the last.
const CHUNK: usize = 128;

/// An immutable array: a sequence of members, each a sequence.
#[derive(Clone)]
pub struct XdmArray(Repr);

#[derive(Clone)]
enum Repr {
    /// At most [`CHUNK`] members.
    Short(Arc<Vec<Sequence>>),
    Long(Arc<Long>),
}

/// The members from index `start` on, as many as `len`, of those in the chunks.
#[derive(Clone)]
pub(crate) struct Long {
    chunks: Arc<Vec<Arc<Vec<Sequence>>>>,
    start: usize,
    len: usize,
}

/// See [`ItemIdentity`](crate::ItemIdentity).
#[derive(Clone, Debug)]
pub(crate) enum ArrayIdentity {
    Short(Weak<Vec<Sequence>>),
    Long(Weak<Long>),
}

impl ArrayIdentity {
    pub fn is_gone(&self) -> bool {
        match self {
            ArrayIdentity::Short(members) => members.strong_count() == 0,
            ArrayIdentity::Long(long) => long.strong_count() == 0,
        }
    }
}

impl PartialEq for ArrayIdentity {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (ArrayIdentity::Short(a), ArrayIdentity::Short(b)) => a.ptr_eq(b),
            (ArrayIdentity::Long(a), ArrayIdentity::Long(b)) => a.ptr_eq(b),
            _ => false,
        }
    }
}

impl Default for XdmArray {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

impl XdmArray {
    /// An array of the given members.
    pub fn new(members: Vec<Sequence>) -> Self {
        let len = members.len();
        if len <= CHUNK {
            return Self(Repr::Short(Arc::new(members)));
        }
        let mut chunks = Vec::with_capacity(len.div_ceil(CHUNK));
        let mut members = members.into_iter();
        loop {
            let chunk: Vec<Sequence> = members.by_ref().take(CHUNK).collect();
            if chunk.is_empty() {
                break;
            }
            chunks.push(Arc::new(chunk));
        }
        Self(Repr::Long(Arc::new(Long { chunks: Arc::new(chunks), start: 0, len })))
    }

    pub(crate) fn identity(&self) -> ArrayIdentity {
        match &self.0 {
            Repr::Short(members) => ArrayIdentity::Short(Arc::downgrade(members)),
            Repr::Long(long) => ArrayIdentity::Long(Arc::downgrade(long)),
        }
    }

    /// The members.
    pub fn members(&self) -> Members<'_> {
        Members { array: self, start: 0, end: self.len() }
    }

    /// The number of members.
    pub fn len(&self) -> usize {
        match &self.0 {
            Repr::Short(members) => members.len(),
            Repr::Long(long) => long.len,
        }
    }

    /// Whether the array has no members.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The member at 1-based `position`.
    pub fn get(&self, position: usize) -> Option<&Sequence> {
        let index = position.checked_sub(1)?;
        match &self.0 {
            Repr::Short(members) => members.get(index),
            Repr::Long(long) if index < long.len => {
                let place = long.start + index;
                long.chunks.get(place / CHUNK)?.get(place % CHUNK)
            }
            Repr::Long(_) => None,
        }
    }

    /// The array with another member at the end.
    #[must_use]
    pub fn append(&self, member: Sequence) -> Self {
        let Repr::Long(long) = &self.0 else {
            let mut members = self.members().to_vec();
            members.push(member);
            return Self::new(members);
        };
        let end = long.start + long.len;
        let mut chunks: Vec<_> = long.chunks.iter().take(end.div_ceil(CHUNK)).cloned().collect();
        match chunks.last_mut() {
            Some(last) if end % CHUNK != 0 => {
                let mut members = Vec::with_capacity(end % CHUNK + 1);
                members.extend(last.iter().take(end % CHUNK).cloned());
                members.push(member);
                *last = Arc::new(members);
            }
            _ => chunks.push(Arc::new(vec![member])),
        }
        Self(Repr::Long(Arc::new(Long { chunks: Arc::new(chunks), start: long.start, len: long.len + 1 })))
    }

    /// The array with another member at 1-based `position`, if there is one.
    #[must_use]
    pub fn put(&self, position: usize, member: Sequence) -> Option<Self> {
        let index = position.checked_sub(1).filter(|i| *i < self.len())?;
        let replace = |members: &Arc<Vec<Sequence>>, place: usize| {
            let mut members = Vec::clone(members);
            *members.get_mut(place)? = member;
            Some(Arc::new(members))
        };
        Some(Self(match &self.0 {
            Repr::Short(members) => Repr::Short(replace(members, index)?),
            Repr::Long(long) => {
                let place = long.start + index;
                let mut chunks = Vec::clone(&long.chunks);
                let chunk = chunks.get_mut(place / CHUNK)?;
                *chunk = replace(chunk, place % CHUNK)?;
                Repr::Long(Arc::new(Long { chunks: Arc::new(chunks), ..Long::clone(long) }))
            }
        }))
    }

    /// `len` members from index `start` on, or those of them that exist.
    #[must_use]
    pub fn slice(&self, start: usize, len: usize) -> Self {
        let start = start.min(self.len());
        let len = len.min(self.len() - start);
        if let Repr::Long(long) = &self.0 {
            // No memory is kept for a few members.
            if len > CHUNK && len >= long.chunks.len() * CHUNK / 2 {
                return Self(Repr::Long(Arc::new(Long {
                    chunks: Arc::clone(&long.chunks),
                    start: long.start + start,
                    len,
                })));
            }
        }
        Self::new(self.members().iter().skip(start).take(len).cloned().collect())
    }

    /// Moves the items out if this array owns them exclusively.
    pub(crate) fn take_items(&mut self) -> Vec<Item> {
        let mut items = Vec::new();
        let mut take = |members: &mut Arc<Vec<Sequence>>| {
            if let Some(members) = Arc::get_mut(members) {
                for mut member in members.drain(..) {
                    items.extend(member.take_items());
                }
            }
        };
        match &mut self.0 {
            Repr::Short(members) => take(members),
            Repr::Long(long) => {
                if let Some(chunks) = Arc::get_mut(long).and_then(|long| Arc::get_mut(&mut long.chunks)) {
                    chunks.iter_mut().for_each(take);
                }
            }
        }
        items
    }
}

impl Drop for XdmArray {
    fn drop(&mut self) {
        drop_items(self.take_items());
    }
}

impl fmt::Debug for XdmArray {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.members()).finish()
    }
}

/// The members of an array in order, as a view and as an iterator.
#[derive(Clone, Copy, Debug)]
pub struct Members<'a> {
    array: &'a XdmArray,
    start: usize,
    end: usize,
}

/// Iterates over the members of an array.
#[derive(Clone, Debug)]
pub struct MembersIter<'a>(Members<'a>);

impl<'a> Members<'a> {
    /// Iterates over the members.
    pub fn iter(&self) -> MembersIter<'a> {
        MembersIter(*self)
    }

    /// Copies the members into a vector.
    pub fn to_vec(&self) -> Vec<Sequence> {
        self.iter().cloned().collect()
    }
}

impl<'a> IntoIterator for Members<'a> {
    type Item = &'a Sequence;
    type IntoIter = MembersIter<'a>;

    fn into_iter(self) -> MembersIter<'a> {
        MembersIter(self)
    }
}

impl<'a> Iterator for MembersIter<'a> {
    type Item = &'a Sequence;

    fn next(&mut self) -> Option<&'a Sequence> {
        self.nth(0)
    }

    fn nth(&mut self, n: usize) -> Option<&'a Sequence> {
        let Members { array, start, end } = &mut self.0;
        *start = start.saturating_add(n).min(*end);
        if start == end {
            return None;
        }
        *start += 1;
        array.get(*start)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.0.end - self.0.start;
        (len, Some(len))
    }
}

impl DoubleEndedIterator for MembersIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        let Members { array, start, end } = &mut self.0;
        if start == end {
            return None;
        }
        *end -= 1;
        array.get(*end + 1)
    }
}

impl ExactSizeIterator for MembersIter<'_> {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atomic::AtomicValue;

    fn one(n: usize) -> Sequence {
        Sequence::from(AtomicValue::from(n))
    }

    fn numbers(array: &XdmArray) -> Vec<usize> {
        let forward: Vec<usize> = array
            .members()
            .iter()
            .map(|m| m.first().unwrap().as_atomic().unwrap().to_f64().unwrap() as usize)
            .collect();
        let back: Vec<Sequence> = array.members().iter().rev().cloned().collect();
        assert_eq!(back.len(), forward.len());
        assert_eq!(forward.len(), array.len());
        forward
    }

    #[test]
    fn versions_are_independent() {
        for size in [0, 1, CHUNK - 1, CHUNK, CHUNK + 1, 3 * CHUNK, 5 * CHUNK + 7] {
            let built = (0..size).fold(XdmArray::default(), |a, i| a.append(one(i)));
            let whole = XdmArray::new((0..size).map(one).collect());
            let expected: Vec<usize> = (0..size).collect();
            assert_eq!(numbers(&built), expected);
            assert_eq!(numbers(&whole), expected);
            assert!(whole.get(0).is_none() && whole.get(size + 1).is_none());
            for start in [0, 1, size / 3, size] {
                for len in [0, size / 2, size.saturating_sub(start + 1), size] {
                    let part = whole.slice(start, len);
                    let expected: Vec<usize> = (start..size.min(start + len)).collect();
                    assert_eq!(numbers(&part), expected);
                    let more = part.append(one(7)).append(one(8));
                    assert_eq!(numbers(&more), [expected.clone(), vec![7, 8]].concat());
                    if !expected.is_empty() {
                        let changed = part.put(expected.len(), one(99)).unwrap();
                        assert_eq!(numbers(&changed).last(), Some(&99));
                        assert_eq!(numbers(&changed.slice(1, size)).len(), expected.len() - 1);
                    }
                    assert!(part.put(0, one(1)).is_none() && part.put(expected.len() + 1, one(1)).is_none());
                    assert_eq!(numbers(&part), expected);
                }
            }
            assert_eq!(numbers(&whole), expected);
        }
    }
}
