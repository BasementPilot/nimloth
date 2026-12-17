//! Indexes for `=` with a long operand, as in `$all[not(. = $some)]`, which would
//! otherwise look at every item of `$some` for every item of `$all`.
//!
//! An index only exists for integers, or strings (with untyped values and URIs) under the
//! codepoint collation, and is not used when a comparison could fail. The result is
//! therefore that of the comparison of all pairs (XPath 3.1 §3.7.2).

use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use pegnix_xdm::atomic::cast_from_str;
use pegnix_xdm::budget::atomic_cost;
use pegnix_xdm::node::Axis;
use pegnix_xdm::types::KindTest;
use pegnix_xdm::{
    AtomicType, AtomicValue, ErrorCategory, Integer, Item, Node, Result, Sequence, SequenceIdentity, WorkBudget,
};

use super::path::matches;
use super::{Evaluator, Focus};
use crate::ast::NodeTest;
use crate::compile::ir::{Ir, IrKind, Lookup, StepKey};

/// Shorter sequences are gone through.
pub(super) const MIN_LENGTH: usize = 16;

/// How many sequences are remembered.
const CAPACITY: usize = 8;

/// How many steps, paths and loops are remembered.
const STEPS: usize = 16;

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
    /// With the doubles if all of the strings are untyped.
    Strings(HashSet<Arc<str>>, Option<Doubles>),
    /// The comparison depends on the types.
    Unsuitable,
}

