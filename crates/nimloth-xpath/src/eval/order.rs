//! Sorted keys for indexes: what is equal to a value, below or above it (ADR 0029).
//!
//! The places of keys are found with the comparison of the operators themselves. That works
//! as each group has keys of one kind, for which it is an order without gaps, and as conversions of
//! numbers to other types keep the order. There is no such order for integers together with
//! doubles: 2^53 + 1 is equal to the double 2^53, but not to the integer.

use std::cell::{OnceCell, RefCell};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use nimloth_xdm::atomic::{ComparisonOp, cast_from_str, compare};
use nimloth_xdm::budget::atomic_cost;
use nimloth_xdm::{AtomicType, AtomicValue, Result, WorkBudget};

/// Values that are in one order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// Strings, URIs and untyped values.
    Text,
    /// Integers and decimals.
    Exact,
    /// `xs:float` or `xs:double`.
    Float(AtomicType),
    /// Other types, the values of which only compare with those of the same.
    Other(AtomicType),
}

impl Kind {
    /// Nothing for types without an order.
    fn of(value: &AtomicValue) -> Option<Kind> {
        Some(match value.plain() {
            AtomicValue::String(..) | AtomicValue::UntypedAtomic(_) | AtomicValue::AnyUri(_) => Kind::Text,
            AtomicValue::Integer(..) | AtomicValue::Decimal(_) if is_large(value) => return None,
            AtomicValue::Integer(..) | AtomicValue::Decimal(_) => Kind::Exact,
            AtomicValue::Float(_) => Kind::Float(AtomicType::Float),
            AtomicValue::Double(_) => Kind::Float(AtomicType::Double),
            AtomicValue::Boolean(_) => Kind::Other(AtomicType::Boolean),
            AtomicValue::DateTime(_, AtomicType::DateTime | AtomicType::DateTimeStamp) => {
                Kind::Other(AtomicType::DateTime)
            }
            AtomicValue::DateTime(_, ty @ (AtomicType::Date | AtomicType::Time))
            | AtomicValue::Duration(_, ty @ (AtomicType::YearMonthDuration | AtomicType::DayTimeDuration)) => {
                Kind::Other(*ty)
            }
            _ => return None,
        })
    }

    fn is_number(self) -> bool {
        matches!(self, Kind::Exact | Kind::Float(_))
    }

    /// The type that an untyped value gets if it is compared with one of this kind.
    fn target(self) -> AtomicType {
        match self {
            Kind::Text => AtomicType::String,
            Kind::Exact | Kind::Float(_) => AtomicType::Double,
            Kind::Other(ty) => ty,
        }
    }
}

/// Whether a number has hundreds of digits. Their exact comparison has limits.
fn is_large(value: &AtomicValue) -> bool {
    atomic_cost(value) > 0 || matches!(value.plain(), AtomicValue::Decimal(d) if d.scale() > 1000)
}

/// Instead of the rank of a node without a key.
const ABSENT: u32 = u32::MAX;

/// Keys of one kind in their order, each with the place of its node.
#[derive(Debug)]
struct Order {
    keys: Vec<(AtomicValue, u32)>,
    /// The places in `keys` by the place of the node, if no node has several keys.
    ranks: OnceCell<Option<Vec<u32>>>,
}

impl Order {
    fn new(mut keys: Vec<(AtomicValue, u32)>, zone: i16, budget: &WorkBudget) -> Result<Order> {
        // NaN compares with nothing.
        keys.retain(|(key, _)| !key.is_nan());
        budget.spend_items(keys.len().saturating_mul(1 + keys.len().checked_ilog2().unwrap_or(0) as usize))?;
        keys.sort_by(|(a, p), (b, q)| order(a, b, zone).unwrap_or(Ordering::Equal).then(p.cmp(q)));
        Ok(Order { keys, ranks: OnceCell::new() })
    }

