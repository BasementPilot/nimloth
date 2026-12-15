# Implementation plan

Actionable next steps, in order. Update as work lands.

## Next task (start here)

**Milestone 8: general lazy sequences.** Paths and filters materialize
their inputs; ranges are lazy only in a few consumers (see
docs/performance.md). Make positional predicates beyond constants (`[last()]`,
`[position() < n]`) stop early, and stream `head`, `exists`, `empty` and
`subsequence` over paths.

## Queue

1. Milestone 8: API review (facade naming, error ergonomics), diagnostics
   polish, security review of the resource and serializer paths.
2. Exact UCA (DUCET) collation once `allkeys.txt` is available to
   `tools/unicode-gen` (replaces the fallback of ADR 0011).
3. IANA time zone data for the `$place` argument of `format-dateTime`.

## Dependencies between tasks

- DUCET tables reuse the generator of ADR 0009.
