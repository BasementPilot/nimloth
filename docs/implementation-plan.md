# Implementation plan

Actionable next steps, in order. Update as work lands.

## Next task (start here)

**Milestone 7 remainder: exact `assert-xml`.** The QT3 runner compares
`assert-xml` results with `fn:deep-equal` (plus comments and processing
instructions). Implement the canonical comparison the QT3 documentation
describes (serialize both sides with `pegnix_xml::serialize_sequence` after
normalizing namespace declarations, honouring `ignore-prefixes`), and run the
`serialization-matches`/`assert-serialization-error` assertions with
`fn:serialize` for tests whose dependencies allow it.

## Queue

1. Milestone 8: general lazy sequences for paths and filters; positional
   predicate optimization beyond constants (see docs/performance.md).
2. Milestone 8: API review (facade naming, error ergonomics), diagnostics
   polish, security review of the resource and serializer paths.
3. Exact UCA (DUCET) collation once `allkeys.txt` is available to
   `tools/unicode-gen` (replaces the fallback of ADR 0011).
4. IANA time zone data for the `$place` argument of `format-dateTime`.

## Dependencies between tasks

- Exact `assert-xml` uses the serializer from milestone 6.
- DUCET tables reuse the generator of ADR 0009.
