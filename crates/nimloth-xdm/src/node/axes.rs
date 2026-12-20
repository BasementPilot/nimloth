//! Axis traversal (XPath 3.1 §3.3.2.1).

use super::document::{Listed, NONE, NodeData};
use super::{Document, Node, NodeKind};
use crate::QName;

/// The XPath axes.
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
    /// `namespace::`
    Namespace,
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
        match self {
            Axis::Attribute => NodeKind::Attribute,
            Axis::Namespace => NodeKind::Namespace,
            _ => NodeKind::Element,
        }
    }

    /// The axis name as written in XPath.
    pub fn name(self) -> &'static str {
        match self {
            Axis::Child => "child",
            Axis::Descendant => "descendant",
            Axis::DescendantOrSelf => "descendant-or-self",
            Axis::Attribute => "attribute",
            Axis::Namespace => "namespace",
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

#[derive(Clone)]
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
    /// Namespace nodes of `element`.
    Namespaces {
        element: u32,
        nodes: std::vec::IntoIter<u32>,
    },
    /// Nodes of a list that is made in advance.
    Listed(Listed),
    /// A namespace node and then its ancestors.
    NamespaceAndAncestors {
        element: u32,
        ns: u32,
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
#[derive(Clone)]
pub struct AxisIter {
    doc: Document,
    state: State,
}

impl std::fmt::Debug for AxisIter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AxisIter").field("document", &self.doc).finish_non_exhaustive()
    }
}

impl AxisIter {
    pub(crate) fn new(node: &Node, axis: Axis) -> Self {
        let doc = node.document().clone();
        let id = node.id();
        let mut d = node.data().clone();
        if node.ns() != 0 {
            return Self::of_namespace(node, axis);
        }
        if doc.data.part.is_some() {
            if let Some(other) = Self::of_part(node, axis) {
                return other;
            }
        }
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
            Axis::Namespace if d.kind == NodeKind::Element => {
                return Self::namespaces(node, node.namespace_indices(&mut 0));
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

    /// The nodes with a name on the axis `descendant` or `descendant-or-self`, or the attributes with it
    /// of the node and its descendants. There is nothing if the node has few descendants, as
    /// it is as fast to look at them, or if the document is being read.
    pub(crate) fn named(node: &Node, axis: Axis, name: &QName) -> Option<Self> {
        let (doc, id) = (node.document(), node.id());
        if node.ns() != 0 || doc.data.part.is_some() || !node.has_many_descendants() {
            return None;
        }
        let start = if axis == Axis::DescendantOrSelf { id } else { id + 1 };
        let nodes = doc.data.named(name, axis == Axis::Attribute, start..node.data().end);
        Some(Self { doc: doc.clone(), state: nodes.map_or(State::Done, State::Listed) })
    }

    /// The axes of a node in a part of a streamed document that leave it, or
    /// that need the content of its top.
    #[cold]
    fn of_part(node: &Node, axis: Axis) -> Option<Self> {
        let data = &node.document().data;
        let is_top = node.id() == u32::from(data.parentless);
        match axis {
            Axis::Child | Axis::Descendant | Axis::DescendantOrSelf => {
                node.with_content().map(|node| Self::new(&node, axis))
            }
            Axis::Parent if is_top => node.parent().map(|above| Self::new(&above, Axis::SelfAxis)),
            Axis::Ancestor if is_top => node.parent().map(|above| Self::new(&above, Axis::AncestorOrSelf)),
            Axis::PrecedingSibling | Axis::FollowingSibling if !is_top => None,
            Axis::PrecedingSibling | Axis::FollowingSibling | Axis::Preceding | Axis::Following => {
                let part = data.part.as_ref()?;
                if part.above.is_some() {
                    part.out_of_reach(axis);
                }
                None
            }
            _ => None,
        }
    }

    /// The namespace nodes with these numbers of an element.
    pub(crate) fn namespaces(element: &Node, nodes: Vec<u32>) -> Self {
        let state = State::Namespaces { element: element.id(), nodes: nodes.into_iter() };
        Self { doc: element.document().clone(), state }
    }

    /// The axes of a namespace node.
    fn of_namespace(node: &Node, axis: Axis) -> Self {
        let element = Node::new(node.document().clone(), node.id());
        if node.id() == 0 {
            // A namespace node without element.
            let itself = matches!(axis, Axis::SelfAxis | Axis::DescendantOrSelf | Axis::AncestorOrSelf);
            return Self::namespaces(&element, if itself { vec![node.ns()] } else { Vec::new() });
        }
        match axis {
            Axis::SelfAxis | Axis::DescendantOrSelf => Self::namespaces(&element, vec![node.ns()]),
            Axis::Parent => Self::new(&element, Axis::SelfAxis),
            Axis::Ancestor => Self::new(&element, Axis::AncestorOrSelf),
            Axis::AncestorOrSelf => {
                let state = State::NamespaceAndAncestors { element: node.id(), ns: node.ns() };
                Self { doc: element.document().clone(), state }
            }
            // What is before the element is before its namespaces, and they
            // are before everything in the element.
            Axis::Preceding => Self::new(&element, Axis::Preceding),
            Axis::Following => {
                let end = node.document().data.nodes.len() as u32;
                let state = State::Range { next: node.id() + 1, end, skip_attributes: true };
                Self { doc: element.document().clone(), state }
            }
            _ => Self { doc: element.document().clone(), state: State::Done },
        }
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
                State::Namespaces { element, ref mut nodes } => {
                    return nodes.next().map(|ns| Node::namespace_node(self.doc.clone(), element, ns));
                }
                State::Listed(ref mut nodes) => {
                    return nodes.next(&self.doc.data).map(|id| Node::new(self.doc.clone(), id));
                }
                State::NamespaceAndAncestors { element, ns } => {
                    self.state = State::Ancestors { next: element };
                    return Some(Node::namespace_node(self.doc.clone(), element, ns));
                }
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
                        if let Some(above) = self.doc.above().cloned() {
                            let node = Node::new(self.doc.clone(), next);
                            self.state = State::Ancestors { next: above.id() };
                            self.doc = above.document().clone();
                            return Some(node);
                        }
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
