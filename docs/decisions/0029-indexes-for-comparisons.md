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

- `=` with a sequence of at least 16 items (`crates/nimloth-xpath/src/eval/index.rs`): from the second
  comparison with the same sequence on, a set of its values answers. It is one of integers and decimals, of `xs:double`, or of
  strings; for lists that mix them otherwise, all pairs are compared. The last 32 sequences are
  remembered by weak references. `some $x in $s satisfies $x = E` is compiled to `$s = E`.
- Steps with a predicate such as `[@id = E]`, where `E` does not depend on the context item: the third
  time the step is taken from the same node, its nodes are put into a map by their keys.
  `for $x in P/a where $x/@id = $y return R` is compiled to such a step
  (`crates/nimloth-xpath/src/compile/keys.rs`).
- The same for `$nodes[@id = E]`, where the variable has at least 16 nodes.
- Where such a condition cannot be moved, it is repeated as a hint (`IrKind::Hint`) in front of the other predicates, and
  also stays where it is: an operand of `and`, in predicates and `where`; a `where` after `let` or other `for`
  clauses; FLWOR expressions with `order by`, `group by` or `count` after the `where`; `some $x in P/a satisfies`.
  An index leaves out the items that do not satisfy the hint. Without one the hint is true for all.
- A condition inside of a condition, as in `b[c[@id = E]]` or `where exists($x/c[@id = E][1])`, implies `c/@id = E`, which becomes such a hint (`implied`).
- `$s[$i]`, `$s[1]` and `$s[position() > n]` go to the place.
- `count(preceding-sibling::a)` continues from the sibling that was asked last, for each of the last 32 tests and parents.
- Patterns with positions (`crates/nimloth-xslt/src/run/pattern.rs`) remember what the last steps
  selected: at least 8 of them, all for a few places, and as many as there is room for.

The result has to be that of the plain evaluation, with the errors:

- Values are only looked up if an index can decide about them: strings, URIs and untyped values under the codepoint
  collation, numbers, dates and times, durations of the two ordered types, booleans and binary values. Untyped keys
  must have a value of the type that they are compared with. Everything else, and everything that could be an error, is left to the comparison of all pairs.
- Functions in `E` must be known not to see the focus. The list is short on purpose, as hosts
  add functions such as `fn:key` that do.
- `nimloth-fuzz -- joins` runs random joins twice, once with the condition behind an `if`, where it has no index.
- `tests/large.rs` of `nimloth-xquery` runs the same queries with a collation that has no
  indexes, and compares the results. The tests there and in `nimloth-xslt` also limit the steps, so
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

Keys may be typed by a schema, or computed from the item with casts, operators, constants and standard functions that
cannot see the focus, as in `xs:date(@from)`, `@id/string()` or `concat(@a, '|', @b)`. Items may be atomic values too.
Paths in keys lead to children, attributes, and up: to the parent and to ancestors, and from there down again, as in `../@id` or
`../../head/@date`. A tree does not change, so that an item has the same keys every time. `ancestor::x` in a value comparison
(`eq`) has no index: whether there are several of them, which is an error, differs from item to item.

Items that are maps or arrays have keys as well: `$rows[?id = $x]` and `$data?orders?*[?customer = $x]`. The sequence is that of a variable, or
what constant lookups find in one (`Origin::Entry`). A sequence that is made anew each time by such a lookup is the same one if the map or
array that it comes from is (`Item::identity`, a weak reference). Keys of such items are `?name`, `?1`, `map:get(., 'name')` and what can be
computed from them.

An index computes keys for all items and values before the other conditions, also where these would keep the plain
evaluation from getting there. So keys never call functions of the program, which could take long or run the same join
again without end, and neither do values where another condition comes first (a `where` before, or another operand of
`and`), nor values of `let` after such a `where`. Functions of hosts that see the focus (`is_focus_dependent`) count as
functions that do.

More forms of a condition that lead to an index:

- Variables of `let` between the loop and the condition are replaced by their values, in the copy for the index only.
- `A = B or C = D`: the index has both keys and finds the items of both. Only for two conditions with `=`.
- `every $x in E satisfies not(C)`: only an item that satisfies `C` can decide.
- An input `(E, F)`, `E | F`, `E except F` or `E intersect F` has the hint in its parts.
- `(a/b)[@id = $x]` becomes `a/b[@id = $x]`, as no position is asked for. Positions may follow: `b[@id = $x][1]`. `//b[@id = $x][1]` is
  the first one below each parent: what the index of the whole path finds is counted per parent (`places_by_parent`). Only the conditions in
  front of the first position can lead to an index.

