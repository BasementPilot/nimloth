# 0010 — A memoizing backtracking regex engine

Status: accepted (milestone 6)

## Context

F&O 3.1 regular expressions are XSD 1.1 regular expressions plus anchors,
reluctant quantifiers, non-capturing groups and back-references. Back-
references rule out a pure automaton (DFA/Pike VM). Naive backtracking is
exponential on patterns like `(a+)+b`, and recursive matchers overflow the
stack on long inputs.

## Decision

`nimloth-functions/src/regex/`: the pattern is parsed into a tree (bounded
nesting, limit error beyond), compiled to a small instruction set and run
by a backtracking machine with an explicit job stack:

- Without back-references, visited states are memoized (dense bit set for small
  searches, bit pages otherwise), which bounds a search by program size × input
  length. A state is the instruction, the position and how many of the iterations
  around it are still empty. In counted loops the counters belong to it: such states are
  remembered with up to two counters, once a search takes many steps. With three counted
  loops in each other only the budget bounds a search.
- A step budget of 300 million, shared by all searches in one input string,
  raises `XPDY0130`.
- Bounded repetitions up to 32 are expanded (keeps memoization); larger
  bounds use counter instructions, so `a{1000000}` costs no memory.
- An iteration that can be empty begins with a mark, and fails at its end if nothing was
  consumed since then, except where the least number of repetitions is not reached.
- Case-insensitive mode closes literal characters and ranges under simple
  case mappings at parse time (so `[^Q]` excludes `q`), while category
  escapes stay exact, as QT3 requires.
- Compiled expressions are cached (32 entries, keyed by pattern and flags).

## Consequences

Linear behaviour for the common case, bounded failure for pathological
back-reference patterns, and no stack overflow for any input.
