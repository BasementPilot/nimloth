# 0011 — UCA collation URIs through the permitted fallback

Status: replaced by ADR 0016

## Context

F&O 3.1 §5.3.4 defines the URI family
`http://www.w3.org/2013/collation/UCA?...`. An exact implementation needs
the Default Unicode Collation Element Table (DUCET, `allkeys.txt`), which is
not available locally (Perl compiles it into a binary) and was not
downloaded. The specification lets a processor substitute the closest
collation it supports when `fallback=yes`, which is the default.

## Decision

UCA URIs map to a decomposition-based multi-level collation
(`nimloth-functions/src/collation.rs`):

1. base characters after compatibility decomposition, case-folded (digits
   sort before letters; `ß` expands to `ss`);
2. combining marks (reversed with `backwards=yes`);
3. case and compatibility differences (`caseFirst` honoured);
4. variable characters (punctuation, spaces) with `alternate=shifted`;
5. code points (`strength=identical`).

`alternate=blanked|shifted` makes punctuation and spaces ignorable,
`numeric=yes` compares digit runs by value, `caseLevel=yes` adds a case
level. `lang`, `version`, `maxVariable`, `reorder` and `normalization` are
accepted and ignored. With `fallback=no` every UCA URI raises `FOCH0002`,
because Nimloth cannot promise the exact DUCET order.

The same collation objects drive `compare`, the substring functions
(matching on collation units), `sort`, `min`/`max`, `distinct-values`,
`index-of`, `deep-equal`, `collation-key`, and, when set as the default
collation, the comparison operators.

## Consequences

All UCA tests in QT3 pass, but orderings of scripts and symbols differ
from the DUCET in places the tests do not exercise. CONFORMANCE.md states
this. An exact implementation can replace the fallback once DUCET data is
generated into tables like ADR 0009.
