//! Matching patterns (§5.5.3). A node matches a pattern if the pattern, as
//! an expression, selects it from some node of its tree: its origin. Steps
//! are tested from the last one to the first.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use nimloth_xdm::node::Axis;
use nimloth_xdm::{Error, Item, Node, NodeKind, Result};
use nimloth_xpath::Focus;
use nimloth_xpath::ast::NodeTest;

use super::{Cx, Dynamic, Frame, Runtime, is_fatal};
use crate::ir::{Pattern, Predicate, Step, VarRef, Xp};
use crate::profile::ProfileKind;

/// Whether a path can start at a node. `None` is an imaginary node above a
/// root that is not a document: the axes `child-or-top` and so on, in the
/// first step only, select the root from there.
type Test<'a> = dyn Fn(Option<&Node>) -> Result<bool> + 'a;

/// Where a path can start.
struct Origin<'a> {
    test: &'a Test<'a>,
    /// Different if the same part of a pattern has another origin, see [`Matcher::fruitless`].
    number: u32,
    /// Whether a path can start somewhere in the tree. Otherwise that must be looked at for paths that go to the
    /// root first, or have their nodes from elsewhere.
    anywhere: bool,
    /// Stands for the test, if it only depends on the node: its address in the program.
    address: Option<usize>,
    /// Whether this is one single place, see [`Matcher::with_one_origin`].
    single: bool,
    /// What selects the places if they can be in other trees, for paths that have their nodes from elsewhere.
    places: Option<&'a Pattern>,
}

impl Origin<'_> {
    /// Whether the test is the same for all nodes that are tested.
    fn is_fixed(&self) -> bool {
        (self.number == 0 && self.anywhere) || self.address.is_some()
    }
}

/// The origin of a whole pattern: any node of the tree that `//` selects from its root.
const EVERYWHERE: Origin<'static> = Origin {
    test: &|place| Ok(place.is_none_or(is_descendant_or_top)),
    number: 0,
    anywhere: true,
    address: None,
    single: false,
    places: None,
};

fn is_descendant_or_top(node: &Node) -> bool {
    !matches!(node.kind(), NodeKind::Attribute | NodeKind::Namespace) || node.parent().is_none()
}

/// Up to so many places are tested without remembering them.
const FEW_TESTS: usize = 64;

/// What a step selects from a place.
struct Selected {
    /// Keeps the identity from being that of another node.
    place: Node,
    what: Selecting,
    nodes: Rc<Vec<Node>>,
}

/// What selects nodes from a place.
#[derive(PartialEq, Eq)]
enum Selecting {
    /// A step without its predicates.
    Step(Axis, NodeTest),
    /// A step or an expression in parentheses with the predicates at this address in the program. For the
    /// second, whether it starts above the place, which has no parent.
    Filtered(usize, bool),
    /// A node of the tree where what follows the path at this address in the program can start.
    Origin(usize),
    /// The pattern at this address, from any place of the tree that is an origin with this address.
    Anywhere(usize, Option<usize>),
    /// The pattern at this address, which starts at the root of the tree.
    Rooted(usize),
    /// The variable or function at this address, for a node of the tree.
    Given(usize),
}

type NodeId = (u64, u32, u32);
type ByPlace = HashMap<NodeId, Vec<Selected>>;

/// The nodes that a step without its predicates selects from one place, for the last
/// places and steps: every one of them is usually tested in turn.
///
/// What was used since there were too many nodes last time is in `recent`, the rest in `older`, which is
/// given up the next time. So the many children of a node stay there while their own content is processed.
#[derive(Default)]
pub(super) struct Siblings {
    recent: ByPlace,
    older: ByPlace,
    /// How many nodes and how many results are in `recent`, and of which trees.
    count: usize,
    results: usize,
    trees: HashSet<u64>,
}

/// How many nodes and how many results are remembered at least.
const REMEMBERED: usize = 1 << 15;
const FEW_RESULTS: usize = 8;
/// How many nodes are remembered at most while they belong to a few places. Many steps are tested in turn for
/// the children of one node then.
const MOST_REMEMBERED: usize = 1 << 22;
/// Of how many trees results are remembered, as each of them stays in memory for that.
const FEW_TREES: usize = 8;

