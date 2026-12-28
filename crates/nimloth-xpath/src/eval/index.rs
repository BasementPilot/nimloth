//! Indexes for `=` with a long operand, as in `$all[not(. = $some)]`, which would
//! otherwise look at every item of `$some` for every item of `$all`.
//!
//! An index only exists for integers and decimals, doubles, or strings (with untyped values and URIs) under the
//! codepoint collation, and is not used when a comparison could fail. The result is
//! therefore that of the comparison of all pairs (XPath 3.1 §3.7.2).

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use nimloth_xdm::atomic::{ComparisonOp, cast_from_str};
use nimloth_xdm::budget::atomic_cost;
use nimloth_xdm::node::Axis;
use nimloth_xdm::{
    AtomicType, AtomicValue, Atoms, Decimal, ErrorCategory, Integer, Item, ItemIdentity, Node, Result, Sequence,
    SequenceIdentity, WorkBudget,
};

use super::beside::{Beside, Window, top_beside};
use super::order::{Collected, Keys, Matches, Ordered, Places, Tree, changes_as_uri};
use super::path::matches;
use super::{Evaluator, Focus};
use crate::ast::NodeTest;
use crate::compile::infer::position_independent;
use crate::compile::ir::{Bound, Ir, IrKind, Lookup, StepKey};
use crate::compile::keys::{goes_beside, is_constant};
use crate::compile::query::QueryIr;

/// Shorter sequences are gone through.
pub(super) const MIN_LENGTH: usize = 16;

/// How many sequences are remembered.
const CAPACITY: usize = 32;

/// How many steps, paths and loops are remembered.
const STEPS: usize = 64;

/// How many steps without an index can be of one expression, from as many nodes.
const STEPS_OF_ONE: usize = 32;

/// From how many documents, sequences, maps and arrays they can be, as those stay in memory.
const SOURCES: usize = 16;

/// How many values are kept that are the same each time.
const VALUES: usize = 64;

/// How many of them can be of one expression.
const VALUES_OF_ONE: usize = 32;

/// After how many evaluations of an expression without a known value only one of a few is remembered.
const MISSES: u32 = 64;
const FEW: u32 = 16;

/// The values as doubles, for comparisons of untyped values with numbers: found when they
/// are needed, and nothing if one of them has none.
type Doubles = OnceCell<Option<HashSet<u64>>>;

/// A number as the key of a set. There is none for NaN, which is equal to nothing.
fn double_key(value: f64) -> Option<u64> {
    // Both zeros are equal.
    (!value.is_nan()).then(|| (value + 0.0).to_bits())
}

/// The values of a sequence.
#[derive(Debug)]
enum Index {
    Integers(HashSet<Integer>, Doubles),
    /// Together with integers.
    Decimals(HashSet<Decimal>),
    Doubles(HashSet<u64>),
    /// With the doubles if all of the strings are untyped.
    Strings(HashSet<Arc<str>>, Option<Doubles>, Uris),
    /// The comparison depends on the types.
    Unsuitable,
}

/// What matters for comparisons of untyped values with URIs, for which they lose white space.
#[derive(Clone, Copy, Debug, Default)]
struct Uris {
    /// Whether there are URIs.
    any: bool,
    /// Whether there are untyped values that would change.
    changing: bool,
}

/// The value of an item, if it is a single one. Nodes do not change.
fn value_of(item: &Item, budget: &WorkBudget) -> Result<Option<AtomicValue>> {
    match item {
        Item::Atomic(value) => Ok(Some(value.plain().clone())),
        Item::Node(node) if !node.document().is_typed() => node.untyped_value_within(budget).map(Some),
        Item::Node(node) => match node.typed_value_within(budget) {
            Ok(values) => Ok(<[AtomicValue; 1]>::try_from(values).ok().map(|[value]| value.plain().clone())),
            Err(e) if e.category() == ErrorCategory::Limit => Err(e),
            Err(_) => Ok(None),
        },
        _ => Ok(None),
    }
}

impl Index {
    fn new(values: &Sequence, budget: &WorkBudget) -> Result<Index> {
        let mut integers = HashSet::new();
        let mut decimals = HashSet::new();
        let mut doubles = HashSet::new();
        let mut strings = HashSet::new();
        let mut untyped = true;
        let mut uris = Uris::default();
        for item in values.iter() {
            budget.spend(1)?;
            let Some(value) = value_of(item, budget)? else { return Ok(Index::Unsuitable) };
            budget.spend(atomic_cost(&value))?;
            untyped &= matches!(value, AtomicValue::UntypedAtomic(_));
            match &value {
                AtomicValue::AnyUri(_) => uris.any = true,
                AtomicValue::UntypedAtomic(s) => uris.changing |= changes_as_uri(s),
                _ => {}
            }
            match value {
                AtomicValue::Integer(i, _) => integers.insert(i),
                AtomicValue::Decimal(d) => decimals.insert(d),
                AtomicValue::Double(d) => match double_key(d) {
                    Some(key) => doubles.insert(key),
                    None => return Ok(Index::Unsuitable),
                },
                AtomicValue::String(s, _) | AtomicValue::UntypedAtomic(s) | AtomicValue::AnyUri(s) => strings.insert(s),
                _ => return Ok(Index::Unsuitable),
            };
            let kinds = [!integers.is_empty() || !decimals.is_empty(), !doubles.is_empty(), !strings.is_empty()];
            if kinds.iter().filter(|is_there| **is_there).count() > 1 {
                return Ok(Index::Unsuitable);
            }
        }
        Ok(if !strings.is_empty() {
            Index::Strings(strings, untyped.then(Doubles::new), uris)
        } else if !doubles.is_empty() {
            Index::Doubles(doubles)
        } else if !decimals.is_empty() {
            let Some(others) = integers.iter().map(Decimal::from_integer).collect::<Option<Vec<_>>>() else {
                return Ok(Index::Unsuitable);
            };
            decimals.extend(others);
            Index::Decimals(decimals)
        } else {
            Index::Integers(integers, Doubles::new())
        })
    }

