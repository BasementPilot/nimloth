//! XDM items.

use std::borrow::Cow;
use std::fmt;
use std::sync::Arc;

use crate::array::XdmArray;
use crate::atomic::AtomicValue;
use crate::budget::{WorkBudget, atomic_cost};
use crate::error::{Error, Result};
use crate::function::FunctionItem;
use crate::map::XdmMap;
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
    /// The same item. A node has a counter of its own for handles, see
    /// [`Document::detached`](crate::Document::detached).
    #[must_use]
    pub fn detached(self) -> Self {
        match self {
            Item::Node(node) => Item::Node(node.detached()),
            other => other,
        }
    }

    /// The string value (`fn:string`); function items, maps and arrays have
    /// none (`FOTY0014`).
    pub fn string_value(&self) -> Result<String> {
        self.string_value_cow().map(Cow::into_owned)
    }

    /// The string value, which is only copied if it is not stored as one string.
    ///
    /// # Errors
    ///
    /// Those of [`Item::string_value`].
    pub fn string_value_cow(&self) -> Result<Cow<'_, str>> {
        match self {
            Item::Atomic(a) => Ok(a.string_value_cow()),
            Item::Node(n) => Ok(n.string_value_cow()),
            _ => Err(Error::new("FOTY0014", format!("{} has no string value", self.describe()))),
        }
    }

    /// Like [`Item::string_value`], but takes its steps from `budget`.
    ///
    /// # Errors
    ///
    /// Those of [`Item::string_value`]; `err:XPDY0130` if the budget has no steps left,
    /// `nmlt:NMLT0008` if it was cancelled.
    pub fn string_value_within(&self, budget: &WorkBudget) -> Result<String> {
        self.string_value_cow_within(budget).map(Cow::into_owned)
    }

    /// Like [`Item::string_value_cow`], but takes its steps from `budget`.
    ///
    /// # Errors
    ///
    /// Those of [`Item::string_value_within`].
    pub fn string_value_cow_within(&self, budget: &WorkBudget) -> Result<Cow<'_, str>> {
        match self {
            Item::Node(n) => n.string_value_cow_within(budget),
            other => {
                let s = other.string_value_cow()?;
                budget.spend_text(s.len())?;
                Ok(s)
            }
        }
    }

    /// Appends the atomized value (`fn:data`) to `out`: arrays atomize to
    /// the atomized values of their members; function items and maps cannot
    /// be atomized (`FOTY0013`).
    pub(crate) fn atomize_into(
        &self,
        out: &mut Vec<AtomicValue>,
        budget: &WorkBudget,
        max_length: usize,
    ) -> Result<()> {
        let start = out.len();
        match self {
            Item::Atomic(a) => out.push(a.clone()),
            Item::Node(n) if !n.document().is_typed() => out.push(n.untyped_value_within(budget)?),
            Item::Node(n) => out.extend(n.typed_value_within(budget)?),
            Item::Array(array) => {
                // Iterative flattening: arrays can be nested arbitrarily.
                let mut pending: Vec<&Item> = array.members().iter().rev().flat_map(|m| m.iter().rev()).collect();
                while let Some(item) = pending.pop() {
                    match item {
                        Item::Array(inner) => {
                            budget.spend_items(inner.len() + 1)?;
                            pending.extend(inner.members().iter().rev().flat_map(|m| m.iter().rev()));
                        }
                        other => other.atomize_into(out, budget, max_length)?,
                    }
                }
                return Ok(());
            }
            Item::Function(_) | Item::Map(_) => {
                return Err(Error::new("FOTY0013", format!("{} cannot be atomized", self.describe())));
            }
        }
        if out.len() > max_length {
            return Err(Error::dynamic_limit(format!("atomization yields more than {max_length} values")));
        }
        let values = &out[start..];
        budget.spend(values.iter().fold(values.len() as u64, |sum, v| sum.saturating_add(atomic_cost(v))))
    }

    /// Atomizes an item that is known to yield exactly one atomic value
    /// (an atomic value or a node); other items raise `FOTY0013` or, for
    /// arrays, `XPTY0004` unless they contain exactly one atomic value.
    pub fn atomize(&self) -> Result<AtomicValue> {
        self.atomize_within(&WorkBudget::unlimited())
    }

    /// Like [`Item::atomize`], but takes its steps from `budget`.
    ///
    /// # Errors
    ///
    /// Those of [`Item::atomize`]; `err:XPDY0130` if the budget has no steps left, `nmlt:NMLT0008`
    /// if it was cancelled.
    pub fn atomize_within(&self, budget: &WorkBudget) -> Result<AtomicValue> {
        match self {
            Item::Atomic(a) => {
                budget.spend(atomic_cost(a))?;
                Ok(a.clone())
            }
            Item::Node(n) if !n.document().is_typed() => n.untyped_value_within(budget),
            _ => {
                let mut out = Vec::new();
                self.atomize_into(&mut out, budget, usize::MAX)?;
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
