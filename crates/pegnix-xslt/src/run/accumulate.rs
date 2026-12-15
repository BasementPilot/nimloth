//! Accumulators (§18.2): values that are computed for all nodes of a tree
//! in document order.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use pegnix_xdm::{Error, Item, Node, NodeKind, Result, Sequence};
use pegnix_xpath::Focus;

use super::{Cx, Runtime};
use crate::ir::Accumulator;

type TreeId = (u64, u32, u32);

/// The values of an accumulator by the number of the node in its document.
#[derive(Default)]
struct Values {
    before: HashMap<u32, Sequence>,
    after: HashMap<u32, Sequence>,
}

/// The values of one accumulator in one tree.
type Shared = Rc<RefCell<Values>>;

/// The values computed so far.
#[derive(Default)]
pub(crate) struct Computed {
    /// The flag is set once they are complete.
    values: HashMap<(usize, TreeId), (Shared, bool)>,
    /// The accumulators that a tree has, if not all.
    applicable: HashMap<TreeId, HashSet<usize>>,
    /// Copies that have the values of the original: its root, and what must
    /// be added to the numbers of nodes from a certain one on.
    copies: HashMap<TreeId, (Node, Vec<(u32, i64)>)>,
}

impl Computed {
    /// Only these accumulators apply to the tree of a node.
    pub fn restrict(&mut self, node: &Node, accumulators: &[usize]) {
        let root = node.root().identity();
        self.applicable.entry(root).or_default().extend(accumulators);
    }

    /// Lets a copy have the values of the original.
    pub fn keep(&mut self, original: &Node, copy: &Node) {
        self.keep_all(&[(original.clone(), copy.clone())]);
    }

    /// The same for a copy in several parts, in document order.
    pub fn keep_all(&mut self, pairs: &[(Node, Node)]) {
        let Some((original, copy)) = pairs.first() else { return };
        let offset = |(a, b): &(Node, Node)| {
            let number = b.identity().1;
            (number, i64::from(a.identity().1) - i64::from(number))
        };
        let offsets = pairs.iter().map(offset).collect();
        self.copies.insert(copy.root().identity(), (original.root(), offsets));
    }
}

impl Runtime {
    /// The value before or after a node.
    pub fn accumulated(self: &Rc<Self>, accumulator: usize, node: &Node, after: bool) -> Result<Sequence> {
        if matches!(node.kind(), NodeKind::Attribute | NodeKind::Namespace) {
            return Err(Error::new("XTTE3360", "attributes and namespaces have no accumulators"));
        }
        let mut root = node.root();
        let mut number = i64::from(node.identity().1);
        loop {
            let next = self.accumulators.borrow().copies.get(&root.identity()).cloned();
            let Some((original, offsets)) = next else { break };
            let offset = offsets.iter().rev().find(|(from, _)| i64::from(*from) <= number);
            number += offset.map(|(_, offset)| *offset).unwrap_or_default();
            root = original;
        }
        let allowed = self.accumulators.borrow().applicable.get(&root.identity()).map(|a| a.contains(&accumulator));
        if allowed == Some(false) {
            return Err(Error::new("XTDE3362", "the accumulator does not apply to the document"));
        }
        let (values, complete) = self.accumulator(accumulator, &root)?;
        let values = values.borrow();
        let values = if after { &values.after } else { &values.before };
        match u32::try_from(number).ok().and_then(|n| values.get(&n)) {
            Some(value) => Ok(value.clone()),
            None if complete => Ok(Sequence::empty()),
            // A rule may use the values of nodes before its own.
            None => Err(Error::new("XTDE3400", "the value of the accumulator depends on itself")),
        }
    }

    fn accumulator(self: &Rc<Self>, accumulator: usize, root: &Node) -> Result<(Rc<RefCell<Values>>, bool)> {
        let place = (accumulator, root.identity());
        if let Some((values, complete)) = self.accumulators.borrow().values.get(&place) {
            return Ok((Rc::clone(values), *complete));
        }
        let values = Rc::default();
        self.accumulators.borrow_mut().values.insert(place, (Rc::clone(&values), false));
        let program = Arc::clone(&self.program);
        if let Some(declared) = program.accumulators.get(accumulator) {
            if let Err(e) = self.accumulate(declared, root, &values) {
                self.accumulators.borrow_mut().values.remove(&place);
                return Err(e);
            }
        }
        self.accumulators.borrow_mut().values.insert(place, (Rc::clone(&values), true));
        Ok((values, true))
    }

    #[inline(never)]
    fn accumulate(self: &Rc<Self>, declared: &Accumulator, root: &Node, values: &RefCell<Values>) -> Result<()> {
        self.check_stack()?;
        let cx = Cx { focus: Some(Focus::on(Item::Node(root.clone()))), dynamic: Rc::clone(&self.blank) };
        let mut value = self.eval(&declared.initial, &cx, &[])?;
        if let Some(ty) = &declared.ty {
            value = self.convert(value, ty, "XPTY0004")?;
        }
        // Nodes to be entered, and those to be left.
        let mut open = vec![(root.clone(), false)];
        while let Some((node, leave)) = open.pop() {
            self.budget().spend(1)?;
            value = self.accumulate_at(declared, &node, leave, value)?;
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
    fn accumulate_at(
        self: &Rc<Self>,
        declared: &Accumulator,
        node: &Node,
        leave: bool,
        value: Sequence,
    ) -> Result<Sequence> {
        let item = Item::Node(node.clone());
        for rule in declared.rules.iter().filter(|r| r.end == leave) {
            if !self.matches(&rule.pattern, &item, &[])? {
                continue;
            }
            let cx = Cx { focus: Some(Focus::on(item)), dynamic: Rc::clone(&self.blank) };
            let mut frame = vec![Sequence::empty(); rule.slots];
            if let Some(place) = frame.get_mut(rule.slot) {
                *place = value;
            }
            let value = self.content(&rule.content, &cx, &mut frame)?;
            return match &declared.ty {
                Some(ty) => self.convert(value, ty, "XPTY0004"),
                None => Ok(value),
            };
        }
        Ok(value)
    }
}