impl Siblings {
    fn get(&mut self, place: &Node, is_same: impl Fn(&Selecting) -> bool) -> Option<Rc<Vec<Node>>> {
        let is_same = |s: &Selected| is_same(&s.what);
        let id = place.identity();
        if let Some(found) = self.recent.get(&id).and_then(|known| known.iter().find(|s| is_same(s))) {
            return Some(Rc::clone(&found.nodes));
        }
        let known = self.older.get_mut(&id)?;
        let found = known.swap_remove(known.iter().position(is_same)?);
        let nodes = Rc::clone(&found.nodes);
        self.add(found);
        Some(nodes)
    }

    fn add(&mut self, selected: Selected) {
        /// What an entry needs besides its nodes.
        const OVERHEAD: usize = 8;
        // The results for one long list of children are used in turn, whatever their size.
        let (tree, ..) = selected.place.identity();
        let too_many = self.trees.len() >= FEW_TREES && !self.trees.contains(&tree);
        let is_spread = self.recent.len() >= FEW_RESULTS || self.count >= MOST_REMEMBERED;
        if too_many || (self.count >= REMEMBERED && self.results >= FEW_RESULTS && is_spread) {
            self.older = std::mem::take(&mut self.recent);
            (self.count, self.results) = (0, 0);
            self.trees.clear();
        }
        self.trees.insert(tree);
        self.results += 1;
        self.count += selected.nodes.len() + OVERHEAD;
        self.recent.entry(selected.place.identity()).or_default().push(selected);
    }
}

/// What all parts of a pattern need.
struct Matcher<'a, 'f> {
    runtime: &'a Rc<Runtime>,
    frame: &'a Frame<'f>,
    dynamic: Rc<Dynamic>,
    /// The item that is tested, for `fn:current`.
    item: &'a Item,
    /// The steps to descendants, with the numbers of their origins, that cannot start at a node or above it.
    /// Without this, patterns such as `a//b//c//d` would take each way through the ancestors.
    fruitless: RefCell<HashSet<(usize, u32, NodeId)>>,
    /// How many places were tested for them, and how many origins have a number.
    tests: Cell<usize>,
    numbers: Cell<u32>,
}

impl Runtime {
    /// Whether an item matches a pattern. Errors mean that it does not.
    pub fn matches(self: &Rc<Self>, pattern: &Pattern, item: &Item, frame: &Frame) -> Result<bool> {
        if let Item::Node(node) = item {
            let mut steps = 1;
            if let Some(result) = simple(pattern, node, &mut steps) {
                self.budget().spend(steps)?;
                return Ok(result);
            }
        }
        self.budget().spend(1)?;
        let matcher = Matcher {
            runtime: self,
            frame,
            dynamic: Rc::clone(&self.blank),
            item,
            fruitless: RefCell::default(),
            tests: Cell::new(0),
            numbers: Cell::new(0),
        };
        let result = match (pattern, item) {
            (Pattern::Item(predicates), _) => matcher.all(predicates, item, 1, 1),
            (_, Item::Node(node)) => matcher.node(pattern, node, &EVERYWHERE),
            _ => Ok(false),
        };
        result.or_else(|error| self.no_match(pattern, error).map(|()| false))
    }

    /// An error in a pattern means that it does not match (§5.5.4). As that can hide a mistake, there is a warning,
    /// but only one for a pattern.
    #[cold]
    fn no_match(&self, pattern: &Pattern, error: Error) -> Result<()> {
        if is_fatal(&error) || (self.strict_variables && error.is_global()) {
            return Err(error);
        }
        let address = std::ptr::from_ref(pattern) as usize;
        if self.doubtful.borrow_mut().insert(address) {
            let error = match self.program.places.origin((ProfileKind::Pattern, address)) {
                Some(origin) => error.with_origin(&origin),
                None => error,
            };
            self.warn(format!("{}{error}", crate::PATTERN_ERROR));
        }
        Ok(())
    }
}

impl Matcher<'_, '_> {
    /// Whether a predicate holds for an item at a position.
    fn holds(&self, predicate: &Predicate, item: &Item, position: usize, size: usize) -> Result<bool> {
        let cx = Cx { focus: Some(Focus { item: item.clone(), position, size }), dynamic: Rc::clone(&self.dynamic) };
        let value = self.runtime.condition(&predicate.expression, &cx, self.frame, Some(self.item))?;
        if let [Item::Atomic(value)] = value.as_slice() {
            if value.is_numeric() {
                return Ok(value.to_position().is_some_and(|place| usize::try_from(place) == Ok(position)));
            }
        }
        value.effective_boolean_value()
    }

