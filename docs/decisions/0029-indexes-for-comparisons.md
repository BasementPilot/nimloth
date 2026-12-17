# 0029: Indexes for comparisons and steps

Status: accepted (2026-12-16)

## Context

`$all[not(. = $some)]`, `item[@id = $order/@item]` and joins with `for` and `where` compare every
item with every other one if they are evaluated as they are written. Users of XSLT have keys for
that, but many programs do not use them, and XPath and XQuery have none. Patterns such as
`a[last()]` select all siblings again for every node that is tested.

## Decision

Indexes are built while the program runs, where the same work comes again. There are no
options and no declarations.

- `=` with a sequence of at least 16 items (`crates/pegnix-xpath/src/eval/index.rs`): from the second
  comparison with the same sequence on, a set of its values answers. The last 8 sequences are
  remembered by weak references. `some $x in $s satisfies $x = E` is compiled to `$s = E`.
- Steps with a predicate such as `[@id = E]`, where `E` does not depend on the context item: the third
  time the step is taken from the same node, its nodes are put into a map by their keys.
  `for $x in P/a where $x/@id = $y return R` is compiled to such a step
  (`crates/pegnix-xpath/src/compile/keys.rs`).
- The same for `$nodes[@id = E]`, where the variable has at least 16 nodes.
- Where such a condition cannot be moved, it is repeated as a hint (`IrKind::Hint`) in front of the other predicates, and
  also stays where it is: an operand of `and`, in predicates and `where`; a `where` after `let` or other `for`
  clauses; FLWOR expressions with `order by`, `group by` or `count` after the `where`; `some $x in P/a satisfies`.
  An index leaves out the items that do not satisfy the hint. Without one the hint is true for all.
- `$s[$i]`, `$s[1]` and `$s[position() > n]` go to the place.
- `count(preceding-sibling::a)` continues from the sibling that was asked last.
- Patterns with positions (`crates/pegnix-xslt/src/run/pattern.rs`) remember the siblings of the last
  8 steps.

The result has to be that of the plain evaluation, with the errors:

- Values are only looked up if an index can decide about them: strings, URIs and untyped values under the codepoint
  collation, numbers, dates and times, durations of the two ordered types, booleans and binary values. Untyped keys
  must have a value of the type that they are compared with. Everything else, and everything that could be an error, is left to the comparison of all pairs.
- Functions in `E` must be known not to see the focus. The list is short on purpose, as hosts
  add functions such as `fn:key` that do.
- `tests/large.rs` of `pegnix-xquery` runs the same queries with a collation that has no
  indexes, and compares the results. The tests there and in `pegnix-xslt` also limit the steps, so
  that a pattern that becomes quadratic again fails.

With a hint, the errors that other conditions and `let` clauses would raise for items left out are not raised. XPath 3.1
§2.3.4 allows that. Errors of the hint itself are never raised, only those of the condition that it repeats.

Where a hint is not possible, the loop has a lookup (`ir::Lookup`) with both sides of the condition: the index is for the
whole input, which keeps the places of `for $x at $p`, and the other side is evaluated with the focus of the loop, as in
`some $x in ../a satisfies $x/@id = @ref`. The input must be a variable or a fixed path: one that always leads from the
same start to the same nodes, as its predicates only look at the nodes.

An index for a step with a key is for the whole path if the part in front of it is fixed. So `/r/group/a[@id = $x]` has one
index and not one for each `group`. `Origin` in `eval/index.rs` says where the nodes of an index start; `..` at the
start of a path counts as the parent, so that siblings share an index.

Keys may be typed by a schema or computed from the node with casts, simple functions and constants, as in
`xs:date(@from)`, `number(price)` or `xs:integer(@n) + 1`.

For `<`, `<=`, `>` and `>=`, and for keys that are no strings, the index is sorted (`eval/order.rs`). It is searched with the
function that the operators themselves use (`pegnix_xdm::atomic::compare`), so that there is no second definition of
equality or order: all keys of one kind are in one order, and conversions to `xs:double` and `xs:float` keep it.
Keys of several kinds, as from a union type or from nodes of which only some have a type, are in a group for each kind, and what
the groups find is put together. If one of them cannot tell, all pairs are compared. One order for all numbers
would be wrong: 2^53 + 1 is equal to the double 2^53, but not to the integer.
Two bounds, as in `$x/@from <= $d and $x/@to > $d`, share one index: a tree over the order by the first key has the least rank by the
second one of every part, and so leads to the nodes within both. Each of the bounds alone often holds for half of the nodes.
`=` goes before bounds if a condition has both, and two bounds in opposite directions before others.
If many nodes are within a bound, they are found one after the other, as often only the first one is needed.

## Consequences

- Building an index takes steps of the budget for every value, like one pass without it.
- An index needs memory like the values it is for, until the evaluation ends or 8 others
  were needed.
- No index for `!=`, for keys of types without an order
  (`xs:QName`, `xs:gYear`), for numbers with hundreds of digits, with other collations than that of codepoints, for paths with variables in the predicates before the last step (then each step has
  its own), and for inputs that a function constructs.
- Still proportional to the sequence for every call: `fn:index-of`, `fn:path` (it counts
  siblings), and `E/a[$i]` in a loop over `$i`.
