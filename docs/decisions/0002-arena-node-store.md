# 0002 — Arena-based immutable node store

**Status:** accepted

**Context.** XPath needs stable node identity, cheap document-order
comparison, fast axis traversal and thread-safe sharing. Pointer-based trees
(`Rc<RefCell<…>>` per node) cost memory, prevent `Send`, and complicate order.

**Decision.** One `Arc`'d arena per tree; nodes in pre-order with attributes
after their element; each node stores parent and subtree-end indices; names
interned per document; namespace nodes not materialized. A `Node` handle is
(`Document`, `u32`).

**Alternatives.** Per-node `Arc` trees (simple, slow, heavy); rowan-style
green trees (overkill for immutable input).

**Consequences.** O(1) identity, order and ancestor tests; child iteration
by jumping subtrees; trees are immutable (XQuery/XSLT construction will
build new arenas through `DocumentBuilder`); maximum ~4 billion nodes per tree.
Namespace nodes are not stored either: the handle of one has the index of its
element and the number of the declaration.