    /// Whether one of `values` is in the sequence, unless the index cannot tell.
    fn contains(&self, values: &[AtomicValue], budget: &WorkBudget) -> Result<Option<bool>> {
        for value in values {
            budget.spend(1 + atomic_cost(value))?;
            let value = value.plain();
            let found = match (self, value) {
                (Index::Integers(known, _), AtomicValue::Integer(i, _)) => known.contains(i),
                (Index::Integers(known, doubles), AtomicValue::UntypedAtomic(s)) => {
                    let doubles =
                        doubles.get_or_init(|| Some(known.iter().filter_map(|i| double_key(i.to_f64())).collect()));
                    let (Some(doubles), Ok(number)) = (doubles, cast_from_str(s, AtomicType::Double)) else {
                        return Ok(None);
                    };
                    number.to_f64().and_then(double_key).is_some_and(|key| doubles.contains(&key))
                }
                (Index::Decimals(known), AtomicValue::Integer(i, _)) => match Decimal::from_integer(i) {
                    Some(d) => known.contains(&d),
                    None => return Ok(None),
                },
                (Index::Decimals(known), AtomicValue::Decimal(d)) => known.contains(d),
                (Index::Doubles(known), AtomicValue::UntypedAtomic(s)) => {
                    let Ok(number) = cast_from_str(s, AtomicType::Double) else { return Ok(None) };
                    number.to_f64().and_then(double_key).is_some_and(|key| known.contains(&key))
                }
                (Index::Doubles(known), number) if number.is_numeric() => {
                    number.to_f64().and_then(double_key).is_some_and(|key| known.contains(&key))
                }
                (Index::Strings(_, _, uris), AtomicValue::AnyUri(_)) if uris.changing => return Ok(None),
                (Index::Strings(_, _, uris), AtomicValue::UntypedAtomic(s)) if uris.any && changes_as_uri(s) => {
                    return Ok(None);
                }
                (Index::Strings(known, Some(doubles), _), number) if number.is_numeric() => {
                    if doubles.get().is_none() {
                        budget.spend_items(known.len())?;
                    }
                    let double = |s: &Arc<str>| cast_from_str(s, AtomicType::Double).ok()?.to_f64();
                    let all = || known.iter().map(double).collect::<Option<Vec<f64>>>();
                    let doubles = doubles.get_or_init(|| Some(all()?.into_iter().filter_map(double_key).collect()));
                    let Some(doubles) = doubles else { return Ok(None) };
                    number.to_f64().and_then(double_key).is_some_and(|key| doubles.contains(&key))
                }
                (
                    Index::Strings(known, ..),
                    AtomicValue::String(s, _) | AtomicValue::UntypedAtomic(s) | AtomicValue::AnyUri(s),
                ) => known.contains(s),
                _ => return Ok(None),
            };
            if found {
                return Ok(Some(true));
            }
        }
        Ok(Some(false))
    }
}

/// The long sequences that were compared last.
#[derive(Debug, Default)]
pub(crate) struct Indexes(RefCell<Vec<(SequenceIdentity, Option<Index>)>>);

impl Indexes {
    /// Whether a value of `values` is equal to one of `sequence`. Nothing if the pairs
    /// must be compared: an index is only worth its price from the second time on, or if there are `many` values.
    pub(crate) fn contains(
        &self,
        sequence: &Sequence,
        many: bool,
        values: impl FnOnce() -> Result<Atoms>,
        budget: &WorkBudget,
    ) -> Result<Option<bool>> {
        let Some(identity) = sequence.identity() else { return Ok(None) };
        let mut entries = self.0.borrow_mut();
        let place = match entries.iter().position(|(known, _)| *known == identity) {
            Some(place) => place,
            None => {
                entries.retain(|(known, _)| !known.is_empty());
                if entries.len() == CAPACITY {
                    entries.remove(0);
                }
                entries.push((identity, None));
                if !many {
                    return Ok(None);
                }
                entries.len() - 1
            }
        };
        let Some((_, index)) = entries.get_mut(place) else { return Ok(None) };
        if index.is_none() {
            *index = Some(Index::new(sequence, budget)?);
        }
        index.as_ref().map_or(Ok(None), |index| match index {
            Index::Unsuitable => Ok(None),
            index => index.contains(&values()?, budget),
        })
    }
}

/// The nodes that a step reaches from one node, or the items of a sequence, by their keys.
#[derive(Debug)]
pub(super) struct Keyed {
    items: Vec<Item>,
    /// Nothing if the keys are not for an index.
    keys: Option<(Keys, Option<Keys>)>,
    /// For conditions with two bounds.
    trees: RefCell<Vec<Rc<Tree>>>,
}

impl Keyed {
    fn unsuitable() -> Keyed {
        Keyed { items: Vec::new(), keys: None, trees: RefCell::default() }
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }
}

/// The operands of the comparisons of a key: each time what is the key, and the value.
pub(super) struct Operands<'i> {
    first: (&'i Ir, &'i Ir),
    second: Option<(&'i Ir, &'i Ir)>,
}

impl<'i> Operands<'i> {
    pub fn new(own: &'i Ir, other: &'i Ir) -> Self {
        Operands { first: (own, other), second: None }
    }

    fn of_predicate(key: &StepKey, predicate: &'i Ir) -> Option<Operands<'i>> {
        let sides = |condition: &'i Ir, bound: &Bound| match &condition.kind {
            IrKind::GeneralCompare(_, a, b) | IrKind::ValueCompare(_, a, b) | IrKind::CompatibleCompare(_, a, b) => {
                Some(if bound.swapped { (&**b, &**a) } else { (&**a, &**b) })
            }
            _ => None,
        };
        let predicate = match &predicate.kind {
            IrKind::Hint(condition) => condition,
            _ => predicate,
        };
        Some(match (&predicate.kind, &key.second) {
            (IrKind::And(a, b) | IrKind::Or(a, b), Some(second)) => {
                Operands { first: sides(a, &key.first)?, second: Some(sides(b, second)?) }
            }
            _ => Operands { first: sides(predicate, &key.first)?, second: None },
        })
    }
}

/// The values of expressions that give the same for every item of a loop.
#[derive(Debug, Default)]
pub(crate) struct KeptValues {
    entries: RefCell<Vec<KeptValue>>,
    uses: Cell<u64>,
    /// How often no value was known for an expression since there was one.
    misses: RefCell<HashMap<u64, u32>>,
    /// How often global variables were looked at.
    variables: Cell<u64>,
}

impl KeptValues {
    /// Counts the uses, to know which was the last.
    fn next_use(&self) -> u64 {
        self.uses.set(self.uses.get() + 1);
        self.uses.get()
    }

    /// Counts that a global variable is looked at.
    pub fn note_variable(&self) {
        self.variables.set(self.variables.get().wrapping_add(1));
    }

    /// Whether it is not worth to look for the value of an expression this time, as there was none for long: usually its
    /// variables have other values each time. Now and then it is tried again.
    fn passes(&self, id: u64) -> bool {
        let mut misses = self.misses.borrow_mut();
        let Some(count) = misses.get_mut(&id).filter(|count| **count >= MISSES) else { return false };
        *count = if *count >= MISSES + FEW - 1 { MISSES } else { *count + 1 };
        *count != MISSES
    }

    fn count_miss(&self, id: u64) {
        let mut misses = self.misses.borrow_mut();
        let count = misses.entry(id).or_default();
        // From there on, `passes` counts.
        *count = (*count).max((*count + 1).min(MISSES));
    }

    /// Whether something is known about an expression, for any start.
    fn knows(&self, id: u64) -> bool {
        self.entries.borrow().iter().any(|kept| kept.id == id)
    }

    /// What is known about an expression, if it was evaluated before.
    fn find(&self, id: u64, origin: &Origin) -> Option<Progress> {
        let mut entries = self.entries.borrow_mut();
        let kept = entries.iter_mut().find(|kept| kept.id == id && kept.origin == *origin)?;
        kept.used = self.next_use();
        Some(kept.progress.clone())
    }

