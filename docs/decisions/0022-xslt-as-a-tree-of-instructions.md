# 0022 — XSLT as a tree of instructions around the XPath engine

Status: accepted

## Context

XSLT 3.0 needs the XPath engine, the function library and schemas, and adds a
language of its own with state that expressions can see: current template rule,
group, merge group, matches of a regular expression, tunnel parameters,
accumulators. The specification knows optional features, among them streaming.

## Decision

- **A crate of its own**, `nimloth-xslt`, above `nimloth-xsd`. The lower crates do
  not know XSLT. They got what any host language needs: `nimloth_xpath::Host` with
  a value that functions of the host can get at through `FunctionContext`,
  `ProgramContext` for calls without a new dynamic context, and `hosting.rs` in
  the function library (numbers, matches and serialization without the detour of a
  function call).
- **Three stages.** `loader.rs` reads the modules, evaluates static variables, and
  applies `use-when` and shadow attributes. `compile/` turns declarations into a
  `Program` (`ir.rs`), where components are numbered *symbols*. `run/` walks that
  tree. A `Stylesheet` is immutable and can be used in several threads.
- **Symbols instead of names.** Packages are compiled one after the other into the
  same program. Overriding a component changes what its symbol stands for, and so
  reaches all uses within the used package, as §3.5.3.3 says.
- **Trees are built in memory.** Streamability is not analysed. A processor without
  the streaming feature need not check or use streaming but must execute all
  constructs (§27.5). So such stylesheets work, but documents must fit into memory.
- **Patterns** are matched from the right to the left against a node. Rules are
  sorted by precedence and priority and indexed by the names of elements. Only
  variables, `id()` and `key()` at the start of a pattern are evaluated.
- **What is computed for a tree stays as long as the tree** (`run/trees.rs`): indexes of keys, values of accumulators and
  numbers. They hold nodes of the tree, so the runtime counts these handles, and forgets a tree now and then when nobody else has it.
- **Own stack.** Compiling and transforming run on a thread with 256 MiB, whose use
  is measured as elsewhere. Recursion in stylesheets is common, and the stack of the
  caller should not decide how deep it may go. A call that is the last instruction of a
  template without `as` is handed back to the caller (`Flow::Call`) and takes no stack.
- **Errors in declarations** are found in the order of the stylesheet, never in that of
  a hash table, so that the same stylesheet always gives the same error. The fuzzer
  checks that.
- **`fn:transform`** is a trait in the function library (`Transformer`) that
  `nimloth-xslt` implements. Without it the function raises `FOXT0004` as before, so
  hosts that only use XPath do not pay for XSLT or get its access to files.
- **Function items that leave a transformation** keep the program and start a new
  runtime when they are called (`home.rs`).

## Consequences

- Result documents are values. The host writes them, or the command line tool does,
  and only beside the principal result.
- `xsl:evaluate` can be turned off by the host; it is on by default, as expressions
  cannot do more than the stylesheet.
- XQuery uses the same interfaces for its modules (ADR 0023).