impl Index {
    fn new(values: &Sequence, budget: &WorkBudget) -> Result<Index> {
        let mut integers = HashSet::new();
        let mut strings = HashSet::new();
        let mut untyped = true;
        for item in values.iter() {
            budget.spend(1)?;
            let value = match item {
                Item::Atomic(value) => value.plain().clone(),
                // Nodes do not change, and these have no type.
                Item::Node(node) if !node.document().is_typed() => node.untyped_value_within(budget)?,
                _ => return Ok(Index::Unsuitable),
            };
            budget.spend(atomic_cost(&value))?;
            untyped &= matches!(value, AtomicValue::UntypedAtomic(_));
            match value {
                AtomicValue::Integer(i, _) => integers.insert(i),
                AtomicValue::String(s, _) | AtomicValue::UntypedAtomic(s) | AtomicValue::AnyUri(s) => strings.insert(s),
                _ => return Ok(Index::Unsuitable),
            };
            if !integers.is_empty() && !strings.is_empty() {
                return Ok(Index::Unsuitable);
            }
        }
        Ok(if strings.is_empty() {
            Index::Integers(integers, Doubles::new())
        } else {
            Index::Strings(strings, untyped.then(Doubles::new))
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
                (Index::Strings(known, Some(doubles)), number) if number.is_numeric() => {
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
                    Index::Strings(known, _),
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
    /// must be compared: an index is only worth its price from the second time on.
    pub(crate) fn contains(
        &self,
        sequence: &Sequence,
        values: impl FnOnce() -> Result<Vec<AtomicValue>>,
        budget: &WorkBudget,
    ) -> Result<Option<bool>> {
        let Some(identity) = sequence.identity() else { return Ok(None) };
        let mut entries = self.0.borrow_mut();
        let Some(place) = entries.iter().position(|(known, _)| *known == identity) else {
            if entries.len() == CAPACITY {
                entries.remove(0);
            }
            entries.push((identity, None));
            return Ok(None);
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

/// The nodes that a step reaches from one node, by the strings of their keys.
#[derive(Debug)]
pub(super) struct Keyed {
    nodes: Vec<Node>,
    /// The places of nodes in `nodes`, in their order. Nothing if a key is not a string.
    places: Option<HashMap<Arc<str>, Vec<u32>>>,
    /// Whether all keys are untyped, so that they compare with numbers as doubles.
    untyped: bool,
    /// The places by these doubles: found when they are needed, and nothing if a key has none.
    numbers: OnceCell<Option<HashMap<u64, Vec<u32>>>>,
}

impl Keyed {
    fn new(nodes: Vec<Node>, places: Option<HashMap<Arc<str>, Vec<u32>>>, untyped: bool) -> Keyed {
        Keyed { nodes, places, untyped, numbers: OnceCell::new() }
    }

    /// The places of the nodes with a key that is equal to `number`, unless the index cannot tell.
    fn with_number(&self, number: &AtomicValue, budget: &WorkBudget) -> Result<Option<&[u32]>> {
        let Some(places) = self.places.as_ref().filter(|_| self.untyped && number.is_numeric()) else {
            return Ok(None);
        };
        if self.numbers.get().is_none() {
            budget.spend_items(places.len())?;
        }
        let numbers = self.numbers.get_or_init(|| {
            let mut numbers: HashMap<u64, Vec<u32>> = HashMap::new();
            for (key, places) in places {
                let number = cast_from_str(key, AtomicType::Double).ok()?.to_f64()?;
                if let Some(key) = double_key(number) {
                    numbers.entry(key).or_default().extend(places);
                }
            }
            for places in numbers.values_mut() {
                places.sort_unstable();
                places.dedup();
            }
            Some(numbers)
        });
        let Some(numbers) = numbers else { return Ok(None) };
        let key = number.to_f64().and_then(double_key);
        Ok(Some(key.and_then(|key| numbers.get(&key)).map_or(&[], Vec::as_slice)))
    }
}

/// What the nodes of an index are selected from.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Origin {
    /// By a step from the node.
    Node(Node),
    Items(SequenceIdentity),
    /// By a whole path that starts there.
    Path(Box<Origin>),
}

/// An index, and the places of the nodes that were looked up.
type Found = (Rc<Keyed>, Vec<u32>);

/// What an index is known by.
pub(super) type Known = (StepKey, Origin);

/// How often a step is taken from a node until there is an index for it.
const REPETITIONS: u32 = 3;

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
        match entries.iter_mut().find(|s| s.id == id && s.origin == origin) {
            Some(step) => step.repetitions += 1,
            None => {
                if entries.len() == STEPS {
                    // Steps from ever new nodes must not displace an index in use.
                    let oldest = entries.iter().position(|s| s.keyed.is_none()).unwrap_or(0);
                    entries.remove(oldest);
                }
                entries.push(Step { id, origin, repetitions: 1, keyed: None });
            }
        }
    }
}

/// The string of a value that compares as such with untyped values.
fn text(value: &AtomicValue) -> Option<&Arc<str>> {
    match value.plain() {
        AtomicValue::String(s, _) | AtomicValue::UntypedAtomic(s) | AtomicValue::AnyUri(s) => Some(s),
        _ => None,
    }
}

/// The last node whose preceding siblings were counted, with the test that they satisfy
/// and their number.
pub(crate) type Counted = RefCell<Option<(Node, NodeTest, usize)>>;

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
        let known = counted.borrow_mut().take().filter(|(_, t, _)| *t == **test);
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
        *counted.borrow_mut() = Some((node.clone(), NodeTest::clone(test), count));
        Ok(Some(count))
    }

    /// Remembers a step that went through `scanned` nodes.
    pub(super) fn note_step(&self, key: Option<&StepKey>, node: &Node, scanned: usize) {
        if let Some(key) = key.filter(|_| scanned >= MIN_LENGTH && self.stat.collation.is_none()) {
            self.env.documents.steps.note(key.id, Origin::Node(node.clone()));
        }
    }

    /// The nodes that a step with a key reaches from `node` and that satisfy its first
    /// predicate, in document order, if the step was taken often enough from there. It
    /// is `None` too if the comparison is not one of strings or fails.
    #[inline(never)]
    pub(super) fn keyed_nodes(
        &mut self,
        key: &StepKey,
        node: &Node,
        axis: Axis,
        test: &NodeTest,
        predicates: &[Ir],
    ) -> Result<Option<Vec<Node>>> {
        let Some(predicate) = predicates.first() else { return Ok(None) };
        let origin = Origin::Node(node.clone());
        self.find_by(key, &origin, predicate, |ev, own| {
            let candidates = node.axis_within(axis, ev.env.budget)?.map(Some);
            ev.keyed(candidates, |candidate| matches(test, axis, candidate), own)
        })
    }

    /// Where a path or variable starts: `None` if that is neither a node nor a sequence that
    /// can be recognized.
    fn start_of(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<Option<Origin>> {
        let mut head = ir;
        let mut steps = Vec::new();
        while let IrKind::Path { lhs, rhs } = &head.kind {
            steps.push(&**rhs);
            head = lhs;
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
                let value = self.eval(head, focus)?;
                match value.as_slice() {
                    [Item::Node(node)] => Some(node.clone()),
                    _ => return Ok(value.identity().map(|items| Origin::Path(Box::new(Origin::Items(items))))),
                }
            }
        };
        let Some(mut node) = start else { return Ok(None) };
        // `../a` starts at the same place for all siblings.
        while let Some(IrKind::Step { axis: Axis::Parent, test, predicates, .. }) = steps.pop().map(|s| &s.kind) {
            if !predicates.is_empty() || !matches!(**test, NodeTest::Kind(KindTest::AnyNode)) {
                break;
            }
            let Some(parent) = node.parent() else { return Ok(None) };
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
        Ok(self.start_of(lhs, focus)?.map(|origin| (*key, origin)))
    }

    /// The nodes of the path `lhs/rhs` in document order, if there is an index for it.
    #[inline(never)]
    pub(super) fn nodes_of_path(
        &mut self,
        (key, origin): &Known,
        lhs: &Ir,
        rhs: &Ir,
        focus: Option<&Focus>,
    ) -> Result<Option<Vec<Node>>> {
        let IrKind::Step { axis, test, predicates, .. } = &rhs.kind else { return Ok(None) };
        let Some((predicate, others)) = predicates.split_first() else { return Ok(None) };
        let found = self.find_by(key, origin, predicate, |ev, own| {
            let contexts = ev.eval(lhs, focus)?;
            let mut nodes = Vec::new();
            for context in contexts.iter() {
                let Some(context) = context.as_node() else { return Ok(Keyed::new(Vec::new(), None, false)) };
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
            ev.keyed(nodes.into_iter().map(Some), |_| true, own)
        })?;
        let Some(mut found) = found else { return Ok(None) };
        if !others.is_empty() {
            let mut kept = Vec::new();
            for node in found {
                if self.selected(&node, others)? {
                    kept.push(node);
                }
            }
            found = kept;
        }
        Ok(Some(found))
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
        let Some(Lookup { key, own, other }) = lookup else { return Ok((None, None)) };
        let Some(origin) = self.start_of(input, focus)? else { return Ok((None, None)) };
        let found = self.find(key, &origin, (own, other), focus, |ev, own| {
            let items = ev.eval(input, focus)?;
            ev.keyed(items.iter().map(|item| item.as_node().cloned()), |_| true, own)
        })?;
        Ok((found, Some((*key, origin))))
    }

    /// Visits what a lookup found, with the places counted from 1, until `visit` returns true.
    /// Returns whether it did.
    pub(super) fn visit_found(
        &mut self,
        (keyed, places): Found,
        visit: &mut dyn FnMut(&mut Self, Item, i64) -> Result<bool>,
    ) -> Result<bool> {
        for place in places {
            let Some(node) = keyed.nodes.get(place as usize) else { continue };
            if visit(self, Item::Node(node.clone()), i64::from(place) + 1)? {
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
    ) -> Result<Option<Sequence>> {
        let is_hint = matches!(predicate.kind, IrKind::Hint(_));
        // The content of nodes that are being read is not there for an index.
        let key = key.filter(|_| !self.may_read() && self.stat.collation.is_none());
        let Some(key) = key else { return if is_hint { self.eval(base, focus).map(Some) } else { Ok(None) } };
        let items = self.eval(base, focus)?;
        if let Some(identity) = items.identity().filter(|_| items.len() >= MIN_LENGTH) {
            let origin = Origin::Items(identity);
            let candidates = || items.iter().map(|item| item.as_node().cloned());
            if let Some(found) =
                self.find_by(key, &origin, predicate, |ev, own| ev.keyed(candidates(), |_| true, own))?
            {
                return Ok(Some(found.into_iter().map(Item::Node).collect()));
            }
            self.env.documents.steps.note(key.id, origin);
        }
        Ok(is_hint.then_some(items))
    }

    /// The nodes from `origin` that satisfy the predicate with the key. The index is the
    /// result of `build`, which gets the expression for the keys.
    fn find_by(
        &mut self,
        key: &StepKey,
        origin: &Origin,
        predicate: &Ir,
        build: impl FnOnce(&mut Self, &Ir) -> Result<Keyed>,
    ) -> Result<Option<Vec<Node>>> {
        let predicate = match &predicate.kind {
            IrKind::Hint(condition) => condition,
            _ => predicate,
        };
        let (a, b) = match &predicate.kind {
            IrKind::GeneralCompare(_, a, b) | IrKind::ValueCompare(_, a, b) => (&**a, &**b),
            _ => return Ok(None),
        };
        let operands = if key.swapped { (b, a) } else { (a, b) };
        let found = self.find(key, origin, operands, None, build)?;
        Ok(found.map(|(keyed, places)| {
            places.into_iter().filter_map(|place| keyed.nodes.get(place as usize).cloned()).collect()
        }))
    }

    /// The places of the nodes from `origin` whose key `own` is equal to `other`, which has
    /// the focus.
    fn find(
        &mut self,
        key: &StepKey,
        origin: &Origin,
        (own, other): (&Ir, &Ir),
        focus: Option<&Focus>,
        build: impl FnOnce(&mut Self, &Ir) -> Result<Keyed>,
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
                let keyed = Rc::new(build(self, own)?);
                let mut entries = documents.steps.0.borrow_mut();
                if let Some(step) = entries.iter_mut().find(|s| s.id == key.id && s.origin == *origin) {
                    step.keyed = Some(Rc::clone(&keyed));
                }
                keyed
            }
        };
        let Some(places) = &keyed.places else { return Ok(None) };
        // An error is for the evaluation without the index to raise.
        let values = match self.eval(other, focus).and_then(|v| self.atomize(&v)) {
            Err(e) if e.category() == ErrorCategory::Limit => return Err(e),
            Err(_) => return Ok(None),
            Ok(values) => values,
        };
        if key.single && values.len() > 1 {
            return Ok(None);
        }
        let mut found = Vec::new();
        for value in &values {
            match text(value) {
                Some(value) => found.extend(places.get(value).into_iter().flatten().copied()),
                // `eq` takes untyped values for strings, which are not comparable with numbers.
                None if key.single => return Ok(None),
                None => match keyed.with_number(value.plain(), self.env.budget)? {
                    Some(places) => found.extend_from_slice(places),
                    None => return Ok(None),
                },
            }
        }
        self.spend(values.len() + found.len())?;
        if values.len() > 1 {
            found.sort_unstable();
            found.dedup();
        }
        Ok(Some((keyed, found)))
    }

    /// The index of the candidates that fit. There is none if one of them is not a node.
    fn keyed(
        &mut self,
        candidates: impl Iterator<Item = Option<Node>>,
        fits: impl Fn(&Node) -> bool,
        own: &Ir,
    ) -> Result<Keyed> {
        let mut nodes = Vec::new();
        let mut places: HashMap<Arc<str>, Vec<u32>> = HashMap::new();
        let mut untyped = true;
        for candidate in candidates {
            self.spend(1)?;
            let Some(candidate) = candidate else { return Ok(Keyed::new(nodes, None, false)) };
            if !fits(&candidate) {
                continue;
            }
            let Ok(place) = u32::try_from(nodes.len()) else { return Ok(Keyed::new(nodes, None, false)) };
            let focus = Focus { item: Item::Node(candidate.clone()), position: 1, size: 1 };
            let values = match self.eval(own, Some(&focus)).and_then(|v| self.atomize(&v)) {
                Err(e) if e.category() == ErrorCategory::Limit => return Err(e),
                Err(_) => return Ok(Keyed::new(nodes, None, false)),
                Ok(values) => values,
            };
            for value in &values {
                self.env.budget.spend(1 + atomic_cost(value))?;
                untyped &= matches!(value.plain(), AtomicValue::UntypedAtomic(_));
                let Some(value) = text(value) else { return Ok(Keyed::new(nodes, None, false)) };
                let entry = places.entry(Arc::clone(value)).or_default();
                if entry.last() != Some(&place) {
                    entry.push(place);
                }
            }
            nodes.push(candidate);
            self.check_length(nodes.len())?;
        }
        Ok(Keyed::new(nodes, Some(places), untyped))
    }
}