    /// Remembers what `change` makes of what is known.
    fn note(&self, id: u64, origin: Origin, change: impl FnOnce(Option<&Progress>) -> Progress) {
        let mut entries = self.entries.borrow_mut();
        if let Some(kept) = entries.iter_mut().find(|kept| kept.id == id && kept.origin == origin) {
            kept.progress = change(Some(&kept.progress));
            return;
        }
        entries.retain(|kept| !kept.origin.is_gone());
        // An expression that starts at another node each time does not take the places of others.
        let is_crowded = entries.iter().filter(|kept| kept.id == id).count() >= VALUES_OF_ONE;
        if is_crowded || entries.len() >= VALUES {
            let of_these = entries.iter().enumerate().filter(|(_, kept)| !is_crowded || kept.id == id);
            if let Some((oldest, _)) = of_these.min_by_key(|(_, kept)| kept.used) {
                entries.swap_remove(oldest);
            }
        }
        entries.push(KeptValue { id, origin, progress: change(None), used: self.next_use() });
    }
}

#[derive(Debug)]
struct KeptValue {
    id: u64,
    origin: Origin,
    progress: Progress,
    used: u64,
}

/// What is known about an expression that gives the same each time.
#[derive(Clone, Debug)]
enum Progress {
    /// The steps that it has taken so far.
    Work(u64),
    /// Only its first items can be evaluated: there is an error behind them.
    Error,
    Value(Sequence),
}

/// How much there is where a path starts, which is less than what it takes to look at all of it.
fn size_of(origin: &Origin) -> u64 {
    match origin {
        Origin::Node(node) => node.document().node_count() as u64,
        Origin::Items(items) => items.len() as u64,
        Origin::Entry(_, count) => *count as u64,
        Origin::Path(start) | Origin::With(start, _) => size_of(start),
    }
}

/// The number of entries of a map or an array.
fn count_of(item: &Item) -> usize {
    match item {
        Item::Map(map) => map.len(),
        Item::Array(array) => array.len(),
        _ => 0,
    }
}

/// What the nodes of an index are selected from.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Origin {
    /// By a step from the node.
    Node(Node),
    Items(SequenceIdentity),
    /// By lookups in the map or array, which has so many entries.
    Entry(ItemIdentity, usize),
    /// By a whole path that starts there.
    Path(Box<Origin>),
    /// By one that has variables as well.
    With(Box<Origin>, Vec<Fixed>),
}

/// What the value of a variable is, if that takes no time to compare.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Fixed {
    Nothing,
    Node(Node),
    Items(SequenceIdentity),
    Entry(ItemIdentity),
    /// Without a type if it is untyped.
    Text(Arc<str>, Option<AtomicType>),
    Integer(Integer, AtomicType),
    Boolean(bool),
    /// The bits of a number of type `xs:double`.
    Double(u64),
}

impl Fixed {
    /// Longer strings are not compared.
    const MAX_TEXT: usize = 64;

    fn new(value: &Sequence) -> Option<Fixed> {
        let text = |s: &Arc<str>, ty| (s.len() <= Self::MAX_TEXT).then(|| Fixed::Text(Arc::clone(s), ty));
        match value.as_slice() {
            [] => Some(Fixed::Nothing),
            [Item::Node(node)] => Some(Fixed::Node(node.clone())),
            [Item::Atomic(value)] => match value {
                AtomicValue::String(s, ty) => text(s, Some(*ty)),
                AtomicValue::UntypedAtomic(s) => text(s, None),
                AtomicValue::Integer(i, ty) => Some(Fixed::Integer(i.clone(), *ty)),
                AtomicValue::Boolean(b) => Some(Fixed::Boolean(*b)),
                AtomicValue::Double(d) => Some(Fixed::Double(d.to_bits())),
                _ => None,
            },
            [item] => item.identity().map(Fixed::Entry),
            _ => value.identity().map(Fixed::Items),
        }
    }
}

impl Origin {
    /// Whether it cannot come again, so that nothing needs to be known about it.
    fn is_gone(&self) -> bool {
        match self {
            Origin::Node(_) => false,
            Origin::Items(items) => items.is_empty(),
            Origin::Entry(item, _) => item.is_gone(),
            Origin::Path(start) | Origin::With(start, _) => start.is_gone(),
        }
    }

    /// Whether both are in the same document.
    fn is_beside(&self, other: &Origin) -> bool {
        match (self, other) {
            (Origin::Path(path), other) | (other, Origin::Path(path)) => path.is_beside(other),
            (Origin::Node(a), Origin::Node(b)) => a.document().ptr_eq(b.document()),
            _ => false,
        }
    }
}

/// The items that were looked up, in their order.
pub(super) struct Found {
    keyed: Rc<Keyed>,
    places: Places,
}

impl Iterator for Found {
    type Item = Item;

    fn next(&mut self) -> Option<Item> {
        let place = self.places.next()?;
        self.keyed.items.get(place as usize).cloned()
    }
}

impl Found {
    /// The same where only nodes can be found.
    pub fn nodes(self) -> impl Iterator<Item = Node> {
        self.filter_map(|item| match item {
            Item::Node(node) => Some(node),
            _ => None,
        })
    }

    /// The number of items left, or a larger one.
    pub fn most(&self) -> usize {
        self.places.most()
    }
}

/// The items of a filtered variable.
pub(super) enum Filtered {
    Found(Found),
    /// All of them, as there is no index for a hint.
    All(Sequence),
}

/// What an index is known by.
pub(super) type Known = (StepKey, Origin);

/// How often a step is taken from a node until there is an index for it.
pub(super) const REPETITIONS: u32 = 3;

/// The steps with a key that were last taken from a node with many others.
#[derive(Debug, Default)]
pub(crate) struct Steps(RefCell<Vec<Step>>);

#[derive(Debug)]
struct Step {
    id: u64,
    origin: Origin,
    repetitions: u32,
    keyed: Option<Rc<Keyed>>,
}

impl Steps {
    /// Remembers that the step with the key `id` was taken from `origin`.
    fn note(&self, id: u64, origin: Origin) {
        let mut entries = self.0.borrow_mut();
        match entries.iter().position(|s| s.id == id && s.origin == origin) {
            Some(place) => {
                // Behind those that were not used for longer.
                let mut step = entries.remove(place);
                step.repetitions += 1;
                entries.push(step);
            }
            None => {
                entries.retain(|s| !s.origin.is_gone());
                // Steps from ever new nodes must not displace an index in use, nor others that repeat.
                let is_new = |s: &Step| s.id == id && s.keyed.is_none();
                if entries.iter().filter(|s| is_new(s)).count() >= STEPS_OF_ONE {
                    if let Some(oldest) = entries.iter().position(is_new) {
                        entries.remove(oldest);
                    }
                } else if entries.len() >= STEPS || is_from_too_many(&entries, &origin) {
                    let oldest = entries.iter().position(is_new);
                    let oldest = oldest.or_else(|| entries.iter().position(|s| s.keyed.is_none())).unwrap_or(0);
                    entries.remove(oldest);
                }
                entries.push(Step { id, origin, repetitions: 1, keyed: None });
            }
        }
    }
}

/// Whether there is no room for a step from another document or sequence.
fn is_from_too_many(entries: &[Step], origin: &Origin) -> bool {
    let is_first = |(i, step): &(usize, &Step)| !entries.iter().take(*i).any(|s| s.origin.is_beside(&step.origin));
    entries.len() >= SOURCES
        && !entries.iter().any(|s| s.origin.is_beside(origin))
        && entries.iter().enumerate().filter(is_first).count() >= SOURCES
}