    /// The ranks for `nodes` nodes.
    fn ranks(&self, nodes: usize, budget: &WorkBudget) -> Result<Option<&[u32]>> {
        if self.ranks.get().is_none() {
            budget.spend_items(nodes.saturating_add(self.keys.len()))?;
        }
        let ranks = self.ranks.get_or_init(|| {
            let mut ranks = vec![ABSENT; nodes];
            for (rank, (_, place)) in (0..ABSENT).zip(&self.keys) {
                let known = ranks.get_mut(*place as usize)?;
                if *known != ABSENT {
                    return None;
                }
                *known = rank;
            }
            Some(ranks)
        });
        Ok(ranks.as_deref())
    }

    /// Where the keys are for which `key op value` holds.
    fn range(&self, op: ComparisonOp, value: &AtomicValue, zone: i16) -> Range<usize> {
        if value.is_nan() {
            return 0..0;
        }
        let start = || self.keys.partition_point(|(key, _)| order(key, value, zone) == Some(Ordering::Less));
        let end = || {
            self.keys
                .partition_point(|(key, _)| matches!(order(key, value, zone), Some(Ordering::Less | Ordering::Equal)))
        };
        match op {
            ComparisonOp::Eq => start()..end(),
            ComparisonOp::Lt => 0..start(),
            ComparisonOp::Le => 0..end(),
            ComparisonOp::Gt => end()..self.keys.len(),
            ComparisonOp::Ge => start()..self.keys.len(),
            ComparisonOp::Ne => 0..0,
        }
    }
}

fn order(a: &AtomicValue, b: &AtomicValue, zone: i16) -> Option<Ordering> {
    compare(a, b, zone).ok().flatten()
}

/// Whether an untyped value is another string if it becomes an `xs:anyURI`, as general comparisons with one make it.
pub(super) fn changes_as_uri(text: &str) -> bool {
    let mut after_space = true;
    for byte in text.bytes() {
        match byte {
            b'\t' | b'\n' | b'\r' => return true,
            b' ' if after_space => return true,
            byte => after_space = byte == b' ',
        }
    }
    after_space && !text.is_empty()
}

/// The string of a value that compares as such with untyped values.
fn text(value: &AtomicValue) -> Option<&Arc<str>> {
    match value.plain() {
        AtomicValue::String(s, _) | AtomicValue::UntypedAtomic(s) | AtomicValue::AnyUri(s) => Some(s),
        _ => None,
    }
}

/// The keys of nodes, in a group for each of their kinds.
#[derive(Debug)]
pub(super) struct Keys(Vec<Group>);

impl Keys {
    pub fn groups(&self) -> &[Group] {
        &self.0
    }

    /// The keys for which `key op value` holds for one of the values, or nothing if the index
    /// cannot tell. The operator is for an order.
    pub fn within(
        &self,
        op: ComparisonOp,
        values: &[AtomicValue],
        single: bool,
        budget: &WorkBudget,
    ) -> Result<Option<Vec<Ordered>>> {
        let mut parts: Vec<Ordered> = Vec::new();
        for value in values {
            for group in &self.0 {
                let Some(Matches::Keys(found)) = group.find(op, value, single, budget)? else { return Ok(None) };
                match parts.iter_mut().find(|part| part.id == found.id) {
                    // One has all of the other, as both start at the same end.
                    Some(known) if known.len() < found.len() => *known = found,
                    Some(_) => {}
                    None => parts.push(found),
                }
            }
        }
        parts.retain(|part| part.len() > 0);
        Ok(Some(parts))
    }
}

/// Keys of one kind.
#[derive(Debug)]
pub(super) struct Group {
    /// Its place among the groups.
    number: usize,
    kind: Kind,
    /// Whether the keys are untyped, so that they take the type of what they are compared with.
    untyped: bool,
    /// Whether some of them are URIs, or untyped and other strings as such.
    uris: bool,
    /// The places of strings, if they are only compared for equality.
    places: HashMap<Arc<str>, Vec<u32>>,
    /// The orders of the keys, and of untyped ones converted to other types. Nothing if they
    /// cannot be converted.
    orders: RefCell<Vec<(Kind, Option<Rc<Order>>)>>,
    zone: i16,
}

