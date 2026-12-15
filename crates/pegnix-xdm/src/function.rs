//! Function items, maps and arrays (XDM 3.1 §2.8).

use std::any::Any;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use crate::atomic::{AtomicType, AtomicValue, compare};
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
            Item::Map(mut map) => {
                if let Some(data) = Arc::get_mut(&mut map.0) {
                    data.index.clear();
                    for (_, mut value) in data.entries.drain(..) {
                        pending.extend(value.take_items());
                    }
                }
            }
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

impl Drop for XdmMap {
    fn drop(&mut self) {
        if let Some(data) = Arc::get_mut(&mut self.0) {
            data.index.clear();
            let mut items = Vec::new();
            for (_, mut value) in data.entries.drain(..) {
                items.extend(value.take_items());
            }
            drop_items(items);
        }
    }
}

/// The key used to index map entries: equal under `op:same-key` implies
/// equal keys (but not vice versa).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum KeyHash {
    Number(u32),
    Text(String),
    Other(String),
}

fn key_hash(v: &AtomicValue) -> KeyHash {
    if let Some(f) = v.to_f64() {
        let f = if f.is_nan() {
            f64::NAN
        } else if f == 0.0 {
            0.0
        } else {
            f
        };
        // Numeric equality may promote to xs:float, so f32 buckets.
        return KeyHash::Number((f as f32).to_bits());
    }
    match v.plain() {
        AtomicValue::String(s, _) | AtomicValue::UntypedAtomic(s) | AtomicValue::AnyUri(s) => {
            KeyHash::Text(s.to_string())
        }
        AtomicValue::DateTime(d, t) => {
            let family = if *t == AtomicType::DateTimeStamp { AtomicType::DateTime } else { *t };
            KeyHash::Other(format!("{}:{}:{}", family.local_name(), d.timezone().is_some(), d.timeline(0)))
        }
        AtomicValue::Duration(d, _) => KeyHash::Other(format!("duration:{}:{}", d.months(), d.seconds())),
        AtomicValue::QName(q) => KeyHash::Other(q.eqname()),
        AtomicValue::Notation(q) => KeyHash::Other(format!("NOTATION:{}", q.eqname())),
        other => KeyHash::Other(format!("{}:{}", other.atomic_type().primitive().local_name(), other.string_value())),
    }
}

/// The exact mathematical value of a finite numeric value.
fn exact_numeric(v: &AtomicValue) -> Option<crate::Decimal> {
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
    if a.is_numeric() && b.is_numeric() {
        if a.is_nan() || b.is_nan() {
            return a.is_nan() && b.is_nan();
        }
        return match (exact_numeric(a), exact_numeric(b)) {
            (Some(x), Some(y)) => x == y,
            // Infinities.
            _ => a.to_f64() == b.to_f64(),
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

#[derive(Clone, Default)]
struct MapData {
    entries: Vec<(AtomicValue, Sequence)>,
    index: HashMap<KeyHash, Vec<usize>>,
}

/// An immutable map (XDM §2.8.2). Entries keep insertion order, which makes
/// iteration deterministic (the specification leaves it
/// implementation-dependent).
#[derive(Clone, Default)]
pub struct XdmMap(Arc<MapData>);

impl XdmMap {
    /// The empty map.
    pub fn new() -> Self {
        Self::default()
    }

    fn position(&self, key: &AtomicValue) -> Option<usize> {
        self.0.index.get(&key_hash(key))?.iter().copied().find(|&i| same_key(&self.0.entries[i].0, key))
    }

    /// The value for `key`.
    pub fn get(&self, key: &AtomicValue) -> Option<&Sequence> {
        self.position(key).map(|i| &self.0.entries[i].1)
    }

    /// Whether `key` is present.
    pub fn contains(&self, key: &AtomicValue) -> bool {
        self.position(key).is_some()
    }

    /// The number of entries.
    pub fn len(&self) -> usize {
        self.0.entries.len()
    }

    /// Whether the map is empty.
    pub fn is_empty(&self) -> bool {
        self.0.entries.is_empty()
    }

    /// The entries in insertion order.
    pub fn entries(&self) -> impl Iterator<Item = (&AtomicValue, &Sequence)> {
        self.0.entries.iter().map(|(k, v)| (k, v))
    }

    /// Adds or replaces an entry in place (copy-on-write).
    pub fn insert(&mut self, key: AtomicValue, value: Sequence) {
        let existing = self.position(&key);
        let data = Arc::make_mut(&mut self.0);
        match existing {
            Some(i) => data.entries[i] = (key, value),
            None => {
                data.index.entry(key_hash(&key)).or_default().push(data.entries.len());
                data.entries.push((key, value));
            }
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
    pub fn without(&self, keys: &[AtomicValue]) -> XdmMap {
        let mut removed = XdmMap::new();
        for key in keys {
            removed.insert(key.clone(), Sequence::empty());
        }
        let mut out = XdmMap::new();
        for (k, v) in self.entries() {
            if !removed.contains(k) {
                out.insert(k.clone(), v.clone());
            }
        }
        out
    }
}

impl fmt::Debug for XdmMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.entries()).finish()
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
    use crate::atomic::cast_from_str;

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

    #[test]
    fn maps() {
        let mut m = XdmMap::new();
        assert!(m.insert_new(AtomicValue::integer(1), Sequence::from("one")));
        assert!(!m.insert_new(AtomicValue::Double(1.0), Sequence::from("uno")));
        let snapshot = m.clone();
        m.insert(AtomicValue::string("k"), Sequence::from(2));
        assert_eq!(snapshot.len(), 1);
        assert_eq!(m.len(), 2);
        assert!(m.get(&AtomicValue::Decimal(crate::Decimal::from_parts(1, 0))).is_some());
        assert_eq!(m.without(&[AtomicValue::integer(1)]).len(), 1);
    }
}
