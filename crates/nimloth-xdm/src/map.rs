//! Maps (XDM 3.1 §2.8.2).
//!
//! `map:put` and `map:remove` give new maps and leave the old ones as they
//! are, so a map must share what it has in common with others. Small maps are
//! lists. Larger ones are two persistent trees (ADR 0024): one with the entries
//! in the order in which they came, and a hash trie that finds their places.
//! A change copies one path in each of them.

use std::collections::hash_map::DefaultHasher;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Weak};

use crate::atomic::{AtomicType, AtomicValue};
use crate::function::{drop_items, exact_numeric, same_key};
use crate::item::Item;
use crate::sequence::Sequence;

/// Bits of a place or hash that a level of a tree takes.
const BITS: u32 = 5;
const WIDTH: usize = 1 << BITS;

/// Maps with more entries are trees.
const SMALL: usize = 8;

type Entry = (AtomicValue, Sequence);

/// The hash of a key: the same for keys that are equal under `op:same-key`.
/// The hash function is the same in all runs, which is no danger: its 64 bits
/// leave no room for many keys that collide.
fn key_hash(key: &AtomicValue) -> u64 {
    let mut state = DefaultHasher::new();
    if let Some(double) = key.to_f64() {
        let double = match double {
            d if d.is_nan() => f64::NAN,
            0.0 => 0.0,
            d => d,
        };
        double.to_bits().hash(&mut state);
        // Other values that are not exactly a double could share the nearest
        // one. Small integers are exact.
        let is_exact = match key.plain() {
            AtomicValue::Double(_) | AtomicValue::Float(_) => true,
            AtomicValue::Integer(i, _) => i.to_i64().is_some_and(|i| i.unsigned_abs() <= 1 << 53),
            _ => false,
        };
        if !is_exact {
            let exact = exact_numeric(key);
            if exact != crate::Decimal::from_f64_exact(double) {
                exact.hash(&mut state);
            }
        }
        return state.finish();
    }
    match key.plain() {
        AtomicValue::String(s, _) | AtomicValue::UntypedAtomic(s) | AtomicValue::AnyUri(s) => s.hash(&mut state),
        AtomicValue::DateTime(d, t) => {
            let family = if *t == AtomicType::DateTimeStamp { AtomicType::DateTime } else { *t };
            (family.local_name(), d.timezone().is_some()).hash(&mut state);
            d.timeline(0).to_string().hash(&mut state);
        }
        AtomicValue::Duration(d, _) => format!("{}:{}", d.months(), d.seconds()).hash(&mut state),
        AtomicValue::QName(q) => q.eqname().hash(&mut state),
        AtomicValue::Notation(q) => ("NOTATION", q.eqname()).hash(&mut state),
        other => (other.atomic_type().primitive().local_name(), other.string_value()).hash(&mut state),
    }
    state.finish()
}

/// A tree of the entries by their places. Places whose entries were removed
/// stay empty; nodes without entries are not kept.
#[derive(Clone)]
enum Places {
    Leaf(Vec<Option<Entry>>),
    Branch(Vec<Option<Arc<Places>>>),
}

fn slot(value: u64, shift: u32) -> usize {
    ((value >> shift) & (WIDTH as u64 - 1)) as usize
}

impl Places {
    fn get(&self, place: u64, shift: u32) -> Option<&Entry> {
        let (mut node, mut shift) = (self, shift);
        loop {
            match node {
                Places::Leaf(entries) => return entries.get(slot(place, 0))?.as_ref(),
                Places::Branch(children) => node = children.get(slot(place, shift))?.as_deref()?,
            }
            shift = shift.saturating_sub(BITS);
        }
    }

