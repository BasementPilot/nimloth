//! Values as keys of indexes: `xsl:key`, grouping and the results of
//! functions that are kept.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use pegnix_functions::Collation;
use pegnix_xdm::atomic::compare;
use pegnix_xdm::node::Axis;
use pegnix_xdm::{AtomicValue, Error, Item, Node, NodeKind, Result, Sequence, XdmMap};
use pegnix_xpath::Focus;

use super::{Cx, Runtime};

/// A part of the arguments of a function call.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Atom {
    Node((u64, u32, u32)),
    Value(String, String),
    /// The end of an argument.
    End,
}

/// The arguments of a function as a key, if they are only nodes and atomic
/// values.
pub(crate) fn call_key(args: &[Sequence]) -> Option<Vec<Atom>> {
    let mut out = Vec::new();
    for arg in args {
        for item in arg.iter() {
            out.push(match item {
                Item::Node(node) => Atom::Node(node.identity()),
                Item::Atomic(value) => {
                    let text = match value.plain() {
                        AtomicValue::QName(name) => name.eqname(),
                        _ => value.string_value(),
                    };
                    Atom::Value(value.type_name(), text)
                }
                _ => return None,
            });
        }
        out.push(Atom::End);
    }
    Some(out)
}

/// Gives equal values the same number (§14.1: equal like the keys of
/// grouping and `xsl:key`).
pub(crate) struct Interner {
    collation: Collation,
    timezone: i16,
    numbers: XdmMap,
    /// Numeric values, in buckets by their values as `xs:float`: equality
    /// by `eq` is not transitive among the numeric types.
    numeric: HashMap<u32, Vec<(AtomicValue, u32)>>,
    next: u32,
}

impl Interner {
    pub fn new(collation: Collation, timezone: i16) -> Self {
        Self { collation, timezone, numbers: XdmMap::new(), numeric: HashMap::new(), next: 0 }
    }

    /// The value that stands for all that are equal to it.
    fn canonical(&self, value: &AtomicValue) -> AtomicValue {
        let value = value.plain();
        if let Some(text) = value.as_str() {
            return AtomicValue::string(self.collation.key(text).into_owned());
        }
        if let AtomicValue::DateTime(time, ty) = value {
            if time.timezone().is_none() {
                if let Ok(time) = time.adjust_timezone_public(Some(self.timezone), self.timezone) {
                    return AtomicValue::DateTime(Arc::new(time), *ty);
                }
            }
        }
        value.clone()
    }

    pub fn intern(&mut self, value: &AtomicValue) -> u32 {
        let value = self.canonical(value);
        if let Some(number) = self.find(&value) {
            return number;
        }
        let number = self.next;
        self.next += 1;
        match bucket(&value) {
            Some(bucket) => self.numeric.entry(bucket).or_default().push((value, number)),
            None => {
                let number = AtomicValue::integer(i64::from(number));
                self.numbers.insert(value, Sequence::one(Item::Atomic(number)));
            }
        }
        number
    }

    pub fn get(&self, value: &AtomicValue) -> Option<u32> {
        self.find(&self.canonical(value))
    }

    fn find(&self, value: &AtomicValue) -> Option<u32> {
        if let Some(bucket) = bucket(value) {
            let equal = |other: &AtomicValue| {
                (value.is_nan() && other.is_nan()) || matches!(compare(value, other, 0), Ok(Some(Ordering::Equal)))
            };
            return self.numeric.get(&bucket)?.iter().find(|(v, _)| equal(v)).map(|(_, number)| *number);
        }
        let found = self.numbers.get(value)?.first()?.as_atomic()?.to_f64()?;
        Some(found as u32)
    }
}

/// The value of a number as `xs:float`; numbers that are equal have the same.
fn bucket(value: &AtomicValue) -> Option<u32> {
    let number = value.to_f64().filter(|_| value.is_numeric())? as f32;
    Some(if number.is_nan() {
        f32::NAN.to_bits()
    } else if number == 0.0 {
        0
    } else {
        number.to_bits()
    })
}

/// The nodes of a tree by the values of a key.
struct Index {
    interner: Interner,
    nodes: HashMap<Vec<u32>, Vec<Node>>,
}

/// A key and a tree.
type KeyTree = (usize, (u64, u32, u32));

/// The indexes of `xsl:key` made so far, by key and tree. `None` while an
/// index is being made.
#[derive(Default)]
pub(crate) struct Indexes(HashMap<KeyTree, Option<Rc<Index>>>);

