//! Nodes beside others: lists of the nodes that a test selects, in document order, which answer
//! `count(preceding::a)`, `a[$i]` and `fn:path` without going through all siblings again, and
//! conditions such as `@id = preceding-sibling::a/@id` (ADR 0029).

use std::cell::RefCell;
use std::rc::Rc;

use nimloth_xdm::node::Axis;
use nimloth_xdm::types::KindTest;
use nimloth_xdm::{Item, Node, NodeKind, Result, Sequence, WorkBudget};

use super::index::{Keyed, MIN_LENGTH, Operands, Origin, REPETITIONS};
use super::path::matches;
use super::{Documents, Evaluator, Focus};
use crate::ast::NodeTest;
use crate::compile::ir::{Ir, IrKind};
use crate::compile::query::BesideIr;

/// How many lists are remembered.
const LISTS: usize = 16;

/// The lists of nodes that were asked for last.
#[derive(Debug, Default)]
pub(crate) struct Lists(RefCell<Vec<List>>);

#[derive(Debug)]
struct List {
    top: Node,
    /// `child` or `descendant`
    axis: Axis,
    test: NodeTest,
    repetitions: u32,
    nodes: Option<Rc<Vec<Node>>>,
}

/// The node that has all nodes of an axis below it that goes to nodes beside another one, and the
/// axis from there.
pub(super) fn top_beside(node: &Node, axis: Axis) -> Option<(Node, Axis)> {
    if matches!(node.kind(), NodeKind::Attribute | NodeKind::Namespace) {
        return None;
    }
    let top = match axis {
        Axis::PrecedingSibling | Axis::FollowingSibling => (node.parent()?, Axis::Child),
        Axis::Preceding | Axis::Following => (node.root(), Axis::Descendant),
        _ => return None,
    };
    top.0.document().ptr_eq(node.document()).then_some(top)
}

/// The places of the nodes on an axis among nodes in document order, all from below the same top.
pub(super) struct Window {
    start: usize,
    end: usize,
    /// Those of ancestors, which are not on the axis `preceding`.
    without: Vec<usize>,
    /// Whether one is enough.
    any: bool,
}

impl Window {
    /// `at` gives the nodes by their place.
    fn new<'n>(node: &Node, axis: Axis, any: bool, len: usize, at: impl Fn(usize) -> Option<&'n Node>) -> Window {
        let place = |from: usize, is_before: &dyn Fn(&Node) -> bool| {
            let (mut start, mut end) = (from, len);
            while start < end {
                let middle = start.midpoint(end);
                if at(middle).is_some_and(is_before) { start = middle + 1 } else { end = middle }
            }
            start
        };
        let before = place(0, &|n| n < node);
        if matches!(axis, Axis::Following | Axis::FollowingSibling) {
            let start = place(before, &|n| n == node || node.is_ancestor_of(n));
            return Window { start, end: len, without: Vec::new(), any };
        }
        let mut without = Vec::new();
        let mut above = if axis == Axis::Preceding { node.parent() } else { None };
        while let Some(ancestor) = above {
            let there = place(0, &|n| *n < ancestor);
            if at(there).is_some_and(|n| *n == ancestor) {
                without.push(there);
            }
            above = ancestor.parent();
        }
        Window { start: 0, end: before, without, any }
    }

    pub fn len(&self) -> usize {
        (self.end - self.start).saturating_sub(self.without.len())
    }

    fn has(&self, place: u32) -> bool {
        let place = place as usize;
        (self.start..self.end).contains(&place) && !self.without.contains(&place)
    }

    /// Adds the places in the window; `places` are in order.
    pub fn add(&self, places: &[u32], out: &mut Vec<u32>) {
        let start = places.partition_point(|p| (*p as usize) < self.start);
        let places = places.get(start..).unwrap_or_default();
        let places = places.get(..places.partition_point(|p| (*p as usize) < self.end)).unwrap_or_default();
        self.add_each(places.iter().copied(), out);
    }

    /// The same for places in any order.
    pub fn add_each(&self, places: impl Iterator<Item = u32>, out: &mut Vec<u32>) {
        let mut places = places.filter(|place| self.has(*place));
        if self.any { out.extend(places.next()) } else { out.extend(places) }
    }
}