    /// Sets or removes an entry. Recursive, but no deeper than 13 levels.
    fn set(&mut self, place: u64, shift: u32, entry: Option<Entry>) {
        match self {
            Places::Leaf(entries) => {
                let at = slot(place, 0);
                if entries.len() <= at {
                    entries.resize(at + 1, None);
                }
                entries[at] = entry;
            }
            Places::Branch(children) => {
                let at = slot(place, shift);
                if children.len() <= at {
                    children.resize(at + 1, None);
                }
                let below = shift - BITS;
                let child = children[at].get_or_insert_with(|| {
                    Arc::new(if below == 0 { Places::Leaf(Vec::new()) } else { Places::Branch(Vec::new()) })
                });
                Arc::make_mut(child).set(place, below, entry);
                if child.is_empty() {
                    children[at] = None;
                }
            }
        }
    }

    fn is_empty(&self) -> bool {
        match self {
            Places::Leaf(entries) => entries.iter().all(Option::is_none),
            Places::Branch(children) => children.iter().all(Option::is_none),
        }
    }

    /// Moves out the values that no other map has.
    fn take_items(&mut self, items: &mut Vec<Item>) {
        match self {
            Places::Leaf(entries) => {
                for (_, value) in entries.iter_mut().flatten() {
                    items.extend(value.take_items());
                }
            }
            Places::Branch(children) => {
                for child in children.iter_mut().flatten() {
                    if let Some(child) = Arc::get_mut(child) {
                        child.take_items(items);
                    }
                }
            }
        }
    }
}

/// A hash trie of the places of keys.
#[derive(Clone, Default)]
struct Index {
    /// The slots that are there.
    present: u32,
    slots: Vec<Slot>,
}

#[derive(Clone)]
enum Slot {
    Node(Arc<Index>),
    /// The places of the keys with a hash: nearly always one.
    Key {
        hash: u64,
        place: u64,
        more: Vec<u64>,
    },
}

impl Index {
    /// The position in `slots` for a hash, and whether it is there.
    fn position(&self, hash: u64, shift: u32) -> (u32, usize, bool) {
        let bit = 1u32 << slot(hash, shift);
        ((bit), (self.present & (bit - 1)).count_ones() as usize, self.present & bit != 0)
    }

    fn places(&self, hash: u64) -> impl Iterator<Item = u64> {
        let (mut node, mut shift) = (self, 0);
        let found = loop {
            match node.position(hash, shift) {
                (_, at, true) => match &node.slots[at] {
                    Slot::Node(next) => node = next,
                    Slot::Key { hash: own, place, more } if *own == hash => break Some((*place, more.as_slice())),
                    Slot::Key { .. } => break None,
                },
                _ => break None,
            }
            shift += BITS;
        };
        found.into_iter().flat_map(|(place, more)| std::iter::once(place).chain(more.iter().copied()))
    }

    /// Recursive, but no deeper than the 13 levels that the hash has bits for.
    fn insert(&mut self, hash: u64, place: u64, shift: u32) {
        let (bit, at, present) = self.position(hash, shift);
        if !present {
            self.present |= bit;
            self.slots.insert(at, Slot::Key { hash, place, more: Vec::new() });
            return;
        }
        match &mut self.slots[at] {
            Slot::Node(node) => Arc::make_mut(node).insert(hash, place, shift + BITS),
            Slot::Key { hash: own, more, .. } if *own == hash => more.push(place),
            Slot::Key { hash: own, .. } => {
                let mut node = Index { present: 1 << slot(*own, shift + BITS), slots: Vec::with_capacity(2) };
                node.slots.push(self.slots[at].clone());
                node.insert(hash, place, shift + BITS);
                self.slots[at] = Slot::Node(Arc::new(node));
            }
        }
    }

    fn remove(&mut self, hash: u64, place: u64, shift: u32) {
        let (bit, at, present) = self.position(hash, shift);
        if !present {
            return;
        }
        let gone = match &mut self.slots[at] {
            Slot::Node(node) => {
                let node = Arc::make_mut(node);
                node.remove(hash, place, shift + BITS);
                node.slots.is_empty()
            }
            Slot::Key { place: first, more, .. } => {
                if *first != place {
                    more.retain(|p| *p != place);
                    false
                } else if more.is_empty() {
                    true
                } else {
                    *first = more.remove(0);
                    false
                }
            }
        };
        if gone {
            self.present &= !bit;
            self.slots.remove(at);
        }
    }
}