impl Runtime {
    /// `fn:key` (§20.2.2): the nodes in the tree of `top`, and not outside
    /// of it, that have one of the values.
    pub fn key(self: &Rc<Self>, key: usize, value: &Sequence, top: &Node) -> Result<Sequence> {
        let program = Arc::clone(&self.program);
        let Some(declared) = program.keys.get(key) else { return Ok(Sequence::empty()) };
        let root = top.root();
        let index = self.index(key, &root)?;
        let compatible = declared.definitions.iter().any(|d| d.compatible);
        let mut numbers = Vec::new();
        for value in self.atomize(value)? {
            let value = if compatible { AtomicValue::string(value.string_value()) } else { value };
            let number = if value.is_nan() { None } else { index.interner.get(&value) };
            match number {
                Some(number) => numbers.push(number),
                None if declared.composite => return Ok(Sequence::empty()),
                None => {}
            }
        }
        let mut nodes: Vec<Node> = Vec::new();
        if declared.composite {
            nodes.extend(index.nodes.get(&numbers).into_iter().flatten().cloned());
        } else {
            for number in &numbers {
                nodes.extend(index.nodes.get(&vec![*number]).into_iter().flatten().cloned());
            }
        }
        self.budget().spend_items(nodes.len())?;
        if numbers.len() > 1 && !declared.composite {
            nodes.sort();
            nodes.dedup();
        }
        if *top != root {
            nodes.retain(|n| n == top || top.is_ancestor_of(n));
        }
        Ok(nodes.into_iter().map(Item::Node).collect())
    }

    fn index(self: &Rc<Self>, key: usize, root: &Node) -> Result<Rc<Index>> {
        let place = (key, root.identity());
        match self.keys.borrow().0.get(&place) {
            Some(Some(index)) => return Ok(Rc::clone(index)),
            Some(None) => return Err(Error::new("XTDE0640", "the values of a key depend on the key itself")),
            None => {}
        }
        self.keys.borrow_mut().0.insert(place, None);
        let made = self.make_index(key, root).map(Rc::new);
        match &made {
            Ok(index) => self.keys.borrow_mut().0.insert(place, Some(Rc::clone(index))),
            Err(_) => self.keys.borrow_mut().0.remove(&place),
        };
        made
    }

    #[inline(never)]
    fn make_index(self: &Rc<Self>, key: usize, root: &Node) -> Result<Index> {
        self.check_stack()?;
        let collation = |uri: Option<&str>| match uri {
            Some(uri) => Collation::from_uri(uri),
            None => Ok(Collation::Codepoint),
        };
        let program = Arc::clone(&self.program);
        let declared = program.keys.get(key);
        let collation = collation(declared.and_then(|d| d.collation.as_deref()))?;
        let mut index =
            Index { interner: Interner::new(collation, self.xpath.implicit_timezone), nodes: HashMap::new() };
        let Some(declared) = declared else { return Ok(index) };
        let namespaces = declared.definitions.iter().any(|d| d.pattern.may_match_namespaces());
        for node in root.axis_within(Axis::DescendantOrSelf, self.budget())? {
            self.index_node(declared, &node, &mut index)?;
            if node.kind() == NodeKind::Element {
                for attribute in node.attributes() {
                    self.index_node(declared, &attribute, &mut index)?;
                }
                if namespaces {
                    for namespace in node.axis_within(Axis::Namespace, self.budget())? {
                        self.index_node(declared, &namespace, &mut index)?;
                    }
                }
            }
        }
        Ok(index)
    }

    fn index_node(self: &Rc<Self>, declared: &crate::ir::Key, node: &Node, index: &mut Index) -> Result<()> {
        let compatible = declared.definitions.iter().any(|d| d.compatible);
        for definition in &declared.definitions {
            let item = Item::Node(node.clone());
            if !self.matches(&definition.pattern, &item, &[])? {
                continue;
            }
            let cx = Cx { focus: Some(Focus::on(item)), dynamic: Rc::clone(&self.blank) };
            let mut frame = vec![Sequence::empty(); definition.slots];
            let value = self.content(&definition.content, &cx, &mut frame)?;
            let mut numbers = Vec::new();
            for value in self.atomize(&value)? {
                let value = if compatible { AtomicValue::string(value.string_value()) } else { value };
                if value.is_nan() && !declared.composite {
                    continue;
                }
                self.budget().spend(1)?;
                numbers.push(index.interner.intern(&value));
            }
            let mut add = |numbers: Vec<u32>| {
                let nodes = index.nodes.entry(numbers).or_default();
                if nodes.last() != Some(node) {
                    nodes.push(node.clone());
                }
            };
            if declared.composite {
                add(numbers);
            } else {
                numbers.into_iter().for_each(|n| add(vec![n]));
            }
        }
        Ok(())
    }
}
