# 0016 — The Unicode Collation Algorithm with the DUCET

Status: accepted (replaces ADR 0011)

## Context

ADR 0011 mapped UCA collation URIs to an approximation, since the Default
Unicode Collation Element Table was not available. Now it is: `allkeys.txt`
of version 18.0.

## Decision

- `pegnix-unicode-gen --ducet` turns `allkeys.txt` into
  `crates/pegnix-functions/src/unicode/ducet.rs`: ranges of characters with the
  same or with consecutive weights, the contractions, and a pool of element
  lists. The file is committed, `allkeys.txt` is not.
- `uca.rs` implements UTS #10: canonical decomposition, the longest match
  including discontiguous contractions, implicit weights, and the variable
  weightings. `collation.rs` makes sort keys and the units for the substring
  functions from the elements.
- `maxVariable` selects groups by primary weights. Its default is `punct` as
  F&O says, unlike UTS #10, which also counts symbols.
- `numeric=yes` replaces a run of decimal digits by its length and value.
- `caseFirst` puts the case before the other differences of the third level.
- There are no tailorings for languages and no `reorder`. With `fallback=yes`
  they are ignored; with `fallback=no` they raise `FOCH0002`, except languages
  whose standard order is that of the table.
- `fn:sort` computes the key of every string once.

## Consequences

- The order is exactly that of the table. It was compared with Perl's
  `Unicode::Collate` using the same table, in five configurations, on tens of
  thousands of random strings with contractions, marks and symbols, without
  differences. This is no part of the test suite, which needs nothing
  outside of the repository; nor were Unicode's own conformance test files
  (`CollationTest_*.txt`) run.
- The decompositions are those of Unicode 15.0 (ADR 0009), the weights those
  of 18.0. The few characters with decompositions added in between are found
  in the table as they are.
- Swedish, Spanish and other languages with an order of their own need a
  tailoring that Pegnix does not have.