/// The nodes beside a node that an index is asked for.
#[derive(Clone, Copy)]
pub(super) struct Beside<'n> {
    pub node: &'n Node,
    pub axis: Axis,
    pub any: bool,
}

impl Beside<'_> {
    /// Where these nodes are in an index. Nothing if it is not one of nodes of the same tree.
    pub fn window(&self, keyed: &Keyed) -> Option<Window> {
        let items = keyed.items();
        let is_here = |item: Option<&Item>| match item {
            Some(Item::Node(n)) => n.document().ptr_eq(self.node.document()),
            Some(_) => false,
            None => true,
        };
        let fits = is_here(items.first()) && is_here(items.last());
        fits.then(|| Window::new(self.node, self.axis, self.any, items.len(), |i| items.get(i)?.as_node()))
    }
}

impl Documents {
    /// The nodes that the test selects from `top`, if they were asked for often enough.
    fn listed(&self, top: &Node, axis: Axis, test: &NodeTest, budget: &WorkBudget) -> Result<Option<Rc<Vec<Node>>>> {
        if self.may_read() {
            return Ok(None);
        }
        let is_same = |list: &List| list.axis == axis && list.top == *top && list.test == *test;
        match self.lists.0.borrow().iter().find(|list| is_same(list)) {
            Some(list) if list.nodes.is_some() => return Ok(list.nodes.clone()),
            Some(list) if list.repetitions >= REPETITIONS => {}
            _ => return Ok(None),
        }
        let mut nodes = Vec::new();
        for node in top.axis_within(axis, budget)? {
            budget.spend(1)?;
            if matches(test, axis, &node) {
                if !node.document().ptr_eq(top.document()) {
                    return Ok(None);
                }
                nodes.push(node);
            }
        }
        let nodes = Rc::new(nodes);
        if let Some(list) = self.lists.0.borrow_mut().iter_mut().find(|list| is_same(list)) {
            list.nodes = Some(Rc::clone(&nodes));
        }
        Ok(Some(nodes))
    }

    /// Remembers that so many steps were needed to find something among these nodes.
    fn note_list(&self, top: Node, axis: Axis, test: &NodeTest, steps: u64) {
        if steps < MIN_LENGTH as u64 || self.may_read() {
            return;
        }
        let mut lists = self.lists.0.borrow_mut();
        match lists.iter_mut().find(|list| list.axis == axis && list.top == top && list.test == *test) {
            Some(list) => list.repetitions += 1,
            None => {
                if lists.len() == LISTS {
                    let oldest = lists.iter().position(|list| list.nodes.is_none()).unwrap_or(0);
                    lists.remove(oldest);
                }
                lists.push(List { top, axis, test: test.clone(), repetitions: 1, nodes: None });
            }
        }
    }

    /// Whether there can be a list for a step on this axis.
    pub(super) fn has_lists(&self, axis: Axis) -> bool {
        matches!(axis, Axis::Child | Axis::Descendant) && !self.lists.0.borrow().is_empty()
    }

    /// The place of a node among the siblings of its kind and name, counted from 1.
    pub(super) fn sibling_position(&self, node: &Node, budget: &WorkBudget) -> Result<usize> {
        let Some(parent) = node.parent() else { return Ok(1) };
        let test = match (node.kind(), node.name()) {
            (NodeKind::Element, Some(name)) => NodeTest::Name(name.clone()),
            (NodeKind::ProcessingInstruction, Some(name)) => {
                NodeTest::Kind(KindTest::ProcessingInstruction(Some(name.local_name().into())))
            }
            (NodeKind::Comment, _) => NodeTest::Kind(KindTest::Comment),
            _ => NodeTest::Kind(KindTest::Text),
        };
        if let Some(nodes) = self.listed(&parent, Axis::Child, &test, budget)? {
            budget.spend(1)?;
            return Ok(1 + nodes.partition_point(|n| n < node));
        }
        let (mut place, mut steps) = (1, 0);
        for sibling in parent.children() {
            budget.spend(1)?;
            steps += 1;
            if sibling == *node {
                break;
            }
            place += usize::from(matches(&test, Axis::Child, &sibling));
        }
        self.note_list(parent, Axis::Child, &test, steps);
        Ok(place)
    }
}