#[derive(Clone)]
struct Trees {
    places: Places,
    /// What the root of `places` shifts a place by.
    shift: u32,
    index: Index,
    len: usize,
    /// The place of the next entry.
    next: u64,
}

impl Trees {
    fn position(&self, key: &AtomicValue) -> Option<u64> {
        self.index.places(key_hash(key)).find(|place| self.entry(*place).is_some_and(|e| same_key(&e.0, key)))
    }

    fn entry(&self, place: u64) -> Option<&Entry> {
        self.places.get(place, self.shift)
    }

    fn push(&mut self, entry: Entry) {
        if self.next >> self.shift >= WIDTH as u64 {
            let below = std::mem::replace(&mut self.places, Places::Branch(Vec::new()));
            let below = if below.is_empty() { None } else { Some(Arc::new(below)) };
            self.places = Places::Branch(vec![below]);
            self.shift += BITS;
        }
        self.index.insert(key_hash(&entry.0), self.next, 0);
        self.places.set(self.next, self.shift, Some(entry));
        self.next += 1;
        self.len += 1;
    }
}

#[derive(Clone)]
enum Data {
    Small(Vec<Entry>),
    Trees(Trees),
}

impl Data {
    fn take_items(&mut self) -> Vec<Item> {
        let mut items = Vec::new();
        match self {
            Data::Small(entries) => {
                for (_, value) in entries {
                    items.extend(value.take_items());
                }
            }
            Data::Trees(trees) => trees.places.take_items(&mut items),
        }
        items
    }
}

/// An immutable map. Entries keep the order in which they were added, which
/// makes iteration deterministic (the specification leaves it
/// implementation-dependent).
#[derive(Clone)]
pub struct XdmMap(Arc<Data>);

/// See [`ItemIdentity`](crate::ItemIdentity).
#[derive(Clone, Debug)]
pub(crate) struct MapIdentity(Weak<Data>);

impl MapIdentity {
    pub fn is_gone(&self) -> bool {
        self.0.strong_count() == 0
    }
}

impl PartialEq for MapIdentity {
    fn eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }
}

impl Default for XdmMap {
    fn default() -> Self {
        Self(Arc::new(Data::Small(Vec::new())))
    }
}

impl XdmMap {
    /// The empty map.
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn identity(&self) -> MapIdentity {
        MapIdentity(Arc::downgrade(&self.0))
    }

    /// The value for `key`.
    pub fn get(&self, key: &AtomicValue) -> Option<&Sequence> {
        match &*self.0 {
            Data::Small(entries) => entries.iter().find(|(k, _)| same_key(k, key)).map(|(_, v)| v),
            Data::Trees(trees) => trees.entry(trees.position(key)?).map(|(_, v)| v),
        }
    }

    /// Whether `key` is present.
    pub fn contains(&self, key: &AtomicValue) -> bool {
        self.get(key).is_some()
    }

    /// The number of entries.
    pub fn len(&self) -> usize {
        match &*self.0 {
            Data::Small(entries) => entries.len(),
            Data::Trees(trees) => trees.len,
        }
    }

    /// Whether the map is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The entries in insertion order.
    pub fn entries(&self) -> impl Iterator<Item = (&AtomicValue, &Sequence)> {
        let mut entries = Entries { open: Vec::new(), leaf: [].iter(), small: [].iter() };
        match &*self.0 {
            Data::Small(list) => entries.small = list.iter(),
            Data::Trees(trees) => entries.enter(&trees.places),
        }
        entries.map(|(k, v)| (k, v))
    }

