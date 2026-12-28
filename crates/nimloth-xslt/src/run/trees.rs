//! What was computed for trees, so that it can be forgotten once nobody has them any more: a temporary tree with an
//! index would otherwise stay until the end, as the index has nodes of it.

use std::collections::{HashMap, HashSet};

use nimloth_xdm::Node;
use nimloth_xdm::node::WeakDocument;

use super::Runtime;

/// How many trees are remembered before those that are gone are looked for.
const MIN_PRUNED: usize = 64;

/// The trees for which something was computed.
#[derive(Default)]
pub(crate) struct Trees {
    /// By the identity of the tree. The number is how many handles what was computed has itself.
    known: HashMap<u64, (WeakDocument, usize)>,
    prune_at: usize,
}

impl Trees {
    /// How many handles what was computed for a tree has.
    pub fn held(&self, tree: u64) -> usize {
        self.known.get(&tree).map_or(0, |(_, held)| *held)
    }

    /// Those that nobody else has, which are forgotten here.
    fn gone(&mut self) -> HashSet<u64> {
        let mut gone = HashSet::new();
        self.known.retain(|tree, (document, held)| {
            let is_used = document.is_alive() && document.handles() > *held;
            if !is_used {
                gone.insert(*tree);
            }
            is_used
        });
        self.prune_at = 2 * self.known.len();
        gone
    }
}

impl Runtime {
    /// Something was computed for the tree of a node, and has `held` handles of it. Now and then, when there are
    /// twice as many trees as after the last time, this forgets what is of no use any more. It would be
    /// computed again if it were.
    pub(super) fn computed_for(&self, node: &Node, held: usize) {
        if node.is_streamed() {
            return;
        }
        let mut trees = self.trees.borrow_mut();
        let new = || (node.document().downgrade(), 0);
        trees.known.entry(node.identity().0).or_insert_with(new).1 += held;
        if trees.known.len() < trees.prune_at.max(MIN_PRUNED) {
            return;
        }
        let gone = trees.gone();
        drop(trees);
        self.keys.borrow_mut().forget(&gone);
        self.counted.borrow_mut().forget(&gone);
        self.accumulators.borrow_mut().forget(&gone);
    }
}
