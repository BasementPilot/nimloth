# Performance

Correctness first; no optimization lands without tests, and no claims without
measurements.

## Harness

`cargo run --release -p pegnix-bench` (tools/bench) — `std::time::Instant`,
`std::hint::black_box`, deterministic generated workloads, median of samples.

## Baseline (2026-12-15, Windows, release build)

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

- `//x` evaluates `descendant-or-self::node()/child::x`; rewrite to
  `descendant::x` when no positional predicate is involved.
- Eager sequences: lazy iteration for ranges/paths and early exit for
  `[1]`, `exists`, `empty`, EBV.
- `distinct-values` is quadratic; use hashing keyed by a canonical value.
- Node `string_value` allocates; atomization of untyped attributes could borrow.