/// What a comparison finds.
pub(super) enum Matches<'k> {
    /// In the order of the nodes.
    Places(&'k [u32]),
    /// For `=`, and for bounds.
    Keys(Ordered),
}

/// A part of an order.
pub(super) struct Ordered {
    /// The group and the kind that its keys have in the order.
    id: (usize, Kind),
    order: Rc<Order>,
    range: Range<usize>,
}

impl Ordered {
    pub fn places(&self) -> impl Iterator<Item = u32> + '_ {
        self.order.keys.get(self.range.clone()).unwrap_or_default().iter().map(|(_, place)| *place)
    }

    pub fn len(&self) -> usize {
        self.range.len()
    }

    /// The places in the order of the nodes, of which there are `nodes`. For many, they are
    /// found one after the other: often only the first ones are of interest.
    pub fn into_places(self, nodes: usize, budget: &WorkBudget) -> Result<Places> {
        if self.len() >= MANY && self.len() >= nodes / 8 && self.order.ranks(nodes, budget)?.is_some() {
            let left = self.len();
            return Ok(Places::Many { found: self, next: 0, left });
        }
        budget.spend_items(self.len())?;
        Ok(Places::sorted(self.places().collect()))
    }
}

/// From how many places on they may be found one after the other.
const MANY: usize = 64;

/// The places of nodes in their order.
pub(super) enum Places {
    Few(std::vec::IntoIter<u32>),
    Many {
        found: Ordered,
        next: u32,
        left: usize,
    },
    /// Of several orders, each with its next place. A node can be in more than one.
    Merged(Vec<(Option<u32>, Places)>),
}

impl Places {
    pub fn of_parts(parts: Vec<Ordered>, nodes: usize, budget: &WorkBudget) -> Result<Places> {
        let mut all = Vec::new();
        for part in parts {
            all.push(part.into_places(nodes, budget)?);
        }
        if all.len() > 1 {
            return Ok(Places::Merged(all.into_iter().map(|mut places| (places.next(), places)).collect()));
        }
        Ok(all.pop().unwrap_or_else(|| Places::sorted(Vec::new())))
    }

    /// The number of places left, or more if they are in several orders.
    pub fn most(&self) -> usize {
        match self {
            Places::Few(places) => places.len(),
            Places::Many { left, .. } => *left,
            Places::Merged(parts) => {
                parts.iter().map(|(next, places)| usize::from(next.is_some()) + places.most()).sum()
            }
        }
    }

    /// Each place once, even if several keys or values fit.
    pub fn sorted(mut places: Vec<u32>) -> Places {
        if !places.is_sorted_by(|a, b| a < b) {
            places.sort_unstable();
            places.dedup();
        }
        Places::Few(places.into_iter())
    }
}

impl Iterator for Places {
    type Item = u32;

    fn next(&mut self) -> Option<u32> {
        match self {
            Places::Few(places) => places.next(),
            Places::Many { left: 0, .. } => None,
            Places::Many { found, next, left } => {
                let ranks = found.order.ranks.get()?.as_deref()?;
                let rest = ranks.get(*next as usize..)?;
                let skipped = rest.iter().position(|rank| found.range.contains(&(*rank as usize)))?;
                let place = *next + u32::try_from(skipped).ok()?;
                (*next, *left) = (place + 1, *left - 1);
                Some(place)
            }
            Places::Merged(parts) => {
                let place = parts.iter().filter_map(|(next, _)| *next).min()?;
                for (next, places) in parts {
                    if *next == Some(place) {
                        *next = places.next();
                    }
                }
                Some(place)
            }
        }
    }
}

/// Collects keys.
#[derive(Default)]
pub(super) struct Collected(Vec<Keyring>);

/// The keys of a kind, untyped or not.
struct Keyring {
    kind: Kind,
    untyped: bool,
    keys: Vec<(AtomicValue, u32)>,
}

