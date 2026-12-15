//! Axis traversal (XPath 3.1 §3.3.2.1).

use super::document::{NONE, NodeData};
use super::{Document, Node, NodeKind};

/// The XPath axes. The namespace axis is not listed because namespace
/// nodes are not materialized (see the module documentation).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Axis {
    /// `child::`
    Child,
    /// `descendant::`
    Descendant,
    /// `descendant-or-self::`
    DescendantOrSelf,
    /// `attribute::`
    Attribute,
    /// `self::`
    SelfAxis,
    /// `following-sibling::`
    FollowingSibling,
    /// `following::`
    Following,
    /// `parent::`
    Parent,
    /// `ancestor::`
    Ancestor,
    /// `ancestor-or-self::`
    AncestorOrSelf,
    /// `preceding-sibling::`
    PrecedingSibling,
    /// `preceding::`
    Preceding,
}

impl Axis {
    /// Whether the axis is a reverse axis.
    pub fn is_reverse(self) -> bool {
        matches!(self, Axis::Parent | Axis::Ancestor | Axis::AncestorOrSelf | Axis::PrecedingSibling | Axis::Preceding)
    }

    /// The principal node kind of the axis (§3.3.2.1).
    pub fn principal_node_kind(self) -> NodeKind {
        if self == Axis::Attribute { NodeKind::Attribute } else { NodeKind::Element }
    }

    /// The axis name as written in XPath.
    pub fn name(self) -> &'static str {
        match self {
            Axis::Child => "child",
            Axis::Descendant => "descendant",
            Axis::DescendantOrSelf => "descendant-or-self",
            Axis::Attribute => "attribute",
            Axis::SelfAxis => "self",
            Axis::FollowingSibling => "following-sibling",
            Axis::Following => "following",
            Axis::Parent => "parent",
            Axis::Ancestor => "ancestor",
            Axis::AncestorOrSelf => "ancestor-or-self",
            Axis::PrecedingSibling => "preceding-sibling",
            Axis::Preceding => "preceding",
        }
    }
}

enum State {
    Done,
    /// Ascending scan over `[next, end)`, optionally skipping attributes.
    Range {
        next: u32,
        end: u32,
        skip_attributes: bool,
    },
    /// Sibling chain: `next` then `nodes[next].end`, while below `end`.
    Siblings {
        next: u32,
        end: u32,
    },
    /// Parent chain.
    Ancestors {
        next: u32,
    },
    /// Descending scan for `preceding::` (skips ancestors of `origin`).
    Preceding {
        next: u32,
        origin: u32,
    },
    /// Descending scan for `preceding-sibling::`.
    PrecedingSiblings {
        next: u32,
        low: u32,
        parent: u32,
    },
}

/// A lazy iterator over the nodes of an axis.
pub struct AxisIter {
    doc: Document,
    state: State,
}

impl AxisIter {
    pub(crate) fn new(node: &Node, axis: Axis) -> Self {
        let doc = node.document().clone();
        let id = node.id();
        let mut d = node.data().clone();
        // The hidden document node of a parentless tree is on no axis.
        let first = u32::from(doc.data.parentless);
        if first == 1 && d.parent == 0 {
            d.parent = NONE;
        }
        let is_attribute = d.kind == NodeKind::Attribute;
        let has_children = matches!(d.kind, NodeKind::Element | NodeKind::Document);
        let state = match axis {
            Axis::SelfAxis => State::Range { next: id, end: id + 1, skip_attributes: false },
            Axis::Child if has_children => State::Siblings { next: id + 1 + d.attr_count, end: d.end },
            Axis::Descendant if has_children => {
                State::Range { next: id + 1 + d.attr_count, end: d.end, skip_attributes: true }
            }
            Axis::DescendantOrSelf if has_children => State::Range { next: id, end: d.end, skip_attributes: true },
            Axis::DescendantOrSelf => State::Range { next: id, end: id + 1, skip_attributes: false },
            Axis::Attribute if d.kind == NodeKind::Element => {
                State::Range { next: id + 1, end: id + 1 + d.attr_count, skip_attributes: false }
            }
            Axis::FollowingSibling if !is_attribute && d.parent != NONE => {
                let parent_end = doc.data.nodes[d.parent as usize].end;
                State::Siblings { next: d.end, end: parent_end }
            }
            Axis::Following => {
                let total = doc.data.nodes.len() as u32;
                State::Range { next: d.end, end: total, skip_attributes: true }
            }
            Axis::Parent if d.parent != NONE => State::Ancestors { next: d.parent },
            Axis::Ancestor if d.parent != NONE => State::Ancestors { next: d.parent },
            Axis::AncestorOrSelf => State::Ancestors { next: id },
            Axis::PrecedingSibling if !is_attribute && d.parent != NONE => {
                let p = &doc.data.nodes[d.parent as usize];
                let low = d.parent + 1 + p.attr_count;
                if id > low { State::PrecedingSiblings { next: id - 1, low, parent: d.parent } } else { State::Done }
            }
            Axis::Preceding if id > first => State::Preceding { next: id - 1, origin: id },
            _ => State::Done,
        };
        let state = match (axis, state) {
            // parent:: yields at most one node.
            (Axis::Parent, State::Ancestors { next }) => State::Range { next, end: next + 1, skip_attributes: false },
            (_, s) => s,
        };
        Self { doc, state }
    }

    fn node(&self, id: u32) -> &NodeData {
        &self.doc.data.nodes[id as usize]
    }
}

impl Iterator for AxisIter {
    type Item = Node;

    fn next(&mut self) -> Option<Node> {
        loop {
            let (result, next_state) = match self.state {
                State::Done => return None,
                State::Range { next, end, skip_attributes } => {
                    if next >= end {
                        (None, State::Done)
                    } else {
                        let skip = skip_attributes && self.node(next).kind == NodeKind::Attribute;
                        ((!skip).then_some(next), State::Range { next: next + 1, end, skip_attributes })
                    }
                }
                State::Siblings { next, end } => {
                    if next >= end {
                        (None, State::Done)
                    } else {
                        (Some(next), State::Siblings { next: self.node(next).end, end })
                    }
                }
                State::Ancestors { next } => {
                    let parent = self.node(next).parent;
                    let state = if parent == NONE || (parent == 0 && self.doc.data.parentless) {
                        State::Done
                    } else {
                        State::Ancestors { next: parent }
                    };
                    (Some(next), state)
                }
                State::Preceding { next, origin } => {
                    let n = self.node(next);
                    // Ancestors of the origin contain it; attributes are
                    // never on the preceding axis.
                    let skip = n.kind == NodeKind::Attribute || n.end > origin;
                    let state = if next == u32::from(self.doc.data.parentless) {
                        State::Done
                    } else {
                        State::Preceding { next: next - 1, origin }
                    };
                    ((!skip).then_some(next), state)
                }
                State::PrecedingSiblings { next, low, parent } => {
                    let n = self.node(next);
                    let take = n.parent == parent && n.kind != NodeKind::Attribute;
                    let state = if next <= low {
                        State::Done
                    } else {
                        State::PrecedingSiblings { next: next - 1, low, parent }
                    };
                    (take.then_some(next), state)
                }
            };
            self.state = next_state;
            if let Some(id) = result {
                return Some(Node::new(self.doc.clone(), id));
            }
        }
    }
}
