# 0021 — First items without the rest, but no lazy sequences

Status: accepted

## Context

Sequences are vectors (ADR 0004), and expressions compute all of their items.
Ranges had exceptions where they are counted, sliced, compared or iterated by
`for`. The question was whether sequences should be lazy in general.

Measured with `cargo run --release -p nimloth-bench`, for 1,000,000 integers on
the machine of the maintainer:

| Expression | Before | After |
|---|---|---|
| `let $s := 1 to 1000000 return count($s)` (only builds it) | 23 ms | 24 ms |
| `sum(1 to 1000000)` | 169 ms | 195 ms |
| `count((1 to 1000000) ! (. + 1))` | 201 ms | 177 ms |
| `count((1 to 1000000)[. mod 7 = 0])` | 312 ms | 356 ms |
| `some $i in 1 to 1000000 satisfies $i = 5` | 21 ms | 2 µs |
| `exists((1 to 1000000)[. mod 7 = 0])` | 354 ms | 4 µs |
| `((1 to 1000000) ! (. + 1))[1]` | 207 ms | 1 µs |

Repeated runs differ by about 15 %.

## Decision

- Sequences stay vectors. Building one takes about 20 ns for each item, a small
  part of what is done with the items, and lazy sequences would make each access
  and every function more complicated.
- Where the first items can be enough, they are visited one by one
  (`eval/stream.rs`): `some`, `every`, `fn:head`, `fn:exists`, `fn:empty`, and
  predicates with a constant position or limit. That goes through ranges, `for`,
  `let`, `if`, `!`, filters and the comma, but not into functions and variables.
- `!` and filters over a range do not build it. `(1 to 3000000000)[5]` is
  computed.
- If the size of the focus is used (`last()`), all items are computed first, except
  for ranges, whose size is known.

## Consequences

- Errors in items that are not needed are not raised, as XPath 3.1 §2.3.4 allows
  and paths already did.
- A range that is bound to a variable or given to a function such as `fn:sum` is
  still built, within the limit for the length of sequences.