impl Collected {
    /// Adds the key of a node. Returns whether it can be in an index.
    pub fn add(&mut self, key: &AtomicValue, place: u32) -> bool {
        let key = key.plain();
        let Some(kind) = Kind::of(key) else { return false };
        let untyped = matches!(key, AtomicValue::UntypedAtomic(_));
        let entry = (key.clone(), place);
        match self.0.iter_mut().find(|group| group.kind == kind && group.untyped == untyped) {
            Some(group) => group.keys.push(entry),
            None => self.0.push(Keyring { kind, untyped, keys: vec![entry] }),
        }
        true
    }

    /// With `equality`, there will only be comparisons with `=`.
    pub fn finish(self, equality: bool, zone: i16, budget: &WorkBudget) -> Result<Keys> {
        let groups = self.0.into_iter().enumerate();
        groups.map(|(number, keys)| Group::new(number, keys, equality, zone, budget)).collect::<Result<_>>().map(Keys)
    }
}

impl Group {
    fn new(number: usize, keys: Keyring, equality: bool, zone: i16, budget: &WorkBudget) -> Result<Group> {
        let Keyring { kind, untyped, keys } = keys;
        let uris = keys.iter().any(|(key, _)| match key {
            AtomicValue::AnyUri(_) => true,
            AtomicValue::UntypedAtomic(s) => changes_as_uri(s),
            _ => false,
        });
        let mut group = Group { number, kind, untyped, uris, places: HashMap::new(), orders: RefCell::default(), zone };
        if equality && kind == Kind::Text {
            for (key, place) in &keys {
                let Some(key) = text(key) else { continue };
                let places = group.places.entry(Arc::clone(key)).or_default();
                if places.last() != Some(place) {
                    places.push(*place);
                }
            }
        } else {
            let order = Order::new(keys, zone, budget)?;
            group.orders.get_mut().push((kind, Some(Rc::new(order))));
        }
        Ok(group)
    }

    /// The keys for which `key op value` holds, unless the index cannot tell. With `single`,
    /// this is a value comparison, for which untyped values are strings.
    pub fn find(
        &self,
        op: ComparisonOp,
        value: &AtomicValue,
        single: bool,
        budget: &WorkBudget,
    ) -> Result<Option<Matches<'_>>> {
        let value = value.plain();
        let own = self.kind;
        let Some(other) = Kind::of(value) else { return Ok(None) };
        budget.spend(1 + atomic_cost(value))?;
        let is_other_uri = match value {
            AtomicValue::AnyUri(_) => self.untyped,
            AtomicValue::UntypedAtomic(s) => !self.untyped && changes_as_uri(s),
            _ => false,
        };
        if own == Kind::Text && self.uris && is_other_uri && !single {
            return Ok(None);
        }
        if own == Kind::Text && other == Kind::Text && op == ComparisonOp::Eq && !self.places.is_empty() {
            let places = text(value).and_then(|value| self.places.get(value));
            return Ok(Some(Matches::Places(places.map_or(&[], Vec::as_slice))));
        }
        let converted;
        let (kind, value) = if own == other || own.is_number() && other.is_number() {
            (own, value)
        } else if own == Kind::Text && self.untyped && !single {
            // All numbers are compared as doubles with untyped keys.
            (if other.is_number() { Kind::Float(AtomicType::Double) } else { other }, value)
        } else if let (AtomicValue::UntypedAtomic(value), false) = (value, single) {
            let Ok(value) = cast_from_str(value, own.target()) else { return Ok(None) };
            converted = value;
            (own, &converted)
        } else {
            return Ok(None);
        };
        let Some(order) = self.order(kind, budget)? else { return Ok(None) };
        budget.spend(u64::from(order.keys.len().checked_ilog2().unwrap_or(0)))?;
        let range = order.range(op, value, self.zone);
        Ok(Some(Matches::Keys(Ordered { id: (self.number, kind), order, range })))
    }

    /// The order of the keys, converted to `kind` if they are untyped.
    fn order(&self, kind: Kind, budget: &WorkBudget) -> Result<Option<Rc<Order>>> {
        if let Some((_, order)) = self.orders.borrow().iter().find(|(known, _)| *known == kind) {
            return Ok(order.clone());
        }
        let keys = if self.places.is_empty() {
            let orders = self.orders.borrow();
            let known = orders.iter().find(|(known, _)| *known == Kind::Text).and_then(|(_, order)| order.as_ref());
            let Some(known) = known else { return Ok(None) };
            budget.spend_items(known.keys.len())?;
            converted(known.keys.iter().filter_map(|(key, place)| Some((text(key)?, *place))), kind)
        } else {
            budget.spend_items(self.places.len())?;
            converted(self.places.iter().flat_map(|(key, places)| places.iter().map(move |place| (key, *place))), kind)
        };
        let order = match keys {
            Some(keys) => Some(Rc::new(Order::new(keys, self.zone, budget)?)),
            None => None,
        };
        self.orders.borrow_mut().push((kind, order.clone()));
        Ok(order)
    }
}

