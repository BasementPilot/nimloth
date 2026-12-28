//! Accumulators (§18.2): values that are computed for all nodes of a tree
//! in document order.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use nimloth_xdm::node::WeakDocument;
use nimloth_xdm::{Error, Item, Node, NodeKind, Result, Sequence};
use nimloth_xpath::Focus;

use super::stream::Place;
use super::{Cx, Frame, Runtime};
use crate::ir::Accumulator;

type TreeId = (u64, u32, u32);

/// An accumulator and the root of a tree.
type InTree = (usize, u32, u32);

/// The values of an accumulator by the number of the node in its document.
#[derive(Default)]
pub(super) struct Values {
    before: HashMap<u32, Sequence>,
    after: HashMap<u32, Sequence>,
}

impl Values {
    /// The value before or after a node.
    pub fn get(&self, number: u32, after: bool) -> Option<Sequence> {
        let values = if after { &self.after } else { &self.before };
        values.get(&number).cloned()
    }
}

/// The values of one accumulator in one tree.
pub(super) type Shared = Rc<RefCell<Values>>;

/// How many copies are remembered before those that are gone are removed.
const MIN_PRUNED: usize = 64;

/// A copy that has the values of the original.
struct Copied {
    copy: WeakDocument,
    /// Its parts in document order.
    parts: Vec<CopiedPart>,
}

#[derive(Clone)]
struct CopiedPart {
    /// The number of the first node.
    from: u32,
    /// What must be added to the numbers of its nodes.
    offset: i64,
    /// The root of the original, or the top of its part in a streamed document.
    original: Node,
    /// The place in a streamed document.
    place: Option<Rc<Place>>,
}

/// The values computed so far.
#[derive(Default)]
pub(crate) struct Computed {
    /// The flag is set once they are complete.
    values: HashMap<u64, HashMap<InTree, (Shared, bool)>>,
    /// The accumulators that a tree has, if not all.
    applicable: HashMap<TreeId, (WeakDocument, HashSet<usize>)>,
    copies: HashMap<TreeId, Copied>,
    /// When to look for copies that are gone.
    prune_at: usize,
}

impl Computed {
    /// Forgets the values for trees that nobody has any more.
    pub fn forget(&mut self, trees: &HashSet<u64>) {
        for tree in trees {
            self.values.remove(tree);
        }
        self.applicable.retain(|_, (document, _)| document.is_alive());
    }
}

impl Runtime {
    /// Whether a tree with these accumulators lacks others.
    pub fn lacks_accumulators(&self, accumulators: &[usize]) -> bool {
        (0..self.program.accumulators.len()).any(|a| !accumulators.contains(&a))
    }

    /// Only these accumulators apply to the tree of a node.
    pub fn restrict_accumulators(&self, node: &Node, accumulators: &[usize]) {
        if self.program.accumulators.is_empty() {
            return;
        }
        let new = || (node.document().downgrade(), HashSet::new());
        let root = node.root().identity();
        self.accumulators.borrow_mut().applicable.entry(root).or_insert_with(new).1.extend(accumulators);
        self.computed_for(node, 0);
    }

    /// Lets a copy have the values of the original. It can have several parts,
    /// in document order.
    pub fn keep_accumulators(&self, pairs: &[(Node, Node)]) {
        let Some((_, copy)) = pairs.first().filter(|_| !self.program.accumulators.is_empty()) else { return };
        let part = |(original, copy): &(Node, Node)| {
            let from = copy.identity().1;
            let offset = i64::from(original.identity().1) - i64::from(from);
            let place = if original.is_streamed() { self.place_of(original) } else { None };
            let top = if original.is_streamed() { original.top() } else { original.root() };
            CopiedPart { from, offset, original: top, place }
        };
        let copied = Copied { copy: copy.document().downgrade(), parts: pairs.iter().map(part).collect() };
        let mut computed = self.accumulators.borrow_mut();
        computed.copies.insert(copy.root().identity(), copied);
        if computed.copies.len() >= computed.prune_at.max(MIN_PRUNED) {
            computed.copies.retain(|_, c| c.copy.is_alive());
            computed.prune_at = 2 * computed.copies.len();
        }
    }

