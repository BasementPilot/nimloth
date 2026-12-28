# 0008 — Static type errors by sampling the runtime

**Status:** accepted

**Context.** XPath 3.1 lets implementations without the Static Typing Feature
report a type error statically when an expression would necessarily raise
it (§2.3.1). Writing a second, static copy of the operator, comparison,
casting and function-conversion tables would risk static and dynamic
behaviour drifting apart.

**Decision.** The inference pass computes a sound, approximate static type
for every node. When the operand types are known exactly (a single atomic
type whose subtypes behave alike — everything except `xs:anyAtomicType`,
`xs:untypedAtomic` and `xs:duration`) and the operands are certainly
non-empty, it runs the real runtime operation on representative sample
values; only an `XPTY0004` from the runtime becomes a static error.
Where a certain type is required, a value whose static type is more general can
still have it (an `xs:decimal` may be an `xs:integer`), so only constants and types
that exclude each other are errors there (`may_be` in `types.rs`).
Structural cases (atomic values on the left of `/`, as a step's context, in
node comparisons or set operations, statically empty required arguments)
are checked directly.

**Alternatives.** Full pessimistic static typing (the optional feature):
rejects many valid expressions and is rarely wanted. No static errors:
loses early diagnostics and the type information used for rewrites.

**Consequences.** Static errors are a subset of what evaluation would raise
for those operand types. An error in a branch that is never evaluated may
still be reported, as the specification permits.