/// Untyped keys with another type, if all of them have such a value.
fn converted<'k>(keys: impl Iterator<Item = (&'k Arc<str>, u32)>, kind: Kind) -> Option<Vec<(AtomicValue, u32)>> {
    keys.map(|(key, place)| Some((cast_from_str(key, kind.target()).ok()?, place))).collect()
}

/// A tree over an order of nodes by their first key for a bound of their second one. It leads
/// to those that satisfy both without a look at all that satisfy one.
#[derive(Debug)]
pub(super) struct Tree {
    ids: ((usize, Kind), (usize, Kind)),
    /// The least value below each node of the tree. The children of `i` are `2i` and `2i + 1`,
    /// and the leaves are the second half.
    least: Vec<u32>,
    above: bool,
    count: u32,
}

impl Tree {
    pub fn fits(&self, first: &Ordered, second: &Ordered) -> bool {
        self.ids == (first.id, second.id)
    }

    /// With `above`, the second bound is a lower one.
    pub fn new(first: &Ordered, second: &Ordered, nodes: usize, above: bool, budget: &WorkBudget) -> Result<Tree> {
        let keys = &second.order.keys;
        let count = u32::try_from(keys.len()).unwrap_or(ABSENT - 1);
        budget
            .spend_items(nodes.saturating_add(keys.len()).saturating_add(first.order.keys.len().saturating_mul(2)))?;
        // For one of several keys of a node, the least one is of use for an upper bound and
        // the greatest one for a lower bound. Lower bounds count from the end.
        let mut ranks = vec![ABSENT; nodes];
        for (rank, (_, place)) in (0..count).zip(keys) {
            if let Some(known) = ranks.get_mut(*place as usize) {
                *known = (*known).min(if above { count - 1 - rank } else { rank });
            }
        }
        let size = first.order.keys.len().next_power_of_two();
        let mut least = vec![ABSENT; 2 * size];
        for (leaf, (_, place)) in least.iter_mut().skip(size).zip(&first.order.keys) {
            *leaf = ranks.get(*place as usize).copied().unwrap_or(ABSENT);
        }
        for i in (1..size).rev() {
            least[i] = least[2 * i].min(least[2 * i + 1]);
        }
        Ok(Tree { ids: (first.id, second.id), least, above, count })
    }

    /// The places of the nodes with keys in both, in the order of the first one.
    pub fn find(&self, first: &Ordered, second: &Ordered, budget: &WorkBudget) -> Result<Vec<u32>> {
        // How many of the second keys fit, from the end that the bound is for.
        let limit = u32::try_from(second.range.len()).unwrap_or(self.count);
        debug_assert!(if self.above { second.range.end == self.count as usize } else { second.range.start == 0 });
        let size = self.least.len() / 2;
        let mut found = Vec::new();
        let mut pending = vec![(1, 0, size)];
        while let Some((node, start, end)) = pending.pop() {
            budget.spend(1)?;
            if start >= first.range.end || end <= first.range.start {
                continue;
            }
            if self.least.get(node).is_none_or(|least| *least >= limit) {
                continue;
            }
            if node >= size {
                found.extend(first.order.keys.get(start).map(|(_, place)| *place));
                continue;
            }
            let middle = start.midpoint(end);
            pending.extend([(2 * node + 1, middle, end), (2 * node, start, middle)]);
        }
        Ok(found)
    }
}
