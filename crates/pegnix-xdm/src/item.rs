//! XDM items.

use std::fmt;

use crate::atomic::AtomicValue;
use crate::node::Node;

/// An XDM item.
///
/// Function items, maps and arrays will be added with milestone 5.
#[derive(Clone)]
pub enum Item {
    /// An atomic value.
    Atomic(AtomicValue),
    /// A node.
    Node(Node),
}

impl Item {
    /// The string value (`fn:string`).
    pub fn string_value(&self) -> String {
        match self {
            Item::Atomic(a) => a.string_value(),
            Item::Node(n) => n.string_value(),
        }
    }

    /// Atomizes the item (`fn:data` for a single item).
    pub fn atomize(&self) -> AtomicValue {
        match self {
            Item::Atomic(a) => a.clone(),
            Item::Node(n) => n.typed_value(),
        }
    }

    /// The node, if this item is one.
    pub fn as_node(&self) -> Option<&Node> {
        match self {
            Item::Node(n) => Some(n),
            Item::Atomic(_) => None,
        }
    }

    /// The atomic value, if this item is one.
    pub fn as_atomic(&self) -> Option<&AtomicValue> {
        match self {
            Item::Atomic(a) => Some(a),
            Item::Node(_) => None,
        }
    }
}

impl fmt::Debug for Item {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Item::Atomic(a) => fmt::Debug::fmt(a, f),
            Item::Node(n) => fmt::Debug::fmt(n, f),
        }
    }
}

impl From<AtomicValue> for Item {
    fn from(v: AtomicValue) -> Self {
        Item::Atomic(v)
    }
}

impl From<Node> for Item {
    fn from(v: Node) -> Self {
        Item::Node(v)
    }
}