    /// Adds or replaces an entry. Other maps that share entries with this one
    /// keep theirs.
    pub fn insert(&mut self, key: AtomicValue, value: Sequence) {
        match Arc::make_mut(&mut self.0) {
            Data::Small(entries) => {
                if let Some(entry) = entries.iter_mut().find(|(k, _)| same_key(k, &key)) {
                    *entry = (key, value);
                } else if entries.len() < SMALL {
                    entries.push((key, value));
                } else {
                    let places = Places::Leaf(Vec::with_capacity(WIDTH));
                    let mut trees = Trees { places, shift: 0, index: Index::default(), len: 0, next: 0 };
                    entries.drain(..).for_each(|entry| trees.push(entry));
                    trees.push((key, value));
                    self.0 = Arc::new(Data::Trees(trees));
                }
            }
            Data::Trees(trees) => match trees.position(&key) {
                Some(place) => trees.places.set(place, trees.shift, Some((key, value))),
                None => trees.push((key, value)),
            },
        }
    }

    /// Adds an entry that must not exist yet; returns `false` (and leaves
    /// the map unchanged) for a duplicate key.
    pub fn insert_new(&mut self, key: AtomicValue, value: Sequence) -> bool {
        if self.contains(&key) {
            return false;
        }
        self.insert(key, value);
        true
    }

    /// A copy without the given keys.
    #[must_use]
    pub fn without(&self, keys: &[AtomicValue]) -> XdmMap {
        let mut out = self.clone();
        for key in keys {
            // The map is only copied if it has the key.
            if !out.contains(key) {
                continue;
            }
            match Arc::make_mut(&mut out.0) {
                Data::Small(entries) => entries.retain(|(k, _)| !same_key(k, key)),
                Data::Trees(trees) => {
                    if let Some(place) = trees.position(key) {
                        trees.index.remove(key_hash(key), place, 0);
                        trees.places.set(place, trees.shift, None);
                        trees.len -= 1;
                    }
                }
            }
        }
        out
    }

    /// Moves out the values that no other map has.
    pub(crate) fn take_items(&mut self) -> Vec<Item> {
        Arc::get_mut(&mut self.0).map(Data::take_items).unwrap_or_default()
    }
}

/// The entries of a map in order.
struct Entries<'a> {
    open: Vec<std::slice::Iter<'a, Option<Arc<Places>>>>,
    leaf: std::slice::Iter<'a, Option<Entry>>,
    small: std::slice::Iter<'a, Entry>,
}

impl<'a> Entries<'a> {
    fn enter(&mut self, places: &'a Places) {
        match places {
            Places::Leaf(entries) => self.leaf = entries.iter(),
            Places::Branch(children) => self.open.push(children.iter()),
        }
    }
}

impl<'a> Iterator for Entries<'a> {
    type Item = &'a Entry;

    fn next(&mut self) -> Option<&'a Entry> {
        loop {
            if let Some(entry) = self.leaf.by_ref().flatten().next().or_else(|| self.small.next()) {
                return Some(entry);
            }
            match self.open.last_mut()?.by_ref().flatten().next() {
                Some(places) => self.enter(places),
                None => {
                    self.open.pop();
                }
            }
        }
    }
}

impl Drop for XdmMap {
    fn drop(&mut self) {
        let items = self.take_items();
        if !items.is_empty() {
            drop_items(items);
        }
    }
}

