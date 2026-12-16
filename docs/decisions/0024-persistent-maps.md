# 0024 — Maps share their entries

Status: accepted

## Context

Maps were a list of entries with a hash index behind an `Arc`. `map:put` copied
both. Programs that build a map in a loop, which is the usual way in
`fn:fold-left` and in recursive functions, took quadratic time: tests of the QT3
suite with some 100,000 entries did not end.

## Decision

Maps with up to 8 entries are still lists. Larger ones consist of two trees whose
nodes have up to 32 children and are shared between versions:

- the entries by the place of their insertion, so that `map:keys` and serialization
  keep their order;
- a trie over the hash of the keys, which leads to the place.

`map:put` and `map:remove` copy one path in each of them. The place of a
removed entry stays empty, and nodes without entries are dropped.

## Consequences

- `map:put` and `map:remove` take logarithmic time, whatever the size of the map.
- Measured with the command line tool before and after, on the machine of the maintainer:

  | Expression | Before | After |
  |---|---|---|
  | 20,000 `map:put` in `fold-left` | 41.2 s | 0.2 s |
  | `map:merge` of 300,000 entries with integer keys | 0.78 s | 0.65 s |
  | 1,000,000 accesses to 100,000 entries with integer keys | 1.19 s | 1.19 s |
  | the same with strings | 1.79 s | 1.69 s |
  | `map:merge` of 100,000 entries with keys such as `. div 7` | 0.42 s | 0.76 s |

  Keys that are decimals without an exact double are slower, as their exact value is hashed.
- The hash of a key is that of its nearest double for numbers, as `op:same-key`
  compares numbers of different types by value.