impl Evaluator<'_> {
    /// `count(preceding::T)`, `count(following::T)` and `count(following-sibling::T)` with a list.
    #[inline(never)]
    pub(super) fn count_beside(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<Option<usize>> {
        let Some((node, axis, test)) = plain_beside(ir, focus) else { return Ok(None) };
        let Some((top, down)) = top_beside(node, axis) else { return Ok(None) };
        let Some(nodes) = self.env.documents.listed(&top, down, test, self.env.budget)? else { return Ok(None) };
        let window = Window::new(node, axis, false, nodes.len(), |i| nodes.get(i));
        self.spend(1)?;
        self.check_length(window.len())?;
        Ok(Some(window.len()))
    }

    /// Remembers how much work it was without a list.
    #[inline(never)]
    pub(super) fn note_count(&self, ir: &Ir, focus: Option<&Focus>, steps: u64) {
        if let Some((node, axis, test)) = plain_beside(ir, focus) {
            if let Some((top, down)) = top_beside(node, axis) {
                self.env.documents.note_list(top, down, test, steps);
            }
        }
    }

    /// The node at a position on an axis that goes down, if there is a list for that.
    #[inline(never)]
    pub(super) fn nth_listed(
        &mut self,
        node: &Node,
        axis: Axis,
        test: &NodeTest,
        position: usize,
    ) -> Result<Option<Option<Node>>> {
        // The first ones are found as fast without.
        if position < MIN_LENGTH || !matches!(axis, Axis::Child | Axis::Descendant) {
            return Ok(None);
        }
        let nodes = self.env.documents.listed(node, axis, test, self.env.budget)?;
        Ok(nodes.map(|nodes| nodes.get(position - 1).cloned()))
    }

    /// Remembers that so many nodes were in front of the one at a position.
    #[inline(never)]
    pub(super) fn note_nth(&self, node: &Node, axis: Axis, test: &NodeTest, position: usize, scanned: usize) {
        if position >= MIN_LENGTH && matches!(axis, Axis::Child | Axis::Descendant) {
            self.env.documents.note_list(node.clone(), axis, test, scanned as u64);
        }
    }

    /// Whether `other = axis::test/own` holds.
    #[inline(never)]
    pub(super) fn compare_beside(&mut self, beside: &BesideIr, focus: Option<&Focus>) -> Result<Sequence> {
        let BesideIr { key, axis, test, sides, plain } = beside;
        let node = focus.and_then(|f| f.item.as_node()).filter(|_| !self.may_read() && self.stat.collation.is_none());
        let Some((node, (top, down))) = node.and_then(|node| Some((node, top_beside(node, *axis)?))) else {
            return self.eval(plain, focus);
        };
        let origin = Origin::Node(top.clone());
        let operands = Operands::new(&sides.own, &sides.other);
        let place = Beside { node, axis: *axis, any: true };
        let found = self.find(key, &origin, &operands, focus, Some(place), |ev| {
            let candidates = top.axis_within(down, ev.env.budget)?.map(Item::Node);
            let fits = |candidate: &Item| candidate.as_node().is_some_and(|node| matches(test, down, node));
            ev.keyed(candidates, fits, key, &operands)
        })?;
        if let Some(found) = found {
            return Ok(Sequence::from(found.most() > 0));
        }
        let before = self.env.budget.spent();
        let result = self.eval(plain, focus)?;
        self.note_work(Some((*key, origin)), self.env.budget.spent() - before);
        Ok(result)
    }
}

/// The context node, axis and test of a step without predicates to nodes beside it.
fn plain_beside<'i>(ir: &'i Ir, focus: Option<&'i Focus>) -> Option<(&'i Node, Axis, &'i NodeTest)> {
    let IrKind::Step { axis, test, predicates, .. } = &ir.kind else { return None };
    let fits = matches!(axis, Axis::FollowingSibling | Axis::Preceding | Axis::Following) && predicates.is_empty();
    Some((focus.filter(|_| fits)?.item.as_node()?, *axis, test))
}