impl fmt::Debug for XdmMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.entries()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Decimal;

    fn keys(map: &XdmMap) -> Vec<String> {
        map.entries().map(|(k, _)| k.string_value()).collect()
    }

    #[test]
    fn changes_leave_other_maps_alone() {
        let mut m = XdmMap::new();
        assert!(m.insert_new(AtomicValue::integer(1), Sequence::from("one")));
        assert!(!m.insert_new(AtomicValue::Double(1.0), Sequence::from("uno")));
        let snapshot = m.clone();
        m.insert(AtomicValue::string("k"), Sequence::from(2));
        assert_eq!((snapshot.len(), m.len()), (1, 2));
        assert!(m.get(&AtomicValue::Decimal(Decimal::from_parts(1, 0))).is_some());
        assert_eq!(m.without(&[AtomicValue::integer(1)]).len(), 1);
    }

    /// Compares with lists, through all sizes of the trees.
    #[test]
    fn as_lists() {
        let mut random = 7u64;
        let mut next = |below: u64| {
            random = random.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (random >> 33) % below
        };
        for size in [3, 8, 9, 33, 70, 1500] {
            let (mut map, mut list) = (XdmMap::new(), Vec::<(i64, i64)>::new());
            let mut versions = Vec::new();
            for step in 0..size * 4 {
                let key = next(size) as i64;
                if next(3) == 0 {
                    map = map.without(&[AtomicValue::integer(key), AtomicValue::string("none")]);
                    list.retain(|(k, _)| *k != key);
                } else {
                    map.insert(AtomicValue::integer(key), Sequence::from(step as i64));
                    match list.iter_mut().find(|(k, _)| *k == key) {
                        Some(entry) => entry.1 = step as i64,
                        None => list.push((key, step as i64)),
                    }
                }
                if step % (size / 2) == 0 {
                    versions.push((map.clone(), list.clone()));
                }
            }
            versions.push((map, list));
            for (map, list) in versions {
                assert_eq!(map.len(), list.len());
                let entries: Vec<_> = map.entries().map(|(k, v)| (k.string_value(), v.clone())).collect();
                let expected: Vec<_> = list.iter().map(|(k, v)| (k.to_string(), Sequence::from(*v))).collect();
                assert_eq!(format!("{entries:?}"), format!("{expected:?}"));
                for key in 0..size as i64 {
                    let value = map.get(&AtomicValue::integer(key)).and_then(|v| v.first()?.as_atomic()?.to_f64());
                    assert_eq!(value, list.iter().find(|(k, _)| *k == key).map(|(_, v)| *v as f64));
                }
            }
        }
    }

    #[test]
    fn equal_hashes() {
        let mut index = Index::default();
        for (hash, place) in [(5, 0), (5, 1), (5 + (1 << 63), 2), (5, 3), (37, 4)] {
            index.insert(hash, place, 0);
        }
        let places = |index: &Index, hash| index.places(hash).collect::<Vec<_>>();
        assert_eq!(places(&index, 5), [0, 1, 3]);
        assert_eq!(places(&index, 5 + (1 << 63)), [2]);
        assert_eq!(places(&index, 6), []);
        let before = index.clone();
        index.remove(5, 0, 0);
        index.remove(37, 4, 0);
        assert_eq!(places(&index, 5), [1, 3]);
        index.remove(5, 3, 0);
        index.remove(5, 1, 0);
        index.remove(5 + (1 << 63), 2, 0);
        assert!(index.slots.is_empty());
        assert_eq!(places(&before, 5), [0, 1, 3]);
    }

    #[test]
    fn numbers_beyond_doubles() {
        let mut map = XdmMap::new();
        let text = |i: u32| format!("1000000000000000000000000000000{i:05}");
        for i in 0..2000 {
            let value = crate::atomic::cast_from_str(&text(i), AtomicType::Integer).unwrap();
            assert!(map.insert_new(value, Sequence::empty()));
        }
        assert_eq!(keys(&map).last(), Some(&text(1999)));
        let mut map = XdmMap::new();
        for value in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN, 0.0, 0.5, 1e22] {
            map.insert(AtomicValue::Double(value), Sequence::from("double"));
        }
        for i in 0..20 {
            map.insert(AtomicValue::string(i.to_string()), Sequence::empty());
        }
        for same in [AtomicValue::Float(f32::NAN), AtomicValue::Double(-0.0), AtomicValue::Float(0.5)] {
            assert!(map.contains(&same), "{same:?}");
        }
        let exact = crate::atomic::cast_from_str("10000000000000000000000", AtomicType::Integer).unwrap();
        assert!(map.contains(&exact));
        assert!(map.contains(&AtomicValue::Decimal(Decimal::parse("0.5").unwrap())));
        assert!(!map.contains(&AtomicValue::integer(1)));
    }
}