    fn all(&self, predicates: &[Predicate], item: &Item, position: usize, size: usize) -> Result<bool> {
        for predicate in predicates {
            if !self.holds(predicate, item, position, size)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn filter(&self, mut nodes: Vec<Node>, predicates: &[Predicate]) -> Result<Vec<Node>> {
        for predicate in predicates {
            let size = nodes.len();
            let mut kept = Vec::new();
            for (i, node) in nodes.into_iter().enumerate() {
                if self.holds(predicate, &Item::Node(node.clone()), i + 1, size)? {
                    kept.push(node);
                }
            }
            nodes = kept;
        }
        Ok(nodes)
    }

    /// The nodes from a place for which predicates hold that see positions. They are remembered if they are
    /// the same for all nodes that are tested. `shared` says that for what `select` yields.
    fn filtered(
        &self,
        predicates: &[Predicate],
        shared: bool,
        (place, node): (Option<&Node>, &Node),
        select: &dyn Fn() -> Result<Vec<Node>>,
    ) -> Result<Rc<Vec<Node>>> {
        if !shared || !predicates.iter().all(|p| p.shared) {
            return Ok(Rc::new(sorted(self.filter(select()?, predicates)?)));
        }
        let from = place.cloned().unwrap_or_else(|| node.root());
        let what = Selecting::Filtered(predicates.as_ptr() as usize, place.is_none());
        if let Some(nodes) = self.runtime.siblings.borrow_mut().get(&from, |other| *other == what) {
            return Ok(nodes);
        }
        let nodes = Rc::new(sorted(self.filter(select()?, predicates)?));
        self.runtime.siblings.borrow_mut().add(Selected { place: from, what, nodes: Rc::clone(&nodes) });
        Ok(nodes)
    }

    fn node(&self, pattern: &Pattern, node: &Node, origin: &Origin<'_>) -> Result<bool> {
        self.runtime.check_stack()?;
        match pattern {
            Pattern::Item(predicates) => self.all(predicates, &Item::Node(node.clone()), 1, 1),
            Pattern::Union(all) => {
                for pattern in all {
                    if self.node(pattern, node, origin)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            Pattern::Intersect(a, b) => self.with_one_origin(node, origin, (pattern, a), &|origin| {
                Ok(self.node(a, node, origin)? && self.node(b, node, origin)?)
            }),
            Pattern::Except(a, b) => self.with_one_origin(node, origin, (pattern, a), &|origin| {
                Ok(self.node(a, node, origin)? && !self.node(b, node, origin)?)
            }),
            Pattern::Root => {
                Ok(node.kind() == NodeKind::Document && node.parent().is_none() && self.has_origin(node, origin)?)
            }
            Pattern::Nodes(xp) => {
                Ok(self.given(xp, node)?.binary_search(node).is_ok() && self.has_origin(node, origin)?)
            }
            Pattern::Path(lhs, rhs) => {
                let test = |place: Option<&Node>| match place {
                    Some(place) => self.node(lhs, place, origin),
                    None => Ok(false),
                };
                let address = (origin.is_fixed() && is_shared(lhs)).then_some(std::ptr::from_ref(pattern) as usize);
                let number = origin.number;
                let starts = Starts::of(lhs);
                let places = (starts.at_root && !starts.at_place && !starts.mixed).then_some(&**lhs);
                self.node(rhs, node, &Origin { test: &test, number, anywhere: false, address, single: false, places })
            }
            Pattern::Step(step) => self.step(step, node, origin),
            Pattern::Filter(base, predicates) => {
                if !predicates.iter().any(|p| p.positional) {
                    return Ok(self.node(base, node, origin)? && self.all(predicates, &Item::Node(node.clone()), 1, 1)?);
                }
                let shared = is_shared(base);
                let selects = |from: Option<&Node>| -> Result<bool> {
                    let nodes = self.filtered(predicates, shared, (from, node), &|| self.in_order(base, from, node))?;
                    Ok(nodes.binary_search(node).is_ok())
                };
                let starts = Starts::of(base);
                if !starts.at_place && !starts.mixed {
                    return Ok(self.has_origin(node, origin)? && selects(Some(&node.root()))?);
                }
                let everywhere = starts.at_root || starts.mixed;
                if everywhere && origin.is_fixed() && is_shared(pattern) {
                    return Ok(self.selected_anywhere(pattern, node, origin)?.binary_search(node).is_ok());
                }
                self.any_place(node, everywhere, &mut |place| Ok((origin.test)(place)? && selects(place)?))
            }
        }
    }

    /// Whether a path can start at any node of a tree.
    fn has_origin(&self, node: &Node, origin: &Origin<'_>) -> Result<bool> {
        if origin.anywhere {
            return Ok(true);
        }
        let root = node.root();
        let what = origin.address.map(Selecting::Origin);
        if let Some(what) = &what {
            if let Some(found) = self.runtime.siblings.borrow_mut().get(&root, |other| other == what) {
                return Ok(!found.is_empty());
            }
        }
        let mut found = Vec::new();
        self.any_place(node, true, &mut |place| {
            let is_origin = (origin.test)(place)?;
            if is_origin {
                found.push(place.unwrap_or(&root).clone());
            }
            Ok(is_origin)
        })?;
        if let Some(places) = origin.places.filter(|_| found.is_empty()) {
            found.extend(self.select(places, None, node)?.into_iter().next());
        }
        let result = !found.is_empty();
        if let Some(what) = what {
            self.runtime.siblings.borrow_mut().add(Selected { place: root, what, nodes: Rc::new(found) });
        }
        Ok(result)
    }

    /// Whether a test succeeds for one of the places where a path to `node` can start: it and those above it, and with
    /// `everywhere` the rest of the tree.
    fn any_place(
        &self,
        node: &Node,
        everywhere: bool,
        test: &mut dyn FnMut(Option<&Node>) -> Result<bool>,
    ) -> Result<bool> {
        for place in origins(node) {
            if test(place.as_ref())? {
                return Ok(true);
            }
        }
        Ok(everywhere && self.any_place_in(&node.root(), test)?)
    }

    /// Whether a test succeeds for a node of a tree.
    fn any_place_in(&self, root: &Node, test: &mut dyn FnMut(Option<&Node>) -> Result<bool>) -> Result<bool> {
        let budget = self.runtime.budget();
        for place in root.axis_within(Axis::DescendantOrSelf, budget)? {
            budget.spend(1)?;
            for attribute in place.attributes() {
                if test(Some(&attribute))? {
                    return Ok(true);
                }
            }
            if test(Some(&place))? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The places from which a pattern could select a node, with `None` as in [`Test`], or nothing if that is not
    /// known. Some of them can be wrong.
    fn origins_for(&self, pattern: &Pattern, node: &Node) -> Result<Option<HashSet<Option<NodeId>>>> {
        let found = RefCell::new(HashSet::new());
        // With an answer that is always no, all ways to the node are taken.
        let test = |place: Option<&Node>| {
            found.borrow_mut().insert(place.map(Node::identity));
            Ok(false)
        };
        let number = self.next_number();
        let origin = Origin { test: &test, number, anywhere: false, address: None, single: false, places: None };
        match self.node(pattern, node, &origin) {
            Err(error) if is_fatal(&error) => Err(error),
            Err(_) => Ok(None),
            Ok(_) => Ok(Some(found.into_inner())),
        }
    }

    fn next_number(&self) -> u32 {
        self.numbers.set(self.numbers.get() + 1);
        self.numbers.get()
    }

    /// Whether a test succeeds for a path that starts at a single place. `pattern` is the whole one, and `base` a part
    /// that has to select the node.
    fn with_one_origin(
        &self,
        node: &Node,
        origin: &Origin<'_>,
        (pattern, base): (&Pattern, &Pattern),
        test: &dyn Fn(&Origin<'_>) -> Result<bool>,
    ) -> Result<bool> {
        if origin.single {
            return test(origin);
        }
        let starts = Starts::of(pattern);
        if !starts.at_place && !starts.mixed {
            return Ok(self.has_origin(node, origin)? && test(&EVERYWHERE)?);
        }
        if starts.mixed && origin.is_fixed() && is_shared(pattern) {
            return Ok(self.selected_anywhere(pattern, node, origin)?.binary_search(node).is_ok());
        }
        let of_base = Starts::of(base);
        let known = if of_base.at_root || of_base.mixed { None } else { self.origins_for(base, node)? };
        let found = self.any_place(node, starts.mixed, &mut |place| {
            // From a parentless node, `child-or-top` selects this node: it is the place for `None` as well.
            let Some(place) = place else { return Ok(false) };
            let is_top = place.kind() != NodeKind::Document && place.parent().is_none();
            if let Some(known) = &known {
                if !known.contains(&Some(place.identity())) && !(is_top && known.contains(&None)) {
                    return Ok(false);
                }
            }
            let given = (origin.test)(Some(place))?;
            let is_top = is_top && (origin.test)(None)?;
            if !given && !is_top {
                return Ok(false);
            }
            let same = |other: Option<&Node>| match other {
                Some(other) => Ok(given && other == place),
                None => Ok(is_top),
            };
            let number = self.next_number();
            test(&Origin { test: &same, number, anywhere: true, address: None, single: true, places: None })
        })?;
        if found || starts.mixed || !starts.at_root {
            return Ok(found);
        }
        // From all other places, only what starts at the root can select the node: the result is always the same.
        let number = self.next_number();
        let elsewhere =
            Origin { test: &|_| Ok(false), number, anywhere: true, address: None, single: true, places: None };
        if !test(&elsewhere)? || !self.has_origin(node, origin)? {
            return Ok(false);
        }
        let above: HashSet<NodeId> = origins(node).iter().flatten().map(Node::identity).collect();
        self.any_place_in(&node.root(), &mut |place| match place {
            Some(place) if !above.contains(&place.identity()) => (origin.test)(Some(place)),
            _ => Ok(false),
        })
    }

    /// All nodes that a pattern selects from the origins in a tree, in document order. They are remembered: both must
    /// be the same for all nodes that are tested.
    fn selected_anywhere(&self, pattern: &Pattern, node: &Node, origin: &Origin<'_>) -> Result<Rc<Vec<Node>>> {
        let root = node.root();
        let what = Selecting::Anywhere(std::ptr::from_ref(pattern) as usize, origin.address);
        if let Some(nodes) = self.runtime.siblings.borrow_mut().get(&root, |other| *other == what) {
            return Ok(nodes);
        }
        let (base, predicates) = match pattern {
            Pattern::Filter(base, predicates) => (&**base, &predicates[..]),
            _ => (pattern, &[][..]),
        };
        let mut all = HashSet::new();
        let mut last = None;
        let mut visit = |place: Option<&Node>| {
            if !(origin.test)(place)? {
                return Ok(false);
            }
            let nodes = self.in_order(base, place, node)?;
            self.runtime.budget().spend_items(nodes.len())?;
            // Most places only select what starts at the root.
            if last.as_ref() != Some(&nodes) {
                last = Some(nodes.clone());
                all.extend(self.filter(nodes, predicates)?);
            }
            Ok(false)
        };
        // An error means that nothing is selected from this place.
        let mut visit =
            |place: Option<&Node>| visit(place).or_else(|error| self.runtime.no_match(pattern, error).map(|()| false));
        if root.kind() != NodeKind::Document {
            visit(None)?;
        }
        self.any_place_in(&root, &mut visit)?;
        let mut nodes: Vec<Node> = all.into_iter().collect();
        nodes.sort();
        let nodes = Rc::new(nodes);
        self.runtime.siblings.borrow_mut().add(Selected { place: root, what, nodes: Rc::clone(&nodes) });
        Ok(nodes)
    }

    fn step(&self, step: &Step, node: &Node, origin: &Origin<'_>) -> Result<bool> {
        let belongs = match step.axis {
            Axis::Attribute => node.kind() == NodeKind::Attribute,
            Axis::Namespace => node.kind() == NodeKind::Namespace,
            Axis::SelfAxis | Axis::DescendantOrSelf => true,
            _ => !matches!(node.kind(), NodeKind::Attribute | NodeKind::Namespace | NodeKind::Document),
        };
        if !belongs || !step.test.selects(step.axis, node) {
            return Ok(false);
        }
        let positional = step.predicates.iter().any(|p| p.positional);
        if !positional && !self.all(&step.predicates, &Item::Node(node.clone()), 1, 1)? {
            return Ok(false);
        }
        let holds = |place: Option<&Node>| -> Result<bool> {
            if positional {
                let nodes = self.candidates(step, place, node)?;
                let index = match step.axis {
                    Axis::Namespace => nodes.iter().position(|n| n == node),
                    _ => nodes.binary_search(node).ok(),
                };
                let Some(index) = index else { return Ok(false) };
                // The others only matter if a later predicate sees positions.
                let one = match step.predicates.split_first() {
                    Some((first, rest)) if !rest.iter().any(|p| p.positional) => {
                        let item = Item::Node(node.clone());
                        self.holds(first, &item, index + 1, nodes.len())? && self.all(rest, &item, 1, 1)?
                    }
                    _ => {
                        let all = &step.predicates;
                        let kept = self.filtered(all, true, (place, node), &|| Ok(nodes.to_vec()))?;
                        if step.axis == Axis::Namespace {
                            kept.contains(node)
                        } else {
                            kept.binary_search(node).is_ok()
                        }
                    }
                };
                if !one {
                    return Ok(false);
                }
            }
            (origin.test)(place)
        };
        let mut place = match step.axis {
            Axis::SelfAxis => return holds(Some(node)),
            Axis::DescendantOrSelf => Some(node.clone()),
            _ => node.parent(),
        };
        // Attributes and namespaces are no descendants: such a step selects them only from themselves.
        if step.axis == Axis::DescendantOrSelf && matches!(node.kind(), NodeKind::Attribute | NodeKind::Namespace) {
            return holds(Some(node));
        }
        let deep = matches!(step.axis, Axis::Descendant | Axis::DescendantOrSelf);
        // What the predicates see depends on the node.
        let remembers = deep && !positional;
        let key = |place: &Node| (std::ptr::from_ref(step) as usize, origin.number, place.identity());
        let mut tested = Vec::new();
        while let Some(current) = place {
            self.runtime.budget().spend(1)?;
            if remembers {
                self.tests.set(self.tests.get() + 1);
                if self.tests.get() > FEW_TESTS {
                    if self.fruitless.borrow().contains(&key(&current)) {
                        break;
                    }
                    tested.push(key(&current));
                }
            }
            if holds(Some(&current))? {
                return Ok(true);
            }
            if !deep {
                return Ok(false);
            }
            place = current.parent();
        }
        self.fruitless.borrow_mut().extend(tested);
        // The node itself is at the top.
        Ok(!deep && node.kind() != NodeKind::Document && node.parent().is_none() && holds(None)?)
    }

    /// The nodes that a step selects without its predicates.
    fn candidates(&self, step: &Step, place: Option<&Node>, node: &Node) -> Result<Rc<Vec<Node>>> {
        let budget = self.runtime.budget();
        if let Some(place) = place {
            let is_same = |what: &Selecting| match what {
                Selecting::Step(axis, test) => *axis == step.axis && *test == step.test,
                _ => false,
            };
            if let Some(nodes) = self.runtime.siblings.borrow_mut().get(place, is_same) {
                return Ok(nodes);
            }
        }
        let mut out = Vec::new();
        match place {
            Some(place) => {
                for node in place.axis_within(step.axis, budget)? {
                    budget.spend(1)?;
                    if step.test.selects(step.axis, &node) {
                        out.push(node);
                    }
                }
            }
            None => {
                // Only these axes become `child-or-top` and so on, each for its own kinds of nodes.
                let top = node.root();
                let is_attribute = matches!(top.kind(), NodeKind::Attribute | NodeKind::Namespace);
                let belongs = match step.axis {
                    Axis::Attribute => top.kind() == NodeKind::Attribute,
                    Axis::Namespace => top.kind() == NodeKind::Namespace,
                    Axis::Child => !is_attribute && top.kind() != NodeKind::Document,
                    _ => false,
                };
                if belongs && step.test.selects(step.axis, &top) {
                    out.push(top);
                }
            }
        }
        let out = Rc::new(out);
        if let Some(place) = place {
            let what = Selecting::Step(step.axis, step.test.clone());
            let selected = Selected { place: place.clone(), what, nodes: Rc::clone(&out) };
            self.runtime.siblings.borrow_mut().add(selected);
        }
        Ok(out)
    }

    /// The nodes that a pattern selects from one place, in document order.
    fn select(&self, pattern: &Pattern, place: Option<&Node>, node: &Node) -> Result<Vec<Node>> {
        self.runtime.check_stack()?;
        let starts = Starts::of(pattern);
        let is_rooted = starts.at_root && !starts.at_place && !starts.mixed;
        if !is_rooted || matches!(pattern, Pattern::Root) || !is_shared(pattern) {
            return self.select_anew(pattern, place, node);
        }
        // This is the same from all places.
        let root = node.root();
        let what = Selecting::Rooted(std::ptr::from_ref(pattern) as usize);
        if let Some(nodes) = self.runtime.siblings.borrow_mut().get(&root, |other| *other == what) {
            return Ok(nodes.to_vec());
        }
        let nodes = self.select_anew(pattern, place, node)?;
        self.runtime.siblings.borrow_mut().add(Selected { place: root, what, nodes: Rc::new(nodes.clone()) });
        Ok(nodes)
    }

    fn select_anew(&self, pattern: &Pattern, place: Option<&Node>, node: &Node) -> Result<Vec<Node>> {
        Ok(match pattern {
            Pattern::Item(_) => Vec::new(),
            Pattern::Union(all) => {
                let mut nodes = Vec::new();
                for pattern in all {
                    nodes.extend(self.select(pattern, place, node)?);
                }
                sorted(nodes)
            }
            Pattern::Intersect(a, b) | Pattern::Except(a, b) => {
                let keep = matches!(pattern, Pattern::Intersect(..));
                let (mut nodes, others) = (self.select(a, place, node)?, self.select(b, place, node)?);
                let others: std::collections::HashSet<Node> = others.into_iter().collect();
                nodes.retain(|n| others.contains(n) == keep);
                nodes
            }
            Pattern::Root => {
                let root = node.root();
                if root.kind() == NodeKind::Document { vec![root] } else { Vec::new() }
            }
            Pattern::Nodes(xp) => sorted(self.evaluate(xp, node)?),
            Pattern::Path(lhs, rhs) => {
                let mut nodes = Vec::new();
                for place in self.select(lhs, place, node)? {
                    nodes.extend(self.select(rhs, Some(&place), node)?);
                }
                sorted(nodes)
            }
            Pattern::Step(step) => {
                let nodes = self.candidates(step, place, node)?;
                self.filter(nodes.to_vec(), &step.predicates)?
            }
            Pattern::Filter(base, predicates) => {
                let nodes = self.in_order(base, place, node)?;
                sorted(self.filter(nodes, predicates)?)
            }
        })
    }

    /// The nodes that a predicate counts: those of a variable or function in the order that they have there, where one
    /// can be more than once.
    fn in_order(&self, pattern: &Pattern, place: Option<&Node>, node: &Node) -> Result<Vec<Node>> {
        match pattern {
            Pattern::Nodes(xp) => self.evaluate(xp, node),
            Pattern::Filter(base, predicates) => {
                self.runtime.check_stack()?;
                self.filter(self.in_order(base, place, node)?, predicates)
            }
            _ => self.select(pattern, place, node),
        }
    }

    /// The nodes that a variable or function call in a pattern yields.
    /// The nodes of a variable or function at the start of a pattern, in their order. They are the same for all
    /// nodes of a tree, unless the variable is a local one.
    fn given(&self, xp: &Xp, node: &Node) -> Result<Rc<Vec<Node>>> {
        let is_shared = match xp {
            Xp::Expression(_, variables, _) => !variables.iter().any(|v| matches!(v, VarRef::Local(_))),
            Xp::Failure(_) => false,
        };
        let root = node.root();
        let what = Selecting::Given(std::ptr::from_ref(xp) as usize);
        if is_shared {
            self.runtime.budget().spend(1)?;
            if let Some(nodes) = self.runtime.siblings.borrow_mut().get(&root, |other| *other == what) {
                return Ok(nodes);
            }
        }
        let nodes = Rc::new(sorted(self.evaluate(xp, node)?));
        if is_shared {
            self.runtime.siblings.borrow_mut().add(Selected { place: root, what, nodes: Rc::clone(&nodes) });
        }
        Ok(nodes)
    }

    fn evaluate(&self, xp: &Xp, node: &Node) -> Result<Vec<Node>> {
        let cx = Cx { focus: Some(Focus::on(Item::Node(node.clone()))), dynamic: Rc::clone(&self.dynamic) };
        let value = self.runtime.eval_for(xp, &cx, self.frame, Some(self.item))?;
        self.runtime.budget().spend_items(value.len())?;
        value
            .iter()
            .map(|item| match item {
                Item::Node(node) => Ok(node.clone()),
                other => Err(Error::new("XPTY0019", format!("the pattern selects {}", other.describe()))),
            })
            .collect()
    }
}

/// Nodes in document order, each one once.
fn sorted(mut nodes: Vec<Node>) -> Vec<Node> {
    if !nodes.is_sorted() {
        nodes.sort();
    }
    nodes.dedup();
    nodes
}

/// Whether a node matches a pattern of names and kinds of nodes only, such as `@*|node()` or
/// `order/item`. `None` is for other patterns. `steps` counts those that [`Matcher`] would take.
fn simple(pattern: &Pattern, node: &Node, steps: &mut u64) -> Option<bool> {
    let (mut pattern, mut node) = (pattern, Cow::Borrowed(node));
    loop {
        let (above, step) = match pattern {
            Pattern::Root => return Some(node.kind() == NodeKind::Document && node.parent().is_none()),
            Pattern::Union(all) => {
                for pattern in all {
                    if simple(pattern, &node, steps)? {
                        return Some(true);
                    }
                }
                return Some(false);
            }
            Pattern::Step(step) => (None, step),
            Pattern::Path(above, last) => match &**last {
                Pattern::Step(step) => (Some(above), step),
                _ => return None,
            },
            _ => return None,
        };
        if !step.predicates.is_empty() {
            return None;
        }
        if !simple_step(step, &node)? {
            return Some(false);
        }
        // The node itself is at the top: only a single step selects it.
        let Some(parent) = node.parent() else { return Some(above.is_none()) };
        *steps += 1;
        let Some(above) = above else { return Some(true) };
        (pattern, node) = (above, Cow::Owned(parent));
    }
}

/// Whether a node is one that a step to children or attributes selects from somewhere.
fn simple_step(step: &Step, node: &Node) -> Option<bool> {
    let belongs = match step.axis {
        Axis::Attribute => node.kind() == NodeKind::Attribute,
        Axis::Child => !matches!(node.kind(), NodeKind::Attribute | NodeKind::Namespace | NodeKind::Document),
        _ => return None,
    };
    Some(belongs && step.test.selects(step.axis, node))
}

/// Whether a pattern selects the same nodes from a place whatever node is tested.
fn is_shared(pattern: &Pattern) -> bool {
    match pattern {
        Pattern::Root => true,
        // Variables, and functions that look at the node.
        Pattern::Item(_) | Pattern::Nodes(_) => false,
        Pattern::Union(all) => all.iter().all(is_shared),
        Pattern::Intersect(a, b) | Pattern::Except(a, b) | Pattern::Path(a, b) => is_shared(a) && is_shared(b),
        Pattern::Step(step) => step.predicates.iter().all(|p| p.shared),
        Pattern::Filter(base, predicates) => is_shared(base) && predicates.iter().all(|p| p.shared),
    }
}

/// Where the paths of a pattern start.
#[derive(Clone, Copy)]
struct Starts {
    /// Some at the root of the tree, or at nodes from a variable or function: they can select nodes that are not below
    /// the place where the pattern starts.
    at_root: bool,
    /// Some at that place, and only lead to nodes below it.
    at_place: bool,
    /// Some depend on that place and lead to others: `a/(//b)`, or `(//b | a)[1]`.
    mixed: bool,
}

impl Starts {
    fn of(pattern: &Pattern) -> Starts {
        let any = |patterns: &mut dyn Iterator<Item = &Pattern>| {
            patterns.map(Starts::of).fold(Starts { at_root: false, at_place: false, mixed: false }, |a, b| Starts {
                at_root: a.at_root || b.at_root,
                at_place: a.at_place || b.at_place,
                mixed: a.mixed || b.mixed,
            })
        };
        match pattern {
            Pattern::Root | Pattern::Nodes(_) => Starts { at_root: true, at_place: false, mixed: false },
            Pattern::Step(_) | Pattern::Item(_) => Starts { at_root: false, at_place: true, mixed: false },
            Pattern::Union(all) => any(&mut all.iter()),
            Pattern::Intersect(a, b) | Pattern::Except(a, b) => any(&mut [&**a, &**b].into_iter()),
            Pattern::Path(base, next) => {
                let (base, next) = (Starts::of(base), Starts::of(next));
                Starts {
                    at_root: base.at_root,
                    at_place: base.at_place && next.at_place,
                    mixed: base.mixed || (base.at_place && (next.at_root || next.mixed)),
                }
            }
            Pattern::Filter(base, predicates) => {
                let base = Starts::of(base);
                // Which position a node has depends on both.
                let is_mixed = base.at_root && base.at_place && predicates.iter().any(|p| p.positional);
                Starts { mixed: base.mixed || is_mixed, ..base }
            }
        }
    }
}

/// The places above `node` where a path to it can start, and itself.
fn origins(node: &Node) -> Vec<Option<Node>> {
    let mut out = vec![Some(node.clone())];
    let mut top = node.clone();
    while let Some(parent) = top.parent() {
        out.push(Some(parent.clone()));
        top = parent;
    }
    if top.kind() != NodeKind::Document {
        out.push(None);
    }
    out
}