An operand of a comparison that is a fixed path from `/` or a variable, such as `/r/k/@id` in `/r/o[@c = /r/k/@id]`,
or `max`, `min`, `sum`, `avg`, `count`, `distinct-values` or `data` of one, is evaluated twice for a start and then kept
(`QueryIr::Kept`). The set for the long sequence then answers the comparisons. Such calls are kept wherever they are, as in
`for $o in //order return $o/@sum div sum(//order/@sum)`, and so is the input of a predicate that selects by place, as in `(//a)[$i]` and
`$s[@b][$i + 1]`. The predicates of such a path may have variables. Their values
belong to what the kept value is for (`Origin::With`), if they can be compared at once: nodes, sequences, maps and arrays by their identity, and short
strings, integers, doubles and booleans. A global variable is only looked at after the expression itself has needed it, as finding its value
can be work or an error. 64 such values are kept at most, those that were used last, and 32 of one expression, so that a loop over many starts does
not drive out the others. After 64 evaluations of an expression with variables without a known value, only one of 16 is remembered, until one is known again.
None is kept while documents are read.
A path may also start at the parent, a grandparent or an ancestor, as in `@qty div sum(../../order/item/@qty)` and `count(ancestor::orders//item)`:
all items below that element have the value in common. The start is found first, and says which value it is. This is worth it only if
many items have the same start, so `compile/infer.rs` counts the loops around an expression, and nothing is kept that depends on
the variable of the innermost one.

A predicate whose value cannot depend on the item, or that compares `position()` with such values, is calculated once and selects the items by
their places (`eval/places.rs`): `$s[$i - 1]`, `$s[position() = $i to $j]`, `$s[position() > $i][1]`. Without items it is not evaluated at all.

For `<`, `<=`, `>` and `>=`, and for keys that are no strings, the index is sorted (`eval/order.rs`). It is searched with the
function that the operators themselves use (`nimloth_xdm::atomic::compare`), so that there is no second definition of
equality or order: all keys of one kind are in one order, and conversions to `xs:double` and `xs:float` keep it.
Keys of several kinds, as from a union type or from nodes of which only some have a type, are in a group for each kind, and what
the groups find is put together. If one of them cannot tell, all pairs are compared. One order for all numbers
would be wrong: 2^53 + 1 is equal to the double 2^53, but not to the integer.
Two bounds, as in `$x/@from <= $d and $x/@to > $d`, share one index: a tree over the order by the first key has the least rank by the
second one of every part, and so leads to the nodes within both. Each of the bounds alone often holds for half of the nodes.
`=` goes before bounds if a condition has both, and two bounds in opposite directions before others.
If many nodes are within a bound, they are found one after the other, as often only the first one is needed.

### Nodes beside others

`a[not(@g = preceding-sibling::a/@g)]` and `count(preceding::a)` look at the same siblings again for every node (`eval/beside.rs`).

- Steps on `preceding-sibling`, `following-sibling`, `preceding` and `following` with a key use the index for all children of the
  parent, or all descendants of the root. The places in it are in document order, so that a binary search finds those on the axis;
  ancestors are left out for `preceding`. Only `=` has such an index.
- A comparison with the values of such a step is a `QueryIr::Beside`: it asks whether the index has one of the values on the axis, and
  has the comparison itself for all cases that the index cannot answer. This is also done for the rules of XPath 1.0, except with booleans.
- `count(following::a)` and the like, `E/a[$i]` and `fn:path` use lists of the nodes that a test selects (`Lists`).
- `fn:index-of` has an index of strings and integers for a sequence that it is called with again (`PlacesOfValues`).

Like the others, they are only built after some repetitions, and not while documents are read.

### Template rules

Rules are found by the name of an element. Where many have the same name, or none, `RuleList` (`run/candidates.rs` in `nimloth-xslt`)
finds those that can match by what their conditions require: that `@type`, `name()` or the like has one of some constant values, or that
there is an attribute or a child with a name (`CompiledExpression::requirements`). This only leaves rules out that cannot match. The others
are tested in their order as before, so that priorities, `xsl:next-match` and warnings about several rules do not change. Of several
comparisons in a rule, the one with the most different values in the mode counts. Documents with types, atomic values and other
collations than that of codepoints have all rules tested.

### Nodes by name

`//a`, `descendant::a` and `//@a` went through all nodes below. A document now has a list of its elements and attributes by name
(`ByName` in `node/document.rs` of `nimloth-xdm`), made when a path looks at a tree of 64 nodes or more. It belongs to the document, so all
evaluations share it. The steps are still those for all nodes, so limits mean the same. Documents that are read have no list.

### Sequences that grow

`($result, $item)` copied all items every time. Sequences of 64 and more items are joined without copying (`Sequence::followed_by`), and
put in one place when somebody looks at the items. The steps are the same as before.

## Consequences

- Building an index takes steps of the budget for every value, like one pass without it.
- An index needs memory like the values it is for, until the evaluation ends or others were needed more recently. The last 64 steps, paths and
  loops are remembered: 32 of one expression that have no index yet, and those from the last 16 documents, sequences, maps and arrays. Those of sequences, maps and arrays that are gone are removed with the next one. A loop over more
  starts in turn, such as a table with 40 columns that each look in another element, compares all pairs.
- No index for keys computed by functions of the program, for `!=`, `is`, `or` of more than two conditions or with `<`, arithmetic that has both sides of the join
  (`$a/@n - $b/@n = 0`), for keys of types without an order
  (`xs:QName`, `xs:gYear`), for numbers with hundreds of digits, with other collations than that of codepoints, for paths with variables in the predicates before the last step (then each step has
  its own), and for inputs that a function constructs.
- None for keys of nodes beside others (below) with other operators than `=`.
