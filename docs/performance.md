# Performance

Correctness first; no optimization lands without tests, and no claims without
measurements.

## Harness

`cargo run --release -p pegnix-bench` (tools/bench) — `std::time::Instant`,
`std::hint::black_box`, deterministic generated workloads, median of samples.

## Current (2026-12-15, Windows, release build)

Same workload. Machine timings vary by ±15% between runs; compare old and
new builds side by side before drawing conclusions.

| Benchmark | Median |
|---|---|
| parse document | ~22 ms |
| compile `//book[@price > 50]/title` | 7.0 µs |
| `count(//book)` | 0.75 ms |
| `//book[@price > 50]/title` | 6.0 ms |
| `sum(//book/@price)` | 5.2 ms |
| `(//book)[last()]/@id` | 1.4 ms |
| `//book[author = 'Author 7'][1]` | 11.2 ms |
| `count(//title/ancestor::*)` | 3.6 ms |
| `distinct-values(//author)` | 3.5 ms |
| `sum(for $i in 1 to 100000 return $i * $i mod 7)` | 37.4 ms |

The `//` rewrite is responsible for most of the gain; `[1]` after a path
step (`//book[author = 'Author 7'][1]`) still uses the child-axis expansion
because the positional predicate makes the rewrite invalid.

## Early exit and positional windows (milestone 8)

Side by side with the previous commit (same machine, release build):

| Benchmark | Before | After |
|---|---|---|
| `exists(//book[@price > 50])` | 5.58 ms | 3.0 µs |
| `if (//book[author = 'Author 7']/title) then 1 else 0` | 5.63 ms | 6.0 µs |
| `empty(//book[title = 'none'])` (no match: full scan) | 5.70 ms | 5.70 ms |

`exists`, `empty`, `boolean`, `not` and effective boolean values of paths
made of axis steps with position-independent predicates search depth first
and stop at the first node (`eval/path.rs`, `nonempty_path`). A leading
`[position() op N]` predicate with a numeric constant slices the axis
iterator instead of materializing it (`position_window`). Both are covered by
equivalence tests against the general evaluation
(`tests/integration/tests/paths.rs`).

### Prefixes of paths

Side by side with the previous commit:

| Benchmark | Before | After |
|---|---|---|
| `(//book/title)[1]` | 1.45 ms | 0.9 µs |
| `head(//book[@price > 50])` | 3.21 ms | 1.9 µs |
| `(//book)[position() < 10]/@id` | 2.18 ms | 3.7 µs |

The visitor (`visit_steps`) keeps document order and visits no node twice:
nested context nodes are skipped before a descendant step, and where a child
step would interleave the children of nested nodes it gives up and the path
is evaluated normally.

## Initial baseline (2026-12-15, Windows, release build)

Workload: generated library with 10,000 books (855 KB).

| Benchmark | Median |
|---|---|
| parse document | 17.1 ms |
| compile `//book[@price > 50]/title` | 4.5 µs |
| `count(//book)` | 4.8 ms |
| `//book[@price > 50]/title` | 8.7 ms |
| `sum(//book/@price)` | 8.6 ms |
| `(//book)[last()]/@id` | 5.1 ms |
| `//book[author = 'Author 7'][1]` | 8.2 ms |
| `count(//title/ancestor::*)` | 7.0 ms |
| `distinct-values(//author)` | 7.3 ms |
| `sum(for $i in 1 to 100000 return $i * $i mod 7)` | 36.9 ms |

## Known opportunities (unmeasured — investigate before changing)

- Eager sequences: `for` and `subsequence` over paths materialize their input.
- Node `string_value` allocates; atomization of untyped attributes could borrow.
