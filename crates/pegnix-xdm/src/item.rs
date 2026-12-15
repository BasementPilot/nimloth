//! XDM items.

use std::fmt;
use std::sync::Arc;

use crate::atomic::AtomicValue;
use crate::error::{Error, Result};
use crate::function::{FunctionItem, XdmArray, XdmMap};
use crate::node::Node;

/// An XDM item.
#[derive(Clone)]
pub enum Item {
    /// An atomic value.
    Atomic(AtomicValue),
    /// A node.
    Node(Node),
    /// A function item (other than a map or an array).
    Function(Arc<dyn FunctionItem>),
    /// A map (also a function of arity 1).
    Map(XdmMap),
    /// An array (also a function of arity 1).
    Array(XdmArray),
}

impl Item {
    /// The string value (`fn:string`); function items, maps and arrays have
    /// none (`FOTY0014`).
    pub fn string_value(&self) -> Result<String> {
        match self {
            Item::Atomic(a) => Ok(a.string_value()),
            Item::Node(n) => Ok(n.string_value()),
            _ => Err(Error::new("FOTY0014", format!("{} has no string value", self.describe()))),
        }
    }

    /// Appends the atomized value (`fn:data`) to `out`: arrays atomize to
    /// the atomized values of their members; function items and maps cannot
    /// be atomized (`FOTY0013`).
    pub fn atomize_into(&self, out: &mut Vec<AtomicValue>) -> Result<()> {
        match self {
            Item::Atomic(a) => out.push(a.clone()),
            Item::Node(n) if !n.document().is_typed() => out.push(n.untyped_value()),
            Item::Node(n) => out.extend(n.typed_value()?),
            Item::Array(array) => {
                // Iterative flattening: arrays can be nested arbitrarily.
                let mut pending: Vec<&Item> = array.members().iter().rev().flat_map(|m| m.iter().rev()).collect();
                while let Some(item) = pending.pop() {
                    match item {
                        Item::Array(inner) => pending.extend(inner.members().iter().rev().flat_map(|m| m.iter().rev())),
                        other => other.atomize_into(out)?,
                    }
                }
            }
            Item::Function(_) | Item::Map(_) => {
                return Err(Error::new("FOTY0013", format!("{} cannot be atomized", self.describe())));
            }
        }
        Ok(())
    }

    /// Atomizes an item that is known to yield exactly one atomic value
    /// (an atomic value or a node); other items raise `FOTY0013` or, for
    /// arrays, `XPTY0004` unless they contain exactly one atomic value.
    pub fn atomize(&self) -> Result<AtomicValue> {
        match self {
            Item::Atomic(a) => Ok(a.clone()),
            Item::Node(n) if !n.document().is_typed() => Ok(n.untyped_value()),
            _ => {
                let mut out = Vec::new();
                self.atomize_into(&mut out)?;
                match out.len() {
                    1 => Ok(out.swap_remove(0)),
                    n => Err(Error::new(
                        "XPTY0004",
                        format!("expected a single atomic value, got {n} after atomization"),
                    )),
                }
            }
        }
    }

    /// The node, if this item is one.
    pub fn as_node(&self) -> Option<&Node> {
        match self {
            Item::Node(n) => Some(n),
            _ => None,
        }
    }

    /// The atomic value, if this item is one.
    pub fn as_atomic(&self) -> Option<&AtomicValue> {
        match self {
            Item::Atomic(a) => Some(a),
            _ => None,
        }
    }

    /// Whether the item is a function item (including maps and arrays).
    pub fn is_function(&self) -> bool {
        matches!(self, Item::Function(_) | Item::Map(_) | Item::Array(_))
    }

    /// A short description for diagnostics.
    pub fn describe(&self) -> String {
        match self {
            Item::Atomic(a) => format!("a value of type {}", a.type_name()),
            Item::Node(n) => format!("a {} node", n.kind().name()),
            Item::Function(f) => match f.name() {
                Some(name) => format!("the function {name}#{}", f.arity()),
                None => format!("an anonymous function of arity {}", f.arity()),
            },
            Item::Map(_) => "a map".to_owned(),
            Item::Array(_) => "an array".to_owned(),
        }
    }
}

impl fmt::Debug for Item {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Item::Atomic(a) => fmt::Debug::fmt(a, f),
            Item::Node(n) => fmt::Debug::fmt(n, f),
            Item::Function(func) => fmt::Debug::fmt(func, f),
            Item::Map(m) => fmt::Debug::fmt(m, f),
            Item::Array(a) => fmt::Debug::fmt(a, f),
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

impl From<XdmMap> for Item {
    fn from(v: XdmMap) -> Self {
        Item::Map(v)
    }
}

impl From<XdmArray> for Item {
    fn from(v: XdmArray) -> Self {
        Item::Array(v)
    }
}