    /// The value before or after a node.
    pub fn accumulated(self: &Rc<Self>, accumulator: usize, node: &Node, after: bool) -> Result<Sequence> {
        if matches!(node.kind(), NodeKind::Attribute | NodeKind::Namespace) {
            return Err(Error::new("XTTE3360", "attributes and namespaces have no accumulators"));
        }
        if node.is_streamed() {
            return match self.place_of(node) {
                Some(place) => self.accumulated_at(accumulator, &place, &node.top(), node.identity().1, after),
                None if self.is_open(node) => Err(super::stream::does_not_apply()),
                None => Err(Error::unsupported("the value of the accumulator is not known any more")),
            };
        }
        let mut root = node.root();
        let mut number = i64::from(node.identity().1);
        loop {
            let part = self.accumulators.borrow().copies.get(&root.identity()).and_then(|copied| {
                copied.parts.iter().rev().find(|p| i64::from(p.from) <= number).or(copied.parts.first()).cloned()
            });
            let Some(part) = part else { break };
            number += part.offset;
            if let Some(place) = &part.place {
                let number = u32::try_from(number).unwrap_or(u32::MAX);
                return self.accumulated_at(accumulator, place, &part.original, number, after);
            }
            if part.original.is_streamed() {
                return Err(super::stream::does_not_apply());
            }
            root = part.original;
        }
        let allowed =
            self.accumulators.borrow().applicable.get(&root.identity()).map(|(_, a)| a.contains(&accumulator));
        if allowed == Some(false) {
            return Err(super::stream::does_not_apply());
        }
        let (values, complete) = self.accumulator(accumulator, &root)?;
        let values = values.borrow();
        match u32::try_from(number).ok().and_then(|n| values.get(n, after)) {
            Some(value) => Ok(value),
            None if complete => Ok(Sequence::empty()),
            // A rule may use the values of nodes before its own.
            None => Err(Error::new("XTDE3400", "the value of the accumulator depends on itself")),
        }
    }

    fn accumulator(self: &Rc<Self>, accumulator: usize, root: &Node) -> Result<(Rc<RefCell<Values>>, bool)> {
        let (tree, node, namespace) = root.identity();
        let place = (accumulator, node, namespace);
        if let Some((values, complete)) = self.accumulators.borrow().values.get(&tree).and_then(|v| v.get(&place)) {
            return Ok((Rc::clone(values), *complete));
        }
        let values = Rc::default();
        let keep = |complete| {
            let kept = (Rc::clone(&values), complete);
            self.accumulators.borrow_mut().values.entry(tree).or_default().insert(place, kept);
        };
        keep(false);
        // Values can have nodes of the tree. What is computed on the way counts what it has itself.
        let others = |runtime: &Self| root.document().handles().saturating_sub(runtime.trees.borrow().held(tree));
        let before = others(self);
        let program = Arc::clone(&self.program);
        if let Some(declared) = program.accumulators.get(accumulator) {
            if let Err(e) = self.accumulate(declared, root, None, &values) {
                if let Some(values) = self.accumulators.borrow_mut().values.get_mut(&tree) {
                    values.remove(&place);
                }
                return Err(e);
            }
        }
        keep(true);
        self.computed_for(root, others(self).saturating_sub(before));
        Ok((values, true))
    }

    /// The values for a tree. `start` is that before its root if it is known.
    #[inline(never)]
    pub(super) fn accumulate(
        self: &Rc<Self>,
        declared: &Accumulator,
        root: &Node,
        start: Option<Sequence>,
        values: &RefCell<Values>,
    ) -> Result<()> {
        self.check_stack()?;
        let mut entered = start.is_some();
        let mut value = match start {
            Some(value) => value,
            None => self.initial_value(declared, root)?,
        };
        // Nodes to be entered, and those to be left.
        let mut open = vec![(root.clone(), false)];
        while let Some((node, leave)) = open.pop() {
            self.budget().spend(1)?;
            if !std::mem::take(&mut entered) {
                value = self.accumulate_at(declared, &node, leave, value)?;
            }
            let number = node.identity().1;
            if leave {
                values.borrow_mut().after.insert(number, value.clone());
                continue;
            }
            values.borrow_mut().before.insert(number, value.clone());
            open.push((node.clone(), true));
            if matches!(node.kind(), NodeKind::Document | NodeKind::Element) {
                let first = open.len();
                open.extend(node.children().map(|c| (c, false)));
                if let Some(children) = open.get_mut(first..) {
                    children.reverse();
                }
            }
        }
        Ok(())
    }

    /// Applies the rule for a node, if there is one.
    pub(super) fn accumulate_at(
        self: &Rc<Self>,
        declared: &Accumulator,
        node: &Node,
        leave: bool,
        value: Sequence,
    ) -> Result<Sequence> {
        let item = Item::Node(node.clone());
        for rule in declared.rules.iter().filter(|r| r.end == leave) {
            if !self.matches(&rule.pattern, &item, &Frame::of(&mut []))? {
                continue;
            }
            let cx = Cx { focus: Some(Focus::on(item)), dynamic: Rc::clone(&self.blank) };
            let mut frame = vec![Sequence::empty(); rule.slots];
            if let Some(place) = frame.get_mut(rule.slot) {
                *place = value;
            }
            let value = self.content(&rule.content, &cx, &mut Frame::of(&mut frame))?;
            return match &declared.ty {
                Some(ty) => self.convert(value, ty, "XPTY0004"),
                None => Ok(value),
            };
        }
        Ok(value)
    }
}
