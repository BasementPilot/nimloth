//! Matching patterns (§5.5.3). A node matches a pattern if the pattern, as
//! an expression, selects it from some node of its tree: its origin. Steps
//! are tested from the last one to the first.

use std::borrow::Cow;
use std::rc::Rc;

use nimloth_xdm::node::Axis;
use nimloth_xdm::{Error, Item, Node, NodeKind, Result};
use nimloth_xpath::Focus;
use nimloth_xpath::ast::NodeTest;

use super::{Cx, Dynamic, Frame, Runtime, is_fatal};
use crate::ir::{Pattern, Predicate, Step, Xp};

/// Whether a path can start at a node. `None` is an imaginary node above a
/// root that is not a document: the axes `child-or-top` and so on, in the
/// first step only, select the root from there.
type Origin<'a> = dyn Fn(Option<&Node>) -> Result<bool> + 'a;

/// The nodes that a step without its predicates selects from one place, for the last
/// places and steps: every one of them is usually tested in turn.
pub(super) type Siblings = Vec<(Node, Axis, NodeTest, Rc<Vec<Node>>)>;

/// How many results are remembered.
const REMEMBERED: usize = 8;

/// What all parts of a pattern need.
struct Matcher<'a, 'f> {
    runtime: &'a Rc<Runtime>,
    frame: &'a Frame<'f>,
    dynamic: Rc<Dynamic>,
    /// The item that is tested, for `fn:current`.
    item: &'a Item,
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
        let matcher = Matcher { runtime: self, frame, dynamic: Rc::clone(&self.blank), item };
        let result = match (pattern, item) {
            (Pattern::Item(predicates), _) => matcher.all(predicates, item, 1, 1),
            (Pattern::Union(_), Item::Node(node)) => matcher.node(pattern, node, &|_| Ok(true)),
            (_, Item::Node(node)) => matcher.node(pattern, node, &|_| Ok(true)),
            _ => Ok(false),
        };
        match result {
            Err(e) if is_fatal(&e) => Err(e),
            other => Ok(other.unwrap_or(false)),
        }
    }
}

impl Matcher<'_, '_> {
    /// Whether a predicate holds for an item at a position.
    fn holds(&self, predicate: &Predicate, item: &Item, position: usize, size: usize) -> Result<bool> {
        let cx = Cx { focus: Some(Focus { item: item.clone(), position, size }), dynamic: Rc::clone(&self.dynamic) };
        let value = self.runtime.eval_for(&predicate.expression, &cx, self.frame, Some(self.item))?;
        if let [Item::Atomic(value)] = value.as_slice() {
            if value.is_numeric() {
                return Ok(value.to_f64() == Some(position as f64));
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
            Pattern::Intersect(a, b) => self.with_one_origin(node, origin, &|origin| {
                Ok(self.node(a, node, origin)? && self.node(b, node, origin)?)
            }),
            Pattern::Except(a, b) => self.with_one_origin(node, origin, &|origin| {
                Ok(self.node(a, node, origin)? && !self.node(b, node, origin)?)
            }),
            Pattern::Root => Ok(node.kind() == NodeKind::Document && node.parent().is_none()),
            Pattern::Nodes(xp) => Ok(self.evaluate(xp, node)?.contains(node)),
            Pattern::Path(lhs, rhs) => self.node(rhs, node, &|place| match place {
                Some(place) => self.node(lhs, place, origin),
                None => Ok(false),
            }),
            Pattern::Step(step) => self.step(step, node, origin),
            Pattern::Filter(base, predicates) => {
                if !predicates.iter().any(|p| p.positional) {
                    return Ok(self.node(base, node, origin)? && self.all(predicates, &Item::Node(node.clone()), 1, 1)?);
                }
                for place in origins(node) {
                    if !origin(place.as_ref())? {
                        continue;
                    }
                    let nodes = self.select(base, place.as_ref(), node)?;
                    if nodes.contains(node) && self.filter(nodes, predicates)?.contains(node) {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
        }
    }

    /// Whether a test succeeds for a path that starts at a single place.
    fn with_one_origin(
        &self,
        node: &Node,
        origin: &Origin<'_>,
        test: &dyn Fn(&Origin<'_>) -> Result<bool>,
    ) -> Result<bool> {
        // `None` is the node itself here: from a parentless node,
        // `child-or-top` selects this node.
        let from_top = origin(None)?;
        for place in origins(node).into_iter().flatten() {
            let given = origin(Some(&place))?;
            let is_top = from_top && place == *node && place.parent().is_none();
            let same = |other: Option<&Node>| match other {
                Some(other) => Ok(given && *other == place),
                None => Ok(is_top),
            };
            if (given || is_top) && test(&same)? {
                return Ok(true);
            }
        }
        Ok(false)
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
                    _ => self.filter(nodes.to_vec(), &step.predicates)?.contains(node),
                };
                if !one {
                    return Ok(false);
                }
            }
            origin(place)
        };
        let mut place = match step.axis {
            Axis::SelfAxis => return holds(Some(node)),
            Axis::DescendantOrSelf => Some(node.clone()),
            _ => node.parent(),
        };
        let deep = matches!(step.axis, Axis::Descendant | Axis::DescendantOrSelf);
        while let Some(current) = place {
            self.runtime.budget().spend(1)?;
            if holds(Some(&current))? {
                return Ok(true);
            }
            if !deep {
                return Ok(false);
            }
            place = current.parent();
        }
        // The node itself is at the top.
        Ok(!deep && node.kind() != NodeKind::Document && node.parent().is_none() && holds(None)?)
    }

    /// The nodes that a step selects without its predicates.
    fn candidates(&self, step: &Step, place: Option<&Node>, node: &Node) -> Result<Rc<Vec<Node>>> {
        let budget = self.runtime.budget();
        if let Some(place) = place {
            let known = self.runtime.siblings.borrow();
            let same = known.iter().find(|(p, axis, test, _)| p == place && *axis == step.axis && *test == step.test);
            if let Some((.., nodes)) = same {
                return Ok(Rc::clone(nodes));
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
                let top = node.root();
                if step.test.selects(step.axis, &top) {
                    out.push(top);
                }
            }
        }
        let out = Rc::new(out);
        if let Some(place) = place {
            let mut known = self.runtime.siblings.borrow_mut();
            if known.len() == REMEMBERED {
                known.remove(0);
            }
            known.push((place.clone(), step.axis, step.test.clone(), Rc::clone(&out)));
        }
        Ok(out)
    }

    /// The nodes that a pattern selects from one place, in document order.
    fn select(&self, pattern: &Pattern, place: Option<&Node>, node: &Node) -> Result<Vec<Node>> {
        self.runtime.check_stack()?;
        let sorted = |mut nodes: Vec<Node>| {
            nodes.sort();
            nodes.dedup();
            nodes
        };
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
                let nodes = self.select(base, place, node)?;
                self.filter(nodes, predicates)?
            }
        })
    }

    /// The nodes that a variable or function call in a pattern yields.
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

/// The places where a path to `node` can start.
fn origins(node: &Node) -> Vec<Option<Node>> {
    let mut out = vec![Some(node.clone())];
    let mut top = node.clone();
    while let Some(parent) = top.parent() {
        out.push(Some(parent.clone()));
        top = parent;
    }
    if top == *node && top.kind() != NodeKind::Document {
        out.push(None);
    }
    out
}