/// With the rules of XPath 1.0, booleans make booleans of what they are compared with.
fn is_boolean(value: &AtomicValue) -> bool {
    matches!(value.plain(), AtomicValue::Boolean(_))
}

/// The sequences that `fn:index-of` was called with last, with the places of their values.
#[derive(Debug, Default)]
pub(crate) struct PlacesOfValues(RefCell<Vec<(SequenceIdentity, Option<ValuePlaces>)>>);

/// The places of strings and integers, counted from 1.
#[derive(Debug, Default)]
struct ValuePlaces {
    strings: HashMap<Arc<str>, Vec<usize>>,
    integers: HashMap<Integer, Vec<usize>>,
    doubles: HashMap<u64, Vec<usize>>,
    /// Whether there are numbers of other types, with which these are compared as well.
    has_others: bool,
    unsuitable: bool,
}

impl ValuePlaces {
    fn new(values: &Sequence, budget: &WorkBudget) -> Result<ValuePlaces> {
        let mut places = ValuePlaces::default();
        for (i, item) in values.iter().enumerate() {
            budget.spend(1)?;
            let Some(value) = value_of(item, budget)? else {
                return Ok(ValuePlaces { unsuitable: true, ..ValuePlaces::default() });
            };
            budget.spend(atomic_cost(&value))?;
            match value {
                AtomicValue::Integer(v, _) => places.integers.entry(v).or_default().push(i + 1),
                AtomicValue::Double(v) => {
                    // The others are equal to nothing.
                    if let Some(key) = double_key(v) {
                        places.doubles.entry(key).or_default().push(i + 1);
                    }
                }
                AtomicValue::String(s, _) | AtomicValue::UntypedAtomic(s) | AtomicValue::AnyUri(s) => {
                    places.strings.entry(s).or_default().push(i + 1);
                }
                other => places.has_others |= other.is_numeric(),
            }
        }
        Ok(places)
    }

    /// The places of a value, unless the index cannot tell.
    fn of(&self, value: &AtomicValue) -> Option<&[usize]> {
        let found = match value.plain() {
            _ if self.unsuitable => return None,
            AtomicValue::Integer(v, _) if !self.has_others && self.doubles.is_empty() => self.integers.get(v),
            number if number.is_numeric() && !self.has_others && self.integers.is_empty() => {
                number.to_f64().and_then(double_key).and_then(|key| self.doubles.get(&key))
            }
            AtomicValue::String(s, _) | AtomicValue::UntypedAtomic(s) | AtomicValue::AnyUri(s) => self.strings.get(s),
            _ => return None,
        };
        Some(found.map_or(&[], Vec::as_slice))
    }
}

impl PlacesOfValues {
    /// The result of `fn:index-of` under the codepoint collation. Nothing if the items must be
    /// gone through, as they are the first time.
    pub(super) fn find(&self, values: &Sequence, wanted: &Item, budget: &WorkBudget) -> Result<Option<Sequence>> {
        if values.len() < MIN_LENGTH {
            return Ok(None);
        }
        let Some(identity) = values.identity() else { return Ok(None) };
        let mut entries = self.0.borrow_mut();
        let Some(place) = entries.iter().position(|(known, _)| *known == identity) else {
            entries.retain(|(known, _)| !known.is_empty());
            if entries.len() == CAPACITY {
                entries.remove(0);
            }
            entries.push((identity, None));
            return Ok(None);
        };
        let Some((_, index)) = entries.get_mut(place) else { return Ok(None) };
        let index = match index {
            Some(index) => index,
            None => index.insert(ValuePlaces::new(values, budget)?),
        };
        let Some(wanted) = value_of(wanted, budget)? else { return Ok(None) };
        budget.spend(1 + atomic_cost(&wanted))?;
        let Some(found) = index.of(&wanted) else { return Ok(None) };
        budget.spend_items(found.len())?;
        Ok(Some(found.iter().map(|place| Item::Atomic(AtomicValue::from(*place))).collect()))
    }
}

/// The last nodes whose preceding siblings were counted, with the test that they satisfy
/// and their number: one for each test and parent, as numbers can have several levels.
pub(crate) type Counted = RefCell<Vec<(Node, NodeTest, usize)>>;

