//! Values as keys of indexes: `xsl:key`, grouping and the results of
//! functions that are kept.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use nimloth_functions::{Collation, Interner};
use nimloth_xdm::node::Axis;
use nimloth_xdm::{AtomicValue, Error, Item, Node, NodeKind, Result, Sequence};
use nimloth_xpath::Focus;

use super::{Cx, Frame, Runtime, is_lasting};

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
                        // The prefix is a part of the value that the function can see.
                        AtomicValue::QName(name) => format!("{} {}", name.eqname(), name.lexical()),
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

/// The nodes of a tree by the values of a key.
struct Index {
    interner: Interner,
    /// Sequences, as calls return them as they are.
    nodes: HashMap<Vec<u32>, Sequence>,
}

/// An index that is being made.
struct Making {
    interner: Interner,
    nodes: HashMap<Vec<u32>, Vec<Node>>,
}

/// A key and the root of a tree.
type KeyTree = (usize, u32, u32);

enum State {
    /// It is being made.
    Busy,
    Made(Rc<Index>),
    /// Every use has the same error.
    Failed(Error),
}

/// The indexes of `xsl:key` made so far, by tree and key.
#[derive(Default)]
pub(crate) struct Indexes(HashMap<u64, HashMap<KeyTree, State>>);

impl Indexes {
    pub fn forget(&mut self, trees: &HashSet<u64>) {
        for tree in trees {
            self.0.remove(tree);
        }
    }
}

impl Runtime {
    /// `fn:key` (§20.2.2): the nodes in the tree of `top`, and not outside
    /// of it, that have one of the values.
    pub fn key(self: &Rc<Self>, key: usize, value: &Sequence, top: &Node) -> Result<Sequence> {
        let program = Arc::clone(&self.program);
        let Some(declared) = program.keys.get(key) else { return Ok(Sequence::empty()) };
        let root = top.root();
        let index = self.index(key, &root)?;
        let compatible = !declared.composite && declared.definitions.iter().any(|d| d.compatible);
        let mut numbers = Vec::new();
        for value in self.atomize(value)? {
            let value = if compatible { AtomicValue::string(value.string_value()) } else { value };
            // Composite keys are compared like `deep-equal` does it, for which NaN is the same as NaN.
            let number = if value.is_nan() && !declared.composite { None } else { index.interner.get(&value) };
            match number {
                Some(number) => numbers.push(number),
                None if declared.composite => return Ok(Sequence::empty()),
                None => {}
            }
        }
        let found: Vec<&Sequence> = match declared.composite {
            true => index.nodes.get(&numbers).into_iter().collect(),
            false => numbers.iter().filter_map(|number| index.nodes.get(std::slice::from_ref(number))).collect(),
        };
        // The same nodes are often asked for again and again: that must not take
        // time for each of them.
        if let ([all], true) = (found.as_slice(), *top == root) {
            return Ok((*all).clone());
        }
        let length = found.iter().map(|nodes| nodes.len()).sum();
        self.budget().spend_items(length)?;
        let items = found.iter().flat_map(|nodes| nodes.iter());
        let mut nodes: Vec<Node> = items
            .filter_map(|item| match item {
                Item::Node(node) => Some(node.clone()),
                _ => None,
            })
            .collect();
        if found.len() > 1 {
            nodes.sort();
            nodes.dedup();
        }
        if *top != root {
            nodes.retain(|n| n == top || top.is_ancestor_of(n));
        }
        Ok(nodes.into_iter().map(Item::Node).collect())
    }

    fn index(self: &Rc<Self>, key: usize, root: &Node) -> Result<Rc<Index>> {
        let (tree, node, namespace) = root.identity();
        let place = (key, node, namespace);
        match self.keys.borrow().0.get(&tree).and_then(|keys| keys.get(&place)) {
            Some(State::Made(index)) => return Ok(Rc::clone(index)),
            Some(State::Failed(error)) => return Err(error.clone()),
            Some(State::Busy) => return Err(Error::new("XTDE0640", "the values of a key depend on the key itself")),
            None => {}
        }
        self.keys.borrow_mut().0.entry(tree).or_default().insert(place, State::Busy);
        let made = self.make_index(key, root).map(Rc::new);
        let mut keys = self.keys.borrow_mut();
        let of_tree = keys.0.entry(tree).or_default();
        match &made {
            Ok(index) => of_tree.insert(place, State::Made(Rc::clone(index))),
            Err(error) if is_lasting(error) => of_tree.insert(place, State::Failed(error.clone())),
            Err(_) => of_tree.remove(&place),
        };
        drop(keys);
        self.computed_for(root, made.as_ref().map_or(0, |index| index.nodes.values().map(Sequence::len).sum()));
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
            Making { interner: Interner::new(collation, self.xpath.implicit_timezone), nodes: HashMap::new() };
        let Some(declared) = declared else { return Ok(Index { interner: index.interner, nodes: HashMap::new() }) };
        let namespaces = declared.definitions.iter().any(|d| d.pattern.may_match_namespaces());
        for node in root.axis_within(Axis::DescendantOrSelf, self.budget())? {
            self.index_node(declared, &node, &mut index)?;
            if node.kind() == NodeKind::Element {
                // In document order, namespaces come first.
                if namespaces {
                    for namespace in node.axis_within(Axis::Namespace, self.budget())? {
                        self.index_node(declared, &namespace, &mut index)?;
                    }
                }
                for attribute in node.attributes() {
                    self.index_node(declared, &attribute, &mut index)?;
                }
            }
        }
        let nodes = index.nodes.into_iter().map(|(key, nodes)| (key, nodes.into_iter().map(Item::Node).collect()));
        Ok(Index { interner: index.interner, nodes: nodes.collect() })
    }

    fn index_node(self: &Rc<Self>, declared: &crate::ir::Key, node: &Node, index: &mut Making) -> Result<()> {
        let compatible = !declared.composite && declared.definitions.iter().any(|d| d.compatible);
        for definition in &declared.definitions {
            let item = Item::Node(node.clone());
            if !self.matches(&definition.pattern, &item, &Frame::of(&mut []))? {
                continue;
            }
            let cx = Cx { focus: Some(Focus::on(item)), dynamic: Rc::clone(&self.blank) };
            let mut frame = vec![Sequence::empty(); definition.slots];
            let value = self.content(&definition.content, &cx, &mut Frame::of(&mut frame))?;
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
