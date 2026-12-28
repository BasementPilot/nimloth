# 0028: Parts of sequences and versions of arrays share memory

Status: accepted (2026-12-16)

## Context

Functional programs go through a sequence with `head` and `tail`, pass it on from call to call,
and build arrays with `array:append`. With values in one block of memory, every one of these
steps copied or looked at all items, so that the work grew with the square of the input:
40,000 items took more than a minute.

## Decision

- A `Sequence` can be a part of the items of another one (`Sequence::slice`). `fn:tail`,
  `fn:subsequence` and `$s[position() > n]` yield such parts. A part that is smaller than half of
  the memory it would keep alive is a copy instead; the copies of a whole recursion
  together are then at most as long as the sequence.
- `XdmArray` (`crates/nimloth-xdm/src/array.rs`) is one block up to 128 members, and a list of shared
  blocks above that. `append`, `put`, `tail` and `subarray` copy a block and the list of
  blocks, not the members.
- A long sequence remembers for which of its parts a test of the type of all items succeeded, so that
  a function that passes it on with a declared type does not look at all items in every call.
- Values that already have the required type are passed on as they are. For `item()*` only the number
  of items matters, which is the type of parameters without a declaration.
- Steps of the work budget (ADR 0014) are taken for what is done: these functions and calls of
  declared functions no longer take steps for every item of their arguments.

## Consequences

- Arrays give their members through an iterator instead of a slice (`XdmArray::members`).
- Appending to an array still copies the list of blocks, which is 1/128 of its length. Maps
  are trees (ADR 0024) and have no such part.
- The limit of steps stops fewer programs, as they need fewer.