impl Evaluator<'_> {
    /// `count(preceding-sibling::T)`: usually every sibling is asked in turn, so that the
    /// number for the one before is known.
    #[inline(never)]
    pub(super) fn count_preceding(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<Option<usize>> {
        let IrKind::Step { axis: Axis::PrecedingSibling, test, predicates, .. } = &ir.kind else { return Ok(None) };
        let Some(node) = focus.and_then(|f| f.item.as_node()).filter(|_| predicates.is_empty()) else {
            return Ok(None);
        };
        let counted = &self.env.documents.counted;
        let known = {
            let mut counted = counted.borrow_mut();
            let place = counted.iter().position(|(n, t, _)| *t == **test && n.parent() == node.parent());
            place.map(|place| counted.remove(place))
        };
        let mut count = 0;
        for sibling in node.axis_within(Axis::PrecedingSibling, self.env.budget)? {
            self.spend(1)?;
            if matches(test, Axis::PrecedingSibling, &sibling) {
                count += 1;
            }
            if let Some((_, _, before)) = known.as_ref().filter(|(n, ..)| *n == sibling) {
                count += before;
                break;
            }
        }
        self.check_length(count)?;
        let mut counted = counted.borrow_mut();
        if counted.len() >= CAPACITY {
            counted.remove(0);
        }
        counted.push((node.clone(), NodeTest::clone(test), count));
        Ok(Some(count))
    }

    /// Remembers a step that went through `scanned` nodes.
    pub(super) fn note_step(&self, key: Option<&StepKey>, node: &Node, axis: Axis, scanned: usize) {
        if let Some(key) = key.filter(|_| scanned >= MIN_LENGTH && self.stat.collation.is_none()) {
            let origin =
                if goes_beside(axis) { top_beside(node, axis).map(|(top, _)| top) } else { Some(node.clone()) };
            if let Some(origin) = origin {
                self.env.documents.steps.note(key.id, Origin::Node(origin));
            }
        }
    }

    /// The nodes that a step with a key reaches from `node` and that satisfy its first
    /// predicate, in document order, if the step was taken often enough from there. It
    /// is `None` too if the comparison is not one of strings or fails. With `any`, one of them
    /// is enough.
    #[inline(never)]
    pub(super) fn keyed_nodes(
        &mut self,
        key: &StepKey,
        node: &Node,
        axis: Axis,
        test: &NodeTest,
        predicates: &[Ir],
        any: bool,
    ) -> Result<Option<Found>> {
        let Some(predicate) = predicates.first() else { return Ok(None) };
        let (top, down, place) = if goes_beside(axis) {
            let Some((top, down)) = top_beside(node, axis).filter(|_| !self.may_read()) else { return Ok(None) };
            (top, down, Some(Beside { node, axis, any: any && predicates.len() == 1 }))
        } else {
            (node.clone(), axis, None)
        };
        let origin = Origin::Node(top.clone());
        self.find_by(key, &origin, predicate, place, |ev, operands| {
            let candidates = top.axis_within(down, ev.env.budget)?.map(Item::Node);
            let fits = |candidate: &Item| candidate.as_node().is_some_and(|node| matches(test, down, node));
            ev.keyed(candidates, fits, key, operands)
        })
    }

    /// The same for a step from a variable or the like that is one node, if there are no other
    /// predicates.
    pub(super) fn nodes_of_step(&mut self, start: &Ir, step: &Ir, focus: Option<&Focus>) -> Result<Option<Found>> {
        let IrKind::Step { axis, test, predicates, key: Some(key) } = &step.kind else { return Ok(None) };
        let is_cheap = matches!(
            start.kind,
            IrKind::LocalVar { .. } | IrKind::ExternalVar { .. } | IrKind::Root | IrKind::ContextItem
        );
        if predicates.len() != 1 || !is_cheap || self.may_read() {
            return Ok(None);
        }
        match self.eval(start, focus)?.as_slice() {
            [Item::Node(node)] => self.keyed_nodes(key, node, *axis, test, predicates, false),
            _ => Ok(None),
        }
    }

    /// Where a path or variable starts: `None` if that is neither a node nor a sequence that
    /// can be recognized. Looking at a variable takes a step if it is `counted`.
    fn start_of(&mut self, ir: &Ir, focus: Option<&Focus>, counted: bool) -> Result<Option<Origin>> {
        let mut head = ir;
        let mut steps = Vec::new();
        let mut is_entry = false;
        loop {
            head = match &head.kind {
                IrKind::Path { lhs, rhs } => {
                    steps.push(&**rhs);
                    lhs
                }
                // What a lookup finds in a map is as much the same each time as the map.
                IrKind::Lookup { base: Some(base), key } if is_constant(key) => {
                    is_entry = true;
                    base
                }
                _ => break,
            };
        }
        let context = || focus.and_then(|f| f.item.as_node()).cloned();
        let start = match &head.kind {
            IrKind::Root => context().map(|node| node.root()),
            IrKind::ContextItem => context(),
            IrKind::Step { .. } => {
                steps.push(head);
                context()
            }
            _ => {
                let is_variable = matches!(head.kind, IrKind::LocalVar { .. } | IrKind::ExternalVar { .. });
                let is_free = is_variable && !counted;
                let value = if is_free { self.eval_inner(head, focus)? } else { self.eval(head, focus)? };
                match value.as_slice() {
                    [Item::Node(node)] if !is_entry => Some(node.clone()),
                    [item] => {
                        let map = item.identity().map(|map| Origin::Entry(map, count_of(item)));
                        return Ok(map.map(|map| Origin::Path(Box::new(map))));
                    }
                    _ => return Ok(value.identity().map(|items| Origin::Path(Box::new(Origin::Items(items))))),
                }
            }
        };
        let Some(mut node) = start else { return Ok(None) };
        // `../a` starts at the same place for all siblings.
        while let Some(IrKind::Step { axis: Axis::Parent, test, predicates, .. }) = steps.pop().map(|s| &s.kind) {
            if !predicates.is_empty() {
                break;
            }
            let Some(parent) = node.parent().filter(|parent| matches(test, Axis::Parent, parent)) else {
                return Ok(None);
            };
            node = parent;
        }
        Ok(Some(Origin::Path(Box::new(Origin::Node(node)))))
    }

    /// Where `lhs/rhs` starts if one index can have the nodes of the whole path.
    #[inline(never)]
    pub(super) fn origin_of_path(&mut self, lhs: &Ir, rhs: &Ir, focus: Option<&Focus>) -> Result<Option<Known>> {
        let IrKind::Step { key: Some(key), .. } = &rhs.kind else { return Ok(None) };
        if !key.whole || self.may_read() || self.stat.collation.is_some() {
            return Ok(None);
        }
        Ok(self.start_of(lhs, focus, true)?.map(|origin| (*key, origin)))
    }

    /// The nodes of the path `lhs/rhs` in document order, if there is an index for it.
    #[inline(never)]
    pub(super) fn nodes_of_path(
        &mut self,
        (key, origin): &Known,
        lhs: &Ir,
        rhs: &Ir,
        focus: Option<&Focus>,
    ) -> Result<Option<Found>> {
        let IrKind::Step { axis, test, predicates, .. } = &rhs.kind else { return Ok(None) };
        let Some((predicate, others)) = predicates.split_first() else { return Ok(None) };
        let found = self.find_by(key, origin, predicate, None, |ev, operands| {
            let contexts = ev.eval(lhs, focus)?;
            let mut nodes = Vec::new();
            for context in contexts.iter() {
                let Some(context) = context.as_node() else { return Ok(Keyed::unsuitable()) };
                for node in context.axis_within(*axis, ev.env.budget)? {
                    ev.spend(1)?;
                    if matches(test, *axis, &node) {
                        nodes.push(node);
                    }
                }
                ev.check_length(nodes.len())?;
            }
            nodes.sort_unstable();
            nodes.dedup();
            ev.keyed(nodes.into_iter().map(Item::Node), |_| true, key, operands)
        })?;
        let Some(mut found) = found else { return Ok(None) };
        if !others.iter().all(position_independent) {
            found.places = self.places_by_parent(&found.keyed, found.places, others)?;
        } else if !others.is_empty() {
            let mut kept = Vec::new();
            for place in found.places.by_ref() {
                let Some(Item::Node(node)) = found.keyed.items.get(place as usize).cloned() else { continue };
                if self.selected(&node, others)? {
                    kept.push(place);
                }
            }
            found.places = Places::sorted(kept);
        }
        Ok(Some(found))
    }

    /// Selects nodes that were found below many nodes with predicates that count the children of each of them, such as
    /// `//a[@b = $c][1]`.
    fn places_by_parent(&mut self, keyed: &Keyed, found: Places, predicates: &[Ir]) -> Result<Places> {
        let node_at = |place: u32| keyed.items.get(place as usize).and_then(Item::as_node);
        let mut nodes: Vec<(Option<Node>, u32)> =
            found.map(|place| (node_at(place).and_then(|node| node.parent()), place)).collect();
        self.spend(nodes.len())?;
        // They are in the order of the document, and stay so below each parent.
        nodes.sort_by(|(a, _), (b, _)| a.cmp(b));
        let mut kept = Vec::new();
        for siblings in nodes.chunk_by(|(a, _), (b, _)| a == b) {
            let mut items: Vec<Item> =
                siblings.iter().filter_map(|(_, place)| node_at(*place)).cloned().map(Item::Node).collect();
            for predicate in predicates {
                items = self.apply_predicate(items, predicate)?;
            }
            let mut selected = items.iter().filter_map(Item::as_node).peekable();
            kept.extend(siblings.iter().map(|(_, place)| *place).filter(|place| {
                let is_next = selected.peek().is_some_and(|node| node_at(*place) == Some(*node));
                is_next && selected.next().is_some()
            }));
        }
        kept.sort_unstable();
        Ok(Places::sorted(kept))
    }

    /// The value of an expression that depends on nothing but the place where its path starts.
    /// It is kept from the second time on, if it was work.
    #[inline(never)]
    pub(super) fn kept(&mut self, query: &QueryIr, focus: Option<&Focus>) -> Result<Sequence> {
        let QueryIr::Kept { id, start, variables, expr, free } = query else { return Ok(Sequence::empty()) };
        let (id, extra) = (*id, usize::from(!free));
        if self.may_read() {
            self.spend(extra)?;
            return self.eval_inner(expr, focus);
        }
        if !variables.is_empty() && self.env.documents.kept.passes(id) {
            self.spend(extra)?;
            return self.eval_inner(expr, focus);
        }
        if matches!(start.kind, IrKind::LocalVar { .. } | IrKind::ExternalVar { .. }) {
            self.spend(extra)?;
        }
        let mut origin = None;
        if self.can_look(id, variables) {
            let Some((known, walked)) = self.start_of_kept(start, variables, focus)? else {
                self.spend(extra)?;
                return self.eval_inner(expr, focus);
            };
            if let Some(Progress::Value(value)) = self.env.documents.kept.find(id, &known) {
                self.spend(walked + 1)?;
                self.env.documents.kept.misses.borrow_mut().remove(&id);
                return Ok(value);
            }
            self.env.documents.kept.count_miss(id);
            origin = Some(known);
        }
        let (before, asked) = (self.env.budget.spent(), self.env.documents.kept.variables.get());
        self.spend(extra)?;
        let value = self.eval_inner(expr, focus)?;
        // The variable of a loop is another start each time, and so can be a parent.
        let least = if matches!(start.kind, IrKind::Root | IrKind::ExternalVar { .. }) { 2 } else { MIN_LENGTH as u64 };
        let steps = self.env.budget.spent() - before;
        if steps >= least {
            let origin = match origin {
                None if self.env.documents.kept.variables.get() != asked => {
                    self.start_of_kept(start, variables, focus)?.map(|(origin, _)| origin)
                }
                origin => origin,
            };
            let Some(origin) = origin else { return Ok(value) };
            self.env.documents.kept.note(id, origin, |known| match known {
                Some(_) => Progress::Value(value.clone()),
                None => Progress::Work(steps),
            });
        }
        Ok(value)
    }

    /// Whether the variables of an expression can be looked at. The value of a global one may still have to be found: that
    /// can be work or an error, so an evaluation of the expression has to need it first.
    fn can_look(&self, id: u64, variables: &[Ir]) -> bool {
        !variables.iter().any(|ir| matches!(ir.kind, IrKind::ExternalVar { .. })) || self.env.documents.kept.knows(id)
    }

    /// Where an expression starts whose value is kept, with its variables, and how many nodes were on the way.
    fn start_of_kept(
        &mut self,
        start: &Ir,
        variables: &[Ir],
        focus: Option<&Focus>,
    ) -> Result<Option<(Origin, usize)>> {
        let Some((origin, walked)) = self.start_without_variables(start, focus)? else { return Ok(None) };
        if variables.is_empty() {
            return Ok(Some((origin, walked)));
        }
        let mut values = Vec::with_capacity(variables.len());
        for variable in variables {
            let value = match self.eval_inner(variable, focus) {
                Err(e) if e.category() == ErrorCategory::Limit => return Err(e),
                value => value.ok().as_ref().and_then(Fixed::new),
            };
            let Some(value) = value else { return Ok(None) };
            values.push(value);
        }
        Ok(Some((Origin::With(Box::new(origin), values), walked)))
    }

    fn start_without_variables(&mut self, start: &Ir, focus: Option<&Focus>) -> Result<Option<(Origin, usize)>> {
        let IrKind::Step { axis: axis @ (Axis::Ancestor | Axis::AncestorOrSelf), test, predicates, .. } = &start.kind
        else {
            return Ok(self.start_of(start, focus, false)?.map(|origin| (origin, 0)));
        };
        // `ancestor::x` is a start if there is only one, and `ancestor::x[2]` anyway.
        let place = predicates.first().map(super::path::constant_position);
        let mut next = focus.and_then(|f| f.item.as_node()).cloned();
        if *axis == Axis::Ancestor {
            next = next.and_then(|node| node.parent());
        }
        let (mut walked, mut count, mut found) = (0, 0, None);
        while let Some(node) = next {
            walked += 1;
            next = node.parent();
            if super::path::matches(test, *axis, &node) {
                count += 1;
                match place {
                    None if count > 1 => return Ok(None),
                    Some(Some(Some(wanted))) if count < wanted => {}
                    Some(Some(Some(_))) => {
                        found = Some(node);
                        break;
                    }
                    Some(_) => return Ok(None),
                    None => found = Some(node),
                }
            }
        }
        Ok(found.map(|node| (Origin::Path(Box::new(Origin::Node(node))), walked)))
    }

    /// The value of such an expression if it is known, or if its first items were asked for so often that it is
    /// better to have all of them.
    pub(super) fn known_value(&mut self, query: &QueryIr, focus: Option<&Focus>) -> Result<Option<Sequence>> {
        let QueryIr::Kept { id, start, variables, .. } = query else { return Ok(None) };
        if self.may_read() || !self.can_look(*id, variables) {
            return Ok(None);
        }
        let Some((origin, walked)) = self.start_of_kept(start, variables, focus)? else { return Ok(None) };
        match self.env.documents.kept.find(*id, &origin) {
            Some(Progress::Value(value)) => self.spend(walked).map(|()| Some(value)),
            Some(Progress::Work(steps)) if steps >= size_of(&origin) => match self.kept(query, focus) {
                Ok(value) => Ok(Some(value)),
                Err(e) if e.category() == ErrorCategory::Limit => Err(e),
                Err(_) => {
                    self.env.documents.kept.note(*id, origin, |_| Progress::Error);
                    Ok(None)
                }
            },
            _ => Ok(None),
        }
    }

    /// Adds the steps that a part of such an expression has taken, before which global variables were looked at `asked` times.
    fn note_part(&mut self, query: &QueryIr, focus: Option<&Focus>, steps: u64, asked: u64) -> Result<()> {
        let QueryIr::Kept { id, start, variables, .. } = query else { return Ok(()) };
        let can_look = asked != self.env.documents.kept.variables.get() || self.can_look(*id, variables);
        if steps < MIN_LENGTH as u64 || self.may_read() || !can_look {
            return Ok(());
        }
        if let Some((origin, _)) = self.start_of_kept(start, variables, focus)? {
            self.env.documents.kept.note(*id, origin, |known| match known {
                Some(Progress::Work(before)) => Progress::Work(before.saturating_add(steps)),
                Some(other) => other.clone(),
                None => Progress::Work(steps),
            });
        }
        Ok(())
    }

    /// The first items of such an expression, as long as its value is not known.
    #[inline(never)]
    pub(super) fn first_kept(
        &mut self,
        query: &QueryIr,
        focus: Option<&Focus>,
        limit: usize,
    ) -> Result<Option<Vec<Item>>> {
        let QueryIr::Kept { expr, .. } = query else { return Ok(None) };
        if self.known_value(query, focus)?.is_some() {
            return Ok(None);
        }
        let (before, asked) = (self.env.budget.spent(), self.env.documents.kept.variables.get());
        let items = self.first_items(expr, focus, limit)?;
        if items.is_some() {
            self.note_part(query, focus, self.env.budget.spent() - before, asked)?;
        }
        Ok(items)
    }

    /// Visits the items of such an expression one by one.
    #[inline(never)]
    pub(super) fn visit_kept(
        &mut self,
        query: &QueryIr,
        focus: Option<&Focus>,
        stop: &mut dyn FnMut(&mut Self, Item) -> Result<bool>,
    ) -> Result<bool> {
        let QueryIr::Kept { expr, .. } = query else { return Ok(false) };
        if let Some(value) = self.known_value(query, focus)? {
            self.spend(1)?;
            for item in value.iter() {
                if stop(self, item.clone())? {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        // What is done with the items does not count.
        let (before, asked) = (self.env.budget.spent(), self.env.documents.kept.variables.get());
        let mut others = 0;
        let stopped = self.visit_streamed(expr, focus, &mut |ev, item| {
            let start = ev.env.budget.spent();
            let result = stop(ev, item);
            others += ev.env.budget.spent() - start;
            result
        })?;
        self.note_part(query, focus, self.env.budget.spent() - before - others, asked)?;
        Ok(stopped)
    }

    /// Remembers work with a key, if it was more than that for a few nodes.
    pub(super) fn note_work(&self, known: Option<Known>, steps: u64) {
        if let Some((key, origin)) = known.filter(|_| steps >= MIN_LENGTH as u64) {
            self.env.documents.steps.note(key.id, origin);
        }
    }

    /// What a lookup finds in the input of a loop, if there is an index, and else what
    /// [`note_work`](Self::note_work) needs.
    #[inline(never)]
    pub(super) fn find_input(
        &mut self,
        lookup: Option<&Lookup>,
        input: &Ir,
        focus: Option<&Focus>,
    ) -> Result<(Option<Found>, Option<Known>)> {
        let lookup = lookup.filter(|_| !self.may_read() && self.stat.collation.is_none());
        let Some(Lookup { key, first, second }) = lookup else { return Ok((None, None)) };
        let operands = Operands {
            first: (&first.own, &first.other),
            second: second.as_ref().map(|sides| (&sides.own, &sides.other)),
        };
        let Some(origin) = self.start_of(input, focus, true)? else { return Ok((None, None)) };
        let found = self.find(key, &origin, &operands, focus, None, |ev| {
            let items = ev.eval(input, focus)?;
            ev.keyed(items.iter().cloned(), |_| true, key, &operands)
        })?;
        Ok((found, Some((*key, origin))))
    }

    /// Visits what a lookup found, with the places counted from 1, until `visit` returns true.
    /// Returns whether it did.
    pub(super) fn visit_found(
        &mut self,
        found: Found,
        visit: &mut dyn FnMut(&mut Self, Item, i64) -> Result<bool>,
    ) -> Result<bool> {
        for place in found.places {
            let Some(item) = found.keyed.items.get(place as usize) else { continue };
            if visit(self, item.clone(), i64::from(place) + 1)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `$nodes[predicate]` with an index, if it is worth one. A hint without an index leaves
    /// the items as they are.
    pub(super) fn keyed_items(
        &mut self,
        base: &Ir,
        predicate: &Ir,
        key: Option<&StepKey>,
        focus: Option<&Focus>,
    ) -> Result<Option<Filtered>> {
        let is_hint = matches!(predicate.kind, IrKind::Hint(_));
        // The content of nodes that are being read is not there for an index.
        let key = key.filter(|_| !self.may_read() && self.stat.collation.is_none());
        let Some(key) = key else {
            return if is_hint { self.eval(base, focus).map(|all| Some(Filtered::All(all))) } else { Ok(None) };
        };
        if matches!(base.kind, IrKind::Lookup { .. }) {
            if let Some(origin) = self.start_of(base, focus, true)? {
                let found = self.find_by(key, &origin, predicate, None, |ev, operands| {
                    let items = ev.eval(base, focus)?;
                    if items.len() < MIN_LENGTH {
                        return Ok(Keyed::unsuitable());
                    }
                    ev.keyed(items.iter().cloned(), |_| true, key, operands)
                })?;
                if let Some(found) = found {
                    return Ok(Some(Filtered::Found(found)));
                }
                self.env.documents.steps.note(key.id, origin);
            }
            return if is_hint { self.eval(base, focus).map(|all| Some(Filtered::All(all))) } else { Ok(None) };
        }
        let items = self.eval(base, focus)?;
        if let Some(identity) = items.identity().filter(|_| items.len() >= MIN_LENGTH) {
            let origin = Origin::Items(identity);
            let candidates = || items.iter().cloned();
            let build = |ev: &mut Self, operands: &Operands<'_>| ev.keyed(candidates(), |_| true, key, operands);
            if let Some(found) = self.find_by(key, &origin, predicate, None, build)? {
                return Ok(Some(Filtered::Found(found)));
            }
            self.env.documents.steps.note(key.id, origin);
        }
        Ok(is_hint.then_some(Filtered::All(items)))
    }

    #[inline(never)]
    pub(super) fn all_filtered(&self, items: Filtered) -> Result<Sequence> {
        Ok(match items {
            Filtered::All(items) => items,
            Filtered::Found(found) => {
                self.spend(found.most())?;
                found.collect()
            }
        })
    }

    /// The items from `origin` that satisfy the predicate with the key. The index is the
    /// result of `build`.
    fn find_by(
        &mut self,
        key: &StepKey,
        origin: &Origin,
        predicate: &Ir,
        beside: Option<Beside<'_>>,
        build: impl FnOnce(&mut Self, &Operands<'_>) -> Result<Keyed>,
    ) -> Result<Option<Found>> {
        let Some(operands) = Operands::of_predicate(key, predicate) else { return Ok(None) };
        self.find(key, origin, &operands, None, beside, |ev| build(ev, &operands))
    }

    /// The places of the items from `origin` whose keys satisfy the comparisons. The values
    /// have the focus. Of the nodes around one, only those on an axis count.
    pub(super) fn find(
        &mut self,
        key: &StepKey,
        origin: &Origin,
        operands: &Operands<'_>,
        focus: Option<&Focus>,
        beside: Option<Beside<'_>>,
        build: impl FnOnce(&mut Self) -> Result<Keyed>,
    ) -> Result<Option<Found>> {
        let documents = self.env.documents;
        let known = {
            let entries = documents.steps.0.borrow();
            let Some(step) = entries.iter().find(|s| s.id == key.id && s.origin == *origin) else { return Ok(None) };
            if step.repetitions < REPETITIONS {
                return Ok(None);
            }
            step.keyed.clone()
        };
        let keyed = match known {
            Some(keyed) => keyed,
            None => {
                let keyed = Rc::new(build(self)?);
                let mut entries = documents.steps.0.borrow_mut();
                if let Some(step) = entries.iter_mut().find(|s| s.id == key.id && s.origin == *origin) {
                    step.keyed = Some(Rc::clone(&keyed));
                }
                keyed
            }
        };
        let Some((first, second)) = &keyed.keys else { return Ok(None) };
        let window = match beside.map(|beside| beside.window(&keyed)) {
            Some(None) => return Ok(None),
            window => window.flatten(),
        };
        let Some(values) = self.values(&key.first, operands.first.1, focus)? else { return Ok(None) };
        self.spend(values.len())?;
        let places = match (key.second, second, operands.second) {
            (Some(bound), Some(second), Some((_, other))) if bound.op == ComparisonOp::Eq => {
                let Some(others) = self.values(&bound, other, focus)? else { return Ok(None) };
                self.spend(others.len())?;
                let Some(mut places) = self.equal(first, &key.first, &values, window.as_ref())? else {
                    return Ok(None);
                };
                let Some(mut more) = self.equal(second, &bound, &others, window.as_ref())? else { return Ok(None) };
                places.append(&mut more);
                self.spend(places.len())?;
                Places::sorted(places)
            }
            (Some(bound), Some(second), Some((_, other))) => {
                let Some(others) = self.values(&bound, other, focus)? else { return Ok(None) };
                let budget = self.env.budget;
                let Some(first) = first.within(key.first.op, &values, key.first.single, budget)? else {
                    return Ok(None);
                };
                let Some(second) = second.within(bound.op, &others, bound.single, budget)? else { return Ok(None) };
                self.in_both(&keyed, &first, &second, bound.op)?
            }
            _ if key.first.op == ComparisonOp::Eq => {
                let Some(places) = self.equal(first, &key.first, &values, window.as_ref())? else { return Ok(None) };
                self.spend(places.len())?;
                Places::sorted(places)
            }
            _ => match first.within(key.first.op, &values, key.first.single, self.env.budget)? {
                Some(parts) => Places::of_parts(parts, keyed.items.len(), self.env.budget)?,
                None => return Ok(None),
            },
        };
        Ok(Some(Found { keyed, places }))
    }

    /// The values that keys are compared with. An error is for the evaluation without the
    /// index to raise.
    fn values(&mut self, bound: &Bound, other: &Ir, focus: Option<&Focus>) -> Result<Option<Atoms>> {
        match self.eval(other, focus).and_then(|v| self.atomize(&v)) {
            Err(e) if e.category() == ErrorCategory::Limit => Err(e),
            Err(_) => Ok(None),
            Ok(values) => {
                let fits = (!bound.single || values.len() <= 1) && !(bound.compatible && values.iter().any(is_boolean));
                Ok(fits.then_some(values))
            }
        }
    }

    /// The places of the keys that are equal to one of the values.
    fn equal(
        &self,
        keys: &Keys,
        bound: &Bound,
        values: &[AtomicValue],
        window: Option<&Window>,
    ) -> Result<Option<Vec<u32>>> {
        let mut places = Vec::new();
        for value in values {
            for group in keys.groups() {
                match (group.find(ComparisonOp::Eq, value, bound.single, self.env.budget)?, window) {
                    (Some(Matches::Places(found)), None) => places.extend_from_slice(found),
                    (Some(Matches::Places(found)), Some(window)) => window.add(found, &mut places),
                    (Some(Matches::Keys(found)), None) => places.extend(found.places()),
                    (Some(Matches::Keys(found)), Some(window)) => window.add_each(found.places(), &mut places),
                    (None, _) => return Ok(None),
                }
            }
        }
        Ok(Some(places))
    }

    /// The places of the nodes within both bounds, which may be for keys of several kinds.
    fn in_both(&self, keyed: &Keyed, first: &[Ordered], second: &[Ordered], op: ComparisonOp) -> Result<Places> {
        let budget = self.env.budget;
        let mut places = Vec::new();
        for first in first {
            for second in second {
                let known = keyed.trees.borrow().iter().find(|tree| tree.fits(first, second)).cloned();
                let tree = match known {
                    Some(tree) => tree,
                    None => {
                        let above = matches!(op, ComparisonOp::Gt | ComparisonOp::Ge);
                        let tree = Rc::new(Tree::new(first, second, keyed.items.len(), above, budget)?);
                        keyed.trees.borrow_mut().push(Rc::clone(&tree));
                        tree
                    }
                };
                places.append(&mut tree.find(first, second, budget)?);
            }
        }
        Ok(Places::sorted(places))
    }

    /// The index of the candidates that fit.
    pub(super) fn keyed(
        &mut self,
        candidates: impl Iterator<Item = Item>,
        fits: impl Fn(&Item) -> bool,
        key: &StepKey,
        operands: &Operands<'_>,
    ) -> Result<Keyed> {
        let mut items = Vec::new();
        let (mut first, mut second) = (Collected::default(), Collected::default());
        for candidate in candidates {
            self.spend(1)?;
            if !fits(&candidate) {
                continue;
            }
            let Ok(place) = u32::try_from(items.len()) else { return Ok(Keyed::unsuitable()) };
            let focus = Focus { item: candidate.clone(), position: 1, size: 1 };
            if !self.collect(&mut first, &key.first, operands.first.0, &focus, place)? {
                return Ok(Keyed::unsuitable());
            }
            if let (Some(bound), Some((own, _))) = (&key.second, operands.second) {
                if !self.collect(&mut second, bound, own, &focus, place)? {
                    return Ok(Keyed::unsuitable());
                }
            }
            items.push(candidate);
            self.check_length(items.len())?;
        }
        let (zone, budget) = (self.env.implicit_timezone, self.env.budget);
        let second = match key.second {
            Some(bound) => Some(second.finish(bound.op == ComparisonOp::Eq, zone, budget)?),
            None => None,
        };
        let first = first.finish(key.first.op == ComparisonOp::Eq, zone, budget)?;
        Ok(Keyed { items, keys: Some((first, second)), trees: RefCell::default() })
    }

    /// Adds the keys of a node. Returns whether they are suitable.
    fn collect(&mut self, keys: &mut Collected, bound: &Bound, own: &Ir, focus: &Focus, place: u32) -> Result<bool> {
        let values = match self.eval(own, Some(focus)).and_then(|v| self.atomize(&v)) {
            Err(e) if e.category() == ErrorCategory::Limit => return Err(e),
            Err(_) => return Ok(false),
            Ok(values) => values,
        };
        if bound.single && values.len() > 1 {
            return Ok(false);
        }
        for value in &values {
            self.env.budget.spend(1 + atomic_cost(value))?;
            if bound.compatible && is_boolean(value) || !keys.add(value, place) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// What was found for a list does not outlive it, except until the next one.
    #[test]
    fn indexes_of_lists_that_are_gone() {
        let list = || (0..100_i64).map(|i| Item::from(AtomicValue::from(i))).collect::<Sequence>();
        let (steps, kept) = (Steps::default(), KeptValues::default());
        let first = list();
        for _ in 0..20 {
            let other = list();
            for values in [&first, &other] {
                let origin = Origin::Items(values.identity().unwrap());
                steps.note(1, origin.clone());
                kept.note(1, Origin::Path(Box::new(origin)), |_| Progress::Work(100));
            }
        }
        assert_eq!(steps.0.borrow().len(), 2);
        assert_eq!(kept.entries.borrow().len(), 2);
    }
}
